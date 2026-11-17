//! Profils navigateurs, messagerie et paramètres Office ; adaptation de `profiles.ini` (Firefox/Thunderbird).

use crate::paths::{app_data, local_app_data};
use std::path::PathBuf;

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
    vec![
        p("Chrome", "Chrome", "chrome", la.join(r"Google\Chrome\User Data")),
        p("Edge", "Edge", "msedge", la.join(r"Microsoft\Edge\User Data")),
        p("Firefox", "Firefox", "firefox", ra.join(r"Mozilla\Firefox\Profiles")),
        p("Opera", "Opera", "opera", ra.join(r"Opera Software\Opera Stable")),
        p("Brave", "Brave", "brave", la.join(r"BraveSoftware\Brave-Browser\User Data")),
        p("Vivaldi", "Vivaldi", "vivaldi", ra.join(r"Vivaldi\User Data")),
        p("Thunderbird", "Thunderbird", "thunderbird", ra.join(r"Thunderbird\Profiles")),
        p("Outlook", "Outlook", "outlook", la.join(r"Microsoft\Outlook")),
        p("OutlookSignatures", "Signatures Outlook", "", ra.join(r"Microsoft\Signatures")),
        p("OfficeTemplates", "Modèles Office", "", ra.join(r"Microsoft\Templates")),
        p("OfficeDictionary", "Dictionnaire Office", "", ra.join(r"Microsoft\UProof")),
        p(
            "StickyNotes",
            "Pense-bêtes",
            "Microsoft.Notes",
            la.join(r"Packages\Microsoft.MicrosoftStickyNotes_8wekyb3d8bbwe\LocalState"),
        ),
    ]
}

/// Ferme les applications en une seule commande (une attente, pas 2 s par processus).
pub fn close_processes(names: &[&str]) -> Vec<String> {
    use std::os::windows::process::CommandExt;
    let mut closed = Vec::new();
    let mut cmd = std::process::Command::new("taskkill");
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let mut any = false;
    for n in names.iter().filter(|n| !n.is_empty()) {
        cmd.arg("/IM").arg(format!("{n}.exe"));
        any = true;
    }
    if !any {
        return closed;
    }
    cmd.arg("/F");
    if let Ok(out) = cmd.output() {
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        for n in names {
            if !n.is_empty() && text.to_lowercase().contains(&format!("\"{}.exe\"", n.to_lowercase())) {
                closed.push(n.to_string());
            }
        }
    }
    std::thread::sleep(std::time::Duration::from_millis(600));
    closed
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
        self.lines.iter().position(|l| l.split_once('=').map_or(false, |(k, _)| k.trim().eq_ignore_ascii_case(key)))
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
    let install_default = sections
        .iter()
        .filter(|s| is_install(&s.name))
        .filter_map(|s| s.get("Default"))
        .find(|v| !v.trim().is_empty());
    sections.retain(|s| !is_install(&s.name));

    let default_idx = {
        let profiles: Vec<usize> = sections.iter().enumerate().filter(|(_, s)| is_profile(&s.name)).map(|(i, _)| i).collect();
        install_default
            .as_ref()
            .and_then(|d| profiles.iter().copied().find(|&i| sections[i].get("Path").map_or(false, |p| same_path(&p, d))))
            .or_else(|| profiles.iter().copied().find(|&i| sections[i].get("Default").as_deref() == Some("1")))
            .or_else(|| profiles.first().copied())
    };
    for i in 0..sections.len() {
        if is_profile(&sections[i].name) {
            if Some(i) == default_idx {
                sections[i].set("Default", "1");
            } else {
                sections[i].remove("Default");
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
    fn build_from_folders_prefers_default_release() {
        let out = build_profiles_ini(&["aaa.default".into(), "bbb.default-release".into()]).unwrap();
        let s = parse(&out);
        assert_eq!(s.iter().find(|x| x.name == "Profile1").unwrap().get("Default").as_deref(), Some("1"));
        assert_eq!(s.iter().find(|x| x.name == "Profile0").unwrap().get("Name").as_deref(), Some("default"));
        assert!(build_profiles_ini(&[]).is_none());
    }
}
