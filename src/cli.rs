//! Sauvegarde sans interface graphique : `winbackup.exe --sauvegarder [destination]`.
//!
//! Pour un poste dont l'interface ne s'ouvre pas (pilote graphique absent ou défectueux : pas d'OpenGL 2). Mêmes choix
//! par défaut que l'onglet Sauvegarde ; les confirmations (dossier déjà rempli, mots de passe des navigateurs, Wi-Fi
//! en clair) sont posées dans une fenêtre console.

use crate::config::{default_backup_root, Settings};
use crate::copy::Shared;
use crate::ops::{self, BackupRequest, Options};
use crate::util::{format_size, machine_name, user_name, Level};
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

pub const BACKUP_FLAG: &str = "--sauvegarder";
/// Aucune question ni pause (tâche planifiée, script) : toute situation à confirmer fait refuser la sauvegarde (code 3), et
/// les mots de passe Wi-Fi, enregistrés en clair, ne sont pas inclus.
pub const QUIET_FLAG: &str = "--sans-question";
static QUIET: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn quiet_requested(mut args: impl Iterator<Item = String>) -> bool {
    args.any(|a| a.eq_ignore_ascii_case(QUIET_FLAG))
}

/// `Some(destination)` si `--sauvegarder` est demandé (destination vide = celle par défaut).
pub fn backup_requested(args: impl Iterator<Item = String>) -> Option<Option<PathBuf>> {
    let args: Vec<String> = args.collect();
    let i = args.iter().position(|a| a.eq_ignore_ascii_case(BACKUP_FLAG))?;
    Some(args.get(i + 1).filter(|a| !a.starts_with("--") && !a.trim().is_empty()).map(|a| PathBuf::from(a.trim())))
}

/// Ligne de progression affichée (effacée avant chaque ligne du journal).
static PROGRESS_SHOWN: Mutex<bool> = Mutex::new(false);
static CANCEL: OnceLock<Arc<Shared>> = OnceLock::new();

fn clear_progress(out: &mut impl Write, shown: &mut bool) {
    if *shown {
        let _ = write!(out, "\r{:110}\r", "");
        *shown = false;
    }
}

fn say(text: &str) {
    let mut shown = PROGRESS_SHOWN.lock().unwrap();
    let mut out = std::io::stdout().lock();
    clear_progress(&mut out, &mut shown);
    let _ = writeln!(out, "{text}");
}

/// Question oui / non ; une console fermée vaut « non ».
fn ask(question: &str) -> bool {
    if QUIET.load(Relaxed) {
        say(&format!("{question} non ({QUIET_FLAG})"));
        return false;
    }
    loop {
        print!("{question} (o/n) : ");
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        if std::io::stdin().lock().read_line(&mut line).unwrap_or(0) == 0 {
            return false;
        }
        match line.trim().to_lowercase().as_str() {
            "o" | "oui" | "y" | "yes" => return true,
            "n" | "non" | "no" => return false,
            _ => {}
        }
    }
}

fn pause() {
    print!("\nAppuyez sur Entrée pour fermer cette fenêtre.");
    let _ = std::io::stdout().flush();
    let _ = std::io::stdin().lock().read_line(&mut String::new());
}

/// Ctrl+C ou fermeture de la fenêtre : la copie s'arrête proprement (sauvegarde marquée incomplète, reprise possible).
unsafe extern "system" fn on_ctrl(_kind: u32) -> windows_sys::Win32::Foundation::BOOL {
    if let Some(shared) = CANCEL.get() {
        shared.cancel.store(true, Relaxed);
    }
    1
}

/// Fenêtre console propre à WinBackup (l'exe est une application fenêtrée : il n'en a pas au départ).
fn open_console() {
    use windows_sys::Win32::System::Console::{AllocConsole, AttachConsole, SetConsoleCtrlHandler, SetConsoleTitleW, ATTACH_PARENT_PROCESS};
    unsafe {
        if QUIET.load(Relaxed) {
            // Console de l'appelant, s'il en a une ; pas de fenêtre ouverte par une tâche planifiée
            AttachConsole(ATTACH_PARENT_PROCESS);
            SetConsoleCtrlHandler(Some(on_ctrl), 1);
            return;
        }
        AllocConsole();
        let title = crate::util::wide(std::ffi::OsStr::new(&format!("WinBackup {} — sauvegarde", env!("CARGO_PKG_VERSION"))));
        SetConsoleTitleW(title.as_ptr());
        SetConsoleCtrlHandler(Some(on_ctrl), 1);
    }
}

/// Sauvegarde en mode console ; renvoie le code de sortie (0 = complète). `quiet` : voir `QUIET_FLAG`.
pub fn run_backup(dest: Option<PathBuf>, quiet: bool) -> i32 {
    QUIET.store(quiet, Relaxed);
    open_console();
    let code = backup(dest);
    if !quiet {
        pause();
    }
    code
}

fn backup(dest: Option<PathBuf>) -> i32 {
    say(&format!("WinBackup {} — sauvegarde sans interface graphique", env!("CARGO_PKG_VERSION")));
    say(&format!("Poste : {} / {}\n", machine_name(), user_name()));

    let (settings, warning) = Settings::load_checked();
    if let Some(w) = warning {
        say(&format!("[!] {w}"));
    }
    let dest = dest.unwrap_or_else(|| {
        say("Recherche de la destination par défaut…");
        default_backup_root(&settings)
    });
    if let Err(e) = ops::validate_destination(&dest) {
        say(&format!("[X] Destination invalide : {e}"));
        return 2;
    }

    // Mêmes choix par défaut que l'onglet Sauvegarde
    let folders: Vec<_> = crate::paths::default_system_folders().into_iter().filter(|f| f.selected && f.available()).collect();
    let profiles: Vec<_> = crate::profiles::all_profiles().into_iter().filter(|p| p.available() && p.name != "Edge").collect();
    let mut options = Options {
        verify: settings.verify_after_copy,
        resolution: true,
        taskbar: true,
        network_drives: !crate::extras::read_network_drives().is_empty(),
        wifi: false,
        ..Options::default()
    };

    say(&format!("Destination : {}", dest.display()));
    say(&format!("Dossiers    : {}", folders.iter().map(|f| f.display.as_str()).collect::<Vec<_>>().join(", ")));
    if !profiles.is_empty() {
        say(&format!("Profils     : {} (fermés pendant la copie)", profiles.iter().map(|p| p.display).collect::<Vec<_>>().join(", ")));
    }
    say("");
    if folders.is_empty() && profiles.is_empty() {
        say("[X] Rien à sauvegarder sur ce poste");
        return 2;
    }

    // Dossier déjà rempli : mêmes cas que dans l'interface
    let mut other_install_ok = false;
    let has_files = std::fs::read_dir(&dest).is_ok_and(|mut d| d.next().is_some());
    match crate::meta::read(&dest) {
        Some(Ok(b)) => {
            let other_install = b.other_install();
            let other_name = !b.machine.eq_ignore_ascii_case(&machine_name()) || !b.user.eq_ignore_ascii_case(&user_name());
            let date = b.date.replace('T', " ");
            let date = date.get(..16).unwrap_or(&date);
            let who = format!("{} / {}", b.machine, b.user);
            if other_install {
                say(&format!(
                    "[!] Ce dossier contient la sauvegarde de {who} du {date}, faite depuis un autre Windows : sans doute\n    \
                     l'ancien poste. Sauvegarder ici remplacerait ses fichiers et ses profils par ceux de ce poste."
                ));
                if !ask("Sauvegarder quand même dans ce dossier ?") {
                    say("Sauvegarde annulée.");
                    return 3;
                }
                other_install_ok = true;
            } else if other_name {
                say(&format!("[!] Ce dossier contient la sauvegarde de {who} du {date} : les deux sauvegardes seront mélangées."));
                if !ask("Sauvegarder quand même dans ce dossier ?") {
                    say("Sauvegarde annulée.");
                    return 3;
                }
            } else {
                say(&format!("Votre sauvegarde du {date} sera mise à jour (seuls les fichiers modifiés sont recopiés)."));
            }
        }
        Some(Err(e)) => {
            say(&format!(
                "[!] Ce dossier contient déjà une sauvegarde, mais {e}. Continuer en écrirait une nouvelle : les dossiers\n    \
                 de l'ancienne ne seraient plus proposés à la restauration (l'ancien fichier serait gardé à côté)."
            ));
            if !ask("Sauvegarder quand même dans ce dossier ?") {
                say("Sauvegarde annulée.");
                return 3;
            }
            other_install_ok = true;
        }
        None if has_files => {
            say("[!] Ce dossier contient déjà des fichiers qui ne sont pas une sauvegarde WinBackup : un fichier ou dossier de\n    \
                 même nom (Documents, Desktop…) serait complété ou remplacé.");
            if !ask("Sauvegarder quand même dans ce dossier ?") {
                say("Sauvegarde annulée.");
                return 3;
            }
        }
        _ => {}
    }

    let passwords = crate::profiles::password_pages(&profiles);
    if !passwords.is_empty() {
        say("[!] Les mots de passe des navigateurs sont chiffrés avec votre compte Windows : exportez-les avant de continuer");
        say("    (gestionnaire de mots de passe du navigateur > Exporter), ou activez la synchronisation du navigateur.");
        for (_, name, url) in &passwords {
            say(&format!("    {name:10} {url}"));
        }
        // Rien n'est perdu à continuer : simple rappel en mode sans question
        if !QUIET.load(Relaxed) && !ask("Continuer la sauvegarde ?") {
            say("Sauvegarde annulée : exportez d'abord les mots de passe des navigateurs.");
            return 3;
        }
    }

    if crate::extras::has_wifi_profiles() {
        let who = if crate::util::is_remote(&dest) { "toute personne qui a accès à ce partage" } else { "toute personne qui a accès à ce dossier" };
        say(&format!("Les mots de passe Wi-Fi sont enregistrés en clair dans la sauvegarde : {who} pourra les lire."));
        options.wifi = ask("Inclure les réseaux Wi-Fi ?");
    }

    let req = BackupRequest { dest, folders, custom: Vec::new(), profiles, options, other_install_ok };
    let shared = Arc::new(Shared::default());
    let _ = CANCEL.set(shared.clone());
    say("\nSauvegarde en cours (Ctrl+C pour l'interrompre, elle pourra être reprise)…\n");

    let log = |level: Level, msg: String| {
        let tag = match level {
            Level::Info => "",
            Level::Warn => "[!] ",
            Level::Error => "[X] ",
        };
        say(&format!("{tag}{msg}"));
    };
    let done = std::sync::atomic::AtomicBool::new(false);
    let outcome = std::thread::scope(|s| {
        s.spawn(|| {
            while !done.load(Relaxed) {
                std::thread::sleep(Duration::from_millis(500));
                let copied = shared.done_bytes.load(Relaxed);
                if copied == 0 || done.load(Relaxed) {
                    continue;
                }
                let expected = shared.expected_bytes.load(Relaxed);
                let total =
                    if expected > 0 { format!(" / {} ({} %)", format_size(expected), (copied.saturating_mul(100) / expected).min(100)) } else { String::new() };
                let line = format!("  {}{total} — {} fichier(s)", format_size(copied), shared.done_files.load(Relaxed));
                let mut shown = PROGRESS_SHOWN.lock().unwrap();
                let mut out = std::io::stdout().lock();
                let _ = write!(out, "\r{line:110}\r{line}");
                let _ = out.flush();
                *shown = true;
            }
        });
        let out = ops::backup(&req, &settings, &shared, &log);
        done.store(true, Relaxed);
        out
    });

    say(&format!("\n{}", outcome.summary));
    if let Some(r) = &outcome.report {
        say(&format!("Rapport : {}", r.display()));
    }
    if outcome.complete() {
        0
    } else {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backup_flag_with_or_without_destination() {
        let r = |a: &[&str]| backup_requested(a.iter().map(|s| s.to_string()));
        assert_eq!(r(&[]), None);
        assert_eq!(r(&["--onglet", "restauration"]), None);
        assert_eq!(r(&["--sauvegarder"]), Some(None));
        assert_eq!(r(&["--Sauvegarder", r"E:\Sauv"]), Some(Some(PathBuf::from(r"E:\Sauv"))));
        assert_eq!(r(&["--sauvegarder", "--onglet", "sauvegarde"]), Some(None));
        assert_eq!(r(&["--sauvegarder", "--sans-question"]), Some(None));
        assert!(quiet_requested(["--sauvegarder", "--Sans-Question"].iter().map(|s| s.to_string())) && !quiet_requested(std::iter::empty()));
    }
}
