//! Datenmodell: Orte, Einträge, Einlesen, Sortieren, Suchen und Formatieren.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::shell;

#[derive(Clone, PartialEq, Eq, Default, Debug)]
pub enum Location {
    #[default]
    Home,
    Pc,
    Dir(PathBuf),
}

impl Location {
    pub fn dir(&self) -> Option<&Path> {
        match self {
            Location::Dir(p) => Some(p),
            _ => None,
        }
    }

    pub fn parent(&self) -> Option<Location> {
        match self {
            Location::Home => None,
            Location::Pc => Some(Location::Home),
            Location::Dir(p) => Some(p.parent().map_or(Location::Pc, |x| Location::Dir(x.into()))),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    /// Lokalisierter Name, falls er vom Dateinamen abweicht.
    pub display: Option<String>,
    pub is_dir: bool,
    pub hidden: bool,
    /// Nur in der Cloud vorhanden (OneDrive-Platzhalter).
    pub offline: bool,
    pub size: u64,
    pub modified: u64,
    pub created: u64,
    pub ext: String,
    pub kind: Arc<str>,
    sort_key: Vec<u16>,
}

impl Entry {
    pub fn from_meta(path: PathBuf, meta: &std::fs::Metadata) -> Self {
        const READONLY: u32 = 0x1;
        const HIDDEN: u32 = 0x2;
        const SYSTEM: u32 = 0x4;
        const DIRECTORY: u32 = 0x10;
        const RECALL: u32 = 0x40_0000 | 0x4_0000 | 0x1000;
        let attr = meta.file_attributes();
        let is_dir = attr & DIRECTORY != 0;
        let name = path
            .file_name()
            .map_or_else(|| path.to_string_lossy().into_owned(), |n| n.to_string_lossy().into_owned());
        let ext = if is_dir {
            String::new()
        } else {
            path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
        };
        // Ordner mit desktop.ini tragen eines dieser Attribute und können übersetzt sein.
        let display = (is_dir && attr & (READONLY | SYSTEM) != 0)
            .then(|| shell::display_name(&path))
            .flatten()
            .filter(|d| *d != name);
        Entry {
            kind: if is_dir { "Dateiordner".into() } else { kind_of(&ext) },
            sort_key: shell::wide(display.as_deref().unwrap_or(&name)),
            display,
            is_dir,
            hidden: attr & HIDDEN != 0,
            offline: attr & RECALL != 0,
            size: if is_dir { 0 } else { meta.file_size() },
            modified: meta.last_write_time(),
            created: meta.creation_time(),
            ext,
            name,
            path,
        }
    }

    pub fn from_path(path: &Path) -> Option<Self> {
        Some(Self::from_meta(path.to_path_buf(), &std::fs::metadata(path).ok()?))
    }

    /// Name, wie er in der Liste steht.
    pub fn label(&self, show_ext: bool) -> &str {
        if let Some(d) = &self.display {
            return d;
        }
        let always_hidden = matches!(self.ext.as_str(), "lnk" | "url");
        if !self.is_dir && !self.ext.is_empty() && (!show_ext || always_hidden) {
            let cut = self.name.len() - self.ext.len().min(self.name.len());
            if let Some(stem) = self.name.get(..cut.saturating_sub(1))
                && !stem.is_empty()
            {
                return stem;
            }
        }
        &self.name
    }

    /// Verknüpfungen und Programme haben ein eigenes Symbol statt eines pro Endung.
    pub fn has_own_icon(&self) -> bool {
        matches!(self.ext.as_str(), "exe" | "lnk" | "ico" | "url" | "scr" | "cur" | "msc" | "appref-ms")
    }
}

fn kind_of(ext: &str) -> Arc<str> {
    static CACHE: Mutex<Option<HashMap<String, Arc<str>>>> = Mutex::new(None);
    let mut guard = CACHE.lock().unwrap();
    let map = guard.get_or_insert_default();
    if let Some(k) = map.get(ext) {
        return k.clone();
    }
    let k: Arc<str> = shell::type_name(ext).into();
    map.insert(ext.to_owned(), k.clone());
    k
}

// ---------------------------------------------------------------- Sortieren

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SortBy {
    Name,
    Modified,
    Kind,
    Size,
}

impl SortBy {
    pub const ALL: [(SortBy, &'static str); 4] = [
        (SortBy::Name, "Name"),
        (SortBy::Modified, "Änderungsdatum"),
        (SortBy::Kind, "Typ"),
        (SortBy::Size, "Größe"),
    ];
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Sort {
    pub by: SortBy,
    pub desc: bool,
}

pub fn sort_entries(v: &mut [Entry], sort: Sort) {
    v.sort_by(|a, b| {
        b.is_dir.cmp(&a.is_dir).then_with(|| {
            let name = || shell::compare_natural(&a.sort_key, &b.sort_key);
            let primary = match sort.by {
                SortBy::Name => name(),
                SortBy::Modified => a.modified.cmp(&b.modified),
                SortBy::Kind => a.kind.to_lowercase().cmp(&b.kind.to_lowercase()),
                SortBy::Size => a.size.cmp(&b.size),
            };
            let primary = if sort.desc { primary.reverse() } else { primary };
            if primary == Ordering::Equal { name() } else { primary }
        })
    });
}

// ---------------------------------------------------------------- Einlesen

fn visible(attr: u32, show_hidden: bool) -> bool {
    let (hidden, system) = (attr & 2 != 0, attr & 4 != 0);
    // Geschützte Systemdateien bleiben immer unsichtbar, wie im Explorer.
    !(hidden && system) && (show_hidden || !hidden)
}

pub fn read_dir(dir: &Path, show_hidden: bool, sort: Sort) -> std::io::Result<Vec<Entry>> {
    let mut out: Vec<Entry> = std::fs::read_dir(dir)?
        .flatten()
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            visible(meta.file_attributes(), show_hidden).then(|| Entry::from_meta(e.path(), &meta))
        })
        .collect();
    sort_entries(&mut out, sort);
    Ok(out)
}

/// Unterordner für Seitenleiste und Adressleiste.
pub fn subfolders(dir: &Path, show_hidden: bool) -> Vec<(PathBuf, String)> {
    let sort = Sort { by: SortBy::Name, desc: false };
    let mut v: Vec<Entry> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            let attr = meta.file_attributes();
            (attr & 0x10 != 0 && visible(attr, show_hidden)).then(|| Entry::from_meta(e.path(), &meta))
        })
        .collect();
    sort_entries(&mut v, sort);
    v.into_iter().map(|e| (e.path.clone(), e.label(true).to_owned())).collect()
}

/// Platzhaltersuche mit `*` und `?`; ohne Platzhalter reicht ein Teiltreffer.
pub fn matches(name: &str, pattern: &str) -> bool {
    let (name, pattern) = (name.to_lowercase(), pattern.to_lowercase());
    if !pattern.contains(['*', '?']) {
        return name.contains(&pattern);
    }
    let (n, p): (Vec<char>, Vec<char>) = (name.chars().collect(), pattern.chars().collect());
    let (mut i, mut j, mut star) = (0, 0, None);
    while i < n.len() {
        if j < p.len() && p[j] == '*' {
            star = Some((i, j));
            j += 1;
        } else if j < p.len() && (p[j] == '?' || p[j] == n[i]) {
            i += 1;
            j += 1;
        } else if let Some((si, sj)) = star {
            i = si + 1;
            j = sj + 1;
            star = Some((i, sj));
        } else {
            return false;
        }
    }
    p[j..].iter().all(|&c| c == '*')
}

pub const SEARCH_LIMIT: usize = 20_000;

/// Durchsucht rekursiv und liefert Treffer häppchenweise.
pub fn search(roots: Vec<PathBuf>, pattern: &str, show_hidden: bool, cancel: &AtomicBool, mut emit: impl FnMut(Vec<Entry>)) {
    let mut stack = roots;
    let (mut batch, mut total) = (Vec::new(), 0);
    let mut last = Instant::now();
    while let Some(dir) = stack.pop() {
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            if cancel.load(AtomicOrdering::Relaxed) {
                return;
            }
            let Ok(meta) = e.metadata() else { continue };
            let attr = meta.file_attributes();
            if !visible(attr, show_hidden) {
                continue;
            }
            // Junctions und Symlinks nicht verfolgen, sonst drohen Endlosschleifen.
            if attr & 0x10 != 0 && !meta.file_type().is_symlink() {
                stack.push(e.path());
            }
            if matches(&e.file_name().to_string_lossy(), pattern) {
                batch.push(Entry::from_meta(e.path(), &meta));
                total += 1;
            }
            if total >= SEARCH_LIMIT {
                emit(batch);
                return;
            }
        }
        if !batch.is_empty() && last.elapsed() > Duration::from_millis(200) {
            emit(std::mem::take(&mut batch));
            last = Instant::now();
        }
    }
    emit(batch);
}

// ---------------------------------------------------------------- Formatieren

fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push('.');
        }
        out.push(c);
    }
    out
}

pub fn count(n: usize) -> String {
    if n == 1 { "1 Element".into() } else { format!("{} Elemente", thousands(n as u64)) }
}

/// Wie in der Detailspalte: immer in KB, aufgerundet.
pub fn size_kb(bytes: u64) -> String {
    format!("{} KB", thousands(bytes.div_ceil(1024)))
}

/// Drei signifikante Stellen mit passender Einheit, z. B. "3,45 MB".
pub fn size_short(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} Bytes");
    }
    let mut v = bytes as f64;
    let mut unit = 0;
    const UNITS: [&str; 6] = ["Bytes", "KB", "MB", "GB", "TB", "PB"];
    while v >= 1000.0 && unit < UNITS.len() - 1 {
        v /= 1024.0;
        unit += 1;
    }
    let digits = if v < 10.0 { 2 } else if v < 100.0 { 1 } else { 0 };
    // Windows schneidet ab, statt zu runden.
    let f = 10f64.powi(digits);
    format!("{:.*} {}", digits as usize, (v * f).floor() / f, UNITS[unit]).replace('.', ",")
}

pub fn size_long(bytes: u64) -> String {
    format!("{} ({} Bytes)", size_short(bytes), thousands(bytes))
}

pub fn date(filetime: u64) -> String {
    shell::local_time(filetime)
        .map(|[y, mo, d, h, mi]| format!("{d:02}.{mo:02}.{y} {h:02}:{mi:02}"))
        .unwrap_or_default()
}

/// Erster freier Name: "Neuer Ordner", "Neuer Ordner (2)", ...
pub fn unique_name(dir: &Path, stem: &str, ext: &str) -> String {
    let full = |n: u32| if n == 1 { format!("{stem}{ext}") } else { format!("{stem} ({n}){ext}") };
    (1..).map(full).find(|n| !dir.join(n).exists()).unwrap()
}

pub fn valid_name(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty() && name != "." && name != ".." && !name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|'])
}

/// Ersetzt %VARIABLEN%; Unbekanntes bleibt unverändert stehen.
pub fn expand_env(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('%') {
        out += &rest[..start];
        let after = &rest[start + 1..];
        let value = after.find('%').and_then(|end| Some((std::env::var(&after[..end]).ok()?, end)));
        if let Some((value, end)) = value {
            out += &value;
            rest = &after[end + 1..];
        } else {
            out.push('%');
            rest = after;
        }
    }
    out + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_expansion() {
        assert_eq!(expand_env("50% a"), "50% a");
        assert_eq!(expand_env("%gibtsnicht_x%\\a"), "%gibtsnicht_x%\\a");
        assert_eq!(expand_env("%WINDIR%\\a"), format!("{}\\a", std::env::var("WINDIR").unwrap()));
    }

    #[test]
    fn wildcard_matching() {
        assert!(matches("Bericht.PDF", "bericht"));
        assert!(matches("Bericht.PDF", "*.pdf"));
        assert!(matches("a1b.txt", "a?b*"));
        assert!(!matches("Bericht.pdf", "*.txt"));
        assert!(!matches("ab", "a?b"));
    }

    #[test]
    fn size_formatting() {
        assert_eq!(size_kb(0), "0 KB");
        assert_eq!(size_kb(1), "1 KB");
        assert_eq!(size_kb(1_264_640), "1.235 KB");
        assert_eq!(size_short(512), "512 Bytes");
        assert_eq!(size_short(1536), "1,50 KB");
        assert_eq!(size_short(1023 * 1024), "0,99 MB");
    }

    #[test]
    fn names() {
        assert!(valid_name("Neuer Ordner"));
        assert!(!valid_name("a:b"));
        assert!(!valid_name("  "));
        let dir = std::env::temp_dir().join(format!("rustexplorer-test-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Neuer Ordner")).unwrap();
        assert_eq!(unique_name(&dir, "Neuer Ordner", ""), "Neuer Ordner (2)");
        assert_eq!(unique_name(&dir, "Text", ".txt"), "Text.txt");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn natural_sort_folders_first() {
        let dir = std::env::temp_dir().join(format!("rustexplorer-sort-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("zz")).unwrap();
        for n in ["b10.txt", "b9.txt", "a.txt"] {
            std::fs::write(dir.join(n), "x").unwrap();
        }
        let v = read_dir(&dir, false, Sort { by: SortBy::Name, desc: false }).unwrap();
        let names: Vec<_> = v.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["zz", "a.txt", "b9.txt", "b10.txt"]);
        assert_eq!(v[1].label(false), "a");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
