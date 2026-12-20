//! Farben, Schriften und kleine wiederverwendbare Bedienelemente.

use std::sync::Arc;

use eframe::egui::text::{LayoutJob, TextFormat, TextWrapping};
use eframe::egui::*;

pub const CHROME: Color32 = Color32::from_rgb(0x16, 0x16, 0x18);
pub const BAR: Color32 = Color32::from_rgb(0x24, 0x24, 0x27);
pub const CONTENT: Color32 = Color32::from_rgb(0x1B, 0x1B, 0x1D);
pub const FIELD: Color32 = Color32::from_rgb(0x30, 0x30, 0x34);
pub const MENU: Color32 = Color32::from_rgb(0x2A, 0x2A, 0x2D);
pub const LINE: Color32 = Color32::from_rgb(0x3A, 0x3A, 0x3E);
pub const TEXT: Color32 = Color32::from_rgb(0xF3, 0xF3, 0xF4);
pub const DIM: Color32 = Color32::from_rgb(0xA6, 0xA6, 0xAC);
pub const DISABLED: Color32 = Color32::from_rgb(0x62, 0x62, 0x68);
/// Das glühende Rot aus dem Logo.
pub const EMBER: Color32 = Color32::from_rgb(0xFF, 0x3D, 0x26);
pub const EMBER_DEEP: Color32 = Color32::from_rgb(0xC4, 0x14, 0x0E);
pub const HOVER: Color32 = Color32::from_rgba_premultiplied(18, 18, 18, 18);
pub const SELECTED: Color32 = Color32::from_rgb(0x52, 0x1D, 0x18);
pub const SELECTED_HOVER: Color32 = Color32::from_rgb(0x66, 0x24, 0x1D);

pub fn icon_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("icons".into()))
}

pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}

pub fn body(size: f32) -> FontId {
    FontId::proportional(size)
}

pub fn install(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    let dir = std::path::PathBuf::from(std::env::var_os("WINDIR").unwrap_or("C:\\Windows".into())).join("Fonts");
    let mut load = |name: &str, files: &[&str]| {
        for f in files {
            if let Ok(bytes) = std::fs::read(dir.join(f)) {
                fonts.font_data.insert(name.into(), Arc::new(FontData::from_owned(bytes)));
                return true;
            }
        }
        false
    };
    let has_ui = load("segoe", &["segoeui.ttf"]);
    let has_semi = load("segoe-semi", &["seguisb.ttf", "segoeuib.ttf"]);
    let has_icons = load("segoe-icons", &["SegoeIcons.ttf", "segmdl2.ttf"]);
    let mut base = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    if has_ui {
        base.insert(0, "segoe".into());
    }
    let with = |has: bool, name: &str| {
        let mut f = base.clone();
        if has {
            f.insert(0, name.into());
        }
        f
    };
    fonts.families.insert(FontFamily::Name("semibold".into()), with(has_semi, "segoe-semi"));
    fonts.families.insert(FontFamily::Name("icons".into()), with(has_icons, "segoe-icons"));
    fonts.families.insert(FontFamily::Proportional, base);
    ctx.set_fonts(fonts);

    ctx.set_theme(Theme::Dark);
    ctx.all_styles_mut(|s| {
        s.interaction.selectable_labels = false;
        s.interaction.tooltip_delay = 0.5;
        for (style, size) in [(TextStyle::Body, 13.5), (TextStyle::Button, 13.5), (TextStyle::Small, 12.0)] {
            s.text_styles.insert(style, body(size));
        }
        s.spacing.item_spacing = vec2(4.0, 4.0);
        s.spacing.menu_margin = Margin::same(5);
        s.spacing.button_padding = vec2(10.0, 6.0);
        s.spacing.scroll = style::ScrollStyle::floating();
        s.spacing.scroll.bar_width = 9.0;
        s.spacing.scroll.floating_allocated_width = 10.0;
        s.spacing.scroll.fade.strength = 0.0;
        s.scroll_animation = style::ScrollAnimation::duration(0.08);

        let v = &mut s.visuals;
        *v = Visuals::dark();
        v.panel_fill = CONTENT;
        v.window_fill = MENU;
        v.window_stroke = Stroke::new(1.0, LINE);
        v.menu_corner_radius = CornerRadius::same(8);
        v.window_corner_radius = CornerRadius::same(8);
        v.extreme_bg_color = Color32::from_rgb(0x12, 0x12, 0x13);
        v.hyperlink_color = EMBER;
        v.selection.bg_fill = EMBER_DEEP;
        v.selection.stroke = Stroke::new(1.0, EMBER);
        v.text_cursor.stroke = Stroke::new(1.5, EMBER);
        v.popup_shadow = Shadow { offset: [0, 6], blur: 18, spread: 0, color: Color32::from_black_alpha(140) };
        v.window_shadow = v.popup_shadow;
        let w = &mut v.widgets;
        w.noninteractive.fg_stroke.color = TEXT;
        w.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
        for s in [&mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
            s.corner_radius = CornerRadius::same(5);
            s.fg_stroke.color = TEXT;
            s.bg_stroke = Stroke::NONE;
            s.expansion = 0.0;
        }
        w.inactive.weak_bg_fill = Color32::TRANSPARENT;
        w.hovered.weak_bg_fill = HOVER;
        w.active.weak_bg_fill = HOVER;
        w.open.weak_bg_fill = HOVER;
    });
}

/// Text auf `rows` Zeilen begrenzt, mit "…" am Ende.
pub fn clipped(ui: &Ui, text: &str, font: FontId, color: Color32, width: f32, rows: usize, align: Align) -> Arc<Galley> {
    let mut job = LayoutJob::single_section(text.to_owned(), TextFormat::simple(font, color));
    job.wrap = TextWrapping { max_width: width.max(1.0), max_rows: rows, break_anywhere: rows == 1, overflow_character: Some('…') };
    job.halign = align;
    ui.painter().layout_job(job)
}

/// Einzeiliger Text, vertikal in `rect` zentriert.
pub fn text_in(ui: &Ui, rect: Rect, text: &str, font: FontId, color: Color32, align: Align) {
    let g = clipped(ui, text, font, color, rect.width(), 1, Align::Min);
    let x = match align {
        Align::Min => rect.left(),
        Align::Center => rect.center().x - g.size().x / 2.0,
        Align::Max => rect.right() - g.size().x,
    };
    ui.painter().galley(pos2(x, rect.center().y - g.size().y / 2.0), g, color);
}

pub fn glyph(ui: &Ui, center: Pos2, c: char, size: f32, color: Color32) {
    ui.painter().text(center, Align2::CENTER_CENTER, c, icon_font(size), color);
}

/// Flache Symbolschaltfläche.
pub fn icon_button(ui: &mut Ui, c: char, size: Vec2, enabled: bool, tip: &str) -> Response {
    let (rect, mut r) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    if enabled && r.hovered() {
        ui.painter().rect_filled(rect, 5.0, HOVER);
    }
    let color = match (enabled, r.is_pointer_button_down_on()) {
        (false, _) => DISABLED,
        (true, true) => DIM,
        _ => TEXT,
    };
    glyph(ui, rect.center(), c, 15.0, color);
    if !tip.is_empty() {
        r = r.on_hover_text(tip);
    }
    r
}

/// Schaltfläche mit Symbol, Text und Pfeil für die Befehlsleiste.
pub fn label_button(ui: &mut Ui, c: char, label: &str, arrow: bool) -> Response {
    let g = ui.painter().layout_no_wrap(label.to_owned(), body(13.0), TEXT);
    let w = 34.0 + g.size().x + if arrow { 24.0 } else { 10.0 };
    let (rect, r) = ui.allocate_exact_size(vec2(w, 34.0), Sense::click());
    if r.hovered() {
        ui.painter().rect_filled(rect, 5.0, HOVER);
    }
    glyph(ui, pos2(rect.left() + 18.0, rect.center().y), c, 15.0, EMBER);
    let h = g.size().y;
    ui.painter().galley(pos2(rect.left() + 32.0, rect.center().y - h / 2.0), g, TEXT);
    if arrow {
        glyph(ui, pos2(rect.right() - 13.0, rect.center().y + 1.0), '\u{E70D}', 9.0, DIM);
    }
    r
}

/// Menüzeile mit Symbol, Beschriftung und Tastenkürzel.
pub fn menu_item(ui: &mut Ui, c: char, label: &str, shortcut: &str, enabled: bool) -> bool {
    let w = ui.available_width();
    let (rect, r) = ui.allocate_exact_size(vec2(w, 30.0), if enabled { Sense::click() } else { Sense::hover() });
    if enabled && r.hovered() {
        ui.painter().rect_filled(rect, 5.0, HOVER);
    }
    let color = if enabled { TEXT } else { DISABLED };
    glyph(ui, pos2(rect.left() + 17.0, rect.center().y), c, 14.0, if enabled { EMBER } else { DISABLED });
    let text = Rect::from_min_max(pos2(rect.left() + 36.0, rect.top()), pos2(rect.right() - 8.0, rect.bottom()));
    text_in(ui, text, label, body(13.0), color, Align::Min);
    text_in(ui, text, shortcut, body(12.0), if enabled { DIM } else { DISABLED }, Align::Max);
    enabled && r.clicked()
}

/// Menüzeile mit Häkchen.
pub fn menu_check(ui: &mut Ui, on: bool, label: &str) -> bool {
    menu_item(ui, if on { '\u{E73E}' } else { ' ' }, label, "", true)
}

pub fn vline(ui: &mut Ui, height: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(9.0, height), Sense::hover());
    ui.painter().vline(rect.center().x, rect.y_range().shrink(6.0), Stroke::new(1.0, LINE));
}
