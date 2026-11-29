//! Асинхронный двухканальный диспетчер дисковых и сетевых задач (`IoWorker`).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender};
use eframe::egui;

use crate::game_booster;
use crate::gameinfo_sync;
use crate::launcher;
use crate::settings::Settings;
use crate::steam;
use crate::tools;
use crate::video_presets;

use super::disk_handlers::handle_disk_cmd;
use super::heavy_handlers::handle_heavy_cmd;
use super::{PresetKind, PresetWatcher, SharedAppCache};

// ============================================================ Двухканальный асинхронный IoWorker

pub enum DiskCmd {
    StartupHydrate {
        initial: Box<Settings>,
    },
    SaveSettings {
        settings: Box<Settings>,
    },
    ReadPresetText {
        kind: PresetKind,
        name: String,
    },
    SavePresetText {
        kind: PresetKind,
        name: String,
        content: String,
        source_url: Option<String>,
        and_apply: bool,
        settings: Option<Box<Settings>>,
    },
    ApplyGiPreset {
        settings: Box<Settings>,
        name: String,
    },
    DeleteGiPreset {
        name: String,
        steam_path: PathBuf,
        game_path: PathBuf,
    },
    RenameGiPreset {
        old_name: String,
        new_name: String,
        steam_path: PathBuf,
        game_path: PathBuf,
    },
    CreateGiFromCurrent {
        game_path: PathBuf,
        steam_path: PathBuf,
        name: String,
    },
    ImportGiFile {
        src: PathBuf,
        steam_path: PathBuf,
        game_path: PathBuf,
    },
    RestoreGiBackup {
        backup_path: PathBuf,
        game_path: PathBuf,
        steam_path: PathBuf,
    },
    RestoreGiVanilla {
        game_path: PathBuf,
        steam_path: PathBuf,
    },
    CheckGiPatch {
        settings: Box<Settings>,
        explicit: bool,
    },
    RefreshGiState {
        steam_path: PathBuf,
        game_path: PathBuf,
    },
    ApplyAePreset {
        settings: Box<Settings>,
        name: String,
    },
    DeleteAePreset {
        name: String,
        game_path: PathBuf,
    },
    CreateAeFromCurrent {
        game_path: PathBuf,
        name: String,
    },
    ImportAeFile {
        src: PathBuf,
        game_path: PathBuf,
    },
    WriteAutoexec {
        settings: Box<Settings>,
    },
    RestoreAutoexecBak {
        game_path: PathBuf,
    },
    ApplyVidPreset {
        settings: Box<Settings>,
        name: String,
    },
    DeleteVidPreset {
        name: String,
        steam_path: PathBuf,
        game_path: PathBuf,
        apply_all: bool,
    },
    CreateVidFromCurrent {
        steam_path: PathBuf,
        game_path: PathBuf,
        name: String,
        apply_all: bool,
    },
    ImportVidFile {
        src: PathBuf,
        steam_path: PathBuf,
        game_path: PathBuf,
        apply_all: bool,
    },
    ResetVidAutogen {
        settings: Box<Settings>,
    },
    RefreshVidTargets {
        steam_path: PathBuf,
        game_path: PathBuf,
        apply_all: bool,
    },
    SaveProfile {
        name: String,
        settings: Box<Settings>,
    },
    LoadProfile {
        name: String,
        current: Box<Settings>,
    },
    DeleteProfile {
        name: String,
    },
    ExportSettings {
        path: PathBuf,
        settings: Box<Settings>,
    },
    ImportSettings {
        path: PathBuf,
        current: Box<Settings>,
    },
    RefreshAddons {
        game_path: PathBuf,
    },
    ToggleAddonMod {
        path: PathBuf,
        game_path: PathBuf,
    },
    InstallDroppedFiles {
        paths: Vec<PathBuf>,
        game_path: PathBuf,
    },
    AutoDetectPaths {
        settings: Box<Settings>,
        force: bool,
    },
    RefreshPathsState {
        steam_path: PathBuf,
        game_path: PathBuf,
        apply_all: bool,
    },
    InspectWindowsTweaks {
        game_path: PathBuf,
    },
    SetWindowsGameMode {
        enable: bool,
        game_path: PathBuf,
    },
    SetDisableGameDvr {
        disable: bool,
        game_path: PathBuf,
    },
    SetDeadlockHighPerfGpu {
        enable: bool,
        game_path: PathBuf,
    },
    SetDeadlockDisableFso {
        disable: bool,
        game_path: PathBuf,
    },
    ApplyAllWindowsTweaks {
        game_path: PathBuf,
    },
    RevertAllWindowsTweaks {
        game_path: PathBuf,
    },
    SetMouseAccel {
        enabled: bool,
    },
    SetAutostart {
        enable: bool,
    },
    ToggleDesktopShortcut {
        create: bool,
    },
    TogglePortableMode {
        enable: bool,
        settings: Box<Settings>,
    },
    OpenDir {
        path: PathBuf,
        ensure_exists: bool,
    },
    PlayLaunch {
        settings: Box<Settings>,
        game_running: bool,
        sandbox: bool,
    },
    Shutdown,
}

pub enum HeavyCmd {
    ScanCache {
        steam_path: PathBuf,
        game_path: PathBuf,
    },
    ClearShaderCache {
        steam_path: PathBuf,
        game_path: PathBuf,
    },
    ClearCrashDumps {
        steam_path: PathBuf,
        game_path: PathBuf,
    },
    ManualOptimize {
        steam_path: PathBuf,
        game_path: PathBuf,
        game_running: bool,
        before_ram: u64,
    },
    ImportGiUrl {
        url: String,
        name: String,
        steam_path: PathBuf,
        game_path: PathBuf,
    },
    RefreshGiUrl {
        name: String,
        steam_path: PathBuf,
        game_path: PathBuf,
    },
    RefreshSteamDb {
        game_path: PathBuf,
        steam_path: PathBuf,
    },
    HashAddonsParallel {
        game_path: PathBuf,
    },
    ScanPcJunk {
        steam_path: PathBuf,
        game_path: PathBuf,
        game_running: bool,
    },
    OneClickPcOptimize {
        steam_path: PathBuf,
        game_path: PathBuf,
        game_running: bool,
    },
    RelaunchWithCondebug {
        settings: Box<Settings>,
    },
    InstallCondebugToSteam {
        settings: Box<Settings>,
    },
    ResetAllToValve {
        settings: Box<Settings>,
    },
    Shutdown,
}

pub struct StartupHydratedPayload {
    pub settings: Box<Settings>,
    pub selected_gi_preset: String,
    pub gi_text: String,
    pub selected_ae_preset: String,
    pub ae_text: String,
    pub selected_vid_preset: String,
    pub vid_text: String,
    pub status_ok: bool,
    pub status_msg: String,
    pub patch_banner: Option<String>,
}

pub enum IoEvent {
    StartupHydrated(Box<StartupHydratedPayload>),
    SettingsSaved(Result<Box<Settings>, String>),
    PresetTextLoaded {
        kind: PresetKind,
        name: String,
        result: Result<String, String>,
    },
    PresetSaved {
        kind: PresetKind,
        name: String,
        and_apply: bool,
        result: Result<(), String>,
    },
    PresetCreatedOrImported {
        kind: PresetKind,
        select_name: Result<String, String>,
        status_msg: String,
    },
    GiPresetApplied {
        name: String,
        result: Result<String, String>,
    },
    GiPresetDeleted {
        deleted: String,
        result: Result<(), String>,
    },
    GiPresetRenamed {
        old_name: String,
        result: Result<String, String>,
    },
    GiPatchChecked {
        explicit: bool,
        report: Result<Option<gameinfo_sync::SyncReport>, String>,
    },
    AePresetApplied {
        name: String,
        result: Result<PathBuf, String>,
    },
    VidPresetApplied {
        name: String,
        result: Result<String, String>,
    },
    ProfileLoaded {
        result: Result<Box<Settings>, String>,
        status_msg: String,
    },
    ResetToValveCompleted {
        ok: bool,
        msg: String,
        gi_ok: bool,
        ae_ok: bool,
        vid_ok: bool,
    },
    PathsDetected {
        settings: Box<Settings>,
        status_ok: bool,
        status_msg: String,
    },
    PortableToggled {
        enable: bool,
        result: Result<PathBuf, String>,
    },
    PlayCompleted {
        result: Result<String, String>,
        console_log_bytes: u64,
        updated_settings: Box<Settings>,
    },
    StatusOnly {
        ok: bool,
        msg: String,
    },
    CacheScanned,
    HeavyFinished {
        ok: bool,
        msg: String,
        select_gi: Option<String>,
        gi_text: Option<String>,
        clear_url_inputs: bool,
        refresh_valve_editor: bool,
    },
    ManualOptimized {
        before_ram: u64,
        console_log_bytes: u64,
        parts: Vec<String>,
    },
    AddonsHashed {
        ok: bool,
        msg: String,
    },
    MouseAccelUpdated {
        enabled: bool,
        ok: bool,
    },
    PcJunkScanned {
        bytes: u64,
    },
    PcOptimized {
        summary: String,
        remaining_junk_bytes: u64,
    },
}

/// Двухканальный фоновый диспетчер дисковых и сетевых операций на `crossbeam-channel`.
pub struct IoWorker {
    disk_tx: Sender<DiskCmd>,
    heavy_tx: Sender<HeavyCmd>,
    event_rx: Receiver<IoEvent>,
    disk_thread: Option<JoinHandle<()>>,
    heavy_thread: Option<JoinHandle<()>>,
}

#[derive(Clone)]
pub(super) struct UiNotifier {
    ctx: egui::Context,
    window_minimized: Arc<AtomicBool>,
}

impl UiNotifier {
    pub(super) fn request_repaint(&self) {
        if !self.window_minimized.load(Ordering::Relaxed) {
            self.ctx.request_repaint();
        }
    }
}

/// Дедуплицирует подряд идущие команды `DiskCmd::SaveSettings`, оставляя самую свежую версию
/// и сохраняя следующую отличающуюся команду в `pending`.
fn coalesce_disk_cmd(first: DiskCmd, rx: &Receiver<DiskCmd>) -> (DiskCmd, Option<DiskCmd>) {
    let mut pending = None;
    let cmd = match first {
        DiskCmd::SaveSettings { mut settings } => {
            while let Ok(next) = rx.try_recv() {
                match next {
                    DiskCmd::SaveSettings { settings: newer } => settings = newer,
                    other => {
                        pending = Some(other);
                        break;
                    }
                }
            }
            DiskCmd::SaveSettings { settings }
        }
        other => other,
    };
    (cmd, pending)
}

impl IoWorker {
    pub fn spawn(
        cache: SharedAppCache,
        ctx: egui::Context,
        preset_watcher: PresetWatcher,
        window_minimized: Arc<AtomicBool>,
    ) -> (Self, Arc<PresetWatcher>) {
        let watcher = Arc::new(preset_watcher);
        let (disk_tx, disk_rx) = crossbeam_channel::unbounded::<DiskCmd>();
        let (heavy_tx, heavy_rx) = crossbeam_channel::unbounded::<HeavyCmd>();
        let (event_tx, event_rx) = crossbeam_channel::unbounded::<IoEvent>();
        let notifier = UiNotifier {
            ctx,
            window_minimized,
        };

        let cache_disk = cache.clone();
        let watcher_disk = Arc::clone(&watcher);
        let tx_disk = event_tx.clone();
        let ctx_disk = notifier.clone();

        let disk_thread = thread::Builder::new()
            .name("shaurmeaw-disk-io".to_owned())
            .stack_size(1024 * 1024)
            .spawn(move || {
                let mut pending: Option<DiskCmd> = None;
                loop {
                    let cmd = if let Some(c) = pending.take() {
                        c
                    } else {
                        match disk_rx.recv() {
                            Ok(c) => c,
                            Err(_) => break,
                        }
                    };

                    if matches!(cmd, DiskCmd::Shutdown) {
                        break;
                    }

                    let (cmd, next_pending) = coalesce_disk_cmd(cmd, &disk_rx);
                    pending = next_pending;

                    handle_disk_cmd(cmd, &cache_disk, &watcher_disk, &tx_disk, &ctx_disk);
                }
            })
            .ok();

        let cache_heavy = cache;
        let tx_heavy = event_tx;
        let ctx_heavy = notifier;
        let heavy_thread = thread::Builder::new()
            .name("shaurmeaw-heavy-io".to_owned())
            .stack_size(1024 * 1024)
            .spawn(move || {
                while let Ok(cmd) = heavy_rx.recv() {
                    if matches!(cmd, HeavyCmd::Shutdown) {
                        break;
                    }
                    handle_heavy_cmd(cmd, &cache_heavy, &tx_heavy, &ctx_heavy);
                }
            })
            .ok();

        (
            Self {
                disk_tx,
                heavy_tx,
                event_rx,
                disk_thread,
                heavy_thread,
            },
            watcher,
        )
    }

    pub fn send_disk(&self, cmd: DiskCmd) {
        let _ = self.disk_tx.send(cmd);
    }

    pub fn send_heavy(&self, cmd: HeavyCmd) {
        let _ = self.heavy_tx.send(cmd);
    }

    pub fn try_recv(&self) -> Option<IoEvent> {
        self.event_rx.try_recv().ok()
    }

    pub fn shutdown(&mut self) {
        let _ = self.disk_tx.send(DiskCmd::Shutdown);
        let _ = self.heavy_tx.send(HeavyCmd::Shutdown);
        if let Some(h) = self.disk_thread.take() {
            let _ = h.join();
        }
        if let Some(h) = self.heavy_thread.take() {
            let _ = h.join();
        }
    }
}

impl Drop for IoWorker {
    fn drop(&mut self) {
        self.shutdown();
    }
}

pub(super) fn emit(tx: &Sender<IoEvent>, ctx: &UiNotifier, ev: IoEvent) {
    let _ = tx.send(ev);
    ctx.request_repaint();
}

pub(super) fn auto_detect_paths_logic(s: &mut Settings, force: bool) -> (bool, String) {
    let need_steam = force || !steam::is_valid_steam_dir(Path::new(&s.steam_path));
    if need_steam {
        if let Some(p) = steam::find_steam_path() {
            s.steam_path = p.display().to_string();
        } else if force {
            s.steam_path.clear();
        }
    }

    let need_game = force || !steam::is_valid_game_dir(Path::new(&s.game_path));
    if need_game {
        let steam_dir = Path::new(&s.steam_path);
        let hint = (!s.steam_path.trim().is_empty() && steam_dir.exists()).then_some(steam_dir);
        match steam::find_deadlock_anywhere(hint) {
            Some(g) => {
                s.game_path = g.display().to_string();
                if !steam::is_valid_steam_dir(Path::new(&s.steam_path)) {
                    if let Some(inferred) = steam::infer_steam_from_game(&g) {
                        s.steam_path = inferred.display().to_string();
                    }
                }
                if steam::is_valid_steam_dir(Path::new(&s.steam_path)) {
                    (true, format!("Deadlock найден: {}", s.game_path))
                } else {
                    (
                        true,
                        "Deadlock найден (Steam не найден, запуск через steam://)".to_owned(),
                    )
                }
            }
            None => {
                let msg = if steam::is_valid_steam_dir(Path::new(&s.steam_path)) {
                    "Deadlock не найден автоматически — укажите папку во вкладке «Пути»"
                } else {
                    "Steam и Deadlock не найдены автоматически — укажите пути во вкладке «Пути»"
                };
                (false, msg.to_owned())
            }
        }
    } else if steam::is_valid_steam_dir(Path::new(&s.steam_path)) {
        (true, "Архив готов к запуску Deadlock".to_owned())
    } else {
        (
            true,
            "Deadlock найден (Steam не найден, запуск через steam://)".to_owned(),
        )
    }
}

pub(super) fn emit_heavy_status(
    tx: &Sender<IoEvent>,
    ctx: &UiNotifier,
    ok: bool,
    msg: impl Into<String>,
) {
    emit(
        tx,
        ctx,
        IoEvent::HeavyFinished {
            ok,
            msg: msg.into(),
            select_gi: None,
            gi_text: None,
            clear_url_inputs: false,
            refresh_valve_editor: false,
        },
    );
}

pub(super) fn stop_deadlock_and_wait(settle_delay: Duration, timeout_msg: &str) -> Result<(), String> {
    if !tools::is_deadlock_running() {
        return Ok(());
    }
    let _ = tools::kill_deadlock();
    if !tools::wait_deadlock_exit(Duration::from_secs(8)) {
        return Err(timeout_msg.to_owned());
    }
    thread::sleep(settle_delay);
    Ok(())
}

pub(super) fn prepare_launch_configs(
    settings: &Settings,
    game_running: bool,
    cache: &SharedAppCache,
) -> Result<u64, String> {
    let sp = PathBuf::from(&settings.steam_path);
    let gp = PathBuf::from(&settings.game_path);

    if settings.gameinfo.enabled && settings.gameinfo.rebuild_before_launch {
        let res = gameinfo_sync::check_and_adapt_if_patched(settings);
        cache.reload_gameinfo_domain(&sp, &gp, None);
        res?;
    }
    if settings.write_autoexec_on_launch {
        launcher::write_autoexec(settings)?;
        cache.reload_autoexec_domain(&gp, None);
    }
    if settings.write_video_on_launch {
        video_presets::apply_video_preset(settings, &settings.video_preset)?;
        cache.reload_video_domain(&sp, &gp, settings.video_apply_all_accounts, None);
    }
    if settings.auto_clean_console_log {
        let clog = game_booster::console_log_path(&gp);
        let _ = game_booster::clean_console_log_if_oversized(
            &clog,
            game_booster::CONSOLE_LOG_MAX_BYTES,
            game_running,
        );
    }
    let console_log_bytes = game_booster::console_log_size(&gp);
    {
        let mut w = cache.write();
        w.console_log_bytes = console_log_bytes;
    }
    cache.bump_revision();
    Ok(console_log_bytes)
}

pub(super) fn apply_gi_internal(
    settings: &Settings,
    name: &str,
    cache: &SharedAppCache,
    tx: &Sender<IoEvent>,
    ctx: &UiNotifier,
) {
    let mut s = settings.clone();
    s.gameinfo.active_preset = name.to_owned();
    let result = gameinfo_sync::apply_preset(&s, name).map(|r| r.message);
    cache.reload_gameinfo_domain(Path::new(&s.steam_path), Path::new(&s.game_path), None);
    emit(
        tx,
        ctx,
        IoEvent::GiPresetApplied {
            name: name.to_owned(),
            result,
        },
    );
}

pub(super) fn apply_ae_internal(
    settings: &Settings,
    name: &str,
    cache: &SharedAppCache,
    tx: &Sender<IoEvent>,
    ctx: &UiNotifier,
) {
    let mut s = settings.clone();
    s.autoexec_preset = name.to_owned();
    let result = launcher::write_autoexec(&s);
    cache.reload_autoexec_domain(Path::new(&s.game_path), None);
    emit(
        tx,
        ctx,
        IoEvent::AePresetApplied {
            name: name.to_owned(),
            result,
        },
    );
}

pub(super) fn apply_vid_internal(
    settings: &Settings,
    name: &str,
    cache: &SharedAppCache,
    tx: &Sender<IoEvent>,
    ctx: &UiNotifier,
) {
    let result = video_presets::apply_video_preset(settings, name);
    cache.reload_video_domain(
        Path::new(&settings.steam_path),
        Path::new(&settings.game_path),
        settings.video_apply_all_accounts,
        None,
    );
    emit(
        tx,
        ctx,
        IoEvent::VidPresetApplied {
            name: name.to_owned(),
            result,
        },
    );
}

pub(super) fn refresh_tweaks_cache(cache: &SharedAppCache, game_path: &Path) {
    let tw = game_booster::inspect_windows_tweaks(game_path);
    {
        let mut w = cache.write();
        w.win_tweaks = Some(tw);
    }
    cache.bump_revision();
}

pub(super) fn emit_res(tx: &Sender<IoEvent>, ctx: &UiNotifier, res: Result<String, String>) {
    match res {
        Ok(msg) => emit(tx, ctx, IoEvent::StatusOnly { ok: true, msg }),
        Err(msg) => emit(tx, ctx, IoEvent::StatusOnly { ok: false, msg }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn test_coalesce_disk_cmd_merges_consecutive_save_settings_and_keeps_trailing() {
        let (tx, rx) = crossbeam_channel::unbounded::<DiskCmd>();
        for fps in [100u32, 144, 240, 300, 500] {
            let s = Settings {
                fps_max: fps,
                ..Default::default()
            };
            tx.send(DiskCmd::SaveSettings {
                settings: Box::new(s),
            })
            .unwrap();
        }
        tx.send(DiskCmd::Shutdown).unwrap();

        let first = rx.recv().unwrap();
        let (merged, pending) = coalesce_disk_cmd(first, &rx);
        assert!(matches!(pending, Some(DiskCmd::Shutdown)));

        let saved_settings = match merged {
            DiskCmd::SaveSettings { settings } => {
                assert_eq!(settings.fps_max, 500);
                settings
            }
            _ => panic!("Ожидалась объединённая команда DiskCmd::SaveSettings"),
        };
        assert!(rx.try_recv().is_err());

        // Проверяем реальную атомарную запись последнего состояния во временный каталог
        let root = std::env::temp_dir().join(format!(
            "shaurmeaw_coalesce_save_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = root.join("settings.json");
        Settings::save_to_path(&path, &saved_settings).unwrap();
        let loaded = Settings::load_from_path(&path).unwrap();
        assert_eq!(loaded.fps_max, 500);
        assert!(!root.join("settings.json.tmp").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_coalesce_disk_cmd_preserves_barrier_command_order() {
        let (tx, rx) = crossbeam_channel::unbounded::<DiskCmd>();
        for fps in [120u32, 144] {
            let s = Settings {
                fps_max: fps,
                ..Default::default()
            };
            tx.send(DiskCmd::SaveSettings {
                settings: Box::new(s),
            })
            .unwrap();
        }
        tx.send(DiskCmd::RestoreAutoexecBak {
            game_path: PathBuf::from(r"C:\Temp\Deadlock"),
        })
        .unwrap();
        let last = Settings {
            fps_max: 360,
            ..Default::default()
        };
        tx.send(DiskCmd::SaveSettings {
            settings: Box::new(last),
        })
        .unwrap();

        let first = rx.recv().unwrap();
        let (cmd1, pending1) = coalesce_disk_cmd(first, &rx);
        match cmd1 {
            DiskCmd::SaveSettings { settings } => assert_eq!(settings.fps_max, 144),
            _ => panic!("Первая пачка SaveSettings должна объединиться до барьерной команды"),
        }

        let (cmd2, pending2) = coalesce_disk_cmd(pending1.unwrap(), &rx);
        assert!(matches!(cmd2, DiskCmd::RestoreAutoexecBak { .. }));
        assert!(pending2.is_none());

        let (cmd3, pending3) = coalesce_disk_cmd(rx.recv().unwrap(), &rx);
        match cmd3 {
            DiskCmd::SaveSettings { settings } => assert_eq!(settings.fps_max, 360),
            _ => panic!("SaveSettings после барьера должен выполниться отдельным шагом"),
        }
        assert!(pending3.is_none());
    }
}
