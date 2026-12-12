//! G-code folders seen from the web: path validation and file operations.
//!
//! Two roots: `gcodes` (read-write) and `usb` (`/media`, read-only, Linux only). Every path coming
//! from a browser goes through `resolve`, which keeps it inside its root, symlinks included.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

pub const GCODE_EXT: &[&str] = &["nc", "gcode", "ngc", "tap", "gc", "cnc"];

/// G-code folders: `~/gcodes` then `/media` (USB keys) on the CB1, `gcodes/` on a PC.
pub fn gcode_dirs() -> Vec<PathBuf> {
    if let Ok(d) = std::env::var("CNC_GCODE_DIR") {
        return vec![PathBuf::from(d)];
    }
    #[cfg(target_os = "linux")]
    {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/home/cnc".into());
        vec![PathBuf::from(home).join("gcodes"), PathBuf::from("/media")]
    }
    #[cfg(not(target_os = "linux"))]
    vec![PathBuf::from("gcodes")]
}

pub fn is_gcode(p: &Path) -> bool {
    p.extension()
        .and_then(|x| x.to_str())
        .is_some_and(|x| GCODE_EXT.contains(&x.to_ascii_lowercase().as_str()))
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Root {
    Gcodes,
    Usb,
}

pub struct Roots {
    pub gcodes: PathBuf,
    pub usb: Option<PathBuf>,
}

impl Roots {
    pub fn from_env() -> Self {
        let mut dirs = gcode_dirs().into_iter();
        let gcodes = dirs.next().unwrap_or_else(|| PathBuf::from("gcodes"));
        let _ = std::fs::create_dir_all(&gcodes);
        Roots {
            gcodes,
            usb: dirs.next(),
        }
    }

    fn base(&self, root: Root) -> Result<PathBuf, String> {
        let dir = match root {
            Root::Gcodes => Some(&self.gcodes),
            Root::Usb => self.usb.as_ref(),
        };
        dir.and_then(|d| d.canonicalize().ok())
            .ok_or_else(|| "Dossier indisponible".to_string())
    }
}

#[derive(Serialize)]
pub struct Entry {
    pub name: String,
    pub dir: bool,
    pub size: u64,
    /// Seconds since the Unix epoch.
    pub modified: u64,
}

/// `rel` (`dir/file.nc`, `/`-separated) inside `root`, refusing anything that could leave it.
pub fn resolve(roots: &Roots, root: Root, rel: &str) -> Result<PathBuf, String> {
    let bad = || Err(format!("Chemin refusé : « {rel} »"));
    let parts: Vec<&str> = rel.split('/').collect();
    if parts
        .iter()
        .any(|p| p.is_empty() || *p == "." || *p == ".." || p.contains(['\\', ':', '\0']))
    {
        return bad();
    }
    let base = roots.base(root)?;
    let joined = parts.iter().fold(base.clone(), |p, c| p.join(c));
    let real = match joined.canonicalize() {
        Ok(p) => p,
        // Not created yet: its folder must exist and be inside the root.
        Err(_) => match (joined.parent().and_then(|p| p.canonicalize().ok()), joined.file_name()) {
            (Some(dir), Some(name)) => dir.join(name),
            _ => return Err("Dossier introuvable".into()),
        },
    };
    if real.starts_with(&base) && real != base {
        Ok(real)
    } else {
        bad()
    }
}

/// Real path of a listed folder, the root itself for an empty `rel`: the browser compares it with the loaded
/// program's path to badge the right file, not any file of the same name in another folder.
pub fn folder(roots: &Roots, root: Root, rel: &str) -> Result<PathBuf, String> {
    if rel.is_empty() {
        roots.base(root)
    } else {
        resolve(roots, root, rel)
    }
}

/// An existing file path from history, kept only if it lies inside one of the roots.
pub fn inside_roots(roots: &Roots, p: &Path) -> Option<PathBuf> {
    let real = p.canonicalize().ok()?;
    [Root::Gcodes, Root::Usb]
        .iter()
        .filter_map(|r| roots.base(*r).ok())
        .any(|b| real.starts_with(b))
        .then_some(real)
}

fn writable(root: Root) -> Result<(), String> {
    match root {
        Root::Gcodes => Ok(()),
        Root::Usb => Err("La clé USB est en lecture seule".into()),
    }
}

/// Refuses to touch the file being machined, or a folder that contains it.
fn not_busy(p: &Path, busy: Option<&Path>) -> Result<(), String> {
    match busy.and_then(|b| b.canonicalize().ok()) {
        Some(b) if b.starts_with(p) => Err("Fichier chargé sur l'écran : charge un autre programme d'abord".into()),
        _ => Ok(()),
    }
}

/// Reads a program to load. The caller holds the lock an upload commits under, so an upload cannot replace the
/// file between this read and the load being recorded. Drops a UTF-8 BOM (Windows editors write one): GRBL would
/// get its bytes, and the browser, which drops it, would count one cleaned line less than the screen. Decodes lossily
/// like the browser: an accent of another encoding in a comment never reaches GRBL, and outside one the replacement
/// character is refused as forbidden.
pub fn read_for_load(p: &Path) -> Result<String, String> {
    let bytes = std::fs::read(p).map_err(|e| format!("Lecture impossible : {e}"))?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    Ok(match text.strip_prefix('\u{feff}') {
        Some(rest) => rest.to_string(),
        None => text,
    })
}

/// Fingerprint of a program's content (64-bit FNV-1a): stable across versions of the software, unlike the standard
/// library's hasher. Saved with an interrupted job so a file regenerated under the same name gets no resume line.
pub fn text_hash(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

fn mtime(m: &std::fs::Metadata) -> u64 {
    m.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Sub-folders and G-code files of a folder.
pub fn list(roots: &Roots, root: Root, rel: &str) -> Result<Vec<Entry>, String> {
    let dir = folder(roots, root, rel)?;
    let rd = std::fs::read_dir(&dir).map_err(|e| format!("Lecture impossible : {e}"))?;
    let mut out = Vec::new();
    for e in rd.flatten() {
        let (p, Ok(m)) = (e.path(), e.metadata()) else { continue };
        let dir = m.is_dir();
        if !dir && !is_gcode(&p) {
            continue;
        }
        out.push(Entry {
            name: e.file_name().to_string_lossy().into_owned(),
            dir,
            size: if dir { 0 } else { m.len() },
            modified: mtime(&m),
        });
    }
    Ok(out)
}

pub fn mkdir(roots: &Roots, rel: &str) -> Result<(), String> {
    let p = resolve(roots, Root::Gcodes, rel)?;
    std::fs::create_dir(&p).map_err(|e| format!("Création impossible : {e}"))
}

pub fn rename(roots: &Roots, from: &str, to: &str, busy: Option<&Path>) -> Result<(), String> {
    let (src, dst) = (resolve(roots, Root::Gcodes, from)?, resolve(roots, Root::Gcodes, to)?);
    not_busy(&src, busy)?;
    if !src.is_dir() && !is_gcode(&dst) {
        return Err("Extension G-code attendue (.nc, .gcode, .ngc, .tap, .gc, .cnc)".into());
    }
    if dst.exists() {
        return Err("Ce nom existe déjà".into());
    }
    std::fs::rename(&src, &dst).map_err(|e| format!("Renommage impossible : {e}"))
}

/// Deletes a file, or a folder with its content.
pub fn delete(roots: &Roots, root: Root, rel: &str, busy: Option<&Path>) -> Result<(), String> {
    writable(root)?;
    let p = resolve(roots, root, rel)?;
    not_busy(&p, busy)?;
    let r = if p.is_dir() {
        std::fs::remove_dir_all(&p)
    } else {
        std::fs::remove_file(&p)
    };
    r.map_err(|e| format!("Suppression impossible : {e}"))
}

/// An upload received into `<dest>.<n>.part`, waiting for `commit`; dropped, it removes the `.part`, so a cut upload
/// never leaves a half file.
pub struct Part {
    tmp: PathBuf,
    dest: PathBuf,
}

impl Part {
    /// Renames the upload into place, unless `dest` is the loaded program (`busy`). Called under the lock the load
    /// takes, a load lands wholly before the check or after the rename.
    pub fn commit(self, busy: Option<&Path>) -> Result<(), String> {
        not_busy(&self.dest, busy)?;
        std::fs::rename(&self.tmp, &self.dest).map_err(|e| format!("Envoi impossible : {e}"))
    }
}

impl Drop for Part {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.tmp);
    }
}

/// Streams `body` to `rel.<n>.part`. Refused early if `rel` exists and `replace` is off, or is the loaded program.
pub fn receive(
    roots: &Roots,
    rel: &str,
    body: &mut dyn Read,
    replace: bool,
    busy: Option<&Path>,
) -> Result<Part, String> {
    let p = resolve(roots, Root::Gcodes, rel)?;
    if !is_gcode(&p) {
        return Err("Extension G-code attendue (.nc, .gcode, .ngc, .tap, .gc, .cnc)".into());
    }
    if p.exists() {
        if !replace {
            return Err("Le fichier existe déjà".into());
        }
        not_busy(&p, busy)?;
    }
    // One name per upload: two uploads of the same file run on their own threads.
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let mut tmp = p.clone().into_os_string();
    tmp.push(format!(
        ".{}.part",
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let part = Part {
        tmp: PathBuf::from(tmp),
        dest: p,
    };
    std::fs::File::create(&part.tmp)
        .and_then(|mut f| std::io::copy(body, &mut f))
        .map_err(|e| format!("Envoi impossible : {e}"))?;
    Ok(part)
}

/// `receive` then `commit`, for callers that do not race a load (USB copy, tests).
pub fn upload(roots: &Roots, rel: &str, body: &mut dyn Read, replace: bool, busy: Option<&Path>) -> Result<(), String> {
    receive(roots, rel, body, replace, busy)?.commit(busy)
}

/// Copies a file from the USB key into a `gcodes` folder (`""` = top level).
pub fn copy_usb(roots: &Roots, rel_usb: &str, rel_dir: &str) -> Result<(), String> {
    let src = resolve(roots, Root::Usb, rel_usb)?;
    let name = src
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let rel = if rel_dir.is_empty() {
        name
    } else {
        format!("{rel_dir}/{name}")
    };
    let mut f = std::fs::File::open(&src).map_err(|e| format!("Lecture impossible : {e}"))?;
    upload(roots, &rel, &mut f, false, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fresh `gcodes` root under the temp dir.
    fn roots(name: &str) -> Roots {
        let dir = std::env::temp_dir().join(format!("cnc-files-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Roots { gcodes: dir, usb: None }
    }

    /// No upload left half-written in `dir`.
    fn no_part(dir: &Path) -> bool {
        std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .all(|e| !e.file_name().to_string_lossy().ends_with(".part"))
    }

    #[test]
    fn resolve_rejects_escape() {
        let r = roots("escape");
        for bad in [
            "../x.nc",
            "a/../../x.nc",
            "/etc/passwd",
            "C:\\x.nc",
            "",
            "nom/",
            "./x.nc",
            "a\\..\\x.nc",
        ] {
            assert!(resolve(&r, Root::Gcodes, bad).is_err(), "{bad}");
        }
        assert!(resolve(&r, Root::Gcodes, "x.nc").is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn resolve_rejects_symlink_out() {
        let r = roots("symlink");
        std::os::unix::fs::symlink("/tmp", r.gcodes.join("l")).unwrap();
        assert!(resolve(&r, Root::Gcodes, "l/x.nc").is_err());
    }

    #[test]
    fn upload_then_list() {
        let r = roots("upload");
        mkdir(&r, "a").unwrap();
        upload(&r, "a/b.nc", &mut "G0 X1".as_bytes(), false, None).unwrap();
        let list = list(&r, Root::Gcodes, "a").unwrap();
        let e = list.iter().find(|e| e.name == "b.nc").unwrap();
        assert_eq!(e.size, 5);
        assert!(!e.dir);
        assert!(no_part(&r.gcodes.join("a")));
    }

    #[test]
    fn upload_refuses_existing_and_bad_ext() {
        let r = roots("exists");
        upload(&r, "b.nc", &mut "G0".as_bytes(), false, None).unwrap();
        assert!(upload(&r, "b.nc", &mut "G1".as_bytes(), false, None).is_err());
        upload(&r, "b.nc", &mut "G1 X2".as_bytes(), true, None).unwrap();
        assert_eq!(std::fs::read_to_string(r.gcodes.join("b.nc")).unwrap(), "G1 X2");
        assert!(upload(&r, "x.exe", &mut "MZ".as_bytes(), false, None).is_err());
    }

    #[test]
    fn busy_file_is_protected() {
        let r = roots("busy");
        upload(&r, "job.nc", &mut "G0".as_bytes(), false, None).unwrap();
        let busy = r.gcodes.join("job.nc");
        let e = delete(&r, Root::Gcodes, "job.nc", Some(&busy)).unwrap_err();
        assert_eq!(e, "Fichier chargé sur l'écran : charge un autre programme d'abord");
        assert!(rename(&r, "job.nc", "autre.nc", Some(&busy)).is_err());
        assert!(upload(&r, "job.nc", &mut "G1".as_bytes(), true, Some(&busy)).is_err());
        assert!(busy.exists());
    }

    #[test]
    fn orphan_part_does_not_block_loading() {
        let r = roots("orphan-part");
        let p = r.gcodes.join("job.nc");
        std::fs::write(&p, "G0 X1").unwrap();
        // Left by a restart during an upload: nothing lists it, so nobody could remove it.
        std::fs::write(r.gcodes.join("job.nc.part"), "G0").unwrap();
        assert_eq!(read_for_load(&p).unwrap(), "G0 X1");
    }

    #[test]
    fn loading_drops_the_utf8_bom() {
        let r = roots("bom");
        let p = r.gcodes.join("bom.nc");
        std::fs::write(&p, "\u{feff}G0 X1\nG1 X2").unwrap();
        // The browser's fetch().text() drops it too: both sides count the same cleaned lines, and GRBL
        // never receives its bytes.
        assert_eq!(read_for_load(&p).unwrap(), "G0 X1\nG1 X2");
    }

    /// A Windows-1252 accent in a comment never reaches GRBL: the file loads, as the browser shows it. Outside a
    /// comment, the replacement character is refused later by the forbidden-character check.
    #[test]
    fn loading_accepts_a_non_utf8_comment() {
        let r = roots("latin1");
        let p = r.gcodes.join("latin1.nc");
        std::fs::write(&p, b"(\xc9bauche)\nG0 X1").unwrap();
        let text = read_for_load(&p).unwrap();
        assert!(text.ends_with(")\nG0 X1"), "{text}");
        assert_eq!(crate::machine::grbl::forbidden_char_line(&text), None);
        std::fs::write(&p, b"G0 X1\xc9").unwrap();
        assert_eq!(
            crate::machine::grbl::forbidden_char_line(&read_for_load(&p).unwrap()),
            Some(1)
        );
    }

    #[test]
    fn received_upload_is_not_committed_over_the_loaded_file() {
        let r = roots("commit-busy");
        let p = r.gcodes.join("job.nc");
        std::fs::write(&p, "G0 X1").unwrap();
        let part = receive(&r, "job.nc", &mut "G0 X9".as_bytes(), true, None).unwrap();
        assert!(part.commit(Some(&p)).is_err());
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "G0 X1");
        assert!(no_part(&r.gcodes));
    }

    /// Each upload runs on its own thread: two of the same name must not share a temporary file.
    #[test]
    fn overlapping_uploads_of_one_name_stay_whole() {
        let r = roots("overlap");
        let a = receive(&r, "job.nc", &mut "G0 X1 (ancienne)".as_bytes(), true, None).unwrap();
        let b = receive(&r, "job.nc", &mut "G0 X2".as_bytes(), true, None).unwrap();
        a.commit(None).unwrap();
        assert_eq!(
            std::fs::read_to_string(r.gcodes.join("job.nc")).unwrap(),
            "G0 X1 (ancienne)"
        );
        b.commit(None).unwrap();
        assert_eq!(std::fs::read_to_string(r.gcodes.join("job.nc")).unwrap(), "G0 X2");
    }

    #[test]
    fn usb_is_read_only() {
        let mut r = roots("usb");
        let usb = r.gcodes.join("usb");
        std::fs::create_dir_all(&usb).unwrap();
        std::fs::write(usb.join("u.nc"), "G0").unwrap();
        r.usb = Some(usb.clone());
        assert!(delete(&r, Root::Usb, "u.nc", None).is_err());
        copy_usb(&r, "u.nc", "").unwrap();
        assert!(r.gcodes.join("u.nc").exists());
        assert!(usb.join("u.nc").exists());
    }

    #[test]
    fn inside_roots_accepts_only_root_files() {
        let r = roots("inside");
        std::fs::write(r.gcodes.join("a.nc"), "G0").unwrap();
        assert!(inside_roots(&r, &r.gcodes.join("a.nc")).is_some());
        assert!(inside_roots(&r, &r.gcodes.join("absent.nc")).is_none());
        let outside = std::env::temp_dir().join(format!("cnc-outside-{}.nc", std::process::id()));
        std::fs::write(&outside, "G0").unwrap();
        assert!(inside_roots(&r, &outside).is_none());
    }

    #[test]
    fn list_hides_non_gcode_files() {
        let r = roots("hide");
        std::fs::write(r.gcodes.join("notes.pdf"), "x").unwrap();
        std::fs::write(r.gcodes.join("ok.NC"), "G0").unwrap();
        mkdir(&r, "dossier").unwrap();
        let names: Vec<String> = list(&r, Root::Gcodes, "")
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert!(names.contains(&"ok.NC".to_string()));
        assert!(names.contains(&"dossier".to_string()));
        assert!(!names.contains(&"notes.pdf".to_string()));
    }
}
