//! Versions des applications dont les profils sont repris : relevé, dernière version publiée (sites des éditeurs)
//! et comparaison entre postes. Rien n'est mis à jour automatiquement : les écarts sont seulement signalés.

use crate::profiles::{self, Profile, PROFILES_DIR};
use crate::util::{wide, Level};
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use winreg::enums::*;
use winreg::RegKey;

#[derive(Clone, Debug, PartialEq)]
pub struct Installed {
    pub version: String,
    /// Dernière version consultable sur le site de l'éditeur (pas Outlook : mises à jour gérées par Office).
    pub tracked: bool,
    /// Firefox ESR (canal à comparer avec la dernière ESR, pas avec la version mensuelle).
    pub esr: bool,
}

// ───────────────────────── Relevé ─────────────────────────

/// Chemin d'un exécutable d'après « App Paths » (utilisateur d'abord, comme Windows).
pub fn app_path(exe: &str) -> Option<PathBuf> {
    let key = format!(r"Software\Microsoft\Windows\CurrentVersion\App Paths\{exe}");
    [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE].into_iter().find_map(|h| {
        let path: String = RegKey::predef(h).open_subkey(&key).ok()?.get_value("").ok()?;
        let path = PathBuf::from(path.trim_matches('"'));
        path.is_file().then_some(path)
    })
}

/// Version d'un exécutable d'après « App Paths ».
fn exe_version(exe: &str) -> Option<String> {
    file_version(&app_path(exe)?)
}

fn file_version(p: &Path) -> Option<String> {
    use windows_sys::Win32::Storage::FileSystem::*;
    let w = wide(p.as_os_str());
    unsafe {
        let n = GetFileVersionInfoSizeW(w.as_ptr(), std::ptr::null_mut());
        if n == 0 {
            return None;
        }
        // Alignement sur 4 octets
        let mut buf = vec![0u32; n as usize / 4 + 1];
        if GetFileVersionInfoW(w.as_ptr(), 0, n, buf.as_mut_ptr() as *mut _) == 0 {
            return None;
        }
        let (mut info, mut len) = (std::ptr::null_mut(), 0u32);
        let root = wide(OsStr::new("\\"));
        if VerQueryValueW(buf.as_ptr() as *const _, root.as_ptr(), &mut info, &mut len) == 0 || info.is_null() {
            return None;
        }
        let i = &*(info as *const VS_FIXEDFILEINFO);
        let (a, b) = (i.dwFileVersionMS, i.dwFileVersionLS);
        Some(format!("{}.{}.{}.{}", a >> 16, a & 0xFFFF, b >> 16, b & 0xFFFF))
    }
}

/// (nom, version) des programmes installés.
fn uninstall_entries() -> Vec<(String, String)> {
    let base = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";
    let mut v = Vec::new();
    for (hive, view) in [(HKEY_CURRENT_USER, 0), (HKEY_LOCAL_MACHINE, KEY_WOW64_64KEY), (HKEY_LOCAL_MACHINE, KEY_WOW64_32KEY)] {
        let Ok(k) = RegKey::predef(hive).open_subkey_with_flags(base, KEY_READ | view) else { continue };
        for s in k.enum_keys().flatten() {
            let Ok(e) = k.open_subkey(&s) else { continue };
            if let (Ok(n), Ok(ver)) = (e.get_value::<String, _>("DisplayName"), e.get_value::<String, _>("DisplayVersion")) {
                v.push((n, ver));
            }
        }
    }
    v
}

/// L'entrée « Programmes installés » correspond-elle à cette application ?
fn entry_matches(app: &str, name: &str) -> bool {
    let n = name.to_lowercase();
    match app {
        "Chrome" => n == "google chrome",
        "Edge" => n == "microsoft edge",
        "Brave" => n == "brave",
        "Vivaldi" => n == "vivaldi",
        "Opera" => n.starts_with("opera stable"),
        "Firefox" => n.starts_with("mozilla firefox"),
        "Thunderbird" => n.starts_with("mozilla thunderbird"),
        _ => profiles::extra_entry(app).is_some_and(|e| n.starts_with(e)),
    }
}

/// Versions installées de plusieurs applications ; la liste des programmes installés (registre) n'est lue qu'une fois.
pub fn installed_all(apps: &[&str]) -> Vec<Option<Installed>> {
    let entries = uninstall_entries();
    apps.iter().map(|app| installed_from(app, &entries)).collect()
}

#[cfg(test)]
pub fn installed(app: &str) -> Option<Installed> {
    installed_from(app, &uninstall_entries())
}

fn installed_from(app: &str, entries: &[(String, String)]) -> Option<Installed> {
    if app == "Outlook" {
        let k = RegKey::predef(HKEY_LOCAL_MACHINE)
            .open_subkey_with_flags(r"SOFTWARE\Microsoft\Office\ClickToRun\Configuration", KEY_READ | KEY_WOW64_64KEY)
            .ok()?;
        return Some(Installed { version: k.get_value("VersionToReport").ok()?, tracked: false, esr: false });
    }
    // Chrome et Edge : l'exécutable fait foi (l'entrée du registre est parfois en retard)
    let exe = match app {
        "Chrome" => exe_version("chrome.exe"),
        "Edge" => exe_version("msedge.exe"),
        _ => None,
    };
    let entry = entries.iter().filter(|(n, _)| entry_matches(app, n)).max_by(|a, b| compare(&a.1, &b.1));
    if entry.is_none() && app == "Firefox" {
        let version = profiles::last_firefox_version(&profiles::store_firefox()?)?;
        return Some(Installed { version, tracked: true, esr: false });
    }
    let esr = entry.is_some_and(|e| e.0.contains(" ESR"));
    let version = exe.or_else(|| entry.map(|e| e.1.clone()))?;
    Some(Installed { version, tracked: crate::official::is_tracked(app), esr })
}

fn numbers(v: &str) -> Vec<u64> {
    let mut n: Vec<u64> = v.split('.').map(|p| p.chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().unwrap_or(0)).collect();
    while n.last() == Some(&0) {
        n.pop();
    }
    n
}

pub fn compare(a: &str, b: &str) -> Ordering {
    numbers(a).cmp(&numbers(b))
}

fn same_major(a: &str, b: &str) -> bool {
    numbers(a).first() == numbers(b).first()
}

/// Les éléments qui ne sont pas des applications (signatures) n'ont pas de version.
fn has_version(p: &Profile) -> bool {
    !p.process.is_empty()
}

type Log<'a> = &'a dyn Fn(Level, String);

/// Sauvegarde : relève les versions (`versions` : nom → version, celles d'une sauvegarde précédente conservées pour
/// les applications non reprises cette fois).
pub fn before_backup(apps: &[&Profile], versions: &mut BTreeMap<String, String>, log: Log) {
    let apps: Vec<&Profile> = apps.iter().copied().filter(|p| has_version(p)).collect();
    let found = installed_all(&apps.iter().map(|p| p.name).collect::<Vec<_>>());
    for (p, found) in apps.into_iter().zip(found) {
        match found {
            Some(i) => {
                log(Level::Info, format!("Version de {} : {}", p.display, i.version));
                versions.insert(p.name.into(), i.version);
            }
            None => {
                versions.remove(p.name);
            }
        }
    }
}

/// Restauration : signale les écarts de version entre l'ancien poste et celui-ci (à mettre à jour à la main).
pub fn before_restore(apps: &[&Profile], saved: &BTreeMap<String, String>, log: Log) -> Vec<String> {
    let mut warnings = Vec::new();
    let apps: Vec<&Profile> = apps.iter().copied().filter(|p| has_version(p)).collect();
    let found = installed_all(&apps.iter().map(|p| p.name).collect::<Vec<_>>());
    for (p, found) in apps.into_iter().zip(found) {
        let now = found.map(|i| i.version);
        // Version non reconnue, mais navigateur déjà utilisé sur ce poste : il y est installé
        if now.is_none() && profiles::is_extra(p.name) && p.available() {
            log(Level::Info, format!("{} : version non identifiée sur ce poste", p.display));
            continue;
        }
        let (warn, msg) = verdict(p.display, saved.get(p.name).map(String::as_str), now.as_deref());
        if warn {
            warnings.push(msg);
        } else {
            log(Level::Info, msg);
        }
    }
    warnings
}

/// Comparaison ancien poste / ce poste : (à signaler, message).
fn verdict(app: &str, old: Option<&str>, now: Option<&str>) -> (bool, String) {
    match (old, now) {
        (_, None) => (true, format!("{app} n'est pas installé sur ce poste : l'installer pour utiliser le profil restauré")),
        (None, Some(n)) => (false, format!("{app} {n} (version de l'ancien poste inconnue)")),
        (Some(o), Some(n)) => match compare(n, o) {
            Ordering::Equal => (false, format!("{app} {n} : même version que l'ancien poste")),
            Ordering::Less => (true, format!("{app} {n} est plus ancien que sur l'ancien poste ({o}) : le mettre à jour avant de l'ouvrir")),
            Ordering::Greater => {
                (!same_major(n, o), format!("{app} {n} est plus récent que sur l'ancien poste ({o}) : pour des versions identiques, mettre à jour l'ancien poste et refaire la sauvegarde"))
            }
        },
    }
}

// ───────────────────────── État affiché ─────────────────────────

/// Version d'une application sur ce poste, pour l'affichage.
#[derive(Clone, Debug, Default)]
pub struct AppState {
    pub installed: Option<Installed>,
    pub latest: Option<String>,
    pub checking: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mark {
    Good,
    Update,
    Newer,
    Missing,
    Unknown,
    Checking,
}

/// Onglet Sauvegarde : à jour ou non ? (état, info-bulle)
pub fn update_mark(s: &AppState) -> (Mark, String) {
    let Some(i) = &s.installed else { return (Mark::Unknown, "Application non installée".into()) };
    match &s.latest {
        _ if s.checking => (Mark::Checking, "Recherche de mise à jour…".into()),
        Some(l) => match compare(&i.version, l) {
            Ordering::Less => {
                (Mark::Update, format!("Mise à jour disponible : {} → {l} (à installer depuis le site de l'éditeur ou l'application)", i.version))
            }
            Ordering::Equal => (Mark::Good, format!("À jour ({l})")),
            Ordering::Greater => (Mark::Good, format!("{} : plus récente que la dernière version publiée ({l})", i.version)),
        },
        None if !i.tracked => (Mark::Unknown, "Mise à jour gérée par l'application".into()),
        None => (Mark::Unknown, "Dernière version inconnue (hors ligne ?)".into()),
    }
}

/// Onglet Restauration : ce poste par rapport à l'ancien (état, texte court).
pub fn match_mark(old: Option<&str>, now: Option<&str>) -> (Mark, &'static str) {
    match (old, now) {
        (_, None) => (Mark::Missing, "Non installé"),
        (None, Some(_)) => (Mark::Unknown, "Ancienne version inconnue"),
        (Some(o), Some(n)) => match compare(n, o) {
            Ordering::Equal => (Mark::Good, "Identique"),
            Ordering::Less => (Mark::Update, "À mettre à jour"),
            Ordering::Greater if same_major(n, o) => (Mark::Good, "Un peu plus récent"),
            Ordering::Greater => (Mark::Newer, "Plus récent que l'ancien poste"),
        },
    }
}

/// Applications présentes dans une sauvegarde : (nom, affichage, version de l'ancien poste).
pub fn saved_apps(root: &Path, saved: &BTreeMap<String, String>) -> Vec<(&'static str, &'static str, Option<String>)> {
    profiles::all_profiles()
        .iter()
        .filter(|p| has_version(p) && root.join(PROFILES_DIR).join(p.name).is_dir())
        .map(|p| (p.name, p.display, saved.get(p.name).cloned()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_order() {
        assert_eq!(compare("158.0.9.1", "158.0.10"), Ordering::Less);
        assert_eq!(compare("160.0", "160.0.0.0"), Ordering::Equal);
        assert_eq!(compare("160.0.1esr", "160.0.1"), Ordering::Equal);
        assert!(same_major("158.1", "158.2") && !same_major("158.1", "159.1"));
    }

    #[test]
    fn webview_is_not_edge() {
        assert!(entry_matches("Edge", "Microsoft Edge") && !entry_matches("Edge", "Microsoft Edge WebView2 Runtime"));
        assert!(entry_matches("Opera", "Opera Stable 140.0.6074.36"));
    }

    #[test]
    fn marks() {
        let st = |v: &str, l: Option<&str>| AppState {
            installed: Some(Installed { version: v.into(), tracked: true, esr: false }),
            latest: l.map(str::to_string),
            checking: false,
        };
        assert_eq!(update_mark(&st("1.0", Some("2.0"))).0, Mark::Update);
        assert_eq!(update_mark(&st("2.0", Some("2.0"))).0, Mark::Good);
        assert_eq!(update_mark(&st("2.0", None)).0, Mark::Unknown);
        assert_eq!(match_mark(Some("2.0"), Some("1.0")).0, Mark::Update);
        assert_eq!(match_mark(Some("2.0"), None).0, Mark::Missing);
        assert_eq!(match_mark(Some("2.0"), Some("2.0")).0, Mark::Good);
    }

    #[test]
    fn verdicts() {
        assert!(verdict("X", Some("2.0"), Some("1.0")).0 && verdict("X", Some("1.0"), Some("2.0")).0 && verdict("X", Some("1.0"), None).0);
        assert!(!verdict("X", Some("1.0"), Some("1.1")).0 && !verdict("X", Some("1.0"), Some("1.0")).0 && !verdict("X", None, Some("1.0")).0);
    }

    /// Lecture seule, réseau : cargo test -- --ignored live_versions --nocapture
    #[test]
    #[ignore]
    fn live_versions() {
        for p in profiles::all_profiles() {
            let i = installed(p.name);
            let l = i.as_ref().and_then(|i| crate::official::latest(p.name, i));
            println!("{} {i:?} éditeur {l:?}", p.name);
        }
    }
}
