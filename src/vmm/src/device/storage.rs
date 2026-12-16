//! Disk and optical controllers over the shared command layers: ATA between
//! AHCI and PIIX IDE, SCSI and MMC behind ATAPI, and the per-drive I/O thread
//! that runs their commands; and the floppy disk controller.
pub mod ahci;
pub mod ata;
pub mod fdc;
pub mod ide;
pub mod scsi;
pub mod worker;

/// The firmware revision drives report in IDENTIFY and INQUIRY, fixed so that
/// a new release changes nothing a guest sees of its drives.
const FIRMWARE_REVISION: &str = "0.1.0";
