//! Hardware keys and sensors from the vendor simulator controller.
use serde::{Deserialize, Serialize};
use std::{
    io::{self, ErrorKind, Read, Write},
    net::{SocketAddr, TcpStream},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Button {
    VolumeDown,
    VolumeUp,
    PlayPause,
    End,
    Back,
    Menu,
}

impl Button {
    pub(crate) fn navigation(self) -> bool {
        matches!(self, Self::End | Self::Back | Self::Menu)
    }
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Sensor {
    Proximity,
    Light,
    Altitude,
    Holster,
    Face,
    Temperature,
    Pressure,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Control {
    Button { button: Button },
    Sensor { sensor: Sensor, value: f32 },
    Orientation { pitch: f64, roll: f64, yaw: f64 },
}

fn event(kind: u16, payload: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(16 + payload.len());
    bytes.extend(kind.to_le_bytes());
    bytes.extend([0, 0]);
    bytes.extend((16_u32 + payload.len() as u32).to_le_bytes());
    bytes.extend([0xaa, 0xcc, 16, 0, 0, 0, 0, 0]);
    bytes.extend(payload);
    bytes
}

fn packets(control: Control) -> Result<(Vec<u8>, Option<Vec<u8>>), String> {
    let packet = match control {
        Control::Button { button } => {
            if button.navigation() {
                // Vendor classic.qml and Keypad::sendEvent: key/scan uint32s,
                // separate down/up event IDs. End is the Classic Home/End key.
                let key: u32 = match button {
                    Button::Menu => 0xf067,
                    Button::Back => 0xf232,
                    Button::End => 0xf222,
                    _ => unreachable!(),
                };
                let mut payload = key.to_le_bytes().to_vec();
                payload.extend(0_u32.to_le_bytes());
                return Ok((event(0xa0, &payload), Some(event(0xa1, &payload))));
            }
            let key = match button {
                Button::VolumeDown => 0,
                Button::VolumeUp => 1,
                Button::PlayPause => 2,
                _ => unreachable!(),
            };
            return Ok((event(0x200, &[key, 1]), Some(event(0x200, &[key, 0]))));
        }
        Control::Sensor { sensor, value } => {
            if !value.is_finite()
                || value.abs() > 1e6
                || (matches!(sensor, Sensor::Proximity | Sensor::Holster | Sensor::Face)
                    && value != 0.0
                    && value != 1.0)
                || (matches!(sensor, Sensor::Light | Sensor::Pressure) && value < 0.0)
            {
                return Err("Invalid VES sensor value.".into());
            }
            let kind = match sensor {
                Sensor::Proximity => 0x44,
                Sensor::Light => 0x46,
                Sensor::Altitude => 0x48,
                Sensor::Holster => 0x49,
                Sensor::Face => 0x4a,
                Sensor::Temperature => 0x4b,
                Sensor::Pressure => 0x4c,
            };
            event(kind, &value.to_le_bytes())
        }
        Control::Orientation { pitch, roll, yaw } => {
            if [pitch, roll, yaw]
                .iter()
                .any(|angle| !angle.is_finite() || angle.abs() > 360.0)
            {
                return Err("Orientation angles must be finite and within ±360 degrees.".into());
            }
            let (sx, cx) = pitch.to_radians().sin_cos();
            let (sy, cy) = roll.to_radians().sin_cos();
            let (sz, cz) = yaw.to_radians().sin_cos();
            let matrix = [
                cz * cy,
                cz * sy * sx - sz * cx,
                cz * sy * cx + sz * sx,
                sz * cy,
                sz * sy * sx + cz * cx,
                sz * sy * cx - cz * sx,
                -sy,
                cy * sx,
                cy * cx,
            ];
            let bytes: Vec<_> = matrix.into_iter().flat_map(f64::to_le_bytes).collect();
            event(0x43, &bytes)
        }
    };
    Ok((packet, None))
}

fn write_packets(stream: &mut TcpStream, press: &[u8], release: Option<&[u8]>) -> io::Result<()> {
    stream.set_write_timeout(Some(Duration::from_millis(750)))?;
    stream.set_nonblocking(false)?;
    let result = (|| {
        stream.write_all(press)?;
        if let Some(release) = release {
            thread::sleep(Duration::from_millis(150));
            stream.write_all(release)?;
        }
        Ok(())
    })();
    stream.set_nonblocking(true)?;
    result
}

// Vendor Heartbeat::SendHeartbeat uses event 0x24a with no payload; the
// controller sends every two seconds. The timeout allows for a translated
// guest's stalls.
const HEARTBEAT: u16 = 0x24a;
const REGISTER_EVENTS: u16 = 0x12;
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(2);
const HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(30);

/// A forwarded TCP socket alone does not establish that the guest VES is ready.
#[derive(Default)]
pub(crate) struct Connection {
    heartbeat: Option<Heartbeat>,
    suspended: bool,
}

impl Connection {
    pub(crate) fn update(&mut self, port: u16) -> bool {
        if self.suspended {
            if let Some(heartbeat) = &mut self.heartbeat {
                let now = Instant::now();
                heartbeat.deadline = now + HEARTBEAT_TIMEOUT;
                heartbeat.last_sent = now - HEARTBEAT_INTERVAL;
            }
            self.suspended = false;
        }
        if self.heartbeat.is_none() {
            self.heartbeat = Heartbeat::connect(port).ok();
            return false;
        }
        match self.heartbeat.as_mut().unwrap().update() {
            Ok(ready) => ready,
            Err(_) => {
                self.disconnect();
                false
            }
        }
    }

    pub(crate) fn send(&mut self, control: Control) -> Result<(), String> {
        let (press, release) = packets(control)?;
        let heartbeat = self
            .heartbeat
            .as_mut()
            .filter(|heartbeat| heartbeat.ready)
            .ok_or("The virtual machine's VES service is not ready.")?;
        // ves-client-net accepts one controller at a time. Keys and sensors must
        // share its subscribed heartbeat socket rather than queue another client.
        write_packets(&mut heartbeat.stream, &press, release.as_deref()).map_err(|error| {
            format!("VES controller: {error}. Wait for the VES service to finish starting.")
        })
    }

    pub(crate) fn disconnect(&mut self) {
        self.heartbeat = None;
        self.suspended = false;
    }

    pub(crate) fn suspend(&mut self) {
        // Guest time stops while paused. Keep its single controller connected,
        // but require a reply and restart the host deadline after resuming.
        self.suspended = true;
        if let Some(heartbeat) = &mut self.heartbeat {
            heartbeat.ready = false;
        }
    }
}

struct Heartbeat {
    stream: TcpStream,
    received: Vec<u8>,
    last_sent: Instant,
    deadline: Instant,
    ready: bool,
}

impl Heartbeat {
    fn connect(port: u16) -> io::Result<Self> {
        let address = SocketAddr::from(([127, 0, 0, 1], port));
        let timeout = Duration::from_millis(100);
        let mut stream = TcpStream::connect_timeout(&address, timeout)?;
        // VES routes replies only to subscribed clients. The event-list header is two bytes.
        let mut subscription = vec![2, 0];
        subscription.extend(HEARTBEAT.to_le_bytes());
        let mut registration = event(REGISTER_EVENTS, &subscription);
        registration.extend(event(HEARTBEAT, &[]));
        write_packets(&mut stream, &registration, None)?;
        let now = Instant::now();
        Ok(Self {
            stream,
            received: Vec::new(),
            last_sent: now,
            deadline: now + HEARTBEAT_TIMEOUT,
            ready: false,
        })
    }

    fn update(&mut self) -> io::Result<bool> {
        let now = Instant::now();
        // Keep partial frames across polls and bound work on the session thread.
        for _ in 0..16 {
            let mut bytes = [0; 4096];
            match self.stream.read(&mut bytes) {
                Ok(0) => return Err(ErrorKind::UnexpectedEof.into()),
                Ok(size) => self.received.extend_from_slice(&bytes[..size]),
                Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
            while self.received.len() >= 16 {
                let size = u32::from_le_bytes(self.received[4..8].try_into().unwrap()) as usize;
                let header_size = usize::from(self.received[10]);
                // vevt_get_max_size is 1 MiB in the vendor controller.
                if !(16..=0x100000).contains(&size)
                    || !(16..=size).contains(&header_size)
                    || self.received[8..10] != [0xaa, 0xcc]
                {
                    return Err(ErrorKind::InvalidData.into());
                }
                if self.received.len() < size {
                    break;
                }
                if u16::from_le_bytes(self.received[..2].try_into().unwrap()) == HEARTBEAT
                    && self.received[2] == 0
                    && size == header_size
                {
                    self.ready = true;
                    self.deadline = now + HEARTBEAT_TIMEOUT;
                }
                self.received.drain(..size);
            }
        }
        // Keep the guest's single-controller bridge connected through stalls.
        if now >= self.deadline {
            self.ready = false;
        }
        if now.duration_since(self.last_sent) >= HEARTBEAT_INTERVAL {
            write_packets(&mut self.stream, &event(HEARTBEAT, &[]), None)?;
            self.last_sent = now;
        }
        Ok(self.ready)
    }
}
