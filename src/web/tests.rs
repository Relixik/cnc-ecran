use super::*;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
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
    server_slow(reply, name, Duration::ZERO)
}

/// Same, the fake UI thread taking `delay` to answer (a big file being loaded).
fn server_slow(
    reply: Result<(), String>,
    name: &str,
    delay: Duration,
) -> (u16, PathBuf, mpsc::Receiver<Action>, SharedRef) {
    let dir = std::env::temp_dir().join(format!("cnc-web-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (tx, rx) = mpsc::channel::<WebReq>();
    let (seen_tx, seen) = mpsc::channel();
    std::thread::spawn(move || {
        for r in rx {
            let _ = seen_tx.send(r.action);
            std::thread::sleep(delay);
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
        hash: Some(crate::job::files::text_hash("G0 X1")),
    };
    crate::job::history::append(&dir.join("config"), &rec(1, std::env::temp_dir().join("ailleurs.nc"))).unwrap();
    crate::job::history::append(&dir.join("config"), &rec(2, dir.join("h.nc"))).unwrap();
    let r = request(port, "GET", "/api/history", "");
    assert!(r.contains("\"result\":\"interrompu\""), "{r}");
    let r = request(port, "POST", "/api/history/reload", r#"{"start":2}"#);
    assert!(r.starts_with("HTTP/1.1 200"), "{r}");
    // The page resumes against this program, not whatever is loaded when the line is typed.
    assert!(r.contains("\"load\":7"), "{r}");
    assert!(r.contains("\"resume_line\":3"), "{r}");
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
    // Regenerated under the same name: the recorded line points into another program.
    std::fs::write(dir.join("h.nc"), "G0 X2").unwrap();
    let r = request(port, "POST", "/api/history/reload", r#"{"start":2}"#);
    assert!(r.contains("\"resume_line\":null"), "{r}");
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

/// French names keep their accents in the downloaded file, through `filename*`.
#[test]
fn download_name_keeps_accents() {
    let d = content_disposition(std::path::Path::new("pièce 2.nc"));
    assert_eq!(
        d,
        "attachment; filename=\"pi_ce 2.nc\"; filename*=UTF-8''pi%C3%A8ce%202.nc"
    );
    let evil = content_disposition(std::path::Path::new("a\r\nX: \"y\".nc"));
    assert!(evil.is_ascii() && !evil.contains(['\r', '\n']), "{evil}");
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
    // The page badges a file by its whole real path: folder + name, as the loaded program's path is published.
    let real = serde_json::to_string(&dir.canonicalize().unwrap()).unwrap();
    assert!(r.contains(&format!("\"dir\":{real}")), "{r}");
    let r = request(port, "GET", "/api/files/download?root=gcodes&path=..%2F..%2Fx.nc", "");
    assert!(r.starts_with("HTTP/1.1 400"), "{r}");
    let r = request(port, "POST", "/api/files/load", r#"{"root":"gcodes","path":"a.nc"}"#);
    assert!(r.starts_with("HTTP/1.1 200"), "{r}");
    let Ok(Action::LoadFile { path }) = seen.recv_timeout(Duration::from_secs(1)) else {
        panic!("no load")
    };
    assert_eq!(path, dir.join("a.nc").canonicalize().unwrap());
}

/// The web opens the USB tab where the screen does: past the folders that each hold a single folder.
#[test]
fn usb_listing_names_the_start_folder() {
    let dir = std::env::temp_dir().join(format!("cnc-web-usb-start-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("media/cnc/CLE")).unwrap();
    std::fs::create_dir_all(dir.join("gcodes")).unwrap();
    std::fs::write(dir.join("media/cnc/CLE/a.nc"), "G0 X1").unwrap();
    let (tx, _rx) = mpsc::channel::<WebReq>();
    let roots = Roots {
        gcodes: dir.join("gcodes"),
        usb: Some(dir.join("media")),
    };
    let port = start("127.0.0.1:0", SharedRef::default(), tx, roots, dir.join("config")).unwrap();
    let r = request(port, "GET", "/api/files?root=usb&path=", "");
    assert!(r.contains("\"start\":\"cnc/CLE\""), "{r}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn folders_are_created_listed_and_filled() {
    let (port, dir, _seen, _) = server_with(Ok(()), "folders");
    let mkdir = |body: &str| request(port, "POST", "/api/files/mkdir", body);
    assert!(mkdir(r#"{"path":"","name":"a"}"#).starts_with("HTTP/1.1 200"));
    assert!(mkdir(r#"{"path":"a","name":"b"}"#).starts_with("HTTP/1.1 200"));
    let r = mkdir(r#"{"path":"","name":"a"}"#);
    assert!(r.starts_with("HTTP/1.1 409") && r.contains("existe déjà"), "{r}");
    assert!(mkdir(r#"{"path":"..","name":"x"}"#).starts_with("HTTP/1.1 409"));
    let r = request(port, "GET", "/api/files/folders", "");
    assert!(r.contains(r#""folders":["a","a/b"]"#), "{r}");
    request(port, "PUT", "/api/files/upload?path=x.nc", "G0 X1");
    let r = request(port, "POST", "/api/files/rename", r#"{"from":"x.nc","to":"a/b/x.nc"}"#);
    assert!(r.starts_with("HTTP/1.1 200"), "{r}");
    assert!(dir.join("a/b/x.nc").is_file());
}

/// Loading a big file takes the UI thread seconds (1.5 million lines: 2.2 s on a PC, more on the CB1): the page must
/// get the result, not a timeout, or « Recharger et reprendre » loses its resume line.
#[test]
fn a_slow_load_is_awaited() {
    let (port, _dir, _seen, _) = server_slow(Ok(()), "slow-load", UI_TIMEOUT + Duration::from_millis(500));
    request(port, "PUT", "/api/files/upload?path=a.nc", "G0 X1");
    let body = r#"{"root":"gcodes","path":"a.nc"}"#;
    let mut s = connect(port);
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    write!(
        s,
        "POST /api/files/load HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut r = String::new();
    let _ = s.read_to_string(&mut r);
    assert!(r.starts_with("HTTP/1.1 200"), "{r}");
}

/// « Recharger » and the surfacing program load a file on the screen too, and a start or a resume goes through the
/// whole program: same wait as a load from the list.
#[test]
fn actions_that_load_a_file_are_awaited() {
    let bodies = [
        r#"{"action":"reload_resume"}"#,
        r#"{"action":"surfacing"}"#,
        r#"{"action":"start_job","load":0}"#,
        r#"{"action":"resume_at","load":0,"file_line":5}"#,
    ];
    for (i, action) in bodies.into_iter().enumerate() {
        let (port, _dir, _seen, _) = server_slow(
            Ok(()),
            &format!("slow-action-{i}"),
            UI_TIMEOUT + Duration::from_millis(500),
        );
        let body = action;
        let mut s = connect(port);
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        write!(
            s,
            "POST /api/action HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut r = String::new();
        let _ = s.read_to_string(&mut r);
        assert!(r.starts_with("HTTP/1.1 200"), "{action}: {r}");
    }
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

/// Only actions stay on the workers: a USB copy or a history reload lasts as long as the file, and a request whose
/// body crawls in holds its thread just the same.
#[test]
fn other_requests_do_not_hold_up_actions() {
    let port = server(Ok(()));
    let _stuck: Vec<TcpStream> = (0..HTTP_THREADS + 1)
        .map(|_| {
            let mut s = connect(port);
            write!(
                s,
                "POST /api/files/copy HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: 100000\r\n\r\n{{"
            )
            .unwrap();
            s
        })
        .collect();
    std::thread::sleep(Duration::from_millis(200));
    let r = request(port, "POST", "/api/action", r#"{"action":"stop"}"#);
    assert!(r.starts_with("HTTP/1.1 200"), "{r}");
}

/// A phone that leaves the Wi-Fi while the page loads stops reading: a font, bigger than the TCP buffers, blocks
/// its writer until TCP gives up, some 15 minutes later.
#[test]
fn unread_pages_do_not_hold_up_actions() {
    let port = server(Ok(()));
    let font = FONTS[0].0;
    let _stuck: Vec<TcpStream> = (0..HTTP_THREADS + 1)
        .map(|_| {
            let mut s = connect(port);
            // Pipelined: more than the loopback buffers hold, as a dead peer's window would.
            for _ in 0..100 {
                write!(s, "GET {font} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").unwrap();
            }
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

/// A `:` line is a comment the page never sees: only a named event lets it notice a stream gone silent.
#[test]
fn a_quiet_stream_pings_with_an_event() {
    let calls = AtomicUsize::new(0);
    let alive = || calls.fetch_add(1, Ordering::Relaxed) < 2;
    let mut out = Vec::new();
    stream_events(&mut out, &SharedRef::default(), &alive, Duration::ZERO).unwrap();
    let out = String::from_utf8(out).unwrap();
    assert!(out.contains("event: ping\ndata: {}\n\n"), "{out}");
}

#[test]
fn a_fifth_browser_gets_the_stream_and_the_oldest_is_closed() {
    let port = server(Ok(()));
    let mut open: Vec<_> = (0..SSE_MAX).map(|_| open_sse(port)).collect();
    let (_fifth, head) = open_sse(port);
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    let (oldest, _) = &mut open[0];
    let rest = read_until(oldest, "event: evicted");
    assert!(rest.contains("event: evicted"), "{rest}");
}

/// Four phones gone out of Wi-Fi range keep their sockets for about 15 minutes: a fifth browser takes the oldest
/// place instead of being refused, and the evicted stream sees it is no longer live.
#[test]
fn a_new_browser_evicts_the_oldest_stream() {
    let mut s = SseSlots::default();
    let ids: Vec<u64> = (0..SSE_MAX)
        .map(|i| s.open(&format!("p{i}"), &format!("i{i}")).unwrap())
        .collect();
    let fifth = s.open("p5", "i5").unwrap();
    assert!(!s.is_live(ids[0]));
    assert!(s.is_live(fifth));
    assert_eq!(s.live.len(), SSE_MAX);
    s.close(ids[0]);
    assert_eq!((s.live.len(), s.threads), (SSE_MAX, SSE_MAX));
    while s.threads < SSE_THREADS_MAX {
        s.open("", "").unwrap();
    }
    assert_eq!(s.open("", ""), None, "blocked threads are capped");
}

/// A reloaded page's old stream stays live until a write fails, up to 10 s: the page takes its own place back
/// instead of evicting another browser's.
#[test]
fn a_reloaded_page_takes_its_own_place_back() {
    let mut s = SseSlots::default();
    let ids: Vec<u64> = (0..SSE_MAX)
        .map(|i| s.open(&format!("p{i}"), &format!("i{i}")).unwrap())
        .collect();
    let again = s.open("p3", "reloaded").unwrap();
    assert!(!s.is_live(ids[3]));
    assert!(ids[..3].iter().all(|&id| s.is_live(id)), "another browser evicted");
    assert!(s.is_live(again));
    // A duplicated tab copies `sessionStorage`, so its id: while places are free, both stay live.
    let mut d = SseSlots::default();
    let first = d.open("dup", "a").unwrap();
    let second = d.open("dup", "b").unwrap();
    assert!(d.is_live(first) && d.is_live(second));
    // A page reconnecting by itself (EventSource after a Wi-Fi drop) sends the same instance: its dead stream goes
    // at once, even with free places, or a few drops would make it evict another browser.
    let mut r = SseSlots::default();
    let dropped = r.open("phone", "x").unwrap();
    let back = r.open("phone", "x").unwrap();
    assert!(!r.is_live(dropped) && r.is_live(back));
    // Pages without an id (an old page still open) keep the oldest-first rule.
    s.open("", "").unwrap();
    assert!(!s.is_live(ids[0]));
}
