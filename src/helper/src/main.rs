//! `thufur-helper usb NODE` or `thufur-helper tap BRIDGE`, run as root by
//! pkexec: opens the USB device's node, or makes a TAP device on the
//! bridge, and sends the descriptor, with the TAP device's name, to its
//! standard output, which must be a socket. It opens nothing else.
use std::process::ExitCode;

#[cfg(target_os = "linux")]
fn main() -> ExitCode {
    use std::os::fd::AsFd;
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let opened = match arguments.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        // A stream socket carries a descriptor only with a byte of data.
        ["usb", node] => thufur_helper::open_usb(node).map(|fd| (fd, "usb".into())),
        ["tap", bridge] => thufur_helper::create_tap(bridge),
        _ => {
            eprintln!("usage: thufur-helper usb NODE | thufur-helper tap BRIDGE");
            return ExitCode::FAILURE;
        }
    };
    let (fd, name) = match opened {
        Ok(opened) => opened,
        Err(error) => {
            eprintln!("{}: {error}", arguments[1]);
            return ExitCode::FAILURE;
        }
    };
    match thufur_helper::send(std::io::stdout().as_fd(), fd.as_fd(), name.as_bytes()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("sending the descriptor failed: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn main() -> ExitCode {
    eprintln!("thufur-helper serves Linux hosts only");
    ExitCode::FAILURE
}
