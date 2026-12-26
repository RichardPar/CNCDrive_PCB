//! A simulated GRBL 1.1 machine with a slightly warped board on its bed.

use super::Transport;
use std::collections::VecDeque;
use std::io;
use std::thread;
use std::time::{Duration, Instant};

/// Machine Z of the simulated board surface.
pub fn surface(x: f64, y: f64) -> f64 {
    -8.0 + 0.12 * x / 100.0 - 0.08 * y / 100.0 + 0.05 * (x / 25.0).sin() * (y / 20.0).cos()
}

struct Motion {
    from: [f64; 3],
    to: [f64; 3],
    /// Seconds of simulated travel left and done.
    total: f64,
    done: f64,
    jog: bool,
    reply: Vec<String>,
}

pub struct Simulator {
    speed: f64,
    mpos: [f64; 3],
    offset: [f64; 3],
    absolute: bool,
    rapid: bool,
    feed: f64,
    held: bool,
    /// 3 or 4 while the spindle runs.
    spindle: Option<u8>,
    rpm: f64,
    alarm: bool,
    input: Vec<u8>,
    lines: VecDeque<String>,
    output: VecDeque<String>,
    motion: Option<Motion>,
    clock: Instant,
}

impl Simulator {
    /// `speed` multiplies real time: 20.0 runs jobs twenty times faster.
    pub fn new(speed: f64) -> Self {
        Simulator {
            speed,
            mpos: [0.0; 3],
            offset: [0.0; 3],
            absolute: true,
            rapid: true,
            feed: 100.0,
            held: false,
            spindle: None,
            rpm: 0.0,
            alarm: false,
            input: Vec::new(),
            lines: VecDeque::new(),
            output: VecDeque::from(["Grbl 1.1h ['$' for help]".to_string()]),
            motion: None,
            clock: Instant::now(),
        }
    }

    fn advance(&mut self) {
        let dt = self.clock.elapsed().as_secs_f64() * self.speed;
        self.clock = Instant::now();
        if self.held {
            return;
        }
        let mut budget = dt;
        loop {
            if let Some(m) = self.motion.as_mut() {
                let take = budget.min(m.total - m.done);
                m.done += take;
                budget -= take;
                let t = if m.total > 0.0 { m.done / m.total } else { 1.0 };
                self.mpos = std::array::from_fn(|i| m.from[i] + (m.to[i] - m.from[i]) * t);
                if m.done + 1e-12 < m.total {
                    return;
                }
                let m = self.motion.take().unwrap();
                self.mpos = m.to;
                self.output.extend(m.reply);
            }
            match self.lines.pop_front() {
                Some(l) => self.execute(&l),
                None => return,
            }
        }
    }

    fn start(&mut self, to: [f64; 3], feed: f64, jog: bool, reply: Vec<String>) {
        let d: f64 = (0..3).map(|i| (to[i] - self.mpos[i]).powi(2)).sum::<f64>().sqrt();
        let total = d / feed.max(1.0) * 60.0;
        self.motion = Some(Motion { from: self.mpos, to, total, done: 0.0, jog, reply });
    }

    fn execute(&mut self, line: &str) {
        let line = line.trim().to_uppercase();
        let ok = || vec!["ok".to_string()];
        if line.is_empty() {
            self.output.extend(ok());
            return;
        }
        if line == "$$" {
            let dump = ["$13=0", "$30=10000", "$32=0", "ok"];
            self.output.extend(dump.map(String::from));
            return;
        }
        if line == "$#" {
            let [x, y, z] = self.offset;
            self.output.push_back(format!("[G54:{x:.3},{y:.3},{z:.3}]"));
            self.output.extend(["[G92:0.000,0.000,0.000]", "[TLO:0.000]", "ok"].map(String::from));
            return;
        }
        if line == "$X" {
            self.alarm = false;
            self.output.extend(ok());
            return;
        }
        if line == "$H" {
            self.alarm = false;
            self.start([0.0; 3], 1000.0, false, ok());
            return;
        }
        if self.alarm {
            self.output.push_back("error:9".into());
            return;
        }
        let jog = line.starts_with("$J=");
        let body = line.strip_prefix("$J=").unwrap_or(&line);

        // Split into (letter, value) words.
        let mut words: Vec<(char, f64)> = Vec::new();
        let chars: Vec<char> = body.chars().filter(|c| !c.is_whitespace()).collect();
        let mut i = 0;
        while i < chars.len() {
            let letter = chars[i];
            let mut j = i + 1;
            while j < chars.len() && (chars[j].is_ascii_digit() || "+-.".contains(chars[j])) {
                j += 1;
            }
            match chars[i + 1..j].iter().collect::<String>().parse() {
                Ok(v) if letter.is_ascii_alphabetic() => words.push((letter, v)),
                _ => {
                    self.output.push_back("error:2".into());
                    return;
                }
            }
            i = j;
        }

        let has_g = |v: f64| words.iter().any(|w| w.0 == 'G' && (w.1 - v).abs() < 1e-9);
        let value = |c: char| words.iter().find(|w| w.0 == c).map(|w| w.1);
        let axes = [value('X'), value('Y'), value('Z')];
        let mut absolute = self.absolute;
        if has_g(90.0) {
            absolute = true;
        }
        if has_g(91.0) {
            absolute = false;
        }
        if !jog {
            self.absolute = absolute;
            if has_g(0.0) {
                self.rapid = true;
            }
            if has_g(1.0) {
                self.rapid = false;
            }
            if let Some(f) = value('F') {
                self.feed = f;
            }
        }
        if let Some(s) = value('S') {
            self.rpm = s;
        }
        match value('M').map(|m| m as u32) {
            Some(3) => self.spindle = Some(3),
            Some(4) => self.spindle = Some(4),
            Some(2 | 5 | 30) => self.spindle = None,
            _ => {}
        }
        if has_g(10.0) {
            let relative_to_tool = value('L') == Some(20.0);
            for (i, a) in axes.iter().enumerate() {
                if let Some(v) = a {
                    self.offset[i] = if relative_to_tool { self.mpos[i] - v } else { *v };
                }
            }
            self.output.extend(ok());
            return;
        }
        if has_g(92.1) || has_g(4.0) || axes.iter().all(Option::is_none) {
            self.output.extend(ok());
            return;
        }
        let target: [f64; 3] = std::array::from_fn(|i| match axes[i] {
            Some(v) if absolute => v + self.offset[i],
            Some(v) => self.mpos[i] + v,
            None => self.mpos[i],
        });
        if has_g(38.2) {
            let ground = surface(target[0], target[1]);
            if self.mpos[2] <= ground + 1e-9 {
                self.alarm = true;
                self.output.push_back("ALARM:4".into());
            } else if target[2] <= ground {
                let hit = [target[0], target[1], ground];
                let prb = format!("[PRB:{:.3},{:.3},{:.3}:1]", hit[0], hit[1], hit[2]);
                self.start(hit, self.feed, false, vec![prb, "ok".into()]);
            } else {
                self.alarm = true;
                self.start(target, self.feed, false, vec!["ALARM:5".into()]);
            }
            return;
        }
        let feed = if jog {
            value('F').unwrap_or(500.0)
        } else if self.rapid {
            1000.0
        } else {
            self.feed
        };
        self.start(target, feed, jog, ok());
    }

    fn realtime(&mut self, b: u8) -> bool {
        match b {
            b'?' => {
                self.advance();
                let state = if self.alarm && self.motion.is_none() {
                    "Alarm"
                } else if self.held {
                    "Hold:0"
                } else {
                    match &self.motion {
                        Some(m) if m.jog => "Jog",
                        Some(_) => "Run",
                        None => "Idle",
                    }
                };
                let p = |v: [f64; 3]| format!("{:.3},{:.3},{:.3}", v[0], v[1], v[2]);
                let (speed, accessory) = match self.spindle {
                    Some(3) => (self.rpm, "|A:S"),
                    Some(_) => (self.rpm, "|A:C"),
                    None => (0.0, ""),
                };
                self.output.push_back(format!(
                    "<{state}|MPos:{}|FS:0,{speed}|WCO:{}|Ov:100,100,100{accessory}>",
                    p(self.mpos),
                    p(self.offset)
                ));
            }
            b'!' => {
                self.advance();
                self.held = self.motion.is_some();
            }
            b'~' => {
                self.clock = Instant::now();
                self.held = false;
            }
            0x18 => {
                self.motion = None;
                self.lines.clear();
                self.input.clear();
                self.held = false;
                self.spindle = None;
                self.absolute = true;
                self.output.clear();
                self.output.push_back("Grbl 1.1h ['$' for help]".into());
            }
            0x85 => {
                self.advance();
                if self.motion.as_ref().is_some_and(|m| m.jog) {
                    let m = self.motion.take().unwrap();
                    self.output.extend(m.reply);
                }
            }
            _ => return false,
        }
        true
    }
}

impl Transport for Simulator {
    fn write(&mut self, data: &[u8]) -> io::Result<()> {
        for &b in data {
            if self.realtime(b) {
                continue;
            }
            if b == b'\n' {
                let line = String::from_utf8_lossy(&self.input).into_owned();
                self.input.clear();
                self.lines.push_back(line);
            } else {
                self.input.push(b);
            }
        }
        Ok(())
    }

    fn read_line(&mut self, timeout: Duration) -> io::Result<Option<String>> {
        let deadline = Instant::now() + timeout;
        loop {
            self.advance();
            if let Some(l) = self.output.pop_front() {
                return Ok(Some(l));
            }
            if Instant::now() >= deadline {
                return Ok(None);
            }
            thread::sleep(Duration::from_millis(1));
        }
    }
}
