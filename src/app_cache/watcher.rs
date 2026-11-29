//! Единый нативный Win32 наблюдатель каталогов пресетов, профилей, модов и `game\citadel`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crossbeam_channel::Sender;
use eframe::egui;

use crate::game_booster::{
    wait_event_or_dirs, DirChangeHandle, WaitOutcome, WinEvent, NOTIFY_FILE_AND_WRITE,
    WAIT_INFINITE,
};
use crate::gameinfo_sync::{self, GameInfoSyncCore};
use crate::settings::Settings;
use crate::tools;

use super::SharedAppCache;

const NOTIFY_DEBOUNCE_MS: u32 = 120;
const NOTIFY_MAX_BATCH_MS: u64 = 300;

// ============================================================ Нативный Win32 Directory Watcher

#[derive(Clone, Debug)]
struct WatchRoots {
    gi_presets: PathBuf,
    gi_backups: PathBuf,
    ae_presets: PathBuf,
    vid_presets: PathBuf,
    profiles: PathBuf,
    addons: Option<PathBuf>,
    steam_path: PathBuf,
    game_path: PathBuf,
    video_apply_all: bool,
}

impl WatchRoots {
    fn from_settings(s: &Settings) -> Self {
        let game_path = PathBuf::from(&s.game_path);
        let addons_dir = tools::addons_dir(&game_path);
        Self {
            gi_presets: Settings::gameinfo_presets_dir(),
            gi_backups: Settings::gameinfo_backups_dir(),
            ae_presets: Settings::autoexec_presets_dir(),
            vid_presets: Settings::video_presets_dir(),
            profiles: Settings::profiles_dir(),
            addons: addons_dir.is_dir().then_some(addons_dir),
            steam_path: PathBuf::from(&s.steam_path),
            game_path,
            video_apply_all: s.video_apply_all_accounts,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WatchDomain {
    GiPresets,
    GiBackups,
    AePresets,
    VidPresets,
    Profiles,
    Addons,
    CitadelGameInfo,
    SteamManifestDir,
}

enum WatcherCtrl {
    UpdateRoots(Box<WatchRoots>),
    Shutdown,
}

/// Трекер состояния наблюдения за `game\citadel\gameinfo.gi` внутри единого `PresetWatcher`.
#[derive(Default)]
struct GiPollTracker {
    was_active: bool,
    handled_rev: u64,
    steam_path: String,
    game_path: String,
    cached_manifest_path: Option<PathBuf>,
    last_seen_gi_mtime: Option<u64>,
    last_seen_manifest_mtime: Option<u64>,
    retry_after_error: bool,
    force_check: bool,
}

impl GiPollTracker {
    fn reset_inactive(&mut self) {
        self.was_active = false;
        self.handled_rev = 0;
        self.cached_manifest_path = None;
        self.last_seen_gi_mtime = None;
        self.last_seen_manifest_mtime = None;
        self.retry_after_error = false;
        self.force_check = false;
    }
}

/// Асинхронный наблюдатель папок пресетов, профилей, модов и `game\citadel`
/// на нативном Win32 `DirChangeHandle` (единый поток `shaurmeaw-watch`).
/// При простое поток спит в ядре (0% CPU); при изменении файлов с дебаунсом обновляет `SharedAppCache`
/// и адаптирует `gameinfo.gi` при выходе патчей Valve.
pub struct PresetWatcher {
    ctrl_tx: Sender<WatcherCtrl>,
    wake: Option<Arc<WinEvent>>,
    gi_core: Option<Arc<GameInfoSyncCore>>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl PresetWatcher {
    pub(crate) fn spawn(
        cache: SharedAppCache,
        initial: &Settings,
        ctx: egui::Context,
        window_minimized: Arc<AtomicBool>,
        gi_core: Option<Arc<GameInfoSyncCore>>,
    ) -> Self {
        Self::spawn_with_roots(
            cache,
            WatchRoots::from_settings(initial),
            Some(ctx),
            window_minimized,
            gi_core,
        )
    }

    fn spawn_with_roots(
        cache: SharedAppCache,
        initial_roots: WatchRoots,
        ctx: Option<egui::Context>,
        window_minimized: Arc<AtomicBool>,
        gi_core: Option<Arc<GameInfoSyncCore>>,
    ) -> Self {
        let (ctrl_tx, ctrl_rx) = crossbeam_channel::unbounded::<WatcherCtrl>();
        let shared_wake = gi_core
            .as_deref()
            .and_then(GameInfoSyncCore::wake_handle)
            .or_else(|| WinEvent::new().map(Arc::new));
        let wake_bg = shared_wake.as_ref().map(Arc::clone);
        let gi_bg = gi_core.as_ref().map(Arc::clone);

        let worker = thread::Builder::new()
            .name("shaurmeaw-watch".to_owned())
            .stack_size(512 * 1024)
            .spawn(move || {
                let mut roots = initial_roots;
                let mut active: Vec<(WatchDomain, PathBuf, DirChangeHandle)> = Vec::new();
                let mut gi_tracker = GiPollTracker::default();
                sync_dir_watches(&roots, None, &mut active);

                loop {
                    // Обработка ожидающих управляющих команд
                    let mut should_stop = false;
                    while let Ok(msg) = ctrl_rx.try_recv() {
                        match msg {
                            WatcherCtrl::UpdateRoots(next_roots) => {
                                roots = *next_roots;
                            }
                            WatcherCtrl::Shutdown => {
                                should_stop = true;
                                break;
                            }
                        }
                    }
                    if should_stop {
                        break;
                    }

                    // Проверяем состояние автосинхронизации game\citadel (пауза, смена game_path, shutdown)
                    let gi_active_cfg = match gi_bg.as_deref().map(GameInfoSyncCore::poll_state) {
                        Some(Err(())) => break,
                        Some(Ok(opt)) => opt,
                        None => None,
                    };

                    let gi_watch_dirs = if let Some(ref cfg) = gi_active_cfg {
                        let path_changed = !gi_tracker.was_active
                            || gi_tracker.steam_path != cfg.steam_path
                            || gi_tracker.game_path != cfg.game_path;
                        let rev_changed = cfg.revision != gi_tracker.handled_rev;
                        if path_changed || rev_changed {
                            gi_tracker.handled_rev = cfg.revision;
                            if path_changed {
                                gi_tracker.steam_path.clone_from(&cfg.steam_path);
                                gi_tracker.game_path.clone_from(&cfg.game_path);
                                gi_tracker.cached_manifest_path = gameinfo_sync::steam_manifest_path(
                                    Path::new(&cfg.steam_path),
                                    Path::new(&cfg.game_path),
                                );
                                gi_tracker.last_seen_gi_mtime = None;
                                gi_tracker.last_seen_manifest_mtime = None;
                            }
                            gi_tracker.retry_after_error = false;
                            gi_tracker.force_check = true;
                            gi_tracker.was_active = true;
                        } else if gi_tracker.cached_manifest_path.is_none() {
                            gi_tracker.cached_manifest_path = gameinfo_sync::steam_manifest_path(
                                Path::new(&cfg.steam_path),
                                Path::new(&cfg.game_path),
                            );
                        }

                        let gi_file = gameinfo_sync::gameinfo_path(Path::new(&cfg.game_path));
                        if gi_file.exists() {
                            let cur_gi_mtime = gameinfo_sync::file_mtime_secs(&gi_file);
                            let cur_manifest_mtime = gi_tracker
                                .cached_manifest_path
                                .as_deref()
                                .and_then(gameinfo_sync::file_mtime_secs);
                            let unchanged = !gi_tracker.force_check
                                && gi_tracker.last_seen_gi_mtime.is_some()
                                && cur_gi_mtime == gi_tracker.last_seen_gi_mtime
                                && cur_manifest_mtime == gi_tracker.last_seen_manifest_mtime;
                            gi_tracker.force_check = false;

                            if !unchanged {
                                let sp = Path::new(&cfg.steam_path);
                                let gp = Path::new(&cfg.game_path);
                                match gameinfo_sync::check_and_adapt_in_dirs(
                                    &cfg.presets_dir,
                                    &cfg.backups_dir,
                                    &cfg.state_path,
                                    sp,
                                    gp,
                                    &cfg.gameinfo,
                                ) {
                                    Ok(Some(report)) => {
                                        gi_tracker.last_seen_gi_mtime =
                                            gameinfo_sync::file_mtime_secs(&gi_file);
                                        gi_tracker.last_seen_manifest_mtime = gi_tracker
                                            .cached_manifest_path
                                            .as_deref()
                                            .and_then(gameinfo_sync::file_mtime_secs);
                                        gi_tracker.retry_after_error = false;
                                        cache.reload_gameinfo_domain_in(
                                            &cfg.presets_dir,
                                            &cfg.backups_dir,
                                            sp,
                                            gp,
                                            None,
                                            false,
                                        );
                                        if let Some(ref core) = gi_bg {
                                            core.push_notification(Ok(report));
                                        }
                                        if !window_minimized.load(Ordering::Relaxed) {
                                            if let Some(ref c) = ctx {
                                                c.request_repaint();
                                            }
                                        }
                                    }
                                    Ok(None) => {
                                        gi_tracker.last_seen_gi_mtime = cur_gi_mtime;
                                        gi_tracker.last_seen_manifest_mtime = cur_manifest_mtime;
                                        gi_tracker.retry_after_error = false;
                                    }
                                    Err(e) => {
                                        gi_tracker.last_seen_gi_mtime = None;
                                        gi_tracker.last_seen_manifest_mtime = None;
                                        gi_tracker.retry_after_error = true;
                                        if let Some(ref core) = gi_bg {
                                            core.push_notification(Err(e));
                                        }
                                        if !window_minimized.load(Ordering::Relaxed) {
                                            if let Some(ref c) = ctx {
                                                c.request_repaint();
                                            }
                                        }
                                    }
                                }
                            }
                        } else {
                            gi_tracker.force_check = false;
                        }

                        let citadel_dir = gi_file
                            .parent()
                            .map(Path::to_path_buf)
                            .unwrap_or_default();
                        let manifest_dir = gi_tracker
                            .cached_manifest_path
                            .as_deref()
                            .and_then(Path::parent)
                            .filter(|&p| p != citadel_dir.as_path())
                            .map(Path::to_path_buf);
                        Some((citadel_dir, manifest_dir))
                    } else {
                        gi_tracker.reset_inactive();
                        None
                    };

                    sync_dir_watches(&roots, gi_watch_dirs.as_ref(), &mut active);

                    let Some(ref ev) = wake_bg else {
                        match ctrl_rx.recv_timeout(Duration::from_secs(2)) {
                            Ok(WatcherCtrl::UpdateRoots(next_roots)) => {
                                roots = *next_roots;
                                sync_dir_watches(&roots, gi_watch_dirs.as_ref(), &mut active);
                            }
                            Ok(WatcherCtrl::Shutdown)
                            | Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
                            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                        }
                        continue;
                    };

                    let citadel_watched = active
                        .iter()
                        .any(|(d, _, _)| *d == WatchDomain::CitadelGameInfo);
                    let wait_timeout_ms = if !gi_tracker.was_active {
                        WAIT_INFINITE
                    } else if gi_tracker.retry_after_error {
                        2_000
                    } else if citadel_watched {
                        60_000
                    } else {
                        15_000
                    };

                    let handle_refs: Vec<&DirChangeHandle> =
                        active.iter().map(|(_, _, h)| h).collect();
                    let outcome = wait_event_or_dirs(ev, &handle_refs, wait_timeout_ms);
                    match outcome {
                        WaitOutcome::Woken => continue,
                        WaitOutcome::DirClosed(idx) => {
                            if idx < active.len() {
                                active.remove(idx);
                            }
                            sync_dir_watches(&roots, gi_watch_dirs.as_ref(), &mut active);
                            continue;
                        }
                        WaitOutcome::DirChanged(first_idx) => {
                            let mut dirty = DirtyDomains::default();
                            if let Some((dom, _, _)) = active.get(first_idx) {
                                dirty.mark(*dom);
                            }

                            let started = Instant::now();
                            let mut stop_now = false;
                            while started.elapsed() < Duration::from_millis(NOTIFY_MAX_BATCH_MS) {
                                if gi_bg.as_deref().is_some_and(GameInfoSyncCore::is_shutdown) {
                                    stop_now = true;
                                    break;
                                }
                                let refs: Vec<&DirChangeHandle> =
                                    active.iter().map(|(_, _, h)| h).collect();
                                match wait_event_or_dirs(ev, &refs, NOTIFY_DEBOUNCE_MS) {
                                    WaitOutcome::DirChanged(idx2) => {
                                        if let Some((dom, _, _)) = active.get(idx2) {
                                            dirty.mark(*dom);
                                        }
                                    }
                                    WaitOutcome::DirClosed(idx2) => {
                                        if idx2 < active.len() {
                                            active.remove(idx2);
                                        }
                                        sync_dir_watches(
                                            &roots,
                                            gi_watch_dirs.as_ref(),
                                            &mut active,
                                        );
                                    }
                                    WaitOutcome::Woken => {
                                        while let Ok(msg) = ctrl_rx.try_recv() {
                                            match msg {
                                                WatcherCtrl::UpdateRoots(next_roots) => {
                                                    roots = *next_roots;
                                                    sync_dir_watches(
                                                        &roots,
                                                        gi_watch_dirs.as_ref(),
                                                        &mut active,
                                                    );
                                                }
                                                WatcherCtrl::Shutdown => {
                                                    stop_now = true;
                                                    break;
                                                }
                                            }
                                        }
                                        if gi_bg
                                            .as_deref()
                                            .is_some_and(GameInfoSyncCore::is_shutdown)
                                        {
                                            stop_now = true;
                                        }
                                        if stop_now {
                                            break;
                                        }
                                    }
                                    WaitOutcome::Timeout => break,
                                    WaitOutcome::Error => {
                                        thread::sleep(Duration::from_millis(50));
                                        break;
                                    }
                                }
                            }
                            if stop_now {
                                break;
                            }

                            if apply_watcher_dirty(&cache, &roots, dirty)
                                && !window_minimized.load(Ordering::Relaxed)
                            {
                                if let Some(ref c) = ctx {
                                    c.request_repaint();
                                }
                            }
                            if dirty.citadel {
                                gi_tracker.force_check = true;
                            }
                        }
                        WaitOutcome::Timeout => {
                            if let Some(ref cfg) = gi_active_cfg {
                                if gi_tracker.cached_manifest_path.is_none() {
                                    gi_tracker.cached_manifest_path =
                                        gameinfo_sync::steam_manifest_path(
                                            Path::new(&cfg.steam_path),
                                            Path::new(&cfg.game_path),
                                        );
                                }
                            }
                        }
                        WaitOutcome::Error => {
                            thread::sleep(Duration::from_millis(100));
                        }
                    }
                }
            })
            .ok();

        Self {
            ctrl_tx,
            wake: shared_wake,
            gi_core,
            worker: Mutex::new(worker),
        }
    }

    pub fn update_roots(&self, s: &Settings) {
        self.send_roots(WatchRoots::from_settings(s));
    }

    fn send_roots(&self, roots: WatchRoots) {
        let _ = self
            .ctrl_tx
            .send(WatcherCtrl::UpdateRoots(Box::new(roots)));
        if let Some(ref ev) = self.wake {
            ev.signal();
        }
    }

    pub fn shutdown(&self) {
        if let Some(ref core) = self.gi_core {
            core.request_shutdown();
        }
        let _ = self.ctrl_tx.send(WatcherCtrl::Shutdown);
        if let Some(ref ev) = self.wake {
            ev.signal();
        }
        if let Ok(mut guard) = self.worker.lock() {
            if let Some(h) = guard.take() {
                let _ = h.join();
            }
        }
    }
}

impl Drop for PresetWatcher {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[derive(Default, Clone, Copy)]
struct DirtyDomains {
    gi: bool,
    ae: bool,
    vid: bool,
    profiles: bool,
    addons: bool,
    citadel: bool,
}

impl DirtyDomains {
    fn mark(&mut self, dom: WatchDomain) {
        match dom {
            WatchDomain::GiPresets | WatchDomain::GiBackups => self.gi = true,
            WatchDomain::AePresets => self.ae = true,
            WatchDomain::VidPresets => self.vid = true,
            WatchDomain::Profiles => self.profiles = true,
            WatchDomain::Addons => self.addons = true,
            WatchDomain::CitadelGameInfo | WatchDomain::SteamManifestDir => self.citadel = true,
        }
    }

    fn any(self) -> bool {
        self.gi || self.ae || self.vid || self.profiles || self.addons
    }
}

fn sync_dir_watches(
    roots: &WatchRoots,
    gi_watch_dirs: Option<&(PathBuf, Option<PathBuf>)>,
    active: &mut Vec<(WatchDomain, PathBuf, DirChangeHandle)>,
) {
    let citadel_opt = gi_watch_dirs.map(|(c, _)| c);
    let manifest_opt = gi_watch_dirs.and_then(|(_, m)| m.as_ref());
    let desired: Vec<(WatchDomain, PathBuf)> = [
        (WatchDomain::GiPresets, Some(&roots.gi_presets)),
        (WatchDomain::GiBackups, Some(&roots.gi_backups)),
        (WatchDomain::AePresets, Some(&roots.ae_presets)),
        (WatchDomain::VidPresets, Some(&roots.vid_presets)),
        (WatchDomain::Profiles, Some(&roots.profiles)),
        (WatchDomain::Addons, roots.addons.as_ref()),
        (WatchDomain::CitadelGameInfo, citadel_opt),
        (WatchDomain::SteamManifestDir, manifest_opt),
    ]
    .into_iter()
    .filter_map(|(dom, opt)| opt.filter(|p| p.is_dir()).map(|p| (dom, p.clone())))
    .collect();

    // Удаление несовпадающих путей/доменов автоматически закрывает старые хэндлы (FindCloseChangeNotification)
    active.retain(|(dom, path, _)| {
        desired
            .iter()
            .any(|(d_dom, d_path)| d_dom == dom && d_path == path)
    });

    for (dom, dir) in desired {
        if active.iter().any(|(a_dom, _, _)| *a_dom == dom) {
            continue;
        }
        if let Some(h) = DirChangeHandle::open(&dir, false, NOTIFY_FILE_AND_WRITE) {
            active.push((dom, dir, h));
        }
    }
}

fn apply_watcher_dirty(cache: &SharedAppCache, roots: &WatchRoots, dirty: DirtyDomains) -> bool {
    if !dirty.any() {
        return false;
    }

    if dirty.gi {
        cache.reload_gameinfo_domain_in(
            &roots.gi_presets,
            &roots.gi_backups,
            &roots.steam_path,
            &roots.game_path,
            None,
            true,
        );
    }
    if dirty.ae {
        cache.reload_autoexec_domain_in(&roots.ae_presets, &roots.game_path, None, true);
    }
    if dirty.vid {
        cache.reload_video_domain_in(
            &roots.vid_presets,
            &roots.steam_path,
            &roots.game_path,
            roots.video_apply_all,
            None,
            true,
        );
    }
    if dirty.profiles {
        cache.reload_profiles_domain();
    }
    if dirty.addons {
        cache.reload_addons_domain(&roots.game_path);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn test_app_cache_notify_watcher_detects_preset_change() {
        let root = std::env::temp_dir().join(format!(
            "shaurmeaw_notify_test_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let gi_dir = root.join("gi");
        let bak_dir = root.join("bak");
        let ae_dir = root.join("ae");
        let vid_dir = root.join("vid");
        let prof_dir = root.join("prof");
        for d in [&gi_dir, &bak_dir, &ae_dir, &vid_dir, &prof_dir] {
            fs::create_dir_all(d).unwrap();
        }

        let cache = SharedAppCache::new();
        {
            let mut w = cache.write();
            w.gi_texts.insert("Custom".to_owned(), "old_text".to_owned());
        }
        let rev_before = cache.revision();

        let roots = WatchRoots {
            gi_presets: gi_dir.clone(),
            gi_backups: bak_dir,
            ae_presets: ae_dir,
            vid_presets: vid_dir,
            profiles: prof_dir,
            addons: None,
            steam_path: root.clone(),
            game_path: root.clone(),
            video_apply_all: false,
        };
        let min_flag = Arc::new(AtomicBool::new(false));
        let watcher = PresetWatcher::spawn_with_roots(cache.clone(), roots, None, min_flag, None);

        // Небольшая пауза на регистрацию ReadDirectoryChangesW
        thread::sleep(Duration::from_millis(80));
        fs::write(gi_dir.join("Custom.gi"), b"\"GameInfo\" { }").unwrap();

        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if cache.revision() > rev_before && !cache.read().gi_texts.contains_key("Custom") {
                break;
            }
            thread::sleep(Duration::from_millis(30));
        }

        assert!(
            cache.revision() > rev_before,
            "notify watcher должен инкрементировать revision при записи пресета"
        );
        assert!(
            !cache.read().gi_texts.contains_key("Custom"),
            "кэш текста изменённого пресета должен быть инвалидирован"
        );

        watcher.shutdown();
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_unified_watcher_citadel_toggle_path_switch_and_fast_shutdown() {
        let root = std::env::temp_dir().join(format!(
            "shaurmeaw_unified_watch_test_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let presets_dir = root.join("gi_presets");
        let backups_dir = root.join("gi_backups");
        let ae_dir = root.join("ae_presets");
        let vid_dir = root.join("vid_presets");
        let prof_dir = root.join("profiles");
        let state_path = root.join("gameinfo_state.json");
        let steam_dir = root.join("Steam");
        let steamapps = steam_dir.join("steamapps");

        let game_a = steamapps.join("common").join("DeadlockA");
        let citadel_a = game_a.join("game").join("citadel");
        let game_b = steamapps.join("common").join("DeadlockB");
        let citadel_b = game_b.join("game").join("citadel");

        for d in [
            &presets_dir,
            &backups_dir,
            &ae_dir,
            &vid_dir,
            &prof_dir,
            &steamapps,
            &citadel_a,
            &citadel_b,
        ] {
            fs::create_dir_all(d).unwrap();
        }

        let vanilla = crate::embedded::valve_vanilla_gi();
        let patched_a = vanilla.replace(
            "48C04ECAFC6448F8D3F41F0AA3A15D065501751CF45FBE32DF6CB951BC4F7F6E",
            "VALVE_PATCH_HASH_A_2026",
        );
        let patched_b = vanilla.replace(
            "48C04ECAFC6448F8D3F41F0AA3A15D065501751CF45FBE32DF6CB951BC4F7F6E",
            "VALVE_PATCH_HASH_B_2026",
        );
        assert_ne!(patched_a, vanilla);
        assert_ne!(patched_b, vanilla);

        fs::write(
            steamapps.join("appmanifest_1422450.acf"),
            "\"AppState\"\n{\n    \"buildid\" \"50001\"\n}\n",
        )
        .unwrap();
        fs::write(citadel_a.join("gameinfo.gi"), &vanilla).unwrap();
        fs::write(citadel_b.join("gameinfo.gi"), &vanilla).unwrap();

        crate::gameinfo_presets::ensure_default_presets_in(&presets_dir).unwrap();
        let mut settings = Settings {
            steam_path: steam_dir.display().to_string(),
            game_path: game_a.display().to_string(),
            ..Default::default()
        };
        settings.gameinfo.enabled = true;
        settings.gameinfo.auto_watch_updates = true;
        settings.gameinfo.active_preset =
            crate::gameinfo_presets::DEFAULT_PRESET_SHAURMEAW.to_owned();

        gameinfo_sync::apply_preset_in_dirs(
            &presets_dir,
            &backups_dir,
            &state_path,
            &steam_dir,
            &game_a,
            &settings.gameinfo,
            &settings.gameinfo.active_preset,
        )
        .unwrap();

        let game_running = Arc::new(AtomicBool::new(false));
        let min_flag = Arc::new(AtomicBool::new(false));
        let wake = WinEvent::new().map(Arc::new);
        let gi_core = Arc::new(GameInfoSyncCore::new_with_test_dirs(
            &settings,
            wake,
            Arc::clone(&game_running),
            presets_dir.clone(),
            backups_dir.clone(),
            state_path.clone(),
        ));
        let mut gi_watcher = gameinfo_sync::GameInfoWatcher::new_with_core(Arc::clone(&gi_core));
        let cache = SharedAppCache::new();
        let initial_roots = WatchRoots {
            gi_presets: presets_dir.clone(),
            gi_backups: backups_dir.clone(),
            ae_presets: ae_dir.clone(),
            vid_presets: vid_dir.clone(),
            profiles: prof_dir.clone(),
            addons: None,
            steam_path: steam_dir.clone(),
            game_path: game_a.clone(),
            video_apply_all: false,
        };
        let watcher = PresetWatcher::spawn_with_roots(
            cache.clone(),
            initial_roots,
            None,
            min_flag,
            Some(gi_core),
        );

        // Даём вотчеру время на регистрацию Win32-наблюдателей и первичный check (без уведомлений)
        thread::sleep(Duration::from_millis(120));
        assert!(gi_watcher.take_notification().is_none());

        // 1. Внешнее обновление gameinfo.gi в game_a\citadel -> адаптация + уведомление
        fs::write(
            steamapps.join("appmanifest_1422450.acf"),
            "\"AppState\"\n{\n    \"buildid\" \"50002\"\n}\n",
        )
        .unwrap();
        fs::write(citadel_a.join("gameinfo.gi"), &patched_a).unwrap();

        let deadline = Instant::now() + Duration::from_secs(4);
        let notif_a = loop {
            if let Some(n) = gi_watcher.take_notification() {
                break Some(n);
            }
            if Instant::now() >= deadline {
                break None;
            }
            thread::sleep(Duration::from_millis(30));
        }
        .expect("Объединённый вотчер должен обнаружить патч в game_a\\citadel\\gameinfo.gi");
        assert!(notif_a.expect("Адаптация game_a должна пройти без ошибок").is_patch_adaptation);

        // 2. Переключаем game_path -> game_b и убеждаемся, что старый Win32-хендл на citadel_a закрыт
        fs::write(citadel_b.join("gameinfo.gi"), &patched_b).unwrap();
        settings.game_path = game_b.display().to_string();
        gi_watcher.sync_config(&settings, false);
        watcher.send_roots(WatchRoots {
            gi_presets: presets_dir.clone(),
            gi_backups: backups_dir.clone(),
            ae_presets: ae_dir.clone(),
            vid_presets: vid_dir.clone(),
            profiles: prof_dir.clone(),
            addons: None,
            steam_path: steam_dir.clone(),
            game_path: game_b.clone(),
            video_apply_all: false,
        });

        let deadline = Instant::now() + Duration::from_secs(4);
        let notif_b = loop {
            if let Some(n) = gi_watcher.take_notification() {
                break Some(n);
            }
            if Instant::now() >= deadline {
                break None;
            }
            thread::sleep(Duration::from_millis(30));
        }
        .expect("Вотчер после смены game_path должен обработать game_b\\citadel");
        assert!(notif_b.is_ok());

        let rm_old = fs::remove_dir_all(&citadel_a);
        assert!(
            rm_old.is_ok(),
            "Старый хендл FindFirstChangeNotificationW на citadel_a обязан закрыться при смене game_path: {:?}",
            rm_old.err()
        );

        // 3. Отключаем gameinfo.enabled = false: патчи игнорируются, но PresetWatcher продолжает работу
        settings.gameinfo.enabled = false;
        gi_watcher.sync_config(&settings, false);
        let _ = gi_watcher.take_notification();
        thread::sleep(Duration::from_millis(80));

        let marker_gi = format!("{vanilla}\n// unadapted marker\n");
        fs::write(citadel_b.join("gameinfo.gi"), &marker_gi).unwrap();
        let rev_before = cache.revision();
        fs::write(presets_dir.join("WatcherAliveProbe.gi"), b"\"GameInfo\" {}").unwrap();

        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if cache.revision() > rev_before {
                break;
            }
            thread::sleep(Duration::from_millis(30));
        }
        assert!(
            cache.revision() > rev_before,
            "Отключение gameinfo.enabled не должно останавливать наблюдение за каталогами пресетов"
        );
        thread::sleep(Duration::from_millis(120));
        assert!(
            gi_watcher.take_notification().is_none(),
            "При gameinfo.enabled = false вотчер не должен реагировать на citadel\\gameinfo.gi"
        );
        assert_eq!(fs::read_to_string(citadel_b.join("gameinfo.gi")).unwrap(), marker_gi);

        // 4. Мгновенный shutdown через Win32 Event (< 500 мс)
        let stop_t0 = Instant::now();
        watcher.shutdown();
        gi_watcher.shutdown();
        let stop_elapsed = stop_t0.elapsed();
        assert!(
            stop_elapsed < Duration::from_millis(500),
            "shutdown объединённого вотчера занял слишком много времени: {:?}",
            stop_elapsed
        );

        let _ = fs::remove_dir_all(&root);
    }
}
