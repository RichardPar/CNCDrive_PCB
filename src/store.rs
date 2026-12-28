//! Settings that outlive the server: the last ones used, and named profiles.

use crate::flat::FlatSettings;
use crate::project::Settings;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;

const MAX_PROFILES: usize = 100;
const MAX_TOOLS: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Vbit,
    Drill,
    Endmill,
}

/// A bit the user owns.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Tool {
    pub kind: Kind,
    /// Diameter; for a V bit, the width of its tip.
    pub dia: f64,
    /// Included angle of a V bit, degrees.
    #[serde(default)]
    pub angle: f64,
    /// How a V bit carves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub iso: Option<Carving>,
    /// How a drill is run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drill: Option<Drilling>,
    /// How an end mill is run in flat work. PCB milling has its own settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mill: Option<Carving>,
}

/// How fast a V bit is run. Depth, passes and overlap describe the job, not the
/// bit, so they are not here.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Carving {
    pub feed: f64,
    pub plunge: f64,
    pub spindle: u32,
}

impl Carving {
    fn of(s: &Settings) -> Self {
        Carving {
            feed: s.iso_feed,
            plunge: s.iso_plunge,
            spindle: s.iso_spindle,
        }
    }

    fn apply(&self, s: &mut Settings) {
        s.iso_feed = self.feed;
        s.iso_plunge = self.plunge;
        s.iso_spindle = self.spindle;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Drilling {
    pub plunge: f64,
    pub peck: f64,
    pub spindle: u32,
}

impl Drilling {
    fn of(s: &Settings) -> Self {
        Drilling { plunge: s.drill_plunge, peck: s.peck, spindle: s.drill_spindle }
    }

    fn apply(&self, s: &mut Settings) {
        s.drill_plunge = self.plunge;
        s.peck = self.peck;
        s.drill_spindle = self.spindle;
    }
}

impl Tool {
    fn check(&self) -> Result<(), String> {
        let (lo, hi) = match self.kind {
            Kind::Vbit => (0.0, 3.0),
            Kind::Drill => (0.1, 10.0),
            Kind::Endmill => (0.2, 10.0),
        };
        if !(lo..=hi).contains(&self.dia) {
            return Err(format!("the size must be between {lo} and {hi} mm"));
        }
        if self.kind == Kind::Vbit && !(5.0..=150.0).contains(&self.angle) {
            return Err("the V bit angle must be between 5 and 150 degrees".into());
        }
        let mut s = Settings::default();
        self.iso.inspect(|c| c.apply(&mut s));
        self.drill.inspect(|d| d.apply(&mut s));
        if let Some(m) = self.mill {
            (s.mill_feed, s.mill_plunge, s.spindle) = (m.feed, m.plunge, m.spindle);
        }
        s.validate()?;
        Ok(())
    }
}

/// Give settings to any bit that should have them and does not.
fn equip(tools: &mut [Tool], from: &Settings) -> bool {
    let mut changed = false;
    for t in tools {
        match t.kind {
            Kind::Vbit if t.iso.is_none() => t.iso = Some(Carving::of(from)),
            Kind::Drill if t.drill.is_none() => t.drill = Some(Drilling::of(from)),
            Kind::Endmill if t.mill.is_none() => {
                t.mill = Some(Carving { feed: from.mill_feed, plunge: from.mill_plunge, spindle: from.spindle });
            }
            _ => continue,
        }
        changed = true;
    }
    changed
}

/// What the list holds before the user changes it.
fn starting_tools() -> Vec<Tool> {
    let tool = |kind, dia, angle| Tool { kind, dia, angle, iso: None, drill: None, mill: None };
    vec![
        tool(Kind::Vbit, 0.1, 30.0),
        tool(Kind::Drill, 0.8, 0.0),
        tool(Kind::Drill, 1.0, 0.0),
        tool(Kind::Endmill, 1.0, 0.0),
    ]
}
/// Raised when saved settings need bringing up to date.
const VERSION: u32 = 4;

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    version: u32,
    last: Settings,
    /// The profile the last settings came from or were saved to.
    active: Option<String>,
    profiles: BTreeMap<String, Settings>,
    /// Shared by every profile. `None` until the list is first changed.
    tools: Option<Vec<Tool>>,
    /// The flat milling stock and what each layer name is set to do.
    flat: FlatSettings,
}

impl Saved {
    fn step_drilling(&mut self) {
        let step = Settings::default().peck;
        for s in std::iter::once(&mut self.last).chain(self.profiles.values_mut()) {
            if s.peck < 0.1 {
                s.peck = step;
            }
        }
        for d in self.tools.iter_mut().flatten().filter_map(|t| t.drill.as_mut()) {
            if d.peck < 0.1 {
                d.peck = step;
            }
        }
    }
}

#[derive(Debug, Default)]
pub struct Store {
    /// `None` keeps everything in memory only.
    file: Option<PathBuf>,
    saved: Saved,
    /// Nothing had been saved before this run.
    pub fresh: bool,
    /// Why the last read or write failed.
    pub problem: Option<String>,
}

impl Store {
    pub fn open(dir: Option<PathBuf>) -> Store {
        let file = dir.map(|d| d.join("settings.json"));
        let mut store = Store { file, fresh: true, ..Store::default() };
        store.saved.version = VERSION;
        let Some(path) = store.file.clone() else {
            store.equip_bits();
            return store;
        };
        match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<Saved>(&bytes) {
                Ok(mut saved) => {
                    // Drilling straight to depth is no longer offered. Do this
                    // before checking, or such settings would be thrown away.
                    saved.step_drilling();
                    // A hand-edited file must not get unsafe values to the machine.
                    saved.profiles.retain(|_, s| s.validate().is_ok());
                    if let Some(tools) = saved.tools.as_mut() {
                        tools.retain(|t| t.check().is_ok());
                    }
                    if saved.flat.validate().is_err() {
                        saved.flat = FlatSettings::default();
                    }
                    if saved.last.validate().is_err() {
                        saved.last = Settings::default();
                    }
                    if saved.version < 1 {
                        // Start the tool list with the usual bits. Profiles are left alone.
                        let d = Settings::default();
                        saved.last.vbit_angle = d.vbit_angle;
                        saved.last.vbit_tip = d.vbit_tip;
                        if saved.last.drill_bits.is_empty() {
                            saved.last.drill_bits = d.drill_bits;
                        }
                    }
                    if saved.version < 2 {
                        // The V bit used to share the spindle speed.
                        saved.last.iso_spindle = saved.last.spindle;
                        saved.profiles.values_mut().for_each(|p| p.iso_spindle = p.spindle);
                    }
                    if saved.version < 3 {
                        // One drill is chosen now, and it has its own spindle speed.
                        for p in std::iter::once(&mut saved.last).chain(saved.profiles.values_mut()) {
                            p.drill_bits.truncate(1);
                            p.drill_spindle = p.spindle;
                        }
                    }
                    if saved.version < 4 && saved.last.passes == 1 {
                        // Two isolation passes are now the usual choice.
                        saved.last.passes = 2;
                    }
                    let outdated = saved.version < VERSION;
                    saved.version = VERSION;
                    store.saved = saved;
                    store.fresh = false;
                    if outdated {
                        store.write();
                    }
                }
                Err(e) => {
                    // Keep the damaged file for the user rather than writing over it.
                    let aside = path.with_extension("json.bad");
                    let _ = std::fs::rename(&path, &aside);
                    store.problem = Some(format!("Saved settings could not be read ({e}); kept as {}.", aside.display()));
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                store.problem = Some(format!("Saved settings could not be read: {e}"));
                store.file = None;
            }
        }
        store.equip_bits();
        store
    }

    /// Fill in settings for bits that have none, from those last used.
    fn equip_bits(&mut self) {
        let mut tools = self.tools();
        if equip(&mut tools, &self.saved.last) {
            self.saved.tools = Some(tools);
            // Not worth creating a file for on a brand new installation.
            if !self.fresh {
                self.write();
            }
        }
    }

    /// Settings belonging to the chosen bits come from their entries in the list.
    pub fn sync_bits(&self, s: &mut Settings) {
        let listed = |kind, angle: f64, dia: f64| {
            self.saved.tools.iter().flatten().find(move |t| t.kind == kind && t.angle == angle && t.dia == dia)
        };
        if let Some(carving) = listed(Kind::Vbit, s.vbit_angle, s.vbit_tip).and_then(|t| t.iso) {
            carving.apply(s);
        }
        let chosen = match s.drill_bits[..] {
            [dia] => listed(Kind::Drill, 0.0, dia).and_then(|t| t.drill),
            _ => None,
        };
        if let Some(drilling) = chosen {
            drilling.apply(s);
        }
    }

    pub fn last(&self) -> Settings {
        self.saved.last.clone()
    }

    pub fn names(&self) -> impl Iterator<Item = &String> {
        self.saved.profiles.keys()
    }

    pub fn active(&self) -> Option<&str> {
        self.saved.active.as_deref()
    }

    /// Whether `current` differs from the active profile.
    pub fn modified(&self, current: &Settings) -> bool {
        self.active().and_then(|n| self.saved.profiles.get(n)).is_some_and(|p| {
            let mut p = p.clone();
            self.sync_bits(&mut p);
            p != *current
        })
    }

    pub fn tools(&self) -> Vec<Tool> {
        self.saved.tools.clone().unwrap_or_else(starting_tools)
    }

    /// Replace the tool list, kept sorted and without repeats.
    pub fn set_tools(&mut self, mut tools: Vec<Tool>) -> Result<(), String> {
        if tools.len() > MAX_TOOLS {
            return Err("too many tools in the list".into());
        }
        tools.iter().try_for_each(Tool::check)?;
        for t in &mut tools {
            if t.kind != Kind::Vbit {
                (t.angle, t.iso) = (0.0, None);
            }
            if t.kind != Kind::Drill {
                t.drill = None;
            }
            if t.kind != Kind::Endmill {
                t.mill = None;
            }
        }
        equip(&mut tools, &self.saved.last);
        tools.sort_by(|a, b| a.kind.cmp(&b.kind).then(a.angle.total_cmp(&b.angle)).then(a.dia.total_cmp(&b.dia)));
        // One entry per bit; a later one replaces an earlier one.
        tools.reverse();
        let mut seen = Vec::new();
        tools.retain(|t| {
            let bit = (t.kind, t.angle, t.dia);
            let new = !seen.contains(&bit);
            seen.push(bit);
            new
        });
        tools.reverse();
        self.saved.tools = Some(tools);
        self.write();
        self.problem.clone().map_or(Ok(()), Err)
    }

    pub fn flat(&self) -> FlatSettings {
        self.saved.flat.clone()
    }

    pub fn remember_flat(&mut self, current: &FlatSettings) {
        if self.saved.flat != *current {
            self.saved.flat = current.clone();
            self.write();
        }
    }

    pub fn remember(&mut self, current: &Settings) {
        if self.saved.last != *current {
            self.saved.last = current.clone();
            self.write();
        }
    }

    pub fn save_profile(&mut self, name: &str, current: &Settings) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 40 || name.chars().any(char::is_control) {
            return Err("a profile name needs 1 to 40 characters".into());
        }
        if self.saved.profiles.len() >= MAX_PROFILES && !self.saved.profiles.contains_key(name) {
            return Err("too many profiles; delete one first".into());
        }
        self.saved.profiles.insert(name.into(), current.clone());
        self.saved.active = Some(name.into());
        self.saved.last = current.clone();
        self.write();
        self.problem.clone().map_or(Ok(()), Err)
    }

    /// The settings of a profile, which becomes the active one.
    pub fn load_profile(&mut self, name: &str) -> Result<Settings, String> {
        let s = self.saved.profiles.get(name).cloned().ok_or("no such profile")?;
        self.saved.active = Some(name.into());
        self.saved.last = s.clone();
        self.write();
        Ok(s)
    }

    pub fn delete_profile(&mut self, name: &str) -> Result<(), String> {
        self.saved.profiles.remove(name).ok_or("no such profile")?;
        if self.active() == Some(name) {
            self.saved.active = None;
        }
        self.write();
        Ok(())
    }

    /// Replace the file in one step, so a power cut cannot leave half of it.
    fn write(&mut self) {
        let Some(path) = &self.file else { return };
        let result = (|| -> std::io::Result<()> {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let tmp = path.with_extension("json.tmp");
            let mut f = std::fs::File::create(&tmp)?;
            f.write_all(&serde_json::to_vec_pretty(&self.saved)?)?;
            f.sync_all()?;
            std::fs::rename(&tmp, path)
        })();
        self.problem = result.err().map(|e| format!("Settings could not be saved: {e}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("cncdrive-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn settings_and_profiles_survive_a_restart() {
        let d = dir("profiles");
        let mut store = Store::open(Some(d.clone()));
        assert!(store.fresh);
        let fine = Settings { vbit_angle: 20.0, ..Settings::default() };
        store.save_profile(" Fine pitch ", &fine).unwrap();
        let wide = Settings { pcb_width: 150.0, ..Settings::default() };
        store.remember(&wide);
        assert!(store.modified(&wide));

        let mut again = Store::open(Some(d.clone()));
        assert!(!again.fresh);
        assert_eq!(again.last(), wide);
        assert_eq!(again.names().collect::<Vec<_>>(), ["Fine pitch"]);
        assert_eq!(again.load_profile("Fine pitch").unwrap(), fine);
        assert!(!again.modified(&fine));
        again.delete_profile("Fine pitch").unwrap();
        assert_eq!(Store::open(Some(d.clone())).names().count(), 0);
        assert!(again.save_profile("  ", &fine).is_err());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn older_settings_gain_the_usual_bits_once() {
        let d = dir("upgrade");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("settings.json"), r#"{"last":{"drill_bits":[],"pcb_width":80}}"#).unwrap();
        let mut store = Store::open(Some(d.clone()));
        assert_eq!((store.last().drill_bits, store.last().pcb_width), (vec![0.8], 80.0));
        assert_eq!(store.last().passes, 2);
        // Clearing the list afterwards sticks.
        store.remember(&Settings { drill_bits: Vec::new(), ..store.last() });
        assert!(Store::open(Some(d.clone())).last().drill_bits.is_empty());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn tool_list_is_kept_and_checked() {
        let d = dir("tools");
        let mut store = Store::open(Some(d.clone()));
        assert_eq!(store.tools().len(), 4);
        let mut tools = store.tools();
        tools.push(Tool { kind: Kind::Drill, dia: 1.5, angle: 9.0, iso: None, drill: None, mill: None });
        tools.push(Tool { kind: Kind::Drill, dia: 0.8, angle: 0.0, iso: None, drill: None, mill: None });
        store.set_tools(tools).unwrap();
        let kept = Store::open(Some(d.clone())).tools();
        assert_eq!(kept.iter().filter(|t| t.kind == Kind::Drill).map(|t| t.dia).collect::<Vec<_>>(), [0.8, 1.0, 1.5]);
        assert!(store.set_tools(vec![Tool { kind: Kind::Vbit, dia: 0.1, angle: 0.0, iso: None, drill: None, mill: None }]).is_err());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn each_v_bit_keeps_its_own_settings() {
        let d = dir("vbits");
        std::fs::create_dir_all(&d).unwrap();
        // Saved by an earlier version, with the settings shared.
        std::fs::write(d.join("settings.json"), r#"{"version":1,"last":{"iso_feed":150,"spindle":900}}"#).unwrap();
        let mut store = Store::open(Some(d.clone()));
        let first = store.tools()[0].iso.unwrap();
        assert_eq!((first.feed, first.spindle), (150.0, 900));

        let mut tools = store.tools();
        let fine = Carving { feed: 80.0, ..first };
        tools.push(Tool { kind: Kind::Vbit, dia: 0.1, angle: 20.0, iso: Some(fine), drill: None, mill: None });
        store.set_tools(tools).unwrap();
        let mut s = Settings { vbit_angle: 20.0, vbit_tip: 0.1, passes: 3, ..store.last() };
        store.sync_bits(&mut s);
        assert_eq!((s.iso_feed, s.passes), (80.0, 3));
        // Depth and passes are the job's business and no bit changes them.
        s.extra_depth = 0.07;
        s.vbit_angle = 30.0;
        store.sync_bits(&mut s);
        assert_eq!((s.iso_feed, s.passes, s.extra_depth), (150.0, 3, 0.07));

        let mut tools = store.tools();
        let slow = Drilling { plunge: 30.0, peck: 0.5, spindle: 700 };
        tools.iter_mut().find(|t| t.kind == Kind::Drill && t.dia == 1.0).unwrap().drill = Some(slow);
        store.set_tools(tools).unwrap();
        s.drill_bits = vec![1.0];
        store.sync_bits(&mut s);
        assert_eq!((s.drill_plunge, s.peck, s.drill_spindle), (30.0, 0.5, 700));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn saved_full_depth_drilling_becomes_stepped() {
        let d = dir("peck");
        std::fs::create_dir_all(&d).unwrap();
        let old = r#"{"version":3,"last":{"peck":0,"pcb_width":80},"profiles":{"a":{"peck":0}},
            "tools":[{"kind":"drill","dia":0.8,"drill":{"plunge":70,"peck":0,"spindle":900}}]}"#;
        std::fs::write(d.join("settings.json"), old).unwrap();
        let mut store = Store::open(Some(d.clone()));
        assert_eq!((store.last().peck, store.last().pcb_width), (0.5, 80.0));
        assert_eq!(store.load_profile("a").unwrap().peck, 0.5);
        assert_eq!(store.tools()[0].drill.unwrap(), Drilling { plunge: 70.0, peck: 0.5, spindle: 900 });
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_damaged_file_is_kept_aside() {
        let d = dir("damaged");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("settings.json"), "{ not json").unwrap();
        let store = Store::open(Some(d.clone()));
        assert_eq!(store.last(), Settings::default());
        assert!(store.problem.is_some() && d.join("settings.json.bad").exists());
        std::fs::remove_dir_all(d).unwrap();
    }
}
