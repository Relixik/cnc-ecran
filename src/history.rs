//! Machining history: one line per finished or interrupted job in `historique.csv`
//! (`;`-separated, quoted when needed), newest last, capped at 1 000 lines.

use std::path::Path;

use serde::Serialize;

const FILE: &str = "historique.csv";
const KEEP: usize = 1000;

#[derive(Serialize, Clone, PartialEq, Debug)]
pub struct Record {
    /// Start time, seconds since the Unix epoch (the browser shows local time).
    pub start: u64,
    pub file: String,
    pub path: String,
    pub seconds: u64,
    /// `terminé`, `interrompu` or `arrêté`.
    pub result: String,
    pub reason: String,
    /// Last executed line, 1-based, for an unfinished job.
    pub line: Option<usize>,
}

fn quote(s: &str) -> String {
    if s.contains([';', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\"").replace(['\n', '\r'], " "))
    } else {
        s.to_string()
    }
}

fn split(line: &str) -> Vec<String> {
    let (mut out, mut cur, mut quoted) = (Vec::new(), String::new(), false);
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match (c, quoted) {
            ('"', true) if chars.peek() == Some(&'"') => {
                cur.push('"');
                chars.next();
            }
            ('"', _) => quoted = !quoted,
            (';', false) => out.push(std::mem::take(&mut cur)),
            (c, _) => cur.push(c),
        }
    }
    out.push(cur);
    out
}

fn to_line(r: &Record) -> String {
    let line = r.line.map(|l| l.to_string()).unwrap_or_default();
    let fields = [
        r.start.to_string(),
        quote(&r.file),
        quote(&r.path),
        r.seconds.to_string(),
    ];
    format!("{};{};{};{line}", fields.join(";"), quote(&r.result), quote(&r.reason))
}

fn from_line(l: &str) -> Option<Record> {
    let f = split(l);
    let [start, file, path, seconds, result, reason, line] = f.as_slice() else {
        return None;
    };
    Some(Record {
        start: start.parse().ok()?,
        file: file.clone(),
        path: path.clone(),
        seconds: seconds.parse().ok()?,
        result: result.clone(),
        reason: reason.clone(),
        line: line.parse().ok(),
    })
}

pub fn append(dir: &Path, r: &Record) -> std::io::Result<()> {
    let p = dir.join(FILE);
    let text = std::fs::read_to_string(&p).unwrap_or_default();
    let mut lines: Vec<&str> = text.lines().filter(|l| !l.is_empty()).collect();
    let new = to_line(r);
    lines.push(&new);
    let skip = lines.len().saturating_sub(KEEP);
    std::fs::create_dir_all(dir)?;
    std::fs::write(&p, lines[skip..].join("\n") + "\n")
}

/// Newest first.
pub fn read(dir: &Path) -> Vec<Record> {
    let text = std::fs::read_to_string(dir.join(FILE)).unwrap_or_default();
    text.lines().rev().filter_map(from_line).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("cnc-history-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn rec(n: u64) -> Record {
        Record {
            start: 1_700_000_000 + n,
            file: format!("f{n}.nc"),
            path: format!("/home/cnc/gcodes/f{n}.nc"),
            seconds: n,
            result: "terminé".into(),
            reason: String::new(),
            line: None,
        }
    }

    #[test]
    fn append_then_read_newest_first() {
        let d = dir("order");
        append(&d, &rec(1)).unwrap();
        let mut r2 = rec(2);
        r2.result = "interrompu".into();
        r2.reason = "liaison fermée".into();
        r2.line = Some(42);
        append(&d, &r2).unwrap();
        let all = read(&d);
        assert_eq!(all, vec![r2, rec(1)]);
    }

    #[test]
    fn keeps_last_1000() {
        let d = dir("cap");
        for n in 1..=1005 {
            append(&d, &rec(n)).unwrap();
        }
        let all = read(&d);
        assert_eq!(all.len(), 1000);
        assert_eq!(all.last().unwrap().file, "f6.nc");
        assert_eq!(all[0].file, "f1005.nc");
    }

    #[test]
    fn field_with_semicolon_roundtrips() {
        let d = dir("quote");
        let mut r = rec(1);
        r.file = "a;b \"c\".nc".into();
        r.reason = "Erreur 9 ; verrouillé".into();
        append(&d, &r).unwrap();
        assert_eq!(read(&d), vec![r]);
    }
}
