//! Versions des applications dont les profils sont repris : relevé, mise à jour (winget, ou site de l'éditeur en repli)
//! et comparaison entre postes.

use crate::copy::Shared;
use crate::ops::Level;
use crate::profiles::{self, Profile};
use crate::util::wide;
use serde_json::{json, Map, Value};
use std::cmp::Ordering;
use std::ffi::OsStr;
use std::path::Path;
use std::time::{Duration, Instant};
use winreg::enums::*;
use winreg::RegKey;

pub const VERSIONS_FILE: &str = "app_versions.json";
/// Au-delà, on n'attend plus la mise à jour d'une application.
const UPDATE_TIMEOUT: Duration = Duration::from_secs(600);

#[derive(Clone, Debug, PartialEq)]
pub struct Installed {
    pub version: String,
    /// Identifiant winget ; `None` = pas de mise à jour automatique (Outlook suit Office).
    pub winget: Option<String>,
}

// ───────────────────────── Relevé ─────────────────────────

/// Version d'un exécutable d'après « App Paths ».
fn exe_version(exe: &str) -> Option<String> {
    let key = format!(r"Software\Microsoft\Windows\CurrentVersion\App Paths\{exe}");
    [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE].into_iter().find_map(|h| {
        let path: String = RegKey::predef(h).open_subkey(&key).ok()?.get_value("").ok()?;
        file_version(Path::new(path.trim_matches('"')))
    })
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
        _ => false,
    }
}

/// Identifiant winget. Firefox et Thunderbird : un paquet par langue (« Mozilla Firefox ESR (x64 fr) »),
/// à respecter sous peine de changer la langue de l'application.
fn winget_id(app: &str, entry: &str) -> Option<String> {
    Some(match app {
        "Chrome" => "Google.Chrome".into(),
        "Edge" => "Microsoft.Edge".into(),
        "Brave" => "Brave.Brave".into(),
        "Vivaldi" => "Vivaldi.Vivaldi".into(),
        "Opera" => "Opera.Opera".into(),
        "Firefox" | "Thunderbird" => {
            let lang = entry.rsplit_once('(')?.1.trim_end_matches(')').split_whitespace().last()?;
            let esr = if entry.contains(" ESR") { ".ESR" } else { "" };
            let lang = if lang == "en-US" { String::new() } else { format!(".{lang}") };
            format!("Mozilla.{app}{esr}{lang}")
        }
        _ => return None,
    })
}

pub fn installed(app: &str) -> Option<Installed> {
    if app == "Outlook" {
        let k = RegKey::predef(HKEY_LOCAL_MACHINE)
            .open_subkey_with_flags(r"SOFTWARE\Microsoft\Office\ClickToRun\Configuration", KEY_READ | KEY_WOW64_64KEY)
            .ok()?;
        return Some(Installed { version: k.get_value("VersionToReport").ok()?, winget: None });
    }
    // Chrome et Edge : l'exécutable fait foi (l'entrée du registre est parfois en retard)
    let exe = match app {
        "Chrome" => exe_version("chrome.exe"),
        "Edge" => exe_version("msedge.exe"),
        _ => None,
    };
    let entry = uninstall_entries().into_iter().filter(|(n, _)| entry_matches(app, n)).max_by(|a, b| compare(&a.1, &b.1));
    let name = entry.as_ref().map(|e| e.0.clone()).unwrap_or_default();
    let version = exe.or(entry.map(|e| e.1))?;
    Some(Installed { version, winget: winget_id(app, &name) })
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

// ───────────────────────── Mise à jour ─────────────────────────

enum Update {
    Done,
    AlreadyLatest,
    Failed(String),
}

fn winget_available() -> bool {
    crate::util::run_hidden("winget", &["--version"]).is_ok_and(|r| r.0)
}

/// Lance la commande sans fenêtre et attend son code de sortie (annulation et délai respectés).
fn run_wait(cmd: &mut std::process::Command, shared: &Shared) -> Result<u32, String> {
    use std::os::windows::process::CommandExt;
    use std::process::Stdio;
    let mut child = cmd.creation_flags(0x0800_0000).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|e| e.to_string())?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(s)) => return Ok(s.code().unwrap_or(-1) as u32),
            Ok(None) if shared.cancelled() || start.elapsed() > UPDATE_TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(if shared.cancelled() { "annulée".into() } else { "délai de 10 min dépassé".into() });
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(300)),
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// Met à jour vers `version`, ou vers la dernière publiée.
fn winget_upgrade(id: &str, version: Option<&str>, shared: &Shared) -> Update {
    let mut cmd = std::process::Command::new("winget");
    cmd.args(["upgrade", "--id", id, "--exact", "--source", "winget", "--silent", "--disable-interactivity"]);
    cmd.args(["--accept-source-agreements", "--accept-package-agreements"]);
    if let Some(v) = version {
        cmd.args(["--version", v]);
    }
    match run_wait(&mut cmd, shared) {
        Ok(0) => Update::Done,
        Ok(0x8A15_002B) => Update::AlreadyLatest, // aucune mise à jour applicable
        Ok(0x8A15_0014) => Update::Failed("application non reconnue par winget".into()),
        Ok(c) => Update::Failed(format!("winget, code 0x{c:08X}")),
        Err(e) => Update::Failed(e),
    }
}

/// Signature Authenticode valide et émise par `signer` ?
fn signed_by(file: &Path, signer: &str) -> Result<(), String> {
    let script = format!(
        "$s = Get-AuthenticodeSignature -LiteralPath {}; \"$($s.Status)|$($s.SignerCertificate.Subject)\"",
        crate::util::ps_quote(&file.to_string_lossy())
    );
    let out = crate::util::run_hidden("powershell", &["-NoProfile", "-NonInteractive", "-Command", &script]).map_err(|e| e.to_string())?.1;
    let (status, subject) = out.trim().split_once('|').unwrap_or((out.trim(), ""));
    match status {
        "Valid" if subject.contains(&format!("O={signer}")) || subject.contains(&format!("O=\"{signer}")) => Ok(()),
        "Valid" => Err(format!("signé par un autre éditeur ({subject})")),
        s => Err(format!("signature invalide ({s})")),
    }
}

/// Télécharge l'installateur officiel, vérifie sa signature et l'exécute.
fn direct_install(app: &str, inst: &Installed, version: Option<&str>, shared: &Shared) -> Update {
    let Some(i) = crate::official::installer(app, inst, version) else { return Update::Failed("pas d'installateur officiel connu".into()) };
    let dir = crate::util::temp_dir(&format!("maj_{}", app.to_lowercase()));
    let file = dir.join(if i.msi { "setup.msi" } else { "setup.exe" });
    let res = (|| {
        let mut dl = crate::official::curl_command();
        dl.args(["--max-time", "900", "--user-agent", "WinBackup", "--output"]).arg(&file).arg(&i.url);
        match run_wait(&mut dl, shared)? {
            0 => {}
            c => return Err(format!("téléchargement impossible (curl, code {c})")),
        }
        signed_by(&file, i.signer)?;
        let mut cmd = if i.msi {
            // /passive : barre de progression seule, mais l'élévation (UAC) reste possible
            let mut c = std::process::Command::new("msiexec");
            c.arg("/i").arg(&file).args(["/passive", "/norestart"]);
            c
        } else {
            let mut c = std::process::Command::new(&file);
            c.args(&i.args);
            c
        };
        match run_wait(&mut cmd, shared)? {
            0 | 3010 => Ok(()),
            c => Err(format!("installateur, code {c}")),
        }
    })();
    let _ = std::fs::remove_dir_all(&dir);
    match res {
        Ok(()) => Update::Done,
        Err(e) => Update::Failed(e),
    }
}

/// Ce qu'il faut faire d'une application, selon la version de l'ancien poste (`None` = inconnue, ou sauvegarde).
#[derive(Debug, PartialEq)]
enum Plan {
    /// Déjà identique ou plus récente que l'ancien poste
    Keep,
    ToVersion(String),
    ToLatest,
}

fn plan(current: &str, wanted: Option<&str>) -> Plan {
    match wanted {
        None => Plan::ToLatest,
        Some(w) if compare(current, w) == Ordering::Less => Plan::ToVersion(w.to_string()),
        Some(_) => Plan::Keep,
    }
}

type Log<'a> = &'a dyn Fn(Level, String);

/// Met à jour les applications ; retourne les avertissements à reporter.
fn update_all(apps: &[&Profile], wanted: &dyn Fn(&str) -> Option<String>, shared: &Shared, log: Log) -> Vec<String> {
    let mut warnings = Vec::new();
    let mut winget: Option<bool> = None;
    for p in apps {
        if shared.cancelled() {
            break;
        }
        let Some(before) = installed(p.name) else { continue };
        let target = wanted(p.name);
        let todo = plan(&before.version, target.as_deref());
        // Sans identifiant (Outlook) : la comparaison des versions signalera l'écart
        let (Some(id), true) = (&before.winget, todo != Plan::Keep) else { continue };
        if profiles::is_running(p.process) {
            warnings.push(format!("{} non mis à jour : application ouverte", p.display));
            continue;
        }
        let has_winget = *winget.get_or_insert_with(|| {
            let ok = winget_available();
            if !ok {
                log(Level::Info, "winget absent de ce poste : mises à jour depuis les sites des éditeurs".into());
            }
            ok
        });
        shared.set_current(&format!("Mise à jour de {}…", p.display));
        log(Level::Info, format!("{} {} : recherche de mise à jour…", p.display, before.version));
        let wanted_version = match &todo {
            Plan::ToVersion(v) => Some(v.as_str()),
            _ => None,
        };
        let mut res = if has_winget { winget_upgrade(id, wanted_version, shared) } else { Update::Failed("winget absent".into()) };
        // Version exacte non publiée par winget : la dernière disponible
        if has_winget && wanted_version.is_some() && matches!(res, Update::Failed(_)) && !shared.cancelled() {
            res = winget_upgrade(id, None, shared);
        }
        let mut after = installed(p.name).map(|i| i.version).unwrap_or_default();
        // Repli : site de l'éditeur quand winget est absent, échoue ou est en retard sur la version visée
        let goal = wanted_version.map(str::to_string).or_else(|| crate::official::latest(p.name, &before));
        if !shared.cancelled() && goal.as_deref().is_some_and(|g| compare(&after, g) == Ordering::Less) && crate::official::has_installer(p.name) {
            log(Level::Info, format!("{} {after} : téléchargement depuis le site de l'éditeur…", p.display));
            let direct = direct_install(p.name, &before, wanted_version, shared);
            after = installed(p.name).map(|i| i.version).unwrap_or_default();
            res = match (direct, res) {
                (Update::Failed(d), Update::Failed(w)) if has_winget => Update::Failed(format!("{w} ; site de l'éditeur : {d}")),
                (Update::Failed(d), Update::Failed(_)) => Update::Failed(format!("site de l'éditeur : {d}")),
                (Update::Failed(d), _) => Update::Failed(format!("winget en retard ; site de l'éditeur : {d}")),
                (ok, _) => ok,
            };
        }
        match res {
            _ if compare(&after, &before.version) == Ordering::Greater => log(Level::Info, format!("{} mis à jour : {} → {after}", p.display, before.version)),
            Update::Failed(e) => warnings.push(format!("{} {} non mis à jour : {e}", p.display, before.version)),
            Update::Done => warnings.push(format!("{} : mise à jour lancée mais version inchangée ({after})", p.display)),
            Update::AlreadyLatest => log(Level::Info, format!("{} {after} : déjà à jour", p.display)),
        }
    }
    warnings
}

fn read_versions(root: &Path) -> Map<String, Value> {
    std::fs::read_to_string(root.join(VERSIONS_FILE))
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(s.trim_start_matches('\u{feff}')).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

/// Les éléments qui ne sont pas des applications (signatures) n'ont pas de version.
fn has_version(p: &Profile) -> bool {
    !p.process.is_empty()
}

/// Sauvegarde : met à jour (si demandé) puis note les versions dans la sauvegarde.
pub fn before_backup(apps: &[&Profile], root: &Path, update: bool, shared: &Shared, log: Log) -> Vec<String> {
    let apps: Vec<&Profile> = apps.iter().copied().filter(|p| has_version(p)).collect();
    let mut warnings = if update { update_all(&apps, &|_| None, shared, log) } else { vec![] };
    let mut v = read_versions(root);
    for p in &apps {
        match installed(p.name) {
            Some(i) => {
                log(Level::Info, format!("Version de {} : {}", p.display, i.version));
                v.insert(p.name.into(), json!({ "Version": i.version }));
            }
            None => {
                v.remove(p.name);
            }
        }
    }
    if !v.is_empty() {
        let text = serde_json::to_string_pretty(&Value::Object(v)).unwrap_or_default();
        if let Err(e) = std::fs::write(root.join(VERSIONS_FILE), text) {
            warnings.push(format!("Versions des applications non enregistrées : {e}"));
        }
    }
    warnings
}

/// Restauration : amène ce poste à la version de l'ancien (si demandé) puis signale les écarts.
pub fn before_restore(apps: &[&Profile], root: &Path, update: bool, shared: &Shared, log: Log) -> Vec<String> {
    let apps: Vec<&Profile> = apps.iter().copied().filter(|p| has_version(p)).collect();
    let saved = read_versions(root);
    let wanted = |n: &str| saved.get(n).and_then(|v| v["Version"].as_str()).map(str::to_string);
    let mut warnings = if update { update_all(&apps, &wanted, shared, log) } else { vec![] };
    for p in &apps {
        let now = installed(p.name).map(|i| i.version);
        let (warn, msg) = verdict(p.display, wanted(p.name).as_deref(), now.as_deref());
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

/// Dernière version publiée : site de l'éditeur d'abord (winget est parfois en retard), winget sinon.
pub fn latest(app: &str, inst: &Installed) -> Option<String> {
    crate::official::latest(app, inst).or_else(|| inst.winget.as_deref().and_then(winget_latest))
}

fn winget_latest(id: &str) -> Option<String> {
    let args = ["show", "--id", id, "--exact", "--source", "winget", "--disable-interactivity", "--accept-source-agreements"];
    match crate::util::run_hidden("winget", &args) {
        Ok((true, out)) => parse_latest(&out),
        _ => None,
    }
}

/// « Version: 160.0 » (anglais) ou « Version : 160.0 » (français).
fn parse_latest(out: &str) -> Option<String> {
    out.lines()
        .filter_map(|l| l.trim_start().strip_prefix("Version"))
        .filter_map(|r| r.trim_start_matches(['\u{a0}', ' ']).strip_prefix(':'))
        .map(|v| v.trim().to_string())
        .find(|v| v.starts_with(|c: char| c.is_ascii_digit()))
}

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
            Ordering::Less => (Mark::Update, format!("Mise à jour disponible : {} → {l}", i.version)),
            Ordering::Equal => (Mark::Good, format!("À jour ({l})")),
            Ordering::Greater => (Mark::Good, format!("{} : plus récente que la dernière version publiée ({l})", i.version)),
        },
        None if i.winget.is_none() => (Mark::Unknown, "Mise à jour gérée par l'application (Office)".into()),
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
pub fn saved_apps(root: &Path) -> Vec<(&'static str, &'static str, Option<String>)> {
    let saved = read_versions(root);
    profiles::all_profiles()
        .iter()
        .filter(|p| has_version(p) && root.join(crate::ops::PROFILES_DIR).join(p.name).is_dir())
        .map(|p| (p.name, p.display, saved.get(p.name).and_then(|v| v["Version"].as_str()).map(str::to_string)))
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
    fn mozilla_package_keeps_language() {
        assert_eq!(winget_id("Firefox", "Mozilla Firefox (x64 fr)").as_deref(), Some("Mozilla.Firefox.fr"));
        assert_eq!(winget_id("Firefox", "Mozilla Firefox ESR (x64 fr)").as_deref(), Some("Mozilla.Firefox.ESR.fr"));
        assert_eq!(winget_id("Thunderbird", "Mozilla Thunderbird (x64 en-US)").as_deref(), Some("Mozilla.Thunderbird"));
        assert_eq!(winget_id("Firefox", "Mozilla Firefox"), None);
        assert_eq!(winget_id("Outlook", ""), None);
    }

    #[test]
    fn webview_is_not_edge() {
        assert!(entry_matches("Edge", "Microsoft Edge") && !entry_matches("Edge", "Microsoft Edge WebView2 Runtime"));
        assert!(entry_matches("Opera", "Opera Stable 140.0.6074.36"));
    }

    #[test]
    fn plan_never_downgrades() {
        assert_eq!(plan("158.0", Some("158.0")), Plan::Keep);
        assert_eq!(plan("159.0", Some("158.0")), Plan::Keep);
        assert_eq!(plan("157.0", Some("158.0")), Plan::ToVersion("158.0".into()));
        assert_eq!(plan("157.0", None), Plan::ToLatest);
    }

    #[test]
    fn marks() {
        assert_eq!(parse_latest("Found X\nVersion: 160.0.1\nPublisher: M").as_deref(), Some("160.0.1"));
        assert_eq!(parse_latest("Version\u{a0}: 160.0\r\n").as_deref(), Some("160.0"));
        assert_eq!(parse_latest("Aucun package"), None);
        let st = |v: &str, l: Option<&str>| AppState {
            installed: Some(Installed { version: v.into(), winget: Some("x".into()) }),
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

    /// Lecture seule : cargo test -- --ignored live_versions --nocapture
    #[test]
    #[ignore]
    fn live_versions() {
        for p in profiles::all_profiles() {
            let i = installed(p.name);
            let l = i.as_ref().and_then(|i| i.winget.as_deref().and_then(winget_latest));
            let o = i.as_ref().and_then(|i| crate::official::latest(p.name, i));
            println!("{} {i:?} winget {l:?} éditeur {o:?}", p.name);
        }
        println!("winget {}", winget_available());
    }
}
