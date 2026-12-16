use crate::bytecode::*;
use crate::calls::{Routines, Visit};
use std::collections::{BTreeMap, BTreeSet};

mod predication;
mod varying;
pub(crate) use varying::Varyings;

fn regnum(w: u32, kind: u32) -> bool {
    let n = w & 2047;
    regtype(w) == kind
        && match kind {
            0 => n < 32,
            1 => n < 16,
            6 => n < 13,
            2 => n < 256,
            10 => n < 16,
            8 => n < 4,
            9 => n == 0,
            _ => false,
        }
}
fn source(w: u32, sampler: bool) -> bool {
    w & 0x8f00e000 == 0x80000000
        && if sampler {
            regnum(w, 10)
        } else {
            regnum(w, 0) || regnum(w, 1) || regnum(w, 2) || (regtype(w) == 17 && w & 2047 <= 1)
        }
}
fn dest(w: u32, stage: Stage, constant: bool) -> bool {
    w & 0x8ff0e000 == 0x80000000
        && w & 0xf0000 != 0
        && if constant {
            regnum(w, 2) && w & 0xf0000 == 0xf0000
        } else {
            regnum(w, 0)
                || regnum(w, if stage == Stage::Fragment { 8 } else { 6 })
                || (stage == Stage::Fragment && regnum(w, 9) && w & 0xf0000 == 0xf0000)
        }
}
fn arithmetic_source(w: u32) -> bool {
    matches!((w >> 24) & 15, 0 | 1 | 11 | 12) && source(w & !0x0f000000, false)
}
fn scalar(w: u32) -> bool {
    let swizzle = (w >> 16) & 255;
    swizzle == (swizzle & 3) * 0x55
}

fn register_span(values: [u32; 4], base: usize, mask: u8, declared: &[u8]) -> bool {
    if values[0] == 0 {
        return true;
    }
    let first = base as i64 + i64::from(values[1]);
    let step = i64::from(values[2] as i32);
    let last = first + i64::from(values[0] - 1) * step;
    let low = first.min(last).min(base as i64);
    let high = first.max(last).max(base as i64);
    // Indexing requires a continuous declared range, even with a larger step.
    low >= 0
        && high < declared.len() as i64
        && declared[low as usize..=high as usize]
            .iter()
            .all(|m| *m != 0)
        && (0..if step == 0 { 1 } else { values[0] })
            .all(|n| declared[(first + i64::from(n) * step) as usize] & mask == mask)
}

#[derive(Clone, Copy, Default)]
struct Flow {
    loop_end: Option<Opcode>,
    seen_else: bool,
    entry_defined: u32,
    then_defined: u32,
    entry_temp: predication::Writes,
    then_temp: predication::Writes,
    positive_loop: bool,
    loop_values: Option<[u32; 4]>,
    break_defined: Option<u32>,
    break_temp: Option<predication::Writes>,
    dynamic: bool,
    condition: u8,
    constant: Option<bool>,
}

impl Flow {
    fn skipped_temp(&self) -> predication::Writes {
        let mut skipped = self.entry_temp;
        skipped.assume(predication::opposite(self.condition));
        skipped
    }
}

/// The shared bounded domain, before backend-specific translation/semantic
/// checks. Both arms count toward a loop's visits; BREAK never reduces them.
pub fn validate(bytes: &[u8], stage: u32) -> Result<(), Error> {
    if crate::dx::is_program(bytes) {
        return crate::dx::parse(bytes, stage).map(drop);
    }
    check(&Plan::new(bytes, stage)?)
}

pub(crate) fn compile(bytes: &[u8], stage: u32) -> Result<Varyings, Error> {
    let mut varyings = Varyings::default();
    check_varyings(&Plan::new(bytes, stage)?, &mut varyings)?;
    Ok(varyings)
}

pub(crate) struct Plan {
    stage: Stage,
    major: u8,
    end: usize,
    code: Vec<Instruction>,
    routines: Routines,
    divergent_loops: BTreeSet<usize>,
    uniform_controls: BTreeSet<usize>,
    /// The integer registers a loop counts by that the program does not define.
    integers: u32,
    outputs: [u8; 12],
    inputs: [u8; 16],
    literals: BTreeMap<usize, [u32; 4]>,
}

impl Plan {
    pub fn new(bytes: &[u8], stage: u32) -> Result<Self, Error> {
        use Opcode::*;
        let stage = Stage::from_abi(stage).ok_or(Error {
            offset: 0,
            kind: ErrorKind::Version,
        })?;
        let fragment = stage == Stage::Fragment;
        let mut decoder = Decoder::new(bytes, stage)?;
        let major = decoder.major;
        let mut code = Vec::new();
        let mut executable = 0;
        let mut sampler_types = [0u8; 16];
        let mut outputs = [0u8; 12];
        let mut inputs = [0u8; 16];
        while let Some(i) = decoder.read()? {
            if i.op == Dcl
                && i.operands[1].kind() == 10
                && let Some(kind) = sampler_types.get_mut(i.operands[1].index())
            {
                *kind = sampler_dimension(i.operands[0].token);
            }
            if i.op == Dcl
                && i.operands[1].kind() == 6
                && !matches!(i.operands[0].token, 0x80000000 | 0x80000004)
                && let Some(mask) = outputs.get_mut(i.operands[1].index())
            {
                *mask |= i.operands[1].mask();
            }
            if i.op == Dcl
                && i.operands[1].kind() == 1
                && let Some(mask) = inputs.get_mut(i.operands[1].index())
            {
                *mask |= if fragment && major == 2 && i.operands[1].index() >= 8 {
                    15 // SM2 colors retain defined defaults in undeclared lanes.
                } else {
                    i.operands[1].mask()
                };
            }
            executable += i.cost(&sampler_types);
            if code.len() == OPCODES || executable > if major == 3 { EXECUTABLES } else { 512 } {
                return Err(Error {
                    offset: i.offset,
                    kind: ErrorKind::Budget,
                });
            }
            code.push(i);
        }
        if code.is_empty() {
            return Err(Error {
                offset: bytes.len() - 4,
                kind: ErrorKind::Flow,
            });
        }
        let routines = Routines::new(&code, major)?;
        let uniform_controls = if fragment {
            crate::gradient::uniform_controls(&code, &routines)?
        } else {
            BTreeSet::new()
        };
        let divergent_loops = if fragment {
            crate::gradient::divergent_loops(&code, &routines, &uniform_controls)?
        } else {
            BTreeSet::new()
        };
        Ok(Self {
            stage,
            major,
            end: bytes.len() - 4,
            integers: crate::program::integer_uniforms(&code),
            literals: crate::program::comparison_literals(&code),
            code,
            routines,
            divergent_loops,
            uniform_controls,
            outputs,
            inputs,
        })
    }
}

pub(crate) fn check(plan: &Plan) -> Result<(), Error> {
    check_varyings(plan, &mut Varyings::default())
}

fn check_varyings(plan: &Plan, varyings: &mut Varyings) -> Result<(), Error> {
    use Opcode::*;
    let Plan {
        stage,
        major,
        end,
        code,
        routines,
        divergent_loops,
        uniform_controls,
        ..
    } = plan;
    let (stage, major) = (*stage, *major);
    let fragment = stage == Stage::Fragment;
    // A loop counting by a bound integer runs its body an unknown number of times.
    let dynamic = plan.integers != 0;
    let mut seen = BTreeSet::new();
    let mut main_visits = 0;
    let mut flow = [Flow::default(); BRANCH_DEPTH];
    let mut depth = 0;
    let mut loop_depth = 0;
    let mut integer_defined = 0u32;
    let mut integer_values = [[0; 4]; 16];
    let mut boolean_defined = 0u32;
    let mut boolean_values = [None; 16];
    let mut loop_count = [0u64; LOOP_DEPTH];
    let mut visits = [0u64; LOOP_DEPTH + 1];
    let mut definitions = [0u32; 8];
    let mut executed = false;
    let mut previous_dp3 = None;
    let mut defined_mask = 0u32;
    let mut vpos_mask = 0u32;
    let mut vface_declared = false;
    let mut temp_written = predication::Writes::default();
    let loop_effects = predication::effects(code, routines);
    let mut sampler_types = [0u8; 16];
    let mut analysis_visits = 0u64;
    let output_depth = code.iter().any(|i| i.writes() && i.operands[0].kind() == 9);
    let special_output = |semantic| {
        code.iter()
            .find(|i| i.op == Dcl && i.operands[0].token == semantic && i.operands[1].kind() == 6)
            .map(|i| i.operands[1].index())
    };
    let position = special_output(0x80000000);
    let point_size = special_output(0x80000004);
    let depth_writes = code
        .iter()
        .filter(|i| i.writes() && i.operands[0].kind() == 9)
        .count();
    for (label, range) in std::iter::once((2048, routines.main.clone())).chain(
        routines
            .labels
            .iter()
            .map(|(&label, range)| (label, range.clone())),
    ) {
        let expand = label == 2048;
        if !expand {
            if seen.contains(&label) {
                continue;
            }
            // Uncalled bodies still receive domain checks, without assuming a caller
            // or charging work that cannot execute. Calls are checked separately.
            defined_mask = 15;
            temp_written = predication::Writes::default();
            temp_written.defined.fill(15);
            previous_dp3 = None;
            visits.fill(0);
        }
        for visit in routines.walk(code, range, expand) {
            let inst = match visit {
                Visit::Instruction(i) => i,
                Visit::Return(call) => {
                    if call.op == CallNz {
                        depth -= 1;
                        match flow[depth].constant {
                            Some(false) => {
                                defined_mask = flow[depth].entry_defined;
                                temp_written = flow[depth].entry_temp;
                            }
                            Some(true) => {}
                            None => {
                                defined_mask &= flow[depth].entry_defined;
                                temp_written.intersect(&flow[depth].skipped_temp());
                            }
                        }
                    }
                    previous_dp3 = None;
                    continue;
                }
            };
            macro_rules! require {
                ($condition:expr) => {
                    if !$condition {
                        return Err(Error {
                            offset: inst.offset,
                            kind: ErrorKind::Domain,
                        });
                    }
                };
            }
            let token = inst.token;
            let op = inst.op;
            require!(op != Frc || inst.operands[0].token & 0x00100000 == 0);
            require!(
                !(fragment && matches!(op, Slt | Sge | Lit | Dst | ExpP | LogP)
                    || !fragment && matches!(op, Cmp | Dp2Add))
            );
            let mut allowed =
                (token & 0x0f000000) | op as u32 | if inst.predicated() { 0x10000000 } else { 0 };
            let control = (token >> 16) & 255;
            if op == TexLd {
                require!(control <= 2);
                allowed |= control << 16;
            }
            if matches!(op, IfC | SetP | BreakC) {
                require!((1..=6).contains(&control));
                allowed |= control << 16;
            }
            require!(token == allowed);
            let cost = if expand { inst.cost(&sampler_types) } else { 0 };
            let mut a = inst.operands.map(|x| x.token);
            for (i, operand) in inst.operands[..inst.count].iter().enumerate() {
                if operand.kind() == 6 {
                    require!(major == 2 || operand.index() < 12);
                }
                if fragment && operand.kind() == 1 && (inst.is_source(i) || (op == Dcl && i == 1)) {
                    require!(operand.index() < 10);
                }
                if !inst.is_source(i) || operand.kind() != 17 {
                    continue;
                }
                if operand.index() == 1 {
                    require!(
                        fragment
                            && vface_declared
                            && operand.relative.is_none()
                            && matches!(op, IfC | SetP | BreakC)
                            && a[i] & 0x0f000000 == 0
                            && matches!(operand.swizzle(), 0 | 0xe4)
                    );
                } else {
                    require!(
                        fragment
                            && operand.index() == 0
                            && operand.relative.is_none()
                            && vpos_mask != 0
                    );
                    let required = u32::from(inst.read_mask(i, &sampler_types));
                    require!(vpos_mask & required == required);
                }
            }
            for (i, operand) in inst.operands[..inst.count].iter().enumerate() {
                let Some(relative) = operand.relative else {
                    continue;
                };
                let output = i == 0 && inst.writes() && regtype(a[i]) == 6;
                let input = inst.is_source(i) && regtype(a[i]) == 1;
                require!(
                    !input
                        || plan
                            .inputs
                            .get(operand.index())
                            .is_some_and(|mask| *mask != 0)
                );
                require!(if output {
                    !fragment
                        && major == 3
                        && relative == 0xf0e40800
                        && position == Some(0)
                        && point_size.is_none_or(|r| r == 1)
                        && operand.index() != 0
                        && point_size != Some(operand.index())
                        && plan.outputs[operand.index()] != 0
                } else {
                    matches!(regtype(a[i]), 1 | 2) && (!fragment || regtype(a[i]) == 1)
                });
                if relative == 0xf0e40800 {
                    require!(!expand || flow[..depth].iter().any(|f| f.loop_end == Some(EndLoop)));
                    if (output || input)
                        && !flow[..depth]
                            .iter()
                            .any(|f| f.loop_values.is_some_and(|v| v[0] == 0))
                        && let Some(values) = flow[..depth]
                            .iter()
                            .rev()
                            .find(|f| f.loop_end == Some(EndLoop))
                            .and_then(|f| f.loop_values)
                    {
                        let declared: &[_] = if output { &plan.outputs } else { &plan.inputs };
                        require!(inst.expand_matrix().all(|row| register_span(
                            values,
                            row.operands[i].index(),
                            if output {
                                row.operands[i].mask()
                            } else if fragment {
                                row.read_mask(i, &sampler_types)
                            } else {
                                0 // Undelivered vertex input lanes retain defined defaults.
                            },
                            declared
                        )));
                    }
                } else {
                    require!(
                        !fragment
                            && relative & !0x00ff0000 == 0xb0000000
                            && scalar(relative)
                            && temp_written.address_readable(inst, relative)
                    );
                }
                require!(
                    i != 2
                        || op
                            .matrix()
                            .is_none_or(|(_, rows)| operand.index() + rows <= 2048)
                );
                // Validate modifiers/type separately from the dynamic register index.
                a[i] &= !0x27ff;
            }
            if op.executable() {
                executed = true;
                analysis_visits += cost as u64;
                require!(analysis_visits <= VISITS);
                visits[loop_depth] += cost as u64;
                require!(loop_count[..loop_depth].contains(&0) || visits[loop_depth] <= VISITS);
            }
            if let Some(predicate) = inst.predicate {
                let w = predicate.token;
                let swizzle = predicate.swizzle();
                let modifier = (w >> 24) & 15;
                require!(
                    !matches!(
                        op,
                        SetP | Call
                            | CallNz
                            | Ret
                            | Label
                            | Dcl
                            | Def
                            | DefI
                            | DefB
                            | Loop
                            | EndLoop
                            | Rep
                            | EndRep
                            | If
                            | IfC
                            | Else
                            | EndIf
                            | Break
                            | BreakC
                            | BreakP
                    ) && w & 0xf000ffff == 0xb0001000
                        && matches!(modifier, 0 | 13)
                        && (swizzle == 0xe4 || scalar(w))
                );
                let mut needed = 0;
                for k in 0..4 {
                    if inst.predicate_mask() & (1 << k) != 0 {
                        needed |= 1 << ((swizzle >> (2 * k)) & 3);
                    }
                }
                require!(defined_mask & needed == needed);
            }
            match op {
                Nop | Ret => {}
                Label => unreachable!(), // routine traversal never enters a label token.
                Call | CallNz => {
                    if expand {
                        seen.insert(inst.operands[0].index());
                    }
                    if op == CallNz {
                        let w = a[1];
                        require!(matches!((w >> 24) & 15, 0 | 13));
                        if regtype(w) == 14 {
                            require!(
                                w & 0xf000fff0 == 0xe0000800 && matches!((w >> 16) & 255, 0 | 0xe4)
                            );
                        } else {
                            require!(
                                w & 0xf000ffff == 0xb0001000
                                    && scalar(w)
                                    && defined_mask & (1 << ((w >> 16) & 3)) != 0
                            );
                        }
                        require!(depth < BRANCH_DEPTH);
                        flow[depth] = Flow {
                            dynamic: if fragment {
                                !uniform_controls.contains(&inst.offset)
                            } else {
                                regtype(a[1]) != 14
                            },
                            entry_defined: defined_mask,
                            entry_temp: temp_written,
                            condition: predication::condition(inst.operands[1]),
                            constant: predication::boolean(inst.operands[1], &boolean_values),
                            ..Flow::default()
                        };
                        temp_written.assume(flow[depth].condition);
                        depth += 1;
                    }
                }
                DefI => {
                    require!(
                        !executed
                            && a[0] & !15 == 0xf00f0000
                            && integer_defined & (1 << (a[0] & 15)) == 0
                    );
                    integer_defined |= 1 << (a[0] & 15);
                    integer_values[(a[0] & 15) as usize].copy_from_slice(&a[1..5]);
                }
                DefB => {
                    require!(
                        !executed
                            && a[0] & !15 == 0xe00f0800
                            && boolean_defined & (1 << (a[0] & 15)) == 0
                    );
                    boolean_defined |= 1 << (a[0] & 15);
                    boolean_values[(a[0] & 15) as usize] = Some(a[1] != 0);
                }
                Loop | Rep => {
                    require!(depth < BRANCH_DEPTH && loop_depth < LOOP_DEPTH);
                    let index = if op == Loop {
                        require!(a[0] == 0xf0e40800 && a[1] & !15 == 0xf0e40000);
                        (a[1] & 15) as usize
                    } else {
                        require!(a[0] & !15 == 0xf0e40000);
                        (a[0] & 15) as usize
                    };
                    let known = integer_defined & (1 << index) != 0;
                    require!(!known || integer_values[index][0] <= 255);
                    if op == Loop && known {
                        require!(
                            integer_values[index][1] <= 255
                                && (-128..=127).contains(&(integer_values[index][2] as i32))
                                && integer_values[index][3] == 0
                        );
                    }
                    flow[depth] = Flow {
                        loop_end: Some(if op == Loop { EndLoop } else { EndRep }),
                        dynamic: divergent_loops.contains(&inst.offset),
                        positive_loop: known && integer_values[index][0] > 0,
                        loop_values: known.then_some(integer_values[index]),
                        entry_defined: defined_mask,
                        entry_temp: temp_written,
                        ..Flow::default()
                    };
                    if (!known || integer_values[index][0] > 1)
                        && let Some(effects) = loop_effects.get(&inst.offset)
                    {
                        temp_written.invalidate(effects);
                    }
                    depth += 1;
                    loop_count[loop_depth] = if dynamic {
                        1
                    } else if !known {
                        0
                    } else {
                        u64::from(integer_values[index][0])
                    };
                    loop_depth += 1;
                    visits[loop_depth] = 0;
                }
                EndLoop | EndRep => {
                    require!(depth > 0 && flow[depth - 1].loop_end == Some(op));
                    let body = visits[loop_depth];
                    loop_depth -= 1;
                    visits[loop_depth] += body * loop_count[loop_depth];
                    require!(loop_count[..loop_depth].contains(&0) || visits[loop_depth] <= VISITS);
                    depth -= 1;
                    if flow[depth].loop_values.is_some_and(|v| v[0] == 0) {
                        defined_mask = flow[depth].entry_defined;
                        temp_written = flow[depth].entry_temp;
                    } else {
                        // Known positive counts prove body execution. Intersect
                        // fallthrough with every possible early exit.
                        defined_mask &= if flow[depth].positive_loop {
                            flow[depth].break_defined.unwrap_or(u32::MAX)
                        } else {
                            flow[depth].entry_defined
                        };
                        if !flow[depth].positive_loop {
                            temp_written.intersect(&flow[depth].entry_temp);
                        }
                        if let Some(exits) = flow[depth].break_temp {
                            temp_written.intersect(&exits);
                        }
                    }
                }
                Break => require!(loop_depth > 0),
                M4x4 | M4x3 | M3x4 | M3x3 | M3x2 => {
                    let (_, rows) = op.matrix().unwrap();
                    require!(
                        dest(a[0] & !0x00100000, stage, false)
                            && (a[0] >> 16) & 15 == (1 << rows) - 1
                            && arithmetic_source(a[1])
                            && source(a[2], false)
                            && matches!(regtype(a[2]), 0..=2)
                            && a[2] & 0x0fff0000 == 0x00e40000
                            && !(regtype(a[0]) == regtype(a[1]) && a[0] & 2047 == a[1] & 2047)
                    );
                    for row in 0..rows {
                        let w = a[2] + row as u32;
                        // Relative tails use the same guarded bank read as DP3/4.
                        require!(inst.operands[2].relative.is_some() || regnum(w, regtype(w)));
                    }
                }
                SinCos => {
                    require!(
                        dest(a[0], stage, false)
                            && regnum(a[0], 0)
                            && (a[0] >> 16) & 15 <= 3
                            && arithmetic_source(a[1])
                            && scalar(a[1])
                    );
                    if inst.count == 4 {
                        require!(
                            a[2] & !255 == 0xa0e40000 && a[3] & !255 == 0xa0e40000 && a[2] != a[3]
                        );
                    }
                }
                Pow => {
                    require!(
                        dest(a[0] & !0x00100000, stage, false)
                            && regnum(a[0], 0)
                            && !(regnum(a[2], 0) && a[2] & 31 == a[0] & 31)
                    );
                    for w in &a[1..=2] {
                        require!(arithmetic_source(*w) && scalar(*w));
                    }
                }
                Crs => {
                    require!(
                        dest(a[0] & !0x00100000, stage, false)
                            && regnum(a[0], 0)
                            && a[0] & 0x00080000 == 0
                    );
                    for w in &a[1..=2] {
                        require!(
                            arithmetic_source(*w)
                                && (w >> 16) & 255 == 0xe4
                                && !(regnum(*w, 0) && w & 31 == a[0] & 31)
                        );
                    }
                }
                Sgn => {
                    require!(
                        !fragment
                            && dest(a[0] & !0x00100000, stage, false)
                            && arithmetic_source(a[1])
                            && (inst.count == 2
                                || (a[2] & !31 == 0x80e40000
                                    && a[3] & !31 == 0x80e40000
                                    && a[2] != a[3]))
                    );
                }
                MovA => {
                    require!(
                        !fragment
                            && a[0] & 0xfff0ffff == 0xb0000000
                            && a[0] & 0xf0000 != 0
                            && arithmetic_source(a[1])
                    );
                }
                SetP => {
                    require!(
                        a[0] & 0xfff0ffff == 0xb0001000
                            && a[0] & 0xf0000 != 0
                            && arithmetic_source(a[1])
                            && arithmetic_source(a[2])
                    );
                    defined_mask |= (a[0] >> 16) & 15;
                }
                Mov | Add | Sub | Mad | Mul | Rcp | Rsq | Dp3 | Dp4 | Min | Max | Slt | Sge
                | Exp | Log | Lit | Dst | Lrp | Frc | Abs | ExpP | LogP | Cmp | Dp2Add => {
                    require!(dest(a[0] & !0x00100000, stage, false));
                    for w in &a[1..inst.count] {
                        require!(arithmetic_source(*w));
                    }
                    if matches!(op, Rcp | Rsq | Exp | ExpP | Log | LogP) {
                        require!(
                            scalar(a[1])
                                || (op == Rsq
                                    && previous_dp3.is_some_and(|r| a[1] == 0x80e40000 | r))
                        );
                    }
                    if op == Dp2Add {
                        require!(scalar(a[3]));
                    }
                }
                Nrm => {
                    require!(
                        dest(a[0] & !0x00100000, stage, false)
                            && regnum(a[0], 0)
                            && matches!(inst.operands[0].mask(), 7 | 15)
                            && arithmetic_source(a[1])
                            && !(regnum(a[1], 0) && a[0] & 2047 == a[1] & 2047)
                    );
                }
                Dsx | Dsy => {
                    require!(
                        fragment
                            && (!regnum(a[1], 0) || !flow[..depth].iter().any(|f| f.dynamic))
                            && dest(a[0] & !0x00100000, stage, false)
                            && source(a[1], false)
                            && (!inst.predicated()
                                || !regnum(a[1], 0)
                                || uniform_controls.contains(&inst.offset))
                    );
                }
                TexKill => {
                    require!(
                        fragment
                            && (a[0] & !31 == 0x800f0000
                                || (major == 2 && a[0] & !7 == 0x900f0000))
                    );
                }
                TexLd | TexLdd | TexLdl => {
                    require!(
                        (fragment || major == 3 && op == TexLdl)
                            && dest(a[0], stage, false)
                            && source(a[1], false)
                            && source(a[2], true)
                            && (op != TexLd
                                || !inst.predicated()
                                || !regnum(a[1], 0)
                                || uniform_controls.contains(&inst.offset))
                    );
                    if fragment && op == TexLd && regnum(a[1], 0) {
                        require!(!flow[..depth].iter().any(|f| f.dynamic));
                    }
                    if op == TexLdl {
                        require!(regnum(a[0], 0));
                    }
                    if !fragment {
                        let sampler = inst.operands[2].index();
                        require!(sampler < 4 && sampler_types[sampler] != 0);
                    }
                    if op == TexLdd {
                        require!(source(a[3], false) && source(a[4], false));
                    }
                }
                Def => {
                    require!(!executed && dest(a[0], stage, true));
                    let index = (a[0] & 2047) as usize;
                    require!(index < crate::ports::constants(stage, major));
                    require!(definitions[index / 32] & (1 << (index % 32)) == 0);
                    definitions[index / 32] |= 1 << (index % 32);
                    for w in &a[1..5] {
                        require!(w & 0x7f800000 != 0x7f800000);
                    }
                }
                Dcl => {
                    let modifiers = if fragment && regtype(a[1]) == 1 {
                        0x00400000
                    } else {
                        0
                    };
                    require!(a[1] & (0x8ff0e000 & !modifiers) == 0x80000000 && a[1] & 0xf0000 != 0);
                    if regtype(a[1]) == 17 {
                        let mask = (a[1] >> 16) & 15;
                        require!(fragment && !executed && a[0] == 0x80000000);
                        if a[1] == 0x900f1001 {
                            require!(!vface_declared);
                            vface_declared = true;
                        } else {
                            require!(vpos_mask == 0 && a[1] & 2047 == 0 && mask & !3 == 0);
                            vpos_mask = mask;
                        }
                    } else if regnum(a[1], 10) {
                        require!(
                            (fragment || major == 3 && inst.operands[1].index() < 4)
                                && matches!(
                                    a[0],
                                    0x90000000 | 0x98000000 | 0xa0000000 | 0xa8000000
                                )
                                && a[1] & 0xf0000 == 0xf0000
                        );
                        sampler_types[inst.operands[1].index()] = sampler_dimension(a[0]);
                    } else {
                        let usage = a[0] & 31;
                        require!(
                            a[0] & 0xfff0ffe0 == 0x80000000
                                && usage < 14
                                && (regnum(a[1], 1) || (!fragment && regnum(a[1], 6)))
                        );
                    }
                }
                If | IfC | BreakC | BreakP => {
                    if matches!(op, IfC | BreakC) {
                        require!(arithmetic_source(a[0]) && arithmetic_source(a[1]));
                        for w in &a[..2] {
                            if regtype(*w) == 17 && w & 2047 == 1 {
                                continue;
                            }
                            require!(scalar(*w));
                        }
                    } else {
                        require!(matches!((a[0] >> 24) & 15, 0 | 13));
                        if op == If && regtype(a[0]) == 14 {
                            require!(
                                a[0] & 0xf000fff0 == 0xe0000800
                                    && matches!((a[0] >> 16) & 255, 0 | 0xe4)
                            );
                        } else {
                            require!(
                                a[0] & 0xf000ffff == 0xb0001000
                                    && scalar(a[0])
                                    && defined_mask & (1 << ((a[0] >> 16) & 3)) != 0
                            );
                        }
                    }
                    if matches!(op, BreakC | BreakP) {
                        require!(loop_depth > 0);
                    } else {
                        require!(depth < BRANCH_DEPTH);
                        flow[depth] = Flow {
                            dynamic: if fragment {
                                !uniform_controls.contains(&inst.offset)
                            } else if op == IfC {
                                !inst.uniform_comparison()
                            } else {
                                regtype(a[0]) != 14
                            },
                            entry_temp: temp_written,
                            entry_defined: defined_mask,
                            condition: if op == If {
                                predication::condition(inst.operands[0])
                            } else {
                                0
                            },
                            constant: if op == If {
                                predication::boolean(inst.operands[0], &boolean_values)
                            } else {
                                inst.literal_comparison(|r| plan.literals.get(&r).copied())
                            },
                            ..Flow::default()
                        };
                        temp_written.assume(flow[depth].condition);
                        depth += 1;
                    }
                }
                Else => {
                    require!(
                        depth > 0
                            && flow[depth - 1].loop_end.is_none()
                            && !flow[depth - 1].seen_else
                    );
                    let frame = &mut flow[depth - 1];
                    frame.seen_else = true;
                    frame.then_temp = temp_written;
                    temp_written = frame.skipped_temp();
                    frame.then_defined = defined_mask;
                    defined_mask = frame.entry_defined;
                }
                EndIf => {
                    require!(depth > 0 && flow[depth - 1].loop_end.is_none());
                    depth -= 1;
                    let frame = flow[depth];
                    let other_defined = if frame.seen_else {
                        frame.then_defined
                    } else {
                        frame.entry_defined
                    };
                    let other_temp = if frame.seen_else {
                        frame.then_temp
                    } else {
                        frame.skipped_temp()
                    };
                    match frame.constant {
                        Some(value) if value == frame.seen_else => {
                            defined_mask = other_defined;
                            temp_written = other_temp;
                        }
                        Some(_) => {}
                        None => {
                            defined_mask &= other_defined;
                            temp_written.intersect(&other_temp);
                        }
                    }
                }
                _ => {
                    return Err(Error {
                        offset: inst.offset,
                        kind: ErrorKind::Opcode,
                    });
                }
            }
            // SVGA's GL producers copy partially populated vectors to varyings.
            // Only initialized lanes are emitted; linkage checks their consumers.
            let mut emitted = inst;
            if !fragment
                && major == 3
                && op == Mov
                && inst.operands[0].kind() == 6
                && inst.operands[0].relative.is_none()
                && position != Some(inst.operands[0].index())
                && point_size != Some(inst.operands[0].index())
                && inst.operands[1].kind() == 0
            {
                let mut mask = 0;
                for lane in 0..4 {
                    let mut component = inst;
                    component.operands[0].token =
                        (inst.operands[0].token & !0xf0000) | (1 << (16 + lane));
                    if inst.operands[0].mask() & (1 << lane) != 0
                        && temp_written.readable(component, 1, &sampler_types)
                    {
                        mask |= 1 << lane;
                    }
                }
                let mask = varyings.copy(inst, mask);
                emitted.operands[0].token =
                    (inst.operands[0].token & !0xf0000) | (u32::from(mask) << 16);
                if mask != inst.operands[0].mask() {
                    temp_written.invalidate_output(inst);
                }
            }
            require!(emitted.expand_matrix().all(|row| {
                crate::ports::valid(row, stage, major)
                    && row.operands[..row.count]
                        .iter()
                        .enumerate()
                        .all(|(index, operand)| {
                            !row.is_source(index)
                                || operand.kind() != 0
                                || (row.op == Sgn && index >= 2)
                                || (operand.index() < 32
                                    && temp_written.readable(row, index, &sampler_types))
                        })
            }));
            if matches!(op, Break | BreakC | BreakP) {
                let frame = flow[..depth]
                    .iter_mut()
                    .rev()
                    .find(|f| f.loop_end.is_some())
                    .unwrap();
                frame.break_defined = Some(frame.break_defined.unwrap_or(u32::MAX) & defined_mask);
                let mut exit = temp_written;
                if op == BreakP {
                    let condition = predication::condition(inst.operands[0]);
                    exit.assume(condition);
                    temp_written.assume(predication::opposite(condition));
                }
                if let Some(exits) = frame.break_temp.as_mut() {
                    exits.intersect(&exit);
                } else {
                    frame.break_temp = Some(exit);
                }
            }
            if inst.writes() && regtype(a[0]) == 9 {
                require!(fragment && a[0] & !0x00100000 == 0x900f0800);
                for w in &a[1..inst.count] {
                    require!(scalar(*w));
                }
                if major == 2 {
                    require!(
                        depth_writes == 1
                            && depth == 0
                            && code[routines.main.clone()]
                                .iter()
                                .any(|i| i.offset == inst.offset)
                    );
                }
            }
            temp_written.record(emitted);
            previous_dp3 = if op == Dp3 && a[0] & !31 == 0x800f0000 && !inst.predicated() {
                Some(a[0] & 31)
            } else {
                None
            };
        }
        if depth != 0 {
            return Err(Error {
                offset: *end,
                kind: ErrorKind::Flow,
            });
        }
        if expand {
            varyings.defined = temp_written.output_masks();
            if output_depth && !temp_written.depth_written() {
                return Err(Error {
                    offset: *end,
                    kind: ErrorKind::Domain,
                });
            }
            main_visits = visits[0];
        }
    }
    if fragment && main_visits + u64::from(crate::gradient::cost(code)) > VISITS {
        return Err(Error {
            offset: *end,
            kind: ErrorKind::Budget,
        });
    }
    Ok(())
}
