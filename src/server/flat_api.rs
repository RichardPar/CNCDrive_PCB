//! The flat milling part of the API.

use super::{Api, App, Data, RunMark, program_for};
use crate::flat::svg::{self, Drawing, as_circle};
use crate::flat::{FlatSettings, cam, place};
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
}

impl Project {
    pub fn new(settings: FlatSettings) -> Self {
        Project { settings, ..Project::default() }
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
    program_for(d, o, false)
}

async fn state(State(app): State<App>) -> Json<Value> {
    let (settings, tools, flat, design) = {
        let mut d = app.lock();
        d.collect();
        (d.settings.clone(), d.store.tools(), d.flat.settings.clone(), d.flat.design.clone())
    };
    let design = design.map(|(name, drawing)| {
        let (placed, bounds) = place(&drawing, &flat);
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
        })
    });
    Json(json!({ "settings": settings, "tools": tools, "flat": flat, "design": design }))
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
    if (old.width, old.height, old.thickness) != (new.width, new.height, new.thickness) {
        d.flat.runs.clear();
    }
    // The touch plate is used in probing only: the toolpaths still stand.
    let same_paths = FlatSettings { plate: new.plate, ..d.flat.settings.clone() } == new;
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
        svg::parse(&f.content).map(|d| (f.name.clone(), d)).map_err(|e| format!("{}: {e}", f.name))
    })
    .await
    .map_err(|_| "the file could not be parsed")??;
    let mut d = app.lock();
    d.collect();
    d.flat.design = Some((name, Arc::new(drawing)));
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
