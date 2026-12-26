//! Excellon drill file parser.

use crate::geom::Pt;
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hole {
    pub at: Pt,
    pub dia: f64,
    /// End of a routed slot.
    pub to: Option<Pt>,
}

#[derive(Debug, Clone, Default)]
pub struct DrillFile {
    pub holes: Vec<Hole>,
    pub warnings: Vec<String>,
}

pub fn parse(text: &str) -> Result<DrillFile, String> {
    let mut out = DrillFile::default();
    let mut tools: HashMap<u32, f64> = HashMap::new();
    let mut scale = 1.0;
    let mut decimals = 3i32;
    let mut digits = 6i32;
    let mut leading_included = false; // "LZ": leading zeros kept, trailing omitted
    let mut header = false;
    let mut saw_header = false;
    let mut tool: Option<f64> = None;
    let mut pos: Pt = [0.0, 0.0];
    let mut routing = false;
    let mut tool_down = false;

    for (n, raw) in text.lines().enumerate() {
        let line = raw.trim();
        let err = |m: String| format!("drill line {}: {m}", n + 1);
        if line.is_empty() || line.starts_with(';') {
            continue;
        }
        if line == "M48" {
            header = true;
            saw_header = true;
            continue;
        }
        if line == "%" || line == "M95" {
            header = false;
            continue;
        }
        if line.starts_with("METRIC") || line.starts_with("INCH") || line == "M71" || line == "M72" {
            let inch = line.starts_with("INCH") || line == "M72";
            scale = if inch { 25.4 } else { 1.0 };
            (digits, decimals) = if inch { (6, 4) } else { (6, 3) };
            for part in line.split(',').skip(1) {
                match part {
                    "LZ" => leading_included = true,
                    "TZ" => leading_included = false,
                    p if p.contains('.') => {
                        let (i, d) = p.split_once('.').unwrap_or_default();
                        decimals = d.len() as i32;
                        digits = (i.len() + d.len()) as i32;
                    }
                    _ => {}
                }
            }
            continue;
        }
        // Tool definition or selection.
        if let Some(rest) = line.strip_prefix('T') {
            let num_end = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
            if let Ok(t) = rest[..num_end].parse::<u32>() {
                if let Some(c) = rest.find('C') {
                    let tail = &rest[c + 1..];
                    let end = tail.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(tail.len());
                    let d: f64 = tail[..end].parse().map_err(|_| err("bad tool diameter".into()))?;
                    tools.insert(t, d * scale);
                }
                if !header {
                    tool = if t == 0 {
                        None
                    } else {
                        Some(*tools.get(&t).ok_or_else(|| err(format!("tool T{t} is not defined")))?)
                    };
                }
                continue;
            }
        }
        if header {
            continue;
        }
        match line {
            "M15" => {
                tool_down = true;
                continue;
            }
            "M16" | "M17" => {
                tool_down = false;
                continue;
            }
            "G05" => {
                routing = false;
                continue;
            }
            "G90" | "M30" | "M00" => continue,
            "G91" => return Err(err("incremental coordinates are not supported".into())),
            _ => {}
        }

        let coord = |s: &str| -> Result<f64, String> {
            let bad = || err(format!("bad coordinate '{s}'"));
            if s.contains('.') {
                return Ok(s.parse::<f64>().map_err(|_| bad())? * scale);
            }
            let (sign, d) = match s.strip_prefix('-') {
                Some(r) => (-1.0, r),
                None => (1.0, s.strip_prefix('+').unwrap_or(s)),
            };
            let mut v = d.parse::<u64>().map_err(|_| bad())? as f64;
            if leading_included {
                v *= 10f64.powi(digits - d.len() as i32);
            }
            Ok(sign * v / 10f64.powi(decimals) * scale)
        };
        let xy = |s: &str, from: Pt| -> Result<Option<Pt>, String> {
            let mut p = from;
            let mut any = false;
            for (axis, idx) in [('X', 0), ('Y', 1)] {
                if let Some(i) = s.find(axis) {
                    let tail = &s[i + 1..];
                    let end = tail.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(tail.len());
                    p[idx] = coord(&tail[..end])?;
                    any = true;
                }
            }
            Ok(any.then_some(p))
        };

        let mut body = line;
        let mut linear = false;
        if let Some(r) = body.strip_prefix("G00") {
            routing = true;
            body = r;
        } else if let Some(r) = body.strip_prefix("G01") {
            linear = true;
            body = r;
        } else if body.starts_with("G02") || body.starts_with("G03") {
            return Err(err("routed arcs are not supported".into()));
        }

        if let Some((a, b)) = body.split_once("G85") {
            let start = xy(a, pos)?.unwrap_or(pos);
            let end = xy(b, start)?.ok_or_else(|| err("slot without end point".into()))?;
            let dia = tool.ok_or_else(|| err("slot with no tool selected".into()))?;
            out.holes.push(Hole { at: start, dia, to: Some(end) });
            pos = end;
            continue;
        }
        let Some(p) = xy(body, pos)? else {
            if body.starts_with('X') || body.starts_with('Y') {
                return Err(err(format!("cannot read '{line}'")));
            }
            continue;
        };
        if routing || linear {
            if linear && tool_down {
                let dia = tool.ok_or_else(|| err("route with no tool selected".into()))?;
                out.holes.push(Hole { at: pos, dia, to: Some(p) });
            }
        } else {
            let dia = tool.ok_or_else(|| err("hole with no tool selected".into()))?;
            out.holes.push(Hole { at: p, dia, to: None });
        }
        pos = p;
    }
    if !saw_header {
        return Err("not an Excellon drill file (no M48 header)".into());
    }
    if out.holes.is_empty() {
        out.warnings.push("drill file contains no holes".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metric_decimal_with_slot() {
        let d = parse("M48\nMETRIC\nT1C0.800\nT2C1.0\n%\nG90\nG05\nT1\nX1.5Y-2.0\nY3.0\nT2\nX0Y0G85X2.0Y0\nM30\n").unwrap();
        assert_eq!(d.holes.len(), 3);
        assert_eq!(d.holes[1].at, [1.5, 3.0]);
        assert_eq!(d.holes[2].to, Some([2.0, 0.0]));
    }

    #[test]
    fn inch_trailing_zeros() {
        let d = parse("M48\nINCH,TZ\nT1C0.0400\n%\nT1\nX10000Y005000\nM30\n").unwrap();
        assert!((d.holes[0].at[0] - 25.4).abs() < 1e-9);
        assert!((d.holes[0].at[1] - 12.7).abs() < 1e-9);
        assert!((d.holes[0].dia - 1.016).abs() < 1e-9);
    }

    #[test]
    fn routed_slot() {
        let d = parse("M48\nMETRIC\nT1C1.0\n%\nT1\nG00X1.0Y1.0\nM15\nG01X4.0Y1.0\nM16\nG05\nX9Y9\nM30\n").unwrap();
        assert_eq!(d.holes.len(), 2);
        assert_eq!(d.holes[0].to, Some([4.0, 1.0]));
        assert_eq!(d.holes[1].to, None);
    }
}
