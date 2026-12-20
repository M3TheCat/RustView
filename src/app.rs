//! Zustand der Anwendung und alle Aktionen. Gezeichnet wird in `chrome` und `files`.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Context, Event, Key, Modifiers, PointerButton, Pos2, Rect, TextureHandle, TextureOptions, ViewportCommand,
};
use notify::Watcher;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::HWND;

use crate::config::{Config, View};
use crate::icons::IconCache;
use crate::model::{self, Entry, Location, Sort, SortBy};
use crate::shell::{self, Drive, FileOp, ShellThread};
use crate::theme;

#[derive(Default)]
pub struct Tab {
    pub id: u64,
    pub loc: Location,
    pub back: Vec<Location>,
    pub forward: Vec<Location>,
    pub entries: Vec<Entry>,
    pub sel: BTreeSet<usize>,
    pub focus: Option<usize>,
    pub anchor: Option<usize>,
    pub loading: bool,
    pub error: Option<String>,
    pub search: String,
    pub searching: Option<Arc<AtomicBool>>,
    pub scroll_to: Option<usize>,
    pub reset_scroll: bool,
    generation: u64,
    pending_select: Option<PendingSelect>,
}

/// Was nach dem nächsten Einlesen markiert werden soll.
#[derive(Clone, Default)]
pub struct PendingSelect {
    paths: HashSet<PathBuf>,
    /// Alles markieren, was vorher nicht da war (z. B. "Datei - Kopie").
    not_in: Option<HashSet<PathBuf>>,
    rename: bool,
}

impl Tab {
    pub fn is_search(&self) -> bool {
        !self.search.trim().is_empty()
    }

    pub fn selected(&self) -> Vec<PathBuf> {
        self.sel.iter().filter_map(|&i| self.entries.get(i)).map(|e| e.path.clone()).collect()
    }

    pub fn select_only(&mut self, i: usize) {
        self.sel = [i].into();
        self.focus = Some(i);
        self.anchor = Some(i);
    }

    pub fn select_range(&mut self, to: usize, add: bool) {
        let from = self.anchor.unwrap_or(0);
        if !add {
            self.sel.clear();
        }
        self.sel.extend(from.min(to)..=from.max(to));
        self.focus = Some(to);
    }

    /// Tauscht die Einträge aus und behält Auswahl und Fokus anhand der Pfade.
    fn replace_entries(&mut self, new: Vec<Entry>) {
        let sel: HashSet<PathBuf> = self.selected().into_iter().collect();
        let path = |i: Option<usize>| i.and_then(|i| self.entries.get(i)).map(|e| e.path.clone());
        let (focus, anchor) = (path(self.focus), path(self.anchor));
        self.entries = new;
        (self.focus, self.anchor) = (None, None);
        self.sel.clear();
        if sel.is_empty() && focus.is_none() && anchor.is_none() {
            return;
        }
        for (i, e) in self.entries.iter().enumerate() {
            if sel.contains(&e.path) {
                self.sel.insert(i);
            }
            if Some(&e.path) == focus.as_ref() {
                self.focus = Some(i);
            }
            if Some(&e.path) == anchor.as_ref() {
                self.anchor = Some(i);
            }
        }
    }

    fn cancel_search(&mut self) {
        if let Some(c) = self.searching.take() {
            c.store(true, Ordering::Relaxed);
        }
    }
}

pub struct Rename {
    pub path: PathBuf,
    pub text: String,
    pub started: bool,
    /// Weitere markierte Elemente, die "Name (1)", "Name (2)", ... erhalten.
    pub others: Vec<PathBuf>,
}

pub struct Drag {
    pub paths: Vec<PathBuf>,
}

pub struct TreeNode {
    pub open: bool,
    pub children: Option<Vec<(PathBuf, String)>>,
}

pub enum Action {
    Go(Location),
    GoNewTab(Location),
    Back,
    Forward,
    Up,
    Refresh,
    Open(Vec<PathBuf>),
    OpenWith(PathBuf),
    Copy,
    Cut,
    Paste(Option<PathBuf>),
    StartRename,
    Rename(Vec<(PathBuf, String)>),
    Delete,
    AskDeletePermanently,
    DeletePermanently(Vec<PathBuf>),
    NewFolder,
    NewTextFile,
    SelectAll,
    SelectNone,
    InvertSelection,
    CopyPath(Vec<PathBuf>),
    Properties(Vec<PathBuf>),
    Terminal(PathBuf),
    NativeMenu(Vec<PathBuf>),
    Pin(PathBuf),
    Unpin(PathBuf),
    NewTab,
    CloseTab(usize),
    SelectTab(usize),
    SortBy(SortBy),
    SortDesc(bool),
    SetView(View),
    ToggleHidden,
    ToggleExt,
    ToggleDetailsPane,
    NewWindow,
    Search,
    EditAddress,
    SubmitAddress(String),
    Drop { paths: Vec<PathBuf>, dest: PathBuf, copy: bool },
}

enum Msg {
    Listing { tab: u64, generation: u64, result: std::io::Result<Vec<Entry>> },
    Hits { tab: u64, generation: u64, hits: Vec<Entry>, done: bool },
    Drives(Vec<Drive>),
    Recent(Vec<Entry>),
    Tree(PathBuf, Vec<(PathBuf, String)>),
    OpDone { result: Result<bool, String>, select: PendingSelect, dirs: Vec<PathBuf>, clear_cut: bool },
    Changed,
}

pub struct Textures {
    pub logo: TextureHandle,
    pub folder: TextureHandle,
    pub drive: TextureHandle,
}

pub struct App {
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub cfg: Config,
    pub icons: IconCache,
    pub tex: Textures,
    pub drives: Vec<Drive>,
    pub recent: Vec<Entry>,
    pub user_folders: Vec<(PathBuf, &'static str, char)>,
    pub tree: HashMap<PathBuf, TreeNode>,
    pub actions: Vec<Action>,
    pub rename: Option<Rename>,
    pub address: Option<String>,
    pub address_focus: bool,
    pub search_focus: bool,
    pub search_changed: Option<f64>,
    pub confirm_delete: Option<Vec<PathBuf>>,
    pub drag: Option<Drag>,
    /// Ablageziele dieses Bildes, später eingetragene haben Vorrang.
    pub drop_targets: Vec<(Rect, PathBuf)>,
    pub drop_hover: Option<PathBuf>,
    /// Markierte Kachel auf "Start" und "Dieser PC".
    pub tile_sel: Option<PathBuf>,
    /// Auswahlrahmen: Startpunkt im Inhalt und Auswahl davor.
    pub band: Option<(Pos2, BTreeSet<usize>)>,
    pub toast: Option<(String, f64)>,
    pub ops_running: usize,
    pub can_paste: bool,
    /// Raster für die Pfeiltasten: Elemente quer, Elemente pro Seite, spaltenweise gefüllt.
    pub grid: (usize, usize, bool),
    cut: HashSet<PathBuf>,
    cut_sequence: u32,
    names: HashMap<PathBuf, String>,
    shell: ShellThread,
    hwnd: HWND,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    ctx: Context,
    next_id: u64,
    watcher: Option<notify::RecommendedWatcher>,
    dirty: Option<Instant>,
    typed: (String, f64),
    release_pointer: bool,
    /// Im letzten Bild hatte ein Textfeld den Fokus. egui nimmt ihn bei Esc schon vorab weg,
    /// die Taste gehört dann trotzdem noch dem Textfeld.
    typing: bool,
    closing: bool,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let ctx = cc.egui_ctx.clone();
        theme::install(&ctx);
        let hwnd = match cc.window_handle().map(|h| h.as_raw()) {
            Ok(RawWindowHandle::Win32(h)) => HWND(h.hwnd.get() as *mut _),
            _ => HWND::default(),
        };
        let [r, g, b, _] = theme::CONTENT.to_array();
        shell::set_window_background(hwnd, [r, g, b]);
        let texture = |name: &str, bytes: &[u8]| {
            let img = image::load_from_memory(bytes).expect("eingebettetes Bild").into_rgba8();
            let size = [img.width() as usize, img.height() as usize];
            let options = TextureOptions::LINEAR.with_mipmap_mode(Some(egui::TextureFilter::Linear));
            ctx.load_texture(name, egui::ColorImage::from_rgba_unmultiplied(size, &img), options)
        };
        let (tx, rx) = channel();
        let mut app = App {
            tabs: vec![],
            active: 0,
            cfg: Config::load(),
            icons: IconCache::new(&ctx),
            tex: Textures {
                logo: texture("logo", include_bytes!("../assets/logo.png")),
                folder: texture("folder", include_bytes!("../assets/folder.png")),
                drive: texture("drive", include_bytes!("../assets/drive.png")),
            },
            drives: vec![],
            recent: vec![],
            user_folders: shell::user_folders(),
            tree: HashMap::new(),
            actions: vec![],
            rename: None,
            address: None,
            address_focus: false,
            search_focus: false,
            search_changed: None,
            confirm_delete: None,
            drag: None,
            drop_targets: vec![],
            drop_hover: None,
            tile_sel: None,
            band: None,
            toast: None,
            ops_running: 0,
            can_paste: false,
            grid: (1, 1, false),
            cut: HashSet::new(),
            cut_sequence: 0,
            names: HashMap::new(),
            shell: ShellThread::start(),
            hwnd,
            tx,
            rx,
            ctx: ctx.clone(),
            next_id: 1,
            watcher: None,
            dirty: None,
            typed: (String::new(), 0.0),
            release_pointer: false,
            typing: false,
            closing: false,
        };
        // Neu angeschlossene Laufwerke bemerken.
        let (tx, c) = (app.tx.clone(), ctx);
        std::thread::spawn(move || {
            shell::init_com();
            let mut last = 0;
            loop {
                let mask = shell::drive_mask();
                if mask != last {
                    last = mask;
                    if tx.send(Msg::Drives(shell::drives())).is_err() {
                        return;
                    }
                    c.request_repaint();
                }
                std::thread::sleep(Duration::from_secs(2));
            }
        });
        let start = std::env::args_os().nth(1).map(PathBuf::from).filter(|p| p.is_dir());
        app.open_tab(start.map_or(Location::Home, Location::Dir));
        app
    }

    pub fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }

    pub fn tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }

    pub fn act(&mut self, a: Action) {
        self.actions.push(a);
    }

    pub fn is_cut(&self, p: &Path) -> bool {
        !self.cut.is_empty() && self.cut.contains(p)
    }

    pub fn toast(&mut self, text: impl Into<String>) {
        let now = self.ctx.input(|i| i.time);
        self.toast = Some((text.into(), now + 5.0));
    }

    /// Anzeigename eines Ordners, zwischengespeichert.
    pub fn name_of(&mut self, p: &Path) -> String {
        if let Some(d) = self.drives.iter().find(|d| d.root == p) {
            return d.name.clone();
        }
        if let Some(n) = self.names.get(p) {
            return n.clone();
        }
        let file_name =
            || p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned());
        let network = p.as_os_str().to_string_lossy().starts_with("\\\\");
        let name = if network || p.parent().is_none() {
            file_name()
        } else {
            shell::display_name(p).unwrap_or_else(file_name)
        };
        self.names.insert(p.to_path_buf(), name.clone());
        name
    }

    pub fn title(&mut self, loc: &Location) -> String {
        match loc {
            Location::Home => "Start".into(),
            Location::Pc => "Dieser PC".into(),
            Location::Dir(p) => self.name_of(p),
        }
    }

    fn spawn(&self, job: impl FnOnce() -> Msg + Send + 'static) {
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            shell::init_com();
            let _ = tx.send(job());
            ctx.request_repaint();
        });
    }

    // ------------------------------------------------------------ Navigation und Laden

    fn open_tab(&mut self, loc: Location) {
        let id = self.next_id;
        self.next_id += 1;
        self.tabs.push(Tab { id, loc, ..Default::default() });
        self.active = self.tabs.len() - 1;
        self.enter();
    }

    /// Ort gewechselt: alles Ortsabhängige zurücksetzen und neu laden.
    fn enter(&mut self) {
        self.rename = None;
        self.address = None;
        self.band = None;
        self.tile_sel = None;
        self.search_changed = None;
        let tab = self.tab_mut();
        tab.cancel_search();
        tab.search.clear();
        tab.entries.clear();
        tab.sel.clear();
        (tab.focus, tab.anchor, tab.scroll_to) = (None, None, None);
        tab.error = None;
        tab.pending_select = None;
        tab.reset_scroll = true;
        self.reload(self.active);
        self.watch();
    }

    fn go(&mut self, loc: Location) {
        if self.tab().loc == loc && !self.tab().is_search() {
            self.reload(self.active);
            return;
        }
        let tab = self.tab_mut();
        let old = std::mem::replace(&mut tab.loc, loc);
        if old != tab.loc {
            tab.back.push(old);
            tab.forward.clear();
        }
        self.enter();
    }

    fn select_after_load(&mut self, path: Option<PathBuf>) {
        self.tab_mut().pending_select =
            path.map(|p| PendingSelect { paths: [p].into(), ..Default::default() });
    }

    fn step(&mut self, forward: bool) {
        let tab = self.tab_mut();
        let from = if forward { &mut tab.forward } else { &mut tab.back };
        let Some(loc) = from.pop() else { return };
        let old = std::mem::replace(&mut tab.loc, loc);
        // Beim Zurückgehen den Ordner markieren, aus dem man kommt.
        let came_from = old.dir().map(Path::to_path_buf);
        if forward { &mut tab.back } else { &mut tab.forward }.push(old);
        self.enter();
        self.select_after_load(came_from);
    }

    fn reload(&mut self, index: usize) {
        if index == self.active {
            self.dirty = None;
        }
        let generation = self.next_id;
        self.next_id += 1;
        let (show_hidden, sort) = (self.cfg.show_hidden, self.cfg.sort);
        let tab = &mut self.tabs[index];
        if tab.is_search() {
            return;
        }
        tab.generation = generation;
        match tab.loc.clone() {
            Location::Home => self.spawn(|| {
                Msg::Recent(shell::recent_files(20).iter().filter_map(|p| Entry::from_path(p)).collect())
            }),
            Location::Pc => self.spawn(|| Msg::Drives(shell::drives())),
            Location::Dir(dir) => {
                tab.loading = true;
                let id = tab.id;
                self.spawn(move || Msg::Listing {
                    tab: id,
                    generation,
                    result: model::read_dir(&dir, show_hidden, sort),
                });
            }
        }
    }

    fn watch(&mut self) {
        self.watcher = None;
        let Some(dir) = self.tab().loc.dir().map(Path::to_path_buf) else { return };
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        let watcher = notify::recommended_watcher(move |ev: notify::Result<notify::Event>| {
            if ev.is_ok_and(|e| !e.kind.is_access()) {
                let _ = tx.send(Msg::Changed);
                ctx.request_repaint();
            }
        });
        if let Ok(mut w) = watcher
            && w.watch(&dir, notify::RecursiveMode::NonRecursive).is_ok()
        {
            self.watcher = Some(w);
        }
    }

    fn start_search(&mut self) {
        let generation = self.next_id;
        self.next_id += 1;
        let roots = match &self.tab().loc {
            Location::Home => self.cfg.pins.clone(),
            Location::Pc => self.drives.iter().map(|d| d.root.clone()).collect(),
            Location::Dir(p) => vec![p.clone()],
        };
        let show_hidden = self.cfg.show_hidden;
        let tab = self.tab_mut();
        tab.cancel_search();
        tab.entries.clear();
        tab.sel.clear();
        (tab.focus, tab.anchor) = (None, None);
        tab.reset_scroll = true;
        tab.error = None;
        tab.generation = generation;
        if !tab.is_search() {
            tab.search.clear();
            tab.loading = false;
            self.reload(self.active);
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        tab.searching = Some(cancel.clone());
        tab.loading = true;
        let (id, pattern) = (tab.id, tab.search.trim().to_owned());
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            shell::init_com();
            let send = |hits, done| {
                let _ = tx.send(Msg::Hits { tab: id, generation, hits, done });
                ctx.request_repaint();
            };
            model::search(roots, &pattern, show_hidden, &cancel, |hits| send(hits, false));
            send(vec![], true);
        });
    }

    pub fn load_tree(&mut self, dir: &Path) {
        let (dir, hidden) = (dir.to_path_buf(), self.cfg.show_hidden);
        self.spawn(move || {
            let sub = model::subfolders(&dir, hidden);
            Msg::Tree(dir, sub)
        });
    }

    fn resort(&mut self) {
        let sort = self.cfg.sort;
        for tab in &mut self.tabs {
            let mut entries = tab.entries.clone();
            model::sort_entries(&mut entries, sort);
            tab.replace_entries(entries);
        }
        self.cfg.save();
    }

    fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::Listing { tab, generation, result } => self.handle_listing(tab, generation, result),
            Msg::Hits { tab, generation, hits, done } => {
                let sort = self.cfg.sort;
                let Some(t) = self.tabs.iter_mut().find(|t| t.id == tab && t.generation == generation) else {
                    return;
                };
                if !hits.is_empty() {
                    let mut all = t.entries.clone();
                    all.extend(hits);
                    model::sort_entries(&mut all, sort);
                    t.replace_entries(all);
                }
                if done {
                    t.loading = false;
                    t.searching = None;
                }
            }
            Msg::Drives(d) => self.drives = d,
            Msg::Recent(r) => self.recent = r,
            Msg::Tree(dir, children) => {
                self.tree.entry(dir).or_insert(TreeNode { open: false, children: None }).children = Some(children);
            }
            Msg::Changed => {
                self.dirty.get_or_insert_with(Instant::now);
            }
            Msg::OpDone { result, select, dirs, clear_cut } => {
                self.ops_running = self.ops_running.saturating_sub(1);
                if self.closing && self.ops_running == 0 {
                    std::process::exit(0);
                }
                let ok = matches!(result, Ok(true));
                if let Err(e) = result {
                    self.toast(e);
                }
                if clear_cut && ok {
                    self.cut.clear();
                    shell::clipboard_clear(self.hwnd);
                }
                for d in &dirs {
                    if self.tree.get(d).is_some_and(|n| n.children.is_some()) {
                        self.load_tree(d);
                    }
                }
                self.names.clear();
                if self.tab().is_search() {
                    // Nicht neu suchen, nur Verschwundenes entfernen und Umbenanntes ergänzen.
                    let t = self.tab_mut();
                    let mut rest: Vec<Entry> = t.entries.iter().filter(|e| e.path.exists()).cloned().collect();
                    if rest.len() < t.entries.len() {
                        rest.extend(select.paths.iter().filter_map(|p| Entry::from_path(p)));
                    }
                    t.replace_entries(rest);
                } else {
                    let here = self.tab().loc.dir().is_some_and(|h| dirs.iter().any(|d| d == h));
                    if here && ok {
                        self.tab_mut().pending_select = Some(select);
                    }
                    self.reload(self.active);
                }
            }
        }
    }

    fn handle_listing(&mut self, tab: u64, generation: u64, result: std::io::Result<Vec<Entry>>) {
        let Some(i) = self.tabs.iter().position(|t| t.id == tab && t.generation == generation) else { return };
        let t = &mut self.tabs[i];
        t.loading = false;
        match result {
            Ok(entries) => {
                t.error = None;
                t.replace_entries(entries);
                if let Some(p) = t.pending_select.take() {
                    self.apply_pending(i, p);
                }
            }
            Err(e) => {
                let dir = t.loc.dir().map(Path::to_path_buf).unwrap_or_default();
                if e.kind() == std::io::ErrorKind::NotFound && i == self.active {
                    // Ordner wurde gelöscht: zum nächsten vorhandenen hochgehen.
                    self.toast(format!("„{}“ ist nicht mehr vorhanden.", dir.display()));
                    let up = dir.ancestors().skip(1).find(|p| p.is_dir());
                    self.tabs[i].loc = up.map_or(Location::Pc, |p| Location::Dir(p.into()));
                    self.enter();
                    return;
                }
                t.entries.clear();
                t.sel.clear();
                t.error = Some(match e.kind() {
                    std::io::ErrorKind::PermissionDenied => {
                        "Zugriff verweigert. Du hast keine Berechtigung für diesen Ordner.".into()
                    }
                    _ => format!("Der Ordner kann nicht geöffnet werden: {e}"),
                });
            }
        }
    }

    fn apply_pending(&mut self, tab: usize, p: PendingSelect) {
        let t = &mut self.tabs[tab];
        let is_new = |e: &Entry| p.not_in.as_ref().is_some_and(|old| !old.contains(&e.path));
        let hits: BTreeSet<usize> = (t.entries.iter().enumerate())
            .filter(|(_, e)| p.paths.contains(&e.path) || is_new(e))
            .map(|(i, _)| i)
            .collect();
        let Some(&first) = hits.first() else { return };
        t.sel = hits;
        t.focus = Some(first);
        t.anchor = Some(first);
        t.scroll_to = Some(first);
        if p.rename && tab == self.active {
            self.start_rename();
        }
    }

    // ------------------------------------------------------------ Dateioperationen

    fn run_op(&mut self, op: FileOp, rename: bool, clear_cut: bool) {
        let mut select = PendingSelect { rename, ..Default::default() };
        let mut dirs: Vec<PathBuf> = vec![];
        let parents =
            |v: &[PathBuf]| v.iter().filter_map(|p| p.parent().map(Path::to_path_buf)).collect::<HashSet<_>>();
        match &op {
            FileOp::Copy(src, dest) | FileOp::Move(src, dest) => {
                dirs.push(dest.clone());
                dirs.extend(parents(src));
                if !src.iter().any(|s| s.parent() == Some(dest)) {
                    select.paths = src.iter().filter_map(|s| Some(dest.join(s.file_name()?))).collect();
                }
                if self.tab().loc.dir() == Some(dest) && !self.tab().loading {
                    select.not_in = Some(self.tab().entries.iter().map(|e| e.path.clone()).collect());
                }
            }
            FileOp::Recycle(src) | FileOp::Delete(src) => dirs.extend(parents(src)),
            FileOp::Rename(list) => {
                for (p, new) in list {
                    dirs.extend(p.parent().map(Path::to_path_buf));
                    select.paths.insert(p.with_file_name(new));
                }
            }
            FileOp::NewFolder(dir, name) | FileOp::NewFile(dir, name) => {
                dirs.push(dir.clone());
                select.paths.insert(dir.join(name));
            }
        }
        self.ops_running += 1;
        self.spawn(move || Msg::OpDone { result: shell::run_file_op(&op), select, dirs, clear_cut });
    }

    fn set_clipboard(&mut self, cut: bool) {
        let sel = self.tab().selected();
        if sel.is_empty() {
            return;
        }
        if !shell::clipboard_set_files(self.hwnd, &sel, cut) {
            self.toast("Die Zwischenablage wird gerade von einem anderen Programm benutzt.");
            return;
        }
        self.cut = if cut { sel.into_iter().collect() } else { HashSet::new() };
        self.cut_sequence = shell::clipboard_sequence();
    }

    fn transfer(&mut self, paths: Vec<PathBuf>, dest: PathBuf, copy: bool, clear_cut: bool) {
        if paths.iter().any(|p| dest.starts_with(p)) {
            self.toast("Ein Ordner kann nicht in sich selbst abgelegt werden.");
            return;
        }
        if !copy && paths.iter().all(|p| p.parent() == Some(&dest)) {
            return;
        }
        let op = if copy { FileOp::Copy(paths, dest) } else { FileOp::Move(paths, dest) };
        self.run_op(op, false, clear_cut);
    }

    fn start_rename(&mut self) {
        let tab = self.tab();
        let Some(first) = tab.focus.filter(|f| tab.sel.contains(f)).or(tab.sel.first().copied()) else { return };
        let Some(e) = tab.entries.get(first) else { return };
        let rename = Rename {
            path: e.path.clone(),
            text: e.name.clone(),
            started: false,
            others: tab.selected().into_iter().filter(|p| *p != e.path).collect(),
        };
        self.rename = Some(rename);
        self.tab_mut().scroll_to = Some(first);
    }

    /// Aus dem Textfeld die Liste der Umbenennungen machen.
    pub fn finish_rename(&mut self, r: Rename) {
        let new = r.text.trim().to_owned();
        let unchanged = r.path.file_name().is_some_and(|n| n.to_string_lossy() == new);
        if unchanged {
            return;
        }
        if !model::valid_name(&new) {
            self.toast("Ein Name darf nicht leer sein und keines dieser Zeichen enthalten: \\ / : * ? \" < > |");
            return;
        }
        if r.others.is_empty() {
            self.act(Action::Rename(vec![(r.path, new)]));
            return;
        }
        let is_dir = r.path.is_dir();
        let stem = Path::new(&new).file_stem().filter(|_| !is_dir);
        let stem = stem.map_or(new.clone(), |s| s.to_string_lossy().into_owned());
        let numbered = |(i, p): (usize, PathBuf)| {
            let ext = p.extension().filter(|_| !p.is_dir());
            let ext = ext.map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
            (p, format!("{stem} ({}){ext}", i + 1))
        };
        let list = std::iter::once(r.path).chain(r.others).enumerate().map(numbered).collect();
        self.act(Action::Rename(list));
    }

    fn submit_address(&mut self, text: String) {
        let text = text.trim().trim_matches('"').to_owned();
        if text.is_empty() {
            return;
        }
        match text.to_lowercase().as_str() {
            "start" | "home" => return self.go(Location::Home),
            "dieser pc" | "this pc" => return self.go(Location::Pc),
            "cmd" | "powershell" | "wt" | "terminal" => {
                let dir = self.tab().loc.dir().map(Path::to_path_buf).unwrap_or_else(|| "C:\\".into());
                return self.shell.terminal(dir);
            }
            _ => {}
        }
        let mut path = PathBuf::from(model::expand_env(&text).replace('/', "\\"));
        if path.as_os_str().to_string_lossy().ends_with(':') {
            path.push("\\"); // "D:" meint das Laufwerk, nicht das aktuelle Verzeichnis darauf.
        }
        if path.is_relative()
            && let Some(dir) = self.tab().loc.dir()
        {
            path = dir.join(path);
        }
        // Säubert "..", "." und doppelte Trennzeichen.
        let path = std::path::absolute(&path).unwrap_or(path);
        if path.is_dir() {
            self.go(Location::Dir(path));
        } else if path.is_file() {
            self.shell.open(path);
        } else {
            self.toast(format!("„{text}“ wurde nicht gefunden. Prüfe die Schreibweise."));
        }
    }

    // ------------------------------------------------------------ Aktionen

    fn perform(&mut self, action: Action) {
        let here = self.tab().loc.dir().map(Path::to_path_buf);
        match action {
            Action::Go(l) => self.go(l),
            Action::GoNewTab(l) => self.open_tab(l),
            Action::NewTab => self.open_tab(Location::Home),
            Action::Back => self.step(false),
            Action::Forward => self.step(true),
            Action::Up => {
                if let Some(up) = self.tab().loc.parent() {
                    self.go(up);
                    self.select_after_load(here);
                }
            }
            Action::Refresh => {
                if self.tab().is_search() {
                    self.start_search();
                } else {
                    self.names.clear();
                    let open: Vec<PathBuf> =
                        self.tree.iter().filter(|n| n.1.open).map(|n| n.0.clone()).collect();
                    open.iter().for_each(|d| self.load_tree(d));
                    self.reload(self.active);
                }
            }
            Action::Open(paths) => {
                let (dirs, files): (Vec<_>, Vec<_>) = paths.into_iter().partition(|p| p.is_dir());
                files.into_iter().for_each(|f| self.shell.open(f));
                match dirs.as_slice() {
                    [] => {}
                    [one] => self.go(Location::Dir(one.clone())),
                    many => many.iter().for_each(|d| self.open_tab(Location::Dir(d.clone()))),
                }
            }
            Action::OpenWith(p) => self.shell.open_with(p),
            Action::Copy => self.set_clipboard(false),
            Action::Cut => self.set_clipboard(true),
            Action::Paste(dest) => {
                if let Some(dest) = dest.or(here)
                    && let Some((files, cut)) = shell::clipboard_files(self.hwnd)
                {
                    self.transfer(files, dest, !cut, cut);
                }
            }
            Action::StartRename => self.start_rename(),
            Action::Rename(list) => self.run_op(FileOp::Rename(list), false, false),
            Action::Delete => {
                let sel = self.tab().selected();
                if !sel.is_empty() {
                    self.run_op(FileOp::Recycle(sel), false, false);
                }
            }
            Action::AskDeletePermanently => {
                self.confirm_delete = Some(self.tab().selected()).filter(|s| !s.is_empty());
            }
            Action::DeletePermanently(paths) => self.run_op(FileOp::Delete(paths), false, false),
            Action::NewFolder => {
                if let Some(dir) = here {
                    let name = model::unique_name(&dir, "Neuer Ordner", "");
                    self.run_op(FileOp::NewFolder(dir, name), true, false);
                }
            }
            Action::NewTextFile => {
                if let Some(dir) = here {
                    let name = model::unique_name(&dir, "Neues Textdokument", ".txt");
                    self.run_op(FileOp::NewFile(dir, name), true, false);
                }
            }
            Action::SelectAll => {
                let t = self.tab_mut();
                t.sel = (0..t.entries.len()).collect();
            }
            Action::SelectNone => self.tab_mut().sel.clear(),
            Action::InvertSelection => {
                let t = self.tab_mut();
                t.sel = (0..t.entries.len()).filter(|i| !t.sel.contains(i)).collect();
            }
            Action::CopyPath(paths) => {
                if !paths.is_empty() {
                    let text: Vec<String> = paths.iter().map(|p| format!("\"{}\"", p.display())).collect();
                    self.ctx.copy_text(text.join("\r\n"));
                }
            }
            Action::Properties(paths) => {
                if !paths.is_empty() {
                    self.shell.properties(paths);
                }
            }
            Action::Terminal(dir) => self.shell.terminal(dir),
            Action::NativeMenu(paths) => self.shell.native_menu(paths),
            Action::Pin(p) => {
                if !self.cfg.pins.contains(&p) {
                    self.cfg.pins.push(p);
                    self.cfg.save();
                }
            }
            Action::Unpin(p) => {
                self.cfg.pins.retain(|x| *x != p);
                self.cfg.save();
            }
            Action::CloseTab(i) => {
                if self.tabs.len() == 1 {
                    self.ctx.send_viewport_cmd(ViewportCommand::Close);
                    return;
                }
                let mut tab = self.tabs.remove(i);
                tab.cancel_search();
                if self.active > i || self.active >= self.tabs.len() {
                    self.active -= 1;
                }
                self.perform(Action::SelectTab(self.active));
            }
            Action::SelectTab(i) => {
                self.active = i.min(self.tabs.len() - 1);
                (self.rename, self.address, self.band, self.tile_sel) = (None, None, None, None);
                self.reload(self.active);
                self.watch();
            }
            Action::SortBy(by) => {
                // Datum und Größe beginnen sinnvollerweise absteigend.
                let s = self.cfg.sort;
                let desc = if s.by == by { !s.desc } else { matches!(by, SortBy::Modified | SortBy::Size) };
                self.cfg.sort = Sort { by, desc };
                self.resort();
            }
            Action::SortDesc(desc) => {
                self.cfg.sort.desc = desc;
                self.resort();
            }
            Action::SetView(v) => {
                self.cfg.view = v;
                self.cfg.save();
                let t = self.tab_mut();
                t.scroll_to = t.focus;
            }
            Action::ToggleHidden => {
                self.cfg.show_hidden = !self.cfg.show_hidden;
                self.cfg.save();
                self.perform(Action::Refresh);
            }
            Action::ToggleExt => {
                self.cfg.show_ext = !self.cfg.show_ext;
                self.cfg.save();
            }
            Action::ToggleDetailsPane => {
                self.cfg.details_pane = !self.cfg.details_pane;
                self.cfg.save();
            }
            Action::NewWindow => {
                if let Ok(exe) = std::env::current_exe() {
                    let _ = std::process::Command::new(exe).args(here).spawn();
                }
            }
            Action::Search => self.start_search(),
            Action::EditAddress => {
                self.address = Some(here.map(|p| p.display().to_string()).unwrap_or_default());
                self.address_focus = true;
            }
            Action::SubmitAddress(t) => self.submit_address(t),
            Action::Drop { paths, dest, copy } => self.transfer(paths, dest, copy, false),
        }
    }

    // ------------------------------------------------------------ Eingaben

    fn keyboard(&mut self, ctx: &Context) {
        const NONE: Modifiers = Modifiers::NONE;
        const CTRL: Modifiers = Modifiers::COMMAND;
        const ALT: Modifiers = Modifiers::ALT;
        const SHIFT: Modifiers = Modifiers::SHIFT;
        let ctrl_shift = Modifiers { shift: true, ..CTRL };
        if self.confirm_delete.is_some() {
            return;
        }
        // Exakt vergleichen, sonst würde Strg+Umschalt+C auch Strg+C auslösen.
        let hit = |m: Modifiers, k: Key| {
            ctx.input_mut(|i| {
                let mods = i.modifiers;
                let same = mods.alt == m.alt && mods.shift == m.shift && mods.command == m.command;
                same && i.consume_key(mods, k)
            })
        };
        let (active, count) = (self.active, self.tabs.len());
        let mut global = vec![
            (CTRL, Key::T, Action::NewTab),
            (CTRL, Key::W, Action::CloseTab(active)),
            (CTRL, Key::N, Action::NewWindow),
            (CTRL, Key::Tab, Action::SelectTab((active + 1) % count)),
            (ctrl_shift, Key::Tab, Action::SelectTab((active + count - 1) % count)),
            (CTRL, Key::L, Action::EditAddress),
            (ALT, Key::D, Action::EditAddress),
            (NONE, Key::F4, Action::EditAddress),
            (ALT, Key::ArrowLeft, Action::Back),
            (ALT, Key::ArrowRight, Action::Forward),
            (ALT, Key::ArrowUp, Action::Up),
            (NONE, Key::F5, Action::Refresh),
            (CTRL, Key::R, Action::Refresh),
            (Modifiers { shift: true, ..ALT }, Key::P, Action::ToggleDetailsPane),
        ];
        let numbers = [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8];
        global.extend(numbers.into_iter().take(count).enumerate().map(|(i, k)| (CTRL, k, Action::SelectTab(i))));
        for (m, k, a) in global {
            if hit(m, k) {
                self.act(a);
            }
        }
        if hit(CTRL, Key::F) || hit(CTRL, Key::E) || hit(NONE, Key::F3) {
            self.search_focus = true;
        }
        let (back, forward) = ctx.input(|i| {
            (i.pointer.button_pressed(PointerButton::Extra1), i.pointer.button_pressed(PointerButton::Extra2))
        });
        if back {
            self.act(Action::Back);
        }
        if forward {
            self.act(Action::Forward);
        }
        if self.typing || ctx.egui_wants_keyboard_input() || egui::Popup::is_any_open(ctx) || self.drag.is_some() {
            return;
        }

        if hit(NONE, Key::Backspace) {
            self.act(Action::Back);
        }
        if self.tab().loc.dir().is_none() && !self.tab().is_search() {
            return;
        }
        let selected = self.tab().selected();
        for (m, k, a) in [
            (CTRL, Key::C, Action::Copy),
            (CTRL, Key::X, Action::Cut),
            (CTRL, Key::V, Action::Paste(None)),
            (CTRL, Key::A, Action::SelectAll),
            (ctrl_shift, Key::N, Action::NewFolder),
            (ctrl_shift, Key::C, Action::CopyPath(selected.clone())),
            (NONE, Key::F2, Action::StartRename),
            (NONE, Key::Delete, Action::Delete),
            (SHIFT, Key::Delete, Action::AskDeletePermanently),
            (ALT, Key::Enter, Action::Properties(selected.clone())),
            (NONE, Key::Enter, Action::Open(selected)),
            (NONE, Key::Escape, Action::SelectNone),
        ] {
            if hit(m, k) {
                self.act(a);
            }
        }
        self.arrow_keys(ctx);
        self.type_to_select(ctx);
    }

    fn arrow_keys(&mut self, ctx: &Context) {
        let n = self.tab().entries.len();
        let mods = ctx.input(|i| i.modifiers);
        if n == 0 || mods.alt {
            return;
        }
        let (across, page, column_major) = self.grid;
        let (across, page) = (across as isize, page as isize);
        let (dx, dy) = if column_major { (across, 1) } else { (1, across) };
        let single_column = !column_major && across == 1;
        let mut delta = 0isize;
        let mut target = None;
        ctx.input_mut(|i| {
            let mut pressed = |k| i.consume_key(mods, k);
            if pressed(Key::ArrowDown) {
                delta += dy;
            }
            if pressed(Key::ArrowUp) {
                delta -= dy;
            }
            if pressed(Key::ArrowRight) && !single_column {
                delta += dx;
            }
            if pressed(Key::ArrowLeft) && !single_column {
                delta -= dx;
            }
            if pressed(Key::PageDown) {
                delta += page;
            }
            if pressed(Key::PageUp) {
                delta -= page;
            }
            if pressed(Key::Home) {
                target = Some(0);
            }
            if pressed(Key::End) {
                target = Some(n - 1);
            }
        });
        if delta == 0 && target.is_none() {
            return;
        }
        let tab = self.tab_mut();
        let to = target.unwrap_or_else(|| match tab.focus {
            None => 0,
            Some(f) => {
                let to = f as isize + delta;
                // Am Rand eines Rasters stehen bleiben statt quer zu springen.
                if delta.abs() > 1 && delta.abs() < page && !(0..n as isize).contains(&to) {
                    f
                } else {
                    to.clamp(0, n as isize - 1) as usize
                }
            }
        });
        if mods.shift {
            tab.anchor.get_or_insert(to);
            tab.select_range(to, mods.command);
        } else if mods.command {
            tab.focus = Some(to);
        } else {
            tab.select_only(to);
        }
        tab.scroll_to = Some(to);
    }

    /// Tippen springt zum nächsten passenden Namen.
    fn type_to_select(&mut self, ctx: &Context) {
        let (text, now) = ctx.input(|i| {
            let typed = i.events.iter().filter_map(|e| match e {
                Event::Text(t) => Some(t.to_lowercase()),
                _ => None,
            });
            (typed.collect::<String>(), i.time)
        });
        let fresh = self.typed.1 < now;
        if text.is_empty() || (fresh && text == " ") {
            return;
        }
        if fresh {
            self.typed.0.clear();
        }
        // Derselbe Buchstabe mehrfach: durch die Treffer blättern.
        let cycling = self.typed.0.is_empty() || self.typed.0 == text;
        if self.typed.0 != text {
            self.typed.0 += &text;
        }
        self.typed.1 = now + 1.0;
        let (needle, show_ext) = (self.typed.0.clone(), self.cfg.show_ext);
        let tab = self.tab_mut();
        let n = tab.entries.len();
        let start = tab.focus.map_or(0, |f| f + cycling as usize);
        let found = (0..n)
            .map(|k| (start + k) % n)
            .find(|&i| tab.entries[i].label(show_ext).to_lowercase().starts_with(&needle));
        if let Some(i) = found {
            tab.select_only(i);
            tab.scroll_to = Some(i);
        }
    }

    /// Kopieren statt Verschieben? Wie im Explorer: Strg/Umschalt, sonst je nach Laufwerk.
    fn drop_copies(ctx: &Context, paths: &[PathBuf], dest: &Path) -> bool {
        let mods = ctx.input(|i| i.modifiers);
        if mods.command || mods.shift {
            return mods.command;
        }
        let drive = |p: &Path| p.components().next().map(|c| c.as_os_str().to_ascii_lowercase());
        paths.first().is_some_and(|p| drive(p) != drive(dest))
    }

    fn drop_target_at(&self, pos: Pos2) -> Option<PathBuf> {
        self.drop_targets.iter().rev().find(|(r, _)| r.contains(pos)).map(|(_, p)| p.clone())
    }

    fn drag_and_drop(&mut self, ctx: &Context) {
        // Aus anderen Programmen hereingezogen: egui kennt dabei keine Mausposition.
        let (hovering, dropped) = ctx.input(|i| {
            let files: Vec<PathBuf> = i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect();
            (!i.raw.hovered_files.is_empty(), files)
        });
        let cursor_target = |app: &Self| {
            let (x, y) = shell::cursor_in_client(app.hwnd)?;
            app.drop_target_at(Pos2::new(x, y) / ctx.pixels_per_point())
        };
        if hovering {
            self.drop_hover = cursor_target(self);
            ctx.request_repaint();
        }
        if !dropped.is_empty() {
            if let Some(dest) = cursor_target(self) {
                let copy = Self::drop_copies(ctx, &dropped, &dest);
                self.act(Action::Drop { paths: dropped, dest, copy });
            }
            self.drop_hover = None;
            return;
        }

        let Some(drag) = self.drag.take() else {
            if !hovering {
                self.drop_hover = None;
            }
            return;
        };
        let (pos, down, escape, ctrl) = ctx.input(|i| {
            (i.pointer.latest_pos(), i.pointer.primary_down(), i.key_pressed(Key::Escape), i.modifiers.command)
        });
        self.drop_hover = None;
        if escape {
            return;
        }
        if let Some(p) = pos
            && down
            && !ctx.viewport_rect().contains(p)
        {
            // Fenster verlassen: an das echte Windows-Drag-and-drop übergeben.
            shell::drag_out(self.hwnd, &drag.paths);
            self.release_pointer = true;
            ctx.request_repaint();
            return;
        }
        let target = pos.and_then(|p| self.drop_target_at(p)).filter(|d| {
            let into_itself = drag.paths.iter().any(|p| d.starts_with(p));
            let already_there = drag.paths.iter().all(|p| p.parent() == Some(d));
            !into_itself && (ctrl || !already_there)
        });
        if down {
            self.drop_hover = target;
            self.drag = Some(drag);
        } else if let Some(dest) = target {
            let copy = Self::drop_copies(ctx, &drag.paths, &dest);
            self.act(Action::Drop { paths: drag.paths, dest, copy });
        }
    }

    pub fn drag_label(&mut self, ctx: &Context) -> Option<String> {
        let (drag, dest) = (self.drag.as_ref()?, self.drop_hover.clone());
        let what = match drag.paths.as_slice() {
            [one] => one.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            many => format!("{} Elemente", many.len()),
        };
        let Some(dest) = dest else { return Some(what) };
        let verb = if Self::drop_copies(ctx, &drag.paths, &dest) { "kopieren" } else { "verschieben" };
        Some(format!("{what} nach „{}“ {verb}", self.name_of(&dest)))
    }
}

impl eframe::App for App {
    fn raw_input_hook(&mut self, ctx: &Context, raw: &mut egui::RawInput) {
        if std::mem::take(&mut self.release_pointer) {
            // Das Loslassen hat Windows während des Ziehens verschluckt.
            raw.events.push(Event::PointerButton {
                pos: Pos2::ZERO,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            });
            raw.events.push(Event::PointerGone);
        }
        if !ctx.egui_wants_keyboard_input() {
            return;
        }
        // Zwischenablage für Textfelder
        for e in &mut raw.events {
            if let Event::Key { key, pressed: true, modifiers, .. } = e
                && modifiers.command
                && !modifiers.shift
                && !modifiers.alt
            {
                *e = match key {
                    Key::C => Event::Copy,
                    Key::X => Event::Cut,
                    Key::V => {
                        let text = shell::clipboard_text(self.hwnd).unwrap_or_default();
                        Event::Paste(text.replace("\r\n", " ").replace(['\n', '\0'], " "))
                    }
                    _ => continue,
                };
            }
        }
    }

    fn logic(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        while let Ok(m) = self.rx.try_recv() {
            self.handle(m);
        }
        if ctx.input(|i| i.viewport().close_requested()) && self.ops_running > 0 {
            // Laufende Kopiervorgänge nicht abwürgen: unsichtbar zu Ende bringen.
            self.closing = true;
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        }
        // Änderungen im Ordner kurz sammeln, dann neu einlesen.
        if let Some(since) = self.dirty {
            const WAIT: Duration = Duration::from_millis(300);
            if since.elapsed() >= WAIT && !self.tab().loading && self.rename.is_none() {
                self.reload(self.active);
            } else {
                ctx.request_repaint_after(WAIT.saturating_sub(since.elapsed()).max(Duration::from_millis(50)));
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.icons.begin_frame(&ctx);
        self.can_paste = shell::clipboard_has_files();
        if !self.cut.is_empty() && shell::clipboard_sequence() != self.cut_sequence {
            self.cut.clear();
        }
        let now = ctx.input(|i| i.time);
        if let Some(t) = self.search_changed {
            if now >= t {
                self.search_changed = None;
                self.act(Action::Search);
            } else {
                ctx.request_repaint_after(Duration::from_secs_f64(t - now));
            }
        }
        if now < 2.0 {
            // Manche Grafiktreiber verwerfen die ersten Bilder eines neuen Fensters.
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        self.keyboard(&ctx);
        self.drop_targets.clear();
        self.draw(ui);
        self.drag_and_drop(&ctx);
        self.typing = ctx.egui_wants_keyboard_input();

        let actions = std::mem::take(&mut self.actions);
        if !actions.is_empty() {
            ctx.request_repaint();
        }
        for a in actions {
            self.perform(a);
        }
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        theme::CONTENT.to_normalized_gamma_f32()
    }
}
