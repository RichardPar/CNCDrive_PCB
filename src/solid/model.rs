//! Triangle meshes from STL and STEP files.

use serde::Serialize;

/// Corners in millimetres, anticlockwise seen from outside.
pub type Triangle = [[f64; 3]; 3];

const MAX_TRIANGLES: usize = 2_000_000;
/// How far a STEP surface may be from the triangles standing for it, mm.
const STEP_TOLERANCE: f64 = 0.02;

#[derive(Debug, Clone, Serialize)]
pub struct Model {
    #[serde(skip)]
    pub triangles: Vec<Triangle>,
    pub warnings: Vec<String>,
}

/// Read a model; the file's extension says what it is.
pub fn load(name: &str, bytes: &[u8]) -> Result<Model, String> {
    let lower = name.to_ascii_lowercase();
    let mut model = if lower.ends_with(".stl") {
        stl(bytes)?
    } else if lower.ends_with(".step") || lower.ends_with(".stp") {
        step(bytes)?
    } else {
        return Err("choose an STL or STEP file".into());
    };
    model.triangles.retain(|t| t.iter().flatten().all(|v| v.is_finite() && v.abs() < 1e6));
    if model.triangles.is_empty() {
        return Err("there is no solid shape in this file".into());
    }
    // A mesh written inside out encloses a negative volume.
    let volume: f64 = model.triangles.iter().map(|[a, b, c]| dot(*a, cross(*b, *c))).sum();
    if volume < 0.0 {
        model.triangles.iter_mut().for_each(|t| t.swap(1, 2));
    }
    Ok(model)
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn too_many() -> String {
    "the model has too many triangles; export it more coarsely".into()
}

/// STL carries no units, so millimetres are taken.
fn stl(bytes: &[u8]) -> Result<Model, String> {
    let mut triangles = Vec::new();
    // Binary files give their count, and their length follows from it. Some
    // start with "solid" too, so the length decides.
    let count = bytes.get(80..84).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
    if let Some(n) = count.filter(|n| bytes.len() == 84 + n.saturating_mul(50)) {
        if n > MAX_TRIANGLES {
            return Err(too_many());
        }
        for record in bytes[84..].as_chunks::<50>().0 {
            // Twelve bytes of normal, then three corners.
            let value = |i: usize| f32::from_le_bytes([record[i], record[i + 1], record[i + 2], record[i + 3]]) as f64;
            triangles.push(std::array::from_fn(|v| std::array::from_fn(|a| value(12 + v * 12 + a * 4))));
        }
    } else {
        let text = std::str::from_utf8(bytes).map_err(|_| "this is not a readable STL file")?;
        let mut corners = Vec::new();
        let mut words = text.split_ascii_whitespace();
        while let Some(word) = words.next() {
            if word != "vertex" {
                continue;
            }
            let mut corner = [0.0; 3];
            for c in &mut corner {
                *c = words.next().and_then(|w| w.parse().ok()).ok_or("the STL has a damaged vertex")?;
            }
            corners.push(corner);
            if corners.len() == 3 {
                triangles.push([corners[0], corners[1], corners[2]]);
                corners.clear();
                if triangles.len() > MAX_TRIANGLES {
                    return Err(too_many());
                }
            }
        }
        if triangles.is_empty() {
            return Err("this is not a readable STL file".into());
        }
    }
    Ok(Model { triangles, warnings: vec!["STL files do not give units: millimetres are assumed.".into()] })
}

fn step(bytes: &[u8]) -> Result<Model, String> {
    let options = stepmesh::Options {
        linear_deflection: STEP_TOLERANCE,
        max_triangles: Some(MAX_TRIANGLES),
        // Real CAD files have edges a little off their surfaces.
        max_boundary_gap: Some(0.05),
        ..Default::default()
    };
    let mesh = stepmesh::read_step(bytes, &options)
        .map_err(|e| format!("this STEP file cannot be read ({e}). Export the part as STL instead."))?;
    let mut triangles = Vec::new();
    for solid in &mesh.solids {
        triangles.extend(solid.triangles.iter().map(|t| t.map(|i| solid.positions[i as usize])));
    }
    let mut warnings = Vec::new();
    if mesh.solids.len() > 1 {
        warnings.push(format!("The file holds {} solids, which are cut together as placed.", mesh.solids.len()));
    }
    Ok(Model { triangles, warnings })
}

/// The model scaled, turned, and moved so that its lowest X and Y are at
/// `corner` and its highest point is at height `top`. Returns its size too.
pub fn place(model: &Model, scale: f64, turn: [f64; 3], corner: [f64; 2], top: f64) -> (Vec<Triangle>, [f64; 3]) {
    let spin = |p: [f64; 3]| {
        let mut p = [p[0] * scale, p[1] * scale, p[2] * scale];
        // About X, then Y, then Z.
        for (axis, degrees) in turn.iter().enumerate() {
            let (s, c) = match *degrees {
                0.0 => continue,
                90.0 => (1.0, 0.0),
                180.0 => (0.0, -1.0),
                270.0 => (-1.0, 0.0),
                d => d.to_radians().sin_cos(),
            };
            let (i, j) = ((axis + 1) % 3, (axis + 2) % 3);
            (p[i], p[j]) = (p[i] * c - p[j] * s, p[i] * s + p[j] * c);
        }
        p
    };
    let mut triangles: Vec<Triangle> = model.triangles.iter().map(|t| t.map(spin)).collect();
    let mut low = [f64::INFINITY; 3];
    let mut high = [f64::NEG_INFINITY; 3];
    for p in triangles.iter().flatten() {
        for i in 0..3 {
            low[i] = low[i].min(p[i]);
            high[i] = high[i].max(p[i]);
        }
    }
    let shift = [corner[0] - low[0], corner[1] - low[1], top - high[2]];
    for p in triangles.iter_mut().flatten() {
        *p = [p[0] + shift[0], p[1] + shift[1], p[2] + shift[2]];
    }
    (triangles, [high[0] - low[0], high[1] - low[1], high[2] - low[2]])
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// An ASCII STL of a box from the origin, as a CAD program would write it.
    pub fn box_stl(x: f64, y: f64, z: f64) -> String {
        let c = |i: usize| [if i & 1 > 0 { x } else { 0.0 }, if i & 2 > 0 { y } else { 0.0 }, if i & 4 > 0 { z } else { 0.0 }];
        // Each face as four corners, anticlockwise from outside.
        let faces = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
        let mut out = String::from("solid box\n");
        for f in faces {
            for t in [[f[0], f[1], f[2]], [f[0], f[2], f[3]]] {
                out += "facet normal 0 0 0\nouter loop\n";
                for i in t {
                    let p = c(i);
                    out += &format!("vertex {} {} {}\n", p[0], p[1], p[2]);
                }
                out += "endloop\nendfacet\n";
            }
        }
        out + "endsolid box\n"
    }

    #[test]
    fn reads_both_kinds_of_stl_and_places_them() {
        let ascii = load("a.STL", box_stl(10.0, 20.0, 5.0).as_bytes()).unwrap();
        assert_eq!(ascii.triangles.len(), 12);
        let mut binary = vec![0u8; 80];
        binary.extend((ascii.triangles.len() as u32).to_le_bytes());
        for t in &ascii.triangles {
            binary.extend([0; 12]);
            t.iter().flatten().for_each(|v| binary.extend((*v as f32).to_le_bytes()));
            binary.extend([0; 2]);
        }
        assert_eq!(load("b.stl", &binary).unwrap().triangles, ascii.triangles);

        // Turned a quarter about Z, at twice the size, its top 1 mm down.
        let (placed, size) = place(&ascii, 2.0, [0.0, 0.0, 90.0], [5.0, 6.0], -1.0);
        assert_eq!(size, [40.0, 20.0, 10.0]);
        let low = placed.iter().flatten().fold([f64::MAX; 3], |m, p| std::array::from_fn(|i| m[i].min(p[i])));
        assert_eq!(low, [5.0, 6.0, -11.0]);
        assert!(load("c.stl", b"nonsense").is_err());
        assert!(load("d.step", b"nonsense").unwrap_err().contains("STL instead"));
        assert!(load("e.obj", b"").is_err());
    }
}
