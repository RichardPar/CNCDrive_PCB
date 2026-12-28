//! Surface heightmap: probe grid layout and bilinear interpolation.

use crate::geom::{Bounds, Pt};
use crate::project::Settings;
use serde::{Deserialize, Serialize};

const MAX_POINTS: usize = 2500;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct Grid {
    pub x0: f64,
    pub y0: f64,
    pub dx: f64,
    pub dy: f64,
    pub nx: usize,
    pub ny: usize,
}

impl Grid {
    /// A grid covering the area to be cut, plus the probe margin.
    pub fn plan(area: Option<Bounds>, s: &Settings) -> Result<Grid, String> {
        let stock = Bounds { min: [0.0, 0.0], max: [s.pcb_width, s.pcb_height] };
        let area = area.ok_or("load the design files first: only the area being cut is probed")?;
        // Never probe off the edge of the board.
        let inset: f64 = 1.0;
        let m = s.probe_margin;
        let lo = |i: usize| (area.min[i] - m).max(inset);
        let hi = |i: usize| (area.max[i] + m).min(stock.max[i] - inset);
        let (w, h) = (hi(0) - lo(0), hi(1) - lo(1));
        if w <= 0.0 || h <= 0.0 {
            return Err("the design does not overlap the PCB".into());
        }
        let nx = ((w / s.probe_spacing).ceil() as usize + 1).max(2);
        let ny = ((h / s.probe_spacing).ceil() as usize + 1).max(2);
        if nx * ny > MAX_POINTS {
            return Err(format!("{} probe points is too many; increase the spacing", nx * ny));
        }
        Ok(Grid { x0: lo(0), y0: lo(1), dx: w / (nx - 1) as f64, dy: h / (ny - 1) as f64, nx, ny })
    }

    pub fn points(&self) -> usize {
        self.nx * self.ny
    }

    /// The `i`th point to probe, in serpentine order, with its storage index.
    pub fn visit(&self, i: usize) -> (usize, Pt) {
        let row = i / self.nx;
        let col = if row.is_multiple_of(2) { i % self.nx } else { self.nx - 1 - i % self.nx };
        (row * self.nx + col, [self.x0 + col as f64 * self.dx, self.y0 + row as f64 * self.dy])
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HeightMap {
    pub grid: Grid,
    /// Row-major heights relative to the first grid point.
    pub z: Vec<f64>,
}

impl HeightMap {
    pub fn validate(&self) -> Result<(), String> {
        let g = self.grid;
        if g.nx < 2 || g.ny < 2 || g.nx.saturating_mul(g.ny) > MAX_POINTS || self.z.len() != g.points() {
            return Err("heightmap grid size is invalid".into());
        }
        if !(g.dx > 0.0 && g.dy > 0.0 && g.x0.is_finite() && g.y0.is_finite()) {
            return Err("heightmap spacing is invalid".into());
        }
        if self.z.iter().any(|z| !z.is_finite() || z.abs() > 5.0) {
            return Err("heightmap contains heights beyond ±5 mm".into());
        }
        Ok(())
    }

    /// Bilinear interpolation, clamped at the edges.
    pub fn at(&self, p: Pt) -> f64 {
        let g = self.grid;
        let fx = ((p[0] - g.x0) / g.dx).clamp(0.0, (g.nx - 1) as f64);
        let fy = ((p[1] - g.y0) / g.dy).clamp(0.0, (g.ny - 1) as f64);
        let (ix, iy) = ((fx as usize).min(g.nx - 2), (fy as usize).min(g.ny - 2));
        let (tx, ty) = (fx - ix as f64, fy - iy as f64);
        let z = |x: usize, y: usize| self.z[y * g.nx + x];
        let a = z(ix, iy) * (1.0 - tx) + z(ix + 1, iy) * tx;
        let b = z(ix, iy + 1) * (1.0 - tx) + z(ix + 1, iy + 1) * tx;
        a * (1.0 - ty) + b * ty
    }

    pub fn covers(&self, p: Pt, slack: f64) -> bool {
        let g = self.grid;
        p[0] >= g.x0 - slack
            && p[1] >= g.y0 - slack
            && p[0] <= g.x0 + g.dx * (g.nx - 1) as f64 + slack
            && p[1] <= g.y0 + g.dy * (g.ny - 1) as f64 + slack
    }

    /// Points far from the middle value of their neighbours. A board does not
    /// bend that sharply, so they are more likely swarf or a bad contact.
    /// Corners have too few neighbours to judge.
    pub fn odd_points(&self) -> Vec<Pt> {
        let g = self.grid;
        let mut odd = Vec::new();
        for y in 0..g.ny {
            for x in 0..g.nx {
                let mut near = Vec::with_capacity(4);
                if x > 0 {
                    near.push(self.z[y * g.nx + x - 1]);
                }
                if x + 1 < g.nx {
                    near.push(self.z[y * g.nx + x + 1]);
                }
                if y > 0 {
                    near.push(self.z[(y - 1) * g.nx + x]);
                }
                if y + 1 < g.ny {
                    near.push(self.z[(y + 1) * g.nx + x]);
                }
                if near.len() < 3 {
                    continue;
                }
                near.sort_by(f64::total_cmp);
                let n = near.len();
                let middle = (near[(n - 1) / 2] + near[n / 2]) / 2.0;
                if (self.z[y * g.nx + x] - middle).abs() > 0.08 {
                    odd.push([g.x0 + x as f64 * g.dx, g.y0 + y as f64 * g.dy]);
                }
            }
        }
        odd
    }

    pub fn max(&self) -> f64 {
        self.z.iter().copied().fold(0.0, f64::max)
    }

    /// Longest move that still follows the surface.
    pub fn step(&self) -> f64 {
        (self.grid.dx.min(self.grid.dy) / 4.0).clamp(0.5, 2.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interpolates_and_clamps() {
        let grid = Grid { x0: 0.0, y0: 0.0, dx: 10.0, dy: 10.0, nx: 2, ny: 2 };
        let h = HeightMap { grid, z: vec![0.0, 0.1, 0.2, 0.3] };
        assert!((h.at([5.0, 5.0]) - 0.15).abs() < 1e-12);
        assert!((h.at([10.0, 0.0]) - 0.1).abs() < 1e-12);
        assert!((h.at([-5.0, 99.0]) - 0.2).abs() < 1e-12);
    }

    #[test]
    fn finds_a_bump_but_not_a_tilt() {
        let grid = Grid { x0: 0.0, y0: 0.0, dx: 10.0, dy: 10.0, nx: 5, ny: 4 };
        let mut z: Vec<f64> = (0..20).map(|i| 0.07 * (i / 5) as f64 + 0.03 * (i % 5) as f64).collect();
        let flat = HeightMap { grid, z: z.clone() };
        assert!(flat.odd_points().is_empty());
        // Two bad readings side by side.
        z[2 * 5 + 1] += 0.15;
        z[2 * 5 + 2] += 0.16;
        assert_eq!(HeightMap { grid, z }.odd_points(), [[10.0, 20.0], [20.0, 20.0]]);
    }

    #[test]
    fn serpentine_order_and_bounds() {
        let s = Settings { probe_spacing: 10.0, ..Settings::default() };
        assert!(Grid::plan(None, &s).is_err());
        // A small design in a corner of a big blank is all that gets probed.
        let area = Bounds { min: [10.0, 10.0], max: [30.0, 25.0] };
        let small = Grid::plan(Some(area), &s).unwrap();
        assert!((small.x0 - 8.0).abs() < 1e-9 && (small.x0 + small.dx * (small.nx - 1) as f64 - 32.0).abs() < 1e-9);
        let all = Bounds { min: [0.0, 0.0], max: [s.pcb_width, s.pcb_height] };
        let g = Grid::plan(Some(all), &s).unwrap();
        assert_eq!(g.visit(0).0, 0);
        assert_eq!(g.visit(g.nx).0, 2 * g.nx - 1);
        assert!(g.x0 >= 1.0 && g.x0 + g.dx * (g.nx - 1) as f64 <= s.pcb_width - 1.0 + 1e-9);
    }
}
