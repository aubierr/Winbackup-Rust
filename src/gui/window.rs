//! Taille, position et icône de la fenêtre : adaptées à l'écran, puis à la hauteur du contenu.

use super::App;
use eframe::egui;

/// Taille de la fenêtre au démarrage, en points (unités egui, mise à l'échelle Windows déjà déduite).
pub(super) struct Fit {
    pub(super) size: [f32; 2],
    pub(super) min_size: [f32; 2],
    pub(super) pos: Option<[f32; 2]>,
    /// Zone utile de l'écran (taille, origine) : la fenêtre y est recentrée une fois ajustée à son contenu
    pub(super) screen: Option<([f32; 2], [f32; 2])>,
    /// Échelle de l'interface : < 1 quand l'écran est trop petit pour la mise en page normale
    pub(super) zoom: f32,
}

/// Taille d'ouverture (points à l'échelle 1), avant l'ajustement de la hauteur au contenu des onglets.
/// Largeur : assez pour que chaque carte tienne sur deux colonnes (listes deux fois moins hautes).
pub(super) const BASE_SIZE: [f32; 2] = [1240.0, 780.0];
/// Échelle minimale : en dessous, le texte deviendrait illisible (on fait alors défiler)
pub(super) const MIN_ZOOM: f32 = 0.6;
/// Largeur du contenu (sans la barre latérale et les marges) : au-delà, il est centré
pub(super) const CONTENT_W: f32 = BASE_SIZE[0] - 180.0 - 36.0;
/// Hauteur fixe du panneau de progression (la fenêtre ne change pas de taille à chaque ligne)
pub(super) const PROGRESS_H: f32 = 56.0;
pub(super) const MIN_SIZE: [f32; 2] = [860.0, 480.0];
/// Marge pour la barre de titre et les bords (les tailles egui sont celles de l'intérieur de la fenêtre)
pub(super) const FRAME: [f32; 2] = [16.0, 40.0];

/// Zone utile = écran principal sans la barre des tâches.
pub(super) fn fit_to_screen() -> Fit {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::Graphics::Gdi::{GetDC, GetDeviceCaps, ReleaseDC, LOGPIXELSX};
    use windows_sys::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETWORKAREA};
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    let ok = unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut r as *mut _ as *mut _, 0) } != 0;
    let dpi = unsafe {
        let dc = GetDC(std::ptr::null_mut());
        let d = GetDeviceCaps(dc, LOGPIXELSX as i32);
        ReleaseDC(std::ptr::null_mut(), dc);
        d
    };
    let scale = if dpi > 0 { dpi as f32 / 96.0 } else { 1.0 };
    if !ok || r.right <= r.left || r.bottom <= r.top {
        return Fit { size: BASE_SIZE, min_size: MIN_SIZE, pos: None, screen: None, zoom: 1.0 };
    }
    let area = [(r.right - r.left) as f32 / scale, (r.bottom - r.top) as f32 / scale];
    // Écran moins large que la mise en page : tout est réduit d'autant (la hauteur est ajustée ensuite)
    let zoom = start_zoom(area);
    Fit { zoom, ..fit_in(area, [r.left as f32 / scale, r.top as f32 / scale], [BASE_SIZE[0] * zoom, BASE_SIZE[1] * zoom]) }
}

pub(super) fn start_zoom(area: [f32; 2]) -> f32 {
    ((area[0] - FRAME[0]) / BASE_SIZE[0]).clamp(MIN_ZOOM, 1.0)
}

/// Fenêtre de la taille voulue (le contenu), réduite si l'écran est plus petit, centrée dans la zone utile.
pub(super) fn fit_in(area: [f32; 2], origin: [f32; 2], want: [f32; 2]) -> Fit {
    let avail = [(area[0] - FRAME[0]).max(400.0), (area[1] - FRAME[1]).max(300.0)];
    let size = [want[0].min(avail[0]), want[1].min(avail[1])];
    let min_size = [MIN_SIZE[0].min(size[0]), MIN_SIZE[1].min(size[1])];
    let pos = [origin[0] + (area[0] - size[0] - FRAME[0]) / 2.0, origin[1] + (area[1] - size[1] - FRAME[1]) / 2.0];
    Fit { size, min_size, pos: Some([pos[0].max(origin[0]), pos[1].max(origin[1])]), screen: Some((area, origin)), zoom: 1.0 }
}

pub(super) fn load_icon() -> Option<egui::IconData> {
    // logo.ico contient une image PNG 256×256 : on la décode pour l'icône de fenêtre
    let ico = include_bytes!("../../assets/logo.ico");
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    let mut best: Option<(usize, usize)> = None;
    for i in 0..count {
        let e = &ico[6 + i * 16..6 + (i + 1) * 16];
        let size = u32::from_le_bytes([e[8], e[9], e[10], e[11]]) as usize;
        let off = u32::from_le_bytes([e[12], e[13], e[14], e[15]]) as usize;
        if ico.get(off..off + 4) == Some(&[0x89, b'P', b'N', b'G']) && best.is_none_or(|(_, s)| size > s) {
            best = Some((off, size));
        }
    }
    let (off, size) = best?;
    let mut reader = png::Decoder::new(std::io::Cursor::new(&ico[off..off + size])).read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return None;
    }
    buf.truncate(info.buffer_size());
    Some(egui::IconData { rgba: buf, width: info.width, height: info.height })
}

impl App {
    /// Fenêtre = mise en page (largeur fixe en points, hauteur `base_h` + panneaux du bas) à l'échelle choisie à
    /// l'ouverture. `center` : premier ajustement (choix de l'échelle, fenêtre centrée) ; sinon le haut reste en
    /// place (remontée seulement si le bas sortirait de l'écran).
    pub(super) fn apply_layout(&mut self, ctx: &egui::Context, bottom_h: f32, center: bool) {
        let delta = bottom_h - self.bottom_applied;
        self.bottom_applied = bottom_h;
        self.frames = 0;
        let Some((area, origin)) = self.screen else { return };
        if ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
            return;
        }
        let avail = [area[0] - FRAME[0], area[1] - FRAME[1]];
        // Points de l'écran (échelle 1) = points de l'interface × zoom
        let old = ctx.zoom_factor();
        // Taille du texte (zoom) choisie une seule fois, à l'ouverture : la mise en page + la bande de progression
        // doivent tenir dans la zone utile. Ensuite elle ne change plus.
        let z = if center { (avail[0] / BASE_SIZE[0]).min(avail[1] / (self.base_h + PROGRESS_H + bottom_h)).clamp(MIN_ZOOM, 1.0) } else { old };
        // Hauteur minimale = tout le contenu (la fenêtre ne peut pas être plus petite que ce qu'elle affiche)
        let min = [(BASE_SIZE[0] * z).min(avail[0]), ((self.base_h + bottom_h) * z).min(avail[1])];
        let size = if self.user_sized {
            // Taille choisie par l'utilisateur : seulement allongée ou raccourcie de la hauteur du panneau
            let Some(cur) = ctx.input(|i| i.viewport().inner_rect) else { return };
            [(cur.width() * old).max(min[0]), (cur.height() * old + delta * old).clamp(min[1], avail[1])]
        } else {
            min
        };
        self.expected = (!self.user_sized).then_some(size);
        let pos = if center {
            fit_in(area, origin, size).pos
        } else {
            ctx.input(|i| i.viewport().outer_rect).map(|r| {
                let (left, top) = (r.min.x * old, r.min.y * old);
                let limit = origin[1] + area[1];
                [left, if top + FRAME[1] + size[1] > limit { (limit - FRAME[1] - size[1]).max(origin[1]) } else { top }]
            })
        };
        if (z - old).abs() > 1e-4 {
            ctx.set_zoom_factor(z);
        }
        // Les commandes de fenêtre sont en points zoomés, convertis avec le zoom actuel (le nouveau ne s'applique
        // qu'à l'image suivante)
        let pts = |v: [f32; 2]| egui::vec2(v[0] / old, v[1] / old);
        ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(pts(min)));
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(pts(size)));
        if let Some(p) = pos {
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pts(p).to_pos2()));
        }
    }

    /// La fenêtre peut-elle encore grandir (sans dépasser l'écran) ?
    pub(super) fn can_grow(&self, ctx: &egui::Context, bottom_h: f32) -> bool {
        self.screen.is_some_and(|(area, _)| (self.base_h + bottom_h) * ctx.zoom_factor() < area[1] - FRAME[1])
    }
}

#[cfg(test)]
mod tests {
    use super::{fit_in, load_icon, start_zoom};

    #[test]
    fn window_icon_decodes() {
        let i = load_icon().expect("icône 256 px en PNG RGBA dans logo.ico");
        assert_eq!((i.width, i.height, i.rgba.len()), (256, 256, 256 * 256 * 4));
    }

    #[test]
    fn window_fits_the_screen() {
        // Portable 1366×768 (barre des tâches 40 px) : on ne dépasse pas la zone utile
        let f = fit_in([1366.0, 728.0], [0.0, 0.0], [1020.0, 900.0]);
        assert!(f.size[0] <= 1350.0 && f.size[1] <= 688.0, "{:?}", f.size);
        assert!(f.min_size[1] <= f.size[1]);
        // Grand écran : taille du contenu, pas plus, centrée
        let f = fit_in([1920.0, 1040.0], [0.0, 0.0], [1020.0, 700.0]);
        assert_eq!(f.size, [1020.0, 700.0]);
        let p = f.pos.unwrap();
        assert!((p[0] - (1920.0 - 16.0 - 1020.0) / 2.0).abs() < 1.0);
        // Écran étroit (1024×768) : interface réduite pour garder la mise en page sur deux colonnes
        assert!((start_zoom([1024.0, 728.0]) - 1008.0 / 1240.0).abs() < 0.001);
        assert_eq!(start_zoom([1920.0, 1040.0]), 1.0);
        assert_eq!(start_zoom([400.0, 300.0]), super::MIN_ZOOM);
        // Second écran à gauche (coordonnées négatives)
        let f = fit_in([1920.0, 1040.0], [-1920.0, 0.0], [1020.0, 700.0]);
        assert!(f.pos.unwrap()[0] < 0.0);
    }
}
