//! Machining history: one line per finished or interrupted job in `historique.csv`
//! (`;`-separated, quoted when needed), newest last, capped at 1 000 lines.

use std::path::Path;

use serde::Serialize;

const FILE: &str = "historique.csv";
const KEEP: usize = 1000;
/// Last field of a line whose `line` counts the file's lines, comments included.
const FILE_NUMBERED: &str = "f";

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
    /// Last executed line of the file, 1-based, for an unfinished job.
    pub line: Option<usize>,
    /// `files::text_hash` of the program: its `line` is offered again only in the same content. Dropped when read
    /// from a line written by 0.1.2 or older, whose `line` skipped comments and blank lines and would shift a resume.
    #[serde(skip)]
    pub hash: Option<u64>,
}

impl Record {
    /// Line to offer for a resume in a program of fingerprint `hash`, 1-based.
    pub fn resume_line(&self, hash: u64) -> Option<usize> {
        self.line
            .filter(|_| self.result != "terminé" && self.hash == Some(hash))
    }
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
    let hash = r.hash.map(|h| h.to_string()).unwrap_or_default();
    format!(
        "{};{};{};{line};{hash};{FILE_NUMBERED}",
        fields.join(";"),
        quote(&r.result),
        quote(&r.reason)
    )
}

fn from_line(l: &str) -> Option<Record> {
    let f = split(l);
    let (start, file, path, seconds, result, reason, line, hash) = match f.as_slice() {
        [s, f, p, sec, r, why, l] => (s, f, p, sec, r, why, l, None),
        [s, f, p, sec, r, why, l, _] => (s, f, p, sec, r, why, l, None),
        [s, f, p, sec, r, why, l, h, n] if n == FILE_NUMBERED => (s, f, p, sec, r, why, l, h.parse().ok()),
        _ => return None,
    };
    Some(Record {
        start: start.parse().ok()?,
        file: file.clone(),
        path: path.clone(),
        seconds: seconds.parse().ok()?,
        result: result.clone(),
        reason: reason.clone(),
        line: line.parse().ok(),
        hash,
    })
}

/// The file's text, empty if it does not exist yet. A damaged byte (a write cut by a power loss) costs one line,
/// not the whole history.
fn load(p: &Path) -> std::io::Result<String> {
    match std::fs::read(p) {
        Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e),
    }
}

/// Rewrites the file through a temporary one: a power cut leaves the old history or the new one, never a
/// truncated file. A file that cannot be read is left alone.
pub fn append(dir: &Path, r: &Record) -> std::io::Result<()> {
    let p = dir.join(FILE);
    let text = load(&p)?;
    let mut lines: Vec<&str> = text.lines().filter(|l| !l.is_empty()).collect();
    let new = to_line(r);
    lines.push(&new);
    let skip = lines.len().saturating_sub(KEEP);
    std::fs::create_dir_all(dir)?;
    crate::settings::write_atomic(&p, &(lines[skip..].join("\n") + "\n"))
}

/// Newest first.
pub fn read(dir: &Path) -> std::io::Result<Vec<Record>> {
    Ok(load(&dir.join(FILE))?.lines().rev().filter_map(from_line).collect())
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
            hash: None,
        }
    }

    /// A program regenerated under the same name gets no resume line; lines from older versions have no hash and
    /// get none either.
    #[test]
    fn the_resume_line_needs_the_same_content() {
        let d = dir("hash");
        let mut r = rec(1);
        r.result = "interrompu".into();
        r.line = Some(121);
        r.hash = Some(7);
        append(&d, &r).unwrap();
        let back = &read(&d).unwrap()[0];
        assert_eq!(back, &r);
        assert_eq!(back.resume_line(7), Some(121));
        assert_eq!(back.resume_line(8), None);
        std::fs::write(
            d.join(FILE),
            "1700000001;f1.nc;/home/cnc/gcodes/f1.nc;1;interrompu;liaison fermée;121\n",
        )
        .unwrap();
        let old = &read(&d).unwrap()[0];
        assert_eq!((old.line, old.hash), (Some(121), None));
        assert_eq!(old.resume_line(7), None);
    }

    /// Up to 0.1.2 the line skipped comments and blank lines: offered again, it would resume elsewhere in the file.
    /// It is still shown.
    #[test]
    fn a_line_counted_without_comments_is_not_offered() {
        let d = dir("numbering");
        std::fs::write(
            d.join(FILE),
            "1700000001;f1.nc;/home/cnc/gcodes/f1.nc;1;interrompu;liaison fermée;121;7\n",
        )
        .unwrap();
        let old = &read(&d).unwrap()[0];
        assert_eq!((old.line, old.resume_line(7)), (Some(121), None));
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
        let all = read(&d).unwrap();
        assert_eq!(all, vec![r2, rec(1)]);
    }

    /// A byte cut by a power loss used to read as an empty file, and the next job rewrote the history with its
    /// own line only.
    #[test]
    fn a_damaged_byte_does_not_erase_the_history() {
        let d = dir("damaged");
        append(&d, &rec(1)).unwrap();
        let mut bytes = std::fs::read(d.join(FILE)).unwrap();
        bytes.extend_from_slice(b"1700000002;f2.nc;/g/f2.nc;2;interrompu;coupure \xc3;\n");
        std::fs::write(d.join(FILE), bytes).unwrap();
        append(&d, &rec(3)).unwrap();
        let all = read(&d).unwrap();
        assert_eq!(all.len(), 3, "{all:?}");
        assert_eq!((all[0].file.as_str(), all[2].file.as_str()), ("f3.nc", "f1.nc"));
        assert!(!d.join(format!("{FILE}.tmp")).exists());
    }

    #[test]
    fn keeps_last_1000() {
        let d = dir("cap");
        for n in 1..=1005 {
            append(&d, &rec(n)).unwrap();
        }
        let all = read(&d).unwrap();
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
        assert_eq!(read(&d).unwrap(), vec![r]);
    }
}
