//! Einstellungen in %APPDATA%\RustExplorer\settings.txt (einfaches key=value-Format).

use std::path::PathBuf;

use crate::model::{Sort, SortBy};
use crate::shell;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum View {
    ExtraLarge,
    Large,
    Medium,
    Small,
    List,
    Details,
    Tiles,
}

impl View {
    pub const ALL: [(View, &'static str, char); 7] = [
        (View::ExtraLarge, "Extra große Symbole", '\u{E739}'),
        (View::Large, "Große Symbole", '\u{E91B}'),
        (View::Medium, "Mittelgroße Symbole", '\u{ECA5}'),
        (View::Small, "Kleine Symbole", '\u{E80A}'),
        (View::List, "Liste", '\u{EA37}'),
        (View::Details, "Details", '\u{E8FD}'),
        (View::Tiles, "Kacheln", '\u{E8A9}'),
    ];
}

pub struct Config {
    pub view: View,
    pub sort: Sort,
    pub show_hidden: bool,
    pub show_ext: bool,
    pub details_pane: bool,
    /// Breiten von Name, Änderungsdatum, Typ, Größe, Ordnerpfad (nur Suche).
    pub cols: [f32; 5],
    pub pins: Vec<PathBuf>,
}

impl Config {
    fn file() -> Option<PathBuf> {
        Some(PathBuf::from(std::env::var_os("APPDATA")?).join("RustExplorer").join("settings.txt"))
    }

    pub fn load() -> Self {
        let mut c = Config {
            view: View::Details,
            sort: Sort { by: SortBy::Name, desc: false },
            show_hidden: false,
            show_ext: true,
            details_pane: false,
            cols: [340.0, 150.0, 180.0, 100.0, 300.0],
            pins: shell::user_folders().into_iter().map(|f| f.0).collect(),
        };
        let Some(text) = Self::file().and_then(|f| std::fs::read_to_string(f).ok()) else { return c };
        c.pins.clear();
        for (key, val) in text.lines().filter_map(|l| l.split_once('=')) {
            let index = val.parse::<usize>().ok();
            match key {
                "view" => c.view = index.and_then(|i| View::ALL.get(i)).map_or(c.view, |v| v.0),
                "sort" => c.sort.by = index.and_then(|i| SortBy::ALL.get(i)).map_or(c.sort.by, |v| v.0),
                "desc" => c.sort.desc = val == "1",
                "hidden" => c.show_hidden = val == "1",
                "ext" => c.show_ext = val == "1",
                "details" => c.details_pane = val == "1",
                "cols" => {
                    for (slot, w) in c.cols.iter_mut().zip(val.split(',').filter_map(|w| w.parse::<f32>().ok())) {
                        *slot = w.clamp(50.0, 2000.0);
                    }
                }
                "pin" => c.pins.push(val.into()),
                _ => {}
            }
        }
        c
    }

    pub fn save(&self) {
        let Some(file) = Self::file() else { return };
        let view = View::ALL.iter().position(|v| v.0 == self.view).unwrap_or(0);
        let sort = SortBy::ALL.iter().position(|v| v.0 == self.sort.by).unwrap_or(0);
        let cols: Vec<String> = self.cols.iter().map(|w| format!("{w:.0}")).collect();
        let mut s = format!(
            "view={view}\nsort={sort}\ndesc={}\nhidden={}\next={}\ndetails={}\ncols={}\n",
            self.sort.desc as u8,
            self.show_hidden as u8,
            self.show_ext as u8,
            self.details_pane as u8,
            cols.join(",")
        );
        for p in &self.pins {
            s += &format!("pin={}\n", p.display());
        }
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(file, s);
    }
}
