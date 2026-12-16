//! Windows test mode, which Thufur's test-signed drivers need until Microsoft
//! signs them. An image whose drivers carry `test.cer` is test-signed, and
//! installing it where Windows does not yet load test-signed drivers turns
//! test signing on, with the consent the image's question asks for: the
//! host restarts the machine with Secure Boot off, which `bcdedit` needs
//! for the change, the service sets test signing at that start and restarts
//! Windows, and at the next start installs the drivers. BitLocker protection
//! is suspended across those restarts, since both change what the TPM
//! measures. On a PC that still has the VGA adapter, the host's restart also
//! brings the display adapter the drivers need, which uninstalling keeps.
//!
//! What the install changed waits under [`RECORD`], and uninstalling reverts
//! exactly that: the certificate it trusted, test signing if it set it, and
//! Secure Boot if it was on. Installing an image without `test.cer` over a
//! test-mode install reverts the same way; once attestation-signed drivers
//! ship, that revert is all of this module that stays.
mod certificates;
mod host;

use super::{
    install, power,
    system::{self, Value, wide},
};
use crate::{protocol::message::FirmwareSetting, text::Text};
use certificates::{distrust, trust};
use host::Host;
use std::{path::Path, process::Command, thread, time::Duration};
use windows_sys::Win32::{
    Devices::DeviceAndDriverInstallation::SetupSetNonInteractiveMode,
    System::RemoteDesktop::{
        WTS_CURRENT_SERVER_HANDLE, WTSGetActiveConsoleSessionId, WTSSendMessageW,
    },
    UI::WindowsAndMessaging::{MB_ICONINFORMATION, MB_OK, MB_SETFOREGROUND, MB_TOPMOST},
};

/// What the install changed, beside the agent's own state.
const RECORD: &str = r"SOFTWARE\Thufur\Guest Tools\Test Mode";
/// The certificate a test-signed image's drivers carry, its only mark.
const CERTIFICATE: &str = "test.cer";
/// Where the install keeps the drivers for the service, which installs them
/// after the image has gone.
const DRIVERS: &str = "drivers";

/// What the install changed, as [`RECORD`] holds it.
#[derive(Debug, Default, Eq, PartialEq)]
struct Record {
    /// The thumbprint of the certificate it trusted, the image's latest.
    certificate: String,
    /// Secure Boot was on, and it had the host turn it off.
    secure_boot: bool,
    /// It set test signing.
    signing: bool,
    /// The service has yet to finish installing the drivers.
    pending: bool,
}

impl Record {
    fn read() -> Option<Self> {
        let flag = |name| system::number(RECORD, name) == Some(1);
        let certificate = system::get(RECORD, "Certificate")?.pop()?;
        Some(Self {
            certificate,
            secure_boot: flag("SecureBoot"),
            signing: flag("TestSigning"),
            pending: flag("Pending"),
        })
    }

    fn write(&self) -> Result<(), String> {
        system::set(RECORD, "Certificate", Value::Text(&self.certificate))
            .and_then(|()| {
                for (name, on) in [
                    ("SecureBoot", self.secure_boot),
                    ("TestSigning", self.signing),
                    ("Pending", self.pending),
                ] {
                    system::set(RECORD, name, Value::Number(on.into()))?;
                }
                Ok(())
            })
            .map_err(|error| error.to_string())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Next {
    /// Test signing is on: install the drivers.
    Drivers,
    /// The host changes the setting first.
    Host(FirmwareSetting),
    /// Test signing is set for the next start.
    Restart,
}

/// What an install or uninstall leaves to do once it has said what it did.
pub(super) struct Plan {
    /// Whether the image's drivers install now.
    pub drivers: bool,
    then: Then,
    /// The host, connected and willing, when what follows needs it.
    host: Option<Host>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Then {
    Nothing,
    /// The host restarts the machine with the setting changed.
    Host(FirmwareSetting),
    /// Windows restarts to take test signing.
    Restart,
    /// Test signing goes away at the next restart.
    OffAtRestart,
}

impl Plan {
    /// The image's drivers install now, and nothing follows.
    const DRIVERS_NOW: Self = Self {
        drivers: true,
        then: Then::Nothing,
        host: None,
    };

    fn then(drivers: bool, then: Then) -> Self {
        Self {
            drivers,
            then,
            host: None,
        }
    }

    /// Connects to the host where what follows needs it, so that the note
    /// says what will happen. The agent's service must not hold the
    /// carrier meanwhile.
    pub fn ready(&mut self) {
        if matches!(self.then, Then::Host(_)) {
            self.host = Host::connect();
        }
    }

    /// Whether Windows shuts down or restarts at once.
    pub fn restarts(&self) -> bool {
        match self.then {
            Then::Host(_) => self.host.is_some(),
            Then::Restart => true,
            Then::Nothing | Then::OffAtRestart => false,
        }
    }

    /// What the result says of what follows: where the host cannot change
    /// the setting, how the user does.
    pub fn note(&self) -> Option<&'static str> {
        let text = match (self.then, self.host.is_some()) {
            (Then::Nothing, _) => return None,
            (Then::Host(FirmwareSetting::SecureBoot(false)), true) => Text::ShutDownForSecureBoot,
            (Then::Host(FirmwareSetting::SecureBoot(true)), true) => {
                Text::ShutDownForSecureBootBack
            }
            (Then::Host(FirmwareSetting::SecureBoot(false)), false) => Text::TurnOffSecureBoot,
            (Then::Host(FirmwareSetting::SecureBoot(true)), false) => Text::TurnOnSecureBoot,
            (Then::Host(FirmwareSetting::ThufurDisplay { .. }), true) => Text::ShutDownForDisplay,
            (Then::Host(FirmwareSetting::ThufurDisplay { .. }), false) => Text::ChangeDisplay,
            (Then::Restart, _) => Text::RestartForSigning,
            (Then::OffAtRestart, _) => Text::TestModeOffAtRestart,
        };
        Some(text.get())
    }

    /// Carries out what follows; false when the host, once ready, did not.
    pub fn finish(self) -> bool {
        match (self.then, self.host) {
            (Then::Host(setting), Some(host)) => host.restart(setting),
            (Then::Restart, _) => {
                power::shut_down(true);
                true
            }
            _ => true,
        }
    }
}

/// The question's paragraph on test mode, when installing the image's
/// `drivers` here would turn it on.
pub(super) fn consent(drivers: &Path) -> Option<String> {
    if !drivers.join(CERTIFICATE).exists() || test_signing() {
        return None;
    }
    let secure_boot = secure_boot();
    let mut steps = vec![Text::TestModeSigning, Text::TestModeBitLocker];
    if secure_boot {
        steps.insert(0, Text::TestModeSecureBoot);
    }
    steps.push(match secure_boot {
        true => Text::TestModeRestartTwice,
        false => Text::TestModeRestartOnce,
    });
    let mut text = Text::TestModeIntro.get().to_string();
    for step in steps {
        text.push_str("\n\u{2022} ");
        text.push_str(step.get());
    }
    for paragraph in [
        Text::TestModeGames,
        match secure_boot {
            true => Text::TestModeRevertSecureBoot,
            false => Text::TestModeRevert,
        },
    ] {
        text.push_str("\n\n");
        text.push_str(paragraph.get());
    }
    Some(text)
}

/// Readies test mode for the image's `drivers`, which the agent installed in
/// `target`: a test-signed image's certificate is trusted, and where Windows
/// does not load test-signed drivers yet, what it takes is recorded and set
/// in motion. An image that is not test-signed reverts an earlier test-mode
/// install.
pub(super) fn install(drivers: &Path, target: &Path) -> Result<Plan, String> {
    let certificate = drivers.join(CERTIFICATE);
    if !certificate.exists() {
        return revert();
    }
    let mut record = Record::read().unwrap_or_default();
    let thumbprint =
        trust(&certificate).map_err(|error| Text::TrustCertificateFailed.with(&[&error]))?;
    // Only the image's own certificate stays trusted, so that a replaced
    // signing key loses its trust with the next update.
    let replaced = std::mem::replace(&mut record.certificate, thumbprint);
    if !replaced.is_empty() && replaced != record.certificate {
        distrust(&replaced)?;
    }
    record.pending = !test_signing() || install::replaceable_display();
    record.write()?;
    if !record.pending {
        return Ok(Plan::DRIVERS_NOW);
    }
    // The service installs the drivers from here once the image has gone.
    let copy = target.join(DRIVERS);
    let copied = std::fs::create_dir_all(&copy).and_then(|()| {
        for entry in std::fs::read_dir(drivers)? {
            let from = entry?.path();
            let to = copy.join(from.file_name().unwrap_or_default());
            install::writable(&to);
            std::fs::copy(&from, &to)?;
            install::writable(&to);
        }
        Ok(())
    });
    copied.map_err(|error| Text::CopyDriversFailed.with(&[&error.to_string()]))?;
    let then = match next(&mut record, true)? {
        Next::Drivers => return Ok(Plan::DRIVERS_NOW),
        Next::Host(setting) => Then::Host(setting),
        Next::Restart => Then::Restart,
    };
    Ok(Plan::then(false, then))
}

/// Reverts what an install recorded: run by uninstalling, and by installing
/// an image that is not test-signed over one that was.
pub(super) fn revert() -> Result<Plan, String> {
    let Some(record) = Record::read() else {
        return Ok(Plan::DRIVERS_NOW);
    };
    distrust(&record.certificate)?;
    let secure_boot = record.secure_boot && !secure_boot();
    if (record.signing || secure_boot) && bitlocker_on() {
        suspend_bitlocker(1)?;
    }
    if record.signing {
        bcdedit(&["/deletevalue", "testsigning"])?;
    }
    system::delete(RECORD).map_err(|error| error.to_string())?;
    let then = match (secure_boot, record.signing) {
        (true, _) => Then::Host(FirmwareSetting::SecureBoot(true)),
        (false, true) => Then::OffAtRestart,
        (false, false) => Then::Nothing,
    };
    Ok(Plan::then(true, then))
}

/// Goes on with an install as the service starts with Windows, and tells
/// the signed-in user how it ended.
pub(super) fn resume() {
    let Some(mut record) = Record::read().filter(|record| record.pending) else {
        return;
    };
    let report = match next(&mut record, false) {
        Ok(Next::Host(_)) => return,
        Ok(Next::Restart) => return power::shut_down(true),
        Ok(Next::Drivers) => {
            // A package Windows cannot verify fails rather than asking, as
            // the service has no desktop.
            // SAFETY: Sets this process's SetupAPI mode.
            unsafe { SetupSetNonInteractiveMode(1) };
            let copy = install::target().join(DRIVERS);
            let installed = install::install_drivers(&copy);
            let _ = std::fs::remove_dir_all(&copy);
            match installed {
                Ok(()) => Text::DriversInstalled.get().to_string(),
                Err(error) => Text::DriversFailed.with(&[&error]),
            }
        }
        Err(error) => error,
    };
    record.pending = false;
    let _ = record.write();
    tell(&report);
}

/// What the install needs next, setting test signing where Secure Boot no
/// longer forbids it. A start after test signing was set that still lacks
/// it ends the install, unless the user is `installing` again.
fn next(record: &mut Record, installing: bool) -> Result<Next, String> {
    let display =
        install::replaceable_display().then_some(Next::Host(FirmwareSetting::ThufurDisplay {
            secure_boot: false,
        }));
    if test_signing() {
        return Ok(display.unwrap_or(Next::Drivers));
    }
    if secure_boot() {
        if installing && !record.secure_boot {
            if bitlocker_on() {
                suspend_bitlocker(2)?;
            }
            record.secure_boot = true;
            record.write()?;
        }
        return Ok(display.unwrap_or(Next::Host(FirmwareSetting::SecureBoot(false))));
    }
    if record.signing && !installing {
        return display.ok_or_else(|| Text::TestSigningNotActive.get().to_string());
    }
    // A machine whose Secure Boot was off restarts once, for test signing.
    if installing && !record.secure_boot && bitlocker_on() {
        suspend_bitlocker(1)?;
    }
    bcdedit(&["/set", "testsigning", "on"])
        .map_err(|error| Text::TestSigningFailed.with(&[&error]))?;
    record.signing = true;
    record.write()?;
    Ok(display.unwrap_or(Next::Restart))
}

/// Whether Windows loads test-signed drivers in this start.
pub(super) fn test_signing() -> bool {
    system::get(r"SYSTEM\CurrentControlSet\Control", "SystemStartOptions")
        .and_then(|values| values.into_iter().next())
        .is_some_and(|options| options.to_ascii_uppercase().contains("TESTSIGNING"))
}

fn secure_boot() -> bool {
    let key = r"SYSTEM\CurrentControlSet\Control\SecureBoot\State";
    system::number(key, "UEFISecureBootEnabled") == Some(1)
}

fn system_drive() -> String {
    std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into())
}

/// Whether BitLocker protects the system drive; a Windows without BitLocker
/// has no such class.
fn bitlocker_on() -> bool {
    let query = format!(
        "(Get-CimInstance -Namespace root/cimv2/Security/MicrosoftVolumeEncryption \
         -ClassName Win32_EncryptableVolume -Filter \"DriveLetter='{}'\").ProtectionStatus",
        system_drive()
    );
    Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &query])
        .output()
        .is_ok_and(|output| String::from_utf8_lossy(&output.stdout).trim() == "1")
}

/// Suspends BitLocker protection of the system drive for `restarts`.
fn suspend_bitlocker(restarts: u32) -> Result<(), String> {
    let drive = system_drive();
    let count = restarts.to_string();
    let arguments = ["-protectors", "-disable", &drive, "-RebootCount", &count];
    run("manage-bde", &arguments).map_err(|error| Text::BitLockerFailed.with(&[&error]))
}

fn bcdedit(arguments: &[&str]) -> Result<(), String> {
    run("bcdedit", arguments)
}

/// Runs `program`, failing with what it said when it fails.
fn run(program: &str, arguments: &[&str]) -> Result<(), String> {
    let output = Command::new(program)
        .args(arguments)
        .output()
        .map_err(|error| format!("{program}: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let said = [&output.stdout, &output.stderr]
        .map(|bytes| String::from_utf8_lossy(bytes).trim().to_string());
    Err(said
        .into_iter()
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n"))
}

/// Shows `text` in the console's session once someone is signed in there,
/// from the service, which has no desktop of its own.
fn tell(text: &str) {
    let (title, text) = (wide(Text::ProductName.get()), wide(text));
    loop {
        // SAFETY: Reads the console's session, or 0xffffffff for none.
        let session = unsafe { WTSGetActiveConsoleSessionId() };
        if super::service::signed_in(session) {
            let mut response = 0;
            // SAFETY: Terminated strings whose lengths in bytes leave out
            // the terminator; the call does not wait for an answer.
            unsafe {
                WTSSendMessageW(
                    WTS_CURRENT_SERVER_HANDLE,
                    session,
                    title.as_ptr(),
                    (title.len() as u32 - 1) * 2,
                    text.as_ptr(),
                    (text.len() as u32 - 1) * 2,
                    MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND | MB_TOPMOST,
                    0,
                    &mut response,
                    0,
                )
            };
            return;
        }
        thread::sleep(Duration::from_secs(2));
    }
}
