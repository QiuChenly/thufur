use crate::{config::Protocol, storage::Machine};
use serde::Serialize;
use std::{
    collections::BTreeSet,
    net::{TcpListener, UdpSocket},
};

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AssignedPort {
    pub protocol: Protocol,
    pub host_port: u16,
    pub guest_port: u16,
}

pub(super) enum Reservation {
    Tcp(TcpListener),
    Udp(UdpSocket),
}
impl Reservation {
    fn port(&self) -> u16 {
        match self {
            Self::Tcp(socket) => socket.local_addr().unwrap().port(),
            Self::Udp(socket) => socket.local_addr().unwrap().port(),
        }
    }
}

pub(super) fn allocate(
    machine: &Machine,
    occupied: &BTreeSet<(Protocol, u16)>,
) -> Result<(Vec<AssignedPort>, Vec<Reservation>), String> {
    let mut ports = Vec::new();
    let mut reservations = Vec::new();
    let mut allocated = occupied.clone();
    for mapping in &machine.config.network.port_mappings {
        let requested = mapping.host_port;
        if allocated.contains(&(mapping.protocol, requested)) {
            return Err(format!(
                "{} port {requested} is already assigned to another running VM.",
                mapping.protocol.name()
            ));
        }
        let reservation = match mapping.protocol {
            Protocol::Tcp => TcpListener::bind(("127.0.0.1", requested)).map(Reservation::Tcp),
            Protocol::Udp => UdpSocket::bind(("127.0.0.1", requested)).map(Reservation::Udp),
        }
        .map_err(|e| {
            format!(
                "Cannot allocate {} host port {requested}: {e}",
                mapping.protocol.name()
            )
        })?;
        allocated.insert((mapping.protocol, requested));
        ports.push(AssignedPort {
            protocol: mapping.protocol,
            host_port: reservation.port(),
            guest_port: mapping.guest_port,
        });
        reservations.push(reservation);
    }
    Ok((ports, reservations))
}
