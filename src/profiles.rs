//! Profils navigateurs, messagerie et paramètres Office ; adaptation de `profiles.ini` (Firefox/Thunderbird).

use crate::paths::{app_data, local_app_data};
use crate::util::read_json;
use std::path::PathBuf;

/// Dossier des profils dans la sauvegarde
pub const PROFILES_DIR: &str = "Profiles";

#[derive(Clone, Debug)]
pub struct Profile {
    /// Nom du dossier dans `Profiles\` de la sauvegarde
    pub name: &'static str,
    pub display: &'static str,
    /// Processus à fermer avant la copie (vide = aucun)
    pub process: &'static str,
    pub path: PathBuf,
    pub selected: bool,
}

impl Profile {
    pub fn available(&self) -> bool {
        self.path.is_dir()
    }
    pub fn is_mozilla(&self) -> bool {
        matches!(self.name, "Firefox" | "Thunderbird")
    }
}

pub fn all_profiles() -> Vec<Profile> {
    let la = local_app_data();
    let ra = app_data();
    let p = |name, display, process, path: PathBuf| Profile { name, display, process, path, selected: false };
    // Firefox du Microsoft Store : ses données sont rangées ailleurs, mais c'est le même profil. Une sauvegarde de l'un
    // se restaure donc dans l'autre
    let firefox = Some(ra.join(r"Mozilla\Firefox\Profiles")).filter(|p| p.is_dir()).or_else(store_firefox);
    let extras = EXTRAS.iter().map(|e| p(e.name, e.display, e.process, if e.roaming { &ra } else { &la }.join(e.path)));
    let mut v = vec![
        p("Chrome", "Chrome", "chrome", la.join(r"Google\Chrome\User Data")),
        p("Edge", "Edge", "msedge", la.join(r"Microsoft\Edge\User Data")),
        p("Firefox", "Firefox", "firefox", firefox.unwrap_or_else(|| ra.join(r"Mozilla\Firefox\Profiles"))),
        p("Opera", "Opera", "opera", ra.join(r"Opera Software\Opera Stable")),
        p("Brave", "Brave", "brave", la.join(r"BraveSoftware\Brave-Browser\User Data")),
        p("Vivaldi", "Vivaldi", "vivaldi", la.join(r"Vivaldi\User Data")),
        p("Thunderbird", "Thunderbird", "thunderbird", ra.join(r"Thunderbird\Profiles")),
        p("Outlook", "Outlook", "outlook", la.join(r"Microsoft\Outlook")),
        p("OutlookSignatures", "Signatures Outlook", "", ra.join(r"Microsoft\Signatures")),
    ];
    v.extend(extras);
    v
}

/// Navigateur Chromium moins courant : proposé seulement s'il est présent sur le poste.
struct Extra {
    name: &'static str,
    display: &'static str,
    process: &'static str,
    /// Sous `AppData\Roaming` (sinon `Local`)
    roaming: bool,
    path: &'static str,
    /// Début de son nom dans la liste des programmes installés
    entry: &'static str,
    passwords: &'static str,
}

const fn extra(name: &'static str, display: &'static str, process: &'static str, path: &'static str, entry: &'static str, passwords: &'static str) -> Extra {
    Extra { name, display, process, roaming: false, path, entry, passwords }
}

const CHROME_PASSWORDS: &str = "chrome://password-manager/passwords";
const EDGE_PASSWORDS: &str = "edge://wallet/passwords";
const BRAVE_PASSWORDS: &str = "brave://password-manager/passwords";

const EXTRAS: [Extra; 9] = [
    Extra { roaming: true, ..extra("OperaGX", "Opera GX", "opera", r"Opera Software\Opera GX Stable", "opera gx", "opera://password-manager/passwords") },
    extra("ChromeBeta", "Chrome Beta", "chrome", r"Google\Chrome Beta\User Data", "google chrome beta", CHROME_PASSWORDS),
    extra("ChromeDev", "Chrome Dev", "chrome", r"Google\Chrome Dev\User Data", "google chrome dev", CHROME_PASSWORDS),
    extra("ChromeCanary", "Chrome Canary", "chrome", r"Google\Chrome SxS\User Data", "google chrome canary", CHROME_PASSWORDS),
    extra("EdgeBeta", "Edge Beta", "msedge", r"Microsoft\Edge Beta\User Data", "microsoft edge beta", EDGE_PASSWORDS),
    extra("EdgeDev", "Edge Dev", "msedge", r"Microsoft\Edge Dev\User Data", "microsoft edge dev", EDGE_PASSWORDS),
    extra("EdgeCanary", "Edge Canary", "msedge", r"Microsoft\Edge SxS\User Data", "microsoft edge canary", EDGE_PASSWORDS),
    extra("BraveBeta", "Brave Beta", "brave", r"BraveSoftware\Brave-Browser-Beta\User Data", "brave beta", BRAVE_PASSWORDS),
    extra("BraveNightly", "Brave Nightly", "brave", r"BraveSoftware\Brave-Browser-Nightly\User Data", "brave nightly", BRAVE_PASSWORDS),
];

fn find_extra(name: &str) -> Option<&'static Extra> {
    EXTRAS.iter().find(|e| e.name == name)
}

pub fn is_extra(name: &str) -> bool {
    find_extra(name).is_some()
}

/// Début du nom, en minuscules, d'un navigateur moins courant dans la liste des programmes installés.
pub fn extra_entry(name: &str) -> Option<&'static str> {
    find_extra(name).map(|e| e.entry)
}

/// Dossier des profils de Firefox installé depuis le Microsoft Store, s'il a déjà été lancé.
pub fn store_firefox() -> Option<PathBuf> {
    std::fs::read_dir(local_app_data().join("Packages"))
        .ok()?
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().to_lowercase().starts_with("mozilla.firefox_"))
        .map(|e| e.path().join(r"LocalCache\Roaming\Mozilla\Firefox\Profiles"))
        .find(|p| p.is_dir())
}

/// Version de Firefox qui a ouvert un de ces profils en dernier (`compatibility.ini`) : celle du Microsoft Store n'est pas
/// dans la liste des programmes installés.
pub fn last_firefox_version(profiles: &std::path::Path) -> Option<String> {
    std::fs::read_dir(profiles)
        .ok()?
        .flatten()
        .filter_map(|e| std::fs::read_to_string(e.path().join("compatibility.ini")).ok())
        .filter_map(|t| t.lines().find_map(|l| l.strip_prefix("LastVersion=").map(|v| v.split('_').next().unwrap_or(v).trim().to_string())))
        .max_by(|a, b| crate::appver::compare(a, b))
}

/// Processus en cours : (nom d'exécutable en minuscules sans `.exe`, identifiant, session Windows).
fn processes() -> Vec<(String, u32, u32)> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
    use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
    let mut v = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return v;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snap, &mut e);
        while ok != 0 {
            let name = crate::util::from_wide_nul(&e.szExeFile).to_lowercase();
            let mut session = u32::MAX;
            ProcessIdToSessionId(e.th32ProcessID, &mut session);
            v.push((name.strip_suffix(".exe").unwrap_or(&name).to_string(), e.th32ProcessID, session));
            ok = Process32NextW(snap, &mut e);
        }
        CloseHandle(snap);
    }
    v
}

fn current_session() -> u32 {
    let mut s = u32::MAX;
    unsafe { windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId(std::process::id(), &mut s) };
    s
}

/// Processus de la session de l'utilisateur (sur un serveur à plusieurs sessions, ceux des autres ne sont pas touchés).
fn own_processes(wanted: &[String]) -> Vec<(String, u32)> {
    let me = current_session();
    processes().into_iter().filter(|(n, _, s)| *s == me && wanted.contains(n)).map(|(n, pid, _)| (n, pid)).collect()
}

fn taskkill(pids: &[u32], force: bool) {
    let mut cmd = crate::util::command("taskkill");
    for p in pids {
        cmd.arg("/PID").arg(p.to_string());
    }
    if force {
        cmd.arg("/F");
    }
    let _ = cmd.stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status();
}

/// Ferme les applications de cette session : d'abord proprement (le navigateur enregistre cookies, session, bases),
/// puis de force celles qui restent après 6 s. Retourne les applications qui tournaient.
pub fn close_processes(names: &[&str]) -> Vec<String> {
    let wanted: Vec<String> = names.iter().filter(|n| !n.is_empty()).map(|n| n.to_lowercase()).collect();
    let found = own_processes(&wanted);
    if found.is_empty() {
        return Vec::new();
    }
    let mut open: Vec<String> = found.iter().map(|(n, _)| n.clone()).collect();
    open.sort();
    open.dedup();
    taskkill(&found.iter().map(|(_, p)| *p).collect::<Vec<_>>(), false);
    let start = std::time::Instant::now();
    let mut left: Vec<u32> = found.iter().map(|(_, p)| *p).collect();
    while start.elapsed() < std::time::Duration::from_secs(6) {
        std::thread::sleep(std::time::Duration::from_millis(250));
        let now: Vec<u32> = own_processes(&wanted).into_iter().map(|(_, p)| p).collect();
        left.retain(|p| now.contains(p));
        if left.is_empty() {
            break;
        }
    }
    if !left.is_empty() {
        taskkill(&left, true);
        std::thread::sleep(std::time::Duration::from_millis(700));
    }
    open
}

/// Applications encore ouvertes malgré `close_processes` (lancées en administrateur, ou relancées par Windows).
pub fn still_running(names: &[&str]) -> Vec<String> {
    let wanted: Vec<String> = names.iter().filter(|n| !n.is_empty()).map(|n| n.to_lowercase()).collect();
    let mut left: Vec<String> = own_processes(&wanted).into_iter().map(|(n, _)| n).collect();
    left.sort();
    left.dedup();
    left
}

/// Navigateurs sélectionnés dont les mots de passe ne sont pas repris : (nom, affichage, page d'export).
pub fn password_pages(selected: &[Profile]) -> Vec<(&'static str, &'static str, &'static str)> {
    selected
        .iter()
        .filter_map(|p| {
            let url = match p.name {
                "Chrome" => CHROME_PASSWORDS,
                "Edge" => EDGE_PASSWORDS,
                "Opera" => "opera://password-manager/passwords",
                "Brave" => BRAVE_PASSWORDS,
                "Vivaldi" => "vivaldi://password-manager/settings",
                other => find_extra(other)?.passwords,
            };
            Some((p.name, p.display, url))
        })
        .collect()
}

// ───────────────────────── Liens vers les applications ─────────────────────────

/// Page à ouvrir pour l'utilisateur.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Page {
    /// Page interne d'un navigateur (`chrome://…`), ouverte dans ce navigateur
    InApp(&'static str),
    /// Page web de l'éditeur, ouverte dans le navigateur par défaut
    Web(&'static str),
}

impl Page {
    pub fn url(&self) -> &'static str {
        match self {
            Page::InApp(u) | Page::Web(u) => u,
        }
    }
}

/// Page de téléchargement de l'éditeur (application absente, ou en secours).
pub fn download_page(app: &str, esr: bool) -> Option<&'static str> {
    Some(match app {
        "Chrome" => "https://www.google.com/chrome/",
        "Edge" => "https://www.microsoft.com/edge/download",
        "Firefox" if esr => "https://www.mozilla.org/firefox/enterprise/",
        "Firefox" => "https://www.mozilla.org/firefox/new/",
        "Opera" => "https://www.opera.com/download",
        "Brave" => "https://brave.com/download/",
        "Vivaldi" => "https://vivaldi.com/download/",
        "Thunderbird" => "https://www.thunderbird.net/",
        "OperaGX" => "https://www.opera.com/gx",
        "ChromeBeta" => "https://www.google.com/chrome/beta/",
        "ChromeDev" => "https://www.google.com/chrome/dev/",
        "ChromeCanary" => "https://www.google.com/chrome/canary/",
        "EdgeBeta" | "EdgeDev" | "EdgeCanary" => "https://www.microsoft.com/edge/download/insider",
        "BraveBeta" => "https://brave.com/download-beta/",
        "BraveNightly" => "https://brave.com/download-nightly/",
        _ => return None,
    })
}

/// Où mettre à jour une application : la page « À propos » des navigateurs Chromium (elle lance la mise à jour),
/// sinon le site de l'éditeur (Firefox et Thunderbird proposent alors la dernière version).
pub fn update_page(app: &str, esr: bool) -> Option<Page> {
    Some(match app {
        "Chrome" => Page::InApp("chrome://settings/help"),
        "Edge" => Page::InApp("edge://settings/help"),
        "Brave" => Page::InApp("brave://settings/help"),
        "Opera" => Page::InApp("opera://about"),
        _ => Page::Web(download_page(app, esr)?),
    })
}

/// Exécutable d'un navigateur : « App Paths » (comme Windows), sinon ses emplacements d'installation habituels.
pub fn browser_exe(app: &str) -> Option<PathBuf> {
    let (exe, dirs): (&str, &[&str]) = match app {
        "Chrome" => ("chrome.exe", &[r"Google\Chrome\Application"]),
        "Edge" => ("msedge.exe", &[r"Microsoft\Edge\Application"]),
        "Brave" => ("brave.exe", &[r"BraveSoftware\Brave-Browser\Application"]),
        "Vivaldi" => ("vivaldi.exe", &[r"Vivaldi\Application"]),
        "Opera" => ("opera.exe", &[r"Programs\Opera", "Opera"]),
        "Firefox" => ("firefox.exe", &[r"Mozilla Firefox"]),
        "Thunderbird" => ("thunderbird.exe", &[r"Mozilla Thunderbird"]),
        _ => return None,
    };
    if let Some(p) = crate::appver::app_path(exe) {
        return Some(p);
    }
    let roots: Vec<PathBuf> = ["ProgramFiles", "ProgramFiles(x86)"].iter().filter_map(std::env::var_os).map(PathBuf::from).chain([local_app_data()]).collect();
    roots.iter().flat_map(|r| dirs.iter().map(move |d| r.join(d))).flat_map(|d| [d.join(exe), d.join("launcher.exe")]).find(|p| p.is_file())
}

/// Ouvre une page web, ou lance le navigateur d'une page interne. Les navigateurs Chromium refusent, par sécurité,
/// d'ouvrir une adresse `chrome://…` reçue en argument : le navigateur est seulement lancé, l'adresse reste à coller.
/// Renvoie `false` si rien n'a pu être ouvert.
pub fn open_page(app: &str, page: Page) -> bool {
    match page {
        Page::Web(url) => crate::util::shell_open(url, None),
        Page::InApp(_) => browser_exe(app).is_some_and(|exe| crate::util::shell_open(&exe.to_string_lossy(), None)),
    }
}

/// Navigateurs Chromium : leur `Local State` contient une clé de chiffrement propre au poste.
pub fn is_chromium(name: &str) -> bool {
    matches!(name, "Chrome" | "Edge" | "Brave" | "Vivaldi" | "Opera") || is_extra(name)
}

/// Restaure `Local State` (liste des profils, préférences globales) sans la clé de chiffrement de l'ancien poste :
/// celle du poste actuel est conservée, sinon retirée (le navigateur en recrée une). Sans cela, le navigateur
/// ne pourrait plus déchiffrer ses propres données sur le nouveau poste.
pub fn merge_local_state(backup_file: &std::path::Path, dest_file: &std::path::Path) -> Result<(), String> {
    let mut saved: serde_json::Value = read_json(backup_file).ok_or("Local State illisible dans la sauvegarde")?;
    let current_crypt = read_json::<serde_json::Value>(dest_file).and_then(|mut v| v.get_mut("os_crypt").map(serde_json::Value::take));
    if let Some(obj) = saved.as_object_mut() {
        match current_crypt {
            Some(c) => {
                obj.insert("os_crypt".into(), c);
            }
            None => {
                obj.remove("os_crypt");
            }
        }
    }
    let json = serde_json::to_string(&saved).map_err(|e| e.to_string())?;
    // Le Local State de ce poste est conservé à côté avant d'être remplacé
    crate::util::copy_aside(dest_file).map_err(|e| format!("copie de côté impossible : {e}"))?;
    crate::util::write_atomic(dest_file, json).map_err(|e| e.to_string())
}

/// Favoris chiffrés avec la clé du poste (Chromium récent) : illisibles ailleurs. Le navigateur ne revient au fichier
/// en clair que si le fichier chiffré est absent, jamais s'il est illisible.
pub const ENCRYPTED_BOOKMARKS: [&str; 4] = ["EncryptedBookmarks", "EncryptedBookmarks2", "EncryptedAccountBookmarks", "EncryptedAccountBookmarks2"];

/// Même clé de chiffrement des deux côtés (restauration sur le poste d'origine) ?
pub fn same_crypt_key(backup_file: &std::path::Path, dest_file: &std::path::Path) -> bool {
    let key = |p: &std::path::Path| -> Option<(serde_json::Value, serde_json::Value)> {
        let v: serde_json::Value = read_json(p)?;
        let c = v.get("os_crypt")?;
        Some((c.get("encrypted_key")?.clone(), c.get("app_bound_encrypted_key").cloned().unwrap_or_default()))
    };
    key(backup_file).is_some_and(|k| key(dest_file) == Some(k))
}

/// Dossiers de profil d'un navigateur : la racine (Opera) et ses sous-dossiers directs.
fn chromium_profile_dirs(root: &std::path::Path) -> Vec<PathBuf> {
    let mut v = vec![root.to_path_buf()];
    v.extend(std::fs::read_dir(root).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()));
    v
}

fn clear_bookmarks_name(encrypted: &str) -> &str {
    encrypted.trim_start_matches("Encrypted").trim_end_matches('2')
}

/// Favoris présents seulement sous forme chiffrée : ils ne pourront pas être repris sur un autre poste.
pub fn has_only_encrypted_bookmarks(root: &std::path::Path) -> bool {
    chromium_profile_dirs(root).iter().any(|d| ENCRYPTED_BOOKMARKS.iter().any(|e| d.join(e).is_file() && !d.join(clear_bookmarks_name(e)).is_file()))
}

/// Favoris de ce poste que la restauration va remplacer par d'autres : copiés à côté. Renvoie le nombre de copies.
pub fn keep_bookmarks(backup: &std::path::Path, dest: &std::path::Path) -> std::io::Result<usize> {
    let mut n = 0;
    for dir in chromium_profile_dirs(backup) {
        let Ok(rel) = dir.strip_prefix(backup) else { continue };
        for f in ["Bookmarks", "AccountBookmarks"] {
            let here = dest.join(rel).join(f);
            if let (Ok(saved), Ok(current)) = (std::fs::read(dir.join(f)), std::fs::read(&here)) {
                if saved != current {
                    crate::util::copy_aside(&here)?;
                    n += 1;
                }
            }
        }
    }
    Ok(n)
}

/// Après copie depuis un autre poste : met de côté (renomme, sans supprimer) les favoris chiffrés de la destination
/// lorsque la sauvegarde contient la version en clair ; le navigateur reprend celle-ci et la rechiffre avec sa clé.
pub fn adopt_clear_bookmarks(backup: &std::path::Path, dest: &std::path::Path) -> Result<usize, String> {
    let mut n = 0;
    for dir in chromium_profile_dirs(backup) {
        let Ok(rel) = dir.strip_prefix(backup) else { continue };
        for e in ENCRYPTED_BOOKMARKS {
            let file = dest.join(rel).join(e);
            if dir.join(clear_bookmarks_name(e)).is_file() && file.is_file() {
                crate::util::keep_aside(&file).map_err(|err| format!("{} : {err}", file.display()))?;
                n += 1;
            }
        }
    }
    Ok(n)
}

// ───────────── profiles.ini (Firefox / Thunderbird) ─────────────

struct Section {
    name: String,
    lines: Vec<String>,
}

impl Section {
    fn new(name: &str) -> Self {
        Section { name: name.into(), lines: Vec::new() }
    }
    fn index(&self, key: &str) -> Option<usize> {
        self.lines.iter().position(|l| l.split_once('=').is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case(key)))
    }
    fn get(&self, key: &str) -> Option<String> {
        self.index(key).map(|i| self.lines[i].split_once('=').unwrap().1.trim().to_string())
    }
    fn set(&mut self, key: &str, value: &str) {
        match self.index(key) {
            Some(i) => self.lines[i] = format!("{key}={value}"),
            None => self.lines.push(format!("{key}={value}")),
        }
    }
    fn remove(&mut self, key: &str) {
        if let Some(i) = self.index(key) {
            self.lines.remove(i);
        }
    }
}

/// Profils de `profiles.ini` rangés hors du dossier `Profiles`, le seul sauvegardé.
pub fn profiles_elsewhere(content: &str) -> Vec<String> {
    parse(content)
        .iter()
        .filter(|s| s.name.to_lowercase().starts_with("profile"))
        .filter_map(|s| {
            let path = s.get("Path")?;
            let inside = s.get("IsRelative").as_deref() == Some("1") && path.replace('\\', "/").to_lowercase().starts_with("profiles/");
            (!inside).then_some(path)
        })
        .collect()
}

fn parse(content: &str) -> Vec<Section> {
    let mut v: Vec<Section> = Vec::new();
    for raw in content.split('\n') {
        let line = raw.trim_end_matches('\r');
        let t = line.trim();
        if t.starts_with('[') && t.ends_with(']') {
            v.push(Section::new(&t[1..t.len() - 1]));
        } else if !t.is_empty() {
            if let Some(s) = v.last_mut() {
                s.lines.push(line.to_string());
            }
        }
    }
    v
}

fn write(sections: &[Section]) -> String {
    let mut s = String::new();
    for sec in sections {
        s.push_str(&format!("[{}]\r\n", sec.name));
        for l in &sec.lines {
            s.push_str(l);
            s.push_str("\r\n");
        }
        s.push_str("\r\n");
    }
    s
}

fn is_install(n: &str) -> bool {
    n.to_lowercase().starts_with("install")
}
fn is_profile(n: &str) -> bool {
    n.to_lowercase().starts_with("profile")
}
fn same_path(a: &str, b: &str) -> bool {
    a.replace('\\', "/").trim().eq_ignore_ascii_case(b.replace('\\', "/").trim())
}

/// Retire les sections `[Install…]` (liées à l'ancienne installation) pour que l'application
/// adopte le profil restauré, quel que soit son emplacement d'installation.
pub fn sanitize_profiles_ini(content: &str) -> String {
    let mut sections = parse(content);
    // Profils à chemin absolu (`IsRelative=0`) : seuls les dossiers de `Profiles\` sont sauvegardés, ce chemin de
    // l'ancien poste n'existe pas ici. Ramené dans `Profiles/` s'il y pointait, sinon retiré.
    sections.retain_mut(|sec| {
        if !is_profile(&sec.name) || sec.get("IsRelative").as_deref() != Some("0") {
            return true;
        }
        let path = sec.get("Path").unwrap_or_default().replace('/', "\\");
        let mut parts = path.rsplit('\\');
        match (parts.next(), parts.next()) {
            (Some(leaf), Some(dir)) if !leaf.is_empty() && dir.eq_ignore_ascii_case("Profiles") => {
                sec.set("IsRelative", "1");
                sec.set("Path", &format!("Profiles/{leaf}"));
                true
            }
            _ => false,
        }
    });
    let install_default = sections.iter().filter(|s| is_install(&s.name)).filter_map(|s| s.get("Default")).find(|v| !v.trim().is_empty());
    sections.retain(|s| !is_install(&s.name));

    let default_idx = {
        let profiles: Vec<usize> = sections.iter().enumerate().filter(|(_, s)| is_profile(&s.name)).map(|(i, _)| i).collect();
        install_default
            .as_ref()
            .and_then(|d| profiles.iter().copied().find(|&i| sections[i].get("Path").is_some_and(|p| same_path(&p, d))))
            .or_else(|| profiles.iter().copied().find(|&i| sections[i].get("Default").as_deref() == Some("1")))
            .or_else(|| profiles.first().copied())
    };
    for (i, sec) in sections.iter_mut().enumerate() {
        if is_profile(&sec.name) {
            if Some(i) == default_idx {
                sec.set("Default", "1");
            } else {
                sec.remove("Default");
            }
        }
    }
    match sections.iter().position(|s| s.name.eq_ignore_ascii_case("General")) {
        Some(i) => sections[i].set("StartWithLastProfile", "1"),
        None => {
            let mut g = Section::new("General");
            g.set("StartWithLastProfile", "1");
            sections.insert(0, g);
        }
    }
    write(&sections)
}

/// Reconstruit un `profiles.ini` à partir des dossiers de profil présents dans la sauvegarde.
pub fn build_profiles_ini(folders: &[String]) -> Option<String> {
    if folders.is_empty() {
        return None;
    }
    let default = folders
        .iter()
        .find(|f| f.to_lowercase().ends_with(".default-release"))
        .or_else(|| folders.iter().find(|f| f.to_lowercase().ends_with(".default")))
        .unwrap_or(&folders[0]);
    let mut g = Section::new("General");
    g.set("StartWithLastProfile", "1");
    g.set("Version", "2");
    let mut sections = vec![g];
    for (i, f) in folders.iter().enumerate() {
        let mut p = Section::new(&format!("Profile{i}"));
        let name = match f.find('.') {
            Some(d) if d + 1 < f.len() => &f[d + 1..],
            _ => f.as_str(),
        };
        p.set("Name", name);
        p.set("IsRelative", "1");
        p.set("Path", &format!("Profiles/{f}"));
        if f == default {
            p.set("Default", "1");
        }
        sections.push(p);
    }
    Some(write(&sections))
}

#[cfg(test)]
mod tests {
    use super::*;

    const INI: &str = "[Install308046B0AF4A39CB]\r\nDefault=Profiles/abc.default-release\r\nLocked=1\r\n\r\n[Profile1]\r\nName=default\r\nIsRelative=1\r\nPath=Profiles/xyz.default\r\nDefault=1\r\n\r\n[Profile0]\r\nName=default-release\r\nIsRelative=1\r\nPath=Profiles/abc.default-release\r\n\r\n[General]\r\nVersion=2\r\n";

    #[test]
    fn sanitize_drops_install_and_picks_install_default() {
        let out = sanitize_profiles_ini(INI);
        assert!(!out.contains("Install"));
        assert!(out.contains("StartWithLastProfile=1"));
        let s = parse(&out);
        let p0 = s.iter().find(|x| x.name == "Profile0").unwrap();
        let p1 = s.iter().find(|x| x.name == "Profile1").unwrap();
        assert_eq!(p0.get("Default").as_deref(), Some("1"));
        assert_eq!(p1.get("Default"), None);
    }

    #[test]
    fn absolute_profile_paths_are_rebased_or_dropped() {
        let ini = "[Profile0]\r\nName=a\r\nIsRelative=0\r\nPath=C:\\Users\\Ancien\\AppData\\Roaming\\Mozilla\\Firefox\\Profiles\\abc.default\r\n\r\n\
                   [Profile1]\r\nName=b\r\nIsRelative=0\r\nPath=D:\\Ailleurs\\xyz\r\n";
        let s = parse(&sanitize_profiles_ini(ini));
        let p0 = s.iter().find(|x| x.name == "Profile0").unwrap();
        assert_eq!((p0.get("IsRelative").as_deref(), p0.get("Path").as_deref()), (Some("1"), Some("Profiles/abc.default")));
        assert!(s.iter().all(|x| x.name != "Profile1"), "profil hors sauvegarde retiré");
        assert_eq!(p0.get("Default").as_deref(), Some("1"));
    }

    #[test]
    fn build_from_folders_prefers_default_release() {
        let out = build_profiles_ini(&["aaa.default".into(), "bbb.default-release".into()]).unwrap();
        let s = parse(&out);
        assert_eq!(s.iter().find(|x| x.name == "Profile1").unwrap().get("Default").as_deref(), Some("1"));
        assert_eq!(s.iter().find(|x| x.name == "Profile0").unwrap().get("Name").as_deref(), Some("default"));
        assert!(build_profiles_ini(&[]).is_none());
    }

    #[test]
    fn local_state_keeps_current_crypt_key() {
        let d = std::env::temp_dir().join(format!("wb_ls_{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let (b, t) = (d.join("backup.json"), d.join("dest.json"));
        std::fs::write(&b, r#"{"os_crypt":{"encrypted_key":"ANCIEN"},"profile":{"info_cache":{"Default":{"name":"Moi"}}}}"#).unwrap();
        std::fs::write(&t, r#"{"os_crypt":{"encrypted_key":"NOUVEAU"}}"#).unwrap();
        merge_local_state(&b, &t).unwrap();
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&t).unwrap()).unwrap();
        assert_eq!(v["os_crypt"]["encrypted_key"], "NOUVEAU");
        assert!(d.join("dest.json.avant_winbackup").exists(), "Local State du poste conservé à côté");
        assert_eq!(v["profile"]["info_cache"]["Default"]["name"], "Moi");
        // destination sans Local State : la clé de l'ancien poste est retirée
        let t2 = d.join("none.json");
        merge_local_state(&b, &t2).unwrap();
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&t2).unwrap()).unwrap();
        assert!(v.get("os_crypt").is_none() && v["profile"].is_object());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn bookmarks_follow_the_crypt_key() {
        let base = std::env::temp_dir().join(format!("wb_bm_{}", std::process::id()));
        let (b, d) = (base.join("b"), base.join("d"));
        for p in [&b, &d] {
            std::fs::create_dir_all(p.join("Default")).unwrap();
            std::fs::write(p.join("Default/EncryptedBookmarks2"), "x").unwrap();
            std::fs::write(p.join("Default/EncryptedAccountBookmarks"), "x").unwrap();
        }
        std::fs::write(b.join("Local State"), r#"{"os_crypt":{"encrypted_key":"A"}}"#).unwrap();
        std::fs::write(d.join("Local State"), r#"{"os_crypt":{"encrypted_key":"B"}}"#).unwrap();
        assert!(!same_crypt_key(&b.join("Local State"), &d.join("Local State")));
        assert!(same_crypt_key(&b.join("Local State"), &b.join("Local State")));
        assert!(!same_crypt_key(&b.join("absent"), &d.join("absent")));
        assert!(has_only_encrypted_bookmarks(&b));
        std::fs::write(b.join("Default/Bookmarks"), "{}").unwrap();
        assert!(has_only_encrypted_bookmarks(&b), "favoris du compte encore chiffrés seulement");
        assert_eq!(adopt_clear_bookmarks(&b, &d).unwrap(), 1);
        // Sans version en clair dans la sauvegarde : ceux du poste ne sont pas touchés
        assert!(!d.join("Default/EncryptedBookmarks2").exists() && d.join("Default/EncryptedAccountBookmarks").exists());
        assert!(d.join("Default/EncryptedBookmarks2.avant_winbackup").exists(), "mis de côté, pas supprimé");
        std::fs::write(b.join("Default/AccountBookmarks"), "{}").unwrap();
        assert!(!has_only_encrypted_bookmarks(&b));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn chromium_detection_and_no_process_when_absent() {
        assert!(is_chromium("Edge") && !is_chromium("Firefox"));
        assert!(close_processes(&["winbackup-inexistant-xyz"]).is_empty());
    }

    #[test]
    fn close_processes_stops_a_running_app() {
        // Processus de test à nous (copie de ping.exe sous un nom unique) : jamais une application de l'utilisateur
        let dir = std::env::temp_dir().join(format!("wb_kill_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("wbtestapp.exe");
        std::fs::copy(r"C:\Windows\System32\PING.EXE", &exe).unwrap();
        let mut child = std::process::Command::new(&exe).args(["-t", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(500));
        let closed = close_processes(&["wbtestapp"]);
        assert_eq!(closed, vec!["wbtestapp".to_string()]);
        assert!(child.try_wait().unwrap().is_some(), "le processus doit être terminé");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn password_pages_list_chromium_browsers_only() {
        let mk = |name: &'static str| Profile { name, display: name, process: "", path: PathBuf::new(), selected: true };
        assert!(password_pages(&[mk("Firefox"), mk("Thunderbird")]).is_empty());
        let pages = password_pages(&[mk("Edge"), mk("Firefox"), mk("Chrome")]);
        assert_eq!(pages, [("Edge", "Edge", "edge://wallet/passwords"), ("Chrome", "Chrome", "chrome://password-manager/passwords")]);
    }

    #[test]
    fn update_and_download_pages() {
        assert_eq!(update_page("Chrome", false), Some(Page::InApp("chrome://settings/help")));
        assert_eq!(update_page("Firefox", true), Some(Page::Web("https://www.mozilla.org/firefox/enterprise/")));
        assert_eq!(update_page("Outlook", false), None);
        for p in all_profiles() {
            let has = download_page(p.name, false).is_some();
            assert_eq!(has, !matches!(p.name, "Outlook" | "OutlookSignatures"), "{}", p.name);
            assert!(download_page(p.name, false).is_none_or(|u| u.starts_with("https://")));
        }
    }

    #[test]
    fn profiles_outside_the_usual_folder_are_found() {
        let ini = "[Profile0]\nName=a\nIsRelative=1\nPath=Profiles/abc.default\n[Profile1]\nName=b\nIsRelative=0\nPath=D:\\Mail\\b\n[General]\nVersion=2\n";
        assert_eq!(profiles_elsewhere(ini), [r"D:\Mail\b"]);
    }

    #[test]
    fn replaced_bookmarks_are_kept_once() {
        let b = std::env::temp_dir().join(format!("wb_favoris_{}", std::process::id()));
        let (saved, here) = (b.join("sauv"), b.join("ici"));
        for (d, t) in [(&saved, "ancien poste"), (&here, "nouveau poste")] {
            std::fs::create_dir_all(d.join("Default")).unwrap();
            std::fs::write(d.join("Default/Bookmarks"), t).unwrap();
        }
        assert_eq!(keep_bookmarks(&saved, &here).unwrap(), 1);
        assert_eq!(std::fs::read_to_string(here.join("Default/Bookmarks.avant_winbackup")).unwrap(), "nouveau poste");
        std::fs::copy(saved.join("Default/Bookmarks"), here.join("Default/Bookmarks")).unwrap();
        assert_eq!(keep_bookmarks(&saved, &here).unwrap(), 0, "déjà identiques");
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn less_common_browsers() {
        let all = all_profiles();
        let names: std::collections::HashSet<_> = all.iter().map(|p| p.name.to_lowercase()).collect();
        let paths: std::collections::HashSet<_> = all.iter().map(|p| &p.path).collect();
        assert!(names.len() == all.len() && paths.len() == all.len(), "un dossier par application");
        assert!(is_chromium("OperaGX") && is_chromium("EdgeCanary") && !is_extra("Chrome"));
        let gx = all.iter().find(|p| p.name == "OperaGX").unwrap();
        assert!(gx.path.ends_with(r"Opera Software\Opera GX Stable") && gx.path.starts_with(app_data()));
        assert_eq!(password_pages(std::slice::from_ref(gx)).len(), 1);
    }

    #[test]
    fn firefox_version_from_its_profile() {
        let b = std::env::temp_dir().join(format!("wb_ffver_{}", std::process::id()));
        for (d, v) in [("a.default", "99.0_2022/x"), ("b.default-release", "140.0.1_2025/x")] {
            std::fs::create_dir_all(b.join(d)).unwrap();
            std::fs::write(b.join(d).join("compatibility.ini"), format!("[Compatibility]\r\nLastVersion={v}\r\n")).unwrap();
        }
        assert_eq!(last_firefox_version(&b).as_deref(), Some("140.0.1"));
        let _ = std::fs::remove_dir_all(&b);
    }
}
