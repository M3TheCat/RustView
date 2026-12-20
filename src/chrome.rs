//! Alles rund um die Dateiliste: Titelleiste mit Tabs, Navigation, Befehle,
//! Seitenleiste, Statusleiste, Dialoge.

use std::path::{Path, PathBuf};

use eframe::egui::*;

use crate::app::{Action, App, TreeNode};
use crate::config::View;
use crate::model::{self, Location, SortBy};
use crate::shell::DriveKind;
use crate::theme::{self, *};

const TITLE_H: f32 = 42.0;

impl App {
    pub fn draw(&mut self, ui: &mut Ui) {
        let bar = |fill: Color32, x: i8, y: i8| Frame::new().fill(fill).inner_margin(Margin::symmetric(x, y));
        Panel::top("title").exact_size(TITLE_H).show_separator_line(false).frame(bar(CHROME, 0, 0)).show(ui, |ui| {
            self.title_bar(ui);
        });
        Panel::top("nav").exact_size(48.0).show_separator_line(false).frame(bar(BAR, 8, 7)).show(ui, |ui| {
            self.nav_bar(ui);
        });
        Panel::top("commands").exact_size(44.0).frame(bar(BAR, 8, 3)).show(ui, |ui| {
            self.command_bar(ui);
        });
        Panel::bottom("status").exact_size(28.0).show_separator_line(false).frame(bar(CONTENT, 14, 2)).show(ui, |ui| {
            self.status_bar(ui);
        });
        Panel::left("sidebar").resizable(true).default_size(225.0).size_range(130.0..=480.0).frame(bar(CONTENT, 0, 0)).show(
            ui,
            |ui| self.sidebar(ui),
        );
        if self.cfg.details_pane {
            Panel::right("details")
                .resizable(true)
                .default_size(270.0)
                .size_range(200.0..=520.0)
                .frame(bar(CONTENT, 16, 14))
                .show(ui, |ui| self.details_pane(ui));
        }
        CentralPanel::no_frame().show(ui, |ui| self.content(ui));

        self.confirm_dialog(ui.ctx());
        self.overlays(ui.ctx());
        resize_edges(ui);
    }

    // ------------------------------------------------------------ Titelleiste

    fn title_bar(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let full = ui.max_rect();
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));

        // Hintergrund zuerst, damit Tabs und Knöpfe darüber Vorrang haben.
        let drag = ui.interact(full, ui.scope_id().with("move"), Sense::click_and_drag());
        if drag.double_clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
        } else if drag.drag_started_by(PointerButton::Primary) {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }

        let logo = Rect::from_center_size(pos2(full.left() + 24.0, full.center().y), vec2(21.0, 21.0));
        ui.painter().image(self.tex.logo.id(), logo, UV, Color32::WHITE);

        // Fensterknöpfe
        let mut right = full.right();
        for (c, tip) in [('\u{E8BB}', "Schließen"), (if maximized { '\u{E923}' } else { '\u{E922}' }, ""), ('\u{E921}', "")] {
            let rect = Rect::from_min_size(pos2(right - 46.0, full.top()), vec2(46.0, 34.0));
            right -= 46.0;
            let close = c == '\u{E8BB}';
            let mut r = ui.interact(rect, ui.scope_id().with(("window", c as u32)), Sense::click());
            if r.hovered() {
                ui.painter().rect_filled(rect, 0.0, if close { EMBER_DEEP } else { HOVER });
            }
            glyph(ui, rect.center(), c, 10.0, TEXT);
            if !tip.is_empty() {
                r = r.on_hover_text(tip);
            }
            if r.clicked() {
                ctx.send_viewport_cmd(match c {
                    '\u{E8BB}' => ViewportCommand::Close,
                    '\u{E921}' => ViewportCommand::Minimized(true),
                    _ => ViewportCommand::Maximized(!maximized),
                });
            }
        }

        // Tabs
        let left = full.left() + 46.0;
        let room = right - left - 44.0 - 40.0; // Platz für "+" und zum Verschieben
        let n = self.tabs.len();
        let w = (room / n as f32).clamp(44.0, 236.0);
        for i in 0..n {
            let rect = Rect::from_min_max(pos2(left + w * i as f32, full.top() + 8.0), pos2(left + w * (i + 1) as f32, full.bottom()));
            let active = i == self.active;
            let r = ui.interact(rect, ui.scope_id().with(("tab", self.tabs[i].id)), Sense::click());
            let radius = CornerRadius { nw: 8, ne: 8, sw: 0, se: 0 };
            if active {
                ui.painter().rect_filled(rect, radius, BAR);
                let glow = Rect::from_min_size(rect.left_top() + vec2(12.0, 0.0), vec2(rect.width() - 24.0, 2.0));
                ui.painter().rect_filled(glow, 1.0, EMBER);
            } else if r.hovered() {
                ui.painter().rect_filled(rect.shrink2(vec2(1.0, 0.0)), radius, HOVER);
            }
            let loc = self.tabs[i].loc.clone();
            let icon = Rect::from_center_size(pos2(rect.left() + 20.0, rect.center().y), vec2(16.0, 16.0));
            match &loc {
                Location::Home => glyph(ui, icon.center(), '\u{E80F}', 14.0, EMBER),
                Location::Pc => glyph(ui, icon.center(), '\u{E977}', 14.0, EMBER),
                Location::Dir(_) => {
                    ui.painter().image(self.tex.folder.id(), icon, UV, Color32::WHITE);
                }
            }
            let title = self.title(&loc);
            let show_close = w > 80.0 || active;
            let text = Rect::from_min_max(pos2(rect.left() + 35.0, rect.top()), pos2(rect.right() - if show_close { 32.0 } else { 6.0 }, rect.bottom()));
            if text.width() > 12.0 {
                text_in(ui, text, &title, body(12.5), if active { TEXT } else { DIM }, Align::Min);
            }
            if show_close {
                let x = Rect::from_center_size(pos2(rect.right() - 18.0, rect.center().y), vec2(24.0, 24.0));
                let c = ui.interact(x, ui.scope_id().with(("close", self.tabs[i].id)), Sense::click());
                if c.hovered() {
                    ui.painter().rect_filled(x, 4.0, HOVER);
                }
                glyph(ui, x.center(), '\u{E8BB}', 9.0, if active { TEXT } else { DIM });
                if c.clicked() {
                    self.act(Action::CloseTab(i));
                }
            }
            if r.clicked() && !active {
                self.act(Action::SelectTab(i));
            } else if r.middle_clicked() {
                self.act(Action::CloseTab(i));
            }
            if let Location::Dir(p) = loc {
                r.on_hover_text(p.display().to_string());
                self.drop_targets.push((rect, p));
            }
        }
        let plus = Rect::from_min_size(pos2(left + w * n as f32 + 6.0, full.top() + 9.0), vec2(30.0, 28.0));
        let r = ui.interact(plus, ui.scope_id().with("new tab"), Sense::click());
        if r.hovered() {
            ui.painter().rect_filled(plus, 5.0, HOVER);
        }
        glyph(ui, plus.center(), '\u{E710}', 12.0, TEXT);
        if r.on_hover_text("Neuer Tab (Strg+T)").clicked() {
            self.act(Action::NewTab);
        }
    }

    // ------------------------------------------------------------ Navigationsleiste

    fn nav_bar(&mut self, ui: &mut Ui) {
        let (back, forward, up) = {
            let t = self.tab();
            (!t.back.is_empty(), !t.forward.is_empty(), t.loc.parent().is_some())
        };
        ui.horizontal_centered(|ui| {
            let size = vec2(34.0, 32.0);
            for (c, on, tip, action) in [
                ('\u{E72B}', back, "Zurück (Alt+←)", Action::Back),
                ('\u{E72A}', forward, "Vorwärts (Alt+→)", Action::Forward),
                ('\u{E74A}', up, "Nach oben (Alt+↑)", Action::Up),
                ('\u{E72C}', true, "Aktualisieren (F5)", Action::Refresh),
            ] {
                if icon_button(ui, c, size, on, tip).clicked() {
                    self.act(action);
                }
            }
            ui.add_space(2.0);
            let search_w = (ui.available_width() * 0.28).clamp(130.0, 280.0);
            let address_w = ui.available_width() - search_w - 8.0;
            let (rect, _) = ui.allocate_exact_size(vec2(address_w, 34.0), Sense::hover());
            self.address_bar(ui, rect);
            ui.add_space(4.0);
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
            self.search_box(ui, rect);
        });
    }

    fn address_bar(&mut self, ui: &mut Ui, rect: Rect) {
        let background = ui.interact(rect, ui.scope_id().with("address"), Sense::click());
        ui.painter().rect_filled(rect, 5.0, FIELD);

        if let Some(mut text) = self.address.take() {
            underline(ui, rect);
            let id = ui.scope_id().with("address edit");
            let first = std::mem::take(&mut self.address_focus);
            if first {
                focus_and_select(ui.ctx(), id, 0..text.chars().count());
            }
            let edit = TextEdit::singleline(&mut text).id(id).frame(Frame::NONE).font(body(13.5));
            let r = ui.put(rect.shrink2(vec2(12.0, 6.0)), edit.desired_width(f32::INFINITY));
            apply_selection(ui.ctx(), id);
            if ui.input(|i| i.key_pressed(Key::Enter)) && (r.lost_focus() || r.has_focus()) {
                self.act(Action::SubmitAddress(text));
            } else if first || !r.lost_focus() {
                self.address = Some(text);
            }
            return;
        }

        // Brotkrumen
        let loc = self.tab().loc.clone();
        let mut crumbs: Vec<(String, Location)> = vec![];
        match &loc {
            Location::Home => crumbs.push(("Start".into(), Location::Home)),
            Location::Pc => crumbs.push(("Dieser PC".into(), Location::Pc)),
            Location::Dir(p) => {
                let mut dirs: Vec<&Path> = p.ancestors().collect();
                dirs.reverse();
                crumbs.push(("Dieser PC".into(), Location::Pc));
                for d in dirs {
                    crumbs.push((self.name_of(d), Location::Dir(d.into())));
                }
            }
        }
        if background.clicked() {
            self.act(Action::EditAddress);
        }
        let icon = Rect::from_center_size(pos2(rect.left() + 20.0, rect.center().y), vec2(17.0, 17.0));
        match &loc {
            Location::Home => glyph(ui, icon.center(), '\u{E80F}', 15.0, EMBER),
            Location::Pc => glyph(ui, icon.center(), '\u{E977}', 15.0, EMBER),
            Location::Dir(p) if p.parent().is_none() => {
                ui.painter().image(self.tex.drive.id(), icon, UV, Color32::WHITE);
            }
            Location::Dir(_) => {
                ui.painter().image(self.tex.folder.id(), icon, UV, Color32::WHITE);
            }
        }

        const ARROW: f32 = 20.0;
        let width = |ui: &Ui, s: &str| ui.painter().layout_no_wrap(s.to_owned(), body(13.0), TEXT).size().x.min(220.0) + 14.0;
        let widths: Vec<f32> = crumbs.iter().map(|c| width(ui, &c.0) + ARROW).collect();
        // Zu lange Pfade vorne kürzen; die ausgeblendeten Teile stehen im Menü "…".
        let room = rect.width() - 36.0 - 40.0;
        let mut from = 0;
        while from + 1 < crumbs.len() && widths[from..].iter().sum::<f32>() + if from > 0 { 30.0 } else { 0.0 } > room {
            from += 1;
        }
        let mut x = rect.left() + 34.0;
        let y = rect.y_range().shrink(3.0);
        if from > 0 {
            let r = crumb(ui, Rect::from_x_y_ranges(x..=x + 28.0, y), ui.scope_id().with("hidden crumbs"));
            glyph(ui, r.rect.center(), '\u{E712}', 13.0, TEXT);
            x += 30.0;
            Popup::menu(&r).show(|ui| {
                ui.set_width(240.0);
                for (name, l) in crumbs[..from].iter().rev() {
                    if menu_item(ui, if *l == Location::Pc { '\u{E977}' } else { '\u{E8B7}' }, name, "", true) {
                        self.act(Action::Go(l.clone()));
                    }
                }
            });
        }
        let last = crumbs.len() - 1;
        for (i, (name, l)) in crumbs.iter().enumerate().skip(from) {
            let w = (widths[i] - ARROW).min((rect.right() - 34.0 - x).max(20.0));
            let r = crumb(ui, Rect::from_x_y_ranges(x..=x + w, y), ui.scope_id().with(("crumb", i)));
            text_in(ui, r.rect.shrink2(vec2(7.0, 0.0)), name, body(13.0), TEXT, Align::Min);
            if r.clicked() {
                self.act(Action::Go(l.clone()));
            }
            if let Location::Dir(p) = l {
                self.drop_targets.push((r.rect, p.clone()));
            }
            x += w;
            if x + ARROW > rect.right() - 30.0 || (i == last && *l == Location::Home) {
                break;
            }
            let arrow = crumb(ui, Rect::from_x_y_ranges(x..=x + ARROW, y), ui.scope_id().with(("arrow", i)));
            let open = Popup::is_id_open(ui.ctx(), Popup::default_response_id(&arrow));
            glyph(ui, arrow.rect.center(), if open { '\u{E70D}' } else { '\u{E76C}' }, 9.0, DIM);
            x += ARROW;
            if arrow.clicked()
                && let Location::Dir(p) = l
            {
                self.load_tree(p);
            }
            Popup::menu(&arrow).show(|ui| self.subfolder_menu(ui, l));
        }
    }

    fn subfolder_menu(&mut self, ui: &mut Ui, loc: &Location) {
        ui.set_width(260.0);
        let items: Option<Vec<(PathBuf, String)>> = match loc {
            Location::Dir(p) => self.tree.get(p).and_then(|n| n.children.clone()),
            _ => Some(self.drives.iter().map(|d| (d.root.clone(), d.name.clone())).collect()),
        };
        let icon = if loc.dir().is_some() { '\u{E8B7}' } else { '\u{EDA2}' };
        ScrollArea::vertical().max_height(380.0).show(ui, |ui| match items {
            None => drop(ui.weak("Wird geladen …")),
            Some(v) if v.is_empty() => drop(ui.weak("Keine Unterordner")),
            Some(v) => {
                for (p, name) in v {
                    if menu_item(ui, icon, &name, "", true) {
                        self.act(Action::Go(Location::Dir(p)));
                    }
                }
            }
        });
    }

    fn search_box(&mut self, ui: &mut Ui, rect: Rect) {
        let id = Id::unique(("search", self.tab().id));
        let focused = ui.memory(|m| m.has_focus(id));
        ui.painter().rect_filled(rect, 5.0, FIELD);
        if focused {
            underline(ui, rect);
        }
        let loc = self.tab().loc.clone();
        let hint = format!("{} durchsuchen", self.title(&loc));
        let old = self.tab().search.clone();
        let mut text = old.clone();
        let inner = Rect::from_min_max(rect.min + vec2(12.0, 6.0), rect.max - vec2(34.0, 6.0));
        let hint = RichText::new(hint).color(DIM);
        let edit = TextEdit::singleline(&mut text).id(id).frame(Frame::NONE).hint_text(hint).font(body(13.0));
        let r = ui.put(inner, edit.desired_width(f32::INFINITY));
        if std::mem::take(&mut self.search_focus) {
            focus_and_select(ui.ctx(), id, 0..text.chars().count());
        }
        apply_selection(ui.ctx(), id);
        let button = Rect::from_center_size(pos2(rect.right() - 18.0, rect.center().y), vec2(26.0, 26.0));
        if text.is_empty() {
            glyph(ui, button.center(), '\u{E721}', 13.0, DIM);
        } else {
            let c = crumb(ui, button, id.with("clear"));
            glyph(ui, button.center(), '\u{E711}', 11.0, TEXT);
            if c.clicked() {
                text.clear();
            }
        }
        if (r.has_focus() || r.lost_focus()) && ui.input(|i| i.key_pressed(Key::Escape)) {
            text.clear();
        }
        if text != old {
            // Nicht bei jedem Tastendruck eine neue Suche starten.
            let wait = if text.trim().is_empty() { 0.0 } else { 0.35 };
            self.search_changed = Some(ui.input(|i| i.time) + wait);
            self.tab_mut().search = text;
        } else if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) && self.search_changed.is_some() {
            self.search_changed = Some(0.0);
        }
    }

    // ------------------------------------------------------------ Befehlsleiste

    fn command_bar(&mut self, ui: &mut Ui) {
        let is_dir = self.tab().loc.dir().is_some();
        let selected = !self.tab().sel.is_empty();
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.add_enabled_ui(is_dir, |ui| {
                let r = label_button(ui, '\u{E710}', "Neu", true);
                Popup::menu(&r).show(|ui| {
                    ui.set_width(250.0);
                    self.new_menu(ui);
                });
            });
            vline(ui, 34.0);
            let size = vec2(38.0, 34.0);
            for (c, on, tip, action) in [
                ('\u{E8C6}', selected, "Ausschneiden (Strg+X)", Action::Cut),
                ('\u{E8C8}', selected, "Kopieren (Strg+C)", Action::Copy),
                ('\u{E77F}', is_dir && self.can_paste, "Einfügen (Strg+V)", Action::Paste(None)),
                ('\u{E8AC}', selected, "Umbenennen (F2)", Action::StartRename),
                ('\u{E74D}', selected, "Löschen (Entf)", Action::Delete),
            ] {
                if icon_button(ui, c, size, on, tip).clicked() {
                    self.act(action);
                }
            }
            vline(ui, 34.0);
            let r = label_button(ui, '\u{E8CB}', "Sortieren", true);
            Popup::menu(&r).show(|ui| {
                ui.set_width(210.0);
                self.sort_menu(ui);
            });
            let r = label_button(ui, '\u{ECA5}', "Anzeigen", true);
            Popup::menu(&r).show(|ui| {
                ui.set_width(250.0);
                self.view_menu(ui);
            });
            vline(ui, 34.0);
            let r = icon_button(ui, '\u{E712}', size, true, "Weitere Befehle");
            Popup::menu(&r).show(|ui| {
                ui.set_width(270.0);
                let paths = self.tab().selected();
                let here = self.tab().loc.dir().map(Path::to_path_buf);
                let target = if paths.is_empty() { here.clone().into_iter().collect() } else { paths };
                for (c, label, key, on, action) in [
                    ('\u{E8B3}', "Alles auswählen", "Strg+A", true, Action::SelectAll),
                    ('\u{E8E6}', "Nichts auswählen", "Esc", selected, Action::SelectNone),
                    ('\u{E8AB}', "Auswahl umkehren", "", true, Action::InvertSelection),
                    ('\u{E8C8}', "Als Pfad kopieren", "Strg+Umschalt+C", !target.is_empty(), Action::CopyPath(target.clone())),
                    ('\u{E946}', "Eigenschaften", "Alt+Eingabe", !target.is_empty(), Action::Properties(target)),
                    ('\u{E8A7}', "Neues Fenster", "Strg+N", true, Action::NewWindow),
                ] {
                    if menu_item(ui, c, label, key, on) {
                        self.act(action);
                    }
                }
                if let Some(dir) = here
                    && menu_item(ui, '\u{E756}', "In Terminal öffnen", "", true)
                {
                    self.act(Action::Terminal(dir));
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let r = icon_button(ui, '\u{E8A0}', size, true, "Detailbereich (Alt+Umschalt+P)");
                if self.cfg.details_pane {
                    ui.painter().rect_stroke(r.rect.shrink(2.0), 5.0, Stroke::new(1.0, EMBER), StrokeKind::Inside);
                }
                if r.clicked() {
                    self.act(Action::ToggleDetailsPane);
                }
            });
        });
    }

    pub fn new_menu(&mut self, ui: &mut Ui) {
        if menu_item(ui, '\u{E8F4}', "Ordner", "Strg+Umschalt+N", true) {
            self.act(Action::NewFolder);
        }
        if menu_item(ui, '\u{E8A5}', "Textdokument", "", true) {
            self.act(Action::NewTextFile);
        }
    }

    pub fn sort_menu(&mut self, ui: &mut Ui) {
        let sort = self.cfg.sort;
        for (by, label) in SortBy::ALL {
            if menu_check(ui, sort.by == by, label) && sort.by != by {
                self.act(Action::SortBy(by));
            }
        }
        ui.separator();
        if menu_check(ui, !sort.desc, "Aufsteigend") {
            self.act(Action::SortDesc(false));
        }
        if menu_check(ui, sort.desc, "Absteigend") {
            self.act(Action::SortDesc(true));
        }
    }

    pub fn view_menu(&mut self, ui: &mut Ui) {
        for (v, label, icon) in View::ALL {
            let mark = if self.cfg.view == v { "●" } else { "" };
            if menu_item(ui, icon, label, mark, true) {
                self.act(Action::SetView(v));
            }
        }
        ui.separator();
        if menu_check(ui, self.cfg.show_ext, "Dateinamenerweiterungen") {
            self.act(Action::ToggleExt);
        }
        if menu_check(ui, self.cfg.show_hidden, "Ausgeblendete Elemente") {
            self.act(Action::ToggleHidden);
        }
    }

    // ------------------------------------------------------------ Seitenleiste

    fn sidebar(&mut self, ui: &mut Ui) {
        ScrollArea::vertical().id_salt("sidebar").auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.add_space(8.0);
            let here = self.tab().loc.clone();
            let r = side_row(ui, 0, '\u{E80F}', "Start", here == Location::Home, None, false);
            if r.row.clicked() {
                self.act(Action::Go(Location::Home));
            }
            separator(ui);
            for p in self.cfg.pins.clone() {
                let known = self.user_folders.iter().find(|f| f.0 == p).map(|f| (f.1.to_owned(), f.2));
                let (name, icon) = known.unwrap_or_else(|| (self.name_of(&p), '\u{E8B7}'));
                let hover = self.drop_hover.as_ref() == Some(&p);
                let r = side_row(ui, 0, icon, &name, here.dir() == Some(&p), None, hover);
                self.side_folder(ui, r.row, &p, true);
            }
            separator(ui);
            let r = side_row(ui, 0, '\u{E977}', "Dieser PC", here == Location::Pc, None, false);
            if r.row.clicked() {
                self.act(Action::Go(Location::Pc));
            }
            for d in self.drives.clone() {
                let icon = match d.kind {
                    DriveKind::Fixed => '\u{EDA2}',
                    DriveKind::Removable => '\u{E88E}',
                    DriveKind::Network => '\u{E968}',
                    DriveKind::Cd => '\u{E958}',
                };
                self.tree_row(ui, &d.root, &d.name, icon, 1, &here);
            }
            ui.add_space(10.0);
        });
    }

    fn tree_row(&mut self, ui: &mut Ui, path: &Path, name: &str, icon: char, depth: usize, here: &Location) {
        let node = self.tree.get(path);
        let open = node.is_some_and(|n| n.open);
        let empty = node.and_then(|n| n.children.as_ref()).is_some_and(|c| c.is_empty());
        let hover = self.drop_hover.as_deref() == Some(path);
        let r = side_row(ui, depth, icon, name, here.dir() == Some(path), (!empty).then_some(open), hover);
        if r.toggled {
            let node = self.tree.entry(path.into()).or_insert(TreeNode { open: false, children: None });
            node.open = !node.open;
            if node.open {
                self.load_tree(path);
            }
        }
        self.side_folder(ui, r.row, path, false);
        if open {
            let children = self.tree.get(path).and_then(|n| n.children.clone()).unwrap_or_default();
            for (p, n) in children {
                self.tree_row(ui, &p, &n, '\u{E8B7}', depth + 1, here);
            }
        }
    }

    /// Klick, Kontextmenü und Ablageziel für einen Ordner in der Seitenleiste.
    fn side_folder(&mut self, ui: &Ui, r: Response, path: &Path, pinned: bool) {
        let loc = Location::Dir(path.into());
        if ui.clip_rect().intersects(r.rect) {
            self.drop_targets.push((r.rect.intersect(ui.clip_rect()), path.into()));
        }
        if r.clicked() {
            self.act(Action::Go(loc.clone()));
        } else if r.middle_clicked() {
            self.act(Action::GoNewTab(loc.clone()));
        }
        self.folder_menu(&r, path, pinned);
    }

    pub fn folder_menu(&mut self, r: &Response, path: &Path, pinned: bool) {
        let loc = Location::Dir(path.into());
        Popup::context_menu(r).show(|ui| {
            ui.set_width(250.0);
            if menu_item(ui, '\u{E8E5}', "Öffnen", "", true) {
                self.act(Action::Go(loc.clone()));
            }
            if menu_item(ui, '\u{E8A7}', "In neuem Tab öffnen", "", true) {
                self.act(Action::GoNewTab(loc));
            }
            if menu_item(ui, '\u{E77F}', "Einfügen", "", self.can_paste) {
                self.act(Action::Paste(Some(path.into())));
            }
            if menu_item(ui, '\u{E756}', "In Terminal öffnen", "", true) {
                self.act(Action::Terminal(path.into()));
            }
            ui.separator();
            if pinned {
                if menu_item(ui, '\u{E77A}', "Vom Schnellzugriff lösen", "", true) {
                    self.act(Action::Unpin(path.into()));
                }
            } else if menu_item(ui, '\u{E718}', "An Schnellzugriff anheften", "", !self.cfg.pins.iter().any(|p| p == path)) {
                self.act(Action::Pin(path.into()));
            }
            if menu_item(ui, '\u{E946}', "Eigenschaften", "", true) {
                self.act(Action::Properties(vec![path.into()]));
            }
        });
    }

    // ------------------------------------------------------------ Statusleiste und Dialoge

    fn status_bar(&mut self, ui: &mut Ui) {
        let t = self.tab();
        let mut text = String::new();
        if t.loc.dir().is_some() || t.is_search() {
            text = model::count(t.entries.len());
            if !t.sel.is_empty() {
                let chosen = || t.sel.iter().filter_map(|&i| t.entries.get(i));
                text += &format!("   |   {} ausgewählt", model::count(t.sel.len()));
                if chosen().all(|e| !e.is_dir) {
                    text += &format!("   {}", model::size_short(chosen().map(|e| e.size).sum()));
                }
            }
            if t.is_search() {
                if t.loading {
                    text += "   |   Suche läuft …";
                } else if t.entries.len() >= model::SEARCH_LIMIT {
                    text += "   |   Nur die ersten Treffer werden angezeigt";
                }
            }
        } else if t.loc == Location::Pc {
            text = model::count(self.drives.len());
        }
        if self.ops_running > 0 {
            text += if text.is_empty() { "" } else { "   |   " };
            text += "Dateivorgang läuft …";
        }
        ui.horizontal_centered(|ui| {
            ui.label(RichText::new(text).size(12.0).color(DIM));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                for (v, icon, tip) in [(View::Large, '\u{E91B}', "Große Symbole"), (View::Details, '\u{E8FD}', "Details")] {
                    let r = icon_button(ui, icon, vec2(26.0, 22.0), true, tip);
                    if self.cfg.view == v {
                        ui.painter().rect_stroke(r.rect, 4.0, Stroke::new(1.0, EMBER), StrokeKind::Inside);
                    }
                    if r.clicked() {
                        self.act(Action::SetView(v));
                    }
                }
            });
        });
    }

    fn confirm_dialog(&mut self, ctx: &Context) {
        let Some(paths) = self.confirm_delete.take() else { return };
        let (mut yes, mut no) = (false, false);
        let frame = Frame::new().fill(MENU).stroke(Stroke::new(1.0, LINE)).corner_radius(8.0).inner_margin(24.0);
        let modal = Modal::new(Id::unique("delete")).frame(frame).show(ctx, |ui| {
            ui.set_width(390.0);
            ui.label(RichText::new("Endgültig löschen?").font(theme::semibold(18.0)));
            ui.add_space(8.0);
            let what = match paths.as_slice() {
                [p] => format!("„{}“", p.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()),
                v => format!("{} Elemente", v.len()),
            };
            ui.label(format!("{what} wird nicht in den Papierkorb verschoben und kann nicht wiederhergestellt werden."));
            ui.add_space(18.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let button = |text: &str, fill| Button::new(RichText::new(text).color(TEXT)).fill(fill).min_size(vec2(120.0, 32.0));
                no = ui.add(button("Abbrechen", FIELD)).clicked();
                yes = ui.add(button("Löschen", EMBER_DEEP)).clicked();
            });
        });
        if yes || ctx.input(|i| i.key_pressed(Key::Enter)) {
            self.act(Action::DeletePermanently(paths));
        } else if !no && !modal.should_close() {
            self.confirm_delete = Some(paths);
        }
    }

    fn overlays(&mut self, ctx: &Context) {
        if let Some(label) = self.drag_label(ctx)
            && let Some(pos) = ctx.pointer_latest_pos()
        {
            ctx.set_cursor_icon(CursorIcon::Grabbing);
            Area::new(Id::unique("drag")).order(Order::Tooltip).interactable(false).fixed_pos(pos + vec2(16.0, 12.0)).show(ctx, |ui| {
                Frame::popup(ui.style()).inner_margin(Margin::symmetric(10, 6)).show(ui, |ui| {
                    ui.set_max_width(420.0);
                    ui.add(Label::new(RichText::new(label).size(12.5)).wrap_mode(TextWrapMode::Extend));
                });
            });
        }
        let now = ctx.input(|i| i.time);
        if let Some((text, until)) = self.toast.clone() {
            if now >= until {
                self.toast = None;
                return;
            }
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(until - now));
            let area = Area::new(Id::unique("toast")).order(Order::Foreground).anchor(Align2::CENTER_BOTTOM, vec2(0.0, -44.0));
            let shown = area.show(ctx, |ui| {
                let frame = Frame::popup(ui.style()).stroke(Stroke::new(1.0, EMBER_DEEP)).inner_margin(Margin::symmetric(14, 10));
                frame.show(ui, |ui| {
                    ui.set_max_width(520.0);
                    ui.label(text);
                });
            });
            if shown.response.interact(Sense::click()).clicked() {
                self.toast = None;
            }
        }
    }
}

// ---------------------------------------------------------------- Hilfen

pub const UV: Rect = Rect { min: Pos2::ZERO, max: pos2(1.0, 1.0) };

/// Fokussiert ein Textfeld und markiert den Zeichenbereich, sobald `apply_selection` es kann.
pub fn focus_and_select(ctx: &Context, id: Id, range: std::ops::Range<usize>) {
    ctx.memory_mut(|m| m.request_focus(id));
    ctx.data_mut(|d| d.insert_temp(id.with("select"), range));
    ctx.request_repaint();
}

/// Nach dem Textfeld aufrufen. egui verwirft Markierungen, bis das Feld die Eingabe besitzt,
/// deshalb wird die gewünschte Markierung erst dann gesetzt.
pub fn apply_selection(ctx: &Context, id: Id) {
    use eframe::egui::text::{CCursor, CCursorRange};
    let key = id.with("select");
    let Some(range) = ctx.data(|d| d.get_temp::<std::ops::Range<usize>>(key)) else { return };
    ctx.request_repaint();
    if ctx.memory(|m| m.owns_ime_events(id)) {
        let mut state = TextEdit::load_state(ctx, id).unwrap_or_default();
        state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(range.start), CCursor::new(range.end))));
        state.store(ctx, id);
        ctx.data_mut(|d| d.remove::<std::ops::Range<usize>>(key));
    }
}

fn underline(ui: &Ui, rect: Rect) {
    let line = Rect::from_min_max(pos2(rect.left() + 3.0, rect.bottom() - 2.0), pos2(rect.right() - 3.0, rect.bottom()));
    ui.painter().rect_filled(line, 1.0, EMBER);
}

fn crumb(ui: &Ui, rect: Rect, id: Id) -> Response {
    let r = ui.interact(rect, id, Sense::click());
    if r.hovered() {
        ui.painter().rect_filled(rect, 4.0, HOVER);
    }
    r
}

fn separator(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 13.0), Sense::hover());
    ui.painter().hline(rect.x_range().shrink(14.0), rect.center().y, Stroke::new(1.0, LINE));
}

struct SideRow {
    row: Response,
    toggled: bool,
}

/// `expand`: `None` = kein Pfeil, sonst auf- oder zugeklappt.
fn side_row(ui: &mut Ui, depth: usize, icon: char, label: &str, selected: bool, expand: Option<bool>, drop: bool) -> SideRow {
    let (full, row) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::click());
    let rect = full.shrink2(vec2(6.0, 0.0));
    if drop {
        ui.painter().rect(rect, 5.0, SELECTED, Stroke::new(1.0, EMBER), StrokeKind::Inside);
    } else if selected {
        ui.painter().rect_filled(rect, 5.0, Color32::from_white_alpha(22));
        let mark = Rect::from_center_size(pos2(rect.left() + 1.5, rect.center().y), vec2(3.0, 16.0));
        ui.painter().rect_filled(mark, 1.5, EMBER);
    } else if row.hovered() {
        ui.painter().rect_filled(rect, 5.0, HOVER);
    }
    let mut x = rect.left() + 8.0 + depth as f32 * 14.0;
    let mut toggled = false;
    if let Some(open) = expand {
        let arrow = Rect::from_center_size(pos2(x + 1.0, rect.center().y), vec2(20.0, 26.0));
        let r = ui.interact(arrow, row.id.with("arrow"), Sense::click());
        toggled = r.clicked();
        let color = if r.hovered() { EMBER } else { DIM };
        glyph(ui, arrow.center(), if open { '\u{E70D}' } else { '\u{E76C}' }, 9.0, color);
    }
    x += 22.0;
    glyph(ui, pos2(x, rect.center().y), icon, 15.0, EMBER);
    let text = Rect::from_min_max(pos2(x + 15.0, rect.top()), pos2(rect.right() - 6.0, rect.bottom()));
    text_in(ui, text, label, body(13.0), TEXT, Align::Min);
    SideRow { row, toggled }
}

/// Fenster ohne Rahmen: Größe ändern an allen Kanten und Ecken.
fn resize_edges(ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    if ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
        return;
    }
    let r = ctx.viewport_rect();
    let (e, c) = (5.0, 12.0);
    use CursorIcon as I;
    use ResizeDirection as D;
    for (i, (rect, dir, icon)) in [
        (Rect::from_min_max(r.min, pos2(r.right(), r.top() + e)), D::North, I::ResizeNorth),
        (Rect::from_min_max(pos2(r.left(), r.bottom() - e), r.max), D::South, I::ResizeSouth),
        (Rect::from_min_max(r.min, pos2(r.left() + e, r.bottom())), D::West, I::ResizeWest),
        (Rect::from_min_max(pos2(r.right() - e, r.top()), r.max), D::East, I::ResizeEast),
        (Rect::from_min_size(r.min, vec2(c, c)), D::NorthWest, I::ResizeNorthWest),
        (Rect::from_min_size(r.right_top() - vec2(e, 0.0), vec2(e, e)), D::NorthEast, I::ResizeNorthEast),
        (Rect::from_min_size(r.left_bottom() - vec2(0.0, c), vec2(c, c)), D::SouthWest, I::ResizeSouthWest),
        (Rect::from_min_size(r.max - vec2(c, c), vec2(c, c)), D::SouthEast, I::ResizeSouthEast),
    ]
    .into_iter()
    .enumerate()
    {
        let resp = ui.interact(rect, Id::unique(("edge", i)), Sense::drag());
        if resp.hovered() {
            ctx.set_cursor_icon(icon);
        }
        if resp.is_pointer_button_down_on() && ctx.input(|i| i.pointer.primary_pressed()) {
            ctx.send_viewport_cmd(ViewportCommand::BeginResize(dir));
        }
    }
}
