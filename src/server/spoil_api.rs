//! The spoilboard part of the API.

use super::{Api, App, Data, RunMark, machine_list, program_for};
use crate::spoil::{self, SpoilSettings};
use axum::extract::{Path, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, put};
use axum::{Json, Router};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Marks a program run as a spoilboard one in the machine's task id.
pub(super) const RUN: &str = "Spoil:";

#[derive(Default)]
pub(super) struct Project {
    pub settings: SpoilSettings,
    /// Bumped on every change to what would be cut.
    revision: u64,
    /// What has been run on the spoilboard, by operation.
    pub runs: BTreeMap<String, RunMark>,
}

impl Project {
    pub fn new(settings: SpoilSettings) -> Self {
        Project { settings, ..Project::default() }
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn changed(&mut self) {
        self.revision += 1;
    }
}

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/api/spoil/state", get(state))
        .route("/api/spoil/settings", put(set_settings))
        .route("/api/spoil/gcode/{op}", get(download))
}

/// A grid is quick to work out, so it is done afresh each time it is wanted.
fn job(d: &Data) -> spoil::Job {
    spoil::generate(&d.spoil.settings, &d.store.tools(), &d.settings)
}

pub(super) fn build_program(d: &Data, op: &str) -> Result<(String, Vec<String>), String> {
    let job = job(d);
    let o = job.operations.iter().find(|o| o.id == op).ok_or("this cannot be cut as set up")?;
    program_for(d, o, 0.0, None)
}

async fn state(State(app): State<App>) -> Json<Value> {
    let mut d = app.lock();
    d.collect();
    Json(json!({
        "settings": d.settings, "tools": d.store.tools(), "spoil": d.spoil.settings,
        "revision": d.spoil.revision, "machines": machine_list(&d.store), "job": job(&d),
        "pin_dia": (d.settings.double_sided && d.settings.align_holes).then_some(d.settings.align_dia),
    }))
}

async fn set_settings(State(app): State<App>, Json(new): Json<SpoilSettings>) -> Api<Json<Value>> {
    new.validate()?;
    let mut d = app.lock();
    d.collect();
    let old = &d.spoil.settings;
    // Each mark stands until what it was for changes.
    let area = |s: &SpoilSettings| (s.width, s.height, s.thickness);
    let surfaced = |s: &SpoilSettings| (area(s), s.surface_tool, s.surface_depth, s.surface_step, s.stepover);
    let drilled = |s: &SpoilSettings| {
        let grid = ((s.first_x, s.first_y), (s.spacing_x, s.spacing_y), s.columns, s.rows);
        (area(s), s.tool, s.hole, s.depth, s.step, grid, s.bolts.clone(), s.bolt_dia, s.miss_mounting, s.blank.clone())
    };
    let (resurface, redrill) = (surfaced(old) != surfaced(&new), drilled(old) != drilled(&new));
    // Changing from one mode to the other is not a change to the new board.
    let blanked = |s: &SpoilSettings| (area(s), spoil::Blank { cut: false, ..s.blank.clone() });
    if blanked(old) != blanked(&new) {
        d.spoil.runs.remove("blank");
    }
    if resurface {
        d.spoil.runs.remove("surface");
    }
    if redrill {
        d.spoil.runs.remove("holes");
    }
    d.store.remember_spoil(&new);
    d.spoil.settings = new;
    d.spoil.changed();
    Ok(Json(json!({})))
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
