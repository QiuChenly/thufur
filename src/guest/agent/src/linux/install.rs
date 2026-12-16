//! Installing on Linux, as root from the image's `install.sh`: the agent
//! in `/usr/local/bin`, a udev rule that opens the carrier to the signed-in
//! user, and an XDG autostart entry that starts the agent in every
//! graphical session with the session's environment, which a systemd user
//! service does not get on every desktop, and a mount unit for the shared
//! folder. The user who ran the installer,
//! through sudo or pkexec, gets the new agent at once, in place of one
//! already running.
use super::carrier::{PRODUCT, VENDOR};
use crate::text::Text;
use std::{fs, io, os::unix::fs::PermissionsExt, path::Path, process::Command};

const AGENT: &str = "/usr/local/bin/thufur-agent";
const RULE: &str = "/etc/udev/rules.d/70-thufur-tools.rules";
const AUTOSTART: &str = "/etc/xdg/autostart/thufur-agent.desktop";
/// systemd names a mount unit by its mount point.
const MOUNT_UNIT: &str = "media-Thufur.mount";

/// The shared folder's mount, which fails without the device, as on another
/// host, and holds up nothing else then.
fn mount_text() -> String {
    format!(
        "[Unit]\n\
         Description=Thufur shared folder\n\
         \n\
         [Mount]\n\
         What=Thufur\n\
         Where={}\n\
         Type=virtiofs\n\
         Options=nosuid,nodev\n\
         \n\
         [Install]\n\
         WantedBy=multi-user.target\n",
        super::folder::MOUNT
    )
}

/// The rule that lets the signed-in user open the carrier.
fn rule_text() -> String {
    format!(
        "# Thufur Tools: the carrier, for the signed-in user.\n\
         SUBSYSTEM==\"usb\", ATTR{{idVendor}}==\"{VENDOR:04x}\", \
         ATTR{{idProduct}}==\"{PRODUCT:04x}\", TAG+=\"uaccess\"\n"
    )
}

const AUTOSTART_TEXT: &str = "\
[Desktop Entry]
Type=Application
Name=Thufur Tools
Exec=/usr/local/bin/thufur-agent run
NoDisplay=true
";

pub fn install() -> Result<(), String> {
    root()?;
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    // A new name first, so that a running agent keeps its file.
    let staged = format!("{AGENT}.new");
    fs::copy(&me, &staged).map_err(|e| format!("{staged}: {e}"))?;
    fs::set_permissions(&staged, fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("{staged}: {e}"))?;
    fs::rename(&staged, AGENT).map_err(|e| format!("{AGENT}: {e}"))?;
    write(RULE, &rule_text())?;
    write(AUTOSTART, AUTOSTART_TEXT)?;
    let unit = format!("/etc/systemd/system/{MOUNT_UNIT}");
    write(&unit, &mount_text())?;
    run("systemctl", &["daemon-reload"])?;
    run("systemctl", &["enable", MOUNT_UNIT])?;
    let _ = run("systemctl", &["start", MOUNT_UNIT]);
    run("udevadm", &["control", "--reload-rules"])?;
    run(
        "udevadm",
        &[
            "trigger",
            "--subsystem-match=usb",
            &format!("--attr-match=idVendor={VENDOR:04x}"),
        ],
    )?;
    if let Some(user) = User::invoking() {
        stop(&user);
        start(&user);
    }
    println!("{}", Text::Installed.get());
    Ok(())
}

pub fn uninstall() -> Result<(), String> {
    root()?;
    if let Some(user) = User::invoking() {
        stop(&user);
    }
    let _ = run("systemctl", &["disable", "--now", MOUNT_UNIT]);
    let unit = format!("/etc/systemd/system/{MOUNT_UNIT}");
    for path in [AUTOSTART, RULE, AGENT, &unit] {
        match fs::remove_file(path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                return Err(format!("{path}: {error}"));
            }
            _ => {}
        }
    }
    let _ = run("udevadm", &["control", "--reload-rules"]);
    let _ = run("systemctl", &["daemon-reload"]);
    println!("{}", Text::Removed.get());
    Ok(())
}

/// Ends the user's running agents: those an earlier install started, whose
/// units this stops and waits for, and those sign-in started.
fn stop(user: &User) {
    let _ = user.run("systemctl", &["--user", "stop", "thufur-agent*.service"]);
    let _ = run("pkill", &["-x", "-u", &user.name, "thufur-agent"]);
}

/// Starts the agent in the user's session, with its Wayland display, as
/// the autostart entry would at the next sign-in. Each start names its unit
/// anew, since the unit of one just ended may still be loaded.
fn start(user: &User) {
    let display = fs::read_dir(format!("/run/user/{}", user.uid))
        .ok()
        .and_then(|entries| {
            entries
                .filter_map(Result::ok)
                .filter_map(|entry| entry.file_name().into_string().ok())
                .find(|name| name.starts_with("wayland-") && !name.ends_with(".lock"))
        });
    let unit = format!("--unit=thufur-agent-{}", std::process::id());
    let mut arguments = vec!["--user", "--collect", &unit];
    let environment = display.map(|display| format!("WAYLAND_DISPLAY={display}"));
    if let Some(environment) = &environment {
        arguments.extend(["-E", environment]);
    }
    arguments.extend([AGENT, "run"]);
    let _ = user.run("systemd-run", &arguments);
}

fn root() -> Result<(), String> {
    match rustix::process::geteuid().is_root() {
        true => Ok(()),
        false => Err(Text::NeedsAdministrator.get().into()),
    }
}

/// The user who ran the installer as root.
struct User {
    name: String,
    uid: u32,
}

impl User {
    /// The user who ran the installer through sudo, or through pkexec, as
    /// the image's `autorun.sh` does; root itself counts as no one.
    fn invoking() -> Option<Self> {
        let variable = |name| std::env::var(name).ok();
        let uid: u32 = variable("SUDO_UID")
            .or_else(|| variable("PKEXEC_UID"))?
            .parse()
            .ok()
            .filter(|&uid| uid != 0)?;
        let name = variable("SUDO_USER").or_else(|| {
            let output = Command::new("id")
                .args(["-nu", &uid.to_string()])
                .output()
                .ok()?;
            output
                .status
                .success()
                .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        })?;
        (!name.is_empty()).then_some(Self { name, uid })
    }

    /// Runs `program` as this user on the user's own bus, which root
    /// reached through `-M user@` under sudo but not in pkexec's bare
    /// environment.
    fn run(&self, program: &str, arguments: &[&str]) -> Result<(), String> {
        let runtime = format!("XDG_RUNTIME_DIR=/run/user/{}", self.uid);
        let bus = format!(
            "DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/{}/bus",
            self.uid
        );
        let mut command = vec!["-u", &self.name, "--", "env", &runtime, &bus, program];
        command.extend_from_slice(arguments);
        run("runuser", &command)
    }
}

fn write(path: &str, text: &str) -> Result<(), String> {
    if let Some(parent) = Path::new(path).parent() {
        fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    fs::write(path, text).map_err(|e| format!("{path}: {e}"))
}

fn run(program: &str, arguments: &[&str]) -> Result<(), String> {
    let status = Command::new(program)
        .args(arguments)
        .status()
        .map_err(|e| format!("{program}: {e}"))?;
    match status.success() {
        true => Ok(()),
        false => Err(format!("{program} {} failed", arguments.join(" "))),
    }
}
