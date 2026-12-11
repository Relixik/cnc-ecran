//! Web interface served by `cnc-ecran` itself (replaces CNCjs).
//!
//! HTTP threads never touch `App` (it lives on the UI thread): actions are sent as `WebReq` over a
//! channel and executed by the 30 ms UI timer through `perform`, like screen actions. Live state
//! comes from `SharedRef` and is pushed to browsers with Server-Sent Events.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, Instant};

use tiny_http::{Header, Method, Request, Response, Server};

use crate::actions::Action;
use crate::job::files::{self, Root, Roots};
use crate::job::history;
use crate::settings;
use crate::shared::SharedRef;

const HTTP_THREADS: usize = 4;
const SSE_MAX: usize = 4;
const SSE_TICK: Duration = Duration::from_millis(100);
const SSE_PING: Duration = Duration::from_secs(5);
const UI_TIMEOUT: Duration = Duration::from_secs(2);
const BODY_MAX: u64 = 64 * 1024;

const INDEX_HTML: &str = include_str!("../../web/index.html");
const APP_CSS: &str = include_str!("../../web/app.css");
const APP_JS: &str = include_str!("../../web/app.js");
const VIEW3D_JS: &str = include_str!("../../web/view3d.js");
const GCODE_JS: &str = include_str!("../../web/gcode.js");
const ICONS_SLINT: &str = include_str!("../../ui/icons.slint");
const FONTS: [(&str, &[u8]); 3] = [
    (
        "/fonts/Roboto-Regular.ttf",
        include_bytes!("../../ui/fonts/Roboto-Regular.ttf"),
    ),
    (
        "/fonts/Roboto-Medium.ttf",
        include_bytes!("../../ui/fonts/Roboto-Medium.ttf"),
    ),
    (
        "/fonts/Roboto-Bold.ttf",
        include_bytes!("../../ui/fonts/Roboto-Bold.ttf"),
    ),
];

/// An action from a browser, executed on the UI thread; the result goes back on `reply`, with the
/// `load_id` after the action (a reload from the history needs it for the resume that follows).
pub struct WebReq {
    pub action: Action,
    pub reply: Sender<Result<u64, String>>,
}

struct Ctx {
    shared: SharedRef,
    ui: Sender<WebReq>,
    sse_clients: AtomicUsize,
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
        sse_clients: AtomicUsize::new(0),
        icons_js: icons_js(ICONS_SLINT),
        roots,
        config,
    });
    for _ in 0..HTTP_THREADS {
        let (server, ctx) = (server.clone(), ctx.clone());
        std::thread::spawn(move || {
            while let Ok(req) = server.recv() {
                // A file transfer lasts as long as the network allows: never let it hold a worker STOP may need.
                let path = req.url().split('?').next().unwrap_or("");
                if matches!(path, "/api/files/download" | "/api/files/upload" | "/api/job/file") {
                    let ctx = ctx.clone();
                    std::thread::spawn(move || handle(req, &ctx));
                } else {
                    handle(req, &ctx);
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
        (Method::Get, "/api/history") => send_json(req, 200, serde_json::json!(history::read(&ctx.config))),
        (Method::Post, "/api/history/reload") => {
            let mut body = String::new();
            let _ = req.as_reader().take(BODY_MAX).read_to_string(&mut body);
            // By start time, not position: a job ending meanwhile shifts the list.
            let start = serde_json::from_str::<serde_json::Value>(&body)
                .ok()
                .and_then(|v| v["start"].as_u64());
            let record = start.and_then(|t| history::read(&ctx.config).into_iter().find(|r| r.start == t));
            // The path comes from a text file: it must stay inside the G-code folders.
            match record.and_then(|r| files::inside_roots(&ctx.roots, Path::new(&r.path))) {
                Some(path) => run_action(req, ctx, Action::LoadFile { path }),
                None => send_error(req, 409, "Fichier introuvable dans les dossiers G-code"),
            }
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
                send_json(req, 200, serde_json::json!({ "entries": entries, "usb": usb }));
            }
            Err(e) => send_error(req, 400, &e),
        },
        (Method::Get, "/api/files/download") => match files::resolve(&ctx.roots, root, &rel) {
            Ok(p) => match std::fs::File::open(&p) {
                Ok(f) => {
                    let name = attachment_name(&p);
                    let resp = Response::from_file(f)
                        .with_header(header("Content-Type", "application/octet-stream"))
                        .with_header(header(
                            "Content-Disposition",
                            &format!("attachment; filename=\"{name}\""),
                        ));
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
                "/api/files/mkdir" => done(req, files::mkdir(&ctx.roots, &f.path)),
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
    let (tx, rx) = channel();
    if ctx.ui.send(WebReq { action, reply: tx }).is_err() {
        return send_error(req, 503, "L'écran ne répond pas");
    }
    match rx.recv_timeout(UI_TIMEOUT) {
        Ok(Ok(load)) => send_json(req, 200, serde_json::json!({ "ok": true, "load": load })),
        Ok(Err(e)) => send_error(req, 409, &e),
        Err(_) => send_error(req, 504, "L'écran ne répond pas"),
    }
}

/// Releases an SSE slot when the client thread ends, however it ends.
struct SseSlot<'a>(&'a AtomicUsize);
impl Drop for SseSlot<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn sse(req: Request, ctx: &Arc<Ctx>) {
    if ctx.sse_clients.fetch_add(1, Ordering::SeqCst) >= SSE_MAX {
        ctx.sse_clients.fetch_sub(1, Ordering::SeqCst);
        return send_error(req, 503, "Trop de navigateurs connectés (4 au plus)");
    }
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let _slot = SseSlot(&ctx.sse_clients);
        // Raw stream: tiny_http's own response writer may buffer events.
        let mut w = req.into_writer();
        let _ = stream_events(&mut w, &ctx.shared);
    });
}

fn stream_events(w: &mut dyn Write, shared: &SharedRef) -> std::io::Result<()> {
    w.write_all(
        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n",
    )?;
    let (mut version, mut seq) = (None, 0);
    let mut last_write = Instant::now();
    loop {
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
        if out.is_empty() && last_write.elapsed() >= SSE_PING {
            out = ": ping\n\n".into();
        }
        if !out.is_empty() {
            w.write_all(out.as_bytes())?;
            w.flush()?;
            last_write = Instant::now();
        }
        std::thread::sleep(SSE_TICK);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::path::PathBuf;
    use std::sync::mpsc;
    use std::time::Duration;

    /// Starts a server on a free port; the fake UI thread answers every action with `reply`.
    fn server(reply: Result<(), String>) -> u16 {
        // Its own folder: tests run in parallel and each one empties its folder first.
        static N: AtomicUsize = AtomicUsize::new(0);
        server_with(reply, &format!("default{}", N.fetch_add(1, Ordering::SeqCst))).0
    }

    /// Same, with its own empty `gcodes` folder; also returns the folder, the received actions and the shared state.
    fn server_with(reply: Result<(), String>, name: &str) -> (u16, PathBuf, mpsc::Receiver<Action>, SharedRef) {
        let dir = std::env::temp_dir().join(format!("cnc-web-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (tx, rx) = mpsc::channel::<WebReq>();
        let (seen_tx, seen) = mpsc::channel();
        std::thread::spawn(move || {
            for r in rx {
                let _ = seen_tx.send(r.action);
                let _ = r.reply.send(reply.clone().map(|()| 7));
            }
        });
        let roots = Roots {
            gcodes: dir.clone(),
            usb: None,
        };
        let shared = SharedRef::default();
        let port = start("127.0.0.1:0", shared.clone(), tx, roots, dir.join("config")).unwrap();
        (port, dir, seen, shared)
    }

    #[test]
    fn history_lists_and_reloads_inside_roots_only() {
        let (port, dir, seen, _) = server_with(Ok(()), "history");
        std::fs::write(dir.join("h.nc"), "G0 X1").unwrap();
        let rec = |start: u64, path: PathBuf| crate::job::history::Record {
            start,
            file: "h.nc".into(),
            path: path.display().to_string(),
            seconds: 5,
            result: "interrompu".into(),
            reason: "liaison fermée".into(),
            line: Some(3),
        };
        crate::job::history::append(&dir.join("config"), &rec(1, std::env::temp_dir().join("ailleurs.nc"))).unwrap();
        crate::job::history::append(&dir.join("config"), &rec(2, dir.join("h.nc"))).unwrap();
        let r = request(port, "GET", "/api/history", "");
        assert!(r.contains("\"result\":\"interrompu\""), "{r}");
        let r = request(port, "POST", "/api/history/reload", r#"{"start":2}"#);
        assert!(r.starts_with("HTTP/1.1 200"), "{r}");
        // The page resumes against this program, not whatever is loaded when the line is typed.
        assert!(r.contains("\"load\":7"), "{r}");
        let Ok(Action::LoadFile { path }) = seen.recv_timeout(Duration::from_secs(1)) else {
            panic!("no load")
        };
        assert_eq!(path, dir.join("h.nc").canonicalize().unwrap());
        let r = request(port, "POST", "/api/history/reload", r#"{"start":1}"#);
        assert!(r.starts_with("HTTP/1.1 409"), "{r}");
        // A job finished since the table was drawn: a position would now point at another record.
        crate::job::history::append(&dir.join("config"), &rec(3, std::env::temp_dir().join("autre.nc"))).unwrap();
        let r = request(port, "POST", "/api/history/reload", r#"{"start":2}"#);
        assert!(r.starts_with("HTTP/1.1 200"), "{r}");
    }

    #[test]
    fn job_file_is_the_raw_gcode() {
        let (port, dir, _, shared) = server_with(Ok(()), "jobfile");
        let r = request(port, "GET", "/api/job/file", "");
        assert!(r.starts_with("HTTP/1.1 404"), "{r}");
        let text = "G0 X1 (début)
G1 Y1 F100
";
        std::fs::write(dir.join("j.nc"), text).unwrap();
        shared.lock().unwrap().job_file = Some(dir.join("j.nc"));
        let r = request(port, "GET", "/api/job/file", "");
        assert!(r.starts_with("HTTP/1.1 200"), "{r}");
        assert!(r.ends_with(text), "{r}");
    }

    #[test]
    fn attachment_name_cannot_inject_headers() {
        let n = attachment_name(std::path::Path::new("a\r\nX-Y: z\"é.nc"));
        assert_eq!(n, "a__X-Y: z__.nc");
    }

    #[test]
    fn query_decodes_percent() {
        let q = query("/x?path=bo%C3%AEte%2Fa+b.nc&replace=1");
        assert_eq!(q.get("path").map(String::as_str), Some("boîte/a b.nc"));
        assert_eq!(q.get("replace").map(String::as_str), Some("1"));
    }

    #[test]
    fn upload_list_load_and_traversal() {
        let (port, dir, seen, _) = server_with(Ok(()), "files");
        let r = request(port, "PUT", "/api/files/upload?path=a.nc", "G0 X1");
        assert!(r.starts_with("HTTP/1.1 200"), "{r}");
        let r = request(port, "PUT", "/api/files/upload?path=a.nc", "G0 X2");
        assert!(r.starts_with("HTTP/1.1 409"), "{r}");
        let r = request(port, "GET", "/api/files?root=gcodes&path=", "");
        assert!(r.contains("\"name\":\"a.nc\""), "{r}");
        let r = request(port, "GET", "/api/files/download?root=gcodes&path=..%2F..%2Fx.nc", "");
        assert!(r.starts_with("HTTP/1.1 400"), "{r}");
        let r = request(port, "POST", "/api/files/load", r#"{"root":"gcodes","path":"a.nc"}"#);
        assert!(r.starts_with("HTTP/1.1 200"), "{r}");
        let Ok(Action::LoadFile { path }) = seen.recv_timeout(Duration::from_secs(1)) else {
            panic!("no load")
        };
        assert_eq!(path, dir.join("a.nc").canonicalize().unwrap());
    }

    fn connect(port: u16) -> TcpStream {
        let s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        s
    }

    fn request(port: u16, method: &str, path: &str, body: &str) -> String {
        request_typed(port, method, path, "application/json", body)
    }

    fn request_typed(port: u16, method: &str, path: &str, content_type: &str, body: &str) -> String {
        let mut s = connect(port);
        write!(
            s,
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut out = Vec::new();
        let _ = s.read_to_end(&mut out);
        String::from_utf8_lossy(&out).into_owned()
    }

    /// Reads an open stream until `needle` shows up (SSE never closes).
    fn read_until(s: &mut TcpStream, needle: &str) -> String {
        let mut out = String::new();
        let mut buf = [0u8; 4096];
        while !out.contains(needle) {
            match s.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => out.push_str(&String::from_utf8_lossy(&buf[..n])),
            }
        }
        out
    }

    fn open_sse(port: u16) -> (TcpStream, String) {
        let mut s = connect(port);
        write!(s, "GET /api/events HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").unwrap();
        let head = read_until(&mut s, "event: state");
        (s, head)
    }

    #[test]
    fn serves_index() {
        let r = request(server(Ok(())), "GET", "/", "");
        assert!(r.starts_with("HTTP/1.1 200"), "{r}");
        assert!(r.contains("<html lang=\"fr\">"));
    }

    #[test]
    fn icons_js_contains_stop() {
        let r = request(server(Ok(())), "GET", "/icons.js", "");
        assert!(r.contains("stop:\"M13 13H11V7"), "{r}");
    }

    #[test]
    fn slow_transfers_do_not_hold_up_actions() {
        let port = server(Ok(()));
        // Uploads whose body never arrives, like a big file over a weak Wi-Fi.
        let _stuck: Vec<TcpStream> = (0..HTTP_THREADS + 1)
            .map(|i| {
                let mut s = connect(port);
                write!(
                    s,
                    "PUT /api/files/upload?path=s{i}.nc HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 1000000\r\n\r\nG0"
                )
                .unwrap();
                s
            })
            .collect();
        std::thread::sleep(Duration::from_millis(200));
        let r = request(port, "POST", "/api/action", r#"{"action":"stop"}"#);
        assert!(r.starts_with("HTTP/1.1 200"), "{r}");
    }

    #[test]
    fn cut_upload_leaves_no_file() {
        let (port, dir, _, _) = server_with(Ok(()), "cut-upload");
        std::fs::write(dir.join("old.nc"), "G0 X120.5").unwrap();
        for path in ["new.nc", "old.nc&replace=1"] {
            let mut s = connect(port);
            write!(
                s,
                "PUT /api/files/upload?path={path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 100000\r\n\r\nG0 X12"
            )
            .unwrap();
            // The tab is closed mid-transfer. Over 1 KB, tiny_http streams the body instead of reading it first.
            s.shutdown(std::net::Shutdown::Write).unwrap();
            let mut out = String::new();
            let _ = s.read_to_string(&mut out);
            assert!(!out.starts_with("HTTP/1.1 200"), "{path}: {out}");
        }
        assert!(!dir.join("new.nc").exists());
        assert_eq!(std::fs::read_to_string(dir.join("old.nc")).unwrap(), "G0 X120.5");
    }

    #[test]
    fn upload_cannot_replace_a_file_loaded_meanwhile() {
        let (port, dir, _, shared) = server_with(Ok(()), "loaded-meanwhile");
        let job = dir.join("job.nc");
        std::fs::write(&job, "G0 X1").unwrap();
        let mut s = connect(port);
        write!(
            s,
            "PUT /api/files/upload?path=job.nc&replace=1 HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Length: 5\r\n\r\nG0"
        )
        .unwrap();
        std::thread::sleep(Duration::from_millis(200));
        // The screen loads the file while the body is still on its way (the snapshot is published later).
        shared.lock().unwrap().job_file = Some(job.clone());
        write!(s, " X9").unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        assert!(out.starts_with("HTTP/1.1 409"), "{out}");
        assert_eq!(std::fs::read_to_string(&job).unwrap(), "G0 X1");
    }

    #[test]
    fn post_without_json_type_is_refused() {
        let (port, _, seen, _) = server_with(Ok(()), "csrf");
        // What another site can send without a CORS preflight.
        let r = request_typed(
            port,
            "POST",
            "/api/action",
            "text/plain",
            r#"{"action":"spindle_on","cw":true}"#,
        );
        assert!(r.starts_with("HTTP/1.1 415"), "{r}");
        assert!(seen.recv_timeout(Duration::from_millis(200)).is_err());
    }

    #[test]
    fn action_refused_returns_409() {
        let r = request(
            server(Err("Machine déconnectée".into())),
            "POST",
            "/api/action",
            r#"{"action":"start_job","load":0}"#,
        );
        assert!(r.starts_with("HTTP/1.1 409"), "{r}");
        assert!(r.contains("\"error\":\"Machine déconnectée\""), "{r}");
    }

    #[test]
    fn action_accepted_returns_200() {
        let r = request(server(Ok(())), "POST", "/api/action", r#"{"action":"pause"}"#);
        assert!(r.starts_with("HTTP/1.1 200"), "{r}");
    }

    #[test]
    fn load_file_with_raw_path_is_refused() {
        let body = r#"{"action":"load_file","path":"/etc/passwd"}"#;
        let r = request(server(Ok(())), "POST", "/api/action", body);
        assert!(r.starts_with("HTTP/1.1 400"), "{r}");
    }

    #[test]
    fn bad_json_is_400() {
        let r = request(server(Ok(())), "POST", "/api/action", "{");
        assert!(r.starts_with("HTTP/1.1 400"), "{r}");
    }

    /// Raw request with its own `Host` header; returns the status line.
    fn status_for_host(port: u16, method: &str, path: &str, host: &str) -> String {
        let mut s = connect(port);
        let body = r#"{"action":"spindle_on","cw":true}"#;
        write!(
            s,
            "{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out.lines().next().unwrap_or_default().to_string()
    }

    #[test]
    fn only_ip_or_localhost_hosts_are_served() {
        let (port, _, seen, _) = server_with(Ok(()), "host");
        // DNS rebinding: an attacker's name made to point at the CB1.
        for (method, path) in [("POST", "/api/action"), ("GET", "/api/state"), ("GET", "/")] {
            let r = status_for_host(port, method, path, "evil.example:80");
            assert!(r.starts_with("HTTP/1.1 403"), "{method} {path}: {r}");
        }
        assert!(seen.recv_timeout(Duration::from_millis(200)).is_err());
        for host in [
            "192.168.1.50",
            "192.168.1.50:80",
            "localhost:8000",
            "LOCALHOST",
            "[::1]:8000",
        ] {
            let r = status_for_host(port, "GET", "/api/state", host);
            assert!(r.starts_with("HTTP/1.1 200"), "{host}: {r}");
        }
    }

    #[test]
    fn sse_sends_state_first() {
        let (_s, head) = open_sse(server(Ok(())));
        assert!(head.contains("text/event-stream"), "{head}");
        assert!(head.contains("event: state"), "{head}");
    }

    #[test]
    fn sse_limit_is_4() {
        let port = server(Ok(()));
        let _open: Vec<_> = (0..4).map(|_| open_sse(port)).collect();
        let r = request(port, "GET", "/api/events", "");
        assert!(r.starts_with("HTTP/1.1 503"), "{r}");
    }
}
