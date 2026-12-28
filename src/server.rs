//! HTTP API and the embedded web page.

mod flat_api;
mod solid_api;
mod spoil_api;

use crate::archive;
use crate::cam::{self, Job, Operation};
use crate::flat::Zero;
use crate::camera::Camera;
use crate::gcode;
use crate::heightmap::{Grid, HeightMap};
use crate::machine::journal::Journal;
use crate::machine::{Command, Machine, Outcome, ProbeParams, Transport, serial, sim::Simulator};
use crate::project::{self, DesignFile, Role, Settings, Side};
use crate::store::{Store, Tool};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

/// Where a run is recorded. Isolation and clearing belong to one side; on a
/// double-sided board everything else goes right through, so counts for both.
fn run_key(s: &Settings, op: &str) -> String {
    if s.double_sided && !matches!(op, "isolation" | "clearing" | "remill") {
        format!("Both:{op}")
    } else {
        format!("{:?}:{op}", s.side)
    }
}

const SIMULATOR: &str = "simulator";

#[derive(Default)]
struct Data {
    settings: Settings,
    store: Store,
    files: Vec<(u32, DesignFile)>,
    next_id: u32,
    /// Bumped on every change that invalidates the toolpaths.
    revision: u64,
    job: Option<Arc<Job>>,
    heightmap: Option<HeightMap>,
    /// The heightmap came from the simulator and must not reach a real machine.
    simulated_map: bool,
    machine: Option<Machine>,
    /// The connection the user asked for, to be restored if it fails.
    wanted: Option<Wanted>,
    /// Why the last attempt to reconnect failed.
    retry_error: String,
    /// What has been run on the board now on the table, keyed "side:operation".
    runs: BTreeMap<String, RunMark>,
    /// The flat milling project, held beside the board.
    flat: flat_api::Project,
    /// The 3D project.
    solid: solid_api::Project,
    /// The spoilboard grid.
    spoil: spoil_api::Project,
}

#[derive(Debug, Clone, PartialEq)]
struct Wanted {
    port: String,
    id: (u16, u16, Option<String>),
    /// Counts the user's connects, so that a stale retry is thrown away.
    serial: u64,
}

impl Data {
    fn link_lost(&self) -> bool {
        self.wanted.is_some() && self.machine.as_ref().is_some_and(|m| !m.status.lock().unwrap().connected)
    }
}

/// Reopen a failed connection for as long as the user still wants it.
fn keep_connected(app: App) {
    loop {
        std::thread::sleep(std::time::Duration::from_secs(1));
        let wanted = {
            let mut d = app.lock();
            if !d.link_lost() {
                continue;
            }
            d.collect();
            d.wanted.clone()
        };
        let Some(wanted) = wanted else { continue };
        let opened = open_link(&wanted, app.sim_speed);
        let mut d = app.lock();
        // The user may have disconnected or connected while the port was opening.
        if d.wanted.as_ref() != Some(&wanted) || !d.link_lost() {
            continue;
        }
        match opened.and_then(|(link, path)| start(&app, link, &path)) {
            Ok(m) => {
                m.status.lock().unwrap().message = "Reconnected. Any job that was running has been stopped.".into();
                d.machine = Some(m);
                d.retry_error.clear();
            }
            Err(e) => d.retry_error = e,
        }
    }
}

fn open_link(wanted: &Wanted, sim_speed: f64) -> Result<(Box<dyn Transport>, String), String> {
    if wanted.port == SIMULATOR {
        return Ok((Box::new(Simulator::new(sim_speed)), wanted.port.clone()));
    }
    let ports = serial::list();
    let path = serial::find(&ports, &wanted.port, &wanted.id).ok_or("waiting for the USB port")?.path.clone();
    Ok((Box::new(serial::Serial::open(&path)?), path))
}

fn start(app: &App, link: Box<dyn Transport>, port: &str) -> Result<Machine, String> {
    let journal = if port == SIMULATOR { &app.sim_journal } else { &app.journal };
    Machine::connect_with(link, port, Some(journal.clone())).map_err(|e| e.to_string())
}

#[derive(Debug, Clone, serde::Serialize)]
struct RunMark {
    done: bool,
    percent: usize,
    /// Seconds since the Unix epoch.
    at: u64,
}

impl Data {
    fn changed(&mut self) {
        self.revision += 1;
        self.job = None;
    }

    /// Move finished probe runs and program runs into the project.
    fn collect(&mut self) {
        let Some(m) = &self.machine else { return };
        let mut status = m.status.lock().unwrap();
        let at = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        for o in status.outcomes.drain(..) {
            let percent = o.done * 100 / o.total.max(1);
            let mark = RunMark { done: o.completed, percent, at };
            // A later aborted repeat does not undo a finished run.
            let (runs, key) = if let Some(op) = o.id.strip_prefix(flat_api::RUN) {
                (&mut self.flat.runs, op.to_string())
            } else if let Some(op) = o.id.strip_prefix(solid_api::RUN) {
                (&mut self.solid.runs, op.to_string())
            } else if let Some(op) = o.id.strip_prefix(spoil_api::RUN) {
                (&mut self.spoil.runs, op.to_string())
            } else {
                (&mut self.runs, o.id)
            };
            if o.completed || !runs.get(&key).is_some_and(|r| r.done) {
                runs.insert(key, mark);
            }
        }
        if let Some(map) = status.probed.take() {
            let simulated = status.port == SIMULATOR;
            if self.flat.probing {
                (self.flat.map, self.flat.simulated_map) = (Some(map), simulated);
            } else {
                (self.heightmap, self.simulated_map) = (Some(map), simulated);
            }
        }
        if let Some(height) = status.measured.take() {
            status.message = if self.solid.measuring {
                self.solid.measured(height, &mut self.store)
            } else {
                self.flat.measured(height, &mut self.store)
            };
        }
    }

    /// Newly loaded files are placed by work zero; the offsets can then be changed.
    fn place_near_zero(&mut self) {
        let Some([x, y]) = project::offsets_near_zero(&self.files(), &self.settings) else { return };
        let s = &mut self.settings;
        (s.center, s.offset_x, s.offset_y) = (false, x, y);
        self.store.remember(&self.settings);
    }

    /// Show the bottom side when a design has one, otherwise the top.
    fn choose_side(&mut self, added: Role) {
        let has_bottom = self.files.iter().any(|f| f.1.role == Role::BottomCopper);
        let side = match added {
            Role::BottomCopper => Side::Bottom,
            Role::TopCopper if !has_bottom => Side::Top,
            _ => return,
        };
        if side != self.settings.side {
            self.settings.side = side;
            self.heightmap = None;
            self.store.remember(&self.settings);
        }
    }

    /// Marks for the operations of the side now selected.
    fn run_marks(&self) -> BTreeMap<String, RunMark> {
        self.runs
            .iter()
            .filter_map(|(k, v)| {
                let (_, op) = k.split_once(':')?;
                (run_key(&self.settings, op) == *k).then(|| (op.to_string(), v.clone()))
            })
            .collect()
    }

    /// Adopt new settings, dropping whatever they make wrong.
    fn apply(&mut self, mut s: Settings) {
        self.collect();
        self.store.sync_bits(&mut s);
        let old = &self.settings;
        let new_blank = old.pcb_width != s.pcb_width || old.pcb_height != s.pcb_height;
        // A different or flipped board needs probing again.
        if new_blank || old.side != s.side {
            self.heightmap = None;
        }
        if new_blank {
            self.runs.clear();
        }
        // Flat toolpaths depend on the machine, though not on the board.
        if (old.travel_x, old.travel_y, old.travel_z, old.safe_z) != (s.travel_x, s.travel_y, s.travel_z, s.safe_z) {
            self.flat.changed();
            self.solid.changed();
            self.spoil.changed();
        }
        self.settings = s;
        self.store.remember(&self.settings);
        self.changed();
    }

    fn files(&self) -> Vec<DesignFile> {
        self.files.iter().map(|f| f.1.clone()).collect()
    }
}

#[derive(Clone)]
struct App {
    data: Arc<Mutex<Data>>,
    sim_speed: f64,
    camera: Camera,
    /// Last known positions, the simulator's kept apart from the real machine's.
    journal: Arc<Journal>,
    sim_journal: Arc<Journal>,
}

impl App {
    fn lock(&self) -> MutexGuard<'_, Data> {
        // A panic while holding the lock leaves plain data; carry on with it.
        self.data.lock().unwrap_or_else(|e| e.into_inner())
    }
}

struct ApiError(String);

impl<E: Into<String>> From<E> for ApiError {
    fn from(e: E) -> Self {
        ApiError(e.into())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (StatusCode::BAD_REQUEST, Json(json!({ "error": self.0 }))).into_response()
    }
}

type Api<T> = Result<T, ApiError>;

/// Stops the machine if a job is under way; used when the server shuts down.
pub struct Shutdown(Arc<Mutex<Data>>);

impl Shutdown {
    pub async fn stop_machine(&self) {
        let busy = {
            let d = self.0.lock().unwrap_or_else(|e| e.into_inner());
            d.machine.as_ref().is_some_and(|m| m.send(Command::Disconnect).is_ok())
        };
        if busy {
            // Give the feed hold and reset, and the saved position, time to get out.
            tokio::time::sleep(std::time::Duration::from_millis(800)).await;
        }
    }
}

/// Who may use the server.
#[derive(Debug, Clone)]
pub enum Access {
    /// Only programs on this computer (the server listens on loopback).
    Local { port: u16 },
    /// Anyone on the network who knows the password.
    Password(Arc<str>),
}

/// `data_dir` is where settings and profiles are kept; `None` forgets them.
pub fn router(access: Access, sim_speed: f64, data_dir: Option<PathBuf>) -> (Router, Shutdown) {
    let journal = Journal::open(data_dir.as_ref().map(|d| d.join("position.json")));
    let store = Store::open(data_dir);
    let mut settings = store.last();
    store.sync_bits(&mut settings);
    let flat = flat_api::Project::new(store.flat());
    let solid = solid_api::Project::new(store.solid());
    let spoil = spoil_api::Project::new(store.spoil());
    let data = Data { settings, store, flat, solid, spoil, ..Data::default() };
    let app = App { data: Arc::new(Mutex::new(data)), sim_speed, camera: Camera::default(), journal, sim_journal: Journal::open(None) };
    let shutdown = Shutdown(app.data.clone());
    let watched = app.clone();
    std::thread::spawn(move || keep_connected(watched));
    let page = |mime: &'static str, body: &'static str| {
        get(move || async move { ([(header::CONTENT_TYPE, mime), (header::CACHE_CONTROL, "no-cache")], body) })
    };
    let router = Router::new()
        .route("/", page("text/html; charset=utf-8", include_str!("../web/home.html")))
        .route("/pcb", page("text/html; charset=utf-8", include_str!("../web/index.html")))
        .route("/common.js", page("text/javascript; charset=utf-8", include_str!("../web/common.js")))
        .route("/app.js", page("text/javascript; charset=utf-8", include_str!("../web/app.js")))
        .route("/icon.svg", page("image/svg+xml", include_str!("../web/icon.svg")))
        .route(
            "/icon-180.png",
            get(|| async { ([(header::CONTENT_TYPE, "image/png")], include_bytes!("../web/icon-180.png")) }),
        )
        .route(
            "/about",
            get(|| async {
                Html(include_str!("../web/about.html").replace("{{version}}", env!("CARGO_PKG_VERSION")))
            }),
        )
        .route("/license", page("text/plain; charset=utf-8", include_str!("../LICENSE.md")))
        .route("/third-party", page("text/plain; charset=utf-8", include_str!("../THIRD-PARTY.md")))
        .route("/style.css", page("text/css; charset=utf-8", include_str!("../web/style.css")))
        .route("/api/state", get(state))
        .route("/api/settings", put(set_settings))
        .route("/api/profiles", post(profile_action))
        .route("/api/machines", post(machine_profile))
        .route("/api/tools", put(set_tools))
        .route("/api/files", post(add_file))
        .route("/api/archive", post(add_archive))
        .route("/api/files/{id}", put(set_role).delete(remove_file))
        .route("/api/preview", get(preview))
        .route("/api/toolpaths", get(current_toolpaths).post(toolpaths))
        .route("/api/gcode/{op}", get(download))
        .route("/api/heightmap", put(import_map).delete(clear_map))
        .route("/api/machine", get(machine_status).post(machine_action))
        .route("/api/ports", get(ports))
        .route("/api/camera", get(camera_info))
        .route("/api/camera/frame", get(camera_frame))
        .route("/flat", page("text/html; charset=utf-8", include_str!("../web/flat.html")))
        .route("/flat.js", page("text/javascript; charset=utf-8", include_str!("../web/flat.js")))
        .merge(flat_api::routes())
        .route("/3d", page("text/html; charset=utf-8", include_str!("../web/solid.html")))
        .route("/solid.js", page("text/javascript; charset=utf-8", include_str!("../web/solid.js")))
        .merge(solid_api::routes())
        .route("/spoilboard", page("text/html; charset=utf-8", include_str!("../web/spoil.html")))
        .route("/spoil.js", page("text/javascript; charset=utf-8", include_str!("../web/spoil.js")))
        .merge(spoil_api::routes())
        .layer(DefaultBodyLimit::max(48 * 1024 * 1024))
        .layer(middleware::from_fn_with_state(access, guard))
        .with_state(app);
    (router, shutdown)
}

/// Whether the request carries the password (as HTTP Basic, any user name).
fn has_password(headers: &HeaderMap, password: &str) -> bool {
    let Some(given) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Basic "))
        .and_then(|v| BASE64.decode(v).ok())
    else {
        return false;
    };
    let Some(colon) = given.iter().position(|&b| b == b':') else { return false };
    let given = &given[colon + 1..];
    // Compare every byte so the time taken says nothing about where it differs.
    given.len() == password.len()
        && given.iter().zip(password.bytes()).fold(0, |d, (a, b)| d | (a ^ b)) == 0
}

/// This server moves a physical machine: only its own page may talk to it.
///
/// Locally, checking Host defeats DNS rebinding. On a network the password does
/// that. Checking Origin defeats cross-site posts in both cases.
async fn guard(State(access): State<Access>, headers: HeaderMap, req: Request, next: Next) -> Response {
    let text = |name| headers.get(name).and_then(|v: &axum::http::HeaderValue| v.to_str().ok());
    let Some(host) = text(header::HOST) else {
        return (StatusCode::FORBIDDEN, "no Host header").into_response();
    };
    let same_origin = headers
        .get(header::ORIGIN)
        .is_none_or(|o| o.to_str().is_ok_and(|o| o == format!("http://{host}")));
    let local_host = |port: u16| host == format!("127.0.0.1:{port}") || host == format!("localhost:{port}");
    match &access {
        Access::Local { port } if !local_host(*port) => {
            (StatusCode::FORBIDDEN, "only local requests are accepted").into_response()
        }
        _ if !same_origin => (StatusCode::FORBIDDEN, "cross-site request refused").into_response(),
        Access::Password(password) if !has_password(&headers, password) => {
            if headers.contains_key(header::AUTHORIZATION) {
                // Slow down guessing.
                tokio::time::sleep(std::time::Duration::from_millis(800)).await;
            }
            (
                StatusCode::UNAUTHORIZED,
                [(header::WWW_AUTHENTICATE, "Basic realm=\"CNCDrive\", charset=\"UTF-8\"")],
                "password required",
            )
                .into_response()
        }
        _ => next.run(req).await,
    }
}

/// Tells one heightmap from another. Every page compares this with the map it
/// holds, however and by whomever the map was changed.
fn map_id(map: Option<&HeightMap>) -> Option<String> {
    map.map(|m| {
        let mut h = DefaultHasher::new();
        let g = m.grid;
        (g.nx, g.ny).hash(&mut h);
        [g.x0, g.y0, g.dx, g.dy].iter().chain(&m.z).for_each(|v| v.to_bits().hash(&mut h));
        format!("{:016x}", h.finish())
    })
}

async fn state(State(app): State<App>) -> Json<Value> {
    let mut d = app.lock();
    d.collect();
    let files: Vec<Value> = d
        .files
        .iter()
        .map(|(id, f)| json!({ "id": id, "name": f.name, "role": f.role, "warnings": f.warnings() }))
        .collect();
    let s = &d.settings;
    Json(json!({
        "settings": s,
        "profiles": {
            "names": d.store.names().collect::<Vec<_>>(),
            "active": d.store.active(),
            "modified": d.store.modified(s),
            "problem": d.store.problem,
        },
        "fresh": d.store.fresh,
        "machines": machine_list(&d.store),
        // The pins of a double-sided board should fit these.
        "spoil_hole": d.spoil.settings.hole,
        "tools": d.store.tools(),
        "files": files,
        "heightmap": d.heightmap,
        "map": map_id(d.heightmap.as_ref()),
        "derived": {
            "cut_width": s.cut_width(),
            "iso_depth": s.iso_depth(),
            "board_thickness": s.board_thickness(),
        },
        "options": { "substrates": project::SUBSTRATES_MM, "copper": project::COPPER_UM },
    }))
}

async fn set_settings(State(app): State<App>, Json(s): Json<Settings>) -> Api<Json<Value>> {
    s.validate()?;
    app.lock().apply(s);
    Ok(Json(json!({})))
}

async fn set_tools(State(app): State<App>, Json(tools): Json<Vec<Tool>>) -> Api<Json<Value>> {
    let mut d = app.lock();
    d.store.set_tools(tools)?;
    d.flat.changed();
    d.solid.changed();
    d.spoil.changed();
    // An edit to the bit in use takes effect at once.
    let mut s = d.settings.clone();
    d.store.sync_bits(&mut s);
    if s != d.settings {
        d.apply(s);
    }
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
#[serde(tag = "action", content = "name", rename_all = "snake_case")]
enum ProfileAction {
    Save(String),
    Load(String),
    Delete(String),
}

async fn profile_action(State(app): State<App>, Json(a): Json<ProfileAction>) -> Api<Json<Value>> {
    let mut d = app.lock();
    match a {
        ProfileAction::Save(name) => {
            let current = d.settings.clone();
            d.store.save_profile(&name, &current)?;
        }
        ProfileAction::Load(name) => {
            let s = d.store.load_profile(&name)?;
            d.apply(s);
        }
        ProfileAction::Delete(name) => d.store.delete_profile(&name)?,
    }
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
#[serde(tag = "action", content = "name", rename_all = "snake_case")]
enum MachineAction {
    Add(String),
    Rename(String),
    Select(String),
    Preset(String),
    Delete,
}

async fn machine_profile(State(app): State<App>, Json(a): Json<MachineAction>) -> Api<Json<Value>> {
    let mut d = app.lock();
    d.collect();
    let current = d.settings.clone();
    let chosen = match a {
        MachineAction::Add(name) => return Ok(d.store.add_machine(&name, &current).map(|()| Json(json!({})))?),
        MachineAction::Rename(name) => return Ok(d.store.rename_machine(&name).map(|()| Json(json!({})))?),
        MachineAction::Select(name) => d.store.select_machine(&name, current)?,
        MachineAction::Preset(name) => d.store.add_preset(&name, current)?,
        MachineAction::Delete => d.store.delete_machine(current)?,
    };
    d.apply(chosen);
    // Levels probed on one machine say nothing about another.
    d.heightmap = None;
    d.flat.map = None;
    Ok(Json(json!({})))
}

/// The machines that can be chosen, for the pages.
fn machine_list(store: &Store) -> Value {
    let presets: Vec<_> = crate::store::PRESETS.iter().map(|p| p.0).collect();
    json!({ "names": store.machines().collect::<Vec<_>>(), "active": store.machine(), "presets": presets })
}

#[derive(Deserialize)]
struct NewFile {
    name: String,
    content: String,
}

async fn add_file(State(app): State<App>, Json(f): Json<NewFile>) -> Api<Json<Value>> {
    let file = tokio::task::spawn_blocking(move || {
        DesignFile::load(&f.name, &f.content).map_err(|e| format!("{}: {e}", f.name))
    })
    .await
    .map_err(|_| "the file could not be parsed")??;
    let mut d = app.lock();
    // Loading a file again replaces it.
    d.files.retain(|x| x.1.name != file.name);
    d.next_id += 1;
    let id = d.next_id;
    let role = file.role;
    d.files.push((id, file));
    d.choose_side(role);
    d.place_near_zero();
    d.runs.clear();
    d.changed();
    Ok(Json(json!({ "id": id })))
}

/// A zip of plot files. One with copper in it is a whole board, so it takes
/// the place of whatever was loaded.
async fn add_archive(State(app): State<App>, body: Bytes) -> Api<Json<Value>> {
    let archive = tokio::task::spawn_blocking(move || archive::load_zip(&body))
        .await
        .map_err(|_| "the zip could not be read")??;
    let mut d = app.lock();
    let loaded = archive.files.len();
    if archive.files.iter().any(|f| matches!(f.role, Role::TopCopper | Role::BottomCopper)) {
        d.files.clear();
    }
    for file in archive.files {
        d.files.retain(|x| x.1.name != file.name);
        d.next_id += 1;
        let (id, role) = (d.next_id, file.role);
        d.files.push((id, file));
        d.choose_side(role);
    }
    d.place_near_zero();
    d.runs.clear();
    d.changed();
    Ok(Json(json!({ "loaded": loaded, "skipped": archive.skipped, "problems": archive.problems })))
}

#[derive(Deserialize)]
struct NewRole {
    role: Role,
}

async fn set_role(State(app): State<App>, Path(id): Path<u32>, Json(r): Json<NewRole>) -> Api<Json<Value>> {
    let mut d = app.lock();
    let f = d.files.iter_mut().find(|f| f.0 == id).ok_or("no such file")?;
    if matches!(f.1.content, project::Content::Drill(_)) != (r.role == Role::Drill) && r.role != Role::Ignore {
        return Err("that role does not suit this kind of file".into());
    }
    f.1.role = r.role;
    d.changed();
    Ok(Json(json!({})))
}

async fn remove_file(State(app): State<App>, Path(id): Path<u32>) -> Json<Value> {
    let mut d = app.lock();
    d.files.retain(|f| f.0 != id);
    d.runs.clear();
    d.changed();
    Json(json!({}))
}

async fn preview(State(app): State<App>) -> Api<Json<Value>> {
    let (files, s) = {
        let d = app.lock();
        (d.files(), d.settings.clone())
    };
    let v = tokio::task::spawn_blocking(move || {
        let p = project::place(&files, &s);
        json!({
            "copper": p.copper,
            "outline": p.outline,
            "holes": p.holes.iter().map(|h| json!({ "at": h.at, "to": h.to, "dia": h.dia })).collect::<Vec<_>>(),
            "bounds": p.bounds,
            "generated_outline": p.generated_outline,
            "align": p.align,
            "cutout": cam::cutout_marks(&p, &s),
            "warnings": p.warnings,
            "grid": Grid::plan(p.cut_area(&s), &s).ok(),
        })
    })
    .await
    .map_err(|_| "preview failed")?;
    Ok(Json(v))
}

async fn toolpaths(State(app): State<App>) -> Api<Json<Value>> {
    let (files, s, revision) = {
        let d = app.lock();
        (d.files(), d.settings.clone(), d.revision)
    };
    if files.is_empty() {
        return Err("load some design files first".into());
    }
    let job = tokio::task::spawn_blocking(move || Arc::new(cam::generate(&project::place(&files, &s), &s)))
        .await
        .map_err(|_| "toolpath generation failed")?;
    let mut d = app.lock();
    if d.revision != revision {
        return Err("the project changed while generating; try again".into());
    }
    d.job = Some(job.clone());
    Ok(Json(serde_json::to_value(&*job).map_err(|e| e.to_string())?))
}

/// The toolpaths already generated, if nothing has changed since.
async fn current_toolpaths(State(app): State<App>) -> Json<Value> {
    let job = app.lock().job.clone();
    Json(json!(job.as_deref()))
}

/// The G-code for one operation, checked against the machine and heightmap.
fn build_program(d: &Data, op: &str, compensate: bool) -> Result<(String, Vec<String>), String> {
    let job = d.job.as_ref().ok_or("generate the toolpaths first")?;
    let o = job.operations.iter().find(|o| o.id == op).ok_or("no such operation")?;
    program_for(d, o, 0.0, board_map(d, o, compensate)?)
}

/// The board's heightmap, if this operation is to follow it.
fn board_map<'a>(d: &'a Data, o: &Operation, compensate: bool) -> Result<Option<&'a HeightMap>, String> {
    // Pin holes go deep and lie outside the board area: no compensation.
    if !compensate || o.id == "align" {
        return Ok(None);
    }
    d.heightmap.as_ref().map(Some).ok_or("there is no heightmap; probe the board or turn compensation off".into())
}

/// Check an operation against the machine and heightmap, and write it out.
/// `top` is the height of the surface above work zero.
fn program_for(d: &Data, o: &Operation, top: f64, map: Option<&HeightMap>) -> Result<(String, Vec<String>), String> {
    let s = &d.settings;
    let points = || o.paths.iter().flatten().map(|p| [p[0], p[1]]).chain(o.drills.iter().copied());
    let b = crate::geom::Bounds::of(points());
    if b.max[0] > s.travel_x || b.max[1] > s.travel_y || b.width() > s.travel_x || b.height() > s.travel_y {
        return Err("this toolpath is larger than the machine's travel".into());
    }
    // Cutout and isolation may run slightly past the probed area.
    if let Some(m) = map
        && !points().all(|p| m.covers(p, s.probe_spacing / 2.0 + s.mill_tool))
    {
        return Err("the heightmap does not cover this toolpath; probe again".into());
    }
    // No further above the deepest cut than the machine's Z can go.
    let cut = o.paths.iter().flatten().map(|p| -p[2]).fold(if o.drills.is_empty() { 0.0 } else { o.drill_depth }, f64::max);
    let lift = s.toolchange_z.min(s.travel_z - cut);
    Ok((o.name.clone(), gcode::program(o, top, s.safe_z, lift, map)))
}

#[derive(Deserialize)]
struct Compensate {
    #[serde(default)]
    comp: bool,
}

async fn download(State(app): State<App>, Path(op): Path<String>, Query(q): Query<Compensate>) -> Api<Response> {
    let mut d = app.lock();
    d.collect();
    let (_, lines) = build_program(&d, &op, q.comp)?;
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

async fn import_map(State(app): State<App>, Json(m): Json<HeightMap>) -> Api<Json<Value>> {
    m.validate()?;
    let mut d = app.lock();
    d.collect();
    d.heightmap = Some(m);
    d.simulated_map = false;
    Ok(Json(json!({})))
}

async fn clear_map(State(app): State<App>) -> Json<Value> {
    let mut d = app.lock();
    d.collect();
    d.heightmap = None;
    Json(json!({}))
}

async fn machine_status(State(app): State<App>) -> Json<Value> {
    let mut d = app.lock();
    d.collect();
    let status = d.machine.as_ref().map(|m| m.status.lock().unwrap().clone());
    // The running task's side is part of its id; the page wants the operation.
    let running = status.as_ref().and_then(|s| s.task.as_ref()).and_then(|t| {
        let (_, op) = t.id.split_once(':')?;
        (run_key(&d.settings, op) == t.id).then(|| op.to_string())
    });
    let reconnecting = d.link_lost().then(|| {
        json!({ "port": d.wanted.as_ref().map(|w| &w.port), "error": d.retry_error })
    });
    Json(json!({
        "status": status, "map": map_id(d.heightmap.as_ref()), "runs": d.run_marks(), "running": running,
        "reconnecting": reconnecting,
        "solid_runs": d.solid.runs,
        "solid_revision": d.solid.revision(),
        "solid_running": status.as_ref().and_then(|s| s.task.as_ref()).and_then(|t| t.id.strip_prefix(solid_api::RUN)),
        "spoil_runs": d.spoil.runs,
        "spoil_revision": d.spoil.revision(),
        "spoil_running": status.as_ref().and_then(|s| s.task.as_ref()).and_then(|t| t.id.strip_prefix(spoil_api::RUN)),
        "flat_runs": d.flat.runs,
        "flat_revision": d.flat.revision(),
        "flat_map": map_id(d.flat.map.as_ref()),
        "flat_running": status.as_ref().and_then(|s| s.task.as_ref()).and_then(|t| t.id.strip_prefix(flat_api::RUN)),
    }))
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum Action {
    Connect { port: String },
    Disconnect,
    Jog { x: f64, y: f64, z: f64, feed: f64 },
    JogCancel,
    ZeroXy,
    /// `compensate`: the heightmap will be applied to what is cut next.
    ZeroZ {
        #[serde(default)]
        compensate: bool,
    },
    GotoZero,
    RestoreZero,
    DiscardZero,
    Unlock,
    Spindle { dir: String, speed: f64 },
    Home,
    Probe,
    TouchOff,
    Run { op: String, compensate: bool },
    /// Cut the isolation grooves inside `area` again, `extra` mm deeper.
    Remill { area: [f64; 4], extra: f64, compensate: bool },
    Pause,
    Resume,
    Abort,
    Reset,
    /// Forget what has been run: a fresh blank is on the table.
    ClearRuns,
    /// Zeroing and running for flat work, which has no heightmap.
    FlatZeroZ,
    FlatTouchOff,
    /// Probe the top of the material, with zero already on the spoilboard.
    FlatProbeTop,
    /// Probe a grid over the drawing by touching the material with the bit.
    FlatProbeLevels,
    FlatClearMap,
    FlatRun { op: String },
    FlatClearRuns,
    /// Zeroing and running for 3D work.
    #[serde(rename = "solid_zero_z")]
    SolidZeroZ,
    SolidTouchOff,
    SolidProbeTop,
    SolidRun { op: String },
    SolidClearRuns,
    /// Zeroing and running for a spoilboard.
    SpoilZeroZ,
    SpoilTouchOff,
    SpoilRun { op: String },
    SpoilClearRuns,
}

/// The mapped height of the surface where the bit is now.
fn height_under_head(d: &Data, map: &HeightMap, spacing: f64) -> Result<f64, String> {
    let m = d.machine.as_ref().ok_or("connect to a machine first")?;
    let status = m.status.lock().unwrap();
    let at = [status.wpos[0], status.wpos[1]];
    if !status.position_known || status.state != "Idle" {
        return Err("wait until the machine is idle".into());
    }
    if !map.covers(at, spacing / 2.0) {
        return Err("move over the probed area first, or clear the heightmap".into());
    }
    Ok(map.at(at))
}

fn probe_params(s: &Settings) -> ProbeParams {
    ProbeParams {
        feed: s.probe_feed,
        depth: s.probe_depth,
        clearance: s.probe_clearance,
        lift: s.probe_lift,
    }
}

async fn camera_info() -> Json<Value> {
    let found = tokio::task::spawn_blocking(Camera::detect).await.ok().flatten();
    Json(json!(found))
}

#[derive(Deserialize)]
struct After {
    #[serde(default)]
    after: u64,
}

async fn camera_frame(State(app): State<App>, Query(q): Query<After>) -> Api<Response> {
    let (seq, jpeg) = tokio::task::spawn_blocking(move || app.camera.frame(q.after))
        .await
        .map_err(|_| "webcam failed")??;
    Ok((
        [
            (header::CONTENT_TYPE, "image/jpeg".to_string()),
            (header::CACHE_CONTROL, "no-store".to_string()),
            (header::HeaderName::from_static("x-frame"), seq.to_string()),
        ],
        jpeg.to_vec(),
    )
        .into_response())
}

async fn ports() -> Json<Value> {
    Json(json!(serial::list()))
}

async fn connect(app: &App, port: String) -> Api<Json<Value>> {
    let already = |d: &Data| d.machine.as_ref().is_some_and(|m| m.status.lock().unwrap().connected);
    if already(&app.lock()) {
        return Err("already connected; disconnect first".into());
    }
    let mut id = Default::default();
    let link: Box<dyn Transport> = if port == SIMULATOR {
        Box::new(Simulator::new(app.sim_speed))
    } else {
        // Only ports the system reports as USB serial may be opened.
        let found = serial::list().into_iter().find(|p| p.path == port);
        id = found.ok_or("that USB serial port is not attached")?.id;
        let path = port.clone();
        // Opening waits for the board to reset, so keep it off the async threads.
        let link = tokio::task::spawn_blocking(move || serial::Serial::open(&path))
            .await
            .map_err(|_| "could not open the port")??;
        Box::new(link)
    };
    let mut d = app.lock();
    if already(&d) {
        return Err("already connected; disconnect first".into());
    }
    d.collect();
    if port != SIMULATOR && d.simulated_map {
        d.heightmap = None;
        d.simulated_map = false;
    }
    if port != SIMULATOR && d.flat.simulated_map {
        d.flat.map = None;
        d.flat.simulated_map = false;
    }
    d.machine = Some(start(app, link, &port)?);
    let serial = d.wanted.as_ref().map_or(0, |w| w.serial + 1);
    d.wanted = Some(Wanted { port, id, serial });
    d.retry_error.clear();
    Ok(Json(json!({})))
}

async fn machine_action(State(app): State<App>, Json(a): Json<Action>) -> Api<Json<Value>> {
    if let Action::Connect { port } = a {
        return connect(&app, port).await;
    }
    let mut d = app.lock();
    d.collect();
    if let Action::ClearRuns = a {
        d.runs.clear();
        return Ok(Json(json!({})));
    }
    if let Action::FlatClearMap = a {
        d.flat.map = None;
        return Ok(Json(json!({})));
    }
    if let Action::FlatClearRuns = a {
        d.flat.runs.clear();
        return Ok(Json(json!({})));
    }
    if let Action::SolidClearRuns = a {
        d.solid.runs.clear();
        return Ok(Json(json!({})));
    }
    if let Action::SpoilClearRuns = a {
        d.spoil.runs.clear();
        return Ok(Json(json!({})));
    }
    if let Action::Disconnect = a {
        // A job cut off by disconnecting still shows as stopped.
        if let Some(m) = &d.machine {
            let mut status = m.status.lock().unwrap();
            if let Some(t) = status.task.as_ref().filter(|t| t.kind == "run") {
                let o = Outcome { id: t.id.clone(), completed: false, done: t.done, total: t.total };
                status.outcomes.push(o);
            }
        }
        d.collect();
        d.machine = None;
        d.wanted = None;
        return Ok(Json(json!({})));
    }
    let s = d.settings.clone();
    d.machine.as_ref().ok_or("connect to a machine first")?;
    let line = |l: String| Command::Line(l);
    // Each mode's zero is for its own material, so setting one leaves the
    // other's heightmap wrong.
    let solid_zero =
        matches!(a, Action::SolidZeroZ | Action::SolidTouchOff | Action::SpoilZeroZ | Action::SpoilTouchOff);
    let stale_board =
        solid_zero || matches!(a, Action::ZeroXy | Action::FlatZeroZ | Action::FlatTouchOff | Action::FlatProbeLevels);
    let stale_flat = solid_zero || matches!(a, Action::ZeroXy | Action::ZeroZ { .. } | Action::TouchOff | Action::Probe);
    let measuring = match a {
        Action::FlatProbeTop => Some(false),
        Action::SolidProbeTop => Some(true),
        _ => None,
    };
    let probing = match a {
        Action::Probe => Some(false),
        Action::FlatProbeLevels => Some(true),
        _ => None,
    };
    let command = match a {
        Action::Jog { x, y, z, feed } => {
            if ![x, y, z, feed].iter().all(|v| v.is_finite()) || x.abs().max(y.abs()) > 100.0 || z.abs() > 10.0 {
                return Err("jog distance out of range".into());
            }
            let n = gcode::num;
            line(format!("$J=G91 G21 X{} Y{} Z{} F{}", n(x), n(y), n(z), n(feed.clamp(1.0, 2000.0))))
        }
        Action::JogCancel => Command::Realtime(0x85),
        Action::ZeroXy => line("G10 L20 P1 X0 Y0".into()),
        Action::ZeroZ { compensate } => {
            let z = match d.heightmap.as_ref().filter(|_| compensate) {
                // Heights are relative to the first probe point, which may not
                // be where the head is now.
                Some(map) => height_under_head(&d, map, s.probe_spacing)?,
                None => 0.0,
            };
            line(format!("G10 L20 P1 Z{z:.4}"))
        }
        // Z is left where it is: the operator judges the clearance.
        Action::GotoZero => {
            // Zero is not where the user thinks until this is settled.
            if d.machine.as_ref().is_some_and(|m| m.status.lock().unwrap().restore.is_some()) {
                return Err("restore or discard the saved work zero first".into());
            }
            line("G90 G0 X0 Y0".into())
        }
        Action::RestoreZero => Command::Restore,
        Action::DiscardZero => Command::DiscardRestore,
        Action::Unlock => line("$X".into()),
        Action::Spindle { dir, speed } => {
            let dir = ["off", "cw", "ccw"].into_iter().find(|d| *d == dir).ok_or("unknown spindle direction")?;
            if !speed.is_finite() || !(0.0..=100_000.0).contains(&speed) {
                return Err("spindle speed out of range".into());
            }
            Command::Spindle { dir, speed }
        }
        Action::Home => line("$H".into()),
        Action::Probe => {
            let area = project::place(&d.files(), &s).cut_area(&s);
            Command::Probe { grid: Grid::plan(area, &s)?, params: probe_params(&s) }
        }
        Action::TouchOff => Command::TouchOff {
            // Re-zero where the heightmap was zeroed, so it still applies.
            at: d.heightmap.as_ref().map(|h| h.grid.visit(0).1),
            params: probe_params(&s),
            plate: 0.0,
        },
        Action::FlatZeroZ => {
            let z = match &d.flat.map {
                // As for a board: heights are relative to the first point.
                Some(map) => height_under_head(&d, map, s.probe_spacing)?,
                None => 0.0,
            };
            line(format!("G10 L20 P1 Z{z:.4}"))
        }
        // Where the bit is now, unless levels have been probed: then at their
        // first point, so that they still apply after a tool change.
        Action::FlatTouchOff => Command::TouchOff {
            at: d.flat.map.as_ref().map(|m| m.grid.visit(0).1),
            params: probe_params(&s),
            plate: d.flat.settings.plate,
        },
        Action::FlatProbeLevels => {
            let grid = flat_api::level_grid(&d)?;
            Command::Probe { grid, params: probe_params(&s) }
        }
        Action::FlatProbeTop => {
            if d.flat.settings.zero != Zero::Spoilboard {
                return Err("the top is measured only with Z zero on the spoilboard".into());
            }
            Command::ProbeTop { params: probe_params(&s), plate: d.flat.settings.plate }
        }
        Action::FlatRun { op } => {
            let (name, lines) = flat_api::build_program(&d, &op)?;
            Command::Run { id: format!("{}{op}", flat_api::RUN), name, lines }
        }
        Action::Run { op, compensate } => {
            let (name, lines) = build_program(&d, &op, compensate)?;
            Command::Run { id: run_key(&s, &op), name, lines }
        }
        Action::Remill { area, extra, compensate } => {
            if !(0.005..=0.2).contains(&extra) || !area.iter().all(|v| v.is_finite()) {
                return Err("re-mill between 0.005 and 0.2 mm deeper".into());
            }
            let job = d.job.as_ref().ok_or("generate the toolpaths first")?;
            let isolation = job.operations.iter().find(|o| o.id == "isolation").ok_or("there is no isolation to re-mill")?;
            let o = cam::remill(isolation, &s, area, extra).ok_or("no isolation groove crosses that area")?;
            let (name, lines) = program_for(&d, &o, 0.0, board_map(&d, &o, compensate)?)?;
            Command::Run { id: run_key(&s, &o.id), name, lines }
        }
        Action::SolidZeroZ => line("G10 L20 P1 Z0".into()),
        Action::SolidTouchOff => Command::TouchOff { at: None, params: probe_params(&s), plate: d.solid.settings.plate },
        Action::SolidProbeTop => {
            if d.solid.settings.zero != Zero::Spoilboard {
                return Err("the top is measured only with Z zero on the spoilboard".into());
            }
            Command::ProbeTop { params: probe_params(&s), plate: d.solid.settings.plate }
        }
        Action::SolidRun { op } => {
            let (name, lines) = solid_api::build_program(&d, &op)?;
            Command::Run { id: format!("{}{op}", solid_api::RUN), name, lines }
        }
        Action::SpoilZeroZ => line("G10 L20 P1 Z0".into()),
        Action::SpoilTouchOff => Command::TouchOff { at: None, params: probe_params(&s), plate: d.spoil.settings.plate },
        Action::SpoilRun { op } => {
            let (name, lines) = spoil_api::build_program(&d, &op)?;
            Command::Run { id: format!("{}{op}", spoil_api::RUN), name, lines }
        }
        Action::Pause => Command::Realtime(b'!'),
        Action::Resume => Command::Realtime(b'~'),
        Action::Abort => Command::Abort,
        Action::Reset => Command::Reset,
        Action::Connect { .. }
        | Action::Disconnect
        | Action::ClearRuns
        | Action::FlatClearRuns
        | Action::FlatClearMap
        | Action::SolidClearRuns
        | Action::SpoilClearRuns => {
            unreachable!("handled above")
        }
    };
    d.machine.as_ref().ok_or("connect to a machine first")?.request(command)?;
    // Moving XY zero or starting a new probe makes the old heightmap wrong.
    if stale_board || probing.is_some() {
        d.heightmap = None;
    }
    if stale_flat || probing.is_some() {
        d.flat.map = None;
    }
    if let Some(flat) = probing {
        d.flat.probing = flat;
    }
    if let Some(solid) = measuring {
        d.solid.measuring = solid;
    }
    Ok(Json(json!({})))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// A link that has just been pulled out.
    struct Dead;

    impl Transport for Dead {
        fn write(&mut self, _: &[u8]) -> std::io::Result<()> {
            Ok(())
        }
        fn read_line(&mut self, _: Duration) -> std::io::Result<Option<String>> {
            Err(std::io::ErrorKind::UnexpectedEof.into())
        }
    }

    #[test]
    fn a_lost_link_is_reopened() {
        let app = App {
            data: Arc::default(),
            sim_speed: 5000.0,
            camera: Camera::default(),
            journal: Journal::open(None),
            sim_journal: Journal::open(None),
        };
        {
            let mut d = app.lock();
            d.machine = Some(Machine::connect(Box::new(Dead), SIMULATOR).unwrap());
            d.wanted = Some(Wanted { port: SIMULATOR.into(), id: Default::default(), serial: 0 });
        }
        let watched = app.clone();
        std::thread::spawn(move || keep_connected(watched));
        let start = Instant::now();
        loop {
            let status = app.lock().machine.as_ref().map(|m| m.status.lock().unwrap().clone());
            if status.is_some_and(|s| s.connected && s.state == "Idle") {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(20), "never reconnected");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
