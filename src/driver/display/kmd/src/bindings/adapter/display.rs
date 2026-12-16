//! Copied display MMIO access, independent of the mutable execution owner.
use super::*;
use crate::protocol::display::Mode;

#[derive(Clone, Copy)]
pub(in crate::bindings) struct DisplayPort {
    registers: RegisterView,
    sources: u32,
    segment: u64,
}

impl Adapter {
    pub(in crate::bindings) fn display_port(&self) -> Result<DisplayPort, NTSTATUS> {
        let sources = self.registers.read(REG_DISPLAY_SOURCES);
        if sources == 0 || sources > u64::from(MAX_DISPLAYS) {
            return Err(THUFUR_INVALID);
        }
        Ok(DisplayPort {
            registers: RegisterView(self.registers.base),
            sources: sources as u32,
            segment: self.bytes,
        })
    }
}

impl DisplayPort {
    /// # Safety
    /// The mapping and input RAM remain pinned; WDDM serializes pointer DDIs.
    pub unsafe fn cursor_shape(self, physical: u64) -> Result<(), NTSTATUS> {
        self.registers.write(REG_CURSOR_SHAPE, physical);
        if self.registers.read(REG_CURSOR_SHAPE) == RESULT_OK {
            Ok(())
        } else {
            Err(THUFUR_INVALID)
        }
    }

    /// Shows `surface` as window head `head`, in one register write that no
    /// other issuer's arguments can tear.
    ///
    /// # Safety
    /// The mapping is live.
    pub unsafe fn window_surface(self, head: u32, surface: u32) {
        self.registers.write(
            REG_WINDOW_SURFACE,
            u64::from(head) << 32 | u64::from(surface),
        );
    }

    /// # Safety
    /// The mapping is live; WDDM excludes shape and other position callbacks.
    pub unsafe fn cursor_position(self, source: u32, x: i32, y: i32, visible: bool) {
        self.registers.write(
            REG_CURSOR_POSITION,
            u64::from(x as u32) | (u64::from(y as u32) << 32),
        );
        self.registers.write(
            REG_CURSOR_CONTROL,
            u64::from(source) | (u64::from(visible) << 32),
        );
    }

    /// # Safety
    /// Both nodes and display callbacks are gated at PASSIVE_LEVEL.
    pub unsafe fn capture(self, memory: &mut Memory) {
        let r = self.registers;
        let mut visible = 0u64;
        for source in 0..self.sources {
            let base = self.source(source).unwrap();
            memory.write(
                source as usize * 16,
                &r.read(base + DISPLAY_MODE).to_le_bytes(),
            );
            memory.write(
                source as usize * 16 + 8,
                &r.read(base + DISPLAY_PITCH).to_le_bytes(),
            );
            visible |= u64::from(r.read(base + DISPLAY_VISIBLE) != 0) << source;
            memory.write(
                264 + source as usize * 8,
                &r.read(base + DISPLAY_PENDING).to_le_bytes(),
            );
        }
        memory.write(256, &visible.to_le_bytes());
        memory.write(392, &r.read(REG_CURSOR_POSITION).to_le_bytes());
        memory.write(400, &r.read(REG_CURSOR_CONTROL).to_le_bytes());
    }

    /// # Safety
    /// Freshly negotiated channels are idle and the snapshot stays pinned.
    pub unsafe fn restore(self, memory: &Memory) -> Result<(), NTSTATUS> {
        let mask = (1u32 << self.sources) - 1;
        // SAFETY: Admission and synchronized IRQs remain closed throughout D0.
        unsafe {
            self.set_modes(mask, memory.physical)?;
        }
        let visible =
            u64::from_le_bytes(memory.bytes()[256..264].try_into().unwrap()) as u32 & mask;
        if visible != 0 {
            // SAFETY: The D0 gate owns all command registers and display state.
            unsafe {
                self.visibility(visible, true)?;
            }
        }
        if mask & !visible != 0 {
            // SAFETY: Disabled sources retain the same pinned mode snapshot.
            unsafe {
                self.visibility(mask & !visible, false)?;
            }
        }
        for source in 0..self.sources {
            let at = 264 + source as usize * 8;
            let address = u64::from_le_bytes(memory.bytes()[at..at + 8].try_into().unwrap());
            if address & 1 != 0 {
                // SAFETY: The saved address is validated against its restored mode.
                unsafe {
                    self.flip(source, address & !1)?;
                }
            }
        }
        self.registers.write(
            REG_CURSOR_POSITION,
            u64::from_le_bytes(memory.bytes()[392..400].try_into().unwrap()),
        );
        self.registers.write(
            REG_CURSOR_CONTROL,
            u64::from_le_bytes(memory.bytes()[400..408].try_into().unwrap()),
        );
        Ok(())
    }

    pub fn sources(self) -> u32 {
        self.sources
    }

    /// # Safety
    /// The owning adapter mapping remains pinned through this call.
    pub unsafe fn auto_resize(self) -> bool {
        self.registers.read(REG_DISPLAY_AUTO_RESIZE) != 0
    }

    /// # Safety
    /// The owning adapter mapping remains pinned through this call.
    pub unsafe fn preferred(self, source: u32) -> Result<Option<Mode>, NTSTATUS> {
        Ok(Mode::decode(
            self.registers
                .read(self.source(source)? + DISPLAY_PREFERRED),
        ))
    }

    /// # Safety
    /// The owning adapter mapping remains pinned through this call.
    pub unsafe fn mode(self, source: u32) -> Result<Option<Mode>, NTSTATUS> {
        Ok(Mode::decode(
            self.registers.read(self.source(source)? + DISPLAY_MODE),
        ))
    }

    /// # Safety
    /// The mapping is pinned and bugcheck excludes normal command issuers.
    pub unsafe fn system(self, source: u32) -> Result<(), NTSTATUS> {
        self.source(source)?;
        self.registers.write(REG_ARG0, u64::from(source));
        self.registers.write(REG_COMMAND, CMD_SYSTEM_DISPLAY);
        match self.registers.read(REG_RESULT) {
            RESULT_OK => Ok(()),
            _ => Err(THUFUR_UNSUCCESSFUL),
        }
    }

    fn source(self, id: u32) -> Result<u64, NTSTATUS> {
        (id < self.sources)
            .then_some(REG_DISPLAY_BASE + u64::from(id) * DISPLAY_STRIDE)
            .ok_or(THUFUR_INVALID)
    }

    /// # Safety
    /// The owning adapter mapping remains pinned through this call. WDDM
    /// serializes mode changes with this source's DIRQL address update.
    pub unsafe fn flip(self, source: u32, address: u64) -> Result<(), NTSTATUS> {
        let base = self.source(source)?;
        let mode = Mode::decode(self.registers.read(base + DISPLAY_MODE)).ok_or(THUFUR_INVALID)?;
        if !mode.primary(
            self.registers.read(base + DISPLAY_PITCH),
            address,
            self.segment,
        ) {
            return Err(THUFUR_INVALID);
        }
        self.registers.write(base + DISPLAY_PENDING, address | 1);
        Ok(())
    }

    /// # Safety
    /// The owning adapter mapping remains pinned through this call.
    pub unsafe fn scanline(self, source: u32) -> Result<(u32, bool), NTSTATUS> {
        let base = self.source(source)?;
        if self.registers.read(base + DISPLAY_MODE) == 0 {
            return Err(THUFUR_INVALID);
        }
        let value = self.registers.read(base + DISPLAY_SCANLINE);
        Ok((value as u32, value >> 63 != 0))
    }

    /// # Safety
    /// The owning mapping is live. ISR synchronization excludes mask writers.
    pub unsafe fn vsync(self, enabled: bool) {
        self.registers.write(
            REG_VSYNC_MASK,
            if enabled { (1 << self.sources) - 1 } else { 0 },
        );
        if !enabled {
            self.registers.write(REG_IRQ_STATUS, u64::from(IRQ_VSYNC));
        }
    }

    /// # Safety
    /// The owning mapping is live through the atomic snapshot read.
    pub unsafe fn effective(self, source: u32) -> Result<u64, NTSTATUS> {
        Ok(self
            .registers
            .read(self.source(source)? + DISPLAY_EFFECTIVE))
    }

    /// # Safety
    /// The PASSIVE control lease owns all command arguments, with older DMA
    /// retired and reset, context and root command issuers excluded.
    pub unsafe fn set_modes(self, mask: u32, table: u64) -> Result<(), NTSTATUS> {
        if mask == 0 || mask >> self.sources != 0 || table == 0 || table & 7 != 0 {
            return Err(THUFUR_INVALID);
        }
        self.registers.write(REG_ARG0, table);
        self.registers.write(REG_ARG1, u64::from(mask));
        self.registers.write(REG_ARG2, 0);
        self.registers.write(REG_ARG3, 0);
        self.registers.write(REG_COMMAND, CMD_SET_MODES);
        match self.registers.read(REG_RESULT) {
            RESULT_OK => Ok(()),
            RESULT_BUSY => Err(THUFUR_BUSY),
            _ => Err(THUFUR_INVALID),
        }
    }

    /// # Safety
    /// The PASSIVE control lease excludes other argument/command issuers.
    pub unsafe fn visibility(self, mask: u32, visible: bool) -> Result<(), NTSTATUS> {
        if mask == 0 || mask >> self.sources != 0 {
            return Err(THUFUR_INVALID);
        }
        self.registers.write(REG_ARG0, u64::from(mask));
        self.registers.write(REG_ARG1, u64::from(visible));
        self.registers.write(REG_ARG2, 0);
        self.registers.write(REG_ARG3, 0);
        self.registers.write(REG_COMMAND, CMD_DISPLAY_VISIBILITY);
        match self.registers.read(REG_RESULT) {
            RESULT_OK => Ok(()),
            RESULT_BUSY => Err(THUFUR_BUSY),
            _ => Err(THUFUR_UNSUCCESSFUL),
        }
    }
}
