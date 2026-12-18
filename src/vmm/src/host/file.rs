//! The host file operations block backends need beyond the standard library:
//! ordering points, durable flushes and hole punching; and the user network's
//! ICMP and shared UDP sockets and the socket network's buffers.
use std::{
    fs::File,
    io,
    net::SocketAddr,
    os::{
        fd::{AsFd, AsRawFd},
        unix::net::UnixDatagram,
    },
};

#[cfg(target_os = "macos")]
static OWNER: std::sync::OnceLock<(u32, u32)> = std::sync::OnceLock::new();

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn pthread_setugid_np(uid: u32, gid: u32) -> i32;
    fn pthread_getugid_np(uid: *mut u32, gid: *mut u32) -> i32;
}

/// Bind this instance to the console user authenticated by the launcher.
#[cfg(target_os = "macos")]
pub fn set_owner(uid: u32, gid: u32) -> Result<(), String> {
    // SAFETY: geteuid has no arguments or side effects.
    if unsafe { libc::geteuid() } != 0 || !(501..=i32::MAX as u32).contains(&uid) || gid == 0 {
        return Err("Invalid worker or session identity.".into());
    }
    OWNER
        .set((uid, gid))
        .map_err(|_| "The session already has an owner.".into())
}

/// Only the installed worker has a separate device and filesystem identity.
#[cfg(target_os = "macos")]
pub fn has_owner() -> bool {
    OWNER.get().is_some()
}

/// Set a permanent thread override before opening any machine files. A worker
/// unable to adopt its owner must never continue the same operation as root.
#[inline]
pub fn assume_owner() {
    #[cfg(target_os = "macos")]
    if let Some(&(uid, gid)) = OWNER.get() {
        let (mut current, mut group) = (0, 0);
        // SAFETY: these calls affect only the calling thread, with live outputs.
        let ok = unsafe {
            (pthread_getugid_np(&mut current, &mut group) == 0 && (current, group) == (uid, gid))
                || (pthread_setugid_np(uid, gid) == 0
                    && pthread_getugid_np(&mut current, &mut group) == 0
                    && (current, group) == (uid, gid))
        };
        if !ok {
            eprintln!("Cannot adopt the session owner's file credentials.");
            std::process::abort();
        }
    }
}

pub fn socket_buffers(socket: &UnixDatagram, receive: usize, send: usize) -> io::Result<()> {
    for (option, size) in [(libc::SO_RCVBUF, receive), (libc::SO_SNDBUF, send)] {
        let size = size as libc::c_int;
        // SAFETY: the value outlives the call, which reads the length given.
        let result = unsafe {
            libc::setsockopt(
                socket.as_fd().as_raw_fd(),
                libc::SOL_SOCKET,
                option,
                (&raw const size).cast(),
                size_of::<libc::c_int>() as libc::socklen_t,
            )
        };
        if result != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn fcntl(file: &File, command: libc::c_int) -> io::Result<()> {
    // SAFETY: both commands take no argument and act only on the descriptor,
    // which `file` keeps open.
    if unsafe { libc::fcntl(file.as_raw_fd(), command) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Orders every write issued before against every write issued after, without
/// waiting for the drive's cache.
#[cfg(target_os = "macos")]
pub fn barrier(file: &File) -> io::Result<()> {
    fcntl(file, libc::F_BARRIERFSYNC)
}

/// Orders every write issued before against every write issued after: Linux
/// has no cheaper barrier than making the data durable.
#[cfg(not(target_os = "macos"))]
pub fn barrier(file: &File) -> io::Result<()> {
    file.sync_data()
}

/// Makes every write issued before durable, through the drive's cache.
#[cfg(target_os = "macos")]
pub fn full_sync(file: &File) -> io::Result<()> {
    fcntl(file, libc::F_FULLFSYNC)
}

/// Makes every write issued before durable, through the drive's cache, which
/// Linux's `fsync` flushes.
#[cfg(not(target_os = "macos"))]
pub fn full_sync(file: &File) -> io::Result<()> {
    file.sync_all()
}

/// Frees the host storage behind `len` bytes at `offset`, which then read as
/// zero; only whole filesystem blocks are freed. Advisory: a filesystem that
/// cannot punch keeps the bytes.
pub fn punch(file: &File, offset: u64, len: u64) {
    const BLOCK: u64 = 4096;
    let (start, end) = (
        offset.next_multiple_of(BLOCK),
        (offset + len) / BLOCK * BLOCK,
    );
    if start >= end {
        return;
    }
    #[cfg(target_os = "macos")]
    {
        let mut hole = libc::fpunchhole_t {
            fp_flags: 0,
            reserved: 0,
            fp_offset: start as libc::off_t,
            fp_length: (end - start) as libc::off_t,
        };
        // SAFETY: F_PUNCHHOLE reads one `fpunchhole_t`, which outlives the call.
        unsafe { libc::fcntl(file.as_raw_fd(), libc::F_PUNCHHOLE, &mut hole) };
    }
    #[cfg(not(target_os = "macos"))]
    // SAFETY: fallocate takes no pointers and acts only on the descriptor.
    unsafe {
        libc::fallocate(
            file.as_raw_fd(),
            libc::FALLOC_FL_PUNCH_HOLE | libc::FALLOC_FL_KEEP_SIZE,
            start as libc::off_t,
            (end - start) as libc::off_t,
        )
    };
}

/// Whether an IPv4 [`icmp_socket`] delivers each reply behind its IP
/// header, as macOS's does; IPv6 sockets, and Linux's of either kind,
/// deliver the message alone.
pub const ICMP_IPV4_HEADER: bool = cfg!(target_os = "macos");
/// Whether an [`icmp_socket`] sends echo requests under an identifier of its
/// own in place of the caller's, as Linux's do, so replies carry that one.
pub const ICMP_OWN_IDENTIFIER: bool = !cfg!(target_os = "macos");

/// An unprivileged ICMP or ICMPv6 socket, which macOS offers as a datagram
/// socket, and Linux to the groups `net.ipv4.ping_group_range` names.
pub fn icmp_socket(v6: bool) -> io::Result<std::net::UdpSocket> {
    use std::os::fd::FromRawFd;
    let (family, protocol) = match v6 {
        false => (libc::AF_INET, libc::IPPROTO_ICMP),
        true => (libc::AF_INET6, libc::IPPROTO_ICMPV6),
    };
    // SAFETY: socket() takes no pointers.
    let fd = unsafe { libc::socket(family, libc::SOCK_DGRAM, protocol) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fd is a socket this call created and nothing else owns.
    Ok(unsafe { std::net::UdpSocket::from_raw_fd(fd) })
}

/// A UDP socket bound to `address` with `SO_REUSEPORT`, so that sockets
/// connected to single peers can share its port and take their errors.
pub fn shared_udp_socket(address: SocketAddr) -> io::Result<std::net::UdpSocket> {
    use std::os::fd::FromRawFd;
    let family = match address {
        SocketAddr::V4(_) => libc::AF_INET,
        SocketAddr::V6(_) => libc::AF_INET6,
    };
    // SAFETY: socket() takes no pointers.
    let fd = unsafe { libc::socket(family, libc::SOCK_DGRAM, 0) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fd is a socket this call created and nothing else owns; the
    // socket closes it on every return below.
    let socket = unsafe { std::net::UdpSocket::from_raw_fd(fd) };
    let one: libc::c_int = 1;
    // SAFETY: the value outlives the call, which reads the length given.
    let result = unsafe {
        libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_REUSEPORT,
            (&raw const one).cast(),
            size_of::<libc::c_int>() as libc::socklen_t,
        )
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: zeroed socket addresses are valid, each is filled for its
    // family, and bind reads the length given.
    let result = unsafe {
        match address {
            SocketAddr::V4(address) => {
                let mut raw: libc::sockaddr_in = std::mem::zeroed();
                let length = size_of::<libc::sockaddr_in>() as libc::socklen_t;
                #[cfg(target_os = "macos")]
                {
                    raw.sin_len = length as u8;
                }
                raw.sin_family = libc::AF_INET as libc::sa_family_t;
                raw.sin_port = address.port().to_be();
                raw.sin_addr.s_addr = u32::from_ne_bytes(address.ip().octets());
                libc::bind(fd, (&raw const raw).cast(), length)
            }
            SocketAddr::V6(address) => {
                let mut raw: libc::sockaddr_in6 = std::mem::zeroed();
                let length = size_of::<libc::sockaddr_in6>() as libc::socklen_t;
                #[cfg(target_os = "macos")]
                {
                    raw.sin6_len = length as u8;
                }
                raw.sin6_family = libc::AF_INET6 as libc::sa_family_t;
                raw.sin6_port = address.port().to_be();
                raw.sin6_addr.s6_addr = address.ip().octets();
                libc::bind(fd, (&raw const raw).cast(), length)
            }
        }
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    socket.set_nonblocking(true)?;
    Ok(socket)
}
