//! GRBL 1.1 G-code output, with optional heightmap compensation.

use crate::cam::{Operation, P3};
use crate::geom::{dist, Pt};
use crate::heightmap::HeightMap;
use std::fmt::Write;

/// Generate the program for one operation (one tool). Depths are measured from
/// the surface, which is `top` above work zero, adjusted by `map`.
/// `lift` is how far above the work the tool is left at the end, for changing it.
pub fn program(o: &Operation, top: f64, safe_z: f64, lift: f64, map: Option<&HeightMap>) -> Vec<String> {
    let surface = |p: Pt| top + map.map_or(0.0, |m| m.at(p));
    let safe = top + safe_z + map.map_or(0.0, |m| m.max());
    let mut out = vec![
        format!("({})", o.name.replace(['(', ')'], " ")),
        format!("(Tool: {})", o.tool.replace(['(', ')'], " ")),
        "G21 G90 G94 G17".into(),
        format!("G0 Z{}", num(safe)),
        format!("M3 S{}", o.spindle),
        "G4 P3".into(),
    ];
    let xy = |p: Pt| format!("X{} Y{}", num(p[0]), num(p[1]));

    for path in &o.paths {
        let Some(first) = path.first() else { continue };
        let start = [first[0], first[1]];
        out.push(format!("G0 {}", xy(start)));
        // Approach quickly to just above the surface, then plunge.
        out.push(format!("G0 Z{}", num(surface(start) + 0.5)));
        out.push(format!("G1 Z{} F{}", num(surface(start) + first[2]), num(o.plunge)));
        let mut feed = 0.0;
        for w in path.windows(2) {
            cut_segment(&mut out, w[0], w[1], o, top, map, &mut feed);
        }
        out.push(format!("G0 Z{}", num(safe)));
    }

    for &hole in &o.drills {
        let top = surface(hole);
        out.push(format!("G0 {}", xy(hole)));
        out.push(format!("G0 Z{}", num(top + 0.5)));
        // GRBL has no canned drilling cycles, so pecks are written out.
        let step = if o.peck > 0.0 { o.peck } else { o.drill_depth };
        let pecks = (o.drill_depth / step).ceil().max(1.0) as usize;
        for i in 1..=pecks {
            let z = top - (step * i as f64).min(o.drill_depth);
            out.push(format!("G1 Z{} F{}", num(z), num(o.plunge)));
            if i < pecks {
                out.push(format!("G0 Z{}", num(top + 0.5)));
                out.push(format!("G0 Z{}", num(z + 0.2)));
            }
        }
        out.push(format!("G0 Z{}", num(safe)));
    }

    out.push("M5".into());
    // Up out of the way before going home, never lower than between cuts.
    let end = (top + lift).max(safe);
    if end > safe {
        out.push(format!("G0 Z{}", num(end)));
    }
    out.push("G0 X0 Y0".into());
    out.push("M2".into());
    out
}

fn cut_segment(
    out: &mut Vec<String>,
    a: P3,
    b: P3,
    o: &Operation,
    top: f64,
    map: Option<&HeightMap>,
    feed: &mut f64,
) {
    let (pa, pb) = ([a[0], a[1]], [b[0], b[1]]);
    let len = dist(pa, pb);
    if len < 1e-9 && (a[2] - b[2]).abs() < 1e-9 {
        return;
    }
    let vertical = len < 1e-9;
    let want = if vertical {
        o.plunge
    } else if b[2] < a[2] - 1e-9 {
        // Going down a slope, the Z part is a plunge and is held to that rate.
        let drop = a[2] - b[2];
        o.feed.min(o.plunge * len.hypot(drop) / drop)
    } else {
        o.feed
    };
    let pieces = match map {
        Some(m) if !vertical => (len / m.step()).ceil().max(1.0) as usize,
        _ => 1,
    };
    for i in 1..=pieces {
        let t = i as f64 / pieces as f64;
        let p = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
        let z = top + a[2] + (b[2] - a[2]) * t + map.map_or(0.0, |m| m.at(p));
        let mut line = format!("G1 X{} Y{} Z{}", num(p[0]), num(p[1]), num(z));
        if *feed != want {
            let _ = write!(line, " F{}", num(want));
            *feed = want;
        }
        out.push(line);
    }
}

/// Format to 3 decimals without trailing zeros.
pub fn num(v: f64) -> String {
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.into() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::heightmap::Grid;

    fn op() -> Operation {
        Operation {
            id: "isolation".into(),
            name: "Test".into(),
            tool: "V".into(),
            tool_dia: 0.2,
            feed: 200.0,
            plunge: 50.0,
            spindle: 10000,
            paths: vec![vec![[0.0, 0.0, -0.1], [10.0, 0.0, -0.1]]],
            drills: vec![],
            drill_depth: 0.0,
            peck: 0.0,
            minutes: 0.0,
            cut_length: 0.0,
        }
    }

    #[test]
    fn follows_the_surface() {
        let grid = Grid { x0: 0.0, y0: 0.0, dx: 10.0, dy: 10.0, nx: 2, ny: 2 };
        let map = HeightMap { grid, z: vec![0.0, 0.2, 0.0, 0.2] };
        let g = program(&op(), 0.0, 2.0, 2.0, Some(&map));
        assert!(g.contains(&"G0 Z2.2".to_string()));
        assert!(g.contains(&"G1 X4 Y0 Z-0.02".to_string()), "{g:#?}");
        assert!(g.contains(&"G1 X10 Y0 Z0.1".to_string()));
    }

    #[test]
    fn pecks_reach_depth() {
        let mut o = op();
        o.paths.clear();
        o.drills = vec![[1.0, 2.0]];
        o.drill_depth = 1.9;
        o.peck = 0.8;
        let g = program(&o, 0.0, 2.0, 2.0, None);
        let plunges: Vec<_> = g.iter().filter(|l| l.starts_with("G1 Z")).collect();
        assert_eq!(plunges, ["G1 Z-0.8 F50", "G1 Z-1.6 F50", "G1 Z-1.9 F50"]);
    }

    #[test]
    fn a_raised_surface_lifts_every_move() {
        let mut o = op();
        o.drills = vec![[1.0, 2.0]];
        o.drill_depth = 0.5;
        let g = program(&o, 12.0, 2.0, 2.0, None);
        assert!(g.contains(&"G0 Z14".to_string()) && g.contains(&"G1 X10 Y0 Z11.9 F200".to_string()), "{g:#?}");
        assert!(g.contains(&"G1 Z11.5 F50".to_string()));
        assert!(!g.iter().any(|l| l.contains("Z-")));
    }

    #[test]
    fn ends_high_enough_to_change_the_bit() {
        let g = program(&op(), 12.0, 2.0, 20.0, None);
        let end = g.len() - 4;
        assert_eq!(g[end..], ["M5", "G0 Z32", "G0 X0 Y0", "M2"]);
    }

    #[test]
    fn numbers() {
        assert_eq!(num(-0.0001), "0");
        assert_eq!(num(1.5), "1.5");
        assert_eq!(num(10.0), "10");
    }
}
