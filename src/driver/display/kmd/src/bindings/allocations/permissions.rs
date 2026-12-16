//! Process grants follow all device opens, including shared-resource survivors.
use super::*;
use crate::protocol::node::Node;
use crate::{
    bindings::execution::Owner,
    protocol::{registers::*, svga::Command},
};

#[derive(Clone, Copy)]
enum Operation {
    Owner,
    Grant(u32),
}

fn encode(
    a: &Allocation,
    process: u32,
    operation: Operation,
    out: &mut [u8],
) -> Result<usize, NTSTATUS> {
    let mut used = 0;
    for (kind, id) in [
        Some((OBJECT_MOB, a.mob.id)),
        a.surface.as_ref().map(|s| (OBJECT_SURFACE, s.id)),
    ]
    .into_iter()
    .flatten()
    {
        let command = match operation {
            Operation::Owner => Command::Owner { kind, id, process },
            Operation::Grant(access) => Command::Grant {
                kind,
                id,
                process,
                access,
            },
        };
        used += command.encode(&mut out[used..]).ok_or(THUFUR_INVALID)?;
    }
    Ok(used)
}

/// # Safety
/// The transaction mutex retains the allocation's complete live open list.
unsafe fn access(a: &Allocation, process: u32, excluding: &[HANDLE]) -> u32 {
    // SAFETY: Only the transaction owner can change or unlink these nodes.
    unsafe {
        let mut value = ACCESS_NONE;
        let mut p = *a.opens.get();
        while !p.is_null() {
            if (*p).process == process && !excluding.contains(&p.cast()) {
                value |= (*p).access;
            }
            p = *(*p).next.get();
        }
        value
    }
}

fn submit(
    execution: &Owner,
    a: &Allocation,
    process: u32,
    operation: Operation,
) -> Result<(), NTSTATUS> {
    let result = (|| {
        execution.internal_wait(execution.internal(0, |out| encode(a, process, operation, out))?)
    })();
    if result.is_err() {
        execution.fail_global_objects();
    }
    result
}

/// # Safety
/// The allocation transaction retains all open nodes and their immutable parents.
pub(super) unsafe fn validate(pending: &[*mut Open], creating: bool) -> Result<(), NTSTATUS> {
    // SAFETY: The PASSIVE mutex excludes changes to owners and open lists.
    unsafe {
        for &p in pending {
            let a = &*(*p).allocation;
            let owner = *a.owner.get();
            if a.surface.is_some()
                && (owner.is_none() && !creating
                    || creating && owner.is_some_and(|tag| tag != (*p).process))
            {
                return Err(THUFUR_INVALID);
            }
        }
        Ok(())
    }
}

/// # Safety
/// The allocation transaction retains the nodes while permissions retire.
pub(super) unsafe fn open(execution: &Owner, pending: &[*mut Open]) -> Result<(), NTSTATUS> {
    // SAFETY: Metadata is immutable; only this mutex owner mutates the lists.
    unsafe {
        for (index, &p) in pending.iter().enumerate() {
            let a = &*(*p).allocation;
            let process = (*p).process;
            if (*a.owner.get()).is_none() {
                surfaces::define_owned(execution, a, |out| {
                    encode(a, process, Operation::Owner, out)
                })?;
                *a.owner.get() = Some(process);
            }
            let duplicate = pending[..index]
                .iter()
                .any(|&old| (*old).allocation == (*p).allocation && (*old).process == process);
            if *a.owner.get() != Some(process) && !duplicate {
                let before = access(a, process, &[]);
                let after = pending.iter().fold(before, |value, &next| {
                    if (*next).allocation == (*p).allocation && (*next).process == process {
                        value | (*next).access
                    } else {
                        value
                    }
                });
                if before != after {
                    submit(execution, a, process, Operation::Grant(after))?;
                }
            }
        }
        for &p in pending {
            let head = (*(*p).allocation).opens.get();
            *(*p).next.get() = *head;
            *head = p;
        }
        Ok(())
    }
}

/// # Safety
/// All close handles have passed duplicate/device validation and remain retained.
pub(super) unsafe fn close(execution: &Owner, rows: &[HANDLE]) -> Result<(), NTSTATUS> {
    // SAFETY: The mutex retains every list node until all revocations succeed.
    unsafe {
        if !execution.with(Node::Render, |s| s.host_state_lost()) {
            for (index, handle) in rows.iter().enumerate() {
                let p = handle.cast::<Open>();
                let a = &*(*p).allocation;
                let process = (*p).process;
                if *a.owner.get() == Some(process)
                    || rows[..index].iter().any(|old| {
                        let old = old.cast::<Open>();
                        (*old).allocation == (*p).allocation && (*old).process == process
                    })
                {
                    continue;
                }
                let before = access(a, process, &[]);
                let after = access(a, process, rows);
                if before != after {
                    submit(execution, a, process, Operation::Grant(after))?;
                }
            }
        }
        for handle in rows {
            let p = handle.cast::<Open>();
            let mut link = (*(*p).allocation).opens.get();
            while *link != p {
                link = (*(*link)).next.get();
            }
            *link = *(*p).next.get();
        }
        Ok(())
    }
}

/// # Safety
/// Creation holds the transaction mutex; Level Three excludes DDIs during replay.
pub(in crate::bindings::allocations) unsafe fn encode_restore(
    a: &Allocation,
    out: &mut [u8],
) -> Result<usize, NTSTATUS> {
    // SAFETY: Owners and the live open list cannot change during encoding.
    unsafe {
        let Some(owner) = *a.owner.get() else {
            return if (*a.opens.get()).is_null() {
                Ok(0)
            } else {
                Err(THUFUR_UNSUCCESSFUL)
            };
        };
        let mut used = encode(a, owner, Operation::Owner, out)?;
        let head = *a.opens.get();
        let mut p = head;
        while !p.is_null() {
            let process = (*p).process;
            let mut old = head;
            let mut duplicate = process == owner;
            while old != p {
                duplicate |= (*old).process == process;
                old = *(*old).next.get();
            }
            if !duplicate {
                used += encode(
                    a,
                    process,
                    Operation::Grant(access(a, process, &[])),
                    &mut out[used..],
                )?;
            }
            p = *(*p).next.get();
        }
        Ok(used)
    }
}
