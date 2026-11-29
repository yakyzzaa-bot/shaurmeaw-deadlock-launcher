//! Модель кэша состояния лаунчера в памяти (`AppCache` и `SharedAppCache`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant, SystemTime};

use crate::autoexec_presets::{self, AutoexecPresetEntry};
use crate::game_booster::WindowsTweaksStatus;
use crate::gameinfo_presets::{self, BackupEntry, PresetEntry};
use crate::gameinfo_sync::{self, GameInfoState, SyncStatus};
use crate::settings::Settings;
use crate::steam;
use crate::tools::{self, AddonModEntry, CacheStats};
use crate::video_presets::{self, VideoPresetEntry};

const SELF_WRITE_GRACE_MS: u64 = 650;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresetKind {
    GameInfo,
    Autoexec,
    Video,
}

/// Полный снимок файлового/системного состояния лаунчера в памяти (без чтения диска в UI).
#[derive(Clone, Debug)]
pub struct AppCache {
    pub gi_presets: Vec<PresetEntry>,
    pub gi_backups: Vec<BackupEntry>,
    pub gi_texts: HashMap<String, String>,

    pub ae_presets: Vec<AutoexecPresetEntry>,
    pub ae_texts: HashMap<String, String>,

    pub vid_presets: Vec<VideoPresetEntry>,
    pub vid_texts: HashMap<String, String>,

    pub profiles: Vec<String>,

    pub addon_mods: Vec<AddonModEntry>,
    pub addon_hashes: HashMap<PathBuf, String>,
    pub dmm_conflicts: usize,

    pub vid_active_uid: Option<String>,
    pub vid_accounts_count: usize,
    pub vid_targets: Vec<PathBuf>,

    pub gi_status: SyncStatus,
    pub has_vanilla_bak: bool,
    pub has_autoexec_bak: bool,

    pub paths_steam_ok: bool,
    pub paths_game_ok: bool,
    pub is_portable: bool,
    pub cached_app_dir: PathBuf,
    pub cached_settings_file: PathBuf,

    pub autostart_sync: bool,
    pub has_shortcut: bool,
    pub console_log_bytes: u64,

    pub win_tweaks: Option<WindowsTweaksStatus>,
    pub cache_stats: Option<CacheStats>,

    pub hydrated: bool,
    gi_mtimes: HashMap<String, (u64, Option<SystemTime>)>,
    ae_mtimes: HashMap<String, (u64, Option<SystemTime>)>,
    vid_mtimes: HashMap<String, (u64, Option<SystemTime>)>,
    last_self_writes: HashMap<PathBuf, Instant>,
}

impl Default for AppCache {
    fn default() -> Self {
        Self {
            gi_presets: Vec::new(),
            gi_backups: Vec::new(),
            gi_texts: HashMap::new(),
            ae_presets: Vec::new(),
            ae_texts: HashMap::new(),
            vid_presets: Vec::new(),
            vid_texts: HashMap::new(),
            profiles: Vec::new(),
            addon_mods: Vec::new(),
            addon_hashes: HashMap::new(),
            dmm_conflicts: 0,
            vid_active_uid: None,
            vid_accounts_count: 0,
            vid_targets: Vec::new(),
            gi_status: SyncStatus::GameNotFound,
            has_vanilla_bak: false,
            has_autoexec_bak: false,
            paths_steam_ok: false,
            paths_game_ok: false,
            is_portable: false,
            cached_app_dir: Settings::app_dir(),
            cached_settings_file: Settings::file_path(),
            autostart_sync: false,
            has_shortcut: false,
            console_log_bytes: 0,
            win_tweaks: None,
            cache_stats: None,
            hydrated: false,
            gi_mtimes: HashMap::new(),
            ae_mtimes: HashMap::new(),
            vid_mtimes: HashMap::new(),
            last_self_writes: HashMap::new(),
        }
    }
}

/// Потокобезопасная обёртка над `AppCache` с O(1) проверкой ревизии в UI-цикле.
#[derive(Clone)]
pub struct SharedAppCache {
    inner: Arc<RwLock<AppCache>>,
    rev: Arc<AtomicU64>,
}

impl SharedAppCache {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(RwLock::new(AppCache::default())),
            rev: Arc::new(AtomicU64::new(0)),
        }
    }
}

impl Default for SharedAppCache {
    fn default() -> Self {
        Self::new()
    }
}

impl SharedAppCache {

    pub fn revision(&self) -> u64 {
        self.rev.load(Ordering::Acquire)
    }

    pub fn bump_revision(&self) {
        self.rev.fetch_add(1, Ordering::Release);
    }

    pub fn read(&self) -> std::sync::RwLockReadGuard<'_, AppCache> {
        self.inner.read().unwrap_or_else(|e| e.into_inner())
    }

    pub fn write(&self) -> std::sync::RwLockWriteGuard<'_, AppCache> {
        self.inner.write().unwrap_or_else(|e| e.into_inner())
    }

    pub fn mark_self_write(&self, path: PathBuf) {
        let now = Instant::now();
        let mut w = self.write();
        w.last_self_writes
            .retain(|_, t| now.duration_since(*t) < Duration::from_secs(3));
        w.last_self_writes.insert(path, now);
    }

    fn is_recent_self_write(&self, path: &Path) -> bool {
        let now = Instant::now();
        let r = self.read();
        r.last_self_writes
            .get(path)
            .is_some_and(|t| now.duration_since(*t) < Duration::from_millis(SELF_WRITE_GRACE_MS))
    }

    /// Перезагружает домен `gameinfo.gi` (пресеты, бэкапы, статус печати) без удержания блокировки во время I/O.
    pub fn reload_gameinfo_domain(
        &self,
        steam_path: &Path,
        game_path: &Path,
        invalidate_names: Option<&[String]>,
    ) {
        self.reload_gameinfo_domain_in(
            &Settings::gameinfo_presets_dir(),
            &Settings::gameinfo_backups_dir(),
            steam_path,
            game_path,
            invalidate_names,
            false,
        );
    }

    pub fn reload_gameinfo_domain_in(
        &self,
        presets_dir: &Path,
        backups_dir: &Path,
        steam_path: &Path,
        game_path: &Path,
        invalidate_names: Option<&[String]>,
        from_watcher: bool,
    ) {
        let presets = gameinfo_presets::list_presets_in(presets_dir);
        let backups = gameinfo_presets::list_backups_in(backups_dir);
        let state = GameInfoState::load();
        let gi_status = gameinfo_sync::inspect_status(steam_path, game_path, &state);
        let has_vanilla_bak = gameinfo_sync::vanilla_backup_path(game_path).exists();

        let new_mtimes: Vec<(String, (u64, Option<SystemTime>), bool)> = presets
            .iter()
            .map(|p| {
                let mtime = std::fs::metadata(&p.path).and_then(|m| m.modified()).ok();
                let self_write = from_watcher && self.is_recent_self_write(&p.path);
                (p.name.clone(), (p.size_bytes, mtime), self_write)
            })
            .collect();

        let existing_names: HashSet<&str> = presets.iter().map(|p| p.name.as_str()).collect();
        let mut w = self.write();
        w.gi_texts.retain(|k, _| existing_names.contains(k.as_str()));
        if from_watcher {
            for (name, stamp, self_write) in &new_mtimes {
                if !self_write && w.gi_mtimes.get(name) != Some(stamp) {
                    w.gi_texts.remove(name);
                }
            }
        }
        w.gi_mtimes.clear();
        for (name, stamp, _) in new_mtimes {
            w.gi_mtimes.insert(name, stamp);
        }
        w.gi_presets = presets;
        w.gi_backups = backups;
        w.gi_status = gi_status;
        w.has_vanilla_bak = has_vanilla_bak;
        if let Some(names) = invalidate_names {
            if names.is_empty() {
                w.gi_texts.clear();
            } else {
                for n in names {
                    w.gi_texts.remove(n);
                }
            }
        }
        drop(w);
        self.bump_revision();
    }

    pub fn reload_autoexec_domain(&self, game_path: &Path, invalidate_names: Option<&[String]>) {
        self.reload_autoexec_domain_in(
            &Settings::autoexec_presets_dir(),
            game_path,
            invalidate_names,
            false,
        );
    }

    pub fn reload_autoexec_domain_in(
        &self,
        presets_dir: &Path,
        game_path: &Path,
        invalidate_names: Option<&[String]>,
        from_watcher: bool,
    ) {
        let presets = autoexec_presets::list_presets_in(presets_dir);
        let has_bak = tools::has_autoexec_backup(game_path);

        let new_mtimes: Vec<(String, (u64, Option<SystemTime>), bool)> = presets
            .iter()
            .map(|p| {
                let mtime = std::fs::metadata(&p.path).and_then(|m| m.modified()).ok();
                let self_write = from_watcher && self.is_recent_self_write(&p.path);
                (p.name.clone(), (p.size_bytes, mtime), self_write)
            })
            .collect();

        let existing_names: HashSet<&str> = presets.iter().map(|p| p.name.as_str()).collect();
        let mut w = self.write();
        w.ae_texts.retain(|k, _| existing_names.contains(k.as_str()));
        if from_watcher {
            for (name, stamp, self_write) in &new_mtimes {
                if !self_write && w.ae_mtimes.get(name) != Some(stamp) {
                    w.ae_texts.remove(name);
                }
            }
        }
        w.ae_mtimes.clear();
        for (name, stamp, _) in new_mtimes {
            w.ae_mtimes.insert(name, stamp);
        }
        w.ae_presets = presets;
        w.has_autoexec_bak = has_bak;
        if let Some(names) = invalidate_names {
            if names.is_empty() {
                w.ae_texts.clear();
            } else {
                for n in names {
                    w.ae_texts.remove(n);
                }
            }
        }
        drop(w);
        self.bump_revision();
    }

    pub fn reload_video_domain(
        &self,
        steam_path: &Path,
        game_path: &Path,
        apply_all: bool,
        invalidate_names: Option<&[String]>,
    ) {
        self.reload_video_domain_in(
            &Settings::video_presets_dir(),
            steam_path,
            game_path,
            apply_all,
            invalidate_names,
            false,
        );
    }

    pub fn reload_video_domain_in(
        &self,
        presets_dir: &Path,
        steam_path: &Path,
        game_path: &Path,
        apply_all: bool,
        invalidate_names: Option<&[String]>,
        from_watcher: bool,
    ) {
        let presets = video_presets::list_presets_in(presets_dir);
        let active_uid = video_presets::active_steam_user_id();
        let accounts_count = video_presets::steam_userdata_video_paths(steam_path).len();
        let targets = video_presets::resolve_target_paths(
            steam_path,
            game_path,
            active_uid.as_deref(),
            apply_all,
        );

        let new_mtimes: Vec<(String, (u64, Option<SystemTime>), bool)> = presets
            .iter()
            .map(|p| {
                let mtime = std::fs::metadata(&p.path).and_then(|m| m.modified()).ok();
                let self_write = from_watcher && self.is_recent_self_write(&p.path);
                (p.name.clone(), (p.size_bytes, mtime), self_write)
            })
            .collect();

        let existing_names: HashSet<&str> = presets.iter().map(|p| p.name.as_str()).collect();
        let mut w = self.write();
        w.vid_texts.retain(|k, _| existing_names.contains(k.as_str()));
        if from_watcher {
            for (name, stamp, self_write) in &new_mtimes {
                if !self_write && w.vid_mtimes.get(name) != Some(stamp) {
                    w.vid_texts.remove(name);
                }
            }
        }
        w.vid_mtimes.clear();
        for (name, stamp, _) in new_mtimes {
            w.vid_mtimes.insert(name, stamp);
        }
        w.vid_presets = presets;
        w.vid_active_uid = active_uid;
        w.vid_accounts_count = accounts_count;
        w.vid_targets = targets;
        if let Some(names) = invalidate_names {
            if names.is_empty() {
                w.vid_texts.clear();
            } else {
                for n in names {
                    w.vid_texts.remove(n);
                }
            }
        }
        drop(w);
        self.bump_revision();
    }

    pub fn reload_profiles_domain(&self) {
        let profiles = tools::list_profiles();
        let mut w = self.write();
        w.profiles = profiles;
        drop(w);
        self.bump_revision();
    }

    pub fn reload_addons_domain(&self, game_path: &Path) {
        let mods = tools::list_addon_mods(game_path);
        let conflicts = tools::read_dmm_conflicts_count(game_path);
        let paths: HashSet<PathBuf> = mods.iter().map(|m| m.path.clone()).collect();
        let mut w = self.write();
        w.addon_mods = mods;
        w.dmm_conflicts = conflicts;
        w.addon_hashes.retain(|p, _| paths.contains(p));
        drop(w);
        self.bump_revision();
    }

    pub fn reload_paths_domain(&self, steam_path: &Path, game_path: &Path) {
        let steam_ok = steam_path.join("steam.exe").exists();
        let game_ok = steam::is_valid_game_dir(game_path);
        let is_portable = Settings::is_portable_mode();
        let app_dir = Settings::app_dir();
        let settings_file = Settings::file_path();
        let mut w = self.write();
        w.paths_steam_ok = steam_ok;
        w.paths_game_ok = game_ok;
        w.is_portable = is_portable;
        w.cached_app_dir = app_dir;
        w.cached_settings_file = settings_file;
        drop(w);
        self.bump_revision();
    }
}
