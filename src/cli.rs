//! Mode console : `winbackup backup|restore|analyze|list …` (scripts, postes sans OpenGL).

use crate::config::{default_backup_root, Settings};
use crate::copy::Shared;
use crate::ops::{self, BackupRequest, Level, Options, RestoreRequest};
use crate::{paths, profiles, util};
use std::path::PathBuf;
use std::sync::Arc;

const HELP: &str = "WinBackup — sauvegarde/restauration rapide d'un poste Windows

Sans argument : interface graphique.

Usage console :
  winbackup backup  [--dest DOSSIER] [--add DOSSIER]... [--profiles chrome,edge,...|all]
                    [--no-system] [--no-verify] [--no-close] [--network-drives] [--resolution]
                    [--wifi] [--no-printers] [--taskbar] [--no-update]
  (--wifi : mots de passe Wi-Fi en clair dans la sauvegarde, à n'utiliser que vers un dossier protégé)
  winbackup restore [--from DOSSIER] [--no-profiles] [--no-verify] [--no-close] [--network-drives]
                    [--resolution] [--no-wifi] [--no-printers] [--taskbar] [--no-update]
  (réinstallation des imprimantes IP : lancer la console en administrateur)
  winbackup analyze [--add DOSSIER]... [--profiles chrome,edge,...|all] [--no-system]
  (restore sans --from : la sauvegarde la plus récente des emplacements par défaut)
  winbackup list    (dossiers système et profils détectés)
  winbackup help
";

fn attach_console() {
    // L'exécutable est de type « fenêtre » : on se rattache à la console parente pour afficher du texte.
    unsafe { windows_sys::Win32::System::Console::AttachConsole(u32::MAX) };
}

#[derive(Debug)]
struct Args {
    v: Vec<String>,
}
impl Args {
    /// Vérifie les options : une faute de frappe (`--no-verfy`) ne doit pas être ignorée en silence, et une option
    /// à valeur ne prend pas l'option suivante pour valeur (`--dest --no-verify`).
    fn parse(v: &[String], values: &[&str], flags: &[&str]) -> Result<Args, String> {
        let mut i = 0;
        while i < v.len() {
            let a = v[i].as_str();
            if values.contains(&a) {
                match v.get(i + 1) {
                    Some(x) if !x.starts_with("--") => i += 1,
                    _ => return Err(format!("{a} attend une valeur")),
                }
            } else if !flags.contains(&a) {
                return Err(format!("Option inconnue : {a}"));
            }
            i += 1;
        }
        Ok(Args { v: v.to_vec() })
    }
    fn flag(&self, name: &str) -> bool {
        self.v.iter().any(|a| a == name)
    }
    fn values(&self, name: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < self.v.len() {
            if self.v[i] == name && i + 1 < self.v.len() {
                out.push(self.v[i + 1].clone());
                i += 1;
            }
            i += 1;
        }
        out
    }
    fn value(&self, name: &str) -> Option<String> {
        self.values(name).into_iter().next()
    }
}

const COMMON_FLAGS: [&str; 8] = ["--no-verify", "--no-close", "--network-drives", "--resolution", "--no-wifi", "--no-printers", "--taskbar", "--no-update"];

/// Options acceptées par commande : (avec valeur, sans valeur).
fn allowed(command: &str) -> (Vec<&'static str>, Vec<&'static str>) {
    match command {
        "backup" => (vec!["--dest", "--add", "--profiles"], [&["--no-system", "--wifi"][..], &COMMON_FLAGS[..]].concat()),
        "restore" => (vec!["--from"], [&["--no-profiles"][..], &COMMON_FLAGS[..]].concat()),
        "analyze" => (vec!["--add", "--profiles"], vec!["--no-system"]),
        _ => (vec![], vec![]),
    }
}

pub fn run(argv: &[String]) -> i32 {
    attach_console();
    let (values, flags) = allowed(argv[0].as_str());
    let a = match Args::parse(&argv[1..], &values, &flags) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}\n\n{HELP}");
            return 2;
        }
    };
    let (settings, settings_warning) = Settings::load_checked();
    if let Some(w) = settings_warning {
        eprintln!("⚠  {w}");
    }
    let shared = Arc::new(Shared::default());
    let log = |lvl: Level, m: String| {
        let tag = match lvl {
            Level::Info => "   ",
            Level::Warn => "⚠  ",
            Level::Error => "❌ ",
        };
        println!("{tag}{m}");
    };

    let options = Options {
        resolution: a.flag("--resolution"),
        network_drives: a.flag("--network-drives"),
        verify: !a.flag("--no-verify") && settings.verify_after_copy,
        close_apps: !a.flag("--no-close"),
        update_apps: !a.flag("--no-update"),
        // Sauvegarde : mots de passe Wi-Fi en clair, seulement sur demande ; restauration : réimport par défaut
        wifi: if argv[0] == "backup" { a.flag("--wifi") } else { !a.flag("--no-wifi") },
        printers: !a.flag("--no-printers"),
        taskbar: a.flag("--taskbar"),
        ..Options::default()
    };

    // Ctrl+C annule proprement
    let sh = shared.clone();
    CTRL_SHARED.set(sh).ok();
    unsafe { windows_sys::Win32::System::Console::SetConsoleCtrlHandler(Some(ctrl_handler), 1) };

    match argv[0].as_str() {
        "help" | "--help" | "-h" | "/?" => {
            print!("{HELP}");
            0
        }
        #[cfg(feature = "selftest")]
        "selftest" => {
            let r = crate::selftest::run();
            for (name, ok) in &r.checks {
                println!("{} {name}", if *ok { "OK    " } else { "ÉCHEC " });
            }
            let bad = r.checks.iter().filter(|c| !c.1).count();
            println!("\n{} contrôle(s), {} échec(s)", r.checks.len(), bad);
            if r.ok() {
                0
            } else {
                1
            }
        }
        "list" => {
            for f in paths::default_system_folders() {
                println!("{:<22} {}{}", f.display, f.path.display(), if f.available() { "" } else { "  (absent)" });
            }
            println!();
            for p in profiles::all_profiles() {
                println!("{:<22} {}{}", p.display, p.path.display(), if p.available() { "" } else { "  (absent)" });
            }
            0
        }
        "analyze" => {
            let mut src: Vec<(String, PathBuf, bool)> = if a.flag("--no-system") {
                vec![]
            } else {
                paths::default_system_folders().into_iter().filter(|f| f.available()).map(|f| (f.display, f.path, false)).collect()
            };
            src.extend(a.values("--add").into_iter().map(|p| (p.clone(), PathBuf::from(p), false)));
            let wanted = a.value("--profiles").unwrap_or_default().to_lowercase();
            src.extend(
                profiles::all_profiles()
                    .into_iter()
                    .filter(|p| p.available() && (wanted == "all" || wanted.split(',').any(|w| w.trim() == p.name.to_lowercase())))
                    .map(|p| (format!("Profil {}", p.display), p.path, true)),
            );
            let t = std::time::Instant::now();
            let stats = ops::analyze(&src, &shared);
            let (mut size, mut files) = (0, 0);
            for s in &stats {
                println!("{:<24} {:>10} fichiers {:>12}", s.name, s.files, util::format_size(s.size));
                size += s.size;
                files += s.files;
            }
            println!("{:<24} {:>10} fichiers {:>12}   ({})", "TOTAL", files, util::format_size(size), util::format_duration(t.elapsed()));
            0
        }
        "backup" => {
            let dest = a.value("--dest").map(PathBuf::from).unwrap_or_else(|| default_backup_root(&settings));
            let folders = if a.flag("--no-system") { vec![] } else { paths::default_system_folders().into_iter().filter(|f| f.available()).collect() };
            let wanted = a.value("--profiles").unwrap_or_default().to_lowercase();
            let profs: Vec<_> =
                profiles::all_profiles().into_iter().filter(|p| wanted == "all" || wanted.split(',').any(|w| w.trim() == p.name.to_lowercase())).collect();
            println!("Destination : {}", dest.display());
            if let Some(msg) = profiles::password_reminder(&profs) {
                println!("\n⚠  {msg}\n");
            }
            if options.wifi {
                println!("⚠  Wi-Fi : les mots de passe seront écrits en clair dans {}", dest.display());
            }
            let req = BackupRequest { dest, folders, custom: a.values("--add").into_iter().map(PathBuf::from).collect(), profiles: profs, options };
            report(&ops::backup(&req, &settings, &shared, &log))
        }
        "restore" => {
            let from = match a.value("--from") {
                Some(f) => PathBuf::from(f),
                None => match ops::find_backups(&settings).first() {
                    Some(b) => {
                        println!("Sauvegarde la plus récente trouvée : {}", b.label());
                        b.path.clone()
                    }
                    None => {
                        eprintln!("Aucune sauvegarde trouvée aux emplacements par défaut : indiquez --from DOSSIER");
                        return 2;
                    }
                },
            };
            let req = RestoreRequest { source: from, options, restore_profiles: !a.flag("--no-profiles") };
            report(&ops::restore(&req, &settings, &shared, &log))
        }
        other => {
            eprintln!("Commande inconnue : {other}\n{HELP}");
            2
        }
    }
}

fn report(o: &ops::Outcome) -> i32 {
    println!("\n{}", o.summary);
    if let Some(r) = &o.report {
        println!("Rapport : {}", r.display());
    }
    if o.complete() {
        0
    } else if o.cancelled {
        130
    } else {
        1
    }
}

static CTRL_SHARED: std::sync::OnceLock<Arc<Shared>> = std::sync::OnceLock::new();

unsafe extern "system" fn ctrl_handler(_t: u32) -> i32 {
    if let Some(s) = CTRL_SHARED.get() {
        s.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn options_are_checked() {
        let (v, f) = allowed("backup");
        assert!(Args::parse(&args(&["--dest", r"D:\x", "--no-verify", "--wifi"]), &v, &f).is_ok());
        assert!(Args::parse(&args(&["--no-verfy"]), &v, &f).unwrap_err().contains("inconnue"));
        assert!(Args::parse(&args(&["--dest", "--no-verify"]), &v, &f).unwrap_err().contains("valeur"));
        assert!(Args::parse(&args(&["--dest"]), &v, &f).is_err());
        let (v, f) = allowed("restore");
        assert!(Args::parse(&args(&["--no-close", "--from", r"\\nas\x"]), &v, &f).is_ok());
        assert!(Args::parse(&args(&["--wifi"]), &v, &f).is_err(), "--wifi : sauvegarde seulement");
        let (v, f) = allowed("list");
        assert!(Args::parse(&args(&["--x"]), &v, &f).is_err());
    }
}
