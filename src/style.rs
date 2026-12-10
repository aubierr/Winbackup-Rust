//! Habillage : palette, polices système (Segoe UI + icônes Segoe MDL2, chargées à l'exécution),
//! cartes, interrupteurs, boutons. Rien n'est embarqué dans l'exécutable.

use eframe::egui::{
    self, epaint::CornerRadius, Color32, FontData, FontDefinitions, FontFamily, FontId, Margin, Response, RichText, Sense, Stroke, TextStyle, Theme, Ui, Vec2,
};
use std::sync::Arc;

pub const ACCENT: Color32 = Color32::from_rgb(79, 140, 255);
pub const OK: Color32 = Color32::from_rgb(52, 190, 120);
pub const WARN: Color32 = Color32::from_rgb(235, 170, 50);
pub const ERR: Color32 = Color32::from_rgb(235, 90, 90);

/// Icônes Segoe MDL2 Assets (présente sous Windows 10/11).
pub mod icon {
    pub const BACKUP: char = '\u{E74E}';
    pub const RESTORE: char = '\u{E81C}';
    pub const SETTINGS: char = '\u{E713}';
    pub const SEARCH: char = '\u{E721}';
    pub const FOLDER: char = '\u{E838}';
    pub const ADD: char = '\u{E710}';
    pub const CANCEL: char = '\u{E711}';
    pub const SUN: char = '\u{E706}';
    pub const MOON: char = '\u{E708}';
    pub const CHECK: char = '\u{E73E}';
    pub const WARNING: char = '\u{E7BA}';
    pub const REPORT: char = '\u{E8A5}';
    pub const APPS: char = '\u{E71D}';
    pub const SYSTEM: char = '\u{E770}';
    pub const REMOVE: char = '\u{E74D}';
    pub const SAVE: char = '\u{E74E}';
    pub const SYNC: char = '\u{E895}';
    pub const INFO: char = '\u{E946}';
    pub const UPDATE: char = '\u{E896}';
}

pub fn icons() -> FontFamily {
    FontFamily::Name("icons".into())
}

pub struct Palette {
    pub bg: Color32,
    pub sidebar: Color32,
    pub card: Color32,
    pub card_stroke: Color32,
    pub text: Color32,
    pub weak: Color32,
    pub field: Color32,
}

pub fn palette(dark: bool) -> Palette {
    if dark {
        Palette {
            bg: Color32::from_rgb(20, 22, 27),
            sidebar: Color32::from_rgb(15, 17, 21),
            card: Color32::from_rgb(29, 32, 40),
            card_stroke: Color32::from_rgb(45, 50, 61),
            text: Color32::from_rgb(232, 235, 241),
            weak: Color32::from_rgb(140, 148, 163),
            field: Color32::from_rgb(20, 22, 27),
        }
    } else {
        Palette {
            bg: Color32::from_rgb(243, 245, 249),
            sidebar: Color32::from_rgb(232, 236, 243),
            card: Color32::WHITE,
            card_stroke: Color32::from_rgb(222, 227, 236),
            text: Color32::from_rgb(28, 32, 41),
            weak: Color32::from_rgb(110, 119, 135),
            field: Color32::from_rgb(246, 248, 251),
        }
    }
}

fn load_system_fonts(ctx: &egui::Context) {
    let dir = std::env::var_os("WINDIR").map(std::path::PathBuf::from).unwrap_or_else(|| "C:\\Windows".into()).join("Fonts");
    let mut fonts = FontDefinitions::default();
    let read = |name: &str| std::fs::read(dir.join(name)).ok();
    if let Some(b) = read("segoeui.ttf") {
        fonts.font_data.insert("segoe".into(), Arc::new(FontData::from_owned(b)));
        fonts.families.get_mut(&FontFamily::Proportional).unwrap().insert(0, "segoe".into());
    }
    let icon_font = read("segmdl2.ttf").or_else(|| read("SegoeIcons.ttf"));
    if let Some(b) = icon_font {
        fonts.font_data.insert("mdl2".into(), Arc::new(FontData::from_owned(b)));
        fonts.families.insert(icons(), vec!["mdl2".into()]);
    } else {
        fonts.families.insert(icons(), vec![]);
    }
    ctx.set_fonts(fonts);
}

fn style_for(dark: bool, s: &mut egui::Style) {
    let p = palette(dark);
    s.text_styles = [
        (TextStyle::Small, FontId::new(11.5, FontFamily::Proportional)),
        (TextStyle::Body, FontId::new(14.0, FontFamily::Proportional)),
        (TextStyle::Button, FontId::new(14.0, FontFamily::Proportional)),
        (TextStyle::Heading, FontId::new(24.0, FontFamily::Proportional)),
        (TextStyle::Monospace, FontId::new(12.0, FontFamily::Monospace)),
    ]
    .into();
    s.spacing.item_spacing = Vec2::new(8.0, 5.0);
    s.spacing.button_padding = Vec2::new(14.0, 7.0);
    s.spacing.interact_size.y = 30.0;
    s.spacing.scroll.bar_width = 8.0;
    let r = CornerRadius::same(8);
    let v = &mut s.visuals;
    v.dark_mode = dark;
    v.override_text_color = Some(p.text);
    v.panel_fill = p.bg;
    v.window_fill = p.card;
    v.extreme_bg_color = p.field;
    v.faint_bg_color = p.card;
    v.selection.bg_fill = ACCENT.gamma_multiply(if dark { 0.55 } else { 0.35 });
    v.selection.stroke = Stroke::new(1.0, ACCENT);
    v.hyperlink_color = ACCENT;
    let (inactive, hovered, active) = if dark {
        (Color32::from_rgb(40, 45, 56), Color32::from_rgb(52, 58, 72), Color32::from_rgb(62, 70, 88))
    } else {
        (Color32::from_rgb(232, 236, 243), Color32::from_rgb(220, 226, 237), Color32::from_rgb(206, 214, 229))
    };
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.card_stroke);
    v.widgets.noninteractive.corner_radius = r;
    for (w, fill) in [(&mut v.widgets.inactive, inactive), (&mut v.widgets.hovered, hovered), (&mut v.widgets.active, active)] {
        w.bg_fill = fill;
        w.weak_bg_fill = fill;
        w.corner_radius = r;
        w.bg_stroke = Stroke::NONE;
        w.fg_stroke = Stroke::new(1.0, p.text);
    }
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT.gamma_multiply(0.6));
    v.widgets.open.corner_radius = r;
    v.window_corner_radius = CornerRadius::same(12);
}

pub fn install(ctx: &egui::Context, dark: bool) {
    load_system_fonts(ctx);
    ctx.set_theme(if dark { egui::ThemePreference::Dark } else { egui::ThemePreference::Light });
    ctx.style_mut_of(Theme::Dark, |s| style_for(true, s));
    ctx.style_mut_of(Theme::Light, |s| style_for(false, s));
}

pub fn set_dark(ctx: &egui::Context, dark: bool) {
    ctx.set_theme(if dark { egui::ThemePreference::Dark } else { egui::ThemePreference::Light });
}

/// Poignée de la fenêtre native (0 si inconnue).
pub fn window_handle(w: &impl raw_window_handle::HasWindowHandle) -> isize {
    match w.window_handle().map(|h| h.as_raw()) {
        Ok(raw_window_handle::RawWindowHandle::Win32(h)) => h.hwnd.get(),
        _ => 0,
    }
}

/// Barre de titre Windows aux couleurs du thème de l'application, quels que soient le thème de Windows et l'option
/// « couleur d'accentuation sur les barres de titre ». Mode sombre (Windows 10 et 11) ; fond et texte de la barre
/// (Windows 11 seulement, ignoré ailleurs).
pub fn paint_title_bar(hwnd: isize, dark: bool) {
    use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE};
    use windows_sys::Win32::UI::WindowsAndMessaging::{SetWindowPos, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER};
    if hwnd == 0 {
        return;
    }
    let p = palette(dark);
    // COLORREF : 0x00BBGGRR
    let colorref = |c: Color32| u32::from(c.r()) | u32::from(c.g()) << 8 | u32::from(c.b()) << 16;
    let h = hwnd as windows_sys::Win32::Foundation::HWND;
    let set = |attr: i32, v: u32| unsafe { DwmSetWindowAttribute(h, attr as u32, &v as *const u32 as *const _, 4) };
    set(DWMWA_USE_IMMERSIVE_DARK_MODE, dark as u32);
    set(DWMWA_CAPTION_COLOR, colorref(p.sidebar));
    set(DWMWA_TEXT_COLOR, colorref(p.text));
    // Redessine la barre tout de suite (sinon elle garde parfois ses anciennes couleurs jusqu'au prochain clic)
    unsafe { SetWindowPos(h, std::ptr::null_mut(), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED) };
}

// ───────────── Composants ─────────────

pub fn icon_text(c: char, size: f32) -> RichText {
    RichText::new(c.to_string()).family(icons()).size(size)
}

/// Carte : cadre arrondi avec titre et icône.
pub fn card<R>(ui: &mut Ui, dark: bool, icon: Option<char>, title: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    let p = palette(dark);
    egui::Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(1.0, p.card_stroke))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if let Some(c) = icon {
                    ui.label(icon_text(c, 15.0).color(ACCENT));
                }
                ui.label(RichText::new(title).strong().size(14.5));
            });
            ui.add_space(2.0);
            add(ui)
        })
        .inner
}

/// Carte sur une seule ligne : titre suivi du contenu (champ + bouton…), sans ligne d'en-tête séparée.
pub fn card_row<R>(ui: &mut Ui, dark: bool, icon: char, title: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    let p = palette(dark);
    egui::Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(1.0, p.card_stroke))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(14, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(icon_text(icon, 15.0).color(ACCENT));
                ui.label(RichText::new(title).strong().size(14.5));
                ui.add_space(6.0);
                add(ui)
            })
            .inner
        })
        .inner
}

/// Interrupteur avec libellé ; toute la ligne est cliquable. `right` : texte discret aligné à droite.
pub fn switch(ui: &mut Ui, dark: bool, on: &mut bool, label: &str, right: &str, enabled: bool) -> Response {
    switch_marked(ui, dark, on, label, right, None, enabled)
}

/// Comme `switch`, avec une icône d'état colorée en bout de ligne.
pub fn switch_marked(ui: &mut Ui, dark: bool, on: &mut bool, label: &str, right: &str, mark: Option<(char, Color32)>, enabled: bool) -> Response {
    let p = palette(dark);
    let h = 22.0;
    let (rect, mut resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), h), if enabled { Sense::click() } else { Sense::hover() });
    if enabled && resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool_responsive(resp.id, *on);
    let sw = Vec2::new(34.0, 18.0);
    let sw_rect = egui::Rect::from_min_size(egui::pos2(rect.left(), rect.center().y - sw.y / 2.0), sw);
    let off_col = if dark { Color32::from_rgb(58, 64, 79) } else { Color32::from_rgb(196, 203, 217) };
    let mut col = lerp_color(off_col, ACCENT, t);
    if !enabled {
        col = col.gamma_multiply(0.4);
    }
    if resp.hovered() && enabled {
        col = col.gamma_multiply(1.12);
    }
    ui.painter().rect_filled(sw_rect, CornerRadius::same(9), col);
    let cx = egui::lerp((sw_rect.left() + 9.0)..=(sw_rect.right() - 9.0), t);
    ui.painter().circle_filled(egui::pos2(cx, sw_rect.center().y), 6.5, Color32::WHITE);
    let tc = if enabled { p.text } else { p.weak };
    let galley_pos = egui::pos2(sw_rect.right() + 10.0, rect.center().y);
    ui.painter().text(galley_pos, egui::Align2::LEFT_CENTER, label, FontId::proportional(14.0), tc);
    let mut right_x = rect.right();
    if let Some((c, color)) = mark {
        ui.painter().text(egui::pos2(right_x, rect.center().y), egui::Align2::RIGHT_CENTER, c, FontId::new(13.0, icons()), color);
        right_x -= 20.0;
    }
    if !right.is_empty() {
        ui.painter().text(egui::pos2(right_x, rect.center().y), egui::Align2::RIGHT_CENTER, right, FontId::proportional(12.5), p.weak);
    }
    resp
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t) as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

pub fn primary_button(ui: &mut Ui, ic: char, text: &str) -> Response {
    let mut job = egui::text::LayoutJob::default();
    let color = Color32::WHITE;
    job.append(&ic.to_string(), 0.0, egui::TextFormat { font_id: FontId::new(15.0, icons()), color, ..Default::default() });
    job.append(&format!("  {text}"), 0.0, egui::TextFormat { font_id: FontId::proportional(14.5), color, ..Default::default() });
    ui.add(egui::Button::new(job).fill(ACCENT).corner_radius(CornerRadius::same(9)).min_size(Vec2::new(0.0, 36.0)))
}

/// Bouton secondaire avec icône (l'icône utilise la police MDL2, le texte la police normale).
pub fn icon_button(ui: &mut Ui, ic: char, text: &str) -> Response {
    let mut job = egui::text::LayoutJob::default();
    let color = ui.visuals().text_color();
    job.append(&ic.to_string(), 0.0, egui::TextFormat { font_id: FontId::new(14.0, icons()), color, ..Default::default() });
    job.append(&format!("  {text}"), 0.0, egui::TextFormat { font_id: FontId::proportional(14.0), color, ..Default::default() });
    ui.add(egui::Button::new(job).min_size(Vec2::new(0.0, 36.0)))
}

/// Bouton avec icône sur toute la largeur disponible, contenu aligné à gauche (boutons du bas de la barre latérale).
pub fn icon_button_full(ui: &mut Ui, ic: char, text: &str) -> Response {
    let mut job = egui::text::LayoutJob::default();
    let color = ui.visuals().text_color();
    job.append(&ic.to_string(), 0.0, egui::TextFormat { font_id: FontId::new(14.0, icons()), color, ..Default::default() });
    job.append(&format!("  {text}"), 0.0, egui::TextFormat { font_id: FontId::proportional(14.0), color, ..Default::default() });
    // Espace extensible à droite : le texte reste à gauche quelle que soit la largeur
    ui.add(egui::Button::new(job).right_text("").min_size(Vec2::new(ui.available_width(), 36.0)))
}

/// Pastille de statut colorée.
pub fn chip(ui: &mut Ui, text: &str, color: Color32) {
    egui::Frame::new().fill(color.gamma_multiply(0.18)).corner_radius(CornerRadius::same(20)).inner_margin(Margin::symmetric(10, 3)).show(ui, |ui| {
        ui.label(RichText::new(text).color(color).size(12.5).strong());
    });
}

// ───────────── Fenêtres (dialogues) ─────────────

/// En-tête d'une fenêtre : pastille d'icône colorée, titre, sous-titre.
pub struct DialogHead<'a> {
    pub icon: char,
    pub tone: Color32,
    pub title: &'a str,
    pub subtitle: &'a str,
}

/// Fenêtre modale commune à toute l'application : carte arrondie et ombrée sur fond assombri,
/// en-tête, contenu. Les boutons se placent avec [`dialog_buttons`].
pub fn dialog<R>(ctx: &egui::Context, id: &str, dark: bool, head: DialogHead, width: f32, body: impl FnOnce(&mut Ui) -> R) -> egui::ModalResponse<R> {
    let p = palette(dark);
    let frame = egui::Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(1.0, p.card_stroke))
        .corner_radius(CornerRadius::same(16))
        .inner_margin(Margin::same(22))
        .shadow(egui::epaint::Shadow { offset: [0, 10], blur: 36, spread: 0, color: Color32::from_black_alpha(if dark { 150 } else { 60 }) });
    egui::Modal::new(egui::Id::unique(id)).frame(frame).backdrop_color(Color32::from_black_alpha(if dark { 150 } else { 90 })).show(ctx, |ui| {
        ui.set_width(width);
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(42.0), Sense::hover());
            ui.painter().rect_filled(rect, CornerRadius::same(12), head.tone.gamma_multiply(if dark { 0.2 } else { 0.14 }));
            ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, head.icon, FontId::new(20.0, icons()), head.tone);
            ui.add_space(4.0);
            ui.vertical(|ui| {
                ui.add_space(1.0);
                ui.label(RichText::new(head.title).size(18.0).strong());
                if !head.subtitle.is_empty() {
                    ui.label(RichText::new(head.subtitle).size(12.5).color(p.weak));
                }
            });
        });
        ui.add_space(16.0);
        body(ui)
    })
}

/// Bas de fenêtre : séparation discrète puis boutons alignés à droite (le premier ajouté est le plus à droite).
pub fn dialog_buttons<R>(ui: &mut Ui, dark: bool, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.add_space(14.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::ZERO, palette(dark).card_stroke);
    ui.add_space(12.0);
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), add).inner
}

/// Champ numérique avec boutons − et + de part et d'autre. La valeur reste modifiable au clavier
/// (clic dans le champ) ; les boutons sont grisés aux limites de la plage.
pub fn stepper<T: egui::emath::Numeric>(ui: &mut Ui, value: &mut T, range: std::ops::RangeInclusive<T>) -> Response {
    let (lo, hi) = (range.start().to_f64(), range.end().to_f64());
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let size = Vec2::splat(30.0);
        let v = value.to_f64();
        let minus = ui.add_enabled(v > lo, egui::Button::new(RichText::new("−").size(16.0)).min_size(size)).on_hover_text("Diminuer");
        let mut field = ui.add_sized([48.0, 30.0], egui::DragValue::new(value).range(range).speed(0.05));
        let plus = ui.add_enabled(v < hi, egui::Button::new(RichText::new("+").size(16.0)).min_size(size)).on_hover_text("Augmenter");
        let step = if minus.clicked() {
            -1.0
        } else if plus.clicked() {
            1.0
        } else {
            0.0
        };
        if step != 0.0 {
            *value = T::from_f64((v + step).clamp(lo, hi));
            field.mark_changed();
        }
        field | minus | plus
    })
    .inner
}

/// Largeur d'une colonne de libellés, mesurée sur les libellés eux-mêmes : avec `label_row`, un libellé long
/// ne peut pas passer sous son champ (ce que faisait `egui::Grid`).
pub fn label_width(ui: &Ui, labels: &[&str]) -> f32 {
    labels
        .iter()
        .map(|l| egui::WidgetText::from(*l).into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, TextStyle::Body).size().x)
        .fold(0.0, f32::max)
        + 16.0
}

/// Ligne « libellé : champ », le libellé dans une colonne de largeur `width` (voir `label_width`).
pub fn label_row<R>(ui: &mut Ui, width: f32, label: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(Vec2::new(width, 30.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_width(width);
            ui.add(egui::Label::new(label).wrap_mode(egui::TextWrapMode::Extend));
        });
        add(ui)
    })
    .inner
}

/// Bouton secondaire sans icône, même hauteur que les autres.
pub fn plain_button(ui: &mut Ui, text: &str) -> Response {
    ui.add(egui::Button::new(RichText::new(text).size(14.0)).min_size(Vec2::new(90.0, 36.0)))
}

/// Encadré discret à l'intérieur d'une carte ou d'une fenêtre (chemin, liste, chiffre clé), sur toute la largeur.
pub fn field_frame<R>(ui: &mut Ui, dark: bool, margin: Margin, add: impl FnOnce(&mut Ui) -> R) -> R {
    let p = palette(dark);
    egui::Frame::new()
        .fill(p.field)
        .stroke(Stroke::new(1.0, p.card_stroke))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(margin)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// Encadré de chiffre clé : petit libellé, grande valeur colorée.
pub fn stat_tile(ui: &mut Ui, dark: bool, label: &str, value: &str, color: Color32) {
    let weak = palette(dark).weak;
    field_frame(ui, dark, Margin::symmetric(12, 9), |ui| {
        ui.label(RichText::new(label).size(11.5).color(weak));
        ui.label(RichText::new(value).size(19.0).strong().color(color));
    });
}

/// Encadré d'information coloré (avertissement, remarque) avec icône.
pub fn notice(ui: &mut Ui, dark: bool, ic: char, color: Color32, text: impl Into<egui::WidgetText>) {
    egui::Frame::new()
        .fill(color.gamma_multiply(if dark { 0.12 } else { 0.09 }))
        .stroke(Stroke::new(1.0, color.gamma_multiply(0.35)))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(12, 9))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                ui.label(icon_text(ic, 15.0).color(color));
                ui.add(egui::Label::new(text).wrap());
            });
        });
}

/// Barre fine de proportion (0..1).
pub fn thin_bar(ui: &mut Ui, dark: bool, rect: egui::Rect, frac: f32, color: Color32) {
    let track = if dark { Color32::from_rgb(40, 45, 56) } else { Color32::from_rgb(226, 231, 240) };
    ui.painter().rect_filled(rect, CornerRadius::same(3), track);
    if frac > 0.0 {
        let w = (rect.width() * frac.clamp(0.0, 1.0)).max(4.0);
        ui.painter().rect_filled(egui::Rect::from_min_size(rect.min, Vec2::new(w, rect.height())), CornerRadius::same(3), color);
    }
}
