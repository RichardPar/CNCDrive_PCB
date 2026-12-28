//! The 3D milling part of the API.

use super::{Api, App, Data, RunMark, machine_list, program_for};
use crate::solid::model::{self, Model};
use crate::solid::{SolidSettings, cam};
use crate::store::Store;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;

/// Marks a program run as a 3D one in the machine's task id.
pub(super) const RUN: &str = "Solid:";

/// What the model looks like where it is now placed, ready for the page.
struct Shown {
    revision: u64,
    value: Value,
}

#[derive(Default)]
pub(super) struct Project {
    pub settings: SolidSettings,
    /// The loaded model and its file name.
    model: Option<(String, Arc<Model>)>,
    /// Bumped on every change that invalidates the toolpaths.
    revision: u64,
    job: Option<Arc<cam::Job>>,
    shown: Option<Arc<Shown>>,
    /// What has been run on the block now on the table, by operation.
    pub runs: BTreeMap<String, RunMark>,
    /// The top being measured is this project's block.
    pub measuring: bool,
}

impl Project {
    pub fn new(settings: SolidSettings) -> Self {
        Project { settings, ..Project::default() }
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Take a probed height of the block's top, and say what came of it.
    pub fn measured(&mut self, height: f64, store: &mut Store) -> String {
        let new = SolidSettings { thickness: (height * 1000.0).round() / 1000.0, ..self.settings.clone() };
        if new.validate().is_err() {
            return format!("Measured {height:.3} mm above zero, which cannot be right. Set Z zero on the spoilboard first.");
        }
        store.remember_solid(&new);
        let message = format!("Block top measured: {} mm above the spoilboard.", new.thickness);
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
        .route("/api/solid/state", get(state))
        .route("/api/solid/settings", put(set_settings))
        .route("/api/solid/files", post(load).delete(unload))
        .route("/api/solid/toolpaths", get(current_toolpaths).post(toolpaths))
        .route("/api/solid/gcode/{op}", get(download))
}

pub(super) fn build_program(d: &Data, op: &str) -> Result<(String, Vec<String>), String> {
    let job = d.solid.job.as_ref().ok_or("generate the toolpaths first")?;
    let o = job.operations.iter().find(|o| o.id == op).ok_or("no such operation")?;
    program_for(d, o, job.top, None)
}

async fn state(State(app): State<App>) -> Api<Json<Value>> {
    let (settings, tools, solid, model, revision, shown, machines) = {
        let mut d = app.lock();
        d.collect();
        let p = &d.solid;
        (d.settings.clone(), d.store.tools(), p.settings.clone(), p.model.clone(), p.revision, p.shown.clone(), machine_list(&d.store))
    };
    // Drawing a large model takes a moment, so it is done once per change.
    let shown = match (model, shown) {
        (None, _) => None,
        (Some(_), Some(shown)) if shown.revision == revision => Some(shown),
        (Some((name, model)), _) => {
            let placed = solid.clone();
            let value = tokio::task::spawn_blocking(move || {
                let (surface, size, mesh) = cam::preview(&model, &placed);
                json!({ "name": name, "size": size, "warnings": model.warnings, "surface": surface, "mesh": mesh })
            })
            .await
            .map_err(|_| "the model could not be drawn")?;
            let shown = Arc::new(Shown { revision, value });
            app.lock().solid.shown = Some(shown.clone());
            Some(shown)
        }
    };
    Ok(Json(json!({
        "settings": settings, "tools": tools, "solid": solid, "revision": revision, "machines": machines,
        "model": shown.as_ref().map(|s| &s.value),
    })))
}

async fn set_settings(State(app): State<App>, Json(new): Json<SolidSettings>) -> Api<Json<Value>> {
    new.validate()?;
    let mut d = app.lock();
    d.collect();
    let old = &d.solid.settings;
    // Marks no longer apply to a different block, or a model moved in it.
    let moved = |s: &SolidSettings| {
        (s.width, s.height, s.thickness, s.scale, s.turn, s.offset_x, s.offset_y, s.sink)
    };
    // The touch plate is used in probing only: the toolpaths still stand.
    let same_paths = SolidSettings { plate: new.plate, ..old.clone() } == new;
    if moved(old) != moved(&new) {
        d.solid.runs.clear();
    }
    d.store.remember_solid(&new);
    d.solid.settings = new;
    if !same_paths {
        d.solid.changed();
    }
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
struct FileName {
    name: String,
}

async fn load(State(app): State<App>, Query(f): Query<FileName>, body: Bytes) -> Api<Json<Value>> {
    let (name, model) = tokio::task::spawn_blocking(move || {
        model::load(&f.name, &body).map(|m| (f.name.clone(), m)).map_err(|e| format!("{}: {e}", f.name))
    })
    .await
    .map_err(|_| "the file could not be read")??;
    let mut d = app.lock();
    d.collect();
    d.solid.model = Some((name, Arc::new(model)));
    // A new model starts at its own size, the way it was drawn.
    let settings = SolidSettings { scale: 1.0, turn: [0.0; 3], sink: 0.0, ..d.solid.settings.clone() };
    d.store.remember_solid(&settings);
    d.solid.settings = settings;
    d.solid.runs.clear();
    d.solid.changed();
    Ok(Json(json!({})))
}

async fn unload(State(app): State<App>) -> Json<Value> {
    let mut d = app.lock();
    d.collect();
    d.solid.model = None;
    d.solid.shown = None;
    d.solid.runs.clear();
    d.solid.changed();
    Json(json!({}))
}

/// The job for the page: the toolpaths are drawn, not run, from this, so very
/// long ones are thinned.
fn for_page(job: &cam::Job) -> Value {
    const SHOWN: usize = 60_000;
    let total: usize = job.operations.iter().flat_map(|o| &o.paths).map(Vec::len).sum();
    let k = total.div_ceil(SHOWN).max(1);
    let operations: Vec<Value> = job
        .operations
        .iter()
        .map(|o| {
            let paths: Vec<Vec<_>> = o
                .paths
                .iter()
                .map(|p| p.iter().step_by(k).chain(p.last().filter(|_| (p.len() - 1) % k != 0)).collect())
                .collect();
            json!({
                "id": o.id, "name": o.name, "tool": o.tool, "tool_dia": o.tool_dia, "feed": o.feed,
                "plunge": o.plunge, "spindle": o.spindle, "minutes": o.minutes, "cut_length": o.cut_length,
                "paths": paths,
            })
        })
        .collect();
    json!({
        "checks": job.checks, "millable": job.millable(), "top": job.top,
        "surface": job.surface, "operations": operations,
    })
}

async fn toolpaths(State(app): State<App>) -> Api<Json<Value>> {
    let (model, settings, tools, machine, revision) = {
        let d = app.lock();
        let (_, model) = d.solid.model.clone().ok_or("load a model first")?;
        (model, d.solid.settings.clone(), d.store.tools(), d.settings.clone(), d.solid.revision)
    };
    let (job, reply) = tokio::task::spawn_blocking(move || {
        let job = cam::generate(&model, &settings, &tools, &machine);
        let reply = for_page(&job);
        (Arc::new(job), reply)
    })
    .await
    .map_err(|_| "toolpath generation failed")?;
    let mut d = app.lock();
    if d.solid.revision != revision {
        return Err("the project changed while generating; try again".into());
    }
    d.solid.job = Some(job);
    Ok(Json(reply))
}

/// The toolpaths already generated, if nothing has changed since.
async fn current_toolpaths(State(app): State<App>) -> Json<Value> {
    let job = app.lock().solid.job.clone();
    Json(json!(job.as_deref().map(for_page)))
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
