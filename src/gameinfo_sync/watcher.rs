//! Ядро и фасад фонового наблюдения за `gameinfo.gi` (единый поток в `app_cache`).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::game_booster::WinEvent;
use crate::settings::{GameInfoConfig, Settings};

use super::SyncReport;

// ============================================================ состояние наблюдателя (интегрировано в единый PresetWatcher)

struct WatcherState {
    steam_path: String,
    game_path: String,
    gameinfo: GameInfoConfig,
    game_running: bool,
    revision: u64,
    shutdown: bool,
    custom_presets_dir: Option<PathBuf>,
    custom_backups_dir: Option<PathBuf>,
    custom_state_path: Option<PathBuf>,
}

/// Активная конфигурация проверки `gameinfo.gi`, передаваемая объединённому вотчеру `PresetWatcher`.
#[derive(Clone, Debug)]
pub(crate) struct GiWatchActiveConfig {
    pub steam_path: String,
    pub game_path: String,
    pub gameinfo: GameInfoConfig,
    pub revision: u64,
    pub presets_dir: PathBuf,
    pub backups_dir: PathBuf,
    pub state_path: PathBuf,
}

/// Потокобезопасное ядро синхронизации `gameinfo.gi`, разделяемое между `LauncherApp`
/// и единым фоновым наблюдателем `shaurmeaw-watch`.
pub(crate) struct GameInfoSyncCore {
    shared: Mutex<WatcherState>,
    notify: Mutex<Option<Result<SyncReport, String>>>,
    wake: Option<Arc<WinEvent>>,
    game_running_shared: Arc<AtomicBool>,
}

impl GameInfoSyncCore {
    pub(crate) fn new(
        initial: &Settings,
        wake: Option<Arc<WinEvent>>,
        game_running_shared: Arc<AtomicBool>,
    ) -> Self {
        Self {
            shared: Mutex::new(WatcherState {
                steam_path: initial.steam_path.clone(),
                game_path: initial.game_path.clone(),
                gameinfo: initial.gameinfo.clone(),
                game_running: game_running_shared.load(Ordering::Acquire),
                revision: 1,
                shutdown: false,
                custom_presets_dir: None,
                custom_backups_dir: None,
                custom_state_path: None,
            }),
            notify: Mutex::new(None),
            wake,
            game_running_shared,
        }
    }

    #[cfg(test)]
    pub(crate) fn new_with_test_dirs(
        initial: &Settings,
        wake: Option<Arc<WinEvent>>,
        game_running_shared: Arc<AtomicBool>,
        presets_dir: PathBuf,
        backups_dir: PathBuf,
        state_path: PathBuf,
    ) -> Self {
        Self {
            shared: Mutex::new(WatcherState {
                steam_path: initial.steam_path.clone(),
                game_path: initial.game_path.clone(),
                gameinfo: initial.gameinfo.clone(),
                game_running: game_running_shared.load(Ordering::Acquire),
                revision: 1,
                shutdown: false,
                custom_presets_dir: Some(presets_dir),
                custom_backups_dir: Some(backups_dir),
                custom_state_path: Some(state_path),
            }),
            notify: Mutex::new(None),
            wake,
            game_running_shared,
        }
    }

    pub(crate) fn wake_handle(&self) -> Option<Arc<WinEvent>> {
        self.wake.as_ref().map(Arc::clone)
    }

    pub(crate) fn request_shutdown(&self) {
        if let Ok(mut guard) = self.shared.lock() {
            guard.shutdown = true;
        }
        if let Some(ref w) = self.wake {
            w.signal();
        }
    }

    pub(crate) fn is_shutdown(&self) -> bool {
        self.shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .shutdown
    }

    /// Возвращает `Ok(Some(cfg))`, если вотчер включён и игра не запущена;
    /// `Ok(None)`, если наблюдение на паузе; `Err(())`, если запрошен shutdown.
    pub(crate) fn poll_state(&self) -> Result<Option<GiWatchActiveConfig>, ()> {
        let guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        if guard.shutdown {
            return Err(());
        }
        if !guard.gameinfo.enabled
            || !guard.gameinfo.auto_watch_updates
            || guard.game_running
            || self.game_running_shared.load(Ordering::Acquire)
        {
            return Ok(None);
        }
        Ok(Some(GiWatchActiveConfig {
            steam_path: guard.steam_path.clone(),
            game_path: guard.game_path.clone(),
            gameinfo: guard.gameinfo.clone(),
            revision: guard.revision,
            presets_dir: guard
                .custom_presets_dir
                .clone()
                .unwrap_or_else(Settings::gameinfo_presets_dir),
            backups_dir: guard
                .custom_backups_dir
                .clone()
                .unwrap_or_else(Settings::gameinfo_backups_dir),
            state_path: guard
                .custom_state_path
                .clone()
                .unwrap_or_else(Settings::gameinfo_state_path),
        }))
    }

    pub(crate) fn push_notification(&self, res: Result<SyncReport, String>) {
        *self.notify.lock().unwrap_or_else(|e| e.into_inner()) = Some(res);
    }
}

/// Управляющий фасад наблюдения за `game\citadel\gameinfo.gi` и `appmanifest_1422450.acf`,
/// работающий в едином фоновом потоке `shaurmeaw-watch` без лишних потоков и дублирующих хэндлов.
pub struct GameInfoWatcher {
    core: Arc<GameInfoSyncCore>,
}

impl GameInfoWatcher {
    pub fn new(initial: &Settings, game_running_shared: Arc<AtomicBool>) -> Self {
        let wake = WinEvent::new().map(Arc::new);
        let core = Arc::new(GameInfoSyncCore::new(initial, wake, game_running_shared));
        Self { core }
    }

    #[cfg(test)]
    pub(crate) fn new_with_core(core: Arc<GameInfoSyncCore>) -> Self {
        Self { core }
    }

    pub(crate) fn core_handle(&self) -> Arc<GameInfoSyncCore> {
        Arc::clone(&self.core)
    }

    pub fn wake_handle(&self) -> Option<Arc<WinEvent>> {
        self.core.wake.as_ref().map(Arc::clone)
    }

    pub fn sync_config(&self, settings: &Settings, game_running: bool) {
        if let Ok(mut guard) = self.core.shared.lock() {
            guard.steam_path.clone_from(&settings.steam_path);
            guard.game_path.clone_from(&settings.game_path);
            guard.gameinfo = settings.gameinfo.clone();
            guard.game_running = game_running;
            guard.revision = guard.revision.wrapping_add(1);
        }
        if let Some(ref w) = self.core.wake {
            w.signal();
        }
    }

    pub fn take_notification(&self) -> Option<Result<SyncReport, String>> {
        self.core.notify.lock().ok().and_then(|mut g| g.take())
    }

    pub fn shutdown(&mut self) {
        self.core.request_shutdown();
    }
}

impl Drop for GameInfoWatcher {
    fn drop(&mut self) {
        self.shutdown();
    }
}
