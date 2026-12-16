//! A board's own devices. The ARM board places its interrupt controller,
//! UART, RTC and GED at fixed bases, where they describe themselves to the
//! firmware; the PC has its chipsets' functions and the ISA devices at their
//! ports; and both have flash, fw_cfg, the battery and the TPM's interface.
pub mod battery;
pub mod dma;
pub mod fw_cfg;
pub mod ged;
pub mod gic;
pub mod hpet;
pub mod i8042;
pub mod ich9;
pub mod ioapic;
pub mod pflash;
pub mod pic;
pub mod piix;
pub mod pit;
pub mod pl011;
pub mod pl031;
pub mod power;
pub mod rtc;
pub mod tpm_tis;
pub mod uart;
