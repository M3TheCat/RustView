//! Der Hauptbereich: Dateiliste in allen Ansichten, "Start", "Dieser PC" und Detailbereich.

use std::ops::Range;
use std::path::{Path, PathBuf};

use eframe::egui::scroll_area::{DragScroll, ScrollSource};
use eframe::egui::*;

use crate::app::{Action, App, Drag, Tab};
use crate::chrome::{UV, apply_selection, focus_and_select};
use crate::config::View;
use crate::model::{self, Entry, Location, SortBy};
use crate::theme::*;

const HEADER_H: f32 = 32.0;
const FADED: Color32 = Color32::from_rgba_premultiplied(110, 110, 110, 110);

/// Wo welches Element liegt, relativ zum Anfang des Inhalts.
struct Grid {
    view: View,
    n: usize,
    cell: Vec2,
    /// Elemente pro Zeile, in der Listenansicht pro Spalte.
    per_line: usize,
    margin: Vec2,
}

impl Grid {
    fn new(view: View, n: usize, area: Vec2, details_width: f32) -> Self {
        let margin = vec2(8.0, 6.0);
        let cell = match view {
            View::ExtraLarge => vec2(272.0, 306.0),
            View::Large => vec2(126.0, 156.0),
            View::Medium => vec2(104.0, 102.0),
            View::Small => vec2(236.0, 26.0),
            View::List => vec2(250.0, 26.0),
            View::Details => vec2(details_width, 30.0),
            View::Tiles => vec2(268.0, 66.0),
        };
        let per_line = match view {
            View::Details => 1,
            View::List => ((area.y - 2.0 * margin.y - 10.0) / cell.y) as usize,
            _ => ((area.x - 2.0 * margin.x - 8.0) / cell.x) as usize,
        };
        Self { view, n, cell, per_line: per_line.max(1), margin }
    }

    fn lines(&self) -> usize {
        self.n.div_ceil(self.per_line)
    }

    fn rect(&self, i: usize) -> Rect {
        let (line, pos) = (i / self.per_line, i % self.per_line);
        let (col, row) = if self.view == View::List { (line, pos) } else { (pos, line) };
        Rect::from_min_size((self.margin + vec2(col as f32 * self.cell.x, row as f32 * self.cell.y)).to_pos2(), self.cell)
    }

    fn size(&self) -> Vec2 {
        let (lines, per) = (self.lines() as f32, self.per_line as f32);
        let (cols, rows) = if self.view == View::List { (lines, per) } else { (per, lines) };
        // Unten bleibt etwas Platz zum Rechtsklicken in den leeren Bereich.
        let extra = if self.view == View::List { 0.0 } else { 34.0 };
        vec2(cols * self.cell.x, rows * self.cell.y + extra) + self.margin * 2.0
    }

    /// Elemente, die `area` berühren können.
    fn range(&self, area: Rect) -> Range<usize> {
        let (lo, hi, step) = if self.view == View::List {
            (area.left() - self.margin.x, area.right() - self.margin.x, self.cell.x)
        } else {
            (area.top() - self.margin.y, area.bottom() - self.margin.y, self.cell.y)
        };
        let first = (lo / step).floor().max(0.0) as usize * self.per_line;
        let last = ((hi / step).floor().max(-1.0) + 1.0) as usize * self.per_line;
        first.min(self.n)..last.min(self.n)
    }

    fn at(&self, p: Pos2) -> Option<usize> {
        self.range(Rect::from_min_max(p, p)).find(|&i| self.hit_rect(i).contains(p))
    }

    /// Der anklickbare Teil einer Zelle; dazwischen beginnt der Auswahlrahmen.
    fn hit_rect(&self, i: usize) -> Rect {
        let r = self.rect(i);
        if self.view == View::Details { r } else { r.shrink(2.0) }
    }
}

impl App {
    pub fn content(&mut self, ui: &mut Ui) {
        // Der Tab wird kurz herausgenommen, damit `self` frei bleibt.
        let mut tab = std::mem::take(self.tab_mut());
        if tab.loc.dir().is_some() || tab.is_search() {
            self.file_list(ui, &mut tab);
        } else if tab.loc == Location::Pc {
            self.pc_page(ui);
        } else {
            self.home_page(ui);
        }
        *self.tab_mut() = tab;
    }

    // ------------------------------------------------------------ Dateiliste

    fn file_list(&mut self, ui: &mut Ui, tab: &mut Tab) {
        let full = ui.available_rect_before_wrap();
        let view = self.cfg.view;
        let details = view == View::Details;
        let searching = tab.is_search();
        let columns = if searching { 5 } else { 4 };
        let mut area = full;
        if details {
            area.min.y += HEADER_H;
        }
        let here = tab.loc.dir().map(Path::to_path_buf);
        if let Some(dir) = &here {
            self.drop_targets.push((area, dir.clone()));
        }
        let width: f32 = self.cfg.cols[..columns].iter().sum::<f32>() + 8.0;
        let grid = Grid::new(view, tab.entries.len(), area.size(), width);
        let page = if view == View::List { grid.n.max(1) } else { ((area.height() / grid.cell.y) as usize).max(1) * grid.per_line };
        self.grid = (grid.per_line, page, view == View::List);

        let id = Id::unique(("files", tab.id));
        let mut scroll = ScrollArea::both()
            .id_salt(id)
            .auto_shrink(false)
            .scroll_source(ScrollSource { drag: DragScroll::Never, ..ScrollSource::ALL });
        if std::mem::take(&mut tab.reset_scroll) {
            scroll = scroll.scroll_offset(Vec2::ZERO);
        }
        let mut child = ui.new_child(UiBuilder::new().max_rect(area).id_salt(id));
        let out = scroll.show_viewport(&mut child, |ui, viewport| {
            let origin = ui.max_rect().min.to_vec2();
            ui.allocate_rect(Rect::from_min_size(origin.to_pos2(), grid.size()), Sense::hover());
            let visible = viewport.translate(origin).intersect(ui.clip_rect());
            let r = ui.interact(visible, id.with("area"), Sense::click_and_drag());
            self.list_input(ui, tab, &grid, origin, &r);
            if let Some(i) = tab.scroll_to.take().filter(|&i| i < grid.n) {
                let mut rect = grid.rect(i).translate(origin);
                if details {
                    rect.max.x = rect.min.x; // nur senkrecht scrollen
                }
                ui.scroll_to_rect(rect.expand2(vec2(0.0, 4.0)), None);
            }
            let hover = r.hover_pos().filter(|_| self.drag.is_none() && self.band.is_none());
            let hover = hover.and_then(|p| grid.at(p - origin));
            let mut rename_shown = false;
            for i in grid.range(viewport) {
                let Some(e) = tab.entries.get(i) else { break };
                let rect = grid.hit_rect(i).translate(origin);
                if e.is_dir {
                    self.drop_targets.push((rect.intersect(area), e.path.clone()));
                }
                self.row_background(ui, rect, e, tab.sel.contains(&i), hover == Some(i), tab.focus == Some(i));
                rename_shown |= self.draw_entry(ui, e, rect, view, columns);
            }
            if !rename_shown && self.rename.as_ref().is_some_and(|r| r.started) {
                self.rename = None; // weggescrollt oder verschwunden
            }
            self.draw_band(ui, tab, &grid, origin, visible);
            self.list_context_menu(&r, tab, &here);
        });
        if details {
            let header = Rect::from_min_max(full.min, pos2(full.right(), area.top()));
            self.header(ui, header, out.state.clamped_offset().x, columns);
        }

        if tab.entries.is_empty() {
            let text = match &tab.error {
                Some(e) => e.as_str(),
                None if tab.loading => "Wird geladen …",
                None if searching => "Es wurden keine Elemente gefunden, die der Suche entsprechen.",
                None => "Dieser Ordner ist leer.",
            };
            let g = clipped(ui, text, body(13.5), DIM, area.width() - 40.0, 4, Align::Center);
            ui.painter().galley(pos2(area.center().x, area.top() + 48.0), g, DIM);
        }
        // Strg+Mausrad wechselt die Ansicht, egui meldet das als Zoom.
        let zoom = ui.input(|i| i.zoom_delta());
        if ui.rect_contains_pointer(full) && (zoom - 1.0).abs() > 0.02 {
            let views: Vec<View> = View::ALL.iter().map(|v| v.0).collect();
            let now = views.iter().position(|v| *v == view).unwrap_or(0);
            let next = if zoom > 1.0 { now.saturating_sub(1) } else { (now + 1).min(views.len() - 1) };
            let (last, time) = (ui.data(|d| d.get_temp::<f64>(id)).unwrap_or(0.0), ui.input(|i| i.time));
            if time - last > 0.15 && next != now {
                ui.data_mut(|d| d.insert_temp(id, time));
                self.act(Action::SetView(views[next]));
            }
        }
    }

    /// Klicks, Auswahl, Ziehen und Auswahlrahmen.
    fn list_input(&mut self, ui: &Ui, tab: &mut Tab, grid: &Grid, origin: Vec2, r: &Response) {
        let (mods, press, pos) = ui.input(|i| (i.modifiers, i.pointer.press_origin(), i.pointer.latest_pos()));
        let at = |p: Option<Pos2>| p.and_then(|p| grid.at(p - origin));
        let pressed = |b| r.contains_pointer() && ui.input(|i| i.pointer.button_pressed(b));

        if r.is_pointer_button_down_on() && pressed(PointerButton::Primary) {
            match at(press) {
                Some(i) if mods.shift => tab.select_range(i, mods.command),
                Some(i) if mods.command => {
                    if !tab.sel.remove(&i) {
                        tab.sel.insert(i);
                    }
                    (tab.focus, tab.anchor) = (Some(i), Some(i));
                }
                Some(i) if !tab.sel.contains(&i) => tab.select_only(i),
                Some(i) => tab.focus = Some(i),
                None if !mods.command && !mods.shift => tab.sel.clear(),
                None => {}
            }
        }
        if r.is_pointer_button_down_on() && pressed(PointerButton::Secondary) {
            match at(press) {
                Some(i) if tab.sel.contains(&i) => tab.focus = Some(i),
                Some(i) => tab.select_only(i),
                None => tab.sel.clear(),
            }
        }
        if r.drag_started_by(PointerButton::Primary) && self.rename.is_none() {
            match at(press) {
                Some(i) if tab.sel.contains(&i) => self.drag = Some(Drag { paths: tab.selected() }),
                Some(_) => {}
                None => {
                    if let Some(p) = press {
                        self.band = Some((p - origin, tab.sel.clone()));
                    }
                }
            }
        }
        // Klick in eine Mehrfachauswahl reduziert sie erst beim Loslassen.
        if r.clicked()
            && !mods.command
            && !mods.shift
            && let Some(i) = at(r.interact_pointer_pos())
        {
            tab.select_only(i);
        }
        if r.double_clicked()
            && !mods.command
            && let Some(e) = at(r.interact_pointer_pos()).and_then(|i| tab.entries.get(i))
        {
            self.act(Action::Open(vec![e.path.clone()]));
        }
        if r.middle_clicked()
            && let Some(e) = at(pos).and_then(|i| tab.entries.get(i))
            && e.is_dir
        {
            self.act(Action::GoNewTab(Location::Dir(e.path.clone())));
        }
    }

    fn draw_band(&mut self, ui: &mut Ui, tab: &mut Tab, grid: &Grid, origin: Vec2, visible: Rect) {
        let Some((start, before)) = &self.band else { return };
        let (pos, down) = ui.input(|i| (i.pointer.latest_pos(), i.pointer.primary_down()));
        let Some(pos) = pos.filter(|_| down) else {
            self.band = None;
            return;
        };
        let rect = Rect::from_two_pos(*start, pos - origin);
        let touched = grid.range(rect).filter(|&i| grid.hit_rect(i).intersects(rect));
        tab.sel = before.clone();
        tab.sel.extend(touched);
        let shown = rect.translate(origin);
        ui.painter().rect(shown, 2.0, EMBER.gamma_multiply(0.15), Stroke::new(1.0, EMBER), StrokeKind::Inside);
        // Am Rand mitscrollen
        let over = (pos.y - visible.bottom()).max(0.0) + (pos.y - visible.top()).min(0.0);
        if over != 0.0 {
            ui.scroll_with_delta(vec2(0.0, -over.clamp(-40.0, 40.0)));
            ui.ctx().request_repaint();
        }
    }

    fn row_background(&self, ui: &Ui, rect: Rect, e: &Entry, selected: bool, hovered: bool, focused: bool) {
        let rect = if self.cfg.view == View::Details { rect.shrink2(vec2(0.0, 1.0)) } else { rect };
        let fill = match (selected, hovered) {
            (true, true) => SELECTED_HOVER,
            (true, false) => SELECTED,
            (false, true) => HOVER,
            _ => Color32::TRANSPARENT,
        };
        if fill != Color32::TRANSPARENT {
            ui.painter().rect_filled(rect, 5.0, fill);
        }
        if e.is_dir && self.drop_hover.as_ref() == Some(&e.path) {
            ui.painter().rect(rect, 5.0, SELECTED, Stroke::new(1.0, EMBER), StrokeKind::Inside);
        } else if focused && !selected {
            ui.painter().rect_stroke(rect, 5.0, Stroke::new(1.0, LINE), StrokeKind::Inside);
        }
    }

    /// Zeichnet ein Element. `true`, wenn es gerade umbenannt wird.
    fn draw_entry(&mut self, ui: &mut Ui, e: &Entry, rect: Rect, view: View, columns: usize) -> bool {
        let renaming = self.rename.as_ref().is_some_and(|r| r.path == e.path);
        let faded = e.hidden || self.is_cut(&e.path);
        let color = if faded { DIM } else { TEXT };
        let label = e.label(self.cfg.show_ext).to_owned();
        match view {
            View::ExtraLarge | View::Large | View::Medium => {
                let size = match view {
                    View::ExtraLarge => 250.0,
                    View::Large => 96.0,
                    _ => 48.0,
                };
                let icon = Rect::from_min_size(pos2(rect.center().x - size / 2.0, rect.top() + 6.0), Vec2::splat(size));
                self.paint_icon(ui, e, icon, faded);
                let top = icon.bottom() + 5.0;
                if renaming {
                    self.rename_field(ui, e, Rect::from_min_size(pos2(rect.left(), top), vec2(rect.width(), 26.0)));
                } else {
                    let g = clipped(ui, &label, body(12.5), color, rect.width() - 10.0, 2, Align::Center);
                    ui.painter().galley(pos2(rect.center().x, top), g, color);
                }
            }
            View::Small | View::List => {
                let icon = Rect::from_center_size(pos2(rect.left() + 15.0, rect.center().y), Vec2::splat(16.0));
                self.paint_icon(ui, e, icon, faded);
                let text = Rect::from_min_max(pos2(rect.left() + 30.0, rect.top()), rect.max - vec2(6.0, 0.0));
                if renaming {
                    self.rename_field(ui, e, text);
                } else {
                    text_in(ui, text, &label, body(13.0), color, Align::Min);
                }
            }
            View::Tiles => {
                let icon = Rect::from_center_size(pos2(rect.left() + 32.0, rect.center().y), Vec2::splat(46.0));
                self.paint_icon(ui, e, icon, faded);
                let line = |k: f32| {
                    Rect::from_min_size(pos2(rect.left() + 64.0, rect.top() + 5.0 + k * 17.0), vec2(rect.width() - 72.0, 18.0))
                };
                if renaming {
                    self.rename_field(ui, e, line(0.0).expand2(vec2(0.0, 4.0)).translate(vec2(0.0, 4.0)));
                } else {
                    text_in(ui, line(0.0), &label, body(13.0), color, Align::Min);
                    text_in(ui, line(1.0), &e.kind, body(12.0), DIM, Align::Min);
                    if !e.is_dir {
                        text_in(ui, line(2.0), &model::size_short(e.size), body(12.0), DIM, Align::Min);
                    }
                }
            }
            View::Details => {
                let cols = self.cfg.cols;
                let mut x = rect.left();
                for (c, w) in cols.iter().enumerate().take(columns) {
                    let cell = Rect::from_min_size(pos2(x, rect.top()), vec2(*w, rect.height()));
                    x += w;
                    let text = cell.shrink2(vec2(8.0, 0.0));
                    match c {
                        0 => {
                            let icon = Rect::from_center_size(pos2(cell.left() + 18.0, cell.center().y), Vec2::splat(17.0));
                            self.paint_icon(ui, e, icon, faded);
                            let text = Rect::from_min_max(pos2(cell.left() + 34.0, cell.top()), cell.max - vec2(6.0, 0.0));
                            if renaming {
                                self.rename_field(ui, e, text);
                            } else {
                                text_in(ui, text, &label, body(13.0), color, Align::Min);
                            }
                        }
                        1 => text_in(ui, text, &model::date(e.modified), body(12.5), DIM, Align::Min),
                        2 => text_in(ui, text, &e.kind, body(12.5), DIM, Align::Min),
                        3 if !e.is_dir => text_in(ui, text, &model::size_kb(e.size), body(12.5), DIM, Align::Max),
                        4 => {
                            let dir = e.path.parent().map(|p| p.display().to_string()).unwrap_or_default();
                            text_in(ui, text, &dir, body(12.5), DIM, Align::Min);
                        }
                        _ => {}
                    }
                }
            }
        }
        renaming
    }

    fn rename_field(&mut self, ui: &mut Ui, e: &Entry, rect: Rect) {
        let Some(mut r) = self.rename.take() else { return };
        let id = Id::unique(("rename", &r.path));
        let first = !std::mem::replace(&mut r.started, true);
        if first {
            // Wie im Explorer nur den Namen ohne Endung markieren.
            let all = r.text.chars().count();
            let ext = if e.is_dir || e.ext.is_empty() { 0 } else { e.ext.chars().count() + 1 };
            let end = if ext < all { all - ext } else { all };
            focus_and_select(ui.ctx(), id, 0..end);
        }
        let frame = Frame::new().fill(Color32::from_rgb(0x12, 0x12, 0x13)).stroke(Stroke::new(1.0, EMBER)).corner_radius(3.0);
        let edit = TextEdit::singleline(&mut r.text).id(id).font(body(13.0)).margin(Margin::symmetric(4, 2)).frame(frame);
        let rect = Rect::from_center_size(rect.center(), vec2(rect.width(), 24.0));
        let resp = ui.put(rect, edit.desired_width(rect.width()));
        apply_selection(ui.ctx(), id);
        if ui.input(|i| i.key_pressed(Key::Escape)) {
            return;
        }
        if resp.lost_focus() && !first {
            self.finish_rename(r);
        } else {
            self.rename = Some(r);
        }
    }

    fn paint_icon(&mut self, ui: &Ui, e: &Entry, rect: Rect, faded: bool) {
        let tint = if faded { FADED } else { Color32::WHITE };
        if e.is_dir {
            let tex = if e.path.parent().is_none() { &self.tex.drive } else { &self.tex.folder };
            ui.painter().image(tex.id(), rect, UV, tint);
            return;
        }
        let ppp = ui.ctx().pixels_per_point();
        if let Some((tex, size)) = self.icons.get(e, (rect.width() * ppp).round() as u32) {
            // Kleine Bilder nicht aufblasen, Seitenverhältnis behalten.
            let size = size * (rect.width() / size.max_elem()).min(1.0 / ppp * 1.5);
            let at = if rect.width() > 64.0 { pos2(rect.center().x, rect.bottom() - size.y / 2.0) } else { rect.center() };
            ui.painter().image(tex, Rect::from_center_size(at, size), UV, tint);
        } else {
            glyph(ui, rect.center(), '\u{E8A5}', rect.width() * 0.8, DISABLED);
        }
    }

    /// Spaltenköpfe: sortieren und Breite ziehen.
    fn header(&mut self, ui: &mut Ui, rect: Rect, offset: f32, columns: usize) {
        let mut ui = ui.new_child(UiBuilder::new().max_rect(rect).id_salt("header"));
        ui.set_clip_rect(rect.intersect(ui.clip_rect()));
        ui.painter().rect_filled(rect, 0.0, CONTENT);
        ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, LINE));
        let mut x = rect.left() + 8.0 - offset;
        for c in 0..columns {
            let w = self.cfg.cols[c];
            let cell = Rect::from_min_size(pos2(x, rect.top()), vec2(w, rect.height() - 1.0));
            x += w;
            let (by, label) = SortBy::ALL.get(c).map_or((None, "Ordner"), |s| (Some(s.0), s.1));
            let r = ui.interact(cell, ui.scope_id().with(("col", c)), Sense::click());
            if by.is_some() && r.hovered() {
                ui.painter().rect_filled(cell.shrink2(vec2(1.0, 2.0)), 4.0, HOVER);
            }
            let align = if c == 3 { Align::Max } else { Align::Min };
            text_in(&ui, cell.shrink2(vec2(8.0, 0.0)), label, body(12.5), DIM, align);
            if by == Some(self.cfg.sort.by) {
                let arrow = if self.cfg.sort.desc { '\u{E70D}' } else { '\u{E70E}' };
                glyph(&ui, pos2(cell.center().x, cell.top() + 5.0), arrow, 8.0, EMBER);
            }
            if r.clicked()
                && let Some(by) = by
            {
                self.act(Action::SortBy(by));
            }
            let grip = Rect::from_center_size(pos2(cell.right(), cell.center().y), vec2(9.0, cell.height()));
            let g = ui.interact(grip, ui.scope_id().with(("grip", c)), Sense::click_and_drag());
            let active = g.hovered() || g.dragged();
            ui.painter().vline(cell.right(), cell.y_range().shrink(7.0), Stroke::new(1.0, if active { EMBER } else { LINE }));
            if active {
                ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
            }
            if g.dragged()
                && let Some(p) = g.interact_pointer_pos()
            {
                self.cfg.cols[c] = (p.x - cell.left()).clamp(60.0, 1600.0);
            }
            if g.drag_stopped() {
                self.cfg.save();
            }
        }
    }

    // ------------------------------------------------------------ Kontextmenü

    fn list_context_menu(&mut self, r: &Response, tab: &Tab, here: &Option<PathBuf>) {
        Popup::context_menu(r).show(|ui| {
            ui.set_width(290.0);
            let sel: Vec<&Entry> = tab.sel.iter().filter_map(|&i| tab.entries.get(i)).collect();
            if sel.is_empty() {
                self.background_menu(ui, here);
            } else {
                self.selection_menu(ui, tab, &sel);
            }
        });
    }

    fn selection_menu(&mut self, ui: &mut Ui, tab: &Tab, sel: &[&Entry]) {
        let paths: Vec<PathBuf> = sel.iter().map(|e| e.path.clone()).collect();
        // Wie in Windows 11: die häufigsten Befehle als Symbole ganz oben.
        ui.horizontal(|ui| {
            for (c, tip, action) in [
                ('\u{E8C6}', "Ausschneiden", Action::Cut),
                ('\u{E8C8}', "Kopieren", Action::Copy),
                ('\u{E8AC}', "Umbenennen", Action::StartRename),
                ('\u{E74D}', "Löschen", Action::Delete),
            ] {
                if icon_button(ui, c, vec2(44.0, 34.0), true, tip).clicked() {
                    self.act(action);
                    ui.close();
                }
            }
        });
        ui.separator();
        if menu_item(ui, '\u{E8E5}', "Öffnen", "Eingabe", true) {
            self.act(Action::Open(paths.clone()));
        }
        if let [one] = sel {
            let path = one.path.clone();
            if one.is_dir {
                if menu_item(ui, '\u{E8A7}', "In neuem Tab öffnen", "", true) {
                    self.act(Action::GoNewTab(Location::Dir(path.clone())));
                }
                if menu_item(ui, '\u{E77F}', "In diesen Ordner einfügen", "", self.can_paste) {
                    self.act(Action::Paste(Some(path.clone())));
                }
                if menu_item(ui, '\u{E756}', "In Terminal öffnen", "", true) {
                    self.act(Action::Terminal(path.clone()));
                }
                let pinned = self.cfg.pins.contains(&path);
                let (icon, label) = if pinned {
                    ('\u{E77A}', "Vom Schnellzugriff lösen")
                } else {
                    ('\u{E718}', "An Schnellzugriff anheften")
                };
                if menu_item(ui, icon, label, "", true) {
                    self.act(if pinned { Action::Unpin(path) } else { Action::Pin(path) });
                }
            } else if menu_item(ui, '\u{E7AC}', "Öffnen mit …", "", true) {
                self.act(Action::OpenWith(path));
            }
            if tab.is_search()
                && let Some(dir) = one.path.parent()
                && menu_item(ui, '\u{E838}', "Dateipfad öffnen", "", true)
            {
                self.act(Action::Go(Location::Dir(dir.into())));
            }
        }
        if menu_item(ui, '\u{E8C8}', "Als Pfad kopieren", "Strg+Umschalt+C", true) {
            self.act(Action::CopyPath(paths.clone()));
        }
        if menu_item(ui, '\u{E946}', "Eigenschaften", "Alt+Eingabe", true) {
            self.act(Action::Properties(paths.clone()));
        }
        ui.separator();
        // Das Windows-Menü funktioniert nur für Elemente aus demselben Ordner.
        let same = paths.iter().all(|p| p.parent() == paths[0].parent());
        if menu_item(ui, '\u{E712}', "Weitere Optionen anzeigen", "", same) {
            self.act(Action::NativeMenu(paths));
        }
    }

    fn background_menu(&mut self, ui: &mut Ui, here: &Option<PathBuf>) {
        ui.menu_button("         Anzeigen", |ui| {
            ui.set_width(250.0);
            self.view_menu(ui);
        });
        ui.menu_button("         Sortieren nach", |ui| {
            ui.set_width(210.0);
            self.sort_menu(ui);
        });
        if menu_item(ui, '\u{E72C}', "Aktualisieren", "F5", true) {
            self.act(Action::Refresh);
        }
        let Some(dir) = here else { return };
        ui.separator();
        self.new_menu(ui);
        if menu_item(ui, '\u{E77F}', "Einfügen", "Strg+V", self.can_paste) {
            self.act(Action::Paste(None));
        }
        ui.separator();
        if menu_item(ui, '\u{E756}', "In Terminal öffnen", "", true) {
            self.act(Action::Terminal(dir.clone()));
        }
        if menu_item(ui, '\u{E8C8}', "Als Pfad kopieren", "", true) {
            self.act(Action::CopyPath(vec![dir.clone()]));
        }
        if menu_item(ui, '\u{E946}', "Eigenschaften", "", true) {
            self.act(Action::Properties(vec![dir.clone()]));
        }
    }

    // ------------------------------------------------------------ Start und Dieser PC

    fn home_page(&mut self, ui: &mut Ui) {
        ScrollArea::vertical().id_salt("home").auto_shrink(false).show(ui, |ui| {
            Frame::new().inner_margin(Margin::symmetric(18, 10)).show(ui, |ui| {
                heading(ui, "Schnellzugriff");
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                    for p in self.cfg.pins.clone() {
                        let known = self.user_folders.iter().find(|f| f.0 == p).map(|f| f.1.to_owned());
                        let name = known.unwrap_or_else(|| self.name_of(&p));
                        let parent = p.parent().map(Path::to_path_buf);
                        let sub = parent.map(|d| self.name_of(&d)).unwrap_or_default();
                        let (rect, r) = self.tile(ui, vec2(228.0, 66.0), &p);
                        let icon = Rect::from_center_size(pos2(rect.left() + 34.0, rect.center().y), Vec2::splat(46.0));
                        ui.painter().image(self.tex.folder.id(), icon, UV, Color32::WHITE);
                        let text = Rect::from_min_max(pos2(rect.left() + 68.0, rect.top()), rect.max - vec2(8.0, 0.0));
                        text_in(ui, text.translate(vec2(0.0, -9.0)), &name, semibold(13.5), TEXT, Align::Min);
                        text_in(ui, text.translate(vec2(0.0, 10.0)), &sub, body(12.0), DIM, Align::Min);
                        self.drop_targets.push((rect, p.clone()));
                        if r.double_clicked() {
                            self.act(Action::Go(Location::Dir(p.clone())));
                        } else if r.middle_clicked() {
                            self.act(Action::GoNewTab(Location::Dir(p.clone())));
                        }
                        self.folder_menu(&r, &p, true);
                    }
                });
                ui.add_space(18.0);
                heading(ui, "Zuletzt verwendet");
                if self.recent.is_empty() {
                    ui.label(RichText::new("Hier erscheinen Dateien, die du zuletzt geöffnet hast.").color(DIM));
                }
                ui.spacing_mut().item_spacing.y = 0.0;
                for e in self.recent.clone() {
                    let (rect, r) = self.tile(ui, vec2(ui.available_width(), 34.0), &e.path);
                    let icon = Rect::from_center_size(pos2(rect.left() + 20.0, rect.center().y), Vec2::splat(18.0));
                    self.paint_icon(ui, &e, icon, false);
                    let w = rect.width();
                    let col = |from: f32, to: f32| {
                        Rect::from_min_max(pos2(rect.left() + from, rect.top()), pos2(rect.left() + to, rect.bottom()))
                    };
                    text_in(ui, col(38.0, w * 0.45), e.label(self.cfg.show_ext), body(13.0), TEXT, Align::Min);
                    text_in(ui, col(w * 0.45 + 12.0, w * 0.45 + 130.0), &model::date(e.modified), body(12.5), DIM, Align::Min);
                    let dir = e.path.parent().map(|p| p.display().to_string()).unwrap_or_default();
                    text_in(ui, col(w * 0.45 + 142.0, w - 8.0), &dir, body(12.5), DIM, Align::Min);
                    if r.double_clicked() {
                        self.act(Action::Open(vec![e.path.clone()]));
                    }
                    Popup::context_menu(&r).show(|ui| {
                        ui.set_width(250.0);
                        if menu_item(ui, '\u{E8E5}', "Öffnen", "", true) {
                            self.act(Action::Open(vec![e.path.clone()]));
                        }
                        if menu_item(ui, '\u{E7AC}', "Öffnen mit …", "", true) {
                            self.act(Action::OpenWith(e.path.clone()));
                        }
                        if let Some(dir) = e.path.parent()
                            && menu_item(ui, '\u{E838}', "Dateipfad öffnen", "", true)
                        {
                            self.act(Action::Go(Location::Dir(dir.into())));
                        }
                        if menu_item(ui, '\u{E8C8}', "Als Pfad kopieren", "", true) {
                            self.act(Action::CopyPath(vec![e.path.clone()]));
                        }
                        if menu_item(ui, '\u{E946}', "Eigenschaften", "", true) {
                            self.act(Action::Properties(vec![e.path.clone()]));
                        }
                    });
                }
            });
        });
    }

    fn pc_page(&mut self, ui: &mut Ui) {
        ScrollArea::vertical().id_salt("pc").auto_shrink(false).show(ui, |ui| {
            Frame::new().inner_margin(Margin::symmetric(18, 10)).show(ui, |ui| {
                heading(ui, "Geräte und Laufwerke");
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                    for d in self.drives.clone() {
                        let (rect, r) = self.tile(ui, vec2(300.0, 78.0), &d.root);
                        let icon = Rect::from_center_size(pos2(rect.left() + 38.0, rect.center().y), Vec2::splat(54.0));
                        ui.painter().image(self.tex.drive.id(), icon, UV, Color32::WHITE);
                        let left = rect.left() + 76.0;
                        let line = |y: f32| Rect::from_min_size(pos2(left, rect.top() + y), vec2(rect.right() - 12.0 - left, 18.0));
                        text_in(ui, line(10.0), &d.name, body(13.5), TEXT, Align::Min);
                        if d.total > 0 {
                            let bar = line(32.0).with_max_y(rect.top() + 44.0);
                            let used = 1.0 - d.free as f32 / d.total as f32;
                            ui.painter().rect_filled(bar, 3.0, FIELD);
                            let fill = bar.with_max_x(bar.left() + bar.width() * used);
                            ui.painter().rect_filled(fill, 3.0, if used > 0.9 { EMBER } else { EMBER_DEEP });
                            let text = format!("{} frei von {}", model::size_short(d.free), model::size_short(d.total));
                            text_in(ui, line(49.0), &text, body(12.0), DIM, Align::Min);
                        }
                        self.drop_targets.push((rect, d.root.clone()));
                        if r.double_clicked() {
                            self.act(Action::Go(Location::Dir(d.root.clone())));
                        } else if r.middle_clicked() {
                            self.act(Action::GoNewTab(Location::Dir(d.root.clone())));
                        }
                        self.folder_menu(&r, &d.root, false);
                    }
                });
            });
        });
    }

    /// Auswählbare Kachel auf den Übersichtsseiten.
    fn tile(&mut self, ui: &mut Ui, size: Vec2, path: &Path) -> (Rect, Response) {
        let (rect, r) = ui.allocate_exact_size(size, Sense::click());
        if r.clicked() || r.secondary_clicked() {
            self.tile_sel = Some(path.into());
        }
        if self.drop_hover.as_deref() == Some(path) {
            ui.painter().rect(rect, 6.0, SELECTED, Stroke::new(1.0, EMBER), StrokeKind::Inside);
        } else if self.tile_sel.as_deref() == Some(path) {
            ui.painter().rect_filled(rect, 6.0, SELECTED);
        } else if r.hovered() {
            ui.painter().rect_filled(rect, 6.0, HOVER);
        }
        (rect, r)
    }

    // ------------------------------------------------------------ Detailbereich

    pub fn details_pane(&mut self, ui: &mut Ui) {
        let tab = self.tab();
        let count = tab.sel.len();
        let entry = match (count, &self.tile_sel) {
            (1, _) => tab.sel.first().and_then(|&i| tab.entries.get(i)).cloned(),
            (0, Some(p)) => self.recent.iter().find(|e| e.path == *p).cloned(),
            _ => None,
        };
        let Some(e) = entry else {
            let loc = tab.loc.clone();
            let total: u64 = tab.sel.iter().filter_map(|&i| tab.entries.get(i)).map(|e| e.size).sum();
            let n = tab.entries.len();
            let (title, info) = if count > 1 {
                (format!("{} ausgewählt", model::count(count)), format!("Dateien zusammen: {}", model::size_short(total)))
            } else if loc.dir().is_some() {
                (self.title(&loc), model::count(n))
            } else {
                (self.title(&loc), String::new())
            };
            // Der Bildlaufbereich hält die Breite fest; sonst wächst der Detailbereich mit dem Text.
            ScrollArea::vertical().id_salt("details leer").auto_shrink(false).show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(96.0), Sense::hover());
                    let tex = if loc.dir().is_some() { &self.tex.folder } else { &self.tex.logo };
                    ui.painter().image(tex.id(), rect, UV, Color32::WHITE);
                    ui.add_space(8.0);
                    ui.label(RichText::new(title).font(semibold(15.0)));
                    ui.label(RichText::new(info).color(DIM));
                    ui.add_space(10.0);
                    ui.label(RichText::new("Wähle eine Datei aus, um Vorschau und Details zu sehen.").color(DIM).size(12.5));
                });
            });
            return;
        };
        ScrollArea::vertical().id_salt("details scroll").auto_shrink(false).show(ui, |ui| {
            let w = ui.available_width(); // erst hier, ohne Bildlaufleiste
            let side = w.min(256.0);
            let (rect, _) = ui.allocate_exact_size(vec2(w, side), Sense::hover());
            self.paint_icon(ui, &e, Rect::from_center_size(rect.center(), Vec2::splat(side)), false);
            ui.add_space(10.0);
            ui.add(Label::new(RichText::new(e.label(self.cfg.show_ext)).font(semibold(15.0))).wrap());
            ui.add_space(8.0);
            let mut line = |k: &str, v: String| {
                ui.label(RichText::new(k).size(12.0).color(DIM));
                ui.add(Label::new(RichText::new(v).size(13.0)).wrap().selectable(true));
                ui.add_space(5.0);
            };
            line("Typ", e.kind.to_string());
            if !e.is_dir {
                line("Größe", model::size_long(e.size));
            }
            line("Geändert", model::date(e.modified));
            line("Erstellt", model::date(e.created));
            line("Speicherort", e.path.parent().map(|p| p.display().to_string()).unwrap_or_default());
            if e.offline {
                line("Verfügbarkeit", "Nur online (Cloud)".into());
            }
        });
    }
}

fn heading(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(semibold(14.5)));
    ui.add_space(6.0);
}
