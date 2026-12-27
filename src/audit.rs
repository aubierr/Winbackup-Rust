//! Tests de reproduction de l'audit (voir `AUDIT.md`). Compilé seulement pour `cargo test`.
//!
//! Les tests `wb0…` échouaient sur la version auditée (4.4.3) ; corrigés depuis, ils empêchent le retour du problème.
//! Restent `#[ignore]` : les mesures de temps, qui ne sont pas des tests.
//!
//! Données synthétiques uniquement, dans le dossier temporaire de l'utilisateur. Une application empaquetée (MSIX) virtualise AppData et fausse WB-005 :
//! dans ce cas, pointer `TEMP` et `TMP` vers un dossier hors d'AppData.

use crate::config::Settings;
use crate::copy::{self, Filter, Mode, RunOptions, Shared, Task};
use crate::meta::{self, BackupInfo};
use crate::ops::{self, BackupRequest, Options, Outcome, RestoreRequest};
use crate::paths::SystemFolder;
use crate::storage::Plan;
use crate::util::Level;
use std::fs;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

/// Dossier temporaire supprimé à la fin du test, même en cas d'échec.
struct Tmp(PathBuf);

impl Tmp {
    fn new(name: &str) -> Tmp {
        let p = std::env::temp_dir().join(format!("winbackup_audit_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        // Forme longue : sans nom court 8.3 (KVIN~1)
        Tmp(crate::util::expand_short_names(&p))
    }
    fn join(&self, s: &str) -> PathBuf {
        self.0.join(s)
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(verbatim(&self.0));
    }
}

/// Chemin `\\?\` : seul moyen de créer un nom terminé par un point ou une espace.
fn verbatim(p: &Path) -> PathBuf {
    PathBuf::from(format!(r"\\?\{}", p.display()))
}

fn put(p: &Path, content: &str) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, content).unwrap();
}

fn text(p: &Path) -> Option<String> {
    fs::read_to_string(p).ok()
}

fn set_mtime(p: &Path, t: SystemTime) {
    fs::File::options().write(true).open(p).unwrap().set_modified(t).unwrap();
}

fn set_attr(p: &Path, attrs: u32) {
    let w = crate::util::wide(p.as_os_str());
    assert!(unsafe { windows_sys::Win32::Storage::FileSystem::SetFileAttributesW(w.as_ptr(), attrs) } != 0);
}

fn junction(link: &Path, target: &Path) {
    let out = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(link).arg(target).output().unwrap();
    assert!(out.status.success(), "mklink : {}", String::from_utf8_lossy(&out.stderr));
}

fn documents(p: &Path) -> Vec<SystemFolder> {
    folder("Documents", p)
}

fn folder(name: &str, p: &Path) -> Vec<SystemFolder> {
    vec![SystemFolder { name: name.into(), display: name.into(), path: p.into(), selected: true, is_public: false }]
}

fn settings() -> Settings {
    Settings { max_retry_attempts: 0, ..Settings::default() }
}

fn save_with(dest: &Path, folders: Vec<SystemFolder>, custom: &[&Path], s: &Settings, on_log: &(dyn Fn(&str, &Shared) + Sync)) -> Outcome {
    let custom = custom.iter().map(|p| p.to_path_buf()).collect();
    let req = BackupRequest { dest: dest.into(), folders, custom, profiles: vec![], options: Options::none(), other_install_ok: false };
    let shared = Arc::new(Shared::default());
    ops::backup(&req, s, &shared, &|_: Level, m: String| on_log(&m, &shared))
}

fn save(dest: &Path, folders: Vec<SystemFolder>, custom: &[&Path]) -> Outcome {
    save_with(dest, folders, custom, &settings(), &|_, _| {})
}

fn load(src: &Path) -> Outcome {
    let req = RestoreRequest { source: src.into(), options: Options::none(), restore_profiles: false };
    ops::restore_with(&req, &settings(), &Arc::new(Shared::default()), &|_: Level, _: String| {}, vec![])
}

fn report(o: &Outcome) -> String {
    text(o.report.as_ref().expect("rapport")).unwrap()
}

fn info(dest: &Path) -> BackupInfo {
    meta::read(dest).unwrap().unwrap()
}

const VERIFYING: &str = "Vérification de la copie";

// ───────────────────────── Garanties tenues ─────────────────────────

/// Contenu, date, flux alternatif et lecture seule survivent au cycle sauvegarde → restauration ; relancée, la
/// restauration ne recopie rien.
#[test]
fn round_trip_keeps_content_dates_streams_and_is_idempotent() {
    let t = Tmp::new("cycle");
    let (s, d) = (t.join("src"), t.join("sauv"));
    put(&s.join("a.txt"), "alpha");
    put(&s.join("vide.txt"), "");
    put(&s.join("sous/été 日本 🎉.txt"), "unicode");
    fs::write(format!("{}:note", s.join("a.txt").display()), "flux").unwrap();
    let old = SystemTime::now() - Duration::from_secs(86_400 * 400);
    set_mtime(&s.join("a.txt"), old);
    set_attr(&s.join("sous/été 日本 🎉.txt"), 0x1);
    assert!(save(&d, vec![], &[&s]).complete());
    set_attr(&s.join("sous/été 日本 🎉.txt"), 0x80);
    fs::remove_dir_all(&s).unwrap();
    assert!(load(&d).complete());
    assert_eq!(text(&s.join("a.txt")).as_deref(), Some("alpha"));
    assert_eq!(fs::metadata(s.join("a.txt")).unwrap().modified().unwrap(), old);
    assert_eq!(fs::read_to_string(format!("{}:note", s.join("a.txt").display())).unwrap(), "flux");
    assert_eq!(fs::metadata(s.join("vide.txt")).unwrap().len(), 0);
    let ro = s.join("sous/été 日本 🎉.txt");
    assert!(text(&ro).as_deref() == Some("unicode") && fs::metadata(&ro).unwrap().permissions().readonly());
    let again = load(&d);
    assert!(again.complete() && again.copied_files == 0 && again.skipped_files == 3, "{}", again.summary);
    for r in [ro, d.join("src/sous/été 日本 🎉.txt")] {
        set_attr(&r, 0x80);
    }
}

/// Fichier modifié entre la copie et la vérification : signalé, pas annoncé conforme.
#[test]
fn file_changed_after_the_copy_is_reported() {
    let t = Tmp::new("modifie");
    let (s, d) = (t.join("src"), t.join("sauv"));
    put(&s.join("a.txt"), "version 1");
    let f = s.join("a.txt");
    let o = save_with(&d, vec![], &[&s], &settings(), &|m, _| {
        if m.starts_with(VERIFYING) {
            fs::write(&f, "version 2, plus longue").unwrap();
        }
    });
    assert!(!o.complete() && o.mismatches == 1 && info(&d).incomplete);
}

/// Destination débranchée pendant la copie (lecteur `subst` retiré) : signalée, sans essayer un à un les fichiers restants.
/// Un partage réseau coupé peut se comporter autrement (délais SMB) : à vérifier sur un vrai partage.
#[test]
fn lost_destination_is_reported_quickly() {
    let t = Tmp::new("debranche");
    let (s, real) = (t.join("src"), t.join("cle"));
    for i in 0..3000 {
        put(&s.join(format!("{}/{i}.txt", i % 30)), "contenu");
    }
    fs::create_dir_all(&real).unwrap();
    let Some(drive) = ('G'..='Z').rev().map(|c| format!("{c}:")).find(|d| !Path::new(&format!("{d}\\")).exists()) else { return };
    let subst = |args: &[&std::ffi::OsStr]| std::process::Command::new("subst").args(args).status().unwrap().success();
    assert!(subst(&[drive.as_ref(), real.as_ref()]));
    let shared = Arc::new(Shared::default());
    let req = BackupRequest {
        dest: PathBuf::from(format!("{drive}\\sauv")),
        folders: vec![],
        custom: vec![s.clone()],
        profiles: vec![],
        options: Options::none(),
        other_install_ok: false,
    };
    let seen = shared.clone();
    let letter = drive.clone();
    let unplug = std::thread::spawn(move || {
        while seen.done_files.load(Relaxed) < 100 {
            std::thread::sleep(Duration::from_millis(1));
        }
        std::process::Command::new("subst").args([letter.as_str(), "/D"]).status().unwrap().success()
    });
    let start = std::time::Instant::now();
    let cfg = Settings { max_retry_attempts: 0, ..Settings::default() };
    let o = ops::backup(&req, &cfg, &shared, &|_: Level, _: String| {});
    let secs = start.elapsed().as_secs_f64();
    unplug.join().unwrap();
    let errors = shared.failed_files.load(Relaxed);
    assert!(!o.complete());
    assert!(errors <= 64, "{errors} fichiers essayés en vain en {secs:.1} s : {}", o.summary);
}

// ───────────────────────── Problèmes confirmés ─────────────────────────

/// WB-001 : « Documents » change d'emplacement entre deux sauvegardes (redirection OneDrive, stratégie de groupe) :
/// le miroir ne doit pas effacer ce qui avait été sauvegardé depuis l'ancien emplacement.
#[test]
fn wb001_mirror_keeps_files_when_the_source_folder_moved() {
    let t = Tmp::new("redirige");
    let (old, new, d) = (t.join("Users/x/Documents"), t.join("OneDrive/Documents"), t.join("sauv"));
    for i in 0..20 {
        put(&old.join(format!("dossier{i}/important.txt")), "x");
    }
    assert!(save(&d, documents(&old), &[]).complete());
    put(&new.join("un_seul.txt"), "y");
    let o = save(&d, documents(&new), &[]);
    let left = (0..20).filter(|i| d.join(format!("Documents/dossier{i}/important.txt")).is_file()).count();
    assert_eq!(left, 20, "fichiers effacés de la sauvegarde, annoncée : {}", o.summary);
}

/// WB-002 : la taille et la date lues dans le répertoire NTFS ne suivent pas une écriture faite par un autre lien
/// physique : la sauvegarde incrémentale croit le fichier à jour.
#[test]
fn wb002_change_through_a_hard_link_is_backed_up() {
    let t = Tmp::new("lien_physique");
    let (s, d) = (t.join("src"), t.join("sauv"));
    put(&s.join("compta.txt"), "ancien");
    fs::hard_link(s.join("compta.txt"), t.join("autre_nom.txt")).unwrap();
    set_mtime(&s.join("compta.txt"), SystemTime::now() - Duration::from_secs(3600));
    assert!(save(&d, vec![], &[&s]).complete());
    fs::write(t.join("autre_nom.txt"), "nouveau contenu").unwrap();
    let o = save(&d, vec![], &[&s]);
    assert_eq!(text(&d.join("src/compta.txt")).as_deref(), Some("nouveau contenu"), "annoncée : {}", o.summary);
}

/// WB-002 (variante) : fichier encore ouvert par l'application qui vient d'y écrire.
#[test]
fn wb002_change_in_a_file_still_open_is_backed_up() {
    use std::io::Write;
    let t = Tmp::new("ouvert");
    let (s, d) = (t.join("src"), t.join("sauv"));
    put(&s.join("archive.pst"), "ancien");
    set_mtime(&s.join("archive.pst"), SystemTime::now() - Duration::from_secs(3600));
    assert!(save(&d, vec![], &[&s]).complete());
    let mut f = fs::File::options().append(true).open(s.join("archive.pst")).unwrap();
    f.write_all(b" + nouveaux messages").unwrap();
    let o = save(&d, vec![], &[&s]);
    drop(f);
    assert_eq!(text(&d.join("src/archive.pst")).as_deref(), Some("ancien + nouveaux messages"), "annoncée : {}", o.summary);
}

/// WB-003 : fichier renommé dont la nouvelle copie échoue : l'ancienne ne doit pas être retirée, c'est la seule qui reste.
#[test]
fn wb003_mirror_waits_for_a_successful_copy() {
    let t = Tmp::new("renomme");
    let (s, d) = (t.join("src"), t.join("sauv"));
    put(&s.join("these.docx"), "300 pages");
    put(&s.join("autre.txt"), "x");
    assert!(save(&d, vec![], &[&s]).complete());
    fs::rename(s.join("these.docx"), s.join("these_finale.docx")).unwrap();
    let lock = fs::File::options().read(true).share_mode(0).open(s.join("these_finale.docx")).unwrap();
    let o = save(&d, vec![], &[&s]);
    drop(lock);
    assert!(!o.complete());
    assert!(d.join("src/these.docx").is_file() || d.join("src/these_finale.docx").is_file(), "plus aucune copie dans la sauvegarde");
}

/// Dossier dont le nom finit par une espace, sans équivalent Win32 : sauvegardé sous son nom exact.
#[test]
fn trailing_space_folder_is_saved() {
    let t = Tmp::new("espace_fin");
    let (s, d) = (t.join("src"), t.join("sauv"));
    fs::create_dir_all(verbatim(&s.join("Projet "))).unwrap();
    fs::write(verbatim(&s.join("Projet ").join("a.txt")), "a").unwrap();
    assert!(save(&d, vec![], &[&s]).complete());
    assert_eq!(fs::read_to_string(verbatim(&d.join("src").join("Projet ").join("a.txt"))).unwrap(), "a");
}

/// WB-004 : dossier « Projet. » (créé par WSL, un NAS ou une archive) à côté de « Projet » : Win32 confond les deux, son
/// contenu doit être sauvegardé, ou au moins signalé.
#[test]
fn wb004_trailing_dot_folder_is_not_lost() {
    let t = Tmp::new("point_fin");
    let (s, d) = (t.join("src"), t.join("sauv"));
    put(&s.join("Projet/a.txt"), "a");
    fs::create_dir(verbatim(&s.join("Projet."))).unwrap();
    fs::write(verbatim(&s.join("Projet.").join("perdu.txt")), "b").unwrap();
    let o = save(&d, vec![], &[&s]);
    let saved = verbatim(&d.join("src").join("Projet.").join("perdu.txt")).is_file();
    assert!(saved || !o.complete(), "ni sauvegardé ni signalé : {}", o.summary);
}

/// WB-005 : destination située dans la source par l'intermédiaire d'une jonction : refusée, sinon la sauvegarde se copie
/// elle-même sans fin.
#[test]
fn wb005_destination_inside_the_source_through_a_junction() {
    let t = Tmp::new("recursif");
    let s = t.join("src");
    put(&s.join("sauvegardes/z.txt"), "z");
    put(&s.join("a.txt"), "a");
    junction(&t.join("lien"), &s.join("sauvegardes"));
    let shared = Arc::new(Shared::default());
    let req = BackupRequest {
        dest: t.join("lien/PC"),
        folders: vec![],
        custom: vec![s.clone()],
        profiles: vec![],
        options: Options::none(),
        other_install_ok: false,
    };
    let stop = shared.clone();
    // Garde-fou : la récursion est coupée au bout de 3 s
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(3));
        stop.cancel.store(true, Relaxed);
    });
    let o = ops::backup(&req, &settings(), &shared, &|_: Level, _: String| {});
    let copied = o.copied_files;
    fs::remove_dir(t.join("lien")).unwrap();
    assert!(copied <= 2, "{copied} fichiers copiés pour 2 fichiers sources, annulée : {}", o.cancelled);
}

/// WB-006 : `backup.json` abîmé d'une autre installation : la sauvegarde doit être refusée sans confirmation, comme quand il
/// est lisible, et l'ancien fichier gardé.
#[test]
fn wb006_unreadable_backup_json_is_not_overwritten() {
    let t = Tmp::new("json");
    let (s, d) = (t.join("src"), t.join("sauv"));
    put(&s.join("a.txt"), "poste neuf");
    put(&d.join("Documents/ancien.txt"), "ancien poste");
    let broken = "{ \"FormatVersion\": 1, \"MachineId\": \"ancien-poste\", \"Folders\": [";
    put(&d.join(meta::BACKUP_FILE), broken);
    let o = save(&d, vec![], &[&s]);
    let kept = fs::read_dir(&d).unwrap().flatten().any(|e| text(&e.path()).as_deref() == Some(broken));
    assert!(!o.complete() || kept, "description de l'ancien poste écrasée : {}", o.summary);
}

/// WB-007 : restauration sur un fichier différent mais plus ancien : remplacé, sa version doit être gardée à côté.
#[test]
fn wb007_older_file_on_the_new_pc_is_kept_aside() {
    let t = Tmp::new("ecrase");
    let (s, d) = (t.join("src"), t.join("sauv"));
    put(&s.join("contrat.txt"), "version de l'ancien poste");
    assert!(save(&d, vec![], &[&s]).complete());
    fs::write(s.join("contrat.txt"), "document propre au nouveau poste").unwrap();
    set_mtime(&s.join("contrat.txt"), SystemTime::now() - Duration::from_secs(86_400));
    let o = load(&d);
    let survives = fs::read_dir(&s).unwrap().flatten().any(|e| text(&e.path()).as_deref() == Some("document propre au nouveau poste"));
    assert!(survives, "contenu du nouveau poste perdu : {}", o.summary);
}

/// WB-008 : fichiers écartés (cachés, .tmp, .cache, jonctions) : leur nombre doit figurer au rapport.
#[test]
fn wb008_excluded_files_are_counted_in_the_report() {
    let t = Tmp::new("filtre");
    let (s, d, far) = (t.join("src"), t.join("sauv"), t.join("ailleurs"));
    put(&s.join("a.txt"), "a");
    put(&s.join("cache.txt"), "caché par l'utilisateur");
    set_attr(&s.join("cache.txt"), 0x2);
    put(&s.join("releve.tmp"), "x");
    put(&far.join("projet.txt"), "derrière une jonction");
    junction(&s.join("Projets"), &far);
    let r = report(&save(&d, vec![], &[&s]));
    fs::remove_dir(s.join("Projets")).unwrap();
    assert!(r.contains("exclu") || r.contains("ignoré"), "aucune mention :\n{r}");
}

/// WB-009 : annulée pendant la vérification : ni « aucun écart » au rapport, ni sauvegarde marquée complète.
#[test]
fn wb009_cancelled_verification_is_not_a_success() {
    let t = Tmp::new("verif_annulee");
    let (s, d) = (t.join("src"), t.join("sauv"));
    put(&s.join("a.txt"), "a");
    let o = save_with(&d, vec![], &[&s], &settings(), &|m, sh| {
        if m.starts_with(VERIFYING) {
            sh.cancel.store(true, Relaxed);
        }
    });
    assert!(o.cancelled);
    assert!(!report(&o).contains("Aucun écart") && info(&d).incomplete, "incomplete = {}\n{}", info(&d).incomplete, report(&o));
}

/// WB-010 : source devenue illisible pendant la vérification approfondie : non vérifiée, donc pas « identique ».
#[test]
fn wb010_unreadable_source_is_not_verified() {
    let t = Tmp::new("verif_illisible");
    let (s, d) = (t.join("src"), t.join("sauv"));
    put(&s.join("a.txt"), "a");
    let lock = std::sync::Mutex::new(None);
    let cfg = Settings { verify_content: true, ..settings() };
    let o = save_with(&d, vec![], &[&s], &cfg, &|m, _| {
        if m.starts_with(VERIFYING) {
            *lock.lock().unwrap() = Some(fs::File::options().read(true).share_mode(0).open(s.join("a.txt")).unwrap());
        }
    });
    assert!(!report(&o).contains("tous les fichiers sont présents et identiques"), "{}", report(&o));
}

/// WB-010 (variante) : source disparue (disque ou partage débranché) au moment de la vérification.
#[test]
fn wb010_missing_source_at_verification_is_reported() {
    let t = Tmp::new("verif_absente");
    let (s, d) = (t.join("src"), t.join("sauv"));
    put(&s.join("a.txt"), "a");
    let o = save_with(&d, vec![], &[&s], &settings(), &|m, _| {
        if m.starts_with(VERIFYING) {
            fs::rename(&s, t.join("debranche")).unwrap();
        }
    });
    assert!(!o.complete() && !report(&o).contains("Aucun écart"), "{}", report(&o));
}

/// WB-011 : dossier demandé mais refusé (destination dans la source) : `backup.json` doit dire « incomplète », comme le bilan.
#[test]
fn wb011_backup_json_agrees_with_the_outcome() {
    let t = Tmp::new("incoherent");
    let (a, b) = (t.join("a"), t.join("b"));
    put(&a.join("x.txt"), "x");
    put(&b.join("y.txt"), "y");
    let d = b.join("sauv");
    let o = save(&d, vec![], &[&a, &b]);
    assert!(!o.complete());
    assert!(info(&d).incomplete, "bilan : {} ; backup.json : complète", o.summary);
}

/// WB-012 : fichiers OneDrive non copiés : la sauvegarde ne doit pas être annoncée comme simplement « terminée ».
#[test]
fn wb012_online_only_files_show_in_the_summary() {
    let t = Tmp::new("en_ligne");
    let (s, d) = (t.join("src"), t.join("sauv"));
    put(&s.join("local.txt"), "x");
    for i in 0..5 {
        put(&s.join(format!("nuage{i}.txt")), "x");
        set_attr(&s.join(format!("nuage{i}.txt")), 0x1000);
    }
    let o = save(&d, vec![], &[&s]);
    assert!(!o.complete() || o.summary.contains("en ligne"), "{}", o.summary);
}

/// WB-013 : le Bureau redirigé dans OneDrive ne doit être copié qu'une fois.
#[test]
fn wb013_nested_sources_are_copied_once() {
    let t = Tmp::new("imbrique");
    let (od, d) = (t.join("OneDrive"), t.join("sauv"));
    put(&od.join("Desktop/a.txt"), "a");
    put(&od.join("autre.txt"), "b");
    let folders = [folder("Desktop", &od.join("Desktop")), folder("OneDrive", &od)].concat();
    let o = save(&d, folders, &[]);
    assert_eq!(o.copied_files, 2, "{}", o.summary);
}

/// WB-014 : nombre d'erreurs du rapport égal au nombre réel, même au-delà de la limite d'affichage.
#[test]
fn wb014_report_counts_every_error() {
    let t = Tmp::new("erreurs");
    let (s, d) = (t.join("src"), t.join("sauv"));
    let locks: Vec<_> = (0..300)
        .map(|i| {
            put(&s.join(format!("{i}.txt")), "x");
            fs::File::options().read(true).share_mode(0).open(s.join(format!("{i}.txt"))).unwrap()
        })
        .collect();
    let r = report(&save(&d, vec![], &[&s]));
    drop(locks);
    assert!(r.contains("et 280 autre(s)"), "{}", r.lines().find(|l| l.contains("autre(s) erreur")).unwrap_or("?"));
}

/// WB-015 : deux enregistrements de même taille à moins de 2 s : le second doit être sauvegardé (NTFS → NTFS).
#[test]
fn wb015_same_size_change_within_two_seconds() {
    let t = Tmp::new("deux_secondes");
    let (s, d) = (t.join("src"), t.join("sauv"));
    let base = SystemTime::now() - Duration::from_secs(3600);
    put(&s.join("config.ini"), "mode=1");
    set_mtime(&s.join("config.ini"), base);
    save(&d, vec![], &[&s]);
    put(&s.join("config.ini"), "mode=2");
    set_mtime(&s.join("config.ini"), base + Duration::from_millis(1500));
    let o = save(&d, vec![], &[&s]);
    assert_eq!(text(&d.join("src/config.ini")).as_deref(), Some("mode=2"), "{}", o.summary);
}

/// WB-016 : racine d'un disque ajoutée : la corbeille ne fait pas partie des données.
#[test]
fn wb016_recycle_bin_is_skipped() {
    let t = Tmp::new("corbeille");
    let (s, d) = (t.join("src"), t.join("sauv"));
    put(&s.join("a.txt"), "a");
    put(&s.join("$RECYCLE.BIN/S-1-5-21-1/$RABC.txt"), "supprimé par l'utilisateur");
    set_attr(&s.join("$RECYCLE.BIN"), 0x6);
    save(&d, vec![], &[&s]);
    assert!(!d.join("src/$RECYCLE.BIN").exists());
}

/// WB-017 : Vivaldi range ses profils dans `%LOCALAPPDATA%`, comme Chrome.
#[test]
fn wb017_vivaldi_profile_is_in_local_app_data() {
    let v = crate::profiles::all_profiles().into_iter().find(|p| p.name == "Vivaldi").unwrap();
    assert_eq!(v.path, crate::paths::local_app_data().join(r"Vivaldi\User Data"));
}

/// WB-018 : deux instances sur la même destination : la seconde doit être refusée, ou toutes deux aboutir.
#[test]
fn wb018_two_instances_on_the_same_destination() {
    let t = Tmp::new("deux_instances");
    let (s, d) = (t.join("src"), t.join("sauv"));
    for i in 0..1500 {
        put(&s.join(format!("{}/{i}.txt", i % 20)), "contenu");
    }
    let run = || save(&d, vec![], &[&s]);
    let (a, b) = std::thread::scope(|sc| {
        let (x, y) = (sc.spawn(run), sc.spawn(run));
        (x.join().unwrap(), y.join().unwrap())
    });
    let refused = |o: &Outcome| o.summary.contains("autre sauvegarde est en cours");
    assert!((a.complete() || refused(&a)) && (b.complete() || refused(&b)), "1 : {}\n2 : {}", a.summary, b.summary);
    assert!(a.complete() || b.complete());
    assert!(!info(&d).incomplete);
    assert!(!d.join(".winbackup.lock").exists(), "verrou retiré");
}

/// WB-020 : première copie d'un fichier : rien ne doit exister sous son nom définitif avant la fin. Un arrêt brutal y laisse
/// sinon un fichier de la bonne taille au contenu incomplet, qu'une restauration reprendrait.
#[test]
fn wb020_partial_file_never_has_its_final_name() {
    let t = Tmp::new("partiel");
    let (s, d) = (t.join("src"), t.join("sauv"));
    fs::create_dir_all(&s).unwrap();
    fs::write(s.join("gros.bin"), vec![7u8; 300 << 20]).unwrap();
    let shared = Arc::new(Shared::default());
    let tasks = [Task::new("t", s.clone(), d.clone(), Arc::new(Filter::standard()))];
    let plan = Plan { parallel_sources: 1, threads: 1 };
    let opts = RunOptions { plan, retries: 0, retry_delay: Duration::ZERO, verify_content: false };
    let (watch, target) = (shared.clone(), d.join("gros.bin"));
    let seen = std::thread::spawn(move || {
        while watch.done_files.load(Relaxed) == 0 {
            if target.exists() && watch.done_bytes.load(Relaxed) < 300 << 20 {
                return true;
            }
        }
        false
    });
    copy::run(&tasks, Mode::Copy, &opts, &shared);
    assert!(!seen.join().unwrap(), "nom définitif présent alors que la copie n'est pas finie");
}

/// Dossier dont l'emplacement a changé : la protection reste acquise aux sauvegardes suivantes, pas seulement à la première.
#[test]
fn moved_source_stays_protected() {
    let t = Tmp::new("deplace");
    let (old, new, d) = (t.join("ancien/Documents"), t.join("nouveau/Documents"), t.join("sauv"));
    put(&old.join("seul_ici.txt"), "x");
    put(&new.join("b.txt"), "b");
    save(&d, documents(&old), &[]);
    for _ in 0..3 {
        assert!(save(&d, documents(&new), &[]).complete());
        assert!(d.join("Documents/seul_ici.txt").is_file() && info(&d).folders[0].keep_removed);
    }
}

/// Disque trop petit pour un fichier : arrêt net avec sa cause, pas une « annulation » de l'utilisateur.
#[test]
fn stop_reason_is_not_a_cancellation() {
    let t = Tmp::new("arret");
    let (s, d) = (t.join("src"), t.join("sauv"));
    for i in 0..200 {
        put(&s.join(format!("{i}.txt")), "x");
    }
    let o = save_with(&d, vec![], &[&s], &settings(), &|m, shared| {
        if m.starts_with("Plan de copie") {
            shared.stop("Disque plein".into());
        }
    });
    assert!(!o.cancelled && !o.complete(), "{}", o.summary);
    assert!(report(&o).contains("Disque plein") && info(&d).incomplete, "{}", report(&o));
}

/// Poste cloné depuis la même image : même identifiant Windows, matériel différent. C'est un autre poste.
#[test]
fn cloned_pc_is_another_install() {
    let mut b = BackupInfo::new();
    assert!(b.same_machine() && !b.other_install());
    if !b.hardware_id.is_empty() {
        b.hardware_id = "00000000-1111-2222-3333-444444444444".into();
        assert!(b.other_install() && !b.same_machine());
    }
    // Sauvegarde d'une version précédente, sans identifiant du matériel : seul le nom distingue deux clones
    b.hardware_id.clear();
    assert!(b.same_machine());
    b.machine = "AUTRE-POSTE".into();
    assert!(!b.same_machine());
}

// ───────────────────────── Mesures ─────────────────────────

/// Temps d'une copie, d'une passe sans modification et d'une vérification, sur des dossiers existants.
/// `WB_SRC=… WB_DST=… WB_THREADS=16 cargo test --release audit::bench -- --ignored --nocapture`
#[test]
#[ignore = "mesure, pas un test"]
fn bench_engine() {
    let (Some(src), Some(dst)) = (std::env::var_os("WB_SRC"), std::env::var_os("WB_DST")) else { return };
    let num = |k: &str, d: usize| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
    let plan = Plan { parallel_sources: 1, threads: num("WB_THREADS", 16) };
    let modes = std::env::var("WB_MODES").unwrap_or_else(|_| "copie,increment,verif".into());
    let tasks = [Task::new("banc", src.into(), dst.into(), Arc::new(Filter::standard()))];
    for m in modes.split(',') {
        let mode = if m.starts_with("verif") { Mode::Verify } else { Mode::Copy };
        let opts = RunOptions { plan, retries: 0, retry_delay: Duration::ZERO, verify_content: m == "verif_contenu" };
        let shared = Arc::new(Shared::default());
        let start = std::time::Instant::now();
        if m == "enumeration" {
            let (bytes, files) = copy::measure(&tasks[0].src, &tasks[0].filter, &shared.cancel);
            println!("MESURE;{m};{};{:.3};{files};{bytes}", plan.threads, start.elapsed().as_secs_f64());
            continue;
        }
        let r = &copy::run(&tasks, mode, &opts, &shared)[0];
        let secs = start.elapsed().as_secs_f64();
        println!("MESURE;{m};{};{secs:.3};{};{};échecs={};écarts={}", plan.threads, shared.done_files.load(Relaxed), r.bytes, r.failed, r.mismatch_count);
    }
}

/// Cycle complet (sauvegarde, relance sans modification, restauration à l'identique), avec ou sans journal détaillé.
/// `WB_SRC=… WB_DST=… [WB_LOG=1] [WB_CONTENT=1] [WB_FLUSH=1] cargo test --release audit::bench_cycle -- --ignored --nocapture`
#[test]
#[ignore = "mesure, pas un test"]
fn bench_cycle() {
    let (Some(src), Some(dst)) = (std::env::var_os("WB_SRC"), std::env::var_os("WB_DST")) else { return };
    let on = |k: &str| std::env::var_os(k).is_some();
    let cfg = Settings { detailed_log: on("WB_LOG"), verify_content: on("WB_CONTENT"), flush_to_disk: on("WB_FLUSH"), ..Settings::default() };
    let (src, dst) = (PathBuf::from(src), PathBuf::from(dst));
    let show = |what: &str, o: &Outcome, start: std::time::Instant| {
        let r = report(o);
        let phases = r.lines().find(|l| l.contains("Copie") && l.contains("Vérification")).unwrap_or("").trim().to_string();
        println!("MESURE;{what};{:.3};{};{phases}", start.elapsed().as_secs_f64(), o.summary);
    };
    for what in std::env::var("WB_MODES").unwrap_or_else(|_| "sauvegarde,sauvegarde,restauration".into()).split(',') {
        let start = std::time::Instant::now();
        let o = if what == "restauration" {
            let req = RestoreRequest { source: dst.clone(), options: Options::none(), restore_profiles: false };
            ops::restore_with(&req, &cfg, &Arc::new(Shared::default()), &|_: Level, _: String| {}, vec![])
        } else {
            save_with(&dst, vec![], &[&src], &cfg, &|_, _| {})
        };
        show(what, &o, start);
    }
}
