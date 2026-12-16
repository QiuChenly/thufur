//! Shutting the guest down or restarting it as its user would, through
//! systemd-logind on the system bus, which asks the user through polkit
//! where its rules want that.
use thufur_guest_protocol::message::Power;
use zbus::blocking::{Connection, Proxy, fdo::DBusProxy};

const LOGIND: &str = "org.freedesktop.login1";
const PATH: &str = "/org/freedesktop/login1";
const MANAGER: &str = "org.freedesktop.login1.Manager";

/// Whether systemd-logind listens on the system bus.
pub fn available() -> bool {
    Connection::system()
        .and_then(|connection| {
            DBusProxy::new(&connection)?
                .name_has_owner(LOGIND.try_into()?)
                .map_err(Into::into)
        })
        .unwrap_or(false)
}

pub fn power(power: Power) {
    let method = match power {
        Power::Off => "PowerOff",
        Power::Restart => "Reboot",
    };
    let result = Connection::system().and_then(|connection| {
        // Interactive, so that polkit may ask the user.
        Proxy::new(&connection, LOGIND, PATH, MANAGER)?.call_method(method, &(true,))
    });
    if let Err(error) = result {
        eprintln!("thufur-agent: cannot ask logind to {method}: {error}");
    }
}
