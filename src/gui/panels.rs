//! Panneaux du bas : progression et journal.

use super::widgets::{level_color, remaining};
use super::window::PROGRESS_H;
use super::App;
use crate::style;
use crate::util::format_size;
use eframe::egui::{self, RichText};
use std::sync::atomic::Ordering::Relaxed;

/// Hauteur d'une ligne du journal (police à chasse fixe 12 + interligne)
pub(super) const LOG_LINE: f32 = 20.0;
/// Hauteur du journal (lignes visibles)
pub(super) const LOG_HEIGHT: f32 = 7.0 * LOG_LINE;

impl App {
    /// Progression de la sauvegarde ou de la restauration (hauteur fixe).
    pub(super) fn ui_progress(&mut self, ui: &mut egui::Ui) {
        let pal = style::palette(self.dark);
        ui.set_height(PROGRESS_H - 16.0);
        let sh = &self.shared;
        let done_b = sh.done_bytes.load(Relaxed);
        let (scanned_f, done_f, failed) = (sh.scanned_files.load(Relaxed), sh.done_files.load(Relaxed), sh.failed_files.load(Relaxed));
        let what = self.running.unwrap_or("");
        // Total de la barre : mesure complète (en parallèle de la copie) dès qu'elle est connue ;
        // avant, la dernière analyse, sinon le volume des fichiers déjà trouvés (premier chiffre disponible).
        let expected = sh.expected_bytes.load(Relaxed);
        let found_b = sh.scanned_bytes.load(Relaxed);
        let base = if expected > 0 {
            expected
        } else if self.estimate > 0 {
            self.estimate
        } else {
            found_b
        };
        let total = if base > 0 { base.max(found_b).max(done_b) } else { 0 };
        // Barre toujours présente (animée tant que le total n'est pas connu) : hauteur constante
        let frac = if total > 0 { (done_b as f32 / total as f32).clamp(0.0, 1.0) } else { 0.0 };
        let bar = egui::ProgressBar::new(frac).fill(style::ACCENT).desired_height(14.0).corner_radius(egui::CornerRadius::same(7));
        ui.add(if total > 0 { bar.show_percentage() } else { bar.animate(true) });
        ui.horizontal(|ui| {
            if total == 0 {
                ui.spinner();
            }
            ui.label(RichText::new(what).strong());
            ui.label(RichText::new(sh.current.lock().unwrap().clone()).color(pal.weak));
            if total > 0 {
                ui.label(RichText::new(format!("{done_f} / {scanned_f} fichiers")).color(pal.weak));
                ui.label(RichText::new(format!("{} / {}", format_size(done_b), format_size(total))).color(pal.weak));
            } else {
                ui.label(RichText::new(format!("{done_f} fichiers traités")).color(pal.weak));
                ui.label(RichText::new(format_size(done_b)).color(pal.weak));
            }
            if self.speed > 0.0 {
                ui.label(RichText::new(format!("{}/s", format_size(self.speed as u64))).color(style::ACCENT));
                // Temps restant seulement sur un total fiable (mesure complète ou analyse)
                if let Some(eta) = remaining(if expected > 0 || self.estimate > 0 { total } else { 0 }, done_b, self.speed) {
                    ui.label(RichText::new(format!("reste ≈ {eta}")).color(style::ACCENT));
                }
            }
            if failed > 0 {
                ui.label(RichText::new(format!("{failed} en échec")).color(style::ERR));
            }
        });
    }

    /// Journal, sur toute la largeur de la fenêtre (bouton Journal).
    pub(super) fn ui_journal(&mut self, ui: &mut egui::Ui) {
        let pal = style::palette(self.dark);
        let dark = self.dark;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Journal").strong());
            ui.label(RichText::new(format!("{} ligne(s)", self.log.len())).size(12.0).color(pal.weak));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(egui::Button::new(style::icon_text(style::icon::CANCEL, 12.0)).small().frame(false)).on_hover_text("Masquer").clicked() {
                    self.show_log = false;
                }
            });
        });
        egui::Frame::new().fill(pal.field).corner_radius(egui::CornerRadius::same(8)).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
            let row_h = ui.text_style_height(&egui::TextStyle::Monospace);
            egui::ScrollArea::vertical()
                .id_salt("log")
                .max_height(LOG_HEIGHT)
                .min_scrolled_height(LOG_HEIGHT)
                .stick_to_bottom(true)
                .auto_shrink([false, false])
                .show_rows(ui, row_h, self.log.len(), |ui, rows| {
                    ui.set_width(ui.available_width());
                    // Une ligne par entrée (hauteur fixe) : texte trop long tronqué, complet au survol
                    for (l, m) in &self.log[rows] {
                        ui.add(egui::Label::new(RichText::new(m).color(level_color(*l, dark)).monospace()).truncate());
                    }
                });
        });
    }
}
