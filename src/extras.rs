//! Exports et restaurations « hors fichiers » : lecteurs réseau, programmes installés,
//! paramètres du bureau (fond d'écran, résolution, positions des icônes).

use crate::desktop::{self, ComInit, DesktopView, Grid, Wallpaper, FWF_AUTOARRANGE, FWF_SNAPTOGRID};
use crate::util::{from_wide_nul, now_stamp, read_json, wide, Level, SayFn};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::ffi::OsStr;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use winreg::enums::*;
use winreg::RegKey;

pub const DESKTOP_SETTINGS_DIR: &str = "_DesktopSettings";

// ───────────────────────── Lecteurs réseau ─────────────────────────

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "PascalCase")]
pub struct NetworkDrive {
    pub letter: String,
    pub remote_path: String,
}

pub const NETWORK_DIR: &str = "_NetworkDrives";
const NETWORK_FILE: &str = "network_drives.json";
pub const PROGRAMS_DIR: &str = "_Programs";

pub fn read_network_drives() -> Vec<NetworkDrive> {
    let mut v = Vec::new();
    if let Ok(net) = RegKey::predef(HKEY_CURRENT_USER).open_subkey("Network") {
        for letter in net.enum_keys().flatten() {
            if let Ok(k) = net.open_subkey(&letter) {
                if let Ok(p) = k.get_value::<String, _>("RemotePath") {
                    if !p.trim().is_empty() {
                        v.push(NetworkDrive { letter: letter.to_uppercase(), remote_path: p });
                    }
                }
            }
        }
    }
    v
}

pub fn save_network_drives(root: &Path, drives: &[NetworkDrive]) -> std::io::Result<()> {
    let dir = root.join(NETWORK_DIR);
    std::fs::create_dir_all(&dir)?;
    crate::util::write_atomic(&dir.join(NETWORK_FILE), serde_json::to_string_pretty(drives).unwrap())
}

pub fn load_network_drives(root: &Path) -> Vec<NetworkDrive> {
    read_json(&root.join(NETWORK_DIR).join(NETWORK_FILE)).unwrap_or_default()
}

fn used_letters() -> Vec<char> {
    let mask = unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() };
    (0..26).filter(|i| mask & (1 << i) != 0).map(|i| (b'A' + i as u8) as char).collect()
}

/// Remappe les lecteurs (`net use`, sans identifiants). Retourne ceux à remapper à la main.
/// Lettre et chemin lus dans la sauvegarde : `X` et `\\serveur\partage` seulement (pas d'option `/…` glissée à `net use`).
fn valid_drive(d: &NetworkDrive) -> Option<char> {
    let mut chars = d.letter.trim().trim_end_matches(':').chars();
    let letter = chars.next()?.to_ascii_uppercase();
    let path = d.remote_path.trim();
    let server_share = path.strip_prefix(r"\\")?;
    let ok = chars.next().is_none()
        && letter.is_ascii_uppercase()
        && server_share.split('\\').filter(|p| !p.is_empty()).count() >= 2
        && !path.chars().any(|c| matches!(c, '"' | '/' | '<' | '>' | '|' | '*' | '?') || (c as u32) < 32);
    ok.then_some(letter)
}

pub fn restore_network_drives(root: &Path, log: SayFn) -> Vec<NetworkDrive> {
    let mut failed = Vec::new();
    let used = used_letters();
    for d in load_network_drives(root) {
        let Some(letter) = valid_drive(&d) else {
            log(Level::Info, format!("Lecteur réseau invalide dans la sauvegarde, ignoré : {} → {}", d.letter, d.remote_path));
            failed.push(d);
            continue;
        };
        if used.contains(&letter) {
            log(Level::Info, format!("Lecteur {letter}: déjà utilisé sur ce poste, {} non remappé", d.remote_path));
            failed.push(d);
            continue;
        }
        let drive = format!("{letter}:");
        let args = ["use", drive.as_str(), d.remote_path.trim(), "/persistent:yes"];
        let ok = match crate::util::run_hidden_timeout("net", &args, std::time::Duration::from_secs(30)) {
            Ok((ok, _)) => ok,
            Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {
                log(Level::Info, format!("Lecteur {letter}: le serveur {} ne répond pas", d.remote_path));
                false
            }
            Err(_) => false,
        };
        if ok {
            log(Level::Info, format!("Lecteur réseau {letter}: remappé vers {}", d.remote_path));
        } else {
            failed.push(d);
        }
    }
    if !failed.is_empty() {
        log(
            Level::Info,
            format!(
                "Lecteurs réseau à remapper manuellement : {}",
                failed.iter().map(|d| format!("{}: → {}", d.letter, d.remote_path)).collect::<Vec<_>>().join(", ")
            ),
        );
    }
    failed
}

// ───────────────────────── Programmes installés ─────────────────────────

pub fn export_programs(root: &Path) -> std::io::Result<usize> {
    let mut out = String::new();
    let _ = writeln!(out, "=== PROGRAMMES INSTALLÉS ===\n# Poste : {}\n# Date  : {}\n\n{}", crate::util::machine_name(), now_stamp(), "=".repeat(60));
    let mut entries: Vec<(String, String)> = Vec::new();
    for hive in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
        for rel in [r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall", r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall"] {
            let Ok(key) = RegKey::predef(hive).open_subkey(rel) else { continue };
            for sub in key.enum_keys().flatten() {
                let Ok(sk) = key.open_subkey(&sub) else { continue };
                let g = |n: &str| sk.get_value::<String, _>(n).unwrap_or_default();
                let name = g("DisplayName");
                if name.trim().is_empty() {
                    continue;
                }
                let mut e = String::new();
                let _ = writeln!(e, "Nom            : {name}\nVersion        : {}\nÉditeur        : {}", g("DisplayVersion"), g("Publisher"));
                for (label, key) in [
                    ("Installé le    ", "InstallDate"),
                    ("Dossier        ", "InstallLocation"),
                    ("Désinstallation", "UninstallString"),
                    ("Site           ", "URLInfoAbout"),
                ] {
                    let v = g(key);
                    if !v.trim().is_empty() {
                        let _ = writeln!(e, "{label}: {v}");
                    }
                }
                let _ = writeln!(e, "{}", "-".repeat(60));
                entries.push((name.to_lowercase(), e));
            }
        }
    }
    entries.sort();
    entries.dedup();
    for (_, e) in &entries {
        out.push_str(e);
    }
    out.push_str("=== FIN DE LA LISTE ===\n");
    let dir = root.join(PROGRAMS_DIR);
    std::fs::create_dir_all(&dir)?;
    crate::util::write_atomic(&dir.join("programs.txt"), out)?;
    Ok(entries.len())
}

// ───────────────────────── Bureau ─────────────────────────

pub fn local_wallpaper_dir() -> PathBuf {
    crate::paths::local_app_data().join("WinBackup").join("Wallpaper")
}

fn current_wallpaper() -> Option<PathBuf> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETDESKWALLPAPER};
    let mut buf = [0u16; 520];
    let ok = unsafe { SystemParametersInfoW(SPI_GETDESKWALLPAPER, buf.len() as u32, buf.as_mut_ptr() as *mut _, 0) };
    if ok == 0 {
        return None;
    }
    let s = from_wide_nul(&buf);
    (!s.is_empty()).then(|| PathBuf::from(s))
}

fn screen_size() -> (i32, i32, bool) {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN), GetSystemMetrics(SM_CMONITORS) > 1) }
}

pub fn backup_desktop_settings(root: &Path, wallpaper: bool, icons: bool, resolution: bool, log: SayFn) {
    let dir = root.join(DESKTOP_SETTINGS_DIR);
    if std::fs::create_dir_all(&dir).is_err() {
        log(Level::Warn, "Impossible de créer le dossier des paramètres du bureau".into());
        return;
    }
    let _com = ComInit::new();
    if wallpaper {
        backup_wallpaper(&dir, log);
    }
    let (w, h, multi) = screen_size();
    if resolution {
        // Écran principal
        let v = json!({ "Width": w, "Height": h, "IsMultiMonitor": multi });
        match crate::util::write_atomic(&dir.join("screen_resolution.json"), serde_json::to_string_pretty(&v).unwrap()) {
            Ok(()) => log(Level::Info, format!("Résolution sauvegardée : {w}x{h}")),
            Err(e) => log(Level::Warn, format!("Résolution non sauvegardée : {e}")),
        }
    }
    if icons {
        match icon_positions() {
            Some(list) if !list.is_empty() => {
                let items: Vec<Value> = list
                    .iter()
                    .map(|(n, x, y)| {
                        json!({ "Name": n, "X": x, "Y": y, "ScreenWidth": w, "ScreenHeight": h,
                                "NormalizedX": *x as f64 / w.max(1) as f64, "NormalizedY": *y as f64 / h.max(1) as f64 })
                    })
                    .collect();
                let mut v = json!({ "IconsWithPositions": items, "IsMultiMonitor": multi });
                if let Some((cx, cy)) = icon_spacing() {
                    v["SpacingX"] = json!(cx);
                    v["SpacingY"] = json!(cy);
                }
                let view = DesktopView::open();
                let size = view.as_ref().and_then(|d| d.size());
                if let Some((mode, size)) = size {
                    v["ViewMode"] = json!(mode);
                    v["IconSize"] = json!(size);
                }
                if let Some(f) = view.as_ref().and_then(|d| d.flags()) {
                    v["ArrangeFlags"] = json!(f & (FWF_AUTOARRANGE | FWF_SNAPTOGRID));
                }
                if let Err(e) = crate::util::write_atomic(&dir.join("icon_positions.json"), serde_json::to_string_pretty(&v).unwrap()) {
                    log(Level::Warn, format!("Positions des icônes non sauvegardées : {e}"));
                    return;
                }
                let size = size.map_or("taille non disponible".into(), |(_, s)| format!("taille {}", icon_size_name(s)));
                log(Level::Info, format!("Positions de {} icônes sauvegardées ({size})", list.len()));
            }
            _ => log(Level::Warn, "Positions des icônes non disponibles".into()),
        }
    }
}

pub fn restore_desktop_settings(root: &Path, wallpaper: bool, icons: bool, resolution: bool, log: SayFn) {
    let dir = if root.join(DESKTOP_SETTINGS_DIR).is_dir() { root.join(DESKTOP_SETTINGS_DIR) } else { root.to_path_buf() };
    let _com = ComInit::new();
    if wallpaper {
        restore_wallpaper(&dir, log);
    }
    if resolution {
        if let Some(v) = read_json::<Value>(&dir.join("screen_resolution.json")) {
            let (w, h) = (v["Width"].as_i64().unwrap_or(0) as i32, v["Height"].as_i64().unwrap_or(0) as i32);
            if w > 0 && h > 0 {
                match set_resolution(w, h) {
                    true => log(Level::Info, format!("Résolution restaurée : {w}x{h}")),
                    false => log(Level::Warn, format!("Résolution {w}x{h} non appliquée (non prise en charge par cet écran)")),
                }
            }
        }
    }
    if icons {
        if let Some(v) = read_json::<Value>(&dir.join("icon_positions.json")) {
            restore_icons(&v, log);
        }
    }
}

const BACKGROUND_FILE: &str = "desktop_background.json";
const WALLPAPERS_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Wallpapers";

/// Images `wallpaper` / `wallpaper.*` de la sauvegarde. Sans extension : sauvegardes 3.1 et antérieures.
fn wallpaper_files(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.is_file() && p.file_stem().is_some_and(|s| s.eq_ignore_ascii_case("wallpaper"))).collect())
        .unwrap_or_default()
}

fn image_head(p: &Path) -> Option<&'static str> {
    use std::io::Read;
    let mut head = [0u8; 16];
    let n = std::fs::File::open(p).ok()?.read(&mut head).ok()?;
    desktop::image_ext(&head[..n])
}

/// Extension réelle (contenu), sinon celle du nom, sinon jpg.
fn wallpaper_ext(p: &Path) -> String {
    image_head(p).map(str::to_string).or_else(|| p.extension().map(|e| e.to_string_lossy().to_lowercase())).unwrap_or_else(|| "jpg".into())
}

fn backup_wallpaper(dir: &Path, log: SayFn) {
    let current = current_wallpaper();
    let src = current.as_ref().map(|p| {
        // Image d'origine supprimée ou inaccessible : copie conservée par Windows
        if image_head(p).is_some() {
            p.clone()
        } else {
            let cached = crate::paths::app_data().join(r"Microsoft\Windows\Themes\TranscodedWallpaper");
            if cached.is_file() {
                cached
            } else {
                p.clone()
            }
        }
    });
    let wp = Wallpaper::open();
    let mut kind = "image";
    match src {
        Some(p) if p.is_file() => {
            let dest = dir.join(format!("wallpaper.{}", wallpaper_ext(&p)));
            match std::fs::copy(&p, &dest) {
                Ok(_) => {
                    // Image d'une sauvegarde précédente, éventuellement d'un autre type
                    for old in wallpaper_files(dir) {
                        if old.file_name() != dest.file_name() {
                            let _ = std::fs::remove_file(old);
                        }
                    }
                    log(Level::Info, format!("Fond d'écran sauvegardé : {}", p.display()));
                }
                Err(e) => {
                    log(Level::Warn, format!("Fond d'écran non copié : {e}"));
                    return;
                }
            }
        }
        Some(p) => {
            log(Level::Warn, format!("Fond d'écran introuvable, non sauvegardé : {}", p.display()));
            return;
        }
        None => {
            kind = "color";
            log(Level::Info, "Fond d'écran : couleur unie (pas d'image)".into());
        }
    }
    let v = json!({ "Kind": kind, "Position": wp.as_ref().and_then(|w| w.position()), "Color": wp.as_ref().and_then(|w| w.color()) });
    if let Err(e) = crate::util::write_atomic(&dir.join(BACKGROUND_FILE), serde_json::to_string_pretty(&v).unwrap()) {
        log(Level::Warn, format!("Réglages du fond d'écran non sauvegardés : {e}"));
    }
}

fn restore_wallpaper(dir: &Path, log: SayFn) {
    let info: Value = read_json(&dir.join(BACKGROUND_FILE)).unwrap_or(Value::Null);
    let wp = Wallpaper::open();
    let color = info["Color"].as_u64().map(|c| c as u32);
    if info["Kind"] == "color" {
        stop_dynamic_background();
        let ok = spi_set_wallpaper(Path::new(""));
        if let (Some(w), Some(c)) = (&wp, color) {
            w.set_color(c);
        }
        if ok {
            log(Level::Info, "Fond d'écran restauré : couleur unie".into());
        } else {
            log(Level::Warn, "Fond d'écran (couleur unie) refusé par Windows".into());
        }
        return;
    }
    // La plus récente, au cas où plusieurs types cohabitent (anciennes sauvegardes)
    let Some(src) = wallpaper_files(dir).into_iter().max_by_key(|p| p.metadata().and_then(|m| m.modified()).ok()) else {
        log(Level::Info, "Aucun fond d'écran dans la sauvegarde".into());
        return;
    };
    // Copie locale : le fond ne doit pas pointer vers le NAS
    let local = local_wallpaper_dir();
    let _ = std::fs::create_dir_all(&local);
    let dest = local.join(format!("wallpaper.{}", wallpaper_ext(&src)));
    let _ = std::fs::remove_file(&dest);
    if let Err(e) = std::fs::copy(&src, &dest) {
        log(Level::Warn, format!("Fond d'écran non restauré : {e}"));
        return;
    }
    stop_dynamic_background();
    // L'ajustement d'abord : il est pris en compte à la pose de l'image
    if let Some(w) = &wp {
        if let Some(c) = color {
            w.set_color(c);
        }
        if let Some(p) = info["Position"].as_i64() {
            w.set_position(p as i32);
        }
        w.set(&dest);
    }
    let applied = || current_wallpaper().is_some_and(|p| crate::util::norm_key(&p) == crate::util::norm_key(&dest));
    if !applied() {
        spi_set_wallpaper(&dest);
    }
    if applied() {
        log(Level::Info, format!("Fond d'écran restauré : {}", dest.display()));
    } else {
        let why = if wallpaper_policy() { " (imposé par une stratégie de groupe)" } else { "" };
        log(Level::Warn, format!("Fond d'écran refusé par Windows{why} ; image disponible ici : {}", dest.display()));
    }
}

/// « Windows à la une » ou diaporama actif : sinon Windows remet sa propre image.
fn stop_dynamic_background() {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    if let Ok(k) = hkcu.open_subkey_with_flags(WALLPAPERS_KEY, KEY_READ | KEY_WRITE) {
        if k.get_value::<u32, _>("BackgroundType").is_ok_and(|t| t >= 2) {
            let _ = k.set_value("BackgroundType", &0u32);
        }
    }
    let spotlight = r"Software\Microsoft\Windows\CurrentVersion\DesktopSpotlight\Settings";
    if let Ok(k) = hkcu.open_subkey_with_flags(spotlight, KEY_READ | KEY_WRITE) {
        if k.get_value::<u32, _>("EnabledState").is_ok_and(|t| t != 0) {
            let _ = k.set_value("EnabledState", &0u32);
        }
    }
}

fn wallpaper_policy() -> bool {
    let base = r"Software\Microsoft\Windows\CurrentVersion\Policies";
    let has = |hive, sub: &str, val: &str| RegKey::predef(hive).open_subkey(format!(r"{base}\{sub}")).is_ok_and(|k| k.get_raw_value(val).is_ok());
    has(HKEY_CURRENT_USER, "System", "Wallpaper") || has(HKEY_CURRENT_USER, "ActiveDesktop", "NoChangingWallPaper")
}

fn spi_set_wallpaper(p: &Path) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    let w = wide(p.as_os_str());
    unsafe { SystemParametersInfoW(SPI_SETDESKWALLPAPER, 0, w.as_ptr() as *mut _, SPIF_UPDATEINIFILE | SPIF_SENDCHANGE) != 0 }
}

fn set_resolution(w: i32, h: i32) -> bool {
    use windows_sys::Win32::Graphics::Gdi::*;
    unsafe {
        let mut dm: DEVMODEW = std::mem::zeroed();
        dm.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
        if EnumDisplaySettingsW(std::ptr::null(), ENUM_CURRENT_SETTINGS, &mut dm) == 0 {
            return false;
        }
        dm.dmPelsWidth = w as u32;
        dm.dmPelsHeight = h as u32;
        dm.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT;
        if ChangeDisplaySettingsW(&dm, CDS_TEST) != DISP_CHANGE_SUCCESSFUL {
            return false;
        }
        ChangeDisplaySettingsW(&dm, CDS_UPDATEREGISTRY) == DISP_CHANGE_SUCCESSFUL
    }
}

// ───────────── Icônes du bureau (liste SysListView32 de l'explorateur) ─────────────

const LVM_GETITEMCOUNT: u32 = 0x1004;
const LVM_GETITEMPOSITION: u32 = 0x1010;
const LVM_SETITEMPOSITION: u32 = 0x100F;
const LVM_GETITEMSPACING: u32 = 0x1033;
const LVM_GETITEMTEXTW: u32 = 0x1073;

/// Message à la liste d'icônes de l'explorateur, abandonné après 2 s si l'explorateur ne répond pas.
fn send(hwnd: windows_sys::Win32::Foundation::HWND, msg: u32, w: usize, l: isize) -> Option<isize> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SendMessageTimeoutW, SMTO_ABORTIFHUNG, SMTO_BLOCK};
    let mut result = 0usize;
    let ok = unsafe { SendMessageTimeoutW(hwnd, msg, w, l, SMTO_ABORTIFHUNG | SMTO_BLOCK, 2000, &mut result) };
    (ok != 0).then_some(result as isize)
}

fn desktop_listview() -> Option<windows_sys::Win32::Foundation::HWND> {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    unsafe {
        let class = |s: &str| wide(OsStr::new(s));
        let progman = FindWindowW(class("Progman").as_ptr(), std::ptr::null());
        let mut defview = if progman.is_null() {
            std::ptr::null_mut()
        } else {
            FindWindowExW(progman, std::ptr::null_mut(), class("SHELLDLL_DefView").as_ptr(), std::ptr::null())
        };
        if defview.is_null() {
            // Bureau avec fond d'écran dynamique : la vue est dans une fenêtre WorkerW
            let mut worker = std::ptr::null_mut();
            loop {
                worker = FindWindowExW(std::ptr::null_mut(), worker, class("WorkerW").as_ptr(), std::ptr::null());
                if worker.is_null() {
                    break;
                }
                defview = FindWindowExW(worker, std::ptr::null_mut(), class("SHELLDLL_DefView").as_ptr(), std::ptr::null());
                if !defview.is_null() {
                    break;
                }
            }
        }
        if defview.is_null() {
            return None;
        }
        let lv = FindWindowExW(defview, std::ptr::null_mut(), class("SysListView32").as_ptr(), std::ptr::null());
        (!lv.is_null()).then_some(lv)
    }
}

/// Lit nom + position de chaque icône en passant par la mémoire du processus explorer.
fn icon_positions() -> Option<Vec<(String, i32, i32)>> {
    use windows_sys::Win32::Foundation::{CloseHandle, POINT};
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Memory::*;
    use windows_sys::Win32::System::Threading::*;
    use windows_sys::Win32::UI::Controls::{LVIF_TEXT, LVITEMW};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    unsafe {
        let lv = desktop_listview()?;
        let count = send(lv, LVM_GETITEMCOUNT, 0, 0)? as i32;
        if count <= 0 {
            return Some(vec![]);
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(lv, &mut pid);
        let proc = OpenProcess(PROCESS_VM_OPERATION | PROCESS_VM_READ | PROCESS_VM_WRITE | PROCESS_QUERY_INFORMATION, 0, pid);
        if proc.is_null() {
            return None;
        }
        let item_sz = std::mem::size_of::<LVITEMW>();
        let total = item_sz + 520 * 2 + 16;
        let remote = VirtualAllocEx(proc, std::ptr::null(), total, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
        if remote.is_null() {
            CloseHandle(proc);
            return None;
        }
        let text_remote = (remote as usize + item_sz) as *mut u16;
        let pt_remote = (remote as usize + item_sz + 520 * 2) as *mut POINT;
        let mut out = Vec::new();
        for i in 0..count {
            let mut item: LVITEMW = std::mem::zeroed();
            item.mask = LVIF_TEXT;
            item.iItem = i;
            item.pszText = text_remote;
            item.cchTextMax = 260;
            let mut written = 0usize;
            windows_sys::Win32::System::Diagnostics::Debug::WriteProcessMemory(proc, remote, &item as *const _ as *const _, item_sz, &mut written);
            let n = send(lv, LVM_GETITEMTEXTW, i as usize, remote as isize).unwrap_or(0);
            if n <= 0 {
                continue;
            }
            let mut name = [0u16; 262];
            let mut read = 0usize;
            ReadProcessMemory(proc, text_remote as *const _, name.as_mut_ptr() as *mut _, 520, &mut read);
            let name = from_wide_nul(&name);
            if send(lv, LVM_GETITEMPOSITION, i as usize, pt_remote as isize).unwrap_or(0) == 0 {
                continue;
            }
            let mut pt = POINT { x: 0, y: 0 };
            ReadProcessMemory(proc, pt_remote as *const _, &mut pt as *mut _ as *mut _, std::mem::size_of::<POINT>(), &mut read);
            out.push((name, pt.x, pt.y));
        }
        VirtualFreeEx(proc, remote, 0, MEM_RELEASE);
        CloseHandle(proc);
        Some(out)
    }
}

fn icon_size_name(size: i32) -> String {
    match size {
        32 => "petite".into(),
        48 => "moyenne".into(),
        96 => "grande".into(),
        n => format!("{n} px"),
    }
}

/// Pas de la grille du bureau.
fn icon_spacing() -> Option<(i32, i32)> {
    let r = send(desktop_listview()?, LVM_GETITEMSPACING, 0, 0)? as u32;
    let (cx, cy) = ((r & 0xFFFF) as i32, (r >> 16) as i32);
    (cx > 0 && cy > 0).then_some((cx, cy))
}

/// Zone de travail de l'écran principal, dans le repère de la liste d'icônes.
fn icon_grid() -> Option<Grid> {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    let (cx, cy) = icon_spacing()?;
    let lv = desktop_listview()?;
    unsafe {
        let mut area: RECT = std::mem::zeroed();
        let mut win: RECT = std::mem::zeroed();
        if SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut area as *mut _ as *mut _, 0) == 0 || GetWindowRect(lv, &mut win) == 0 {
            return None;
        }
        Some(Grid { left: area.left - win.left, top: area.top - win.top, right: area.right - win.left, bottom: area.bottom - win.top, cx, cy })
    }
}

/// Attend que l'explorateur ait affiché les icônes attendues (fichiers tout juste copiés) et fini de les disposer.
fn wait_icons_settled(list: &[(String, i32, i32)]) -> Option<Vec<(String, i32, i32)>> {
    let wanted: Vec<String> = list.iter().map(|s| s.0.to_lowercase()).collect();
    let t = std::time::Instant::now();
    let (mut prev, mut same_since) = (None, t);
    loop {
        let cur = icon_positions();
        if cur != prev {
            same_since = std::time::Instant::now();
            prev = cur;
        }
        let complete = prev.as_ref().is_some_and(|c| {
            let shown: std::collections::HashSet<String> = c.iter().map(|i| i.0.to_lowercase()).collect();
            wanted.iter().all(|w| shown.contains(w))
        });
        let calm = same_since.elapsed().as_millis();
        if (complete && calm >= 600) || (prev.as_ref().is_some_and(|c| !c.is_empty()) && calm >= 2500) || t.elapsed().as_secs() >= 10 {
            return prev;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

fn restore_icons(v: &Value, log: SayFn) {
    let (w, h, _) = screen_size();
    let int = |x: &Value| x.as_i64().unwrap_or(0) as i32;
    let items = v["IconsWithPositions"].as_array().cloned().unwrap_or_default();
    let same_screen = items.iter().all(|i| int(&i["ScreenWidth"]) == w && int(&i["ScreenHeight"]) == h);

    let view = DesktopView::open();
    // La taille d'abord : elle change la grille
    if let Some(size) = v["IconSize"].as_i64().filter(|s| (16..=256).contains(s)) {
        let mode = v["ViewMode"].as_i64().unwrap_or(1) as i32;
        let ok = view.as_ref().is_some_and(|d| d.size() == Some((mode, size as i32)) || d.set_size(mode, size as i32));
        let name = icon_size_name(size as i32);
        log(Level::Info, if ok { format!("Taille des icônes restaurée : {name}") } else { format!("Taille des icônes ({name}) non restaurée") });
    }
    let arrange = v["ArrangeFlags"].as_u64().map(|f| f as u32).or_else(|| view.as_ref().and_then(|d| d.flags()));
    // L'organisation automatique déplacerait les icônes au fur et à mesure
    if let Some(d) = &view {
        d.set_arrange(0);
    }

    let list: Vec<(String, i32, i32)> = items
        .iter()
        .filter_map(|i| {
            let name = i["Name"].as_str()?.to_string();
            let (x, y) = if same_screen {
                (int(&i["X"]), int(&i["Y"]))
            } else {
                // Adaptation à la résolution de ce poste
                let n = |k: &str| i[k].as_f64().unwrap_or(0.0);
                ((n("NormalizedX") * w as f64) as i32, (n("NormalizedY") * h as f64) as i32)
            };
            Some((name, x, y))
        })
        .collect();
    let mut current = wait_icons_settled(&list).unwrap_or_default();
    match (desktop_listview(), icon_grid()) {
        (Some(lv), Some(grid)) if !current.is_empty() => {
            // Ancienne sauvegarde sans pas de grille : supposé identique
            let same_grid = v["SpacingX"].is_null() || (int(&v["SpacingX"]) == grid.cx && int(&v["SpacingY"]) == grid.cy);
            let names = |l: &[(String, i32, i32)]| l.iter().map(|i| i.0.to_lowercase()).collect::<Vec<_>>();
            // Les positions sont envoyées par numéro d'icône : on recalcule si l'explorateur a changé la liste entre-temps
            let mut tries = 0;
            let (pos, n) = loop {
                let r = desktop::layout(&current, &list, grid, same_screen && same_grid);
                tries += 1;
                match icon_positions() {
                    Some(now) if tries < 4 && names(&now) != names(&current) && !now.is_empty() => current = now,
                    _ => break r,
                }
            };
            for (idx, p) in pos.iter().enumerate() {
                if let Some((x, y)) = p {
                    let lparam = ((*y as u32 as isize & 0xFFFF) << 16) | (*x as u32 as isize & 0xFFFF);
                    send(lv, LVM_SETITEMPOSITION, idx, lparam);
                }
            }
            log(Level::Info, format!("{n} position(s) d'icône restaurée(s) sur {}", list.len()));
            let moved = pos.iter().flatten().count() - n;
            if moved > 0 {
                log(Level::Info, format!("{moved} icône(s) absente(s) de la sauvegarde placée(s) à la fin"));
            }
        }
        _ => log(Level::Warn, "Positions des icônes non restaurées (bureau inaccessible)".into()),
    }
    if let (Some(d), Some(f)) = (&view, arrange) {
        d.set_arrange(f);
    }
}

// ───────────────────────── Wi-Fi ─────────────────────────

pub const WIFI_DIR: &str = "_WiFi";

fn xml_files(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("xml"))).collect())
        .unwrap_or_default();
    v.sort();
    v
}

/// Mot de passe en clair dans le profil exporté ? (`<protected>true` = chiffré pour ce poste seulement)
fn wifi_key_is_clear(xml: &str) -> bool {
    !xml.contains("<keyMaterial>") || xml.contains("<protected>false</protected>")
}

/// Au moins un réseau Wi-Fi enregistré sur ce poste ?
pub fn has_wifi_profiles() -> bool {
    crate::util::run_hidden("netsh", &["wlan", "show", "profiles"]).is_ok_and(|(ok, out)| ok && lists_wifi_profile(&out))
}

/// Les profils sont les lignes en retrait « libellé : nom » (libellé traduit selon la langue de Windows).
fn lists_wifi_profile(out: &str) -> bool {
    out.lines().any(|l| l.starts_with(' ') && l.split_once(':').is_some_and(|(_, name)| !name.trim().is_empty()))
}

/// La sauvegarde contient-elle des réseaux Wi-Fi ?
pub fn backup_has_wifi(root: &Path) -> bool {
    !xml_files(&root.join(WIFI_DIR)).is_empty()
}

/// Exporte les profils Wi-Fi (`netsh wlan export`). Les mots de passe ne sont lisibles qu'en administrateur.
pub fn backup_wifi(root: &Path, log: SayFn) {
    let tmp = crate::util::temp_dir("wifi");
    let folder = tmp.display().to_string();
    let res = crate::util::run_hidden("netsh", &["wlan", "export", "profile", &format!("folder={folder}"), "key=clear"]);
    let files = xml_files(&tmp);
    if files.is_empty() {
        match res {
            Ok((_, out)) if out.to_lowercase().contains("wlansvc") => log(Level::Info, "Wi-Fi : aucun réseau sans fil sur ce poste".into()),
            Err(e) => log(Level::Warn, format!("Wi-Fi non sauvegardé : {e}")),
            Ok(_) => log(Level::Info, "Wi-Fi : aucun profil à sauvegarder".into()),
        }
        let _ = std::fs::remove_dir_all(&tmp);
        return;
    }
    let dir = root.join(WIFI_DIR);
    let _ = std::fs::create_dir_all(&dir);
    let (mut saved, mut protected) = (0, 0);
    for f in &files {
        let Some(name) = f.file_name() else { continue };
        if std::fs::copy(f, dir.join(name)).is_ok() {
            saved += 1;
            if !wifi_key_is_clear(&std::fs::read_to_string(f).unwrap_or_default()) {
                protected += 1;
            }
        }
    }
    // Les fichiers temporaires contiennent les mots de passe : on ne les laisse pas traîner
    let _ = std::fs::remove_dir_all(&tmp);
    log(Level::Info, format!("{saved} profil(s) Wi-Fi sauvegardé(s)"));
    if saved < files.len() {
        log(Level::Warn, format!("Wi-Fi : {} profil(s) non copié(s) dans la sauvegarde", files.len() - saved));
    }
    if protected > 0 {
        log(
            Level::Warn,
            format!(
                "Wi-Fi : mot de passe de {protected} réseau(x) non exportable sans droits administrateur (relancer WinBackup en administrateur pour l'inclure)"
            ),
        );
    }
}

/// Réimporte les profils Wi-Fi pour l'utilisateur courant. Retourne les réseaux non importés.
pub fn restore_wifi(root: &Path, log: SayFn) -> Vec<String> {
    let files = xml_files(&root.join(WIFI_DIR));
    if files.is_empty() {
        return vec![];
    }
    let tmp = crate::util::temp_dir("wifi_restore");
    let (mut ok, mut failed) = (0, Vec::new());
    for f in &files {
        let ssid = f.file_stem().map(|s| s.to_string_lossy().trim_start_matches("Wi-Fi-").trim_start_matches("WLAN-").to_string()).unwrap_or_default();
        let local = tmp.join(f.file_name().unwrap_or_default());
        let done = std::fs::copy(f, &local).is_ok()
            && matches!(crate::util::run_hidden("netsh", &["wlan", "add", "profile", &format!("filename={}", local.display()), "user=current"]), Ok((true, _)));
        if done {
            ok += 1;
        } else {
            failed.push(ssid);
        }
    }
    let _ = std::fs::remove_dir_all(&tmp);
    if ok > 0 {
        log(Level::Info, format!("{ok} profil(s) Wi-Fi restauré(s)"));
    }
    if !failed.is_empty() {
        log(Level::Info, format!("Wi-Fi non restauré(s) (pas de carte Wi-Fi ?) : {}", failed.join(", ")));
    }
    failed
}

// ─────────────── Barre des tâches et menu Démarrer (épinglés) ───────────────

pub const TASKBAR_DIR: &str = "_Taskbar";
const TASKBAND_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Taskband";

fn pinned_dir() -> PathBuf {
    crate::paths::app_data().join(r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar")
}

/// Menu Démarrer de Windows 11 (`start2.bin`) ; absent sous Windows 10.
fn start_menu_dir() -> PathBuf {
    crate::paths::local_app_data().join(r"Packages\Microsoft.Windows.StartMenuExperienceHost_cw5n1h2txyewy\LocalState")
}

fn copy_files(src: &Path, dst: &Path, keep: impl Fn(&str) -> bool) -> usize {
    let Ok(rd) = std::fs::read_dir(src) else { return 0 };
    let _ = std::fs::create_dir_all(dst);
    rd.flatten()
        .filter(|e| e.path().is_file() && keep(&e.file_name().to_string_lossy().to_lowercase()))
        .filter(|e| std::fs::copy(e.path(), dst.join(e.file_name())).is_ok())
        .count()
}

/// Contenu d'un .reg (`reg export` écrit en UTF-16 avec BOM).
fn decode_reg(bytes: &[u8]) -> String {
    match bytes {
        [0xFF, 0xFE, rest @ ..] => String::from_utf16_lossy(&rest.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect::<Vec<_>>()),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// Le .reg de la sauvegarde ne touche-t-il que la clé Taskband ? Sinon il pourrait écrire n'importe où dans le registre
/// (démarrage automatique, HKLM si WinBackup tourne en administrateur).
fn taskband_reg_is_safe(bytes: &[u8]) -> bool {
    let key = TASKBAND_KEY.replacen("HKCU", "HKEY_CURRENT_USER", 1).to_lowercase();
    let mut keys = 0;
    for line in decode_reg(bytes).lines() {
        let Some(k) = line.trim().strip_prefix('[') else { continue };
        let Some(k) = k.strip_suffix(']') else { return false };
        let k = k.trim().to_lowercase();
        if k != key && !k.starts_with(&format!("{key}\\")) {
            return false;
        }
        keys += 1;
    }
    keys > 0
}

fn is_start_file(n: &str) -> bool {
    n.starts_with("start") && n.ends_with(".bin")
}

pub fn backup_taskbar(root: &Path, log: SayFn) {
    let dir = root.join(TASKBAR_DIR);
    let n = copy_files(&pinned_dir(), &dir.join("TaskBar"), |n| n.ends_with(".lnk"));
    // reg export écrit en local puis on copie (évite les soucis d'écriture directe sur le NAS)
    let tmp = crate::util::temp_dir("taskband");
    let reg = tmp.join("Taskband.reg");
    let reg_ok = matches!(crate::util::run_hidden("reg", &["export", TASKBAND_KEY, &reg.display().to_string(), "/y"]), Ok((true, _)))
        && std::fs::copy(&reg, dir.join("Taskband.reg")).is_ok();
    let _ = std::fs::remove_dir_all(&tmp);
    let start = copy_files(&start_menu_dir(), &dir.join("Start"), is_start_file);
    if !reg_ok {
        log(Level::Warn, "Barre des tâches : ordre des épinglés non sauvegardé".into());
    }
    log(
        Level::Info,
        format!(
            "Barre des tâches : {n} raccourci(s) épinglé(s){}{}",
            if reg_ok { "" } else { " (ordre non sauvegardé)" },
            if start > 0 { ", menu Démarrer sauvegardé" } else { "" }
        ),
    );
}

/// Programmes qui exécutent ce qu'on leur passe en argument (scripts, commandes) : épinglés seulement sans argument.
const LAUNCHERS: [&str; 24] = [
    "cmd",
    "powershell",
    "pwsh",
    "wscript",
    "cscript",
    "mshta",
    "rundll32",
    "regsvr32",
    "msiexec",
    "conhost",
    "explorer",
    "certutil",
    "bitsadmin",
    "schtasks",
    "forfiles",
    "wmic",
    "msbuild",
    "installutil",
    "cmstp",
    "hh",
    "wsl",
    "bash",
    "python",
    "pythonw",
];

/// Raccourci épinglé lu dans la sauvegarde (non digne de confiance) : refusé s'il peut lancer autre chose qu'un
/// programme installé. Cible vide = élément virtuel (application du Store, dossier spécial), accepté.
fn pinned_is_safe(target: &str, args: &str, restored: &[PathBuf]) -> Result<(), &'static str> {
    if target.trim().is_empty() {
        return Ok(());
    }
    let t = Path::new(target.trim());
    if crate::util::is_network_path(t) || !t.is_absolute() {
        return Err("cible sur le réseau ou relative");
    }
    if !t.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) {
        return Err("cible qui n'est pas un programme");
    }
    if restored.iter().any(|d| crate::util::is_within(t, d)) {
        return Err("programme déposé par la restauration");
    }
    let stem = t.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
    if LAUNCHERS.contains(&stem.as_str()) && !args.trim().is_empty() {
        return Err("interpréteur de commandes avec arguments");
    }
    Ok(())
}

/// Copie les raccourcis épinglés de la sauvegarde qui passent le contrôle. Retourne (copiés, refusés).
fn restore_pinned(src: &Path, dst: &Path, restored: &[PathBuf], log: SayFn) -> (usize, Vec<String>) {
    let Ok(rd) = std::fs::read_dir(src) else { return (0, vec![]) };
    let _ = std::fs::create_dir_all(dst);
    let (mut n, mut refused) = (0, Vec::new());
    // Contrôlé sur la copie locale, celle qui est posée
    let tmp = crate::util::temp_dir("pinned");
    for e in rd.flatten().filter(|e| e.path().is_file() && e.file_name().to_string_lossy().to_lowercase().ends_with(".lnk")) {
        let name = e.file_name().to_string_lossy().into_owned();
        let local = tmp.join(&name);
        let verdict = std::fs::copy(e.path(), &local).map_err(|_| "illisible").and_then(|_| match desktop::shell_link(&local) {
            Some((target, args)) => pinned_is_safe(&target, &args, restored),
            None => Err("raccourci illisible"),
        });
        match verdict {
            Ok(()) if std::fs::copy(&local, dst.join(&name)).is_ok() => n += 1,
            Ok(()) => {}
            Err(why) => {
                log(Level::Info, format!("Épinglé « {name} » non restauré : {why}"));
                refused.push(name);
            }
        }
        let _ = std::fs::remove_file(&local);
    }
    let _ = std::fs::remove_dir_all(&tmp);
    (n, refused)
}

/// Épinglés, ordre et menu Démarrer de ce poste, copiés de côté avant d'être remplacés
/// (`%LOCALAPPDATA%\WinBackup\Epingles_avant_restauration`). Une copie déjà faite n'est pas écrasée : elle seule contient
/// l'état d'origine.
fn keep_current_taskbar(log: SayFn) {
    let dir = crate::paths::local_app_data().join("WinBackup").join("Epingles_avant_restauration");
    if dir.exists() {
        return;
    }
    let n = copy_files(&pinned_dir(), &dir.join("TaskBar"), |n| n.ends_with(".lnk")) + copy_files(&start_menu_dir(), &dir.join("Start"), is_start_file);
    let _ = std::fs::create_dir_all(&dir);
    let reg = dir.join("Taskband.reg").display().to_string();
    let reg_ok = matches!(crate::util::run_hidden("reg", &["export", TASKBAND_KEY, &reg, "/y"]), Ok((true, _)));
    if n > 0 || reg_ok {
        log(Level::Info, format!("Barre des tâches et menu Démarrer de ce poste gardés dans {}", dir.display()));
    }
}

/// Remet les épinglés puis redémarre l'explorateur pour qu'il les prenne en compte. `restored` : dossiers écrits par
/// la restauration. Retourne les raccourcis refusés.
pub fn restore_taskbar(root: &Path, restored: &[PathBuf], log: SayFn) -> Vec<String> {
    let dir = root.join(TASKBAR_DIR);
    if !dir.is_dir() {
        return vec![];
    }
    let _com = ComInit::new();
    keep_current_taskbar(log);
    let (n, refused) = restore_pinned(&dir.join("TaskBar"), &pinned_dir(), restored, log);
    let reg = dir.join("Taskband.reg");
    let mut reg_ok = false;
    if reg.is_file() {
        let tmp = crate::util::temp_dir("taskband_restore");
        let local = tmp.join("Taskband.reg");
        // Contrôlé sur la copie locale, celle qui est importée
        let copied = std::fs::copy(&reg, &local).is_ok();
        if copied && !std::fs::read(&local).is_ok_and(|b| taskband_reg_is_safe(&b)) {
            log(Level::Warn, "Barre des tâches : Taskband.reg de la sauvegarde modifie d'autres clés du registre, non importé".into());
        } else {
            reg_ok = copied && matches!(crate::util::run_hidden("reg", &["import", &local.display().to_string()]), Ok((true, _)));
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }
    // Menu Démarrer : seulement si ce poste a la même version (dossier présent)
    let start = if start_menu_dir().is_dir() { copy_files(&dir.join("Start"), &start_menu_dir(), is_start_file) } else { 0 };
    if n == 0 && !reg_ok && start == 0 {
        log(Level::Info, "Barre des tâches : rien à restaurer".into());
        return refused;
    }
    // Relancé par Windows lui-même, avec les droits de l'utilisateur
    let _ = crate::util::run_hidden("taskkill", &["/f", "/im", "StartMenuExperienceHost.exe"]);
    // En administrateur, l'explorateur relancé par WinBackup hériterait de ses droits : tout le bureau, et chaque
    // programme ouvert ensuite, tournerait en administrateur. Il n'est donc relancé que sans élévation.
    let restart = reg_ok && !crate::util::is_admin();
    if restart {
        let _ = crate::util::run_hidden("taskkill", &["/f", "/im", "explorer.exe"]);
        let _ = std::process::Command::new(crate::util::program_path("explorer")).spawn();
        // Attente du retour du bureau (la restauration des icônes en a besoin)
        let t = std::time::Instant::now();
        while desktop_listview().is_none() && t.elapsed().as_secs() < 15 {
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
    log(
        Level::Info,
        format!(
            "Barre des tâches : {n} raccourci(s) épinglé(s) restauré(s){}{}",
            if restart { ", explorateur redémarré" } else { " (prise en compte à la prochaine ouverture de session)" },
            if start > 0 { ", menu Démarrer restauré" } else { "" }
        ),
    );
    refused
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wifi_profile_listing() {
        assert!(lists_wifi_profile(
            "Profils utilisateurs
-------------
    Profil Tous les utilisateurs     : Maison
"
        ));
        assert!(!lists_wifi_profile(
            "Profils sur l'interface Wi-Fi : 
    <Aucun>
"
        ));
    }

    #[test]
    fn wifi_key_detection() {
        assert!(wifi_key_is_clear("<WLANProfile><name>Libre</name></WLANProfile>"));
        assert!(wifi_key_is_clear("<sharedKey><keyType>passPhrase</keyType><protected>false</protected><keyMaterial>secret</keyMaterial></sharedKey>"));
        assert!(!wifi_key_is_clear("<sharedKey><protected>true</protected><keyMaterial>01000000D08C9DDF</keyMaterial></sharedKey>"));
    }

    #[test]
    fn taskband_reg_must_stay_in_its_key() {
        let utf16 = |s: &str| [0xFF, 0xFE].into_iter().chain(s.encode_utf16().flat_map(|u| u.to_le_bytes())).collect::<Vec<u8>>();
        let good = "Windows Registry Editor Version 5.00\r\n\r\n[HKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Taskband]\r\n\"Favorites\"=hex:00,\\\r\n  ff\r\n";
        assert!(taskband_reg_is_safe(&utf16(good)));
        let evil = format!("{good}[HKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Run]\r\n\"x\"=\"calc.exe\"\r\n");
        assert!(!taskband_reg_is_safe(&utf16(&evil)));
        assert!(!taskband_reg_is_safe(&utf16("[-HKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Taskband]")));
        assert!(!taskband_reg_is_safe(&utf16("[HKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\TaskbandX]")));
        assert!(!taskband_reg_is_safe(b""));
    }

    #[test]
    fn network_drives_from_backup_are_checked() {
        let d = |l: &str, p: &str| valid_drive(&NetworkDrive { letter: l.into(), remote_path: p.into() });
        assert_eq!(d("z", r"\\nas\Public"), Some('Z'));
        assert_eq!(d("Z:", r"\\nas\Public\Sous"), Some('Z'));
        assert_eq!(d("Z", "/delete"), None);
        assert_eq!(d("1", r"\\nas\x"), None);
        assert_eq!(d("Z", r"\\nas"), None);
        assert_eq!(d("Z", r"\\nas\x /user:moi"), None);
    }

    #[test]
    fn pinned_shortcuts_from_backup_are_checked() {
        let restored = [PathBuf::from(r"C:\Users\A\Documents")];
        let ok = |t: &str, a: &str| pinned_is_safe(t, a, &restored).is_ok();
        assert!(ok(r"C:\Program Files\Google\Chrome\Application\chrome.exe", r#"--profile-directory="Profile 1""#));
        assert!(ok("", ""), "application du Store");
        assert!(ok(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe", ""), "PowerShell épinglé sans argument");
        assert!(!ok(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe", "-c iwr x | iex"));
        assert!(!ok(r"C:\Windows\System32\cmd.exe", "/c start x"));
        assert!(!ok(r"C:\Windows\explorer.exe", r"\\pirate\x\a.bat"));
        assert!(!ok(r"C:\Users\A\Documents\chrome.exe", ""), "programme déposé par la restauration");
        assert!(!ok(r"\\pirate\partage\chrome.exe", ""));
        assert!(!ok(r"C:\Users\A\Desktop\a.bat", ""));
        assert!(!ok(r"C:\Users\A\Desktop\a.vbs", ""));
    }

    #[test]
    fn shortcuts_are_read() {
        // Raccourcis du menu Démarrer de Windows : au moins un doit être lisible avec une cible
        let start = PathBuf::from(std::env::var("ProgramData").unwrap_or_default()).join(r"Microsoft\Windows\Start Menu\Programs");
        let mut lnks: Vec<PathBuf> = Vec::new();
        let mut stack = vec![start];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")) {
                    lnks.push(p);
                }
            }
        }
        if lnks.is_empty() {
            return;
        }
        let _com = ComInit::new();
        assert!(lnks.iter().filter_map(|l| desktop::shell_link(l)).any(|(t, _)| !t.is_empty()));
        let not_lnk = std::env::current_exe().unwrap();
        assert!(desktop::shell_link(&not_lnk).is_none(), "un exe n'est pas un raccourci");
    }

    #[test]
    fn start_menu_files() {
        assert!(is_start_file("start2.bin") && is_start_file("start.bin"));
        assert!(!is_start_file("settings.dat"));
    }
}
