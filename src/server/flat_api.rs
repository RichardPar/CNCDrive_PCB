//! The flat milling part of the API.

use super::{Api, App, Data, RunMark, machine_list, map_id, program_for};
use crate::flat::svg::{self, Drawing, as_circle};
use crate::flat::{FlatSettings, Zero, cam, dxf, place};
use crate::heightmap::{Grid, HeightMap};
use crate::project::Settings;
use crate::store::Store;
use axum::extract::{Path, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;

/// Marks a program run as a flat one in the machine's task id.
pub(super) const RUN: &str = "Flat:";

#[derive(Default)]
pub(super) struct Project {
    pub settings: FlatSettings,
    /// The loaded drawing and its file name.
    design: Option<(String, Arc<Drawing>)>,
    /// Bumped on every change that invalidates the toolpaths.
    revision: u64,
    job: Option<Arc<cam::Job>>,
    /// What has been run on the material now on the table, by operation.
    pub runs: BTreeMap<String, RunMark>,
    /// Levels probed over conductive material, for the cuts to follow.
    pub map: Option<HeightMap>,
    pub simulated_map: bool,
    /// The grid probe under way, or last run, is for this project.
    pub probing: bool,
}

impl Project {
    pub fn new(settings: FlatSettings) -> Self {
        Project { settings, ..Project::default() }
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Take a probed height of the material's top, and say what came of it.
    pub fn measured(&mut self, height: f64, store: &mut Store) -> String {
        let new = FlatSettings { thickness: (height * 1000.0).round() / 1000.0, ..self.settings.clone() };
        if new.validate().is_err() {
            return format!("Measured {height:.3} mm above zero, which cannot be right. Set Z zero on the spoilboard first.");
        }
        store.remember_flat(&new);
        let message = format!("Material top measured: {} mm above the spoilboard.", new.thickness);
        self.settings = new;
        self.changed();
        message
    }

    pub fn changed(&mut self) {
        self.revision += 1;
        self.job = None;
    }
}

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/api/flat/state", get(state))
        .route("/api/flat/settings", put(set_settings))
        .route("/api/flat/files", post(load).delete(unload))
        .route("/api/flat/toolpaths", get(current_toolpaths).post(toolpaths))
        .route("/api/flat/gcode/{op}", get(download))
}

pub(super) fn build_program(d: &Data, op: &str) -> Result<(String, Vec<String>), String> {
    let job = d.flat.job.as_ref().ok_or("generate the toolpaths first")?;
    let o = job.operations.iter().find(|o| o.id == op).ok_or("no such operation")?;
    program_for(d, o, job.top, d.flat.map.as_ref())
}

/// The points to probe over the drawing, on the material.
pub(super) fn level_grid(d: &Data) -> Result<Grid, String> {
    let s = &d.flat.settings;
    if s.zero != Zero::Top || s.plate > 0.0 {
        return Err("probing levels touches metal with the bit itself: set Z zero to the top of the material \
                    and the touch plate thickness to 0"
            .into());
    }
    let (_, drawing) = d.flat.design.as_ref().ok_or("load a drawing first: only the area being cut is probed")?;
    let area = place(drawing, s).1.ok_or("the drawing has nothing to cut")?;
    let stock = Settings { pcb_width: s.width, pcb_height: s.height, ..d.settings.clone() };
    Grid::plan(Some(area), &stock).map_err(|e| e.replace("the PCB", "the material"))
}

async fn state(State(app): State<App>) -> Json<Value> {
    let (settings, tools, flat, design, revision, map, machines) = {
        let mut d = app.lock();
        d.collect();
        (d.settings.clone(), d.store.tools(), d.flat.settings.clone(), d.flat.design.clone(), d.flat.revision, d.flat.map.clone(), machine_list(&d.store))
    };
    let design = design.map(|(name, drawing)| {
        let (placed, bounds) = place(&drawing, &flat);
        // The size of the shapes as drawn, to scale from.
        let drawn = place(&drawing, &FlatSettings { scale: 1.0, rotation: 0.0, ..flat.clone() }).1;
        let layers: Vec<Value> = drawing
            .layers
            .iter()
            .zip(placed)
            .map(|(l, paths)| {
                json!({
                    "name": l.name,
                    "color": l.color,
                    "hidden": l.hidden,
                    "closed": paths.iter().filter(|p| p.closed).count(),
                    "line": paths.iter().filter(|p| p.closed).map(|p| p.width).fold(0.0, f64::max),
                    "open": paths.iter().filter(|p| !p.closed).count(),
                    "circles": paths.iter().filter(|p| as_circle(p).is_some()).count(),
                    "paths": paths,
                    "settings": flat.layer(&l.name),
                })
            })
            .collect();
        json!({
            "name": name, "width": drawing.width, "height": drawing.height,
            "warnings": drawing.warnings, "layers": layers, "bounds": bounds,
            "drawn": drawn.map(|b| [b.width(), b.height()]),
        })
    });
    Json(json!({
        "settings": settings, "tools": tools, "flat": flat, "design": design, "revision": revision,
        "heightmap": map, "map": map_id(map.as_ref()), "machines": machines,
    }))
}

async fn set_settings(State(app): State<App>, Json(mut new): Json<FlatSettings>) -> Api<Json<Value>> {
    let mut d = app.lock();
    d.collect();
    // Forget old layer names before there are too many to keep.
    if new.layers.len() > 400
        && let Some((_, drawing)) = &d.flat.design
    {
        new.layers.retain(|name, _| drawing.layers.iter().any(|l| l.name == *name));
    }
    new.validate()?;
    let old = &d.flat.settings;
    // Different material on the table.
    let new_stock = (old.width, old.height, old.thickness) != (new.width, new.height, new.thickness);
    // Levels hold for one sheet, probed from a zero on its top.
    let new_sheet = new_stock || old.zero != new.zero;
    let reshaped = (old.scale, old.rotation) != (new.scale, new.rotation);
    // The touch plate is used in probing only: the toolpaths still stand.
    let same_paths = FlatSettings { plate: new.plate, ..old.clone() } == new;
    // Marks no longer apply to different material, or different shapes on it.
    if new_stock || reshaped {
        d.flat.runs.clear();
    }
    if new_sheet {
        d.flat.map = None;
    }
    d.store.remember_flat(&new);
    d.flat.settings = new;
    if !same_paths {
        d.flat.changed();
    }
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
struct NewDrawing {
    name: String,
    content: String,
}

async fn load(State(app): State<App>, Json(f): Json<NewDrawing>) -> Api<Json<Value>> {
    let (name, drawing) = tokio::task::spawn_blocking(move || {
        let read = if f.name.to_ascii_lowercase().ends_with(".dxf") { dxf::parse } else { svg::parse };
        read(&f.content).map(|d| (f.name.clone(), d)).map_err(|e| format!("{}: {e}", f.name))
    })
    .await
    .map_err(|_| "the file could not be parsed")??;
    let mut d = app.lock();
    d.collect();
    d.flat.design = Some((name, Arc::new(drawing)));
    // A new drawing starts at its own size, the right way up.
    let settings = FlatSettings { scale: 1.0, rotation: 0.0, ..d.flat.settings.clone() };
    d.store.remember_flat(&settings);
    d.flat.settings = settings;
    d.flat.runs.clear();
    d.flat.changed();
    Ok(Json(json!({})))
}

async fn unload(State(app): State<App>) -> Json<Value> {
    let mut d = app.lock();
    d.collect();
    d.flat.design = None;
    d.flat.runs.clear();
    d.flat.changed();
    Json(json!({}))
}

async fn toolpaths(State(app): State<App>) -> Api<Json<Value>> {
    let (drawing, settings, tools, machine, revision) = {
        let d = app.lock();
        let (_, drawing) = d.flat.design.clone().ok_or("load a drawing first")?;
        (drawing, d.flat.settings.clone(), d.store.tools(), d.settings.clone(), d.flat.revision)
    };
    let job = tokio::task::spawn_blocking(move || Arc::new(cam::generate(&drawing, &settings, &tools, &machine)))
        .await
        .map_err(|_| "toolpath generation failed")?;
    let mut d = app.lock();
    if d.flat.revision != revision {
        return Err("the project changed while generating; try again".into());
    }
    d.flat.job = Some(job.clone());
    Ok(Json(serde_json::to_value(&*job).map_err(|e| e.to_string())?))
}

/// The toolpaths already generated, if nothing has changed since.
async fn current_toolpaths(State(app): State<App>) -> Json<Value> {
    let job = app.lock().flat.job.clone();
    Json(json!(job.as_deref()))
}

async fn download(State(app): State<App>, Path(op): Path<String>) -> Api<Response> {
    let mut d = app.lock();
    d.collect();
    let (_, lines) = build_program(&d, &op)?;
    // `op` matched an operation id, so it is safe to use in a header.
    let disposition = format!("attachment; filename=\"{op}.nc\"");
    Ok((
        [
            (header::CONTENT_TYPE, "text/plain; charset=utf-8".to_string()),
            (header::CONTENT_DISPOSITION, disposition),
        ],
        lines.join("\n") + "\n",
    )
        .into_response())
}
