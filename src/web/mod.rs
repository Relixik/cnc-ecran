//! Web interface served by `cnc-ecran` itself (replaces CNCjs).
//!
//! HTTP threads never touch `App` (it lives on the UI thread): actions are sent as `WebReq` over a
//! channel and executed by the 30 ms UI timer through `perform`, like screen actions. Live state
//! comes from `SharedRef` and is pushed to browsers with Server-Sent Events.

use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tiny_http::{Header, Method, Request, Response, Server};

use crate::actions::Action;
use crate::job::files::{self, Root, Roots};
use crate::job::history;
use crate::settings;
use crate::shared::SharedRef;

const HTTP_THREADS: usize = 4;
const SSE_MAX: usize = 4;
/// Stream threads, live or evicted but still blocked on a dead socket.
const SSE_THREADS_MAX: usize = 16;
const SSE_TICK: Duration = Duration::from_millis(100);
const SSE_PING: Duration = Duration::from_secs(5);
const UI_TIMEOUT: Duration = Duration::from_secs(2);
/// A load reads and checks the whole file on the UI thread: 1.5 million lines take 2.2 s on a PC, more on the CB1.
const LOAD_TIMEOUT: Duration = Duration::from_secs(60);
const BODY_MAX: u64 = 64 * 1024;

const INDEX_HTML: &str = include_str!("../../web/index.html");
const APP_CSS: &str = include_str!("../../web/app.css");
const APP_JS: &str = include_str!("../../web/app.js");
const VIEW3D_JS: &str = include_str!("../../web/view3d.js");
const GCODE_JS: &str = include_str!("../../web/gcode.js");
const ICONS_SLINT: &str = include_str!("../../ui/icons.slint");
const FONTS: [(&str, &[u8]); 2] = [
    (
        "/fonts/BarlowSemiCondensed-Medium.ttf",
        include_bytes!("../../ui/fonts/BarlowSemiCondensed-Medium.ttf"),
    ),
    (
        "/fonts/BarlowSemiCondensed-Bold.ttf",
        include_bytes!("../../ui/fonts/BarlowSemiCondensed-Bold.ttf"),
    ),
];

/// An action from a browser, executed on the UI thread; the result goes back on `reply`, with the
/// `load_id` after the action (a reload from the history needs it for the resume that follows).
pub struct WebReq {
    pub action: Action,
    pub reply: Sender<Result<u64, String>>,
    /// Past it, the browser was told the screen did not answer.
    pub deadline: Instant,
}

struct Ctx {
    shared: SharedRef,
    ui: Sender<WebReq>,
    sse: Mutex<SseSlots>,
    icons_js: String,
    roots: Roots,
    config: PathBuf,
}

/// `CNC_WEB_PORT`, else 80 on the CB1 (Linux) and 8000 on a development PC.
pub fn port() -> u16 {
    std::env::var("CNC_WEB_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(if cfg!(target_os = "linux") { 80 } else { 8000 })
}

pub fn spawn(port: u16, shared: SharedRef, ui: Sender<WebReq>) -> Result<(), String> {
    start(
        &format!("0.0.0.0:{port}"),
        shared,
        ui,
        Roots::from_env(),
        settings::config_dir(),
    )
    .map(|_| ())
}

/// Binds `addr` and starts the worker threads; returns the bound port.
/// `config` is the folder holding `historique.csv`.
fn start(addr: &str, shared: SharedRef, ui: Sender<WebReq>, roots: Roots, config: PathBuf) -> Result<u16, String> {
    let server = Server::http(addr).map_err(|e| format!("{addr} : {e}"))?;
    let port = server.server_addr().to_ip().map(|a| a.port()).unwrap_or(0);
    let server = Arc::new(server);
    let ctx = Arc::new(Ctx {
        shared,
        ui,
        sse: Mutex::default(),
        icons_js: icons_js(ICONS_SLINT),
        roots,
        config,
    });
    for _ in 0..HTTP_THREADS {
        let (server, ctx) = (server.clone(), ctx.clone());
        std::thread::spawn(move || {
            while let Ok(req) = server.recv() {
                // Only actions stay on the workers STOP needs. Anything else may last as long as the network or a
                // file allows: a page a dead phone stops reading (until TCP gives up), an upload, a USB copy.
                let path = req.url().split('?').next().unwrap_or("");
                if path == "/api/action" {
                    handle(req, &ctx);
                } else {
                    let ctx = ctx.clone();
                    std::thread::spawn(move || handle(req, &ctx));
                }
            }
        });
    }
    Ok(port)
}

/// `const ICONS = {name:"path", …};` from the `out property <string> name: "path";` lines of icons.slint.
fn icons_js(slint: &str) -> String {
    let entries: Vec<String> = slint
        .lines()
        .filter_map(|l| {
            let rest = l.trim().strip_prefix("out property <string> ")?;
            let (name, value) = rest.split_once(':')?;
            let value = value.trim().strip_suffix(';')?;
            Some(format!("{}:{value}", name.trim().replace('-', "_")))
        })
        .collect();
    format!("const ICONS = {{{}}};\n", entries.join(","))
}

/// File name for `Content-Disposition`: printable ASCII only, so a name cannot break out of the header.
fn attachment_name(p: &std::path::Path) -> String {
    let name = p
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    name.chars()
        .map(|c| {
            if (c.is_ascii_graphic() || c == ' ') && c != '"' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// `Content-Disposition` keeping accents: `filename*` (RFC 6266) carries the UTF-8 name percent-encoded, still
/// plain ASCII in the header; `filename` stays as the fallback for old clients.
fn content_disposition(p: &std::path::Path) -> String {
    let name = p
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let encoded: String = name
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'!'
            | b'#'
            | b'$'
            | b'&'
            | b'+'
            | b'-'
            | b'.'
            | b'^'
            | b'_'
            | b'`'
            | b'|'
            | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect();
    format!(
        "attachment; filename=\"{}\"; filename*=UTF-8''{encoded}",
        attachment_name(p)
    )
}

fn header(name: &str, value: &str) -> Header {
    // Only called with ASCII: constants, MIME types and `attachment_name`; from_bytes cannot fail on them.
    Header::from_bytes(name.as_bytes(), value.as_bytes()).expect("ASCII header")
}

fn send(req: Request, status: u16, mime: &str, body: impl Into<Vec<u8>>) {
    let resp = Response::from_data(body.into())
        .with_status_code(status)
        .with_header(header("Content-Type", mime));
    let _ = req.respond(resp);
}

fn send_json(req: Request, status: u16, value: serde_json::Value) {
    send(req, status, "application/json; charset=utf-8", value.to_string());
}

fn send_error(req: Request, status: u16, msg: &str) {
    send_json(req, status, serde_json::json!({ "ok": false, "error": msg }));
}

/// `Host` header that names the CB1 by address: a site that points its own name at the CB1 (DNS rebinding)
/// would otherwise be treated by the browser as the page itself.
fn host_allowed(host: &str) -> bool {
    let name = match host.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or(""),
        None => host.rsplit_once(':').map_or(host, |(name, _)| name),
    };
    name.eq_ignore_ascii_case("localhost") || name.parse::<std::net::IpAddr>().is_ok()
}

fn handle(mut req: Request, ctx: &Arc<Ctx>) {
    let host_ok = req
        .headers()
        .iter()
        .any(|h| h.field.equiv("Host") && host_allowed(h.value.as_str()));
    if !host_ok {
        return send_error(
            req,
            403,
            "Requête refusée : ouvre la page par l'adresse IP de la machine",
        );
    }
    let url = req.url().to_string();
    let path = url.split('?').next().unwrap_or("");
    // Another site can POST text/plain without a CORS preflight; requiring JSON forces one, which we never answer.
    let json = req
        .headers()
        .iter()
        .any(|h| h.field.equiv("Content-Type") && h.value.as_str().starts_with("application/json"));
    if *req.method() == Method::Post && !json {
        return send_error(req, 415, "Requête refusée : JSON attendu");
    }
    match (req.method(), path) {
        (Method::Get, "/") => send(req, 200, "text/html; charset=utf-8", INDEX_HTML),
        (Method::Get, "/app.css") => send(req, 200, "text/css; charset=utf-8", APP_CSS),
        (Method::Get, "/app.js") => send(req, 200, "text/javascript; charset=utf-8", APP_JS),
        (Method::Get, "/view3d.js") => send(req, 200, "text/javascript; charset=utf-8", VIEW3D_JS),
        (Method::Get, "/gcode.js") => send(req, 200, "text/javascript; charset=utf-8", GCODE_JS),
        (Method::Get, "/icons.js") => send(req, 200, "text/javascript; charset=utf-8", ctx.icons_js.clone()),
        (Method::Get, p) if p.starts_with("/fonts/") => match FONTS.iter().find(|(f, _)| *f == p) {
            Some((_, data)) => send(req, 200, "font/ttf", *data),
            None => send_error(req, 404, "Introuvable"),
        },
        (Method::Get, "/api/state") => {
            let snap = ctx.shared.lock().map(|s| s.snap.clone()).unwrap_or_default();
            send_json(req, 200, serde_json::to_value(snap).unwrap_or_default());
        }
        (Method::Get, "/api/events") => sse(req, ctx),
        (Method::Get, "/api/job/file") => {
            let file = ctx.shared.lock().ok().and_then(|s| s.job_file.clone());
            match file.map(std::fs::File::open) {
                Some(Ok(f)) => {
                    let _ = req.respond(Response::from_file(f).with_header(header("Content-Type", "text/plain")));
                }
                _ => send_error(req, 404, "Aucun programme chargé"),
            }
        }
        (_, p) if p.starts_with("/api/files") => files_route(req, ctx, p, &url),
        (Method::Get, "/api/history") => match history::read(&ctx.config) {
            Ok(list) => send_json(req, 200, serde_json::json!(list)),
            Err(e) => send_error(req, 500, &format!("Historique illisible : {e}")),
        },
        (Method::Post, "/api/history/reload") => {
            let mut body = String::new();
            let _ = req.as_reader().take(BODY_MAX).read_to_string(&mut body);
            // By start time, not position: a job ending meanwhile shifts the list.
            let start = serde_json::from_str::<serde_json::Value>(&body)
                .ok()
                .and_then(|v| v["start"].as_u64());
            let record = start.and_then(|t| history::read(&ctx.config).ok()?.into_iter().find(|r| r.start == t));
            // The path comes from a text file: it must stay inside the G-code folders.
            let Some((record, path)) =
                record.and_then(|r| files::inside_roots(&ctx.roots, Path::new(&r.path)).map(|p| (r, p)))
            else {
                return send_error(req, 409, "Fichier introuvable dans les dossiers G-code");
            };
            // The recorded line only in the same content: a file regenerated under the same name gets none.
            let line = files::read_for_load(&path)
                .ok()
                .and_then(|text| record.resume_line(files::text_hash(&text)));
            run_action_with(req, ctx, Action::LoadFile { path }, line)
        }
        (Method::Post, "/api/action") => {
            let mut body = String::new();
            if req.as_reader().take(BODY_MAX).read_to_string(&mut body).is_err() {
                return send_error(req, 400, "Requête illisible");
            }
            match serde_json::from_str::<Action>(&body) {
                // Paths from the browser go through the allowed-folder resolution.
                Ok(Action::LoadFile { .. }) => send_error(req, 400, "Charger un fichier : passer par la liste"),
                Ok(action) => run_action(req, ctx, action),
                Err(e) => send_error(req, 400, &format!("Action invalide : {e}")),
            }
        }
        _ => send_error(req, 404, "Introuvable"),
    }
}

/// Query string of `url` as a map, percent-decoded (`+` is a space).
fn query(url: &str) -> HashMap<String, String> {
    let decode = |s: &str| {
        let b = s.as_bytes();
        let mut out = Vec::with_capacity(b.len());
        let mut i = 0;
        while i < b.len() {
            let hex = s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok());
            match (b[i], hex) {
                (b'+', _) => out.push(b' '),
                (b'%', Some(v)) => {
                    out.push(v);
                    i += 2;
                }
                (c, _) => out.push(c),
            }
            i += 1;
        }
        String::from_utf8_lossy(&out).into_owned()
    };
    let q = url.split_once('?').map(|(_, q)| q).unwrap_or("");
    q.split('&')
        .map(|kv| kv.split_once('=').unwrap_or((kv, "")))
        .filter(|(k, _)| !k.is_empty())
        .map(|(k, v)| (decode(k), decode(v)))
        .collect()
}

/// Body of the POST file routes; unused fields stay empty.
#[derive(serde::Deserialize)]
struct FileReq {
    #[serde(default)]
    root: Option<Root>,
    #[serde(default)]
    path: String,
    /// Folder to create inside `path`.
    #[serde(default)]
    name: String,
    #[serde(default)]
    from: String,
    #[serde(default)]
    to: String,
}

fn files_route(mut req: Request, ctx: &Arc<Ctx>, path: &str, url: &str) {
    let q = query(url);
    let root = if q.get("root").is_some_and(|r| r == "usb") {
        Root::Usb
    } else {
        Root::Gcodes
    };
    let rel = q.get("path").cloned().unwrap_or_default();
    // `job_file` is set by the load itself; the snapshot's `busy_path` lags up to a UI tick.
    let busy = ctx.shared.lock().ok().and_then(|s| s.job_file.clone());
    let busy = busy.as_deref();
    let done = |req: Request, r: Result<(), String>| match r {
        Ok(()) => {
            if let Ok(mut s) = ctx.shared.lock() {
                s.files_dirty = true;
            }
            send_json(req, 200, serde_json::json!({ "ok": true }))
        }
        Err(e) => send_error(req, 409, &e),
    };
    match (req.method(), path) {
        (Method::Get, "/api/files") => match files::list(&ctx.roots, root, &rel) {
            Ok(entries) => {
                let usb = ctx.roots.usb.as_ref().is_some_and(|u| u.is_dir());
                let dir = files::folder(&ctx.roots, root, &rel).ok();
                let start = files::start_folder(&ctx.roots, root);
                send_json(
                    req,
                    200,
                    serde_json::json!({ "entries": entries, "usb": usb, "dir": dir, "start": start }),
                );
            }
            Err(e) => send_error(req, 400, &e),
        },
        (Method::Get, "/api/files/folders") => {
            send_json(req, 200, serde_json::json!({ "folders": files::folders(&ctx.roots) }));
        }
        (Method::Get, "/api/files/download") => match files::resolve(&ctx.roots, root, &rel) {
            Ok(p) => match std::fs::File::open(&p) {
                Ok(f) => {
                    let resp = Response::from_file(f)
                        .with_header(header("Content-Type", "application/octet-stream"))
                        .with_header(header("Content-Disposition", &content_disposition(&p)));
                    let _ = req.respond(resp);
                }
                Err(e) => send_error(req, 404, &format!("Lecture impossible : {e}")),
            },
            Err(e) => send_error(req, 400, &e),
        },
        (Method::Put, "/api/files/upload") => {
            let replace = q.get("replace").is_some_and(|v| v == "1");
            let left = req.body_length().unwrap_or(0);
            let mut body = Exact {
                inner: req.as_reader(),
                left,
            };
            // A transfer can last minutes: the loaded file is checked again, under the lock `load_file` reads under.
            let r = files::receive(&ctx.roots, &rel, &mut body, replace, busy).and_then(|part| {
                let shared = ctx.shared.lock().ok();
                part.commit(shared.as_ref().and_then(|s| s.job_file.as_deref()))
            });
            done(req, r)
        }
        (Method::Post, _) => {
            let mut body = String::new();
            let _ = req.as_reader().take(BODY_MAX).read_to_string(&mut body);
            let Ok(f) = serde_json::from_str::<FileReq>(&body) else {
                return send_error(req, 400, "Requête invalide");
            };
            let root = f.root.unwrap_or(Root::Gcodes);
            match path {
                "/api/files/mkdir" => done(req, files::mkdir(&ctx.roots, &f.path, &f.name)),
                "/api/files/rename" => done(req, files::rename(&ctx.roots, &f.from, &f.to, busy)),
                "/api/files/delete" => done(req, files::delete(&ctx.roots, root, &f.path, busy)),
                "/api/files/copy" => done(req, files::copy_usb(&ctx.roots, &f.from, &f.to)),
                "/api/files/load" => match files::resolve(&ctx.roots, root, &f.path) {
                    Ok(path) => run_action(req, ctx, Action::LoadFile { path }),
                    Err(e) => send_error(req, 400, &e),
                },
                _ => send_error(req, 404, "Introuvable"),
            }
        }
        _ => send_error(req, 404, "Introuvable"),
    }
}

/// Request body of announced length `left`. tiny_http ends a body cut short (closed tab, lost Wi-Fi) with `Ok(0)`,
/// as if it were complete: that becomes an error, so the upload is dropped instead of saved half.
struct Exact<'a> {
    inner: &'a mut dyn Read,
    left: usize,
}

impl Read for Exact<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        if n == 0 && self.left > 0 && !buf.is_empty() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "connexion coupée",
            ));
        }
        self.left = self.left.saturating_sub(n);
        Ok(n)
    }
}

/// Hands the action to the UI thread and waits for its verdict.
fn run_action(req: Request, ctx: &Ctx, action: Action) {
    run_action_with(req, ctx, action, None)
}

/// `resume_line`: line to offer after a reload from the history, 1-based.
fn run_action_with(req: Request, ctx: &Ctx, action: Action, resume_line: Option<usize>) {
    let wait = match action {
        // These read or walk the whole program on the UI thread.
        Action::LoadFile { .. }
        | Action::ReloadResume
        | Action::Surfacing
        | Action::StartJob { .. }
        | Action::ResumeAt { .. } => LOAD_TIMEOUT,
        _ => UI_TIMEOUT,
    };
    let (tx, rx) = channel();
    let deadline = Instant::now() + wait;
    if ctx
        .ui
        .send(WebReq {
            action,
            reply: tx,
            deadline,
        })
        .is_err()
    {
        return send_error(req, 503, "L'écran ne répond pas");
    }
    match rx.recv_timeout(wait) {
        Ok(Ok(load)) => send_json(
            req,
            200,
            serde_json::json!({ "ok": true, "load": load, "resume_line": resume_line }),
        ),
        Ok(Err(e)) => send_error(req, 409, &e),
        Err(_) => send_error(req, 504, "L'écran ne répond pas"),
    }
}

/// Live SSE streams, oldest first. A browser gone without closing (a phone out of Wi-Fi range) keeps its socket
/// until TCP gives up, about 15 minutes: a new browser takes the oldest stream's place instead of being refused.
#[derive(Default)]
struct SseSlots {
    /// Stream id, and the tab and page-load ids the browser sent (empty: unknown).
    live: VecDeque<(u64, String, String)>,
    next: u64,
    threads: usize,
}

impl SseSlots {
    /// A new stream's id for tab `page`, page load `inst`. The same load reconnecting (EventSource after a network
    /// drop) replaces its dead stream at once. When all places are taken, it evicts that tab's previous stream (a
    /// reload, or a duplicated tab, which shares the tab id), else the oldest one; `None` past `SSE_THREADS_MAX`.
    fn open(&mut self, page: &str, inst: &str) -> Option<u64> {
        if self.threads >= SSE_THREADS_MAX {
            return None;
        }
        if !inst.is_empty() {
            self.live.retain(|(_, _, i)| i != inst);
        }
        if self.live.len() >= SSE_MAX {
            let own = self.live.iter().position(|(_, p, _)| !page.is_empty() && p == page);
            self.live.remove(own.unwrap_or(0));
        }
        self.next += 1;
        self.live.push_back((self.next, page.to_string(), inst.to_string()));
        self.threads += 1;
        Some(self.next)
    }

    fn is_live(&self, id: u64) -> bool {
        self.live.iter().any(|&(l, ..)| l == id)
    }

    fn close(&mut self, id: u64) {
        self.live.retain(|&(l, ..)| l != id);
        self.threads -= 1;
    }
}

/// Releases an SSE slot when the client thread ends, however it ends.
struct SseSlot<'a>(&'a Mutex<SseSlots>, u64);
impl Drop for SseSlot<'_> {
    fn drop(&mut self) {
        if let Ok(mut s) = self.0.lock() {
            s.close(self.1);
        }
    }
}

fn sse(req: Request, ctx: &Arc<Ctx>) {
    let mut q = query(req.url());
    let mut id_of = |k: &str| -> String { q.remove(k).unwrap_or_default().chars().take(64).collect() };
    let (page, inst) = (id_of("page"), id_of("inst"));
    let Some(id) = ctx.sse.lock().ok().and_then(|mut s| s.open(&page, &inst)) else {
        return send_error(req, 503, "Trop de navigateurs connectés");
    };
    let _slot = SseSlot(&ctx.sse, id);
    // Raw stream: tiny_http's own response writer may buffer events.
    let mut w = req.into_writer();
    let alive = || ctx.sse.lock().is_ok_and(|s| s.is_live(id));
    let _ = stream_events(&mut w, &ctx.shared, &alive, SSE_PING);
}

/// Streams until a write fails or `alive` says this stream was evicted, which the browser is then told. A stream
/// quiet for `ping` gets a `ping` event: the page tells a dead stream (power cut, Wi-Fi gone) by its silence.
fn stream_events(
    w: &mut dyn Write,
    shared: &SharedRef,
    alive: &dyn Fn() -> bool,
    ping: Duration,
) -> std::io::Result<()> {
    w.write_all(
        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n",
    )?;
    let (mut version, mut seq) = (None, 0);
    let mut last_write = Instant::now();
    while alive() {
        let mut out = String::new();
        if let Ok(s) = shared.lock() {
            if version != Some(s.version) {
                version = Some(s.version);
                out += &format!(
                    "event: state\ndata: {}\n\n",
                    serde_json::to_string(&s.snap).unwrap_or_default()
                );
            }
            let lines = s.console_since(seq);
            if let Some(last) = lines.last() {
                seq = last.seq;
                out += &format!(
                    "event: console\ndata: {}\n\n",
                    serde_json::to_string(&lines).unwrap_or_default()
                );
            }
        }
        if out.is_empty() && last_write.elapsed() >= ping {
            out = "event: ping\ndata: {}\n\n".into();
        }
        if !out.is_empty() {
            w.write_all(out.as_bytes())?;
            w.flush()?;
            last_write = Instant::now();
        }
        std::thread::sleep(SSE_TICK);
    }
    // tiny_http keeps the socket's read half: the browser sees no end of stream, so it is told.
    w.write_all(b"event: evicted\ndata: {}\n\n")?;
    w.flush()
}

#[cfg(test)]
mod tests;
