//! USB serial connection to a GRBL 1.1 controller (Genmitsu and similar).

use super::Transport;
use serde::Serialize;
use serialport::{SerialPort, SerialPortType};
use std::io::{self, Read, Write};
use std::time::{Duration, Instant};

pub const BAUD: u32 = 115_200;

#[derive(Debug, Serialize)]
pub struct PortInfo {
    pub path: String,
    pub description: String,
    /// Recognises the same adapter if it comes back under another path.
    #[serde(skip)]
    pub id: (u16, u16, Option<String>),
}

/// Where the adapter last seen at `path` is now.
pub fn find<'a>(ports: &'a [PortInfo], path: &str, id: &(u16, u16, Option<String>)) -> Option<&'a PortInfo> {
    let mut same = ports.iter().filter(|p| p.id == *id);
    ports.iter().find(|p| p.path == path && p.id == *id).or_else(|| {
        // Under a new name only if there is no doubt which one it is.
        let only = same.next()?;
        same.next().is_none().then_some(only)
    })
}

/// USB serial ports currently attached.
pub fn list() -> Vec<PortInfo> {
    serialport::available_ports()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|p| match p.port_type {
            SerialPortType::UsbPort(u) => Some(PortInfo {
                path: p.port_name,
                id: (u.vid, u.pid, u.serial_number),
                description: u
                    .product
                    .or(u.manufacturer)
                    .unwrap_or_else(|| format!("USB {:04x}:{:04x}", u.vid, u.pid)),
            }),
            _ => None,
        })
        .collect()
}

pub struct Serial {
    port: Box<dyn SerialPort>,
    buffer: Vec<u8>,
}

impl Serial {
    /// Open a port and check that a GRBL controller in millimetre mode answers.
    pub fn open(path: &str) -> Result<Serial, String> {
        let port = serialport::new(path, BAUD).timeout(Duration::from_millis(100)).open().map_err(|e| {
            let hint = if e.kind() == serialport::ErrorKind::Io(io::ErrorKind::PermissionDenied) {
                " (on Linux, add your user to the 'dialout' group and log in again)"
            } else {
                ""
            };
            format!("cannot open {path}: {e}{hint}")
        })?;
        Self::handshake(Serial { port, buffer: Vec::new() })
    }

    pub fn handshake(mut link: Serial) -> Result<Serial, String> {
        let io = |e: io::Error| format!("serial error: {e}");
        // Opening the port resets most boards; wait for the welcome banner.
        let deadline = Instant::now() + Duration::from_millis(2500);
        while Instant::now() < deadline {
            let Some(l) = link.read_line(Duration::from_millis(100)).map_err(io)? else { continue };
            if l.starts_with("Grbl 0.") {
                return Err(format!("{l}: this app needs GRBL 1.1 or later"));
            }
            if l.starts_with("Grbl ") {
                break;
            }
        }
        link.write(b"$$\n").map_err(io)?;
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut settings = 0;
        while Instant::now() < deadline {
            let Some(l) = link.read_line(Duration::from_millis(100)).map_err(io)? else { continue };
            let l = l.trim();
            if l.starts_with('$') {
                settings += 1;
                if l.starts_with("$13=1") {
                    return Err("the controller reports in inches; set $13=0 first".into());
                }
            } else if l == "ok" && settings > 0 {
                return Ok(link);
            }
        }
        Err("no GRBL controller answered on this port".into())
    }

    /// Wrap an already open port.
    pub fn from_port(port: Box<dyn SerialPort>) -> Serial {
        Serial { port, buffer: Vec::new() }
    }
}

impl Transport for Serial {
    fn write(&mut self, data: &[u8]) -> io::Result<()> {
        self.port.write_all(data)?;
        self.port.flush()
    }

    fn read_line(&mut self, timeout: Duration) -> io::Result<Option<String>> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(end) = self.buffer.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = self.buffer.drain(..=end).collect();
                return Ok(Some(String::from_utf8_lossy(&line).trim_end().to_string()));
            }
            // Read only what has arrived, so that short timeouts are honoured.
            let waiting = self.port.bytes_to_read()? as usize;
            if waiting == 0 {
                if Instant::now() >= deadline {
                    return Ok(None);
                }
                std::thread::sleep(Duration::from_millis(1));
                continue;
            }
            let mut chunk = vec![0; waiting.min(512)];
            match self.port.read(&mut chunk) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(n) => self.buffer.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == io::ErrorKind::TimedOut => {}
                Err(e) => return Err(e),
            }
            // A stream of junk with no line endings is not GRBL.
            if self.buffer.len() > 4096 {
                self.buffer.clear();
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::machine::{Command, Machine, sim::Simulator};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;

    #[test]
    fn finds_an_adapter_again_under_a_new_name() {
        let port = |path: &str, vid| PortInfo { path: path.into(), description: String::new(), id: (vid, 1, None) };
        let id = (7, 1, None);
        let moved = [port("/dev/ttyUSB1", 7), port("/dev/ttyUSB0", 9)];
        assert_eq!(find(&moved, "/dev/ttyUSB0", &id).unwrap().path, "/dev/ttyUSB1");
        // Two alike, neither where it was: do not guess.
        let two = [port("/dev/ttyUSB1", 7), port("/dev/ttyUSB2", 7)];
        assert!(find(&two, "/dev/ttyUSB0", &id).is_none());
        assert_eq!(find(&two, "/dev/ttyUSB2", &id).unwrap().path, "/dev/ttyUSB2");
    }

    /// The simulator on the far end of a pseudo-terminal.
    #[test]
    fn drives_a_controller_over_a_real_serial_port() {
        let (mut far, near) = serialport::TTYPort::pair().unwrap();
        far.set_timeout(Duration::from_millis(1)).unwrap();
        let done = Arc::new(AtomicBool::new(false));
        let stop = done.clone();
        let board = thread::spawn(move || {
            let mut sim = Simulator::new(5000.0);
            let mut chunk = [0; 256];
            while !stop.load(Ordering::Relaxed) {
                if let Ok(n) = far.read(&mut chunk) {
                    sim.write(&chunk[..n]).unwrap();
                }
                while let Some(l) = sim.read_line(Duration::ZERO).unwrap() {
                    far.write_all(format!("{l}\r\n").as_bytes()).unwrap();
                }
            }
        });

        let link = Serial::handshake(Serial::from_port(Box::new(near))).unwrap();
        let machine = Machine::connect(Box::new(link), "pty").unwrap();
        let wait = |want: &str| {
            let start = Instant::now();
            loop {
                let s = machine.status.lock().unwrap().clone();
                if s.state == "Idle" && (want.is_empty() || s.message == want) {
                    return s;
                }
                assert!(start.elapsed() < Duration::from_secs(20), "timed out: {s:?}");
                thread::sleep(Duration::from_millis(10));
            }
        };
        wait("");
        let lines = (1..=100).map(|i| format!("G1 X{i} F1000")).collect();
        machine.request(Command::Run { id: "c".into(), name: "line".into(), lines }).unwrap();
        let s = wait("line finished.");
        assert!((s.mpos[0] - 100.0).abs() < 1e-3);
        done.store(true, Ordering::Relaxed);
        board.join().unwrap();
    }
}
