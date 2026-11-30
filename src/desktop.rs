//! Bureau Windows : taille et disposition des icônes, fond d'écran (interfaces COM de l'explorateur)
//! et calcul du placement des icônes.

use crate::util::wide;
use std::ffi::c_void;
use std::path::Path;
use std::ptr::{null, null_mut};
use windows_sys::core::GUID;
use windows_sys::Win32::System::Com::*;

pub const FWF_AUTOARRANGE: u32 = 0x1;
pub const FWF_SNAPTOGRID: u32 = 0x4;

// ───────────────────────── COM ─────────────────────────

/// Initialise COM pour le thread courant, le temps de vie de la valeur.
pub struct ComInit(bool);

impl ComInit {
    pub fn new() -> Self {
        // Déjà initialisé dans un autre mode : utilisable tel quel, mais ne pas libérer
        ComInit(unsafe { CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) } >= 0)
    }
}

impl Drop for ComInit {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

/// Appelle la méthode n° `$i` de la table virtuelle.
macro_rules! call {
    ($c:expr, $i:expr, ($($t:ty),*) $(, $a:expr)*) => {{
        let this = $c.0;
        let f: unsafe extern "system" fn(*mut c_void $(, $t)*) -> i32 = std::mem::transmute(*(*(this as *const *const *const c_void)).add($i));
        f(this $(, $a)*)
    }};
}
/// Pointeur d'interface COM, libéré automatiquement.
struct Com(*mut c_void);

impl Drop for Com {
    fn drop(&mut self) {
        unsafe { call!(self, 2, ()) };
    }
}

impl Com {
    fn new(hr: i32, p: *mut c_void) -> Option<Com> {
        (hr >= 0 && !p.is_null()).then_some(Com(p))
    }

    unsafe fn create(clsid: u128, ctx: CLSCTX, iid: u128) -> Option<Com> {
        let mut p = null_mut();
        let hr = CoCreateInstance(&GUID::from_u128(clsid), null_mut(), ctx, &GUID::from_u128(iid), &mut p);
        Com::new(hr, p)
    }

    unsafe fn query(&self, iid: u128) -> Option<Com> {
        let (id, mut p) = (GUID::from_u128(iid), null_mut());
        let hr = call!(self, 0, (*const GUID, *mut *mut c_void), &id, &mut p);
        Com::new(hr, p)
    }
}

// ───────────────── Vue du bureau (IFolderView2) ─────────────────

pub struct DesktopView(Com);

impl DesktopView {
    /// Nécessite un `ComInit` vivant sur ce thread.
    pub fn open() -> Option<DesktopView> {
        unsafe {
            // IShellWindows::FindWindowSW(bureau) → IShellBrowser → vue active → IFolderView2
            let sw = Com::create(0x9BA05972_F6A8_11CF_A442_00A0C90A8F39, CLSCTX_ALL, 0x85CB6900_4D95_11CF_960C_0080C7F4EE85)?;
            let loc: [u64; 3] = [3, 0, 0]; // VARIANT VT_I4 = CSIDL_DESKTOP
            let empty: [u64; 3] = [0; 3];
            let (mut hwnd, mut p) = (0i32, null_mut());
            let hr = call!(
                sw,
                15,
                (*const [u64; 3], *const [u64; 3], i32, *mut i32, i32, *mut *mut c_void),
                &loc,
                &empty,
                8, // SWC_DESKTOP
                &mut hwnd,
                1, // SWFO_NEEDDISPATCH
                &mut p
            );
            let sp = Com::new(hr, p)?.query(0x6D5140C1_7436_11CE_8034_00AA006009FA)?;
            let sid = GUID::from_u128(0x4C96BE40_915C_11CF_99D3_00AA004AE837); // SID_STopLevelBrowser
            let iid = GUID::from_u128(0x000214E2_0000_0000_C000_000000000046); // IShellBrowser
            let mut p = null_mut();
            let hr = call!(sp, 3, (*const GUID, *const GUID, *mut *mut c_void), &sid, &iid, &mut p);
            let browser = Com::new(hr, p)?;
            let mut p = null_mut();
            let hr = call!(browser, 15, (*mut *mut c_void), &mut p);
            Com::new(hr, p)?.query(0x1AF3A467_214F_4298_908E_06B03E0B39F9).map(DesktopView)
        }
    }

    /// Mode d'affichage et taille des icônes (petit 32, moyen 48, grand 96).
    pub fn size(&self) -> Option<(i32, i32)> {
        let (mut mode, mut size) = (0, 0);
        let hr = unsafe { call!(self.0, 36, (*mut i32, *mut i32), &mut mode, &mut size) };
        (hr >= 0 && size > 0).then_some((mode, size))
    }

    pub fn set_size(&self, mode: i32, size: i32) -> bool {
        unsafe { call!(self.0, 35, (i32, i32), mode, size) >= 0 }
    }

    pub fn flags(&self) -> Option<u32> {
        let mut f = 0;
        let hr = unsafe { call!(self.0, 25, (*mut u32), &mut f) };
        (hr >= 0).then_some(f)
    }

    /// Modifie l'organisation automatique et l'alignement sur la grille.
    pub fn set_arrange(&self, flags: u32) -> bool {
        unsafe { call!(self.0, 24, (u32, u32), FWF_AUTOARRANGE | FWF_SNAPTOGRID, flags) >= 0 }
    }
}

// ───────────────── Fond d'écran (IDesktopWallpaper) ─────────────────

pub struct Wallpaper(Com);

impl Wallpaper {
    /// Nécessite un `ComInit` vivant sur ce thread.
    pub fn open() -> Option<Wallpaper> {
        unsafe { Com::create(0xC2CF3110_460E_4FC1_B9D0_8A1C0C9CC4BD, CLSCTX_ALL, 0xB92B56A9_8B55_4E14_9A89_0199BBB6F93B).map(Wallpaper) }
    }

    /// Applique l'image à tous les écrans.
    pub fn set(&self, p: &Path) -> bool {
        let w = wide(p.as_os_str());
        unsafe { call!(self.0, 3, (*const u16, *const u16), null(), w.as_ptr()) >= 0 }
    }

    /// Ajustement : 0 centrer, 1 mosaïque, 2 étirer, 3 ajuster, 4 remplir, 5 étendre.
    pub fn position(&self) -> Option<i32> {
        let mut v = 0;
        let hr = unsafe { call!(self.0, 11, (*mut i32), &mut v) };
        (hr >= 0).then_some(v)
    }

    pub fn set_position(&self, v: i32) -> bool {
        unsafe { call!(self.0, 10, (i32), v) >= 0 }
    }

    pub fn color(&self) -> Option<u32> {
        let mut v = 0;
        let hr = unsafe { call!(self.0, 9, (*mut u32), &mut v) };
        (hr >= 0).then_some(v)
    }

    pub fn set_color(&self, v: u32) -> bool {
        unsafe { call!(self.0, 8, (u32), v) >= 0 }
    }
}

// ───────────────── Raccourcis (IShellLinkW) ─────────────────

/// Cible et arguments d'un raccourci `.lnk`, lu sans être résolu (cible vide : élément virtuel, application du
/// Store…). `None` si le fichier n'est pas un raccourci lisible. Nécessite un `ComInit` vivant sur ce thread.
pub fn shell_link(p: &Path) -> Option<(String, String)> {
    unsafe {
        // CLSID_ShellLink → IShellLinkW, puis IPersistFile::Load
        let link = Com::create(0x00021401_0000_0000_C000_000000000046, CLSCTX_INPROC_SERVER, 0x000214F9_0000_0000_C000_000000000046)?;
        let file = link.query(0x0000010B_0000_0000_C000_000000000046)?;
        let w = wide(p.as_os_str());
        if call!(file, 5, (*const u16, u32), w.as_ptr(), 0) < 0 {
            return None;
        }
        let text = |b: &[u16]| String::from_utf16_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())]);
        let mut buf = vec![0u16; 32768];
        // IShellLinkW::GetPath (S_FALSE et chaîne vide si la cible n'est pas un fichier)
        if call!(link, 3, (*mut u16, i32, *mut c_void, u32), buf.as_mut_ptr(), buf.len() as i32, null_mut(), 0) < 0 {
            return None;
        }
        let path = text(&buf);
        buf.fill(0);
        // IShellLinkW::GetArguments
        if call!(link, 10, (*mut u16, i32), buf.as_mut_ptr(), buf.len() as i32) < 0 {
            return None;
        }
        Some((path, text(&buf)))
    }
}

/// Extension d'après le contenu : Windows garde souvent le fond sous un nom sans extension.
pub fn image_ext(head: &[u8]) -> Option<&'static str> {
    match head {
        [0xFF, 0xD8, 0xFF, ..] => Some("jpg"),
        [0x89, b'P', b'N', b'G', ..] => Some("png"),
        [b'B', b'M', ..] => Some("bmp"),
        [b'G', b'I', b'F', b'8', ..] => Some("gif"),
        [b'I', b'I', 42, 0, ..] | [b'M', b'M', 0, 42, ..] => Some("tif"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("webp"),
        _ => None,
    }
}

// ───────────────── Placement des icônes ─────────────────

/// Zone de travail de l'écran principal (coordonnées de la liste) et pas de la grille.
#[derive(Clone, Copy, Debug)]
pub struct Grid {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
    pub cx: i32,
    pub cy: i32,
}

impl Grid {
    /// Cases de la grille, colonne par colonne, calées sur les icônes `refs`.
    fn cells(&self, refs: &[(i32, i32)]) -> Vec<(i32, i32)> {
        let usual = |v: Vec<i32>| v.iter().copied().max_by_key(|a| (v.iter().filter(|b| *b == a).count(), -*a)).unwrap_or(0);
        let ox = usual(refs.iter().map(|p| (p.0 - self.left).rem_euclid(self.cx)).collect());
        let oy = usual(refs.iter().map(|p| (p.1 - self.top).rem_euclid(self.cy)).collect());
        let mut v = Vec::new();
        let mut x = self.left + ox;
        // La position est celle du coin de l'image, centrée dans sa case
        while x + self.cx * 3 / 4 <= self.right {
            let mut y = self.top + oy;
            while y + self.cy * 9 / 10 <= self.bottom {
                v.push((x, y));
                y += self.cy;
            }
            x += self.cx;
        }
        v
    }

    fn overlap(&self, a: (i32, i32), b: (i32, i32)) -> bool {
        (a.0 - b.0).abs() * 2 < self.cx && (a.1 - b.1).abs() * 2 < self.cy
    }
}

/// Nouvelle position de chaque icône de `current` (`None` = ne pas bouger) et nombre d'icônes reconnues.
/// `exact` : même écran et même taille d'icônes, positions reprises telles quelles ; sinon calées sur
/// la grille sans chevauchement. Les icônes absentes de la sauvegarde vont après les autres.
pub fn layout(current: &[(String, i32, i32)], saved: &[(String, i32, i32)], grid: Grid, exact: bool) -> (Vec<Option<(i32, i32)>>, usize) {
    let mut out: Vec<Option<(i32, i32)>> = vec![None; current.len()];
    let mut used = vec![false; saved.len()];
    let (mut known, mut extra) = (Vec::new(), Vec::new());
    for (i, (name, _, _)) in current.iter().enumerate() {
        let low = name.to_lowercase();
        match (0..saved.len()).find(|&j| !used[j] && saved[j].0.to_lowercase() == low) {
            Some(j) => {
                used[j] = true;
                known.push((i, (saved[j].1, saved[j].2)));
            }
            None => extra.push(i),
        }
    }
    let n = known.len();
    if n == 0 {
        return (out, 0);
    }
    let refs: Vec<(i32, i32)> = if exact { known.iter().map(|k| k.1).collect() } else { current.iter().map(|c| (c.1, c.2)).collect() };
    let cells = grid.cells(&refs);
    let mut taken: Vec<(i32, i32)> = Vec::new();
    known.sort_by_key(|k| k.1);
    for (i, want) in known {
        let pos = if exact {
            want
        } else {
            cells
                .iter()
                .copied()
                .filter(|c| !taken.iter().any(|t| grid.overlap(*t, *c)))
                .min_by_key(|c| (c.0 - want.0).abs() as i64 + (c.1 - want.1).abs() as i64)
                .unwrap_or(want)
        };
        taken.push(pos);
        out[i] = Some(pos);
    }

    // Fin du bloc de gauche : dernière icône avant la première colonne entièrement vide
    // (une corbeille isolée à droite ne compte pas).
    let busy = |c: &(i32, i32), t: &[(i32, i32)]| t.iter().any(|p| grid.overlap(*p, *c));
    let (mut end, mut started) = (0, false);
    for col in cells.chunk_by(|a, b| a.0 == b.0) {
        let last = col.iter().rposition(|c| busy(c, &taken));
        let base = (col.as_ptr() as usize - cells.as_ptr() as usize) / std::mem::size_of::<(i32, i32)>();
        match last {
            Some(l) => {
                end = base + l + 1;
                started = true;
            }
            None if started => break,
            None => {}
        }
    }
    extra.sort_by_key(|&i| (current[i].1, current[i].2));
    // Plus de place à la suite : premières cases libres
    let mut order = cells[end.min(cells.len())..].iter().chain(&cells[..end.min(cells.len())]);
    for i in extra {
        let Some(c) = order.by_ref().find(|c| !busy(c, &taken)) else { break };
        taken.push(*c);
        out[i] = Some(*c);
    }
    (out, n)
}

#[cfg(test)]
mod tests {
    use super::*;

    const G: Grid = Grid { left: 0, top: 0, right: 1000, bottom: 400, cx: 100, cy: 100 };

    fn ic(v: &[(&str, i32, i32)]) -> Vec<(String, i32, i32)> {
        v.iter().map(|(n, x, y)| (n.to_string(), *x, *y)).collect()
    }

    #[test]
    fn extras_go_last() {
        let saved = ic(&[("A", 20, 0), ("B", 20, 100), ("C", 20, 300), ("Corbeille", 920, 300)]);
        let cur = ic(&[("New1", 20, 0), ("a", 20, 100), ("New2", 20, 200), ("B", 20, 300), ("C", 120, 0), ("Corbeille", 120, 100)]);
        let (p, n) = layout(&cur, &saved, G, true);
        assert_eq!(n, 4);
        let want = [(120, 0), (20, 0), (120, 100), (20, 100), (20, 300), (920, 300)];
        assert_eq!(p, want.map(Some).to_vec());
    }

    #[test]
    fn extras_wrap_when_full() {
        let g = Grid { right: 100, ..G };
        let (p, _) = layout(&ic(&[("A", 0, 0), ("N", 0, 100)]), &ic(&[("A", 0, 300)]), g, true);
        assert_eq!(p, vec![Some((0, 300)), Some((0, 0))]);
    }

    #[test]
    fn other_screen_never_overlaps() {
        let saved = ic(&[("A", 20, 0), ("B", 20, 30), ("C", 20, 60)]);
        let (p, _) = layout(&ic(&[("A", 20, 0), ("B", 20, 100), ("C", 20, 200)]), &saved, G, false);
        let p: Vec<_> = p.into_iter().flatten().collect();
        assert!(p.len() == 3 && p[0] != p[1] && p[1] != p[2] && p[0] != p[2]);
    }

    #[test]
    fn same_name_twice() {
        let saved = ic(&[("A", 0, 0), ("A", 0, 100)]);
        let (p, n) = layout(&saved, &saved, G, true);
        assert_eq!((p, n), (vec![Some((0, 0)), Some((0, 100))], 2));
    }

    #[test]
    fn nothing_known_moves_nothing() {
        assert_eq!(layout(&ic(&[("N", 0, 0)]), &ic(&[("A", 0, 0)]), G, true), (vec![None], 0));
    }

    #[test]
    fn image_types() {
        assert_eq!(image_ext(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("jpg"));
        assert_eq!(image_ext(b"RIFF\0\0\0\0WEBPVP8"), Some("webp"));
        assert_eq!(image_ext(b"text"), None);
    }

    /// Relit puis réapplique les valeurs actuelles du vrai bureau : cargo test -- --ignored live_desktop --nocapture
    #[test]
    #[ignore]
    fn live_desktop() {
        let _com = ComInit::new();
        let v = DesktopView::open().expect("vue du bureau");
        println!("taille {:?}, options {:?}", v.size(), v.flags());
        let w = Wallpaper::open().expect("IDesktopWallpaper");
        println!("position {:?}, couleur {:?}", w.position(), w.color());
        let (mode, size) = v.size().unwrap();
        let flags = v.flags().unwrap();
        assert!(v.set_size(mode, size) && v.set_arrange(flags));
        assert!(v.size() == Some((mode, size)) && v.flags() == Some(flags));
        assert!(w.set_position(w.position().unwrap()));
    }
}
