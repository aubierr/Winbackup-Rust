//! Orchestration des opérations : analyse, sauvegarde, restauration, rapport.

use crate::appver;
use crate::config::Settings;
use crate::copy::{self, Filter, Mode, RunOptions, Shared, Task, TaskResult};
use crate::extras;
use crate::paths::{self, SystemFolder};
use crate::printers;
use crate::profiles::{self, Profile};
use crate::storage;
use crate::util::{format_duration, format_size, machine_name, now_stamp, user_name};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const MANIFEST_FILE: &str = "backup_manifest.json";
pub const MAPPINGS_FILE: &str = "backup_mappings.json";
pub const REPORT_FILE: &str = "backup_report.txt";
pub const PROFILES_DIR: &str = "Profiles";
const RESERVED_NAMES: [&str; 6] = ["Profiles", "Public", extras::DESKTOP_SETTINGS_DIR, extras::WIFI_DIR, extras::TASKBAR_DIR, printers::PRINTERS_DIR];
const MOZILLA_CONFIG_FILES: [&str; 4] = ["profiles.ini", "profiles.ini.lock", "profiles.ini.salt", "installs.ini"];
/// Noms canoniques des dossiers système : jamais attribués à un dossier supplémentaire (la restauration
/// les envoie vers le dossier système de ce poste).
const SYSTEM_NAMES: [&str; 10] = ["Desktop", "Documents", "Pictures", "Music", "Downloads", "Videos", "Contacts", "Favorites", "OneDrive", "LocalBackup"];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Level {
    Info,
    Warn,
    Error,
}

pub type LogFn<'a> = &'a (dyn Fn(Level, String) + Sync);

// ───────────────────────── Mappings & manifeste ─────────────────────────

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PathMapping {
    pub source_path: String,
    pub backup_name: String,
    pub restore_path: String,
    #[serde(default)]
    pub is_system_folder: bool,
    #[serde(default)]
    pub is_public_folder: bool,
}

#[derive(Serialize, Deserialize, Default, Debug)]
#[serde(rename_all = "PascalCase", default)]
pub struct Manifest {
    pub date: String,
    pub machine: String,
    pub user: String,
    pub folders: Vec<String>,
    /// Sauvegarde interrompue ou avec des fichiers non copiés
    pub incomplete: bool,
}

fn read_manifest(dir: &Path) -> Option<Manifest> {
    std::fs::read_to_string(dir.join(MANIFEST_FILE)).ok().and_then(|s| serde_json::from_str::<Manifest>(s.trim_start_matches('\u{feff}')).ok())
}

fn read_mappings(dir: &Path) -> Option<Result<Vec<PathMapping>, String>> {
    let s = std::fs::read_to_string(dir.join(MAPPINGS_FILE)).ok()?;
    Some(serde_json::from_str(s.trim_start_matches('\u{feff}')).map_err(|e| e.to_string()))
}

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
pub fn build_mappings(folders: &[SystemFolder], custom: &[PathBuf], previous: &[PathMapping]) -> Vec<PathMapping> {
    let lower = |s: &str| s.to_lowercase();
    let mut maps: Vec<PathMapping> = Vec::new();
    let mut taken: HashSet<String> = RESERVED_NAMES.iter().chain(SYSTEM_NAMES.iter()).map(|s| lower(s)).collect();
    taken.extend(previous.iter().map(|m| lower(&m.backup_name)));
    let mut covered: HashSet<String> = HashSet::new();
    for f in folders {
        let p = f.path.to_string_lossy().to_string();
        covered.insert(crate::util::norm_key(&f.path));
        taken.insert(lower(f.name.split('/').next().unwrap_or(&f.name)));
        maps.push(PathMapping {
            source_path: p.clone(),
            backup_name: f.name.clone(),
            restore_path: p,
            is_system_folder: !f.is_public,
            is_public_folder: f.is_public,
        });
    }
    for c in custom {
        let key = crate::util::norm_key(c);
        if !covered.insert(key.clone()) {
            continue;
        }
        let reused = previous
            .iter()
            .find(|m| {
                !m.is_system_folder
                    && !m.is_public_folder
                    && crate::util::norm_key(Path::new(&m.source_path)) == key
                    && safe_backup_name(&m.backup_name)
                    && !SYSTEM_NAMES.iter().any(|n| n.eq_ignore_ascii_case(&m.backup_name))
                    && !maps.iter().any(|x| x.backup_name.eq_ignore_ascii_case(&m.backup_name))
            })
            .map(|m| m.backup_name.clone());
        let name = reused.unwrap_or_else(|| unique_name(&leaf_name(c), &taken));
        taken.insert(lower(&name));
        let p = c.to_string_lossy().to_string();
        maps.push(PathMapping { source_path: p.clone(), backup_name: name, restore_path: p, is_system_folder: false, is_public_folder: false });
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

fn resolve_restore_path(m: &PathMapping) -> PathBuf {
    if m.is_system_folder {
        if let Some(p) = paths::current_location_for(&m.backup_name) {
            return p;
        }
    }
    if m.is_public_folder {
        if let Some(p) = paths::current_public_for(&m.backup_name) {
            return p;
        }
    }
    PathBuf::from(paths::rebase_user_profile(&m.restore_path, &paths::user_profile().to_string_lossy()))
}

fn backup_subpath(root: &Path, name: &str) -> PathBuf {
    root.join(name.replace('/', "\\"))
}

fn filter_for(m: &PathMapping) -> Arc<Filter> {
    let f = Filter::standard();
    Arc::new(if m.is_public_folder { f.with_public_dirs() } else { f })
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
    if crate::util::overlaps(&c, &comparable(src)) {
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

fn read_backup(dir: &Path) -> Option<FoundBackup> {
    let has_mappings = dir.join(MAPPINGS_FILE).is_file();
    let manifest = read_manifest(dir);
    if manifest.is_none() && !has_mappings {
        return None;
    }
    let m = manifest.unwrap_or_default();
    let date = if m.date.is_empty() {
        // Anciennes sauvegardes sans manifeste : date de modification du fichier de mappings
        std::fs::metadata(dir.join(MAPPINGS_FILE)).ok().and_then(|x| x.modified().ok()).and_then(crate::util::format_local).unwrap_or_default()
    } else {
        m.date
    };
    let machine = if m.machine.is_empty() { dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default() } else { m.machine };
    Some(FoundBackup { path: dir.to_path_buf(), date, machine, user: m.user, incomplete: m.incomplete })
}

/// Exécute `f` sur chaque élément avec au plus 8 threads (les accès réseau se chevauchent au lieu de s'additionner).
fn par_map<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let out = std::sync::Mutex::new(Vec::with_capacity(items.len()));
    std::thread::scope(|s| {
        for _ in 0..items.len().min(8) {
            s.spawn(|| loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(item) = items.get(i) else { break };
                let r = f(item);
                out.lock().unwrap().push((i, r));
            });
        }
    });
    let mut v = out.into_inner().unwrap();
    v.sort_by_key(|(i, _)| *i);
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
    par_map(&dirs, |d| backups_in_dir(d)).into_iter().flatten().collect()
}

/// Ce poste d'abord (le nom du poste est conservé après remplacement), puis du plus récent au plus ancien.
pub fn sort_found(found: &mut Vec<FoundBackup>) {
    let me = machine_name().to_lowercase();
    found.sort_by(|a, b| {
        let (ma, mb) = (a.machine.to_lowercase() == me, b.machine.to_lowercase() == me);
        mb.cmp(&ma).then_with(|| b.date.cmp(&a.date))
    });
    found.dedup_by(|a, b| crate::util::norm_key(&a.path) == crate::util::norm_key(&b.path));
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
    let results = std::sync::Mutex::new(Vec::new());
    // Au plus 4 parcours simultanés : l'analyse ne doit pas saturer un petit poste
    let queue = std::sync::Mutex::new(sources.iter().enumerate().collect::<Vec<_>>());
    let (standard, profile, queue_ref, results_ref) = (&standard, &profile, &queue, &results);
    std::thread::scope(|s| {
        for _ in 0..4.min(sources.len().max(1)) {
            s.spawn(move || loop {
                let next = queue_ref.lock().unwrap().pop();
                let Some((i, (name, path, is_profile))) = next else { break };
                if shared.cancelled() {
                    break;
                }
                let available = path.exists();
                let (size, files) = if available { copy::measure(path, if *is_profile { profile } else { standard }, &shared.cancel) } else { (0, 0) };
                results_ref.lock().unwrap().push((i, SourceStat { name: name.clone(), path: path.clone(), size, files, available }));
            });
        }
    });
    let mut v = results.into_inner().unwrap();
    v.sort_by_key(|(i, _)| *i);
    v.into_iter().map(|(_, s)| s).collect()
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
}

pub struct RestoreRequest {
    pub source: PathBuf,
    pub options: Options,
    pub restore_profiles: bool,
}

#[derive(Default)]
pub struct Outcome {
    pub kind: &'static str,
    pub failed_sources: usize,
    pub total_sources: usize,
    pub warnings: usize,
    pub errors: usize,
    pub copied_files: u64,
    pub skipped_files: u64,
    /// Restauration : fichiers plus récents sur ce poste, conservés
    pub kept_newer: u64,
    pub copied_bytes: u64,
    pub mismatches: u64,
    pub cancelled: bool,
    pub elapsed: Duration,
    pub report: Option<PathBuf>,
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

struct Timings(Vec<(String, Duration)>);
impl Timings {
    fn measure<T>(&mut self, label: &str, f: impl FnOnce() -> T) -> T {
        let t = Instant::now();
        let r = f();
        self.0.push((label.to_string(), t.elapsed()));
        r
    }
    fn line(&self) -> String {
        self.0.iter().map(|(l, d)| format!("{l} {}", format_duration(*d))).collect::<Vec<_>>().join(" · ")
    }
}

fn run_options(settings: &Settings, plan: storage::Plan) -> RunOptions {
    RunOptions {
        plan,
        retries: settings.max_retry_attempts,
        retry_delay: Duration::from_secs(settings.retry_base_delay_seconds.max(1)),
        verify_content: settings.verify_content,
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
fn copy_with_estimate(tasks: Vec<Task>, opts: &RunOptions, shared: &Arc<Shared>, on_total: &(dyn Fn(u64) + Sync)) -> Vec<TaskResult> {
    shared.expected_bytes.store(0, std::sync::atomic::Ordering::Relaxed);
    let specs: Vec<(PathBuf, Arc<Filter>)> = tasks.iter().map(|t| (t.src.clone(), t.filter.clone())).collect();
    std::thread::scope(|s| {
        s.spawn(|| {
            let mut total = 0;
            for (src, filter) in &specs {
                if shared.cancelled() {
                    return;
                }
                total += copy::measure(src, filter, &shared.cancel).0;
            }
            if !shared.cancelled() {
                shared.expected_bytes.store(total.max(1), std::sync::atomic::Ordering::Relaxed);
                on_total(total);
            }
        });
        copy::run(tasks, Mode::Copy, opts, shared)
    })
}

// ───────────────────────── Sauvegarde ─────────────────────────

pub fn backup(req: &BackupRequest, settings: &Settings, shared: &Arc<Shared>, log: LogFn) -> Outcome {
    let start = Instant::now();
    let mut out = Outcome { kind: "SAUVEGARDE", ..Default::default() };
    let mut timings = Timings(Vec::new());
    shared.reset();

    if let Err(e) = validate_destination(&req.dest) {
        log(Level::Error, e.clone());
        out.errors = 1;
        out.summary = format!("Destination invalide : {e}");
        return out;
    }
    // Sauvegarde neuve : tout sera copié, on peut comparer le volume à l'espace libre.
    // Après une sauvegarde interrompue, une partie est déjà là : simple avertissement.
    let previous_manifest = read_manifest(&req.dest);
    let fresh = previous_manifest.is_none();
    let resumed = previous_manifest.as_ref().is_some_and(|m| m.incomplete);
    let previous: Vec<PathMapping> = match read_mappings(&req.dest) {
        Some(Ok(m)) => m,
        Some(Err(e)) => {
            log(Level::Warn, format!("{MAPPINGS_FILE} existant illisible ({e}) : noms des dossiers recalculés"));
            Vec::new()
        }
        None => Vec::new(),
    };
    if let Err(e) = std::fs::create_dir_all(crate::util::long_path(&req.dest)) {
        log(Level::Error, format!("Création de la destination impossible : {e}"));
        out.errors = 1;
        out.summary = format!("Destination inaccessible : {e}");
        return out;
    }

    // 1. Fermer les applications dont les profils sont copiés
    if req.options.close_apps && !req.profiles.is_empty() {
        let names: Vec<&str> = req.profiles.iter().map(|p| p.process).collect();
        let closed = timings.measure("Fermeture des applications", || profiles::close_processes(&names));
        if !closed.is_empty() {
            log(Level::Info, format!("Applications fermées : {}", closed.join(", ")));
        }
    }

    // 2. Sources : mappings + filtrage des sources vides
    let mut mappings = build_mappings(&req.folders, &req.custom, &previous);
    let mut notes: Vec<(Level, String)> = Vec::new();
    mappings.retain(|m| {
        let p = Path::new(&m.source_path);
        if !p.exists() {
            let msg = format!("Source introuvable, ignorée : {}", m.source_path);
            log(Level::Warn, msg.clone());
            notes.push((Level::Warn, msg));
            return false;
        }
        if crate::util::overlaps(&backup_subpath(&req.dest, &m.backup_name), p) {
            let msg = format!("{} ignoré : la destination est dans la source (copie infinie)", m.backup_name);
            log(Level::Error, msg.clone());
            notes.push((Level::Error, msg));
            return false;
        }
        let filt = filter_for(m);
        if !copy::has_content(p, &filt) {
            log(Level::Info, format!("Source vide ignorée : {}", m.backup_name));
            return false;
        }
        true
    });

    let mut tasks: Vec<Task> = mappings
        .iter()
        .map(|m| Task::new(m.backup_name.clone(), PathBuf::from(&m.source_path), backup_subpath(&req.dest, &m.backup_name), filter_for(m)))
        .collect();
    let folder_task_count = tasks.len();
    // Dossiers des sauvegardes précédentes non repris cette fois : leurs données restent dans la sauvegarde,
    // ils restent donc restaurables
    let kept: Vec<PathMapping> = previous
        .iter()
        .filter(|p| {
            let key = crate::util::norm_key(Path::new(&p.source_path));
            safe_backup_name(&p.backup_name)
                && !mappings.iter().any(|m| m.backup_name.eq_ignore_ascii_case(&p.backup_name) || crate::util::norm_key(Path::new(&m.source_path)) == key)
                && backup_subpath(&req.dest, &p.backup_name).is_dir()
        })
        .cloned()
        .collect();
    for k in &kept {
        log(Level::Info, format!("{} : copie d'une sauvegarde précédente conservée (restaurable)", k.backup_name));
    }
    let profiles_root = req.dest.join(PROFILES_DIR);
    let usable_profiles: Vec<&Profile> = req
        .profiles
        .iter()
        .filter(|p| {
            if p.available() {
                true
            } else {
                log(Level::Warn, format!("Profil {} non disponible, ignoré", p.display));
                false
            }
        })
        .collect();
    if !usable_profiles.is_empty() {
        shared.set_current("Versions des applications…");
        let warnings = timings.measure("Versions des applications", || appver::before_backup(&usable_profiles, &req.dest, log));
        for m in warnings {
            log(Level::Warn, m.clone());
            notes.push((Level::Warn, m));
        }
    }
    for p in &usable_profiles {
        if profiles::is_chromium(p.name) && profiles::has_only_encrypted_bookmarks(&p.path) {
            let m = format!("Favoris de {} : certains n'existent que chiffrés pour ce poste ; les exporter en HTML (gestionnaire de favoris) ou synchroniser le compte avant de changer de poste", p.display);
            log(Level::Warn, m.clone());
            notes.push((Level::Warn, m));
        }
        tasks.push(Task::new(format!("Profil {}", p.display), p.path.clone(), profiles_root.join(p.name), Arc::new(Filter::profile())));
    }
    // Journaux SQLite d'une sauvegarde précédente devenus périmés : supprimés de la sauvegarde
    for t in &tasks[folder_task_count..] {
        for j in copy::stale_journals(&t.src, &t.dst, &t.filter) {
            if let Err(e) = std::fs::remove_file(crate::util::long_path(&j)) {
                let m = format!("[{}] journal périmé non supprimé de la sauvegarde ({e}) : {}", t.label, j.display());
                log(Level::Warn, m.clone());
                notes.push((Level::Warn, m));
            }
        }
    }

    // 3. Plan matériel + copie
    let hw_paths: Vec<&Path> = tasks.iter().map(|t| t.src.as_path()).chain(std::iter::once(req.dest.as_path())).collect();
    let hw = storage::probe(&hw_paths);
    let plan = storage::make_plan(&hw, tasks.len(), settings.parallel_sources, settings.copy_threads);
    let plan_text = describe_plan(&hw, &plan);
    log(Level::Info, format!("Plan de copie : {plan_text}"));

    let verify_specs: Vec<(String, PathBuf, PathBuf, Arc<Filter>, bool)> =
        tasks.iter().map(|t| (t.label.clone(), t.src.clone(), t.dst.clone(), t.filter.clone(), t.keep_newer)).collect();
    let copy_start = Instant::now();
    let space_note: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
    let check_space = |total: u64| {
        if total == 0 {
            return;
        }
        let msg = match crate::util::free_space(&req.dest) {
            Some(free) if fresh && total > free => {
                format!("Espace insuffisant à destination : {} à copier, {} libres", format_size(total), format_size(free))
            }
            Some(free) if resumed && total > free => {
                log(
                    Level::Warn,
                    format!(
                        "Espace peut-être insuffisant : {} à sauvegarder, {} libres (une partie est déjà copiée par la sauvegarde interrompue)",
                        format_size(total),
                        format_size(free)
                    ),
                );
                return;
            }
            Some(free) => {
                log(Level::Info, format!("Volume à sauvegarder : {} ({} libres à destination)", format_size(total), format_size(free)));
                return;
            }
            None => {
                log(Level::Info, format!("Volume à sauvegarder : {}", format_size(total)));
                return;
            }
        };
        log(Level::Error, msg.clone());
        *space_note.lock().unwrap() = Some(msg);
    };
    let results = timings.measure("Copie", || {
        shared.set_current("Copie en cours…");
        copy_with_estimate(tasks, &run_options(settings, plan), shared, &check_space)
    });
    let copy_elapsed = copy_start.elapsed();
    if let Some(m) = space_note.into_inner().unwrap() {
        notes.push((Level::Error, m));
    }

    // 4. Fichiers de configuration Firefox / Thunderbird
    for p in usable_profiles.iter().filter(|p| p.is_mozilla()) {
        if let Some(parent) = p.path.parent() {
            let cfg = profiles_root.join("Config");
            let _ = std::fs::create_dir_all(&cfg);
            for f in MOZILLA_CONFIG_FILES {
                let s = parent.join(f);
                if s.is_file() {
                    if let Err(e) = std::fs::copy(&s, cfg.join(format!("{}_{}", p.name, f))) {
                        log(Level::Warn, format!("{f} de {} non sauvegardé : {e}", p.display));
                    }
                }
            }
        }
    }

    // 5. Exports
    let o = &req.options;
    timings.measure("Export", || {
        let say = |m: String| log(Level::Info, m);
        if o.wallpaper || o.icons || o.resolution {
            extras::backup_desktop_settings(&req.dest, o.wallpaper, o.icons, o.resolution, &say);
        }
        if o.network_drives {
            let d = extras::read_network_drives();
            match extras::save_network_drives(&req.dest, &d) {
                Ok(()) => log(Level::Info, format!("{} lecteur(s) réseau enregistré(s) (sans identifiants)", d.len())),
                Err(e) => log(Level::Warn, format!("Lecteurs réseau non enregistrés : {e}")),
            }
        }
        if o.printers {
            match extras::export_printers(&req.dest) {
                Ok(n) => log(Level::Info, format!("{n} imprimante(s) exportée(s)")),
                Err(e) => log(Level::Warn, format!("Export des imprimantes impossible : {e}")),
            }
            match printers::backup(&req.dest, &say) {
                Ok(0) => {}
                Ok(n) => log(Level::Info, format!("{n} imprimante(s) réseau prête(s) à être réinstallée(s)")),
                Err(e) => log(Level::Warn, format!("Imprimantes réseau non sauvegardées : {e}")),
            }
        }
        if o.wifi {
            extras::backup_wifi(&req.dest, &say);
        }
        if o.taskbar {
            extras::backup_taskbar(&req.dest, &say);
        }
        if o.programs {
            match extras::export_programs(&req.dest) {
                Ok(n) => log(Level::Info, format!("{n} programme(s) exporté(s)")),
                Err(e) => log(Level::Warn, format!("Export des programmes impossible : {e}")),
            }
        }
    });

    // 6. Mappings + manifeste (avant la vérification : ils font partie de la sauvegarde ; manifeste réécrit s'il y a des écarts)
    let all_mappings: Vec<PathMapping> = mappings.iter().chain(kept.iter()).cloned().collect();
    if let Err(e) = std::fs::write(req.dest.join(MAPPINGS_FILE), serde_json::to_string_pretty(&all_mappings).unwrap()) {
        log(Level::Error, format!("Écriture de {MAPPINGS_FILE} impossible : {e}"));
        out.errors += 1;
    }
    // Interrompue, avec des fichiers non copiés ou des écarts à la vérification : signalée comme incomplète
    let incomplete = shared.cancelled() || results.iter().any(|r| !r.ok());
    let mut manifest = Manifest {
        date: now_stamp(),
        machine: machine_name(),
        user: user_name(),
        folders: results
            .iter()
            .take(folder_task_count)
            .filter(|r| r.ok() || r.copied + r.skipped > 0)
            .map(|r| r.label.clone())
            .chain(kept.iter().map(|k| k.backup_name.clone()))
            .collect(),
        incomplete,
    };
    let write_manifest = |m: &Manifest| std::fs::write(req.dest.join(MANIFEST_FILE), serde_json::to_string_pretty(m).unwrap());
    if let Err(e) = write_manifest(&manifest) {
        log(Level::Error, format!("Écriture de {MANIFEST_FILE} impossible : {e}"));
        out.errors += 1;
    }

    // 7. Vérification
    let mut verify_results: Vec<TaskResult> = Vec::new();
    if req.options.verify && !shared.cancelled() {
        let vtasks: Vec<Task> = verify_specs
            .into_iter()
            .zip(results.iter())
            .filter(|(_, r)| !r.source_missing)
            .map(|((label, src, dst, filter, keep_newer), _)| Task { label, src, dst, filter, keep_newer })
            .collect();
        shared.reset();
        shared.set_current("Vérification…");
        log(Level::Info, "Vérification de la copie…".to_string());
        verify_results = timings.measure("Vérification", || copy::run(vtasks, Mode::Verify, &run_options(settings, plan), shared));
        // Écarts à la vérification : la sauvegarde est aussi marquée incomplète
        if !manifest.incomplete && verify_results.iter().any(|r| r.mismatch_count > 0) {
            manifest.incomplete = true;
            if let Err(e) = write_manifest(&manifest) {
                log(Level::Error, format!("Écriture de {MANIFEST_FILE} impossible : {e}"));
                out.errors += 1;
            }
        }
    }

    finish(&mut out, "SAUVEGARDE", &req.dest, &results, &verify_results, &notes, shared.cancelled());
    out.total_sources = results.len();
    let timing_line = format!("⏱ {} (copie des dossiers : {})", timings.line(), format_duration(copy_elapsed));
    log(Level::Info, timing_line.clone());
    out.elapsed = start.elapsed();
    out.report = write_report(&mut out, &req.dest, &results, &verify_results, &notes, &plan_text, &timing_line);
    out.summary = summary_text(&out);
    out
}

// ───────────────────────── Restauration ─────────────────────────

pub fn restore(req: &RestoreRequest, settings: &Settings, shared: &Arc<Shared>, log: LogFn) -> Outcome {
    restore_with(req, settings, shared, log, profiles::all_profiles())
}

/// Restauration avec une liste de profils connus fournie (permet de tester sans toucher aux vrais profils).
pub fn restore_with(req: &RestoreRequest, settings: &Settings, shared: &Arc<Shared>, log: LogFn, known_profiles: Vec<Profile>) -> Outcome {
    let start = Instant::now();
    let root = &req.source;
    let mut out = Outcome { kind: "RESTAURATION", ..Default::default() };
    let mut timings = Timings(Vec::new());
    let mut notes: Vec<(Level, String)> = Vec::new();
    shared.reset();

    if !root.is_dir() {
        out.errors = 1;
        out.summary = format!("Dossier de sauvegarde introuvable : {}", root.display());
        log(Level::Error, out.summary.clone());
        return out;
    }

    // Mappings
    let mappings: Vec<PathMapping> = match read_mappings(root) {
        Some(Ok(m)) => m,
        Some(Err(e)) => {
            let m = format!("{MAPPINGS_FILE} illisible ({e}) : mappings par défaut");
            log(Level::Warn, m.clone());
            notes.push((Level::Warn, m));
            build_mappings(&paths::default_system_folders(), &[], &[])
        }
        None => {
            let m = format!("{MAPPINGS_FILE} absent : mappings par défaut");
            log(Level::Warn, m.clone());
            notes.push((Level::Warn, m));
            build_mappings(&paths::default_system_folders(), &[], &[])
        }
    };

    // Contrôle du manifeste
    if let Some(man) = read_manifest(root) {
        if man.incomplete {
            let m = "Sauvegarde incomplète (interrompue ou avec des fichiers non copiés) : certains fichiers peuvent manquer".to_string();
            log(Level::Warn, m.clone());
            notes.push((Level::Warn, m));
        }
        {
            for f in man.folders.iter().filter(|f| safe_backup_name(f)) {
                let name = mappings.iter().find(|m| &m.backup_name == f).map(|m| m.backup_name.clone());
                let name = name.unwrap_or_else(|| f.clone());
                if !backup_subpath(root, &name).exists() && !name.starts_with("Profil ") {
                    let m = format!("Dossier « {f} » listé dans le manifeste mais absent de la sauvegarde");
                    log(Level::Error, m.clone());
                    notes.push((Level::Error, m));
                }
            }
        }
    }

    // Profils présents dans la sauvegarde
    let all = known_profiles;
    let profiles_root = root.join(PROFILES_DIR);
    let mut restore_profiles: Vec<Profile> = Vec::new();
    if req.restore_profiles && profiles_root.is_dir() {
        for p in all {
            if profiles_root.join(p.name).is_dir() {
                restore_profiles.push(p);
            }
        }
    }
    if req.options.close_apps && !restore_profiles.is_empty() {
        let names: Vec<&str> = restore_profiles.iter().map(|p| p.process).collect();
        timings.measure("Fermeture des applications", || profiles::close_processes(&names));
    }

    if !restore_profiles.is_empty() {
        shared.set_current("Versions des applications…");
        let apps: Vec<&Profile> = restore_profiles.iter().collect();
        let warnings = timings.measure("Versions des applications", || appver::before_restore(&apps, root, log));
        for m in warnings {
            log(Level::Warn, m.clone());
            notes.push((Level::Warn, m));
        }
    }

    let mut tasks: Vec<Task> = Vec::new();
    for m in &mappings {
        // Le contenu de la sauvegarde n'est pas digne de confiance (partage réseau accessible à d'autres)
        if !safe_backup_name(&m.backup_name) {
            let msg = format!("Nom de dossier invalide dans {MAPPINGS_FILE}, ignoré : {}", m.backup_name);
            log(Level::Error, msg.clone());
            notes.push((Level::Error, msg));
            continue;
        }
        let src = backup_subpath(root, &m.backup_name);
        if !src.exists() {
            let msg = format!("{} absent de la sauvegarde, ignoré", m.backup_name);
            log(Level::Warn, msg.clone());
            notes.push((Level::Warn, msg));
            continue;
        }
        let dst = resolve_restore_path(m);
        if let Err(e) = validate_restore_target(&dst, &src) {
            let msg = format!("{} non restauré : {e}", m.backup_name);
            log(Level::Error, msg.clone());
            notes.push((Level::Error, msg));
            continue;
        }
        // Un fichier modifié sur ce poste depuis la sauvegarde est conservé
        tasks.push(Task { keep_newer: true, ..Task::new(m.backup_name.clone(), src, dst, filter_for(m)) });
    }
    let mut foreign_key: Vec<Profile> = Vec::new();
    for p in &restore_profiles {
        // Chromium : « Local State » est fusionné à part (clé de chiffrement du poste conservée)
        let saved = profiles_root.join(p.name);
        let mut filter = Filter::profile();
        if profiles::is_chromium(p.name) {
            filter = filter.without_file("Local State");
            // Favoris chiffrés par un autre poste : illisibles ici, et prioritaires sur la version en clair
            if !profiles::same_crypt_key(&saved.join("Local State"), &p.path.join("Local State")) {
                for f in profiles::ENCRYPTED_BOOKMARKS {
                    filter = filter.without_file(f);
                }
                foreign_key.push(p.clone());
                if profiles::has_only_encrypted_bookmarks(&saved) {
                    let m = format!("Favoris de {} : certains sont chiffrés par l'ancien poste et ne peuvent pas être restaurés (importer un export HTML ou synchroniser le compte)", p.display);
                    log(Level::Warn, m.clone());
                    notes.push((Level::Warn, m));
                }
            }
        }
        let task = Task::new(format!("Profil {}", p.display), profiles_root.join(p.name), p.path.clone(), Arc::new(filter));
        // Journaux SQLite de ce poste qui ne correspondront plus aux bases restaurées : mis de côté (sinon rejoués
        // sur la base restaurée, ils la corrompraient)
        for j in copy::stale_journals(&task.src, &task.dst, &task.filter) {
            match crate::util::keep_aside(&j) {
                Ok(_) => log(Level::Info, format!("[{}] journal de ce poste mis de côté : {}", task.label, j.display())),
                Err(e) => {
                    let m = format!("[{}] journal {} non mis de côté ({e}) : base restaurée peut-être illisible", task.label, j.display());
                    log(Level::Warn, m.clone());
                    notes.push((Level::Warn, m));
                }
            }
        }
        tasks.push(task);
    }
    // Dossiers écrits par la restauration : un raccourci épinglé ne doit pas lancer un programme qu'elle y a déposé
    let restored_dirs: Vec<PathBuf> = tasks.iter().map(|t| t.dst.clone()).collect();

    let hw_paths: Vec<&Path> = tasks.iter().map(|t| t.dst.as_path()).chain(std::iter::once(root.as_path())).collect();
    let hw = storage::probe(&hw_paths);
    let plan = storage::make_plan(&hw, tasks.len(), settings.parallel_sources, settings.copy_threads);
    let plan_text = describe_plan(&hw, &plan);
    log(Level::Info, format!("Plan de copie : {plan_text}"));

    let specs: Vec<(String, PathBuf, PathBuf, Arc<Filter>, bool)> =
        tasks.iter().map(|t| (t.label.clone(), t.src.clone(), t.dst.clone(), t.filter.clone(), t.keep_newer)).collect();
    let copy_start = Instant::now();
    let results = timings.measure("Copie", || {
        shared.set_current("Restauration en cours…");
        copy_with_estimate(tasks, &run_options(settings, plan), shared, &|_| {})
    });
    let copy_elapsed = copy_start.elapsed();

    for p in &foreign_key {
        match profiles::adopt_clear_bookmarks(&profiles_root.join(p.name), &p.path) {
            Ok(0) => {}
            Ok(_) => log(Level::Info, format!("Favoris de {} : version en clair reprise, rechiffrée par le navigateur au prochain lancement", p.display)),
            Err(e) => {
                let m = format!("Favoris chiffrés de {} non remplacés : {e}", p.display);
                log(Level::Warn, m.clone());
                notes.push((Level::Warn, m));
            }
        }
    }

    // Chromium : fusion de « Local State » (profils, préférences) sans la clé de chiffrement de l'ancien poste
    for p in restore_profiles.iter().filter(|p| profiles::is_chromium(p.name)) {
        let saved = profiles_root.join(p.name).join("Local State");
        if saved.is_file() {
            match profiles::merge_local_state(&saved, &p.path.join("Local State")) {
                Ok(()) => log(Level::Info, format!("Local State de {} fusionné (clé de chiffrement du poste conservée)", p.display)),
                Err(e) => {
                    let m = format!("Local State de {} non restauré : {e}", p.display);
                    log(Level::Warn, m.clone());
                    notes.push((Level::Warn, m));
                }
            }
        }
    }

    // profiles.ini de Firefox / Thunderbird adapté à ce poste
    for p in restore_profiles.iter().filter(|p| p.is_mozilla()) {
        let Some(parent) = p.path.parent() else { continue };
        let saved = profiles_root.join("Config").join(format!("{}_profiles.ini", p.name));
        let content = match std::fs::read_to_string(&saved) {
            Ok(c) => Some(sanitize_or(c)),
            Err(_) => {
                let folders: Vec<String> = std::fs::read_dir(profiles_root.join(p.name))
                    .map(|rd| rd.flatten().filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().to_string()).collect())
                    .unwrap_or_default();
                let b = profiles::build_profiles_ini(&folders);
                if b.is_some() {
                    log(Level::Warn, format!("profiles.ini absent pour {}, reconstruit à partir des dossiers", p.display));
                }
                b
            }
        };
        if let Some(c) = content {
            let _ = std::fs::create_dir_all(parent);
            let ini = parent.join("profiles.ini");
            // Rien n'est supprimé : l'ancien profiles.ini et installs.ini de ce poste sont mis de côté
            let written = crate::util::copy_aside(&ini).map_err(|e| e.to_string()).and_then(|_| std::fs::write(&ini, c).map_err(|e| e.to_string()));
            match written {
                Ok(()) => {
                    let _ = std::fs::remove_file(parent.join("profiles.ini.lock")); // verrou, recréé par l'application
                    if let Err(e) = crate::util::keep_aside(&parent.join("installs.ini")) {
                        log(Level::Warn, format!("installs.ini de {} non mis de côté : {e}", p.display));
                    }
                    log(Level::Info, format!("profiles.ini restauré et adapté pour {} (ancien fichier mis de côté)", p.display));
                }
                Err(e) => log(Level::Warn, format!("profiles.ini non restauré pour {} : {e}", p.display)),
            }
        }
    }

    // Paramètres : bureau, lecteurs réseau
    let o = &req.options;
    timings.measure("Paramètres", || {
        let say = |m: String| log(Level::Info, m);
        // Avant le bureau : le redémarrage de l'explorateur remettrait les icônes en place
        if o.taskbar {
            let refused = extras::restore_taskbar(root, &restored_dirs, &say);
            if !refused.is_empty() {
                notes.push((Level::Warn, format!("Épinglé(s) de la sauvegarde refusé(s) : {}", refused.join(", "))));
            }
        }
        if o.wallpaper || o.icons || o.resolution {
            extras::restore_desktop_settings(root, o.wallpaper, o.icons, o.resolution, &say);
        }
        if o.wifi {
            let failed = extras::restore_wifi(root, &say);
            if !failed.is_empty() {
                notes.push((Level::Warn, format!("{} réseau(x) Wi-Fi non restauré(s)", failed.len())));
            }
        }
        if o.printers {
            let failed = printers::restore(root, &say);
            if !failed.is_empty() {
                notes.push((Level::Warn, format!("Imprimante(s) à réinstaller manuellement : {}", failed.join(", "))));
            }
        }
        if o.network_drives {
            let failed = extras::restore_network_drives(root, &say);
            if !failed.is_empty() {
                notes.push((Level::Warn, format!("{} lecteur(s) réseau à remapper manuellement", failed.len())));
            }
        }
    });

    let mut verify_results = Vec::new();
    if req.options.verify && !shared.cancelled() {
        let vtasks: Vec<Task> = specs
            .into_iter()
            .zip(results.iter())
            .filter(|(_, r)| !r.source_missing)
            .map(|((label, src, dst, filter, keep_newer), _)| Task { label, src, dst, filter, keep_newer })
            .collect();
        shared.reset();
        shared.set_current("Vérification…");
        log(Level::Info, "Vérification de la restauration…".to_string());
        verify_results = timings.measure("Vérification", || copy::run(vtasks, Mode::Verify, &run_options(settings, plan), shared));
    }

    finish(&mut out, "RESTAURATION", root, &results, &verify_results, &notes, shared.cancelled());
    out.total_sources = results.len();
    let timing_line = format!("⏱ {} (copie des dossiers : {})", timings.line(), format_duration(copy_elapsed));
    log(Level::Info, timing_line.clone());
    out.elapsed = start.elapsed();
    out.report = write_report(&mut out, root, &results, &verify_results, &notes, &plan_text, &timing_line);
    out.summary = summary_text(&out);
    out
}

fn sanitize_or(c: String) -> String {
    profiles::sanitize_profiles_ini(&c)
}

// ───────────────────────── Bilan & rapport ─────────────────────────

fn finish(out: &mut Outcome, _kind: &str, _root: &Path, results: &[TaskResult], verify: &[TaskResult], notes: &[(Level, String)], cancelled: bool) {
    out.cancelled = cancelled;
    for r in results {
        out.copied_files += r.copied;
        out.skipped_files += r.skipped;
        out.kept_newer += r.kept_newer;
        out.copied_bytes += r.bytes;
        if !r.ok() && !cancelled {
            out.failed_sources += 1;
        }
    }
    out.mismatches = verify.iter().map(|r| r.mismatch_count).sum();
    for (lvl, _) in notes {
        match lvl {
            Level::Warn => out.warnings += 1,
            Level::Error => out.errors += 1,
            Level::Info => {}
        }
    }
}

fn summary_text(o: &Outcome) -> String {
    let verb = if o.kind == "SAUVEGARDE" { "Sauvegarde" } else { "Restauration" };
    if o.cancelled {
        return format!("{verb} annulée");
    }
    let kept = if o.kept_newer > 0 { format!(", {} plus récent(s) sur ce poste conservé(s)", o.kept_newer) } else { String::new() };
    let base =
        format!("{} copié(s) ({}), {} déjà à jour{kept}, en {}", o.copied_files, format_size(o.copied_bytes), o.skipped_files, format_duration(o.elapsed));
    if o.complete() {
        format!("{verb} terminée : {base}")
    } else {
        format!("{verb} incomplète ({} dossier(s) en échec, {} écart(s) à la vérification) : {base}", o.failed_sources, o.mismatches)
    }
}

fn write_report(
    out: &mut Outcome,
    root: &Path,
    results: &[TaskResult],
    verify: &[TaskResult],
    notes: &[(Level, String)],
    plan_text: &str,
    timing_line: &str,
) -> Option<PathBuf> {
    let mut r = String::new();
    let rule = "=".repeat(70);
    let _ = writeln!(r, "{rule}\n  RAPPORT DE {} — WinBackup {}\n{rule}", out.kind, env!("CARGO_PKG_VERSION"));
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
    let _ = writeln!(r, "Écarts à la vérification: {}\n", out.mismatches);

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
        if t.errors.len() > 20 {
            let _ = writeln!(problems, "   … et {} autre(s) erreur(s)", t.errors.len() - 20);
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
    } else if out.mismatches == 0 {
        let _ = writeln!(r, "✅ Aucun écart : tous les fichiers sont présents et identiques.\n");
    } else {
        for v in verify.iter().filter(|v| v.mismatch_count > 0) {
            let _ = writeln!(r, "⚠️ {} : {} fichier(s) absent(s) ou différent(s)", v.label, v.mismatch_count);
            for f in v.mismatches.iter().take(10) {
                let _ = writeln!(r, "     {f}");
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
    let name = if out.kind == "SAUVEGARDE" { REPORT_FILE.to_string() } else { format!("restore_report_{}.txt", machine_name()) };
    // BOM UTF-8 : le Bloc-notes des anciens Windows 10 affiche ainsi correctement les accents
    let r = format!("\u{feff}{r}");
    let primary = root.join(&name);
    if std::fs::write(&primary, &r).is_ok() {
        return Some(primary);
    }
    let fallback = paths::local_app_data().join("WinBackup").join(&name);
    let _ = std::fs::create_dir_all(fallback.parent().unwrap());
    std::fs::write(&fallback, r).ok().map(|_| fallback)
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
        let names: Vec<_> = m.iter().map(|x| x.backup_name.as_str()).collect();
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
        assert_eq!(first.iter().map(|m| m.backup_name.as_str()).collect::<Vec<_>>(), ["Documents (2)", "Documents (3)"]);
        // Deuxième sauvegarde sans D:\Documents : F:\Documents garde son nom, D:\ en reprend un neuf s'il revient
        let second = build_mappings(&[], &[PathBuf::from(r"F:\Documents"), PathBuf::from(r"E:\Documents")], &first);
        assert_eq!(second.iter().map(|m| m.backup_name.as_str()).collect::<Vec<_>>(), ["Documents (3)", "Documents (4)"]);
        // Un dossier supplémentaire ne prend jamais le nom d'un dossier système
        assert_eq!(build_mappings(&[], &[PathBuf::from(r"D:\Desktop")], &[])[0].backup_name, "Desktop (2)");
    }

    #[test]
    fn mappings_json_is_camel_case() {
        let m = build_mappings(&[sf("Documents", r"C:\U\Documents", false)], &[], &[]);
        let j = serde_json::to_string(&m).unwrap();
        assert!(j.contains("\"backupName\"") && j.contains("\"isSystemFolder\":true"));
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
        let req = BackupRequest { dest: dest.clone(), folders: vec![], custom: custom.clone(), profiles: vec![], options: Options::none() };
        let noop = |_: Level, _: String| {};
        let o = backup(&req, &settings, &shared, &noop);
        assert!(o.complete(), "{}", o.summary);
        assert_eq!(o.copied_files, 12);
        assert!(dest.join(MAPPINGS_FILE).exists() && dest.join(MANIFEST_FILE).exists() && dest.join(REPORT_FILE).exists());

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
            let m = Manifest { date: date.into(), machine: machine.into(), user: "u".into(), folders: vec![], incomplete: false };
            std::fs::write(d.join(MANIFEST_FILE), serde_json::to_string(&m).unwrap()).unwrap();
        };
        mk("Sauv_2026-01-01/ANCIEN-PC", "2026-01-01 10:00:00", "ANCIEN-PC");
        mk("Sauv_2026-03-05/AUTRE-PC", "2026-03-05T09:30:00", "AUTRE-PC");
        mk("Sauv_2026-02-01", "2026-02-01 08:00:00", "DIRECT"); // sauvegarde directement dans le dossier daté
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
            [("Sauv_2026-05-01/AUTRE", "2026-05-01 10:00:00", "AUTRE".to_string()), ("Sauv_2026-02-01/MOI", "2026-02-01 10:00:00", me.clone())]
        {
            let d = base.join(rel);
            std::fs::create_dir_all(&d).unwrap();
            let m = Manifest { date: date.into(), machine, user: "u".into(), folders: vec![], incomplete: false };
            std::fs::write(d.join(MANIFEST_FILE), serde_json::to_string(&m).unwrap()).unwrap();
        }
        let s = Settings { default_network_path: base.display().to_string(), default_local_path: r"Z:\inexistant\Sauv".into(), ..Settings::default() };
        let f = find_backups(&s);
        assert_eq!(f.len(), 2);
        assert_eq!(f[0].machine, me, "la sauvegarde de ce poste passe avant une plus récente d'un autre poste");
        let _ = std::fs::remove_dir_all(&base);
    }
}
