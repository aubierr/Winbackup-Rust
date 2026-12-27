//! Orchestration des opérations : analyse, sauvegarde, restauration, rapport.

use crate::appver;
use crate::config::Settings;
use crate::copy::{self, Filter, Mode, RunOptions, Shared, Task, TaskResult};
use crate::extras;
use crate::meta::{self, BackupInfo, Folder, FolderKind};
use crate::paths::{self, SystemFolder};
use crate::printers;
use crate::profiles::{self, Profile, PROFILES_DIR};
use crate::storage;
use crate::util::{format_duration, format_size, long_path, machine_name, norm_key, now_stamp, overlaps, user_name, Level};
use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const REPORT_FILE: &str = "backup_report.txt";
/// Liste complète des erreurs et des écarts, quand le rapport n'en montre qu'une partie
pub const ERRORS_FILE: &str = "backup_errors.txt";
/// Présent (et verrouillé) pendant une sauvegarde : une seule à la fois dans un même dossier
const LOCK_FILE: &str = ".winbackup.lock";
const RESERVED_NAMES: [&str; 8] = [
    "Profiles",
    "Public",
    extras::DESKTOP_SETTINGS_DIR,
    extras::WIFI_DIR,
    extras::TASKBAR_DIR,
    printers::PRINTERS_DIR,
    extras::NETWORK_DIR,
    extras::PROGRAMS_DIR,
];
const MOZILLA_CONFIG_FILES: [&str; 4] = ["profiles.ini", "profiles.ini.lock", "profiles.ini.salt", "installs.ini"];
/// Noms canoniques des dossiers système : jamais attribués à un dossier supplémentaire (la restauration
/// les envoie vers le dossier système de ce poste).
const SYSTEM_NAMES: [&str; 10] = ["Desktop", "Documents", "Pictures", "Music", "Downloads", "Videos", "Contacts", "Favorites", "OneDrive", "LocalBackup"];

pub type LogFn<'a> = &'a (dyn Fn(Level, String) + Sync);

// ───────────────────────── Dossiers de la sauvegarde ─────────────────────────

/// `taken` : noms déjà pris, en minuscules.
fn unique_name(base: &str, taken: &HashSet<String>) -> String {
    let mut name = base.to_string();
    let mut n = 2;
    while taken.contains(&name.to_lowercase()) {
        name = format!("{base} ({n})");
        n += 1;
    }
    name
}

fn leaf_name(p: &Path) -> String {
    match p.file_name() {
        Some(n) => n.to_string_lossy().to_string(),
        None => {
            // Racine de lecteur : D:\ → « Lecteur D »
            let s = p.to_string_lossy();
            format!("Lecteur {}", s.chars().next().unwrap_or('X').to_ascii_uppercase())
        }
    }
}

/// Un nom unique par dossier dans la sauvegarde (deux « Documents » ne se mélangent pas).
/// `previous` : mappings déjà présents dans le dossier de sauvegarde. Un dossier supplémentaire garde son nom
/// d'une sauvegarde à l'autre, et un nom déjà utilisé n'est jamais réattribué à une autre source (la sauvegarde
/// incrémentale ne supprime rien : les deux contenus se mélangeraient).
pub fn build_mappings(folders: &[SystemFolder], custom: &[PathBuf], previous: &[Folder]) -> Vec<Folder> {
    let lower = |s: &str| s.to_lowercase();
    let mut maps: Vec<Folder> = Vec::new();
    let mut taken: HashSet<String> = RESERVED_NAMES.iter().chain(SYSTEM_NAMES.iter()).map(|s| lower(s)).collect();
    taken.extend(previous.iter().map(|m| lower(&m.name)));
    let mut covered: HashSet<String> = HashSet::new();
    for f in folders {
        let p = f.path.to_string_lossy().to_string();
        covered.insert(norm_key(&f.path));
        taken.insert(lower(f.name.split('/').next().unwrap_or(&f.name)));
        maps.push(Folder {
            name: f.name.clone(),
            source_path: p.clone(),
            restore_path: p,
            kind: if f.is_public { FolderKind::Public } else { FolderKind::System },
            keep_removed: false,
        });
    }
    for c in custom {
        let key = norm_key(c);
        if !covered.insert(key.clone()) {
            continue;
        }
        let reused = previous
            .iter()
            .find(|m| {
                m.kind == FolderKind::Custom
                    && norm_key(Path::new(&m.source_path)) == key
                    && safe_backup_name(&m.name)
                    && !SYSTEM_NAMES.iter().any(|n| n.eq_ignore_ascii_case(&m.name))
                    && !maps.iter().any(|x| x.name.eq_ignore_ascii_case(&m.name))
            })
            .map(|m| m.name.clone());
        let name = reused.unwrap_or_else(|| unique_name(&leaf_name(c), &taken));
        taken.insert(lower(&name));
        let p = c.to_string_lossy().to_string();
        maps.push(Folder { name, source_path: p.clone(), restore_path: p, kind: FolderKind::Custom, keep_removed: false });
    }
    // Même nom, autre emplacement que la fois précédente (Documents redirigé vers OneDrive) : ce que contient déjà la
    // sauvegarde vient de l'ancien emplacement, le miroir ne doit plus rien y retirer
    for m in &mut maps {
        if let Some(old) = previous.iter().find(|o| o.name.eq_ignore_ascii_case(&m.name)) {
            m.keep_removed = old.keep_removed || norm_key(Path::new(&old.source_path)) != norm_key(Path::new(&m.source_path));
        }
    }
    maps
}

/// Nom de dossier lu dans une sauvegarde : relatif, sans `..` ni lecteur (sinon la restauration lirait ailleurs).
fn safe_backup_name(name: &str) -> bool {
    !name.is_empty()
        && name.split(['/', '\\']).all(|c| {
            !c.trim().is_empty() && c != "." && c != ".." && !c.chars().any(|ch| matches!(ch, ':' | '<' | '>' | '"' | '|' | '?' | '*') || (ch as u32) < 32)
        })
}

fn resolve_restore_path(m: &Folder) -> PathBuf {
    if m.kind == FolderKind::System {
        if let Some(p) = paths::current_location_for(&m.name) {
            return p;
        }
    }
    if m.kind == FolderKind::Public {
        if let Some(p) = paths::current_public_for(&m.name) {
            return p;
        }
    }
    PathBuf::from(paths::rebase_user_profile(&m.restore_path, &paths::user_profile().to_string_lossy()))
}

/// Dossier sur un lecteur que ce poste n'a pas (`D:` absent) : restauré dans le profil de l'utilisateur.
fn existing_drive(dst: PathBuf, name: &str) -> (PathBuf, bool) {
    let s = dst.to_string_lossy();
    let missing = s.as_bytes().get(1) == Some(&b':') && !Path::new(&format!("{}\\", &s[..2])).exists();
    if missing {
        (paths::user_profile().join(name.replace('/', "\\")), true)
    } else {
        (dst, false)
    }
}

/// Réserve le dossier de sauvegarde. `Err` : une autre sauvegarde y est en cours. Un dossier qui n'accepte pas ce fichier
/// (`Ok(None)`) n'empêche pas la sauvegarde.
fn lock_backup(dest: &Path) -> Result<Option<std::fs::File>, String> {
    use std::os::windows::fs::OpenOptionsExt;
    const DELETE_ON_CLOSE: u32 = 0x0400_0000;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(false).share_mode(0).custom_flags(DELETE_ON_CLOSE);
    match o.open(dest.join(LOCK_FILE)) {
        Ok(f) => Ok(Some(f)),
        Err(e) if e.raw_os_error() == Some(32) => Err(format!("Une autre sauvegarde est en cours dans {}", dest.display())),
        Err(e) => {
            crate::trace!("Verrou {LOCK_FILE} non posé : {}", crate::trace::err(&e));
            Ok(None)
        }
    }
}

/// Une sauvegarde écrit-elle en ce moment dans ce dossier ?
fn backup_running(root: &Path) -> bool {
    std::fs::File::open(root.join(LOCK_FILE)).is_err_and(|e| e.raw_os_error() == Some(32))
}

fn backup_subpath(root: &Path, name: &str) -> PathBuf {
    root.join(name.replace('/', "\\"))
}

fn filter_for(m: &Folder) -> Arc<Filter> {
    let f = Filter::standard();
    Arc::new(if m.kind == FolderKind::Public { f.with_public_dirs() } else { f })
}

// ───────────────────────── Validation ─────────────────────────

/// Dossiers de Windows et des programmes, sous leurs différentes écritures (variables d'environnement, autre lecteur).
fn system_dirs() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = [r"C:\Windows", r"C:\Program Files", r"C:\Program Files (x86)", r"C:\ProgramData"].map(PathBuf::from).to_vec();
    v.extend(
        ["SystemRoot", "windir", "ProgramFiles", "ProgramFiles(x86)", "ProgramW6432", "ProgramData"]
            .iter()
            .filter_map(std::env::var_os)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from),
    );
    v
}

/// Forme comparable d'un chemin : sans préfixe `\\?\`, noms courts (`PROGRA~1`) développés.
fn comparable(p: &Path) -> PathBuf {
    let s = p.to_string_lossy().replace('/', "\\");
    let s = match s.strip_prefix(r"\\?\UNC\") {
        Some(rest) => format!(r"\\{rest}"),
        None => s.strip_prefix(r"\\?\").unwrap_or(&s).to_string(),
    };
    crate::util::expand_short_names(Path::new(&s))
}

fn check_path(p: &Path, what: &str) -> Result<PathBuf, String> {
    let s = p.to_string_lossy();
    if s.trim().is_empty() {
        return Err(format!("Chemin {what} vide"));
    }
    if s.chars().any(|c| matches!(c, '<' | '>' | '"' | '|' | '?' | '*') || (c as u32) < 32) && !s.starts_with(r"\\?\") {
        return Err("Le chemin contient des caractères interdits".into());
    }
    if !p.is_absolute() {
        return Err(format!("Le chemin {what} doit être absolu"));
    }
    if p.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        return Err(format!("Chemin {what} refusé (contient « .. ») : {s}"));
    }
    let c = comparable(p);
    if system_dirs().iter().any(|d| crate::util::is_within(&c, d)) {
        return Err(format!("Dossier système refusé : {s}"));
    }
    Ok(c)
}

pub fn validate_destination(p: &Path) -> Result<(), String> {
    check_path(p, "de destination")?;
    if p.is_file() {
        return Err(format!("La destination est un fichier : {}", p.display()));
    }
    Ok(())
}

/// Destination d'un dossier lue dans `backup_mappings.json`. La sauvegarde peut venir d'un partage accessible à
/// d'autres : on refuse ce qui permettrait de lancer un programme sur ce poste (dossiers système, Démarrage) ou de
/// recopier la sauvegarde sur elle-même.
pub fn validate_restore_target(dst: &Path, src: &Path) -> Result<(), String> {
    let c = check_path(dst, "de restauration")?;
    let autostart = [paths::app_data().join(r"Microsoft\Windows\Start Menu"), paths::app_data().join(r"Microsoft\Internet Explorer\Quick Launch")];
    if autostart.iter().any(|d| crate::util::is_within(&c, d)) {
        return Err(format!("Restauration refusée dans le menu Démarrer / Démarrage : {}", dst.display()));
    }
    if overlaps(&c, &comparable(src)) || overlaps(&crate::util::real_path(dst), &crate::util::real_path(src)) {
        return Err(format!("Restauration refusée : {} contient la sauvegarde", dst.display()));
    }
    Ok(())
}

// ───────────────────────── Recherche de sauvegardes existantes

#[derive(Clone, Debug)]
pub struct FoundBackup {
    pub path: PathBuf,
    pub date: String,
    pub machine: String,
    pub user: String,
    pub incomplete: bool,
}

impl FoundBackup {
    pub fn label(&self) -> String {
        let date = self.date.replace('T', " ");
        let date = date.get(..16).unwrap_or(&date);
        let state = if self.incomplete { " (incomplète)" } else { "" };
        format!("{date} · {} · {}{state} — {}", self.machine, self.user, self.path.display())
    }
}

/// Sauvegarde WinBackup lisible dans `dir` (`backup.json` présent et pris en charge).
fn read_backup(dir: &Path) -> Option<FoundBackup> {
    let info = meta::read(dir)?.ok()?;
    let machine = if info.machine.is_empty() { crate::util::file_name(dir) } else { info.machine };
    Some(FoundBackup { path: dir.to_path_buf(), date: info.date, machine, user: info.user, incomplete: info.incomplete })
}

/// Exécute `f` sur chaque élément avec au plus `threads` threads, résultats dans l'ordre des éléments
/// (les accès réseau se chevauchent au lieu de s'additionner).
fn par_map<T: Sync, R: Send>(items: &[T], threads: usize, f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let out = std::sync::Mutex::new(Vec::with_capacity(items.len()));
    std::thread::scope(|s| {
        for _ in 0..items.len().min(threads) {
            s.spawn(|| loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(item) = items.get(i) else { break };
                let r = f(item);
                out.lock().unwrap().push((i, r));
            });
        }
    });
    let mut v = out.into_inner().unwrap();
    v.sort_unstable_by_key(|(i, _)| *i);
    v.into_iter().map(|(_, r)| r).collect()
}

/// Sauvegarde dans `dir`, ou une par sous-dossier (un par poste).
fn backups_in_dir(dir: &Path) -> Vec<FoundBackup> {
    if let Some(b) = read_backup(dir) {
        return vec![b];
    }
    match std::fs::read_dir(dir) {
        Ok(sub) => sub.flatten().filter(|s| s.path().is_dir()).filter_map(|s| read_backup(&s.path())).collect(),
        Err(_) => Vec::new(),
    }
}

/// Cherche dans `root` les dossiers `<prefix>*` (ex. `Sauv_WinBackup`, ou `Sauv_2026-11-17` des anciennes versions)
/// et leurs sous-dossiers (un par poste) qui contiennent une sauvegarde WinBackup (tous les postes ; le tri met
/// ensuite celui-ci en premier). Les dossiers sont lus en parallèle (NAS).
pub fn find_backups_in(root: &Path, prefix: &str) -> Vec<FoundBackup> {
    let Ok(rd) = std::fs::read_dir(root) else { return Vec::new() };
    let prefix = prefix.to_lowercase();
    let dirs: Vec<PathBuf> =
        rd.flatten().filter(|e| e.file_name().to_string_lossy().to_lowercase().starts_with(&prefix)).map(|e| e.path()).filter(|p| p.is_dir()).collect();
    par_map(&dirs, 8, |d| backups_in_dir(d)).into_iter().flatten().collect()
}

/// Ce poste d'abord (le nom du poste est conservé après remplacement), puis du plus récent au plus ancien.
pub fn sort_found(found: &mut Vec<FoundBackup>) {
    let me = machine_name();
    found.sort_by_cached_key(|b| (!b.machine.eq_ignore_ascii_case(&me), std::cmp::Reverse(b.date.clone())));
    found.dedup_by(|a, b| norm_key(&a.path) == norm_key(&b.path));
}

/// Recherche aux emplacements par défaut ; le disque local et le NAS sont explorés en même temps et chaque
/// résultat est remis dès qu'il est prêt (`on_batch`) : un NAS lent ou éteint ne retarde pas les sauvegardes locales.
pub fn find_backups_streaming(settings: &Settings, on_batch: &(dyn Fn(Vec<FoundBackup>) + Sync)) {
    let net = crate::config::network_path(settings);
    let local = PathBuf::from(&settings.default_local_path);
    std::thread::scope(|s| {
        s.spawn(|| {
            // Le dossier local est « Sauv_WinBackup » : on regarde ses voisins « Sauv* » (noms des anciennes versions compris)
            if let Some(parent) = local.parent() {
                on_batch(find_backups_in(parent, "Sauv"));
            }
        });
        if let Some(net) = &net {
            s.spawn(|| on_batch(find_backups_in(net, "Sauv")));
        }
    });
}

/// Sauvegardes présentes aux emplacements par défaut : celles de ce poste d'abord, de la plus récente à la plus ancienne.
#[cfg(test)]
pub fn find_backups(settings: &Settings) -> Vec<FoundBackup> {
    let all = std::sync::Mutex::new(Vec::new());
    find_backups_streaming(settings, &|b| all.lock().unwrap().extend(b));
    let mut found = all.into_inner().unwrap();
    sort_found(&mut found);
    found
}

/// Nom de poste ou d'utilisateur utilisable comme nom de dossier Windows.
fn valid_name(what: &str, name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err(format!("{what} vide"));
    }
    if name.chars().any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c)) || name.ends_with(['.', ' ']) || name.starts_with(' ') {
        return Err(format!("{what} invalide : « {name} » (caractères \\ / : * ? \" < > | interdits)"));
    }
    if name.len() > 64 {
        return Err(format!("{what} trop long (64 caractères au plus)"));
    }
    Ok(())
}

/// Renomme une sauvegarde quand le poste ou l'utilisateur change de nom (ex. POSTE3/p3 devient POSTE5/p5) :
/// `backup.json` est mis à jour et, si le dossier porte le nom de l'ancien poste, il prend celui du nouveau (la
/// sauvegarde est alors retrouvée automatiquement sur ce poste), ainsi que les chemins du profil de l'ancien
/// utilisateur (`C:\Users\<ancien>\...`). Les fichiers sauvegardés ne sont pas touchés. Renvoie le dossier.
pub fn rename_backup(dir: &Path, machine: &str, user: &str) -> Result<PathBuf, String> {
    let (machine, user) = (machine.trim(), user.trim());
    valid_name("Nom du poste", machine)?;
    valid_name("Nom d'utilisateur", user)?;
    let mut info = match meta::read(dir) {
        Some(Ok(i)) => i,
        Some(Err(e)) => return Err(e),
        None => return Err(format!("Pas une sauvegarde WinBackup ({} absent)", meta::BACKUP_FILE)),
    };
    // Le dossier suit le nom du poste seulement s'il le portait déjà (un dossier nommé autrement est laissé tel quel)
    let folder = crate::util::file_name(dir);
    let old_machine = if info.machine.is_empty() { folder.clone() } else { info.machine.clone() };
    let target = match dir.parent() {
        Some(parent) if folder.eq_ignore_ascii_case(&old_machine) && folder != machine => parent.join(machine),
        _ => dir.to_path_buf(),
    };
    let moved = target != dir;
    // Changement de casse seulement (POSTE5 → Poste5) : même dossier pour Windows
    if moved && target.exists() && !folder.eq_ignore_ascii_case(machine) {
        return Err(format!("{} existe déjà : renommez-le ou supprimez-le d'abord", target.display()));
    }
    if moved {
        std::fs::rename(dir, &target)
            .map_err(|e| format!("Renommage de {} impossible ({e}) : un fichier de la sauvegarde est peut-être ouvert", dir.display()))?;
    }
    // Chemins des profils (C:\Users\p3\...) au nom du nouvel utilisateur, comme à la restauration ; refait à chaque
    // renommage, même sans changement de nom (répare une sauvegarde renommée par une version précédente)
    for f in &mut info.folders {
        f.source_path = paths::rename_profile_user(&f.source_path, user);
        f.restore_path = paths::rename_profile_user(&f.restore_path, user);
    }
    info.machine = machine.to_string();
    info.user = user.to_string();
    if let Err(e) = meta::write(&target, &info) {
        // Dossier remis en place : la sauvegarde reste cohérente
        if moved {
            let _ = std::fs::rename(&target, dir);
        }
        return Err(format!("{} non modifiable : {e}", meta::BACKUP_FILE));
    }
    Ok(target)
}

// ───────────────────────── Analyse ─────────────────────────

#[derive(Clone, Debug)]
pub struct SourceStat {
    pub name: String,
    pub path: PathBuf,
    pub size: u64,
    pub files: u64,
    pub available: bool,
}

/// `sources` : (nom, chemin, est un profil d'application). Les profils sont mesurés avec leurs exclusions
/// (caches, composants…), donc à la taille réellement copiée.
pub fn analyze(sources: &[(String, PathBuf, bool)], shared: &Shared) -> Vec<SourceStat> {
    let (standard, profile) = (Filter::standard(), Filter::profile());
    // Au plus 4 parcours simultanés : l'analyse ne doit pas saturer un petit poste. Annulée : sources restantes omises.
    par_map(sources, 4, |(name, path, is_profile)| {
        if shared.cancelled() {
            return None;
        }
        let available = path.exists();
        let (size, files) = if available { copy::measure(path, if *is_profile { &profile } else { &standard }, &shared.cancel) } else { (0, 0) };
        Some(SourceStat { name: name.clone(), path: path.clone(), size, files, available })
    })
    .into_iter()
    .flatten()
    .collect()
}

// ───────────────────────── Options & résultat ─────────────────────────

#[derive(Clone, Debug)]
pub struct Options {
    pub wallpaper: bool,
    pub icons: bool,
    pub resolution: bool,
    pub network_drives: bool,
    /// Sauvegarde : liste + imprimantes réseau et pilotes ; restauration : réinstallation
    pub printers: bool,
    pub programs: bool,
    pub wifi: bool,
    /// Épinglés de la barre des tâches et du menu Démarrer (redémarre l'explorateur à la restauration)
    pub taskbar: bool,
    pub verify: bool,
    pub close_apps: bool,
}

impl Options {
    /// Aucun élément « système » (tests) : seulement la copie vérifiée.
    #[cfg(test)]
    pub fn none() -> Self {
        Options {
            wallpaper: false,
            icons: false,
            resolution: false,
            network_drives: false,
            printers: false,
            programs: false,
            wifi: false,
            taskbar: false,
            verify: true,
            close_apps: false,
        }
    }
}

impl Default for Options {
    fn default() -> Self {
        Options {
            wallpaper: true,
            icons: true,
            resolution: false,
            network_drives: false,
            printers: true,
            programs: true,
            wifi: true,
            taskbar: false,
            verify: true,
            close_apps: true,
        }
    }
}

pub struct BackupRequest {
    pub dest: PathBuf,
    pub folders: Vec<SystemFolder>,
    pub custom: Vec<PathBuf>,
    pub profiles: Vec<Profile>,
    pub options: Options,
    /// La destination contient la sauvegarde d'une autre installation de Windows (l'ancien poste) : sauvegarder
    /// quand même, confirmé par l'utilisateur. Sans cette confirmation, la sauvegarde est refusée.
    pub other_install_ok: bool,
}

pub struct RestoreRequest {
    pub source: PathBuf,
    pub options: Options,
    pub restore_profiles: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Kind {
    #[default]
    Backup,
    Restore,
}

impl Kind {
    fn title(self) -> &'static str {
        match self {
            Kind::Backup => "SAUVEGARDE",
            Kind::Restore => "RESTAURATION",
        }
    }
    fn verb(self) -> &'static str {
        match self {
            Kind::Backup => "Sauvegarde",
            Kind::Restore => "Restauration",
        }
    }
}

#[derive(Default)]
pub struct Outcome {
    pub kind: Kind,
    pub failed_sources: usize,
    pub warnings: usize,
    pub errors: usize,
    pub copied_files: u64,
    pub skipped_files: u64,
    /// Restauration : fichiers plus récents sur ce poste, conservés
    pub kept_newer: u64,
    pub copied_bytes: u64,
    pub mismatches: u64,
    /// Fichiers OneDrive seulement en ligne, non copiés
    pub online_only: u64,
    /// Restauration : fichiers différents de ce poste, gardés à côté (`.avant_winbackup`) avant d'être remplacés
    pub kept_aside: u64,
    pub cancelled: bool,
    pub elapsed: Duration,
    pub report: Option<PathBuf>,
    /// Journal détaillé (diagnostic), s'il est activé
    pub detail_log: Option<PathBuf>,
    pub summary: String,
}

impl Outcome {
    pub fn has_problems(&self) -> bool {
        self.failed_sources > 0 || self.errors > 0 || self.warnings > 0 || self.mismatches > 0
    }
    pub fn complete(&self) -> bool {
        !self.cancelled && self.failed_sources == 0 && self.errors == 0 && self.mismatches == 0
    }
}

/// Déroulement d'une opération : journal envoyé à l'interface, avertissements et erreurs retenus pour le rapport,
/// durée de chaque étape.
struct Run<'a> {
    kind: Kind,
    log: LogFn<'a>,
    notes: Vec<(Level, String)>,
    start: Instant,
    steps: Vec<(&'static str, Duration)>,
    plan_text: String,
    /// La vérification relit le contenu
    verify_content: bool,
}

impl<'a> Run<'a> {
    fn new(kind: Kind, log: LogFn<'a>) -> Self {
        Run { kind, log, notes: Vec::new(), start: Instant::now(), steps: Vec::new(), plan_text: String::new(), verify_content: false }
    }

    fn info(&self, m: String) {
        (self.log)(Level::Info, m);
    }

    /// Avertissement ou erreur : affiché et repris dans le rapport.
    fn note(&mut self, level: Level, m: String) {
        (self.log)(level, m.clone());
        self.notes.push((level, m));
    }

    fn warn(&mut self, m: String) {
        self.note(Level::Warn, m);
    }

    fn error(&mut self, m: String) {
        self.note(Level::Error, m);
    }

    /// Fichiers OneDrive « disponibles en ligne uniquement » : laissés de côté (les copier les téléchargerait tous),
    /// signalés pour que l'utilisateur les rende disponibles sur le poste s'il veut les emporter.
    fn note_online_only(&mut self, results: &[TaskResult]) {
        for r in results.iter().filter(|r| r.excluded.online_only > 0) {
            self.warn(format!(
                "{} : {} fichier(s) disponible(s) en ligne uniquement (OneDrive) non copié(s) ; pour les inclure, clic droit > « Toujours conserver sur cet appareil » puis relancer la sauvegarde",
                r.label, r.excluded.online_only
            ));
        }
    }

    /// Données laissées de côté ou modifiées par la copie, à connaître avant de se séparer de l'ancien poste.
    fn note_excluded(&mut self, results: &[TaskResult]) {
        for r in results {
            let x = &r.excluded;
            if x.links > 0 {
                let more = if x.links as usize > x.link_names.len() { ", …" } else { "" };
                self.warn(format!(
                    "{} : {} lien(s) symbolique(s) ou jonction(s) non suivi(s), leur contenu n'est pas sauvegardé (ajouter leur dossier cible si besoin) : {}{more}",
                    r.label,
                    x.links,
                    x.link_names.join(", ")
                ));
            }
            if x.encrypted > 0 {
                self.warn(format!("{} : {} fichier(s) chiffré(s) par Windows (EFS), enregistré(s) en clair dans la sauvegarde", r.label, x.encrypted));
            }
        }
    }

    /// Élévation avec un autre compte : les dossiers et profils seraient les siens.
    fn note_other_account(&mut self) {
        if let Some(u) = crate::util::other_session_user() {
            self.warn(format!(
                "WinBackup tourne sous le compte {} alors que la session est celle de {u} : Bureau, Documents et navigateurs sont ceux de {}. Relancer sans « Exécuter en tant qu'administrateur »",
                user_name(),
                user_name()
            ));
        }
    }

    /// Ferme les applications dont les profils sont copiés, et signale celles qui restent ouvertes.
    fn close_apps(&mut self, names: &[&str]) {
        let (closed, left) = self.measure("Fermeture des applications", |_| {
            let closed = profiles::close_processes(names);
            let left = profiles::still_running(names);
            (closed, left)
        });
        if !closed.is_empty() {
            self.info(format!("Applications fermées : {}", closed.join(", ")));
        }
        if !left.is_empty() {
            self.warn(format!(
                "Encore ouverte(s) malgré la fermeture : {} (profil copié pendant son utilisation, à refaire application fermée)",
                left.join(", ")
            ));
        }
    }

    /// Ce que la vérification n'a pas pu contrôler : ni un succès, ni un écart.
    fn note_unverified(&mut self, results: &[TaskResult], verify: &[TaskResult]) {
        for v in verify {
            // Erreur déjà signalée par la copie : pas répétée
            let known = results.iter().any(|r| r.label == v.label && r.error_count > 0);
            if v.error_count > 0 && !known {
                self.error(format!("{} : vérification incomplète, {}", v.label, v.errors.first().map_or("erreur de lecture", String::as_str)));
            }
            if v.unverified > 0 {
                self.warn(format!("{} : {} fichier(s) non vérifié(s), source illisible (ouverte par une autre application ?)", v.label, v.unverified));
            }
        }
    }

    /// Opération impossible avant même de commencer.
    fn abort(&self, logged: String, summary: String) -> Outcome {
        (self.log)(Level::Error, logged);
        Outcome { kind: self.kind, errors: 1, summary, ..Default::default() }
    }

    fn measure<T>(&mut self, label: &'static str, f: impl FnOnce(&mut Self) -> T) -> T {
        let t = Instant::now();
        let r = f(self);
        self.steps.push((label, t.elapsed()));
        r
    }

    fn step(&self, label: &str) -> Duration {
        self.steps.iter().filter(|(l, _)| *l == label).map(|(_, d)| *d).sum()
    }

    /// Plan matériel de la copie, annoncé dans le journal et le rapport.
    fn plan(&mut self, paths: &[&Path], task_count: usize, settings: &Settings) -> RunOptions {
        let hw = storage::probe(paths);
        let plan = storage::make_plan(&hw, task_count, settings.parallel_sources, settings.copy_threads);
        self.plan_text = describe_plan(&hw, &plan);
        self.verify_content = settings.verify_content;
        self.info(format!("Plan de copie : {}", self.plan_text));
        RunOptions {
            plan,
            retries: settings.max_retry_attempts,
            retry_delay: Duration::from_secs(settings.retry_delay_seconds.max(1)),
            verify_content: settings.verify_content,
        }
    }

    /// Vérifie les tâches copiées (sources présentes seulement).
    fn verify(&mut self, tasks: &[Task], results: &[TaskResult], opts: &RunOptions, shared: &Arc<Shared>, message: &str) -> Vec<TaskResult> {
        let vtasks: Vec<Task> = tasks.iter().zip(results).filter(|(_, r)| !r.source_missing).map(|(t, _)| t.clone()).collect();
        shared.reset();
        shared.set_current("Vérification…");
        self.info(message.to_string());
        self.measure("Vérification", |_| copy::run(&vtasks, Mode::Verify, opts, shared))
    }

    /// Bilan, durées, rapport et résumé : fin commune de la sauvegarde et de la restauration.
    fn finish(self, root: &Path, results: &[TaskResult], verify: &[TaskResult], shared: &Shared) -> Outcome {
        // Arrêt décidé par WinBackup (disque plein…) : un échec, pas une annulation
        let cancelled = shared.cancelled() && shared.stop_reason().is_none();
        let mut out = Outcome { kind: self.kind, cancelled, ..Default::default() };
        for r in results {
            out.copied_files += r.copied;
            out.skipped_files += r.skipped;
            out.kept_newer += r.kept_newer;
            out.kept_aside += r.kept_aside;
            out.online_only += r.excluded.online_only;
            out.copied_bytes += r.bytes;
            if !r.ok() && !cancelled {
                out.failed_sources += 1;
            }
        }
        out.mismatches = verify.iter().map(|r| r.mismatch_count).sum();
        out.warnings = self.notes.iter().filter(|(l, _)| *l == Level::Warn).count();
        out.errors = self.notes.iter().filter(|(l, _)| *l == Level::Error).count();
        let steps = self.steps.iter().map(|(l, d)| format!("{l} {}", format_duration(*d))).collect::<Vec<_>>().join(" · ");
        let timing_line = format!("⏱ {steps} (copie des dossiers : {})", format_duration(self.step("Copie")));
        self.info(timing_line.clone());
        out.elapsed = self.start.elapsed();
        out.report = self.write_report(&out, root, results, verify, &timing_line);
        out.summary = summary_text(&out);
        out
    }
}

fn describe_plan(hw: &storage::Hardware, plan: &storage::Plan) -> String {
    let kind = match hw.local {
        storage::StorageKind::Ssd => "SSD",
        storage::StorageKind::Hdd => "disque dur",
        storage::StorageKind::Unknown => "stockage non identifié",
    };
    let net = if hw.involves_network { format!(", réseau {} Mb/s", hw.link_speed / 1_000_000) } else { String::new() };
    format!("{} dossier(s) en parallèle, {} threads de copie ({kind}{net}, {} cœurs)", plan.parallel_sources, plan.threads, hw.cpus)
}

/// Copie + mesure du volume total en parallèle (parcours des métadonnées seulement) : donne à l'interface
/// une progression et un temps restant, et permet d'alerter tôt si la destination est trop petite.
fn copy_with_estimate(tasks: &[Task], opts: &RunOptions, shared: &Arc<Shared>, on_total: &(dyn Fn(u64) + Sync)) -> Vec<TaskResult> {
    shared.expected_bytes.store(0, std::sync::atomic::Ordering::Relaxed);
    std::thread::scope(|s| {
        s.spawn(|| {
            let mut total = 0;
            for t in tasks {
                if shared.cancelled() {
                    return;
                }
                total += copy::measure(&t.src, &t.filter, &shared.cancel).0;
            }
            if !shared.cancelled() {
                shared.expected_bytes.store(total.max(1), std::sync::atomic::Ordering::Relaxed);
                on_total(total);
            }
        });
        copy::run(tasks, Mode::Copy, opts, shared)
    })
}

// ───────────────────────── Journal détaillé ─────────────────────────

/// Version de Windows (« 24H2, build 26100.2605 ») pour l'en-tête du journal détaillé.
fn windows_version() -> String {
    let Ok(k) = winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE).open_subkey(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion") else {
        return "inconnue".into();
    };
    let get = |n: &str| k.get_value::<String, _>(n).unwrap_or_default();
    let ubr = k.get_value::<u32, _>("UBR").map(|u| format!(".{u}")).unwrap_or_default();
    format!("{} {}, build {}{ubr}", get("ProductName"), get("DisplayVersion"), get("CurrentBuild"))
}

/// Exécute l'opération avec le journal détaillé si le réglage (ou `--journal-detaille`) le demande : en-tête
/// (poste, réglages), messages du journal habituel, puis copie du fichier à côté du rapport.
fn with_detail_log(kind: Kind, root: &Path, settings: &Settings, log: LogFn, body: impl FnOnce(LogFn) -> Outcome) -> Outcome {
    if !(settings.detailed_log || crate::trace::forced()) {
        return body(log);
    }
    let label = match kind {
        Kind::Backup => "sauvegarde",
        Kind::Restore => "restauration",
    };
    if crate::trace::start(label).is_none() {
        log(Level::Warn, "Journal détaillé impossible à créer : opération lancée sans lui".into());
        return body(log);
    }
    crate::trace!("===== WinBackup {} — {} =====", env!("CARGO_PKG_VERSION"), kind.verb());
    crate::trace!("Date : {}", now_stamp());
    crate::trace!("Poste : {} / {} (administrateur : {})", machine_name(), user_name(), crate::util::is_admin());
    crate::trace!("Windows : {}", windows_version());
    crate::trace!("Identifiant d'installation : {}", crate::util::machine_id());
    crate::trace!("Programme : {}", std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default());
    crate::trace!("Réglages : {settings:?}");
    let traced = |l: Level, m: String| {
        let tag = match l {
            Level::Info => "INFO",
            Level::Warn => "AVERT",
            Level::Error => "ERREUR",
        };
        crate::trace!("[{tag}] {m}");
        log(l, m)
    };
    let mut out = body(&traced);
    crate::trace!(
        "===== FIN : {} — {} copié(s), {} à jour, {} sources en échec, {} écart(s), {} avertissement(s), {} erreur(s), annulée : {} =====",
        out.summary,
        out.copied_files,
        out.skipped_files,
        out.failed_sources,
        out.mismatches,
        out.warnings,
        out.errors,
        out.cancelled
    );
    let Some(local) = crate::trace::stop() else { return out };
    // Copie à côté du rapport (dossier de sauvegarde) en plus de celle à côté de l'exe
    let dir = out.report.as_ref().and_then(|r| r.parent().map(Path::to_path_buf)).unwrap_or_else(|| root.to_path_buf());
    let copied = local.file_name().map(|n| dir.join(n)).filter(|b| *b != local && std::fs::copy(&local, long_path(b)).is_ok());
    let also = copied.map(|c| format!(" (copie : {})", c.display())).unwrap_or_default();
    log(Level::Info, format!("Journal détaillé : {}{also}", local.display()));
    out.detail_log = Some(local);
    out
}

// ───────────────────────── Sauvegarde ─────────────────────────

pub fn backup(req: &BackupRequest, settings: &Settings, shared: &Arc<Shared>, log: LogFn) -> Outcome {
    backup_with(req, settings, shared, log, &crate::util::free_space)
}

/// Mesure de l'espace libre d'un dossier.
type FreeSpaceFn<'a> = &'a dyn Fn(&Path) -> Option<u64>;

/// Sauvegarde avec une mesure de l'espace libre fournie (permet de simuler un disque presque plein).
fn backup_with(req: &BackupRequest, settings: &Settings, shared: &Arc<Shared>, log: LogFn, free_space: FreeSpaceFn) -> Outcome {
    with_detail_log(Kind::Backup, &req.dest, settings, log, |log| {
        crate::trace!("Destination : {}", req.dest.display());
        crate::trace!("Dossiers demandés : {:?}", req.folders.iter().map(|f| f.display.as_str()).collect::<Vec<_>>());
        crate::trace!("Dossiers ajoutés : {:?}", req.custom);
        crate::trace!("Profils demandés : {:?}", req.profiles.iter().map(|p| p.display).collect::<Vec<_>>());
        crate::trace!("Options : {:?} ; autre installation acceptée : {}", req.options, req.other_install_ok);
        backup_inner(req, settings, shared, log, free_space)
    })
}

fn backup_inner(req: &BackupRequest, settings: &Settings, shared: &Arc<Shared>, log: LogFn, free_space: FreeSpaceFn) -> Outcome {
    let mut run = Run::new(Kind::Backup, log);
    shared.reset();
    shared.clear_stop();

    if let Err(e) = validate_destination(&req.dest) {
        return run.abort(e.clone(), format!("Destination invalide : {e}"));
    }
    if let Err(e) = std::fs::create_dir_all(long_path(&req.dest)) {
        return run.abort(format!("Création de la destination impossible : {e}"), format!("Destination inaccessible : {e}"));
    }
    // Avant de lire la description : une autre sauvegarde pourrait être en train de l'écrire
    let _lock = match lock_backup(&req.dest) {
        Ok(l) => l,
        Err(m) => return run.abort(m.clone(), m),
    };

    // Sauvegarde neuve : tout sera copié, on peut comparer le volume à l'espace libre.
    // Après une sauvegarde interrompue, une partie est déjà là : simple avertissement.
    let previous_info = match meta::read(&req.dest) {
        Some(Ok(i)) => Some(i),
        // Description présente mais illisible : la réécrire ferait perdre la liste des dossiers restaurables
        Some(Err(e)) if !req.other_install_ok => {
            return run.abort(
                format!("{e} : sauvegarde refusée dans {}", req.dest.display()),
                format!("Sauvegarde refusée : {} contient déjà une sauvegarde dont la description est inutilisable ({e})", req.dest.display()),
            );
        }
        Some(Err(e)) => match crate::util::copy_aside(&req.dest.join(meta::BACKUP_FILE)) {
            Ok(kept) => {
                let kept = kept.map(|k| k.display().to_string()).unwrap_or_default();
                run.warn(format!("{e} : ancien fichier gardé dans {kept}, noms des dossiers recalculés"));
                None
            }
            Err(copy) => {
                let m = format!("Sauvegarde refusée : {e}, et l'ancien fichier ne peut pas être mis de côté ({copy})");
                return run.abort(m.clone(), m);
            }
        },
        None => None,
    };
    run.note_other_account();
    // Qui a fait la sauvegarde existante ? Une autre installation de Windows (l'ancien poste, souvent du même nom) :
    // c'est sans doute une restauration qu'il fallait lancer. La même : sauvegarde miroir (fichiers disparus retirés).
    let current_id = crate::util::machine_id();
    let previous_id = previous_info.as_ref().map(|i| i.machine_id.clone()).unwrap_or_default();
    let other_install = previous_info.as_ref().is_some_and(BackupInfo::other_install);
    if other_install && !req.other_install_ok {
        let who = previous_info.as_ref().map(|i| format!("{} / {}", i.machine, i.user)).unwrap_or_default();
        return run.abort(
            format!("{} contient la sauvegarde d'une autre installation de Windows ({who}) : sauvegarde refusée", req.dest.display()),
            format!(
                "Sauvegarde refusée : {} contient la sauvegarde d'un autre poste ({who}). Sur le nouveau poste, lancez une restauration.",
                req.dest.display()
            ),
        );
    }
    // Miroir seulement pour sa propre sauvegarde : même installation ET même utilisateur (sur un PC partagé, la
    // sauvegarde d'un autre compte perdrait ses fichiers)
    let same_user = previous_info.as_ref().is_some_and(|i| i.user.eq_ignore_ascii_case(&user_name()));
    // Fichiers de quelqu'un d'autre dans ce dossier, maintenant ou lors d'une sauvegarde passée : jamais de miroir, il
    // les prendrait pour des fichiers supprimés de ce poste
    let same_machine = previous_info.as_ref().is_some_and(BackupInfo::same_machine);
    let mut mixed = previous_info.as_ref().is_some_and(|i| i.mixed || !same_user || !same_machine);
    let mirror = !previous_id.is_empty() && previous_id == current_id && same_user && !mixed;
    let fresh = !req.dest.join(meta::BACKUP_FILE).exists();
    let resumed = previous_info.as_ref().is_some_and(|i| i.incomplete);
    let no_previous = previous_info.is_none();
    let (previous, previous_apps) = previous_info.map(|i| (i.folders, i.apps)).unwrap_or_default();

    // Mesuré avant la copie : pendant, l'espace déjà consommé ferait croire à une destination trop petite
    let free_at_start = free_space(&req.dest);

    // 1. Fermer les applications dont les profils sont copiés
    if req.options.close_apps && !req.profiles.is_empty() {
        let names: Vec<&str> = req.profiles.iter().map(|p| p.process).collect();
        run.close_apps(&names);
    }

    // 2. Sources : mappings + filtrage des sources vides
    let mut mappings = build_mappings(&req.folders, &req.custom, &previous);
    mappings.retain(|m| {
        let p = Path::new(&m.source_path);
        if !p.exists() {
            run.warn(format!("Source introuvable, ignorée : {}", m.source_path));
            return false;
        }
        // Chemins résolus : la destination peut être dans la source à travers une jonction ou un lecteur `subst`
        let target = backup_subpath(&req.dest, &m.name);
        if overlaps(&target, p) || overlaps(&crate::util::real_path(&target), &crate::util::real_path(p)) {
            run.error(format!("{} ignoré : la destination est dans la source (copie infinie)", m.name));
            return false;
        }
        if !copy::is_empty(p, &filter_for(m)) {
            return true;
        }
        // Dossier vidé depuis la dernière sauvegarde : gardé, le miroir en retire les anciens fichiers (ils
        // reviendraient sinon à la restauration)
        let key = norm_key(p);
        if mirror && previous.iter().any(|f| f.name.eq_ignore_ascii_case(&m.name) && norm_key(Path::new(&f.source_path)) == key) {
            run.info(format!("{} : vidé sur ce poste depuis la dernière sauvegarde", m.name));
            return true;
        }
        run.info(format!("Source vide ignorée : {}", m.name));
        false
    });

    for m in mappings.iter().filter(|m| m.keep_removed) {
        if previous.iter().any(|o| o.name.eq_ignore_ascii_case(&m.name) && !o.keep_removed) {
            run.warn(format!(
                "{} a changé d'emplacement depuis la dernière sauvegarde ({}) : les fichiers déjà sauvegardés sont conservés, y compris ceux supprimés depuis",
                m.name, m.source_path
            ));
        }
    }
    let mut tasks: Vec<Task> = mappings
        .iter()
        .map(|m| {
            // Bureau ou Documents redirigé dans OneDrive et sauvegardé à part : pas copié une seconde fois avec OneDrive
            let inside = |o: &&Folder| {
                let (o_path, m_path) = (Path::new(&o.source_path), Path::new(&m.source_path));
                o.kind == FolderKind::System && m.kind == FolderKind::System && norm_key(o_path) != norm_key(m_path) && crate::util::is_within(o_path, m_path)
            };
            let filter = mappings.iter().filter(inside).fold(Filter::clone(&filter_for(m)), |f, o| f.without_dir(Path::new(&o.source_path)));
            Task { live_source: true, ..Task::new(m.name.clone(), PathBuf::from(&m.source_path), backup_subpath(&req.dest, &m.name), Arc::new(filter)) }
        })
        .collect();
    // Dossiers des sauvegardes précédentes non repris cette fois : leurs données restent dans la sauvegarde,
    // ils restent donc restaurables
    let mapped_keys: HashSet<String> = mappings.iter().map(|m| norm_key(Path::new(&m.source_path))).collect();
    let kept: Vec<Folder> = previous
        .iter()
        .filter(|p| {
            safe_backup_name(&p.name)
                && !mapped_keys.contains(&norm_key(Path::new(&p.source_path)))
                && !mappings.iter().any(|m| m.name.eq_ignore_ascii_case(&p.name))
                && backup_subpath(&req.dest, &p.name).is_dir()
        })
        .cloned()
        .collect();
    for k in &kept {
        run.info(format!("{} : copie d'une sauvegarde précédente conservée (restaurable)", k.name));
    }
    let profiles_root = req.dest.join(PROFILES_DIR);
    let usable_profiles: Vec<&Profile> = req
        .profiles
        .iter()
        .filter(|p| {
            let ok = p.available();
            if !ok {
                run.warn(format!("Profil {} non disponible, ignoré", p.display));
            }
            ok
        })
        .collect();
    let mut apps = previous_apps;
    if !usable_profiles.is_empty() {
        shared.set_current("Versions des applications…");
        run.measure("Versions des applications", |r| appver::before_backup(&usable_profiles, &mut apps, r.log));
    }
    for p in &usable_profiles {
        if profiles::is_chromium(p.name) && profiles::has_only_encrypted_bookmarks(&p.path) {
            run.warn(format!("Favoris de {} : certains n'existent que chiffrés pour ce poste ; les exporter en HTML (gestionnaire de favoris) ou synchroniser le compte avant de changer de poste", p.display));
        }
        let ini = p.path.parent().filter(|_| p.is_mozilla()).and_then(|d| std::fs::read_to_string(d.join("profiles.ini")).ok()).unwrap_or_default();
        if p.name == "Firefox" && profiles::store_firefox().is_some_and(|s| s != p.path) {
            run.warn("Firefox du Microsoft Store : aussi présent sur ce poste, son profil n'est pas sauvegardé (seul celui de Firefox classique l'est)".into());
        }
        for path in profiles::profiles_elsewhere(&ini) {
            run.warn(format!("{} : profil rangé ailleurs, non sauvegardé ; ajouter ce dossier à la sauvegarde : {path}", p.display));
        }
        let task = Task::new(format!("Profil {}", p.display), p.path.clone(), profiles_root.join(p.name), Arc::new(Filter::profile()));
        tasks.push(Task { live_source: true, ..task });
    }
    // Journaux SQLite d'une sauvegarde précédente devenus périmés : supprimés de la sauvegarde
    for t in &tasks[mappings.len()..] {
        for j in copy::stale_journals(&t.src, &t.dst, &t.filter) {
            if let Err(e) = std::fs::remove_file(long_path(&j)) {
                run.warn(format!("[{}] journal périmé non supprimé de la sauvegarde ({e}) : {}", t.label, j.display()));
            }
        }
    }

    // Une autre copie écrit dans ce dossier : le miroir y effacerait ses fichiers
    let targets: Vec<PathBuf> = tasks.iter().map(|t| t.dst.clone()).chain(kept.iter().map(|k| backup_subpath(&req.dest, &k.name))).collect();
    let nested = |dst: &Path| targets.iter().any(|o| o != dst && crate::util::is_within(o, dst));
    // Dossier dont l'emplacement a changé : rien n'est retiré de sa copie
    let moved = |i: usize| mappings.get(i).is_some_and(|m| m.keep_removed);
    for (i, t) in tasks.iter_mut().enumerate() {
        t.replace_type = mirror && !nested(&t.dst) && !moved(i);
        t.flush = settings.flush_to_disk;
    }
    // Pas de sauvegarde reconnue, mais des fichiers déjà là où l'on va écrire : ce ne sont pas ceux de ce poste
    if no_previous && targets.iter().any(|d| std::fs::read_dir(long_path(d)).is_ok_and(|mut r| r.next().is_some())) {
        mixed = true;
    }

    // Description écrite avant la copie et marquée incomplète : coupée (courant, fenêtre fermée), la sauvegarde reste
    // restaurable et n'est pas prise pour complète
    let mut info = BackupInfo::new();
    info.mixed = mixed;
    info.folders = mappings.iter().cloned().chain(kept.iter().cloned()).collect();
    info.apps = apps;
    info.incomplete = true;
    if let Err(e) = meta::write(&req.dest, &info) {
        run.warn(format!("Écriture de {} impossible avant la copie : {e}", meta::BACKUP_FILE));
    }

    // 3. Plan matériel + copie
    let hw_paths: Vec<&Path> = tasks.iter().map(|t| t.src.as_path()).chain(std::iter::once(req.dest.as_path())).collect();
    let opts = run.plan(&hw_paths, tasks.len(), settings);
    let check_space = |total: u64| {
        if total == 0 {
            return;
        }
        match free_at_start {
            // Dossier neuf : la copie ne peut pas aboutir, inutile de remplir le disque
            Some(free) if fresh && !mixed && total > free => {
                shared.stop(format!("Espace insuffisant à destination : {} à copier, {} libres", format_size(total), format_size(free)));
            }
            Some(free) if (resumed || fresh) && total > free => log(
                Level::Warn,
                format!(
                    "Espace peut-être insuffisant : {} à sauvegarder, {} libres (une partie est peut-être déjà copiée)",
                    format_size(total),
                    format_size(free)
                ),
            ),
            Some(free) => log(Level::Info, format!("Volume à sauvegarder : {} ({} libres à destination)", format_size(total), format_size(free))),
            None => log(Level::Info, format!("Volume à sauvegarder : {}", format_size(total))),
        }
    };
    let results = run.measure("Copie", |_| {
        shared.set_current("Copie en cours…");
        copy_with_estimate(&tasks, &opts, shared, &check_space)
    });
    run.note_online_only(&results);
    run.note_excluded(&results);
    if let Some(m) = shared.stop_reason() {
        run.error(format!("{m} : sauvegarde arrêtée"));
    }

    // 4. Fichiers de configuration Firefox / Thunderbird
    for p in usable_profiles.iter().filter(|p| p.is_mozilla()) {
        let Some(parent) = p.path.parent() else { continue };
        let cfg = profiles_root.join("Config");
        let _ = std::fs::create_dir_all(&cfg);
        for f in MOZILLA_CONFIG_FILES {
            let s = parent.join(f);
            if s.is_file() {
                if let Err(e) = std::fs::copy(&s, cfg.join(format!("{}_{}", p.name, f))) {
                    run.warn(format!("{f} de {} non sauvegardé : {e}", p.display));
                }
            }
        }
    }

    // 5. Exports
    let o = &req.options;
    if !shared.cancelled() {
        run.measure("Export", |run| export_settings(&req.dest, o, run));
    }

    // 6. Vérification
    let mut verify_results = Vec::new();
    if req.options.verify && !shared.cancelled() {
        verify_results = run.verify(&tasks, &results, &opts, shared, "Vérification de la copie…");
        run.note_unverified(&results, &verify_results);
        if let Some(m) = shared.stop_reason() {
            run.error(m);
        }
    }

    // 7. Miroir : fichiers supprimés du poste retirés de la sauvegarde (même installation de Windows seulement). Après la
    // vérification, et seulement pour un dossier entièrement copié : un fichier renommé dont la copie a échoué
    // n'existe plus que sous son ancien nom dans la sauvegarde
    let sound = |label: &str, r: &TaskResult| r.ok() && verify_results.iter().filter(|v| v.label == label).all(|v| v.ok() && v.unverified == 0);
    let all_sound = tasks.iter().zip(&results).all(|(t, r)| sound(&t.label, r));
    if mirror && !shared.cancelled() {
        let purged = run.measure("Miroir", |_| {
            shared.set_current("Retrait des fichiers supprimés du poste…");
            let mut total = copy::Purged::default();
            for (i, (t, r)) in tasks.iter().zip(&results).enumerate() {
                // Partie copiée à part : sa copie doit être bonne avant d'effacer l'ancienne
                let ready = sound(&t.label, r) && (all_sound || !t.filter.has_elsewhere());
                if nested(&t.dst) || moved(i) || shared.cancelled() {
                    continue;
                }
                if !ready {
                    log(Level::Info, format!("[{}] copie incomplète : aucun fichier retiré de la sauvegarde cette fois", t.label));
                    continue;
                }
                let p = copy::purge(&t.src, &t.dst, &t.filter, &shared.cancel);
                if p.files > 0 || p.dirs > 0 {
                    log(Level::Info, format!("[{}] {} fichier(s) supprimé(s) du poste retiré(s) de la sauvegarde", t.label, p.files));
                }
                total.files += p.files;
                total.dirs += p.dirs;
                total.errors.extend(p.errors);
            }
            total
        });
        if purged.files > 0 || purged.dirs > 0 {
            run.info(format!("Miroir : {} fichier(s) supprimé(s) du poste retiré(s) de la sauvegarde", purged.files));
        }
        for e in purged.errors.iter().take(20) {
            run.warn(format!("Miroir : {e}"));
        }
    } else if mixed {
        run.info("Ce dossier contient aussi des fichiers d'un autre utilisateur ou d'un autre poste : aucun fichier n'en est retiré".into());
    } else if !fresh && previous_id.is_empty() {
        run.info("Sauvegarde d'une version précédente de WinBackup : les fichiers supprimés du poste seront retirés à la prochaine sauvegarde".into());
    }

    // 8. Description définitive : complète seulement si tout ce qui était demandé est copié et vérifié. Une coupure
    // avant ce point laisse celle écrite avant la copie, marquée incomplète
    info.date = BackupInfo::new().date;
    info.incomplete = shared.cancelled()
        || results.iter().any(|r| !r.ok())
        || verify_results.iter().any(|r| r.mismatch_count > 0)
        || run.notes.iter().any(|(l, _)| *l == Level::Error);
    match meta::write(&req.dest, &info) {
        Ok(()) => {
            // Fichiers de description des versions précédentes : remplacés par backup.json et les dossiers « _… »
            for f in meta::LEGACY_FILES {
                let _ = std::fs::remove_file(req.dest.join(f));
            }
        }
        Err(e) => run.error(format!("Écriture de {} impossible : {e}", meta::BACKUP_FILE)),
    }

    run.finish(&req.dest, &results, &verify_results, shared)
}

/// Paramètres « hors fichiers » enregistrés avec la sauvegarde : bureau, lecteurs réseau, imprimantes, Wi-Fi,
/// épinglés, liste des programmes.
fn export_settings(dest: &Path, o: &Options, run: &mut Run) {
    let log = run.log;
    // Avertissements repris dans le rapport, pas seulement dans le journal
    let noted = std::cell::RefCell::new(Vec::new());
    let say = noting(log, &noted);
    if o.wallpaper || o.icons || o.resolution {
        extras::backup_desktop_settings(dest, o.wallpaper, o.icons, o.resolution, &say);
    }
    if o.network_drives {
        let d = extras::read_network_drives();
        match extras::save_network_drives(dest, &d) {
            Ok(()) => log(Level::Info, format!("{} lecteur(s) réseau enregistré(s) (sans identifiants)", d.len())),
            Err(e) => run.warn(format!("Lecteurs réseau non enregistrés : {e}")),
        }
    }
    if o.printers {
        match printers::export_printers(dest) {
            Ok(n) => log(Level::Info, format!("{n} imprimante(s) exportée(s)")),
            Err(e) => run.warn(format!("Export des imprimantes impossible : {e}")),
        }
        match printers::backup(dest, &say) {
            Ok(0) => {}
            Ok(n) => log(Level::Info, format!("{n} imprimante(s) réseau prête(s) à être réinstallée(s)")),
            Err(e) => run.warn(format!("Imprimantes réseau non sauvegardées : {e}")),
        }
    }
    if o.wifi {
        extras::backup_wifi(dest, &say);
    }
    if o.taskbar {
        extras::backup_taskbar(dest, &say);
    }
    if o.programs {
        match extras::export_programs(dest) {
            Ok(n) => log(Level::Info, format!("{n} programme(s) exporté(s)")),
            Err(e) => run.warn(format!("Export des programmes impossible : {e}")),
        }
    }
    run.notes.append(&mut noted.borrow_mut());
}

/// Journal d'une étape dont les avertissements et les erreurs sont aussi retenus dans `noted`.
fn noting<'a>(log: LogFn<'a>, noted: &'a std::cell::RefCell<Vec<(Level, String)>>) -> impl Fn(Level, String) + 'a {
    move |l, m| {
        if l != Level::Info {
            noted.borrow_mut().push((l, m.clone()));
        }
        log(l, m);
    }
}

// ───────────────────────── Restauration ─────────────────────────

pub fn restore(req: &RestoreRequest, settings: &Settings, shared: &Arc<Shared>, log: LogFn) -> Outcome {
    restore_with(req, settings, shared, log, profiles::all_profiles())
}

/// Restauration avec une liste de profils connus fournie (permet de tester sans toucher aux vrais profils).
pub fn restore_with(req: &RestoreRequest, settings: &Settings, shared: &Arc<Shared>, log: LogFn, known_profiles: Vec<Profile>) -> Outcome {
    with_detail_log(Kind::Restore, &req.source, settings, log, |log| {
        crate::trace!("Sauvegarde restaurée : {}", req.source.display());
        crate::trace!("Options : {:?} ; profils : {}", req.options, req.restore_profiles);
        restore_inner(req, settings, shared, log, known_profiles)
    })
}

fn restore_inner(req: &RestoreRequest, settings: &Settings, shared: &Arc<Shared>, log: LogFn, known_profiles: Vec<Profile>) -> Outcome {
    let root = &req.source;
    let mut run = Run::new(Kind::Restore, log);
    shared.reset();
    shared.clear_stop();

    if !root.is_dir() {
        let m = format!("Dossier de sauvegarde introuvable : {}", root.display());
        return run.abort(m.clone(), m);
    }

    // Description de la sauvegarde : obligatoire (sans elle, on ne sait pas où restaurer)
    let info = match meta::read(root) {
        Some(Ok(i)) => i,
        Some(Err(e)) => {
            let m = format!("Restauration impossible : {e}");
            return run.abort(m.clone(), m);
        }
        None => {
            let m = format!("Pas une sauvegarde WinBackup ({} absent) : {}", meta::BACKUP_FILE, root.display());
            return run.abort(m.clone(), m);
        }
    };
    if backup_running(root) {
        let m = format!("Restauration refusée : une sauvegarde est en cours dans {}", root.display());
        return run.abort(m.clone(), m);
    }
    run.note_other_account();
    if info.incomplete {
        run.warn("Sauvegarde incomplète (interrompue, avec des fichiers non copiés ou des écarts) : certains fichiers peuvent manquer".into());
    }

    // Profils présents dans la sauvegarde
    let profiles_root = root.join(PROFILES_DIR);
    let restore_profiles: Vec<Profile> = if req.restore_profiles && profiles_root.is_dir() {
        known_profiles.into_iter().filter(|p| profiles_root.join(p.name).is_dir()).collect()
    } else {
        Vec::new()
    };
    if req.options.close_apps && !restore_profiles.is_empty() {
        let names: Vec<&str> = restore_profiles.iter().map(|p| p.process).collect();
        run.close_apps(&names);
    }

    if !restore_profiles.is_empty() {
        shared.set_current("Versions des applications…");
        let apps: Vec<&Profile> = restore_profiles.iter().collect();
        let warnings = run.measure("Versions des applications", |r| appver::before_restore(&apps, &info.apps, r.log));
        for m in warnings {
            run.warn(m);
        }
    }

    let mut tasks: Vec<Task> = Vec::new();
    for m in &info.folders {
        // Le contenu de la sauvegarde n'est pas digne de confiance (partage réseau accessible à d'autres)
        if !safe_backup_name(&m.name) {
            run.error(format!("Nom de dossier invalide dans {}, ignoré : {}", meta::BACKUP_FILE, m.name));
            continue;
        }
        let src = backup_subpath(root, &m.name);
        if !src.exists() {
            run.error(format!("Dossier « {} » décrit dans {} mais absent de la sauvegarde", m.name, meta::BACKUP_FILE));
            continue;
        }
        let (dst, moved) = existing_drive(resolve_restore_path(m), &m.name);
        if moved {
            run.warn(format!("{} : {} est sur un lecteur absent de ce poste, restauré dans {}", m.name, m.restore_path, dst.display()));
        } else if m.kind == FolderKind::System && m.name.starts_with("OneDrive") && !dst.is_dir() {
            run.warn(format!(
                "{} : pas de dossier OneDrive à cet emplacement sur ce poste, fichiers restaurés sans synchronisation dans {}",
                m.name,
                dst.display()
            ));
        }
        if let Err(e) = validate_restore_target(&dst, &src) {
            run.error(format!("{} non restauré : {e}", m.name));
            continue;
        }
        // Un fichier modifié sur ce poste depuis la sauvegarde est conservé
        let filter = Arc::new(Filter::clone(&filter_for(m)).with_hidden());
        tasks.push(Task { keep_newer: true, keep_aside: true, flush: settings.flush_to_disk, ..Task::new(m.name.clone(), src, dst, filter) });
    }
    let mut foreign_key: Vec<&Profile> = Vec::new();
    for p in &restore_profiles {
        // Chromium : « Local State » est fusionné à part (clé de chiffrement du poste conservée)
        let saved = profiles_root.join(p.name);
        let mut filter = Filter::profile().with_hidden();
        if profiles::is_chromium(p.name) {
            filter = filter.without_file("Local State");
            // Favoris chiffrés par un autre poste : illisibles ici, et prioritaires sur la version en clair
            if !profiles::same_crypt_key(&saved.join("Local State"), &p.path.join("Local State")) {
                for f in profiles::ENCRYPTED_BOOKMARKS {
                    filter = filter.without_file(f);
                }
                foreign_key.push(p);
                if profiles::has_only_encrypted_bookmarks(&saved) {
                    run.warn(format!("Favoris de {} : certains sont chiffrés par l'ancien poste et ne peuvent pas être restaurés (importer un export HTML ou synchroniser le compte)", p.display));
                }
            }
        }
        if profiles::is_chromium(p.name) {
            match profiles::keep_bookmarks(&saved, &p.path) {
                Ok(0) => {}
                Ok(_) => run.info(format!("Favoris de {} sur ce poste gardés à côté (Bookmarks.avant_winbackup)", p.display)),
                Err(e) => run.warn(format!("Favoris de {} sur ce poste non gardés à côté : {e}", p.display)),
            }
        }
        // Outlook : archives et signatures de ce poste gardées à côté. Navigateurs : des milliers de fichiers internes,
        // remplacés sans copie
        let keep_aside = matches!(p.name, "Outlook" | "OutlookSignatures");
        let task = Task { keep_aside, flush: settings.flush_to_disk, ..Task::new(format!("Profil {}", p.display), saved, p.path.clone(), Arc::new(filter)) };
        // Journaux SQLite de ce poste qui ne correspondront plus aux bases restaurées : mis de côté (sinon rejoués
        // sur la base restaurée, ils la corrompraient)
        for j in copy::stale_journals(&task.src, &task.dst, &task.filter) {
            match crate::util::keep_aside(&j) {
                Ok(_) => run.info(format!("[{}] journal de ce poste mis de côté : {}", task.label, j.display())),
                Err(e) => run.warn(format!("[{}] journal {} non mis de côté ({e}) : base restaurée peut-être illisible", task.label, j.display())),
            }
        }
        tasks.push(task);
    }
    // Dossiers écrits par la restauration : un raccourci épinglé ne doit pas lancer un programme qu'elle y a déposé
    let restored_dirs: Vec<PathBuf> = tasks.iter().map(|t| t.dst.clone()).collect();

    let hw_paths: Vec<&Path> = tasks.iter().map(|t| t.dst.as_path()).chain(std::iter::once(root.as_path())).collect();
    let opts = run.plan(&hw_paths, tasks.len(), settings);
    let results = run.measure("Copie", |_| {
        shared.set_current("Restauration en cours…");
        copy_with_estimate(&tasks, &opts, shared, &|_| {})
    });

    // Annulée : rien de plus n'est modifié sur ce poste (profils, bureau, Wi-Fi, imprimantes…)
    if shared.cancelled() {
        if let Some(m) = shared.stop_reason() {
            run.error(format!("{m} : restauration arrêtée"));
        }
        run.info("Restauration interrompue : profils et paramètres du poste non modifiés au-delà des fichiers déjà copiés".into());
        return run.finish(root, &results, &[], shared);
    }

    for p in &foreign_key {
        match profiles::adopt_clear_bookmarks(&profiles_root.join(p.name), &p.path) {
            Ok(0) => {}
            Ok(_) => run.info(format!("Favoris de {} : version en clair reprise, rechiffrée par le navigateur au prochain lancement", p.display)),
            Err(e) => run.warn(format!("Favoris chiffrés de {} non remplacés : {e}", p.display)),
        }
    }

    // Chromium : fusion de « Local State » (profils, préférences) sans la clé de chiffrement de l'ancien poste
    for p in restore_profiles.iter().filter(|p| profiles::is_chromium(p.name)) {
        let saved = profiles_root.join(p.name).join("Local State");
        if saved.is_file() {
            match profiles::merge_local_state(&saved, &p.path.join("Local State")) {
                Ok(()) => run.info(format!("Local State de {} fusionné (clé de chiffrement du poste conservée)", p.display)),
                Err(e) => run.warn(format!("Local State de {} non restauré : {e}", p.display)),
            }
        }
    }

    // profiles.ini de Firefox / Thunderbird adapté à ce poste
    for p in restore_profiles.iter().filter(|p| p.is_mozilla()) {
        restore_profiles_ini(p, &profiles_root, &mut run);
    }

    // Paramètres : bureau, lecteurs réseau
    let o = &req.options;
    run.measure("Paramètres", |run| {
        let noted = std::cell::RefCell::new(Vec::new());
        let say = noting(log, &noted);
        // Avant le bureau : le redémarrage de l'explorateur remettrait les icônes en place
        if o.taskbar {
            let refused = extras::restore_taskbar(root, &restored_dirs, &say);
            if !refused.is_empty() {
                run.notes.push((Level::Warn, format!("Épinglé(s) de la sauvegarde refusé(s) : {}", refused.join(", "))));
            }
        }
        if (o.wallpaper || o.icons || o.resolution) && !shared.cancelled() {
            extras::restore_desktop_settings(root, o.wallpaper, o.icons, o.resolution, &say);
        }
        if o.wifi && !shared.cancelled() {
            let failed = extras::restore_wifi(root, &say);
            if !failed.is_empty() {
                run.notes.push((Level::Warn, format!("{} réseau(x) Wi-Fi non restauré(s)", failed.len())));
            }
        }
        if o.printers && !shared.cancelled() {
            let failed = printers::restore(root, &say);
            if !failed.is_empty() {
                run.notes.push((Level::Warn, format!("Imprimante(s) à réinstaller manuellement : {}", failed.join(", "))));
            }
        }
        if o.network_drives && !shared.cancelled() {
            let failed = extras::restore_network_drives(root, &say);
            if !failed.is_empty() {
                run.notes.push((Level::Warn, format!("{} lecteur(s) réseau à remapper manuellement", failed.len())));
            }
        }
        run.notes.append(&mut noted.borrow_mut());
    });

    let mut verify_results = Vec::new();
    if req.options.verify && !shared.cancelled() {
        verify_results = run.verify(&tasks, &results, &opts, shared, "Vérification de la restauration…");
        run.note_unverified(&results, &verify_results);
    }

    run.finish(root, &results, &verify_results, shared)
}

/// `profiles.ini` de Firefox / Thunderbird : celui de la sauvegarde adapté à ce poste, sinon reconstruit à partir
/// des dossiers de profil. Rien n'est supprimé : l'ancien `profiles.ini` et `installs.ini` sont mis de côté.
fn restore_profiles_ini(p: &Profile, profiles_root: &Path, run: &mut Run) {
    let Some(parent) = p.path.parent() else { return };
    let saved = profiles_root.join("Config").join(format!("{}_profiles.ini", p.name));
    let content = match std::fs::read_to_string(&saved) {
        Ok(c) => profiles::sanitize_profiles_ini(&c),
        Err(_) => {
            let folders: Vec<String> = std::fs::read_dir(profiles_root.join(p.name))
                .map(|rd| rd.flatten().filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
                .unwrap_or_default();
            let Some(built) = profiles::build_profiles_ini(&folders) else { return };
            run.warn(format!("profiles.ini absent pour {}, reconstruit à partir des dossiers", p.display));
            built
        }
    };
    let _ = std::fs::create_dir_all(parent);
    let ini = parent.join("profiles.ini");
    let written = crate::util::copy_aside(&ini).and_then(|_| crate::util::write_atomic(&ini, content));
    match written {
        Ok(()) => {
            let _ = std::fs::remove_file(parent.join("profiles.ini.lock")); // verrou, recréé par l'application
            if let Err(e) = crate::util::keep_aside(&parent.join("installs.ini")) {
                run.warn(format!("installs.ini de {} non mis de côté : {e}", p.display));
            }
            run.info(format!("profiles.ini restauré et adapté pour {} (ancien fichier mis de côté)", p.display));
        }
        Err(e) => run.warn(format!("profiles.ini non restauré pour {} : {e}", p.display)),
    }
}

// ───────────────────────── Bilan & rapport ─────────────────────────

fn summary_text(o: &Outcome) -> String {
    let verb = o.kind.verb();
    if o.cancelled {
        return format!("{verb} annulée");
    }
    let kept = if o.kept_newer > 0 { format!(", {} plus récent(s) sur ce poste conservé(s)", o.kept_newer) } else { String::new() };
    let base =
        format!("{} copié(s) ({}), {} déjà à jour{kept}, en {}", o.copied_files, format_size(o.copied_bytes), o.skipped_files, format_duration(o.elapsed));
    let online = if o.online_only > 0 { format!(", {} fichier(s) en ligne NON copié(s)", o.online_only) } else { String::new() };
    if o.complete() {
        format!("{verb} terminée{online} : {base}")
    } else {
        format!("{verb} incomplète ({} dossier(s) en échec, {} écart(s) à la vérification{online}) : {base}", o.failed_sources, o.mismatches)
    }
}

impl Run<'_> {
    fn write_report(&self, out: &Outcome, root: &Path, results: &[TaskResult], verify: &[TaskResult], timing_line: &str) -> Option<PathBuf> {
        let (notes, plan_text, content) = (&self.notes, &self.plan_text, self.verify_content);
        let mut r = String::new();
        let rule = "=".repeat(70);
        let _ = writeln!(r, "{rule}\n  RAPPORT DE {} — WinBackup {}\n{rule}", out.kind.title(), env!("CARGO_PKG_VERSION"));
        let _ = writeln!(r, "Date         : {}", now_stamp());
        let _ = writeln!(r, "Machine      : {}", machine_name());
        let _ = writeln!(r, "Utilisateur  : {}", user_name());
        let _ = writeln!(r, "Dossier      : {}", root.display());
        let _ = writeln!(r, "Durée        : {}", format_duration(out.elapsed));
        let _ = writeln!(r, "Configuration: {plan_text}");
        let _ = writeln!(r, "{timing_line}\n");

        let _ = writeln!(r, "--- Statistiques ---");
        let _ = writeln!(r, "Dossiers traités        : {}", results.len());
        let _ = writeln!(r, "Dossiers en échec       : {}", out.failed_sources);
        let _ = writeln!(r, "Fichiers copiés         : {} ({})", out.copied_files, format_size(out.copied_bytes));
        let _ = writeln!(r, "Fichiers déjà à jour    : {}", out.skipped_files);
        if out.kept_newer > 0 {
            let _ = writeln!(r, "Plus récents conservés  : {} (modifiés sur ce poste après la sauvegarde, non écrasés)", out.kept_newer);
        }
        if out.kept_aside > 0 {
            let _ = writeln!(r, "Remplacés, gardés à côté: {} (version de ce poste renommée en « .avant_winbackup »)", out.kept_aside);
        }
        if out.online_only > 0 {
            let _ = writeln!(r, "En ligne, non copiés    : {} (OneDrive)", out.online_only);
        }
        let sum = |f: fn(&copy::Excluded) -> u64| results.iter().map(|t| f(&t.excluded)).sum::<u64>();
        let (system, temporary, links) = (sum(|x| x.system), sum(|x| x.temporary), sum(|x| x.links));
        if system + temporary + links > 0 {
            let _ = writeln!(
                r,
                "Fichiers exclus         : {} ({system} système, {temporary} temporaire(s) .tmp ou .cache) ; {links} lien(s) ou jonction(s) non suivi(s)",
                system + temporary
            );
        }
        let _ = writeln!(r, "Écarts à la vérification: {}\n", out.mismatches);

        let errors_name = match out.kind {
            Kind::Backup => ERRORS_FILE.to_string(),
            Kind::Restore => format!("restore_errors_{}.txt", machine_name()),
        };
        let mut problems = String::new();
        for (lvl, m) in notes {
            let icon = if *lvl == Level::Error { "❌" } else { "⚠️" };
            let _ = writeln!(problems, "{icon} {m}");
        }
        for t in results {
            if t.source_missing {
                let _ = writeln!(problems, "❌ {} NON traité : source introuvable", t.label);
            }
            for e in t.errors.iter().take(20) {
                let _ = writeln!(problems, "❌ [{}] {e}", t.label);
            }
            if t.error_count > 20 {
                let _ = writeln!(problems, "   … et {} autre(s) erreur(s), liste complète dans {errors_name}", t.error_count - 20);
            }
        }
        let _ = writeln!(r, "--- Problèmes détectés ---");
        if problems.is_empty() {
            let _ = writeln!(r, "Aucun problème.\n");
        } else {
            let _ = writeln!(r, "{problems}");
        }

        let _ = writeln!(r, "--- Écart à la vérification ---");
        if verify.is_empty() {
            let _ = writeln!(r, "Vérification non effectuée.\n");
        } else if verify.iter().any(|v| v.cancelled) {
            let _ = writeln!(r, "⚠️ Vérification interrompue : résultat partiel, {} écart(s) relevé(s) avant l'arrêt.\n", out.mismatches);
        } else if out.mismatches == 0 {
            let unverified: u64 = verify.iter().map(|v| v.unverified).sum();
            let failed = verify.iter().filter(|v| v.error_count > 0).count();
            if unverified > 0 || failed > 0 {
                let _ = writeln!(r, "⚠️ Pas d'écart parmi les fichiers contrôlés, mais {unverified} fichier(s) et {failed} dossier(s) n'ont pas pu l'être.\n");
            } else if content {
                let _ = writeln!(r, "✅ Aucun écart : contenu de chaque fichier relu et identique.\n");
            } else {
                let _ = writeln!(r, "✅ Aucun écart : tous les fichiers à copier sont présents, avec la même taille et la même date (contenu non relu).\n");
            }
        } else {
            for v in verify.iter().filter(|v| v.mismatch_count > 0) {
                let _ = writeln!(r, "⚠️ {} : {} fichier(s) absent(s) ou différent(s)", v.label, v.mismatch_count);
                for f in v.mismatches.iter().take(10) {
                    let _ = writeln!(r, "     {f}");
                }
                if v.mismatch_count > 10 {
                    let _ = writeln!(r, "     … et {} autre(s), liste complète dans {errors_name}", v.mismatch_count - 10);
                }
            }
            let _ = writeln!(r);
        }

        let _ = writeln!(r, "--- Détail par dossier ---");
        for t in results {
            let state = if t.ok() { "✅" } else { "❌" };
            let _ = writeln!(r, "{state} {:<28} copiés {:>7} · à jour {:>7} · échecs {:>4} · {}", t.label, t.copied, t.skipped, t.failed, format_size(t.bytes));
        }
        let _ = writeln!(r, "\n{rule}");

        // Écriture : dans le dossier de sauvegarde, sinon localement (NAS en lecture seule…)
        let name = match out.kind {
            Kind::Backup => REPORT_FILE.to_string(),
            Kind::Restore => format!("restore_report_{}.txt", machine_name()),
        };
        // BOM UTF-8 : le Bloc-notes des anciens Windows 10 affiche ainsi correctement les accents
        let r = format!("\u{feff}{r}");
        let errors = full_error_list(results, verify);
        let write_in = |dir: &Path| {
            crate::util::write_atomic(&dir.join(&name), &r).ok()?;
            // Liste de la fois précédente : retirée, elle ne correspond plus au rapport
            match &errors {
                Some(e) => crate::util::write_atomic(&dir.join(&errors_name), e).ok()?,
                None => drop(std::fs::remove_file(dir.join(&errors_name))),
            }
            Some(dir.join(&name))
        };
        write_in(root).or_else(|| {
            let fallback = paths::local_app_data().join("WinBackup");
            let _ = std::fs::create_dir_all(&fallback);
            write_in(&fallback)
        })
    }
}

/// Toutes les erreurs et tous les écarts, si le rapport n'en montre qu'une partie.
fn full_error_list(results: &[TaskResult], verify: &[TaskResult]) -> Option<String> {
    if results.iter().all(|t| t.error_count <= 20) && verify.iter().all(|v| v.mismatch_count <= 10) {
        return None;
    }
    let mut l = String::from("\u{feff}");
    let mut list = |title: &str, items: &[String], count: u64| {
        if count > 0 {
            let _ = writeln!(l, "--- {title} ({count}) ---");
            for i in items {
                let _ = writeln!(l, "{i}");
            }
            if count > items.len() as u64 {
                let _ = writeln!(l, "… et {} autre(s), voir le journal détaillé", count - items.len() as u64);
            }
            let _ = writeln!(l);
        }
    };
    for t in results {
        list(&format!("{} : erreurs", t.label), &t.errors, t.error_count);
    }
    for v in verify {
        list(&format!("{} : absents ou différents", v.label), &v.mismatches, v.mismatch_count);
    }
    Some(l)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sf(name: &str, path: &str, public: bool) -> SystemFolder {
        SystemFolder { name: name.into(), display: name.into(), path: PathBuf::from(path), selected: true, is_public: public }
    }

    #[test]
    fn custom_names_never_collide() {
        let folders = vec![sf("Documents", r"C:\Users\A\Documents", false)];
        let custom =
            vec![PathBuf::from(r"D:\Documents"), PathBuf::from(r"E:\Profiles"), PathBuf::from(r"F:\Documents"), PathBuf::from(r"C:\Users\A\Documents")];
        let m = build_mappings(&folders, &custom, &[]);
        let names: Vec<_> = m.iter().map(|x| x.name.as_str()).collect();
        assert_eq!(names, ["Documents", "Documents (2)", "Profiles (2)", "Documents (3)"]);
    }

    #[test]
    fn drive_root_gets_a_name() {
        assert_eq!(leaf_name(Path::new(r"D:\")), "Lecteur D");
    }

    #[test]
    fn destination_validation() {
        assert!(validate_destination(Path::new(r"C:\Sauv_2026\PC")).is_ok());
        assert!(validate_destination(Path::new(r"\\nas\Public\Sauv")).is_ok());
        assert!(validate_destination(Path::new(r"C:\Windows\System32\x")).is_err());
        assert!(validate_destination(Path::new(r"C:\PROGRA~1\x")).is_err() || !Path::new(r"C:\PROGRA~1").exists());
        assert!(validate_destination(Path::new(r"\\?\C:\Windows\x")).is_err());
        assert!(validate_destination(Path::new(r"C:\Sauv\..\Windows")).is_err());
        assert!(validate_destination(Path::new(r"\\nas\Public\site.com")).is_ok(), "un dossier peut avoir un point dans son nom");
        assert!(validate_destination(&std::env::current_exe().unwrap()).is_err(), "un fichier n'est pas une destination");
        assert!(validate_destination(Path::new("relatif")).is_err());
    }

    #[test]
    fn untrusted_backup_contents_are_rejected() {
        for bad in ["..", r"..\x", "a/../b", r"C:\x", "", "a:b"] {
            assert!(!safe_backup_name(bad), "{bad}");
        }
        assert!(safe_backup_name("Public/Desktop") && safe_backup_name("Documents (2)"));
        let src = Path::new(r"\\nas\Sauv\PC\X");
        let startup = paths::app_data().join(r"Microsoft\Windows\Start Menu\Programs\Startup");
        assert!(validate_restore_target(&startup, src).is_err());
        assert!(validate_restore_target(Path::new(r"C:\Windows\System32"), src).is_err());
        assert!(validate_restore_target(Path::new(r"\\nas\Sauv"), src).is_err(), "la sauvegarde ne se recopie pas sur elle-même");
        assert!(validate_restore_target(&paths::documents(), src).is_ok());
    }

    #[test]
    fn names_stay_stable_between_backups() {
        let first = build_mappings(&[], &[PathBuf::from(r"D:\Documents"), PathBuf::from(r"F:\Documents")], &[]);
        assert_eq!(first.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["Documents (2)", "Documents (3)"]);
        // Deuxième sauvegarde sans D:\Documents : F:\Documents garde son nom, D:\ en reprend un neuf s'il revient
        let second = build_mappings(&[], &[PathBuf::from(r"F:\Documents"), PathBuf::from(r"E:\Documents")], &first);
        assert_eq!(second.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["Documents (3)", "Documents (4)"]);
        // Un dossier supplémentaire ne prend jamais le nom d'un dossier système
        assert_eq!(build_mappings(&[], &[PathBuf::from(r"D:\Desktop")], &[])[0].name, "Desktop (2)");
    }

    #[test]
    fn folders_json_is_pascal_case() {
        let m = build_mappings(&[sf("Documents", r"C:\U\Documents", false)], &[], &[]);
        let j = serde_json::to_string(&m).unwrap();
        assert!(j.contains("\"Name\":\"Documents\"") && j.contains("\"Kind\":\"System\""), "{j}");
    }

    #[test]
    fn restore_needs_backup_json_and_backup_removes_legacy_files() {
        let base = std::env::temp_dir().join(format!("winbackup_fmt_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (src, dest) = (base.join("src"), base.join("sauv"));
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("a.txt"), "a").unwrap();
        // Ancien format : non reconnu
        std::fs::create_dir_all(&dest).unwrap();
        for f in meta::LEGACY_FILES {
            std::fs::write(dest.join(f), "[]").unwrap();
        }
        let (settings, shared, noop) = (Settings::default(), Arc::new(Shared::default()), |_: Level, _: String| {});
        let rreq = |d: &Path| RestoreRequest { source: d.to_path_buf(), options: Options::none(), restore_profiles: false };
        let o = restore(&rreq(&dest), &settings, &shared, &noop);
        assert!(!o.complete() && o.summary.contains("backup.json"), "{}", o.summary);
        assert!(read_backup(&dest).is_none());
        // Nouvelle sauvegarde dans le même dossier : backup.json écrit, anciens fichiers retirés
        let req = BackupRequest {
            dest: dest.clone(),
            folders: vec![],
            custom: vec![src.clone()],
            profiles: vec![],
            options: Options::none(),
            other_install_ok: false,
        };
        assert!(backup(&req, &settings, &shared, &noop).complete());
        let info = meta::read(&dest).unwrap().unwrap();
        assert_eq!((info.folders.len(), info.folders[0].kind, info.incomplete), (1, FolderKind::Custom, false));
        assert!(meta::LEGACY_FILES.iter().all(|f| !dest.join(f).exists()));
        assert!(read_backup(&dest).is_some());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn mirror_on_own_backup_and_refusal_from_another_install() {
        let base = std::env::temp_dir().join(format!("winbackup_mirror_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (src, dest) = (base.join("src"), base.join("sauv"));
        std::fs::create_dir_all(src.join("sous")).unwrap();
        for f in ["garde.txt", "efface.txt", "sous/x.txt"] {
            std::fs::write(src.join(f), f).unwrap();
        }
        let (settings, shared, noop) = (Settings::default(), Arc::new(Shared::default()), |_: Level, _: String| {});
        let req = |ok: bool| BackupRequest {
            dest: dest.clone(),
            folders: vec![],
            custom: vec![src.clone()],
            profiles: vec![],
            options: Options::none(),
            other_install_ok: ok,
        };
        assert!(backup(&req(false), &settings, &shared, &noop).complete());
        let saved = backup_subpath(&dest, &meta::read(&dest).unwrap().unwrap().folders[0].name);
        assert!(saved.join("efface.txt").is_file() && saved.join("sous/x.txt").is_file());
        assert!(!meta::read(&dest).unwrap().unwrap().machine_id.is_empty());

        // Même installation, même utilisateur : les fichiers supprimés du poste quittent la sauvegarde
        std::fs::remove_file(src.join("efface.txt")).unwrap();
        std::fs::remove_dir_all(src.join("sous")).unwrap();
        assert!(backup(&req(false), &settings, &shared, &noop).complete());
        assert!(!saved.join("efface.txt").exists() && !saved.join("sous").exists() && saved.join("garde.txt").is_file());

        // Sauvegarde faite par une autre installation (l'ancien poste) : refusée sans confirmation
        let mut info = meta::read(&dest).unwrap().unwrap();
        info.machine_id = "ancien-poste".into();
        meta::write(&dest, &info).unwrap();
        std::fs::write(saved.join("ancien.txt"), "ancien").unwrap();
        let o = backup(&req(false), &settings, &shared, &noop);
        assert!(!o.complete() && o.summary.contains("restauration"), "{}", o.summary);
        // Confirmée : copie faite, mais rien n'est supprimé de la sauvegarde de l'autre poste
        assert!(backup(&req(true), &settings, &shared, &noop).complete());
        assert!(saved.join("ancien.txt").is_file());

        // Autre utilisateur sur la même installation : pas de miroir non plus
        let mut info = meta::read(&dest).unwrap().unwrap();
        info.user = "autre-compte".into();
        meta::write(&dest, &info).unwrap();
        assert!(backup(&req(false), &settings, &shared, &noop).complete());
        assert!(saved.join("ancien.txt").is_file());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn backup_then_restore_end_to_end() {
        let base = std::env::temp_dir().join(format!("winbackup_e2e_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let mk = |n: &str| {
            let d = base.join("src").join(n);
            std::fs::create_dir_all(d.join("sous")).unwrap();
            std::fs::write(d.join("a.txt"), n).unwrap();
            std::fs::write(d.join("sous/b.bin"), vec![1u8; 5000]).unwrap();
            d
        };
        let custom: Vec<PathBuf> = (0..6).map(|i| mk(&format!("dossier{i}"))).collect();
        let settings = Settings::default();
        let shared = Arc::new(Shared::default());
        let dest = base.join("sauv");
        let req =
            BackupRequest { dest: dest.clone(), folders: vec![], custom: custom.clone(), profiles: vec![], options: Options::none(), other_install_ok: false };
        let noop = |_: Level, _: String| {};
        let o = backup(&req, &settings, &shared, &noop);
        assert!(o.complete(), "{}", o.summary);
        assert_eq!(o.copied_files, 12);
        assert!(dest.join(meta::BACKUP_FILE).exists() && dest.join(REPORT_FILE).exists());

        for c in &custom {
            std::fs::remove_dir_all(c).unwrap();
        }
        let rreq = RestoreRequest { source: dest, options: Options::none(), restore_profiles: false };
        let o = restore(&rreq, &settings, &shared, &noop);
        assert!(o.complete(), "{}", o.summary);
        for (i, c) in custom.iter().enumerate() {
            assert_eq!(std::fs::read_to_string(c.join("a.txt")).unwrap(), format!("dossier{i}"));
            assert_eq!(std::fs::read(c.join("sous/b.bin")).unwrap().len(), 5000);
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn finds_backups_by_prefix_and_any_machine_name() {
        let base = std::env::temp_dir().join(format!("winbackup_find_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let mk = |rel: &str, date: &str, machine: &str| {
            let d = base.join(rel);
            std::fs::create_dir_all(&d).unwrap();
            let info = BackupInfo { date: date.into(), machine: machine.into(), user: "u".into(), ..BackupInfo::new() };
            meta::write(&d, &info).unwrap();
        };
        mk("Sauv_2026-01-01/ANCIEN-PC", "2026-01-01T10:00:00", "ANCIEN-PC");
        mk("Sauv_2026-03-05/AUTRE-PC", "2026-03-05T09:30:00", "AUTRE-PC");
        mk("Sauv_2026-02-01", "2026-02-01T08:00:00", "DIRECT"); // sauvegarde directement dans le dossier daté
        std::fs::create_dir_all(base.join("Autre/PC")).unwrap();
        std::fs::create_dir_all(base.join("Sauv_vide/PC")).unwrap();
        let mut f = find_backups_in(&base, "Sauv_");
        f.sort_by(|a, b| b.date.cmp(&a.date));
        let names: Vec<_> = f.iter().map(|b| b.machine.as_str()).collect();
        assert_eq!(names, ["AUTRE-PC", "DIRECT", "ANCIEN-PC"]);
        assert!(f[0].label().contains("2026-03-05 09:30") && f[0].label().contains("AUTRE-PC"));
        assert!(find_backups_in(&base.join("nexiste-pas"), "Sauv_").is_empty());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn own_machine_backups_come_first() {
        let base = std::env::temp_dir().join(format!("winbackup_own_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let me = machine_name();
        for (rel, date, machine) in
            [("Sauv_2026-05-01/AUTRE", "2026-05-01T10:00:00", "AUTRE".to_string()), ("Sauv_2026-02-01/MOI", "2026-02-01T10:00:00", me.clone())]
        {
            let d = base.join(rel);
            std::fs::create_dir_all(&d).unwrap();
            let info = BackupInfo { date: date.into(), machine, user: "u".into(), ..BackupInfo::new() };
            meta::write(&d, &info).unwrap();
        }
        let s = Settings { default_network_path: base.display().to_string(), default_local_path: r"Z:\inexistant\Sauv".into(), ..Settings::default() };
        let f = find_backups(&s);
        assert_eq!(f.len(), 2);
        assert_eq!(f[0].machine, me, "la sauvegarde de ce poste passe avant une plus récente d'un autre poste");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn rename_backup_updates_json_and_folder() {
        let base = std::env::temp_dir().join(format!("winbackup_rename_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let mk = |rel: &str, machine: &str| {
            let d = base.join(rel);
            std::fs::create_dir_all(d.join("Documents")).unwrap();
            std::fs::write(d.join("Documents").join("a.txt"), "x").unwrap();
            let folders = vec![meta::Folder {
                name: "Documents".into(),
                source_path: r"C:\Users\p3\Documents".into(),
                restore_path: r"C:\Users\P3\Documents".into(),
                kind: meta::FolderKind::System,
                keep_removed: false,
            }];
            meta::write(&d, &BackupInfo { machine: machine.into(), user: "p3".into(), folders, ..BackupInfo::new() }).unwrap();
            d
        };
        // Dossier au nom du poste : renommé avec lui
        let d = mk("Sauv_WinBackup/POSTE3", "POSTE3");
        let new = rename_backup(&d, " POSTE5 ", "p5").unwrap();
        assert_eq!(new, base.join("Sauv_WinBackup/POSTE5"));
        assert!(!d.exists() && new.join("Documents").join("a.txt").is_file());
        let info = meta::read(&new).unwrap().unwrap();
        assert_eq!((info.machine.as_str(), info.user.as_str()), ("POSTE5", "p5"));
        let f = &info.folders[0];
        assert_eq!((f.source_path.as_str(), f.restore_path.as_str()), (r"C:\Users\p5\Documents", r"C:\Users\p5\Documents"));
        // Changement de casse seulement
        let new2 = rename_backup(&new, "Poste5", "p5").unwrap();
        assert_eq!(meta::read(&new2).unwrap().unwrap().machine, "Poste5");
        // Dossier nommé autrement : seul backup.json change
        let other = mk("Sauv_2026-02-01", "POSTE3");
        assert_eq!(rename_backup(&other, "POSTE7", "p7").unwrap(), other);
        assert_eq!(meta::read(&other).unwrap().unwrap().machine, "POSTE7");
        // Dossier cible déjà présent : refus, rien n'est modifié
        let a = mk("Sauv_WinBackup/POSTE8", "POSTE8");
        let err = rename_backup(&a, "Poste5", "p5").unwrap_err();
        assert!(err.contains("existe déjà"), "{err}");
        assert_eq!(meta::read(&a).unwrap().unwrap().machine, "POSTE8");
        // Noms invalides, dossier qui n'est pas une sauvegarde
        assert!(rename_backup(&a, "PO/STE", "p5").is_err() && rename_backup(&a, "POSTE9", "").is_err());
        assert!(rename_backup(&base, "POSTE9", "p9").unwrap_err().contains("Pas une sauvegarde"));
        let _ = std::fs::remove_dir_all(&base);
    }
}

/// Bugs trouvés en relisant le moteur de copie et l'orchestration : chacun est rejoué sur de faux dossiers.
#[cfg(test)]
mod regressions {
    use super::*;
    use std::fs;
    use std::sync::atomic::Ordering::Relaxed;

    fn tmp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("winbackup_reg_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    fn put(p: &Path, content: &str) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(long_path(p), content).unwrap();
    }

    fn text(p: &Path) -> Option<String> {
        fs::read_to_string(long_path(p)).ok()
    }

    fn set_attr(p: &Path, attrs: u32) {
        let w = crate::util::wide(p.as_os_str());
        assert!(unsafe { windows_sys::Win32::Storage::FileSystem::SetFileAttributesW(w.as_ptr(), attrs) } != 0);
    }

    fn save(dest: &Path, folders: Vec<SystemFolder>, custom: &[&Path]) -> Outcome {
        let custom = custom.iter().map(|p| p.to_path_buf()).collect();
        let req = BackupRequest { dest: dest.into(), folders, custom, profiles: vec![], options: Options::none(), other_install_ok: false };
        let settings = Settings { max_retry_attempts: 0, ..Settings::default() };
        backup(&req, &settings, &Arc::new(Shared::default()), &|_: Level, _: String| {})
    }

    fn load(src: &Path, known: Vec<Profile>, cancelled: bool) -> Outcome {
        let shared = Arc::new(Shared::default());
        shared.cancel.store(cancelled, Relaxed);
        let req = RestoreRequest { source: src.into(), options: Options::none(), restore_profiles: true };
        restore_with(&req, &Settings::default(), &shared, &|_: Level, _: String| {}, known)
    }

    fn documents(p: &Path) -> Vec<SystemFolder> {
        vec![SystemFolder { name: "Documents".into(), display: "Documents".into(), path: p.into(), selected: true, is_public: false }]
    }

    fn info(dest: &Path) -> BackupInfo {
        meta::read(dest).unwrap().unwrap()
    }

    #[test]
    fn unreadable_folder_is_reported() {
        let b = tmp("illisible");
        let (ok, denied, d) = (b.join("Autre"), b.join("Compta"), b.join("sauv"));
        put(&ok.join("x.txt"), "x");
        put(&denied.join("important.txt"), "x");
        let icacls = |a: &[&str]| assert!(crate::util::command("icacls").arg(&denied).args(a).output().unwrap().status.success());
        icacls(&["/deny", &format!("{}:(RD)", user_name())]);
        let readable = fs::read_dir(&denied).is_ok();
        let out = save(&d, vec![], &[&ok, &denied]);
        icacls(&["/remove:d", &user_name()]);
        // Compte qui passe outre les droits : rien à vérifier
        if !readable {
            assert!(!out.complete() && out.failed_sources == 1, "{}", out.summary);
            assert!(info(&d).incomplete);
        }
        let _ = fs::remove_dir_all(&b);
    }

    #[test]
    fn online_only_folder_is_reported() {
        let b = tmp("en_ligne");
        let (s, d) = (b.join("Docs"), b.join("sauv"));
        put(&s.join("nuage.txt"), "x");
        set_attr(&s.join("nuage.txt"), 0x1000); // hors ligne
        assert_eq!(save(&d, vec![], &[&s]).warnings, 1);
        let _ = fs::remove_dir_all(&b);
    }

    #[test]
    fn restored_file_never_appears_truncated() {
        let b = tmp("tronque");
        let (s, d) = (b.join("src"), b.join("sauv"));
        put(&s.join("a.txt"), "contenu");
        save(&d, vec![], &[&s]);
        fs::remove_dir_all(&s).unwrap();
        // Reste d'une restauration coupée : repris et retiré, preuve que la copie passe par le fichier temporaire
        put(&s.join("a.txt.winbackup.tmp"), "cont");
        assert!(load(&d, vec![], false).complete());
        assert_eq!(text(&s.join("a.txt")).as_deref(), Some("contenu"));
        assert!(!s.join("a.txt.winbackup.tmp").exists());
        let _ = fs::remove_dir_all(&b);
    }

    #[test]
    fn backup_is_marked_incomplete_while_copying() {
        let b = tmp("coupee");
        let (s, d) = (b.join("src"), b.join("sauv"));
        put(&s.join("a.txt"), "x");
        let seen = std::sync::Mutex::new(None);
        let req =
            BackupRequest { dest: d.clone(), folders: vec![], custom: vec![s.clone()], profiles: vec![], options: Options::none(), other_install_ok: false };
        for _ in 0..2 {
            // « Plan de copie » : annoncé juste avant la copie ; une coupure à partir de là laisse cet état
            let out = backup(&req, &Settings::default(), &Arc::new(Shared::default()), &|_: Level, m: String| {
                if m.starts_with("Plan de copie") {
                    *seen.lock().unwrap() = meta::read(&d).and_then(Result::ok);
                }
            });
            let during = seen.lock().unwrap().take().expect("backup.json écrit avant la copie");
            assert!(during.incomplete && during.folders.len() == 1);
            assert!(out.complete() && !info(&d).incomplete);
        }
        let _ = fs::remove_dir_all(&b);
    }

    #[test]
    fn mirror_never_removes_someone_elses_files() {
        let b = tmp("partage");
        let (alice, bob, d) = (b.join("alice"), b.join("bob"), b.join("sauv"));
        put(&alice.join("alice.txt"), "A");
        put(&bob.join("bob.txt"), "B");
        save(&d, documents(&alice), &[]);
        meta::write(&d, &BackupInfo { user: "quelqu'un d'autre".into(), ..info(&d) }).unwrap();
        for _ in 0..3 {
            save(&d, documents(&bob), &[]);
            assert!(info(&d).mixed && d.join("Documents/alice.txt").exists());
        }
        // Fichiers étrangers à WinBackup : même règle
        let d = b.join("etranger");
        put(&d.join("Documents/perso.txt"), "P");
        for _ in 0..2 {
            save(&d, documents(&bob), &[]);
            assert!(d.join("Documents/perso.txt").exists());
        }
        // Sa propre sauvegarde : le miroir fonctionne toujours, y compris pour un dossier entièrement vidé
        let d = b.join("seul");
        save(&d, documents(&bob), &[]);
        assert!(!info(&d).mixed);
        fs::remove_file(bob.join("bob.txt")).unwrap();
        save(&d, documents(&bob), &[]);
        assert!(!d.join("Documents/bob.txt").exists());
        let _ = fs::remove_dir_all(&b);
    }

    #[test]
    fn cancelled_restore_leaves_the_browser_alone() {
        let b = tmp("annulee");
        let (d, dst) = (b.join("sauv"), b.join("User Data"));
        put(&d.join("Profiles/Chrome/Local State"), r#"{"profile":"ANCIEN"}"#);
        put(&dst.join("Local State"), r#"{"profile":"NOUVEAU"}"#);
        meta::write(&d, &BackupInfo::new()).unwrap();
        let chrome = || vec![Profile { name: "Chrome", display: "Chrome", process: "", path: dst.clone(), selected: true }];
        assert!(load(&d, chrome(), true).cancelled);
        assert!(text(&dst.join("Local State")).unwrap().contains("NOUVEAU"));
        load(&d, chrome(), false);
        assert!(text(&dst.join("Local State")).unwrap().contains("ANCIEN"));
        let _ = fs::remove_dir_all(&b);
    }

    #[test]
    fn files_hidden_by_the_nas_are_restored() {
        use std::os::windows::fs::MetadataExt;
        let b = tmp("caches");
        let (s, d) = (b.join("src"), b.join("sauv"));
        put(&s.join(".env"), "x");
        save(&d, vec![], &[&s]);
        set_attr(&d.join("src/.env"), 0x2); // comme le présente Samba
        fs::remove_dir_all(&s).unwrap();
        assert!(load(&d, vec![], false).complete());
        assert_eq!(fs::metadata(s.join(".env")).expect(".env restauré").file_attributes() & 0x6, 0, "visible comme avant");
        let _ = fs::remove_dir_all(&b);
    }

    #[test]
    fn profiles_ini_failure_is_in_the_report() {
        let b = tmp("ini");
        let (d, dst) = (b.join("sauv"), b.join("Firefox/Profiles"));
        put(&d.join("Profiles/Firefox/abc.default/prefs.js"), "x");
        meta::write(&d, &BackupInfo::new()).unwrap();
        put(&b.join("Firefox/profiles.ini/bloque.txt"), "un dossier porte ce nom : écriture impossible");
        let out = load(&d, vec![Profile { name: "Firefox", display: "Firefox", process: "", path: dst, selected: true }], false);
        assert!(text(&out.report.unwrap()).unwrap().contains("profiles.ini non restauré"));
        let _ = fs::remove_dir_all(&b);
    }

    #[test]
    fn file_and_folder_can_swap_and_long_names_are_updated() {
        let b = tmp("types");
        let (s, d) = (b.join("s"), b.join("d"));
        let long = format!("{}.txt", "n".repeat(244));
        put(&s.join("projet/a.txt"), "a");
        put(&s.join("notes"), "n");
        put(&s.join(&long), "v1");
        assert!(save(&d, vec![], &[&s]).complete());
        fs::remove_dir_all(s.join("projet")).unwrap();
        fs::remove_file(s.join("notes")).unwrap();
        put(&s.join("projet"), "fichier");
        put(&s.join("notes/b.txt"), "b");
        put(&s.join(&long), "version 2");
        let out = save(&d, vec![], &[&s]);
        assert!(out.complete(), "{}", out.summary);
        assert_eq!(text(&d.join("s/projet")).as_deref(), Some("fichier"));
        assert_eq!(text(&d.join("s/notes/b.txt")).as_deref(), Some("b"));
        assert_eq!(text(&d.join("s").join(&long)).as_deref(), Some("version 2"));
        let _ = fs::remove_dir_all(&b);
    }

    /// Faux disque de `capacity` octets : l'espace libre baisse à mesure que la destination se remplit.
    fn save_on_disk(dest: &Path, source: &Path, capacity: u64) -> (Outcome, u64) {
        let req = BackupRequest {
            dest: dest.into(),
            folders: vec![],
            custom: vec![source.into()],
            profiles: vec![],
            options: Options::none(),
            other_install_ok: false,
        };
        let used_when_measured = std::cell::Cell::new(0);
        let free = |d: &Path| {
            let used = fs::read_dir(d.join("src")).map_or(0, |r| r.flatten().map(|e| e.metadata().unwrap().len()).sum());
            used_when_measured.set(used_when_measured.get().max(used));
            Some(capacity.saturating_sub(used))
        };
        let out = backup_with(&req, &Settings::default(), &Arc::new(Shared::default()), &|_: Level, _: String| {}, &free);
        (out, used_when_measured.get())
    }

    #[test]
    fn free_space_is_measured_before_the_copy() {
        let b = tmp("espace");
        let s = b.join("src");
        for i in 0..50 {
            put(&s.join(format!("{i}.txt")), &"x".repeat(1000));
        }
        // 50 000 octets sur un disque de 60 000 : la place suffit, même si elle ne suffirait plus une fois la copie entamée
        let (out, used) = save_on_disk(&b.join("large"), &s, 60_000);
        assert!(out.complete(), "{}", out.summary);
        assert_eq!(used, 0, "mesuré pendant ou après la copie");
        assert!(!text(&out.report.unwrap()).unwrap().contains("Espace insuffisant"));
        // La vraie alerte reste donnée
        let (out, _) = save_on_disk(&b.join("petit"), &s, 40_000);
        assert!(!out.complete());
        assert!(text(&out.report.unwrap()).unwrap().contains("Espace insuffisant"));
        let _ = fs::remove_dir_all(&b);
    }
}
