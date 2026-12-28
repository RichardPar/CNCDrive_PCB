//! GRBL 1.1 controller. One thread owns the link to the machine; the rest of
//! the program sends it commands and reads a shared status snapshot.

pub mod journal;
pub mod serial;
pub mod sim;

use crate::gcode::num;
use crate::heightmap::{Grid, HeightMap};
use journal::{Journal, Saved};
use serde::Serialize;
use std::collections::VecDeque;
use std::io;
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Size of GRBL's serial receive buffer, less one.
const RX_BUFFER: usize = 127;

/// Silence after which a job is stopped.
const QUIET_LIMIT: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 5 });
/// How much longer to wait on the open port before giving it up. Reopening it
/// restarts the controller and loses its position, so waiting is preferable.
const PATIENCE: Duration = Duration::from_secs(if cfg!(test) { 3 } else { 25 });
const SILENT: &str = "Not responding";
const HOMING_LIMIT: Duration = Duration::from_secs(120);
/// How often the position is saved while the head is moving.
const SAVE_EVERY: Duration = Duration::from_secs(1);
/// Positions closer than this are the same.
const SAME_MM: f64 = 0.002;

const RESTORE_FIRST: &str = "restore or discard the saved work zero first";

/// A line-oriented connection to a GRBL controller.
pub trait Transport: Send {
    fn write(&mut self, data: &[u8]) -> io::Result<()>;
    /// Returns `None` if no complete line arrived within `timeout`.
    fn read_line(&mut self, timeout: Duration) -> io::Result<Option<String>>;
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Progress {
    pub kind: &'static str,
    /// Identifies the operation being run; empty for other tasks.
    pub id: String,
    pub name: String,
    pub done: usize,
    pub total: usize,
}

/// How a program run ended.
#[derive(Debug, Clone)]
pub struct Outcome {
    pub id: String,
    pub completed: bool,
    pub done: usize,
    pub total: usize,
}

/// The saved work position disagrees with what the controller now says, or
/// cannot be trusted. Waits for the user to restore or discard it.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct Restore {
    /// Work position saved before the connection ended...
    pub wpos: [f64; 3],
    /// ...which is where the head was at this machine position.
    pub mpos: [f64; 3],
    pub moving: bool,
    pub lost: bool,
    pub at: u64,
}

impl Restore {
    /// The work position of the head now, allowing for jogs made since.
    fn now(&self, mpos: [f64; 3]) -> [f64; 3] {
        std::array::from_fn(|i| self.wpos[i] + mpos[i] - self.mpos[i])
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Status {
    pub connected: bool,
    pub port: String,
    pub state: String,
    pub mpos: [f64; 3],
    pub wco: [f64; 3],
    pub wpos: [f64; 3],
    /// The controller has reported where it is; until then the figures mean nothing.
    pub position_known: bool,
    pub restore: Option<Restore>,
    /// Stored offsets from `$#`: work origin (G54), G92 and tool length.
    #[serde(skip)]
    offsets: [[f64; 3]; 3],
    pub task: Option<Progress>,
    pub message: String,
    /// "off", "cw" or "ccw", as the controller reports it.
    pub spindle: &'static str,
    /// Programmed spindle speed (S).
    pub speed: f64,
    /// The controller's `$30`: the S value that means full speed. 0 if unknown.
    pub max_speed: f64,
    /// `$32=1`: the spindle output only runs while cutting moves are made.
    pub laser_mode: bool,
    /// Why the controller raised its last alarm; cleared when it leaves Alarm.
    pub alarm: Option<String>,
    pub log: VecDeque<String>,
    /// Set when a probe run finishes; the server takes ownership of it.
    #[serde(skip)]
    pub probed: Option<HeightMap>,
    /// A height above work zero found by `ProbeTop`, likewise.
    #[serde(skip)]
    pub measured: Option<f64>,
    /// Runs that have ended since the server last looked.
    #[serde(skip)]
    pub outcomes: Vec<Outcome>,
}

impl Status {
    /// Take in one line of the `$#` report, such as `G54:1.000,2.000,0.000`.
    fn offset(&mut self, entry: &str) {
        let Some((name, values)) = entry.split_once(':') else { return };
        let v: Vec<f64> = values.split(',').filter_map(|n| n.parse().ok()).collect();
        match (name, v.as_slice()) {
            ("G54", &[x, y, z]) => self.offsets[0] = [x, y, z],
            ("G92", &[x, y, z]) => self.offsets[1] = [x, y, z],
            ("TLO", &[z]) => self.offsets[2] = [0.0, 0.0, z],
            _ => return,
        }
        self.apply_offsets();
    }

    fn apply_offsets(&mut self) {
        self.wco = std::array::from_fn(|i| self.offsets.iter().map(|o| o[i]).sum());
        self.wpos = std::array::from_fn(|i| self.mpos[i] - self.wco[i]);
    }

    /// Forget the current task, noting how a program run ended.
    fn end_task(&mut self, completed: bool) -> Option<Progress> {
        let p = self.task.take()?;
        if p.kind == "run" {
            self.outcomes.push(Outcome { id: p.id.clone(), completed, done: p.done, total: p.total });
        }
        Some(p)
    }

    fn record(&mut self, line: String) {
        if self.log.len() >= 100 {
            self.log.pop_front();
        }
        self.log.push_back(line);
    }
}

/// Each point is probed twice; the bit backs off this far in between.
const REPROBE_LIFT: f64 = 0.3;
/// How closely two probes of one spot must agree, in mm.
const PROBE_AGREE: f64 = 0.02;

/// The height to believe from repeated probes of one spot: the middle of the
/// closest agreeing readings, or nothing if no two agree.
fn agreed(samples: &[f64]) -> Option<f64> {
    let mut v = samples.to_vec();
    v.sort_by(f64::total_cmp);
    v.windows(2)
        .filter(|w| w[1] - w[0] <= PROBE_AGREE)
        .min_by(|a, b| (a[1] - a[0]).total_cmp(&(b[1] - b[0])))
        .map(|w| (w[0] + w[1]) / 2.0)
}

#[derive(Debug, Clone, Copy)]
pub struct ProbeParams {
    pub feed: f64,
    /// How far below work zero a grid point may be.
    pub depth: f64,
    pub clearance: f64,
    /// How far the bit rises from one grid point to travel to the next.
    pub lift: f64,
}

impl ProbeParams {
    /// Travel allowed for the first probe, before work zero is known.
    pub fn first_reach(&self) -> f64 {
        self.clearance + 3.0
    }
}

pub enum Command {
    /// A single manual line (jog, zero, unlock...).
    Line(String),
    /// Manual spindle control: `dir` is "off", "cw" or "ccw".
    Spindle { dir: &'static str, speed: f64 },
    Realtime(u8),
    Run { id: String, name: String, lines: Vec<String> },
    Probe { grid: Grid, params: ProbeParams },
    /// Set work Z zero on the board surface at `at` (or in place).
    /// `plate` is the thickness of a touch plate resting on that surface.
    TouchOff { at: Option<[f64; 2]>, params: ProbeParams, plate: f64 },
    /// Find how far the top of the material is above work zero, without
    /// moving the zero. `plate` rests on it as for `TouchOff`.
    ProbeTop { params: ProbeParams, plate: f64 },
    Abort,
    /// Put work zero back where it was before the connection ended.
    Restore,
    /// Keep the zero the controller has now.
    DiscardRestore,
    /// Soft reset the controller, stopping any motion first.
    Reset,
    Disconnect,
}

#[derive(Debug)]
enum Step {
    Send(String),
    /// Probe once and add the trigger height to the readings for this spot.
    Probe(String),
    /// Decide the height of the spot from its readings, probing again if they
    /// disagree, and store it under this index of the heightmap.
    Settle(Option<usize>, ProbeParams),
    /// Make the surface under a touch plate this thick, found by the last
    /// probe, work Z zero.
    ZeroZ(f64),
    /// Report the height of the surface under a plate this thick.
    Measure(f64),
}

enum Task {
    Stream {
        lines: Vec<String>,
        next: usize,
        in_flight: VecDeque<usize>,
    },
    Script {
        steps: VecDeque<Step>,
        waiting: bool,
        samples: Vec<f64>,
        contact: Option<f64>,
        map: Option<(Grid, Vec<f64>, Option<f64>)>,
    },
}

pub struct Machine {
    tx: Sender<Command>,
    pub status: Arc<Mutex<Status>>,
}

impl Machine {
    pub fn connect(link: Box<dyn Transport>, port: &str) -> io::Result<Machine> {
        Self::connect_with(link, port, None)
    }

    /// Connect, saving the position to `journal` and comparing with what it holds.
    pub fn connect_with(
        mut link: Box<dyn Transport>,
        port: &str,
        journal: Option<Arc<Journal>>,
    ) -> io::Result<Machine> {
        let (tx, rx) = mpsc::channel();
        let status = Arc::new(Mutex::new(Status {
            connected: true,
            port: port.into(),
            state: "Connecting".into(),
            spindle: "off",
            ..Status::default()
        }));
        link.write(b"?")?;
        let shared = status.clone();
        thread::Builder::new().name("grbl".into()).spawn(move || {
            let mut w = Worker {
                link,
                rx,
                status: shared,
                task: None,
                manual: 0,
                quiet_limit: QUIET_LIMIT,
                journal,
                offsets_read: false,
                compared: false,
                lost: false,
                saved_at: Instant::now(),
                expect_banner: false,
                silent: false,
                homing: None,
            };
            let result = w.run();
            let mut s = w.status.lock().unwrap();
            s.connected = false;
            s.end_task(false);
            s.state = "Disconnected".into();
            if let Err(e) = result {
                s.message = format!("Connection lost: {e}");
            }
        })?;
        Ok(Machine { tx, status })
    }

    pub fn send(&self, c: Command) -> Result<(), String> {
        self.tx.send(c).map_err(|_| "the machine is disconnected".to_string())
    }

    /// Queue a command, refusing those that need an idle machine.
    pub fn request(&self, c: Command) -> Result<(), String> {
        let s = self.status.lock().unwrap();
        if !s.connected {
            return Err("the machine is disconnected".into());
        }
        // Anything sent now might be carried out whenever it wakes up.
        if s.state == SILENT && !matches!(c, Command::Abort | Command::Reset | Command::Disconnect) {
            return Err("the controller is not responding".into());
        }
        let needs_idle = match &c {
            Command::Run { .. } | Command::Probe { .. } | Command::TouchOff { .. } | Command::ProbeTop { .. } => {
                if s.restore.is_some() {
                    return Err(RESTORE_FIRST.into());
                }
                if s.state != "Idle" {
                    return Err(format!("the machine must be Idle, not {}", s.state));
                }
                true
            }
            Command::Restore => {
                if s.restore.is_none() {
                    return Err("there is no saved work zero to restore".into());
                }
                if s.state != "Idle" {
                    return Err(format!("the machine must be Idle, not {}", s.state));
                }
                true
            }
            Command::Line(_) | Command::Spindle { .. } => true,
            _ => false,
        };
        if needs_idle && s.task.is_some() {
            return Err("a job is already in progress".into());
        }
        drop(s);
        self.send(c)
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        let _ = self.tx.send(Command::Disconnect);
    }
}

struct Worker {
    link: Box<dyn Transport>,
    rx: Receiver<Command>,
    status: Arc<Mutex<Status>>,
    task: Option<Task>,
    /// Manual lines awaiting their `ok`.
    manual: usize,
    /// How long the controller may say nothing before the link is given up.
    quiet_limit: Duration,
    journal: Option<Arc<Journal>>,
    /// The stored work origin has been read from the controller.
    offsets_read: bool,
    /// The saved position has been checked, so new ones may be saved.
    compared: bool,
    lost: bool,
    saved_at: Instant,
    /// We sent a soft reset, so the next welcome banner is no surprise.
    expect_banner: bool,
    /// The controller has stopped answering.
    silent: bool,
    /// A `$H` is awaiting its reply: how many replies away it is.
    homing: Option<usize>,
}

impl Worker {
    fn run(&mut self) -> io::Result<()> {
        // Ask for the settings (spindle speed range) and the stored offsets, so
        // that the work position is right from the first report.
        self.manual = 2;
        self.write_line("$$")?;
        self.write_line("$#")?;
        let mut last_poll = Instant::now();
        let mut last_heard = Instant::now();
        loop {
            loop {
                match self.rx.try_recv() {
                    Ok(Command::Disconnect) | Err(TryRecvError::Disconnected) => {
                        self.close()?;
                        return Ok(());
                    }
                    Ok(c) => self.command(c)?,
                    Err(TryRecvError::Empty) => break,
                }
            }
            self.pump()?;
            if last_poll.elapsed() >= Duration::from_millis(150) {
                self.link.write(b"?")?;
                last_poll = Instant::now();
            }
            if let Some(line) = self.link.read_line(Duration::from_millis(10))? {
                last_heard = Instant::now();
                if std::mem::take(&mut self.silent) {
                    self.status.lock().unwrap().message = "The controller is answering again.".into();
                    // It may have restarted while we could not hear it.
                    self.recheck()?;
                }
                self.receive(line.trim())?;
            } else if last_heard.elapsed() > self.quiet_limit {
                if !self.silent {
                    // Best effort: stop motion and spindle.
                    self.stop()?;
                    self.silent = true;
                    self.expect_banner = false;
                    let mut s = self.status.lock().unwrap();
                    s.state = SILENT.into();
                    s.message = "The controller has stopped answering; waiting for it.".into();
                } else if last_heard.elapsed() > self.quiet_limit.saturating_add(PATIENCE) {
                    return Err(io::Error::new(io::ErrorKind::TimedOut, "the controller stopped responding"));
                }
            }
        }
    }

    fn write_line(&mut self, line: &str) -> io::Result<()> {
        self.status.lock().unwrap().record(format!("> {line}"));
        self.link.write(format!("{line}\n").as_bytes())
    }

    /// Feed hold, let the axes decelerate, then soft reset (stops the spindle).
    fn stop(&mut self) -> io::Result<()> {
        self.link.write(b"!")?;
        thread::sleep(Duration::from_millis(400));
        self.link.write(&[0x18])?;
        self.expect_banner = true;
        self.task = None;
        self.manual = 0;
        self.status.lock().unwrap().end_task(false);
        Ok(())
    }

    fn fail(&mut self, why: String) -> io::Result<()> {
        let had_task = self.task.is_some();
        if had_task {
            self.stop()?;
        }
        let mut s = self.status.lock().unwrap();
        s.message = if had_task { format!("Job stopped: {why}") } else { why };
        Ok(())
    }

    fn command(&mut self, c: Command) -> io::Result<()> {
        match c {
            Command::Line(l) => {
                if self.task.is_none() {
                    // Setting zero by hand takes the place of restoring it.
                    if l.starts_with("G10 ") {
                        self.status.lock().unwrap().restore = None;
                        if l.contains('X') {
                            self.lost = false;
                        }
                    }
                    if l == "$H" {
                        self.quiet_limit = HOMING_LIMIT;
                    }
                    self.manual += 1;
                    if l == "$H" {
                        self.homing = Some(self.manual);
                    }
                    self.write_line(&l)?;
                }
            }
            Command::Spindle { dir, speed } => {
                if self.task.is_none() {
                    let now = self.status.lock().unwrap().spindle;
                    let mut lines = Vec::new();
                    if dir == "off" {
                        lines.push("M5".to_string());
                    } else {
                        // Let the motor stop before driving it the other way.
                        if now != "off" && now != dir {
                            lines.extend(["M5".to_string(), "G4 P2".to_string()]);
                        }
                        let code = if dir == "ccw" { "M4" } else { "M3" };
                        lines.push(format!("{code} S{}", num(speed)));
                    }
                    for l in lines {
                        self.manual += 1;
                        self.write_line(&l)?;
                    }
                }
            }
            Command::Realtime(b) => self.link.write(&[b])?,
            Command::Restore => self.restore()?,
            Command::DiscardRestore => {
                self.status.lock().unwrap().restore = None;
                self.lost = false;
            }
            Command::Abort => {
                self.stop()?;
                self.status.lock().unwrap().message = "Stopped by user.".into();
            }
            Command::Reset => {
                self.stop()?;
                self.quiet_limit = QUIET_LIMIT;
                self.status.lock().unwrap().message =
                    "Controller reset. If it stays in Alarm, press Unlock.".into();
            }
            Command::Run { id, name, lines } => {
                if self.task.is_some() {
                    return Ok(());
                }
                let lines: Vec<String> = lines.into_iter().filter(|l| !l.starts_with('(')).collect();
                if let Some(long) = lines.iter().find(|l| l.len() >= RX_BUFFER) {
                    self.status.lock().unwrap().message = format!("G-code line too long: {long}");
                    return Ok(());
                }
                self.begin("run", id, name, lines.len());
                self.task = Some(Task::Stream { lines, next: 0, in_flight: VecDeque::new() });
            }
            Command::Probe { grid, params } => {
                if self.task.is_some() {
                    return Ok(());
                }
                self.begin("probe", String::new(), "Probing the surface".into(), grid.points());
                self.task = Some(Task::Script {
                    steps: probe_script(&grid, params),
                    waiting: false,
                    samples: Vec::new(),
                    contact: None,
                    map: Some((grid, vec![0.0; grid.points()], None)),
                });
            }
            Command::TouchOff { at, params, plate } => {
                if self.task.is_some() {
                    return Ok(());
                }
                self.begin("zero", String::new(), "Finding Z zero".into(), 1);
                self.task = Some(Task::Script {
                    steps: touch_off_script(at, None, params, plate),
                    waiting: false,
                    samples: Vec::new(),
                    contact: None,
                    map: None,
                });
            }
            Command::ProbeTop { params, plate } => {
                if self.task.is_some() {
                    return Ok(());
                }
                self.begin("measure", String::new(), "Measuring the material".into(), 1);
                self.task = Some(Task::Script {
                    steps: measure_script(params, plate),
                    waiting: false,
                    samples: Vec::new(),
                    contact: None,
                    map: None,
                });
            }
            Command::Disconnect => unreachable!("handled by run"),
        }
        Ok(())
    }

    /// Read the offsets again and compare with the saved position, as after connecting.
    fn recheck(&mut self) -> io::Result<()> {
        self.compared = false;
        self.offsets_read = false;
        let mut s = self.status.lock().unwrap();
        s.position_known = false;
        s.restore = None;
        drop(s);
        self.manual = 1;
        self.write_line("$#")
    }

    /// Disconnecting on purpose: leave the machine still, and note if all was well.
    fn close(&mut self) -> io::Result<()> {
        let (spinning, moving, well) = {
            let s = self.status.lock().unwrap();
            let moving = matches!(s.state.as_str(), "Run" | "Jog" | "Home");
            let well = self.compared
                && !self.lost
                && s.restore.is_none()
                && s.state == "Idle"
                && self.task.is_none();
            (s.spindle != "off", moving, well)
        };
        if self.task.is_some() || moving {
            self.stop()?;
        } else if spinning {
            self.write_line("M5")?;
        }
        if well && let Some(journal) = &self.journal {
            let wpos = self.status.lock().unwrap().wpos;
            journal.save(Saved { wpos, moving: false, lost: false, clean: true, at: now() });
        }
        Ok(())
    }

    fn restore(&mut self) -> io::Result<()> {
        let line = {
            let mut s = self.status.lock().unwrap();
            if self.task.is_some() {
                return Ok(());
            }
            let Some(r) = s.restore.take() else { return Ok(()) };
            // The head is where `r.mpos` was; give that spot its old work position.
            let [_, g92, tool] = s.offsets;
            let origin: [f64; 3] = std::array::from_fn(|i| r.mpos[i] - r.wpos[i] - g92[i] - tool[i]);
            s.offsets[0] = origin;
            s.apply_offsets();
            s.message = "Work zero restored. Check it before cutting.".into();
            format!("G10 L2 P1 X{} Y{} Z{}", num(origin[0]), num(origin[1]), num(origin[2]))
        };
        self.lost = false;
        self.manual += 1;
        self.write_line(&line)
    }

    /// Compare with the saved position once after connecting, then keep it current.
    fn remember(&mut self) {
        let Some(journal) = &self.journal else { return };
        let mut s = self.status.lock().unwrap();
        if !self.compared {
            if !self.offsets_read || !s.position_known || matches!(s.state.as_str(), "Run" | "Jog" | "Home") {
                return;
            }
            self.compared = true;
            if let Some(old) = journal.load() {
                let differs = (0..3).any(|i| (old.wpos[i] - s.wpos[i]).abs() > SAME_MM);
                if !old.clean && (differs || old.moving || old.lost) {
                    let Saved { wpos, moving, lost, at, .. } = old;
                    s.restore = Some(Restore { wpos, mpos: s.mpos, moving, lost, at });
                }
            }
        }
        // While a restore is pending, keep saving what it would restore, so
        // that jogging and reconnecting again do not lose it.
        let pending = s.restore;
        // Homing travel is not a jog: keep the figure from before it.
        let homing = self.homing.is_some() && pending.is_some();
        let new = Saved {
            wpos: match pending {
                Some(_) if homing => journal.load().map_or(s.wpos, |old| old.wpos),
                Some(r) => r.now(s.mpos),
                None => s.wpos,
            },
            moving: homing
                || s.task.is_some()
                || matches!(s.state.as_str(), "Run" | "Jog" | "Home")
                || pending.is_some_and(|r| r.moving),
            lost: self.lost || pending.is_some_and(|r| r.lost),
            clean: false,
            at: now(),
        };
        if let Some(old) = journal.load() {
            if (old.wpos, old.moving, old.lost, old.clean) == (new.wpos, new.moving, new.lost, false) {
                return;
            }
            // Starting and stopping are saved at once; travel in between, less often.
            if old.moving && new.moving && old.lost == new.lost && self.saved_at.elapsed() < SAVE_EVERY {
                return;
            }
        }
        self.saved_at = Instant::now();
        journal.save(new);
    }

    fn begin(&mut self, kind: &'static str, id: String, name: String, total: usize) {
        let mut s = self.status.lock().unwrap();
        s.message.clear();
        s.task = Some(Progress { kind, id, name, done: 0, total });
    }

    /// Send as much of the current task as GRBL can accept.
    fn pump(&mut self) -> io::Result<()> {
        if self.manual > 0 {
            return Ok(());
        }
        let Some(mut task) = self.task.take() else { return Ok(()) };
        // Acted on once the task is back in place, so that it can be stopped.
        let mut failure = None;
        match &mut task {
            Task::Stream { lines, next, in_flight } => {
                while let Some(line) = lines.get(*next) {
                    let used: usize = in_flight.iter().sum();
                    if used + line.len() + 1 > RX_BUFFER {
                        break;
                    }
                    in_flight.push_back(line.len() + 1);
                    *next += 1;
                    self.write_line(line)?;
                }
            }
            Task::Script { steps, waiting, samples, contact, map } => {
                while !*waiting {
                    let Some(step) = steps.pop_front() else { break };
                    let line = match step {
                        Step::Send(l) | Step::Probe(l) => l,
                        Step::Settle(index, p) => {
                            let Some(z) = agreed(samples) else {
                                if samples.len() < 3 {
                                    for s in again(p).into_iter().chain([Step::Settle(index, p)]).rev() {
                                        steps.push_front(s);
                                    }
                                    continue;
                                }
                                let read: Vec<_> = samples.iter().map(|z| num(*z)).collect();
                                failure = Some(format!(
                                    "the probe readings at one spot disagree (machine Z {}); \
                                     check the clip, and that the board is clean and held down",
                                    read.join(", ")
                                ));
                                break;
                            };
                            samples.clear();
                            *contact = Some(z);
                            if let (Some(i), Some((_, heights, reference))) = (index, map.as_mut()) {
                                heights[i] = z - *reference.get_or_insert(z);
                                if let Some(p) = self.status.lock().unwrap().task.as_mut() {
                                    p.done += 1;
                                }
                            }
                            continue;
                        }
                        Step::Measure(plate) => {
                            let Some(z) = *contact else {
                                failure = Some("probe returned no position".into());
                                break;
                            };
                            let mut s = self.status.lock().unwrap();
                            s.measured = Some(z - s.wco[2] - plate);
                            continue;
                        }
                        Step::ZeroZ(plate) => match *contact {
                            Some(z) => format!("G10 L2 P1 Z{}", num(z - plate)),
                            None => {
                                failure = Some("probe returned no position".into());
                                break;
                            }
                        },
                    };
                    *waiting = true;
                    self.write_line(&line)?;
                }
            }
        }
        self.task = Some(task);
        match failure {
            Some(why) => self.fail(why),
            None => Ok(()),
        }
    }

    fn receive(&mut self, line: &str) -> io::Result<()> {
        if line.is_empty() {
            return Ok(());
        }
        if line.starts_with('<') {
            self.quiet_limit = if self.manual == 0 { QUIET_LIMIT } else { self.quiet_limit };
            self.report(line);
            self.remember();
            return Ok(());
        }
        self.status.lock().unwrap().record(line.to_string());
        if let Some((key, value)) = line.split_once('=').filter(|(k, _)| k.starts_with('$')) {
            let mut s = self.status.lock().unwrap();
            let value: f64 = value.parse().unwrap_or(0.0);
            match key {
                "$30" => s.max_speed = value,
                "$32" => s.laser_mode = value != 0.0,
                _ => {}
            }
        } else if let Some(entry) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')).filter(|l| {
            ["G54:", "G92:", "TLO:"].iter().any(|k| l.starts_with(k))
        }) {
            self.offsets_read |= entry.starts_with("G54:");
            self.status.lock().unwrap().offset(entry);
        } else if line == "ok" {
            self.homing_reply(true);
            self.acknowledge();
        } else if let Some(code) = line.strip_prefix("error:") {
            // A refused `$H` moves nothing, so a pending restore still holds.
            self.homing_reply(false);
            if self.status.lock().unwrap().alarm.is_some() {
                // Lines still queued when the alarm hit are refused: expected.
                self.manual = self.manual.saturating_sub(1);
            } else if self.manual > 0 {
                self.manual -= 1;
                self.status.lock().unwrap().message = format!("GRBL error {code}");
            } else {
                self.fail(format!("GRBL error {code}"))?;
            }
        } else if let Some(code) = line.strip_prefix("ALARM:") {
            self.alarm(code);
            self.lost |= matches!(code, "1" | "3");
            self.remember();
        } else if let Some(body) = line.strip_prefix("[PRB:") {
            self.probe_result(body.trim_end_matches(']'))?;
        } else if line.starts_with("Grbl ") {
            // The controller restarted: whatever was queued is gone.
            self.manual = 0;
            self.homing = None;
            self.quiet_limit = QUIET_LIMIT;
            if self.task.is_some() {
                self.task = None;
                let mut s = self.status.lock().unwrap();
                s.end_task(false);
                s.message = "Job stopped: the controller reset unexpectedly.".into();
            }
            // A restart we did not ask for loses the machine position: compare
            // with what was saved, as after connecting.
            if !std::mem::take(&mut self.expect_banner) && self.compared {
                self.recheck()?;
            }
        }
        Ok(())
    }

    /// Homing gives the machine new coordinates, in which a pending restore
    /// means nothing.
    fn homing_reply(&mut self, ok: bool) {
        match self.homing {
            Some(n) if n > 1 => self.homing = Some(n - 1),
            Some(_) => {
                self.homing = None;
                let mut s = self.status.lock().unwrap();
                if ok && s.restore.take().is_some() {
                    self.lost = false;
                    s.message = "Homed. The saved work zero was dropped; check zero before cutting.".into();
                }
            }
            None => {}
        }
    }

    /// Drop the current job but leave the controller in Alarm, so that the
    /// user sees it and chooses when to reset and unlock.
    fn alarm(&mut self, code: &str) {
        let why = match code {
            "1" => "hard limit triggered; the position may be lost, so set zero again",
            "2" => "move exceeds machine travel",
            "3" => "reset while moving; the position may be lost, so set zero again",
            "4" => "the probe was already touching before the probe move",
            "5" => "the probe did not make contact (check the clip and lead)",
            "6" | "7" | "8" | "9" => "homing failed",
            _ => "see the GRBL alarm codes",
        };
        // After a limit alarm GRBL says nothing at all until it is reset.
        if matches!(code, "1" | "2") {
            self.quiet_limit = Duration::MAX;
        }
        self.manual = 0;
        self.task = None;
        // Homing that fails part way leaves the head somewhere unknown.
        let homing_failed = self.homing.take().is_some() && matches!(code, "6" | "7" | "8" | "9");
        let mut s = self.status.lock().unwrap();
        s.end_task(false);
        s.message.clear();
        if homing_failed && s.restore.take().is_some() {
            self.lost = true;
            s.message = "Homing failed, so the saved work zero was dropped. Set zero again.".into();
        }
        s.state = "Alarm".into();
        s.alarm = Some(format!("ALARM {code}: {why}"));
    }

    fn probe_result(&mut self, body: &str) -> io::Result<()> {
        let mut parts = body.split(':');
        let pos = parts.next().unwrap_or("");
        let success = parts.next() == Some("1");
        let z = pos.split(',').nth(2).and_then(|v| v.parse::<f64>().ok());
        let Some(Task::Script { samples, .. }) = self.task.as_mut() else {
            return Ok(());
        };
        let (true, Some(z)) = (success, z) else {
            return self.fail("probe failed to make contact".into());
        };
        samples.push(z);
        Ok(())
    }

    fn acknowledge(&mut self) {
        if self.manual > 0 {
            self.manual -= 1;
            return;
        }
        match self.task.as_mut() {
            Some(Task::Stream { in_flight, .. }) => {
                if in_flight.pop_front().is_some()
                    && let Some(p) = self.status.lock().unwrap().task.as_mut() {
                        p.done += 1;
                    }
            }
            Some(Task::Script { waiting, .. }) => *waiting = false,
            None => {}
        }
    }

    fn report(&mut self, line: &str) {
        let mut s = self.status.lock().unwrap();
        let mut fields = line.trim_start_matches('<').trim_end_matches('>').split('|');
        let state = fields.next().unwrap_or("").split(':').next().unwrap_or("").to_string();
        let xyz = |v: &str| -> Option<[f64; 3]> {
            let mut it = v.split(',').map(|n| n.parse::<f64>().ok());
            Some([it.next()??, it.next()??, it.next()??])
        };
        let (mut mpos, mut wpos) = (None, None);
        // The accessory field comes only alongside overrides; absent means off.
        let (mut overrides, mut spindle) = (false, "off");
        for f in fields {
            match f.split_once(':') {
                Some(("MPos", v)) => mpos = xyz(v),
                Some(("WPos", v)) => wpos = xyz(v),
                Some(("WCO", v)) => s.wco = xyz(v).unwrap_or(s.wco),
                Some(("FS", v)) => {
                    s.speed = v.split(',').nth(1).and_then(|n| n.parse().ok()).unwrap_or(s.speed);
                }
                Some(("Ov", _)) => overrides = true,
                Some(("A", v)) if v.contains('S') => spindle = "cw",
                Some(("A", v)) if v.contains('C') => spindle = "ccw",
                _ => {}
            }
        }
        if overrides {
            s.spindle = spindle;
        }
        s.position_known |= mpos.is_some() || wpos.is_some();
        if let Some(m) = mpos {
            s.mpos = m;
            s.wpos = std::array::from_fn(|i| m[i] - s.wco[i]);
        } else if let Some(w) = wpos {
            s.wpos = w;
            s.mpos = std::array::from_fn(|i| w[i] + s.wco[i]);
        }
        s.state = state;
        if s.state != "Alarm" {
            s.alarm = None;
        }
        if s.state != "Idle" {
            return;
        }
        // A task is complete once everything is acknowledged and motion ended.
        let complete = match &self.task {
            Some(Task::Stream { lines, next, in_flight }) => *next == lines.len() && in_flight.is_empty(),
            Some(Task::Script { steps, waiting, .. }) => steps.is_empty() && !*waiting,
            None => false,
        };
        if complete {
            let mut warning = String::new();
            if let Some(Task::Script { map: Some((grid, z, _)), .. }) = self.task.take() {
                let map = HeightMap { grid, z };
                warning = odd_warning(&map);
                s.probed = Some(map);
            }
            self.task = None;
            if let Some(p) = s.end_task(true) {
                s.message = format!("{} finished.{warning}", p.name);
            }
        }
    }
}

/// Seconds since the Unix epoch.
fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Points that may be swarf or a bad contact rather than the board.
fn odd_warning(map: &HeightMap) -> String {
    let odd = map.odd_points();
    if odd.is_empty() {
        return String::new();
    }
    let at: Vec<_> = odd.iter().take(6).map(|p| format!("X{:.1} Y{:.1}", p[0], p[1])).collect();
    let more = if odd.len() > at.len() { format!(" and {} more", odd.len() - at.len()) } else { String::new() };
    format!(
        " CHECK BEFORE MILLING: the height at {}{more} differs sharply from the points around it. \
         Look for swarf or a loose board there, then probe again.",
        at.join(", ")
    )
}

/// Back off from a contact and probe the same spot again, more slowly.
fn again(p: ProbeParams) -> [Step; 2] {
    [
        Step::Send(format!("G91 G0 Z{}", num(REPROBE_LIFT))),
        Step::Probe(format!("G91 G38.2 Z-{} F{}", num(REPROBE_LIFT + 0.5), num((p.feed / 2.0).max(1.0)))),
    ]
}

/// Probe a spot with `first`, then again, and settle on a height.
fn measure(first: String, index: Option<usize>, p: ProbeParams) -> impl Iterator<Item = Step> {
    [Step::Probe(first)].into_iter().chain(again(p)).chain([Step::Settle(index, p)])
}

fn touch_off_script(at: Option<[f64; 2]>, index: Option<usize>, p: ProbeParams, plate: f64) -> VecDeque<Step> {
    let mut steps = VecDeque::from([
        Step::Send("G21 G90 G94 G54".into()),
        Step::Send("G92.1".into()),
    ]);
    if let Some([x, y]) = at {
        steps.push_back(Step::Send(format!("G91 G0 Z{}", num(p.clearance))));
        steps.push_back(Step::Send(format!("G90 G0 X{} Y{}", num(x), num(y))));
    }
    steps.extend(measure(format!("G91 G38.2 Z-{} F{}", num(p.first_reach()), num(p.feed)), index, p));
    steps.push_back(Step::Send("G90".into()));
    steps.push_back(Step::ZeroZ(plate));
    // Clear of the plate as well as the surface it stands on.
    steps.push_back(Step::Send(format!("G0 Z{}", num(plate + p.clearance))));
    steps
}

/// Probe down from where the bit is, note the height and back off.
fn measure_script(p: ProbeParams, plate: f64) -> VecDeque<Step> {
    let mut steps = VecDeque::from([Step::Send("G21 G90 G94 G54".into()), Step::Send("G92.1".into())]);
    steps.extend(measure(format!("G91 G38.2 Z-{} F{}", num(p.first_reach()), num(p.feed)), None, p));
    steps.push_back(Step::Measure(plate));
    steps.push_back(Step::Send(format!("G91 G0 Z{}", num(p.clearance))));
    steps.push_back(Step::Send("G90".into()));
    steps
}

/// The first point defines work Z zero; the rest are probed relative to it.
fn probe_script(grid: &Grid, p: ProbeParams) -> VecDeque<Step> {
    // The zeroing probe is also the first grid point.
    let (first, at) = grid.visit(0);
    let mut steps = touch_off_script(Some(at), Some(first), p, 0.0);
    for i in 1..grid.points() {
        let (index, [x, y]) = grid.visit(i);
        steps.push_back(Step::Send(format!("G90 G0 X{} Y{}", num(x), num(y))));
        steps.extend(measure(format!("G38.2 Z-{} F{}", num(p.depth), num(p.feed)), Some(index), p));
        // Rise only a little from where the surface was, so that there is
        // little to creep back down at the next point.
        steps.push_back(Step::Send(format!("G91 G0 Z{}", num(p.lift))));
    }
    // Leave the controller in absolute mode, well clear of the board.
    steps.push_back(Step::Send(format!("G90 G0 Z{}", num(p.clearance))));
    steps
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait(m: &Machine, f: impl Fn(&Status) -> bool) {
        let start = Instant::now();
        while !f(&m.status.lock().unwrap()) {
            let s = m.status.lock().unwrap().clone();
            assert!(start.elapsed() < Duration::from_secs(20), "timed out: {s:?}");
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn wait_for(f: impl Fn() -> bool) {
        let start = Instant::now();
        while !f() {
            assert!(start.elapsed() < Duration::from_secs(20), "timed out");
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn connect() -> Machine {
        let m = Machine::connect(Box::new(sim::Simulator::new(5000.0)), "sim").unwrap();
        wait(&m, |s| s.state == "Idle");
        m
    }

    const PARAMS: ProbeParams = ProbeParams { feed: 25.0, depth: 2.0, clearance: 1.5, lift: 0.5 };

    fn jog_to_board(m: &Machine) {
        m.request(Command::Line("G0 Z-6".into())).unwrap();
        wait(m, |s| (s.mpos[2] + 6.0).abs() < 1e-3 && s.state == "Idle");
    }

    #[test]
    fn probes_a_grid_that_matches_the_surface() {
        let m = connect();
        jog_to_board(&m);
        let grid = Grid { x0: 2.0, y0: 2.0, dx: 20.0, dy: 15.0, nx: 4, ny: 3 };
        m.request(Command::Probe { grid, params: PARAMS }).unwrap();
        wait(&m, |s| s.probed.is_some());
        let s = m.status.lock().unwrap();
        let map = s.probed.as_ref().unwrap();
        map.validate().unwrap();
        for i in 0..grid.points() {
            let (index, p) = grid.visit(i);
            let want = sim::surface(p[0], p[1]) - sim::surface(2.0, 2.0);
            assert!((map.z[index] - want).abs() < 0.002, "{index}: {} {want}", map.z[index]);
        }
        // Work zero was set on the surface at the reference point.
        assert!((s.wco[2] - sim::surface(2.0, 2.0)).abs() < 0.002);
    }

    /// A simulator whose chosen probe readings are off by the given amounts.
    struct Noisy(sim::Simulator, VecDeque<f64>);

    impl Transport for Noisy {
        fn write(&mut self, data: &[u8]) -> io::Result<()> {
            self.0.write(data)
        }
        fn read_line(&mut self, timeout: Duration) -> io::Result<Option<String>> {
            let line = self.0.read_line(timeout)?;
            Ok(line.map(|l| {
                let Some(body) = l.strip_prefix("[PRB:") else { return l };
                let off = self.1.pop_front().unwrap_or(0.0);
                let (pos, ok) = body.trim_end_matches(']').split_once(':').unwrap();
                let mut v: Vec<f64> = pos.split(',').map(|n| n.parse().unwrap()).collect();
                v[2] += off;
                format!("[PRB:{:.3},{:.3},{:.3}:{ok}]", v[0], v[1], v[2])
            }))
        }
    }

    fn probe_with(errors: &[f64]) -> Machine {
        let link = Box::new(Noisy(sim::Simulator::new(5000.0), errors.iter().copied().collect()));
        let m = Machine::connect(link, "sim").unwrap();
        wait(&m, |s| s.state == "Idle");
        jog_to_board(&m);
        let grid = Grid { x0: 2.0, y0: 2.0, dx: 20.0, dy: 15.0, nx: 2, ny: 2 };
        m.request(Command::Probe { grid, params: PARAMS }).unwrap();
        m
    }

    #[test]
    fn one_bad_reading_is_outvoted() {
        // The first reading of the second point is 0.15 mm high.
        let m = probe_with(&[0.0, 0.0, 0.15]);
        wait(&m, |s| s.probed.is_some());
        let s = m.status.lock().unwrap();
        let want = sim::surface(22.0, 2.0) - sim::surface(2.0, 2.0);
        assert!((s.probed.as_ref().unwrap().z[1] - want).abs() < 0.002);
        assert!(s.message.starts_with("Probing the surface finished"), "{}", s.message);
    }

    #[test]
    fn readings_that_never_agree_stop_the_probing() {
        let m = probe_with(&[0.0, 0.1, 0.2]);
        wait(&m, |s| s.message.contains("disagree") && s.task.is_none());
        assert!(m.status.lock().unwrap().probed.is_none());
    }

    #[test]
    fn reads_position_and_offsets_on_connect() {
        let mut board = sim::Simulator::new(5000.0);
        // A work origin stored on the controller before this connection.
        board.write(b"G10 L2 P1 X-20 Y-10 Z-3\n").unwrap();
        let m = Machine::connect(Box::new(board), "sim").unwrap();
        wait(&m, |s| s.position_known && s.wco == [-20.0, -10.0, -3.0]);
        wait(&m, |s| s.mpos == [0.0; 3] && s.wpos == [20.0, 10.0, 3.0]);
    }

    /// A simulator whose cable can be pulled, or which can fall silent.
    struct Cable(sim::Simulator, Arc<std::sync::atomic::AtomicBool>);

    struct Deaf(sim::Simulator, Arc<std::sync::atomic::AtomicBool>);

    impl Transport for Deaf {
        fn write(&mut self, data: &[u8]) -> io::Result<()> {
            if self.1.load(std::sync::atomic::Ordering::Relaxed) {
                return Ok(());
            }
            self.0.write(data)
        }
        fn read_line(&mut self, timeout: Duration) -> io::Result<Option<String>> {
            if self.1.load(std::sync::atomic::Ordering::Relaxed) {
                thread::sleep(timeout);
                return Ok(None);
            }
            self.0.read_line(timeout)
        }
    }

    #[test]
    fn rides_out_a_silence_but_not_for_ever() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let deaf = Arc::new(AtomicBool::new(false));
        let link = Box::new(Deaf(sim::Simulator::new(5000.0), deaf.clone()));
        let m = Machine::connect(link, "sim").unwrap();
        wait(&m, |s| s.state == "Idle");

        deaf.store(true, Ordering::Relaxed);
        wait(&m, |s| s.state == SILENT);
        assert!(m.request(Command::Line("G0 X1".into())).is_err());
        deaf.store(false, Ordering::Relaxed);
        wait(&m, |s| s.state == "Idle" && s.connected && s.position_known);

        deaf.store(true, Ordering::Relaxed);
        wait(&m, |s| !s.connected);
        assert!(m.status.lock().unwrap().message.starts_with("Connection lost"));
    }

    impl Transport for Cable {
        fn write(&mut self, data: &[u8]) -> io::Result<()> {
            self.0.write(data)
        }
        fn read_line(&mut self, timeout: Duration) -> io::Result<Option<String>> {
            if self.1.load(std::sync::atomic::Ordering::Relaxed) {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            self.0.read_line(timeout)
        }
    }

    fn pull(m: Machine, cable: &std::sync::atomic::AtomicBool) {
        cable.store(true, std::sync::atomic::Ordering::Relaxed);
        wait(&m, |s| !s.connected);
    }

    #[test]
    fn work_zero_can_be_restored_after_the_link_fails() {
        let journal = Journal::open(None);
        let open = || {
            let cable = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let link = Box::new(Cable(sim::Simulator::new(5000.0), cable.clone()));
            let m = Machine::connect_with(link, "sim", Some(journal.clone())).unwrap();
            wait(&m, |s| s.state == "Idle");
            (m, cable)
        };
        let (m, cable) = open();
        m.request(Command::Line("G0 X30 Y20 Z-4".into())).unwrap();
        wait(&m, |s| s.mpos == [30.0, 20.0, -4.0]);
        m.request(Command::Line("G10 L20 P1 X5 Y6 Z7".into())).unwrap();
        wait(&m, |_| journal.load().is_some_and(|s| s.wpos == [5.0, 6.0, 7.0] && !s.moving));
        pull(m, &cable);

        // A restarted controller counts from where the head is.
        let (m, cable) = open();
        wait(&m, |s| s.restore.is_some());
        let run = Command::Run { id: "a".into(), name: "x".into(), lines: vec!["G0 X0".into()] };
        assert_eq!(m.request(run).unwrap_err(), RESTORE_FIRST);
        // Jogging and dropping the link again keeps the figures right.
        m.request(Command::Line("$J=G91 G21 X2 Y0 Z0 F500".into())).unwrap();
        wait(&m, |_| journal.load().is_some_and(|s| s.wpos == [7.0, 6.0, 7.0] && !s.moving));
        pull(m, &cable);

        let (m, _) = open();
        wait(&m, |s| s.restore.is_some());
        m.request(Command::Line("$J=G91 G21 X1 Y0 Z0 F500".into())).unwrap();
        wait(&m, |s| s.mpos[0] == 1.0 && s.state == "Idle");
        m.request(Command::Restore).unwrap();
        wait(&m, |s| s.restore.is_none() && s.wpos == [8.0, 6.0, 7.0]);

        // Disconnecting on purpose is no error: nothing is offered afterwards.
        wait(&m, |_| journal.load().is_some_and(|s| s.wpos == [8.0, 6.0, 7.0] && !s.clean));
        drop(m);
        wait_for(|| journal.load().is_some_and(|s| s.clean));
        let (m, _) = open();
        wait(&m, |_| journal.load().is_some_and(|s| !s.clean));
        assert!(m.status.lock().unwrap().restore.is_none());
    }

    /// A controller with homing switched off.
    struct NoHoming(sim::Simulator, VecDeque<String>);

    impl Transport for NoHoming {
        fn write(&mut self, data: &[u8]) -> io::Result<()> {
            if data == b"$H\n" {
                self.1.push_back("error:5".into());
                return Ok(());
            }
            self.0.write(data)
        }
        fn read_line(&mut self, timeout: Duration) -> io::Result<Option<String>> {
            match self.1.pop_front() {
                Some(l) => Ok(Some(l)),
                None => self.0.read_line(timeout),
            }
        }
    }

    /// A journal whose position disagrees with a freshly started simulator.
    fn stale_journal() -> Arc<Journal> {
        let journal = Journal::open(None);
        journal.save(Saved { wpos: [5.0, 6.0, 7.0], moving: false, lost: false, clean: false, at: 0 });
        journal
    }

    #[test]
    fn homing_drops_a_pending_restore() {
        let link = Box::new(sim::Simulator::new(5000.0));
        let m = Machine::connect_with(link, "sim", Some(stale_journal())).unwrap();
        wait(&m, |s| s.restore.is_some() && s.state == "Idle");
        m.request(Command::Line("$H".into())).unwrap();
        wait(&m, |s| s.restore.is_none() && s.message.starts_with("Homed."));
        assert!(m.request(Command::Restore).is_err());
    }

    #[test]
    fn refused_homing_keeps_a_pending_restore() {
        let link = Box::new(NoHoming(sim::Simulator::new(5000.0), VecDeque::new()));
        let m = Machine::connect_with(link, "sim", Some(stale_journal())).unwrap();
        wait(&m, |s| s.restore.is_some() && s.state == "Idle");
        m.request(Command::Line("$H".into())).unwrap();
        wait(&m, |s| s.message == "GRBL error 5");
        assert!(m.status.lock().unwrap().restore.is_some());
    }

    #[test]
    fn manual_spindle_control() {
        let m = connect();
        wait(&m, |s| s.max_speed == 10000.0);
        for (dir, speed) in [("cw", 800.0), ("ccw", 500.0), ("off", 0.0)] {
            m.request(Command::Spindle { dir, speed }).unwrap();
            wait(&m, |s| s.spindle == dir && (dir == "off" || s.speed == speed));
        }
    }

    #[test]
    fn streams_a_long_program() {
        let m = connect();
        let lines: Vec<String> = (0..200).map(|i| format!("G1 X{} Y{} F500", i % 20, i % 7)).collect();
        m.request(Command::Run { id: "a".into(), name: "test".into(), lines }).unwrap();
        wait(&m, |s| s.message == "test finished.");
        let s = m.status.lock().unwrap();
        assert!((s.mpos[0] - 19.0).abs() < 1e-3);
        assert!(s.outcomes.len() == 1 && s.outcomes[0].completed && s.outcomes[0].id == "a");
    }

    #[test]
    fn missed_probe_stops_with_an_alarm() {
        let m = connect();
        // 8 mm above the board: out of reach of the first probe.
        m.request(Command::TouchOff { at: None, params: PARAMS, plate: 0.0 }).unwrap();
        wait(&m, |s| s.alarm.as_ref().is_some_and(|a| a.starts_with("ALARM 5")));
        wait(&m, |s| s.state == "Alarm" && s.task.is_none());
        // Reset leaves it locked; unlock clears the alarm.
        m.request(Command::Reset).unwrap();
        wait(&m, |s| s.message.starts_with("Controller reset"));
        thread::sleep(Duration::from_millis(400));
        assert_eq!(m.status.lock().unwrap().state, "Alarm");
        m.request(Command::Line("$X".into())).unwrap();
        wait(&m, |s| s.state == "Idle" && s.alarm.is_none());
    }

    #[test]
    fn a_touch_plate_is_taken_off_and_the_head_stays_put() {
        let m = connect();
        m.request(Command::Line("$J=G91 G21 X12 Y7 Z-6 F2000".into())).unwrap();
        wait(&m, |s| s.state == "Idle" && s.mpos[2] < -5.99);
        let touch = |plate| {
            m.request(Command::TouchOff { at: None, params: PARAMS, plate }).unwrap();
            wait(&m, |s| s.task.as_ref().is_some_and(|t| t.kind == "zero"));
            wait(&m, |s| s.task.is_none() && s.state == "Idle");
            thread::sleep(Duration::from_millis(300));
            m.status.lock().unwrap().clone()
        };
        let bare = touch(0.0);
        let plated = touch(2.0);
        // Both end the clearance above the plate, which is 2 mm higher.
        assert!((bare.wpos[2] - PARAMS.clearance).abs() < 0.01, "{:?}", bare.wpos);
        assert!((plated.wpos[2] - PARAMS.clearance - 2.0).abs() < 0.01, "{:?}", plated.wpos);
        assert!((plated.mpos[0] - 12.0).abs() < 1e-3 && (plated.mpos[1] - 7.0).abs() < 1e-3);
    }

    #[test]
    fn the_top_of_the_stock_is_measured_from_zero() {
        let m = connect();
        m.request(Command::Line("$J=G91 G21 Z-6 F2000".into())).unwrap();
        wait(&m, |s| s.state == "Idle" && s.mpos[2] < -5.99);
        m.request(Command::TouchOff { at: None, params: PARAMS, plate: 0.0 }).unwrap();
        wait(&m, |s| s.task.as_ref().is_some_and(|t| t.kind == "zero"));
        wait(&m, |s| s.task.is_none() && s.state == "Idle");
        thread::sleep(Duration::from_millis(300));
        let zero = m.status.lock().unwrap().wco;
        // The same surface, with a 1 mm plate on it, is 1 mm below zero.
        m.request(Command::ProbeTop { params: PARAMS, plate: 1.0 }).unwrap();
        wait(&m, |s| s.measured.is_some());
        wait(&m, |s| s.task.is_none() && s.state == "Idle");
        let s = m.status.lock().unwrap();
        assert!((s.measured.unwrap() + 1.0).abs() < 0.02, "{:?}", s.measured);
        assert_eq!(s.wco, zero);
    }

    #[test]
    fn abort_clears_the_job() {
        let m = Machine::connect(Box::new(sim::Simulator::new(1.0)), "sim").unwrap();
        wait(&m, |s| s.state == "Idle");
        m.request(Command::Run { id: "b".into(), name: "slow".into(), lines: vec!["G1 X100 F100".into()] }).unwrap();
        wait(&m, |s| s.state == "Run");
        m.send(Command::Abort).unwrap();
        wait(&m, |s| s.task.is_none() && s.state == "Idle");
        let s = m.status.lock().unwrap();
        assert!(s.mpos[0] < 5.0);
        assert!(s.outcomes.len() == 1 && !s.outcomes[0].completed && s.outcomes[0].id == "b");
    }
}
