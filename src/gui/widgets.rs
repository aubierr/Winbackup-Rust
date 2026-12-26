//! Petits éléments partagés par les onglets et les fenêtres.

use crate::appver::Mark;
use crate::style;
use crate::util::Level;
use eframe::egui::{self, Color32, RichText};

/// Espace entre deux cartes
pub(super) const GAP: f32 = 8.0;

/// Répartit une liste en `n` colonnes (lecture de haut en bas), une seule si la place manque.
pub(super) fn in_columns<T>(ui: &mut egui::Ui, n: usize, items: &mut [T], mut f: impl FnMut(&mut egui::Ui, &mut T)) {
    let n = n.clamp(1, (ui.available_width() / 220.0).max(1.0) as usize);
    let per = items.len().div_ceil(n).max(1);
    if n == 1 {
        items.iter_mut().for_each(|it| f(ui, it));
        return;
    }
    ui.columns(n, |cols| {
        for (col, chunk) in cols.iter_mut().zip(items.chunks_mut(per)) {
            chunk.iter_mut().for_each(|it| f(col, it));
        }
    });
}

/// Interrupteurs simples (valeur, libellé, info-bulle) en colonnes.
pub(super) fn switches(ui: &mut egui::Ui, dark: bool, n: usize, items: &mut [(&mut bool, &str, &str)]) {
    in_columns(ui, n, items, |ui, (on, label, tip)| {
        let r = style::switch(ui, dark, on, label, "", true);
        if !tip.is_empty() {
            r.on_hover_text(*tip);
        }
    });
}

/// Nombre avec séparateur de milliers (espace fine insécable) : 153 262.
pub(super) fn group_digits(n: u64) -> String {
    let d = n.to_string();
    let mut out = String::new();
    for (i, c) in d.chars().enumerate() {
        if i > 0 && (d.len() - i).is_multiple_of(3) {
            out.push('\u{202F}');
        }
        out.push(c);
    }
    out
}

/// Temps restant lisible, arrondi (évite un affichage qui saute à chaque image).
pub(super) fn remaining(total: u64, done: u64, speed: f64) -> Option<String> {
    if total == 0 || done >= total || speed < 1.0 {
        return None;
    }
    let s = ((total - done) as f64 / speed).ceil() as u64;
    Some(if s < 60 {
        "moins d'une minute".into()
    } else if s < 3600 {
        format!("{} min", s.div_ceil(60))
    } else {
        format!("{} h {:02} min", s / 3600, (s % 3600).div_ceil(60).min(59))
    })
}

/// Rappel : la réinstallation des imprimantes IP demande les droits administrateur.
pub(super) fn admin_hint(ui: &mut egui::Ui, dark: bool) {
    if crate::util::is_admin() {
        return;
    }
    ui.add_space(2.0);
    ui.label(RichText::new("Sans droits administrateur : imprimantes IP non réinstallées").size(11.5).color(style::palette(dark).weak))
        .on_hover_text("Clic droit sur winbackup.exe → Exécuter en tant qu'administrateur");
}

/// Consigne affichée après l'ouverture d'une page interne de navigateur.
pub(super) fn paste_hint(ui: &mut egui::Ui, dark: bool, hint: &Option<String>) {
    if let Some(h) = hint {
        ui.add_space(6.0);
        style::notice(ui, dark, style::icon::INFO, style::ACCENT, h.as_str());
    }
}

/// Ouvre une page web dans le navigateur par défaut ; à défaut, copie son adresse.
pub(super) fn open_web(ctx: &egui::Context, url: &str) {
    if !crate::util::shell_open(url, None) {
        ctx.copy_text(url.to_string());
    }
}

/// Icône et couleur d'un état de version.
pub(super) fn mark_icon(m: Mark, dark: bool) -> (char, Color32) {
    match m {
        Mark::Good => (style::icon::CHECK, style::OK),
        Mark::Update => (style::icon::UPDATE, style::WARN),
        Mark::Newer => (style::icon::WARNING, style::WARN),
        Mark::Missing => (style::icon::WARNING, style::ERR),
        Mark::Unknown => (style::icon::INFO, style::palette(dark).weak),
        Mark::Checking => (style::icon::SYNC, style::palette(dark).weak),
    }
}

pub(super) fn level_color(l: Level, dark: bool) -> Color32 {
    match (l, dark) {
        (Level::Info, true) => Color32::from_rgb(190, 197, 210),
        (Level::Info, false) => Color32::from_rgb(60, 66, 80),
        (Level::Warn, _) => style::WARN,
        (Level::Error, _) => style::ERR,
    }
}

#[cfg(test)]
mod tests {
    use super::remaining;

    #[test]
    fn remaining_time_text() {
        assert_eq!(remaining(0, 0, 100.0), None);
        assert_eq!(remaining(1000, 1000, 100.0), None);
        assert_eq!(remaining(1000, 0, 100.0).as_deref(), Some("moins d'une minute"));
        assert_eq!(remaining(100 * 90, 0, 100.0).as_deref(), Some("2 min"));
        assert_eq!(remaining(100 * 3700, 0, 100.0).as_deref(), Some("1 h 02 min"));
    }
}
