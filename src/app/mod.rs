//! Минималистичный интерфейс лаунчера ShaurMeaw в эстетике Deadlock (Оккультный нуар + Арт-деко 1930-х).

mod configs;
mod editor_modal;
mod home;
mod io_events;
mod modals;
mod mods;
mod settings;
mod utilities;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, RichText};

use crate::app_cache::{
    DiskCmd, HeavyCmd, IoEvent, IoWorker, PresetKind, PresetWatcher, SharedAppCache,
};
use crate::autoexec_presets::{self, AutoexecPresetEntry, MODE_BUILDER};
use crate::config_editor::{self, BraceCheck, ConfigKind, ParsedEntry, TextMatch};
use crate::config_gen;
use crate::discord_rpc::{DiscordRpcService, RpcConnectionStatus, RpcSnapshot};
use crate::game_booster;
use crate::gameinfo_presets::{self, BackupEntry, PresetEntry};
use crate::gameinfo_sync::{GameInfoWatcher, SyncStatus};
use crate::map_timers::{self, MatchTimerState};
use crate::pc_optimizer;
use crate::settings::{
    Bind, Crosshair, FovPreset, LaunchMode, OptimizationProfile, Preset, RenderApi, Settings,
    Theme, WindowMode,
};
use crate::sfx::{self, UiSound};
use crate::steam;
use crate::theme::{self, HighlightMode, Icon, Palette};
use crate::tools::{self, AddonModEntry, CacheStats, ProcessMonitor};
use crate::tray::TrayController;
use crate::video_presets::{self, VideoPresetEntry};

const LANGUAGES: [(&str, &str); 6] = [
    ("", "По умолчанию"),
    ("russian", "Русский"),
    ("english", "English"),
    ("ukrainian", "Українська"),
    ("german", "Deutsch"),
    ("schinese", "Китайский (упр.)"),
];

const CROSSHAIR_BGS: [(&str, Color32); 4] = [
    ("Нуар", Color32::from_rgb(20, 22, 26)),
    ("Грифель", Color32::from_rgb(70, 82, 96)),
    ("Пергамент", Color32::from_rgb(208, 202, 190)),
    ("Небо", Color32::from_rgb(106, 152, 198)),
];

const COMMUNITY_LINKS: [(&str, &str, &str); 4] = [
    ("Tracklock", "Статистика и билды героев", "https://tracklock.gg"),
    ("Deadlock Tracker", "Профили и текущая мета", "https://deadlocktracker.gg"),
    ("Deadlock Wiki", "Герои, предметы и патчи", "https://deadlocked.wiki"),
    ("SteamDB", "Обновления и онлайн", "https://steamdb.info/app/1422450/"),
];

const OCCULT_EASTER_PHRASES: [&str; 8] = [
    "Шаурма благоволит тебе... с двойным чесночным.",
    "Настоящий воин не сдаётся, пока лаваш хрустит.",
    "Секретный ингредиент победы в Deadlock — горячая шаурма.",
    "Внутри каждого сильного конфига скрыт идеальный соус.",
    "Катка без шаурмы — как ульта без душ.",
    "Мяу! Лаваш скручен идеально, можно заходить в матч.",
    "Две шаурмы в лаваше дают +100% к точности и FPS.",
    "Кто познал вкус ночной шаурмы — тому не страшен никакой патч.",
];

#[derive(PartialEq, Eq, Clone, Copy)]
enum Tab {
    Home,
    Configs,
    Mods,
    Utilities,
    Settings,
}

impl Tab {
    const ALL: [Tab; 5] = [
        Tab::Home,
        Tab::Configs,
        Tab::Mods,
        Tab::Utilities,
        Tab::Settings,
    ];

    fn title(self) -> &'static str {
        match self {
            Tab::Home => "Главная",
            Tab::Configs => "Конфиги",
            Tab::Mods => "Моды",
            Tab::Utilities => "Утилиты",
            Tab::Settings => "Настройки",
        }
    }

    fn tooltip(self) -> &'static str {
        match self {
            Tab::Home => "Запуск Deadlock и выбор профилей gameinfo.gi",
            Tab::Configs => "Профили autoexec.cfg, настройки графики video.txt и конструктор команд",
            Tab::Mods => "Установка и управление .vpk модами Deadlock (citadel/addons)",
            Tab::Utilities => "Очистка шейдеров, ускорение ОЗУ, тайминги карты и полигон",
            Tab::Settings => "Пути игры, трей, статус Discord и звук интерфейса",
        }
    }

    fn icon(self) -> Icon {
        match self {
            Tab::Home => Icon::Launch,
            Tab::Configs => Icon::Edit,
            Tab::Mods => Icon::Archive,
            Tab::Utilities => Icon::Tools,
            Tab::Settings => Icon::Settings,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConfigSubTab {
    Autoexec,
    Video,
}


use editor_modal::EditorUiState;

const SETTINGS_AUTOSAVE_DEBOUNCE_SECS: f64 = 0.4;
const SETTINGS_AUTOSAVE_REPAINT_TARGET_SECS: f64 = 0.42;

#[derive(Debug, Clone, Copy, PartialEq)]
enum AutosaveStep {
    NoOp,
    ScheduleRepaint(Duration),
    TriggerSaveNow,
}

/// Рассчитывает следующий шаг дебаунса автосохранения настроек.
fn plan_settings_autosave(
    pointer_down: bool,
    may_have_delta: bool,
    has_unsaved_changes: bool,
    pending_since: &mut Option<f64>,
    now: f64,
) -> AutosaveStep {
    if pointer_down || !may_have_delta {
        return AutosaveStep::NoOp;
    }
    if !has_unsaved_changes {
        *pending_since = None;
        return AutosaveStep::NoOp;
    }
    match *pending_since {
        None => {
            *pending_since = Some(now);
            AutosaveStep::ScheduleRepaint(Duration::from_millis(420))
        }
        Some(since) => {
            let elapsed = if now.is_finite() && since.is_finite() {
                (now - since).max(0.0)
            } else {
                SETTINGS_AUTOSAVE_DEBOUNCE_SECS
            };
            if elapsed >= SETTINGS_AUTOSAVE_DEBOUNCE_SECS {
                AutosaveStep::TriggerSaveNow
            } else {
                let remaining =
                    (SETTINGS_AUTOSAVE_REPAINT_TARGET_SECS - elapsed).clamp(0.05, 0.42);
                AutosaveStep::ScheduleRepaint(Duration::from_secs_f64(remaining))
            }
        }
    }
}

/// Синхронно сбрасывает несохранённые настройки при наличии расхождения с `saved`.
fn flush_unsaved_settings_with<F>(
    current: &Settings,
    saved: &mut Settings,
    pending_save_since: &mut Option<f64>,
    saving_snapshot: &mut Option<Settings>,
    sync_save: F,
) -> Result<bool, String>
where
    F: FnOnce(&Settings) -> Result<(), String>,
{
    if current == saved {
        *pending_save_since = None;
        return Ok(false);
    }
    sync_save(current)?;
    *saved = current.clone();
    *pending_save_since = None;
    *saving_snapshot = None;
    Ok(true)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StartupStage {
    PendingFirstFrame,
    SpawnDeferred,
    Ready,
}

pub struct LauncherApp {
    s: Settings,
    saved: Settings,
    saving_settings_snapshot: Option<Settings>,
    applied_theme: Theme,
    applied_ui_scale: f32,
    applied_animations: bool,
    tab: Tab,
    config_subtab: ConfigSubTab,

    status: String,
    status_ok: bool,
    toast_until: Option<Instant>,
    avatar: egui::TextureHandle,
    monitor: Option<ProcessMonitor>,
    profiles: Vec<String>,
    new_profile_name: String,
    cache_stats: Option<CacheStats>,
    crosshair_bg: usize,

    tab_switched_at: f64,
    pending_save_since: Option<f64>,
    cached_launch_line: String,
    cached_ae_preview: String,
    previews_synced: bool,

    // --- autoexec.cfg пресеты
    ae_presets: Vec<AutoexecPresetEntry>,
    selected_ae_preset: String,
    ae_editor_text: String,
    ae_editor_dirty: bool,
    user_picked_ae_preset: bool,
    new_ae_preset_name: String,

    // --- video.txt пресеты
    vid_presets: Vec<VideoPresetEntry>,
    selected_vid_preset: String,
    vid_editor_text: String,
    vid_editor_dirty: bool,
    user_picked_vid_preset: bool,
    new_vid_preset_name: String,

    // --- gameinfo.gi пресеты и автозащита
    gi_status: SyncStatus,
    gi_watcher: Option<GameInfoWatcher>,
    gi_presets: Vec<PresetEntry>,
    gi_backups: Vec<BackupEntry>,
    selected_gi_preset: String,
    gi_editor_text: String,
    gi_editor_dirty: bool,
    user_picked_gi_preset: bool,
    new_gi_preset_name: String,
    rename_gi_name: String,
    url_gi_input: String,
    url_gi_name: String,
    patch_banner: Option<String>,
    autostart_sync: bool,
    last_watcher_key: (String, String, crate::settings::GameInfoConfig),
    last_watcher_game_up: bool,
    discord_rpc: Option<DiscordRpcService>,
    last_rpc_sync: (crate::settings::DiscordRpcConfig, String, String, String, bool, Option<u32>),
    cached_rpc_rev: u64,
    cached_rpc_snap: RpcSnapshot,
    last_booster_opts: (bool, bool, bool, bool, bool, bool),
    last_auto_english_layout: bool,

    // --- моды addons/
    addon_mods: Vec<AddonModEntry>,
    addon_hashes: HashMap<PathBuf, String>,
    hashing_addons: bool,
    dmm_conflicts: usize,
    has_shortcut: bool,

    // --- кэшированное состояние путей и бэкапов
    vid_targets: Vec<PathBuf>,
    paths_steam_ok: bool,
    paths_game_ok: bool,
    is_portable: bool,
    cached_app_dir: PathBuf,
    cached_settings_file: PathBuf,
    has_autoexec_bak: bool,
    has_vanilla_bak: bool,

    // --- нативная иконка окна, трей и пасхалки
    main_hwnd: usize,
    tray: Option<TrayController>,
    logo_click_times: Vec<Instant>,
    occult_easter_until: Option<Instant>,
    occult_phrase_idx: usize,
    midnight_easter_until: Option<Instant>,
    easter_prev_status: Option<(bool, String)>,

    // --- модальные окна и шпаргалка таймеров карты
    code_modal: Option<ConfigKind>,
    editor_ui: EditorUiState,
    new_preset_modal_open: bool,
    new_preset_tab: u8,
    new_cfg_modal: Option<ConfigSubTab>,
    rename_modal_target: Option<String>,
    gi_tweaks_modal_open: bool,
    map_timers_modal_open: bool,
    map_timer: MatchTimerState,

    // --- оптимизация ресурсов, телеметрия и состояние окна
    window_minimized: Arc<AtomicBool>,
    shared_game_running: Arc<AtomicBool>,
    was_minimized: bool,
    was_hidden: bool,
    hidden_in_tray: bool,
    restore_repaint_frames: u8,
    was_game_running: bool,
    cached_ram_bytes: u64,
    cached_console_log_bytes: u64,
    last_telemetry_at: Option<Instant>,
    cached_win_tweaks: Option<game_booster::WindowsTweaksStatus>,
    cached_mem_stats: Option<pc_optimizer::MemoryStats>,
    cached_junk_bytes: Option<u64>,
    junk_scanning: bool,
    cached_mouse_accel: bool,
    last_pc_stats_at: Option<Instant>,
    pc_opt_last_result: Option<String>,

    // --- ленивый старт, In-Memory Cache и асинхронный I/O воркер
    egui_ctx: egui::Context,
    startup_stage: StartupStage,
    cache: SharedAppCache,
    applied_cache_rev: u64,
    io_worker: Option<IoWorker>,
    preset_watcher: Option<Arc<PresetWatcher>>,
    heavy_busy: bool,
    heavy_busy_label: Option<String>,
    cache_scanning: bool,

    // --- автообновление из GitHub Releases
    update_available: Option<(String, String)>,
    update_applying: bool,
    update_rx: Option<crossbeam_channel::Receiver<(String, String)>>,
    update_done_rx: Option<crossbeam_channel::Receiver<Result<PathBuf, String>>>,
}

impl LauncherApp {
    pub fn new(cc: &eframe::CreationContext<'_>, mut settings: Settings) -> Self {
        theme::setup_fonts_and_style(&cc.egui_ctx, settings.theme);

        let clamped_scale = settings.ui_scale.clamp(0.85, 1.25);
        settings.ui_scale = clamped_scale;
        settings.editor_font_size = settings.editor_font_size.clamp(11.0, 17.0);
        settings.ui_sound_volume = settings.ui_sound_volume.clamp(0.0, 1.0);
        cc.egui_ctx.set_zoom_factor(clamped_scale);
        let anims_enabled = settings.animations_enabled;
        cc.egui_ctx.style_mut(|st| {
            st.animation_time = if anims_enabled {
                theme::ANIM_DURATION_SEC
            } else {
                0.0
            };
        });

        if settings.gameinfo.active_preset == gameinfo_presets::LEGACY_PRESET_VANILLA {
            settings.gameinfo.active_preset = gameinfo_presets::DEFAULT_PRESET_VALVE.to_owned();
        }

        let icon_rgba = crate::embedded::icon_128_rgba();
        let avatar_img = egui::ColorImage::from_rgba_unmultiplied([128, 128], &icon_rgba);
        let avatar = cc.egui_ctx.load_texture(
            "shaurmeaw_avatar",
            avatar_img,
            egui::TextureOptions::LINEAR,
        );

        let selected_gi_preset = settings.gameinfo.active_preset.clone();
        let selected_ae_preset = settings.autoexec_preset.clone();
        let ae_editor_text = if selected_ae_preset == MODE_BUILDER {
            config_gen::build_autoexec(&settings)
        } else {
            String::new()
        };
        let selected_vid_preset = settings.video_preset.clone();

        let last_rpc_sync = (
            settings.discord_rpc.clone(),
            settings.game_path.clone(),
            settings.steam_path.clone(),
            settings.gameinfo.active_preset.clone(),
            false,
            None,
        );
        let init_booster_opts = (
            settings.auto_high_priority,
            settings.ram_trim_on_minimize,
            settings.boost_timer_1ms,
            settings.boost_power_plan,
            settings.boost_disable_cpu0,
            settings.pause_wallpaper_on_game,
        );
        let init_auto_en = settings.auto_english_layout;
        let saved = settings.clone();
        let mut app = Self {
            applied_theme: settings.theme,
            applied_ui_scale: settings.ui_scale,
            applied_animations: settings.animations_enabled,
            last_watcher_key: (
                settings.steam_path.clone(),
                settings.game_path.clone(),
                settings.gameinfo.clone(),
            ),
            monitor: None,
            s: settings,
            saved,
            saving_settings_snapshot: None,
            tab: Tab::Home,
            config_subtab: ConfigSubTab::Autoexec,
            status: "Загрузка профилей…".to_owned(),
            status_ok: true,
            toast_until: Some(Instant::now() + Duration::from_secs(4)),
            avatar,
            profiles: Vec::new(),
            new_profile_name: String::new(),
            cache_stats: None,
            crosshair_bg: 0,
            tab_switched_at: -10.0,
            pending_save_since: None,
            cached_launch_line: String::new(),
            cached_ae_preview: String::new(),
            previews_synced: true,
            ae_presets: Vec::new(),
            selected_ae_preset,
            ae_editor_text,
            ae_editor_dirty: false,
            user_picked_ae_preset: false,
            new_ae_preset_name: String::new(),
            vid_presets: Vec::new(),
            selected_vid_preset,
            vid_editor_text: String::new(),
            vid_editor_dirty: false,
            user_picked_vid_preset: false,
            new_vid_preset_name: String::new(),
            gi_status: SyncStatus::GameNotFound,
            gi_watcher: None,
            gi_presets: Vec::new(),
            gi_backups: Vec::new(),
            selected_gi_preset,
            gi_editor_text: String::new(),
            gi_editor_dirty: false,
            user_picked_gi_preset: false,
            new_gi_preset_name: String::new(),
            rename_gi_name: String::new(),
            url_gi_input: String::new(),
            url_gi_name: String::new(),
            patch_banner: None,
            autostart_sync: false,
            last_watcher_game_up: false,
            discord_rpc: None,
            last_rpc_sync,
            cached_rpc_rev: 0,
            cached_rpc_snap: RpcSnapshot::default(),
            last_booster_opts: init_booster_opts,
            last_auto_english_layout: init_auto_en,
            addon_mods: Vec::new(),
            addon_hashes: HashMap::new(),
            hashing_addons: false,
            dmm_conflicts: 0,
            has_shortcut: false,
            vid_targets: Vec::new(),
            paths_steam_ok: false,
            paths_game_ok: false,
            is_portable: false,
            cached_app_dir: Settings::app_dir(),
            cached_settings_file: Settings::file_path(),
            has_autoexec_bak: false,
            has_vanilla_bak: false,
            main_hwnd: 0,
            tray: None,
            logo_click_times: Vec::with_capacity(8),
            occult_easter_until: None,
            occult_phrase_idx: 0,
            midnight_easter_until: None,
            easter_prev_status: None,
            code_modal: None,
            editor_ui: EditorUiState::default(),
            new_preset_modal_open: false,
            new_preset_tab: 0,
            new_cfg_modal: None,
            rename_modal_target: None,
            gi_tweaks_modal_open: false,
            map_timers_modal_open: false,
            map_timer: MatchTimerState::default(),
            window_minimized: Arc::new(AtomicBool::new(false)),
            shared_game_running: Arc::new(AtomicBool::new(false)),
            was_minimized: false,
            was_hidden: false,
            hidden_in_tray: false,
            restore_repaint_frames: 0,
            was_game_running: false,
            cached_ram_bytes: 0,
            cached_console_log_bytes: 0,
            last_telemetry_at: None,
            cached_win_tweaks: None,
            cached_mem_stats: None,
            cached_junk_bytes: None,
            junk_scanning: false,
            cached_mouse_accel: false,
            last_pc_stats_at: None,
            pc_opt_last_result: None,
            egui_ctx: cc.egui_ctx.clone(),
            startup_stage: StartupStage::PendingFirstFrame,
            cache: SharedAppCache::new(),
            applied_cache_rev: 0,
            io_worker: None,
            preset_watcher: None,
            heavy_busy: false,
            heavy_busy_label: None,
            cache_scanning: false,
            update_available: None,
            update_applying: false,
            update_rx: None,
            update_done_rx: None,
        };
        app.refresh_cached_previews();
        app.previews_synced = true;
        if is_midnight_hunt_now() {
            app.easter_prev_status = Some((app.status_ok, app.status.clone()));
            app.status_ok = true;
            app.status = "Ночной рейд за шаурмой открыт...".to_owned();
            app.midnight_easter_until = Some(Instant::now() + Duration::from_millis(2500));
        }
        app
    }

    fn spawn_background_services(&mut self, ctx: &egui::Context) {
        self.cached_ram_bytes = game_booster::current_working_set_bytes();
        let watcher = GameInfoWatcher::new(&self.s, Arc::clone(&self.shared_game_running));
        watcher.sync_config(&self.s, false);
        let gi_core = watcher.core_handle();
        let discord_rpc = DiscordRpcService::spawn(
            &self.s,
            ctx.clone(),
            Arc::clone(&self.window_minimized),
            Arc::clone(&self.shared_game_running),
        );

        let mut extra_wakes = Vec::new();
        if let Some(w) = watcher.wake_handle() {
            extra_wakes.push(w);
        }
        if let Some(w) = discord_rpc.wake_handle() {
            extra_wakes.push(w);
        }

        self.monitor = Some(ProcessMonitor::spawn(
            ctx.clone(),
            &self.s,
            Arc::clone(&self.window_minimized),
            Arc::clone(&self.shared_game_running),
            extra_wakes,
        ));
        self.gi_watcher = Some(watcher);
        self.discord_rpc = Some(discord_rpc);

        let preset_watcher = PresetWatcher::spawn(
            self.cache.clone(),
            &self.s,
            ctx.clone(),
            Arc::clone(&self.window_minimized),
            Some(gi_core),
        );
        let (io_worker, shared_watcher) = IoWorker::spawn(
            self.cache.clone(),
            ctx.clone(),
            preset_watcher,
            Arc::clone(&self.window_minimized),
        );
        io_worker.send_disk(DiskCmd::StartupHydrate {
            initial: Box::new(self.s.clone()),
        });
        self.io_worker = Some(io_worker);
        self.preset_watcher = Some(shared_watcher);

        let (update_tx, update_rx) = crossbeam_channel::bounded::<(String, String)>(1);
        let update_ctx = ctx.clone();
        let update_min = Arc::clone(&self.window_minimized);
        if std::thread::Builder::new()
            .name("shaurmeaw-updater".to_owned())
            .stack_size(1024 * 1024)
            .spawn(move || {
                crate::updater::cleanup_old_binary();
                if let Some(info) = crate::updater::check_update() {
                    if update_tx.send(info).is_ok() && !update_min.load(Ordering::Relaxed) {
                        update_ctx.request_repaint();
                    }
                }
            })
            .is_ok()
        {
            self.update_rx = Some(update_rx);
        }
    }

    fn refresh_cached_previews(&mut self) -> bool {
        let next_launch = config_gen::build_launch_args(&self.s).join(" ");
        let next_ae = config_gen::build_autoexec(&self.s);
        let changed = next_launch != self.cached_launch_line || next_ae != self.cached_ae_preview;
        self.cached_launch_line = next_launch;
        self.cached_ae_preview = next_ae;
        changed
    }

    fn palette(&self) -> Palette {
        Palette::from_theme(self.s.theme)
    }

    fn sfx(&self, kind: UiSound) {
        sfx::play(kind, self.s.ui_sound_enabled, self.s.ui_sound_volume);
    }

    fn set_status(&mut self, ok: bool, msg: impl Into<String>) {
        self.easter_prev_status = None;
        self.status_ok = ok;
        self.status = msg.into();
        self.toast_until = Some(Instant::now() + Duration::from_secs(if ok { 5 } else { 9 }));
    }

    fn is_steam_running(&self) -> bool {
        self.monitor
            .as_ref()
            .is_some_and(ProcessMonitor::is_steam_running)
    }

    fn is_game_running(&self) -> bool {
        self.monitor
            .as_ref()
            .is_some_and(ProcessMonitor::is_game_running)
    }

    fn is_priority_boosted(&self) -> bool {
        self.monitor
            .as_ref()
            .is_some_and(ProcessMonitor::is_priority_boosted)
    }

    fn is_affinity_optimized(&self) -> bool {
        self.monitor
            .as_ref()
            .is_some_and(ProcessMonitor::is_affinity_optimized)
    }

    fn game_pid(&self) -> Option<u32> {
        self.monitor.as_ref().and_then(ProcessMonitor::game_pid)
    }

    fn poll_updater_events(&mut self, ctx: &egui::Context) {
        if let Some(ref rx) = self.update_rx {
            match rx.try_recv() {
                Ok(info) => {
                    self.update_available = Some(info);
                    self.update_rx = None;
                }
                Err(crossbeam_channel::TryRecvError::Empty) => {}
                Err(crossbeam_channel::TryRecvError::Disconnected) => {
                    self.update_rx = None;
                }
            }
        }
        if let Some(ref rx) = self.update_done_rx {
            match rx.try_recv() {
                Ok(Ok(launch_exe)) => {
                    self.update_done_rx = None;
                    // Удаляем иконку трея и останавливаем фоновые сервисы ДО запуска нового процесса
                    if let Some(mut tray) = self.tray.take() {
                        tray.shutdown();
                    }
                    self.shutdown_all_services();

                    match crate::updater::spawn_post_update_process(&launch_exe) {
                        Ok(()) => {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                            ctx.request_repaint();
                        }
                        Err(err) => {
                            self.update_applying = false;
                            self.spawn_background_services(ctx);
                            if self.main_hwnd != 0 && self.tray.is_none() {
                                self.tray = TrayController::spawn(ctx.clone(), self.main_hwnd);
                            }
                            self.sfx(UiSound::Error);
                            self.set_status(false, err);
                        }
                    }
                }
                Ok(Err(err)) => {
                    self.update_applying = false;
                    self.update_done_rx = None;
                    self.sfx(UiSound::Error);
                    self.set_status(false, err);
                }
                Err(crossbeam_channel::TryRecvError::Empty) => {}
                Err(crossbeam_channel::TryRecvError::Disconnected) => {
                    self.update_done_rx = None;
                    self.update_applying = false;
                }
            }
        }
    }

    fn ensure_background_services(&mut self) {
        if self.startup_stage != StartupStage::Ready {
            let ctx = self.egui_ctx.clone();
            self.spawn_background_services(&ctx);
            self.startup_stage = StartupStage::Ready;
        }
    }

    fn start_self_update(&mut self, ctx: &egui::Context, version: String, url: String) {
        self.ensure_background_services();
        if self.update_applying {
            return;
        }
        self.update_applying = true;
        self.set_status(true, format!("Скачивание обновления v{version}…"));
        let (done_tx, done_rx) = crossbeam_channel::bounded::<Result<PathBuf, String>>(1);
        let ui_ctx = ctx.clone();
        if std::thread::Builder::new()
            .name("shaurmeaw-apply-update".to_owned())
            .stack_size(1024 * 1024)
            .spawn(move || {
                let res = crate::updater::stage_and_swap_update(&url);
                let _ = done_tx.send(res);
                // Всегда пробуждаем UI, чтобы завершить подмену и убрать трей даже в свёрнутом состоянии
                ui_ctx.request_repaint();
            })
            .is_ok()
        {
            self.update_done_rx = Some(done_rx);
        } else {
            self.update_applying = false;
            self.sfx(UiSound::Error);
            self.set_status(false, "Не удалось запустить поток обновления");
        }
    }

    fn send_disk(&mut self, cmd: DiskCmd) {
        self.ensure_background_services();
        if let Some(ref w) = self.io_worker {
            w.send_disk(cmd);
        }
    }

    fn send_heavy(&mut self, label: &str, cmd: HeavyCmd) -> bool {
        self.ensure_background_services();
        if self.heavy_busy {
            self.set_status(
                false,
                format!(
                    "Дождитесь завершения операции: {}",
                    self.heavy_busy_label.as_deref().unwrap_or("фоновая задача")
                ),
            );
            return false;
        }
        if self.io_worker.is_none() {
            return false;
        }
        self.heavy_busy = true;
        self.heavy_busy_label = Some(label.to_owned());
        self.set_status(true, format!("{label}…"));
        if let Some(ref w) = self.io_worker {
            w.send_heavy(cmd);
        }
        true
    }

    fn is_bg_busy(&self) -> bool {
        self.heavy_busy
    }

    fn switch_tab(&mut self, ctx: &egui::Context, next: Tab) {
        if self.tab != next {
            self.sfx(UiSound::Click);
            self.tab = next;
            self.tab_switched_at = ctx.input(|i| i.time);
            ctx.request_repaint();
        }
        self.sync_from_cache_if_changed();
        if next == Tab::Utilities {
            if self.cache_stats.is_none() {
                self.refresh_cache_stats();
            }
            if self.cached_win_tweaks.is_none() {
                self.refresh_windows_tweaks();
            }
            self.refresh_pc_quick_stats();
            if self.cached_junk_bytes.is_none() && !self.junk_scanning {
                self.request_pc_junk_scan();
            }
            self.last_telemetry_at = None;
        }
    }

    fn refresh_windows_tweaks(&mut self) {
        self.send_disk(DiskCmd::InspectWindowsTweaks {
            game_path: PathBuf::from(&self.s.game_path),
        });
    }

    fn refresh_cache_stats(&mut self) {
        if self.cache_scanning {
            return;
        }
        self.ensure_background_services();
        if let Some(ref w) = self.io_worker {
            self.cache_scanning = true;
            w.send_heavy(HeavyCmd::ScanCache {
                steam_path: PathBuf::from(&self.s.steam_path),
                game_path: PathBuf::from(&self.s.game_path),
            });
        }
    }

    fn refresh_pc_quick_stats(&mut self) {
        self.cached_mem_stats = pc_optimizer::get_memory_stats();
        self.cached_mouse_accel = pc_optimizer::is_mouse_accel_enabled();
        self.last_pc_stats_at = Some(Instant::now());
    }

    fn request_pc_junk_scan(&mut self) {
        if self.junk_scanning {
            return;
        }
        self.ensure_background_services();
        let steam_path = PathBuf::from(&self.s.steam_path);
        let game_path = PathBuf::from(&self.s.game_path);
        let game_running = self.is_game_running();
        if let Some(ref w) = self.io_worker {
            self.junk_scanning = true;
            w.send_heavy(HeavyCmd::ScanPcJunk {
                steam_path,
                game_path,
                game_running,
            });
        }
    }

    fn refresh_addons(&mut self) {
        self.send_disk(DiskCmd::RefreshAddons {
            game_path: PathBuf::from(&self.s.game_path),
        });
    }

    fn refresh_vid_targets(&mut self) {
        self.send_disk(DiskCmd::RefreshVidTargets {
            steam_path: PathBuf::from(&self.s.steam_path),
            game_path: PathBuf::from(&self.s.game_path),
            apply_all: self.s.video_apply_all_accounts,
        });
    }

    fn refresh_paths_state(&mut self) {
        self.send_disk(DiskCmd::RefreshPathsState {
            steam_path: PathBuf::from(&self.s.steam_path),
            game_path: PathBuf::from(&self.s.game_path),
            apply_all: self.s.video_apply_all_accounts,
        });
    }

    fn refresh_gi_state(&mut self) {
        self.send_disk(DiskCmd::RefreshGiState {
            steam_path: PathBuf::from(&self.s.steam_path),
            game_path: PathBuf::from(&self.s.game_path),
        });
    }

    fn select_gi_preset(&mut self, name: &str) {
        self.selected_gi_preset = name.to_owned();
        self.user_picked_gi_preset = true;
        self.gi_editor_dirty = false;
        let cached = self.cache.read().gi_texts.get(name).cloned();
        if let Some(txt) = cached {
            self.gi_editor_text = txt;
            self.editor_ui.text_rev = self.editor_ui.text_rev.wrapping_add(1);
        } else {
            self.gi_editor_text.clear();
            self.editor_ui.text_rev = self.editor_ui.text_rev.wrapping_add(1);
            self.send_disk(DiskCmd::ReadPresetText {
                kind: PresetKind::GameInfo,
                name: name.to_owned(),
            });
        }
    }

    fn select_ae_preset(&mut self, name: &str) {
        self.selected_ae_preset = name.to_owned();
        self.user_picked_ae_preset = true;
        self.ae_editor_dirty = false;
        if name == MODE_BUILDER {
            self.ae_editor_text = config_gen::build_autoexec(&self.s);
            self.editor_ui.text_rev = self.editor_ui.text_rev.wrapping_add(1);
            return;
        }
        let cached = self.cache.read().ae_texts.get(name).cloned();
        if let Some(txt) = cached {
            self.ae_editor_text = txt;
            self.editor_ui.text_rev = self.editor_ui.text_rev.wrapping_add(1);
        } else {
            self.ae_editor_text.clear();
            self.editor_ui.text_rev = self.editor_ui.text_rev.wrapping_add(1);
            self.send_disk(DiskCmd::ReadPresetText {
                kind: PresetKind::Autoexec,
                name: name.to_owned(),
            });
        }
    }

    fn apply_ae_preset(&mut self, name: &str) {
        self.s.autoexec_preset = name.to_owned();
        let mut s = self.s.clone();
        s.autoexec_preset = name.to_owned();
        self.send_disk(DiskCmd::ApplyAePreset {
            settings: Box::new(s),
            name: name.to_owned(),
        });
    }

    fn select_vid_preset(&mut self, name: &str) {
        self.selected_vid_preset = name.to_owned();
        self.user_picked_vid_preset = true;
        self.vid_editor_dirty = false;
        let cached = self.cache.read().vid_texts.get(name).cloned();
        if let Some(txt) = cached {
            self.vid_editor_text = txt;
            self.editor_ui.text_rev = self.editor_ui.text_rev.wrapping_add(1);
        } else {
            self.vid_editor_text.clear();
            self.editor_ui.text_rev = self.editor_ui.text_rev.wrapping_add(1);
            self.send_disk(DiskCmd::ReadPresetText {
                kind: PresetKind::Video,
                name: name.to_owned(),
            });
        }
    }

    fn apply_vid_preset(&mut self, name: &str) {
        self.s.video_preset = name.to_owned();
        self.send_disk(DiskCmd::ApplyVidPreset {
            settings: Box::new(self.s.clone()),
            name: name.to_owned(),
        });
    }

    fn apply_gi_preset(&mut self, name: &str) {
        self.s.gameinfo.active_preset = name.to_owned();
        let mut s = self.s.clone();
        s.gameinfo.active_preset = name.to_owned();
        self.send_disk(DiskCmd::ApplyGiPreset {
            settings: Box::new(s),
            name: name.to_owned(),
        });
    }

    fn check_gi_patch_now(&mut self) {
        self.set_status(true, "Проверка обновлений gameinfo.gi…");
        self.send_disk(DiskCmd::CheckGiPatch {
            settings: Box::new(self.s.clone()),
            explicit: true,
        });
    }

    fn auto_detect(&mut self, force: bool) {
        self.set_status(true, "Поиск Steam и Deadlock…");
        self.send_disk(DiskCmd::AutoDetectPaths {
            settings: Box::new(self.s.clone()),
            force,
        });
    }

    fn write_autoexec(&mut self) {
        self.send_disk(DiskCmd::WriteAutoexec {
            settings: Box::new(self.s.clone()),
        });
    }

    fn launch_game(&mut self, sandbox: bool) {
        self.ensure_background_services();
        self.sfx(UiSound::Launch);
        self.pending_save_since = None;
        self.refresh_cached_previews();
        self.previews_synced = true;
        self.set_status(
            true,
            if sandbox {
                "Запуск Deadlock на полигоне (Sandbox)…"
            } else {
                "Подготовка конфигов и запуск Deadlock…"
            },
        );
        self.send_disk(DiskCmd::PlayLaunch {
            settings: Box::new(self.s.clone()),
            game_running: self.is_game_running(),
            sandbox,
        });
    }

    fn play(&mut self) {
        self.launch_game(false);
    }

    fn play_sandbox(&mut self) {
        self.launch_game(true);
    }

    fn relaunch_with_condebug(&mut self) {
        self.sfx(UiSound::Launch);
        self.pending_save_since = None;
        self.refresh_cached_previews();
        self.previews_synced = true;
        self.send_heavy(
            "Перезапуск Deadlock с -condebug",
            HeavyCmd::RelaunchWithCondebug {
                settings: Box::new(self.s.clone()),
            },
        );
    }

    fn install_condebug_to_steam(&mut self) {
        self.sfx(UiSound::Click);
        self.pending_save_since = None;
        self.refresh_cached_previews();
        self.previews_synced = true;
        self.send_heavy(
            "Прописывание -condebug в Steam",
            HeavyCmd::InstallCondebugToSteam {
                settings: Box::new(self.s.clone()),
            },
        );
    }

    fn reset_all_to_valve(&mut self) {
        self.sfx(UiSound::Click);
        self.pending_save_since = None;
        game_booster::restore_all_runtime_boosts();
        self.send_heavy(
            "Полный возврат в оригинал Valve",
            HeavyCmd::ResetAllToValve {
                settings: Box::new(self.s.clone()),
            },
        );
    }

    fn run_manual_optimization(&mut self) {
        let before_ram = game_booster::current_working_set_bytes();
        let game_up = self.is_game_running();
        let steam_path = PathBuf::from(&self.s.steam_path);
        let game_path = PathBuf::from(&self.s.game_path);

        self.send_heavy(
            "Оптимизация памяти и логов",
            HeavyCmd::ManualOptimize {
                steam_path,
                game_path,
                game_running: game_up,
                before_ram,
            },
        );
    }

    fn refresh_live_telemetry(&mut self, _ctx: &egui::Context) {
        if self.window_minimized.load(Ordering::Relaxed) {
            return;
        }
        let now_inst = Instant::now();
        let need_refresh = self
            .last_telemetry_at
            .is_none_or(|prev| now_inst.duration_since(prev) >= Duration::from_secs(5));
        if need_refresh {
            self.cached_ram_bytes = game_booster::current_working_set_bytes();
            self.last_telemetry_at = Some(now_inst);
        }
    }

    fn open(&mut self, path: PathBuf) {
        self.send_disk(DiskCmd::OpenDir {
            path,
            ensure_exists: false,
        });
    }

    fn open_dir(&mut self, path: PathBuf, ensure_exists: bool) {
        self.send_disk(DiskCmd::OpenDir {
            path,
            ensure_exists,
        });
    }

    fn apply_portable_toggle(&mut self, enable: bool) {
        self.send_disk(DiskCmd::TogglePortableMode {
            enable,
            settings: Box::new(self.s.clone()),
        });
    }

    // ============================================================ Вкладка 1: Главная

    fn shutdown_all_services(&mut self) {
        if let Some(mut tray) = self.tray.take() {
            tray.shutdown();
        }
        if let Some(mut w) = self.io_worker.take() {
            // Синхронно сбрасываем несохранённые настройки в очередь IoWorker и ждём его завершения,
            // затем перепроверяем финальный результат сохранения уже без фоновой конкуренции.
            if self.s != self.saved {
                w.send_disk(DiskCmd::SaveSettings {
                    settings: Box::new(self.s.clone()),
                });
            }
            w.shutdown();
            while let Some(ev) = w.try_recv() {
                if let IoEvent::SettingsSaved(Ok(saved_s)) = ev {
                    self.saved = *saved_s;
                    self.pending_save_since = None;
                    self.saving_settings_snapshot = None;
                }
            }
        }
        let _ = flush_unsaved_settings_with(
            &self.s,
            &mut self.saved,
            &mut self.pending_save_since,
            &mut self.saving_settings_snapshot,
            |s| s.save(),
        );
        if let Some(mut w) = self.gi_watcher.take() {
            w.shutdown();
        }
        if let Some(w) = self.preset_watcher.take() {
            w.shutdown();
        }
        if let Some(mut rpc) = self.discord_rpc.take() {
            rpc.shutdown();
        }
        if let Some(mut m) = self.monitor.take() {
            m.shutdown();
        }
        game_booster::restore_all_runtime_boosts();
    }
}

impl eframe::App for LauncherApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        // Фирменный глубокий сланец (#111315) исключает чёрную вспышку при ресайзе и восстановлении окна.
        theme::BG_NOIR.to_normalized_gamma_f32()
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.startup_stage == StartupStage::SpawnDeferred {
            self.ensure_background_services();
        }
        let had_io_event = self.poll_io_events();
        self.poll_updater_events(ctx);
        self.sync_from_cache_if_changed();

        if self.main_hwnd == 0 {
            if let Some(hwnd) = apply_native_window_icons_from_resource() {
                self.main_hwnd = hwnd;
                if self.tray.is_none() {
                    self.tray = TrayController::spawn(ctx.clone(), hwnd);
                }
            }
        }

        let pending_play = self
            .tray
            .as_ref()
            .is_some_and(TrayController::take_pending_play);
        if pending_play {
            self.play();
        }

        let restored_from_tray = self
            .tray
            .as_ref()
            .is_some_and(TrayController::take_pending_restore);
        if restored_from_tray {
            crate::tray::bring_window_to_front_ui_thread(self.main_hwnd);
            self.hidden_in_tray = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            self.restore_repaint_frames = 4;
            ctx.request_repaint();
            ctx.request_repaint_after(Duration::from_millis(80));
        }

        let (focused, minimized, pointer_down_now, had_user_input) = ctx.input(|i| {
            let focused = i.viewport().focused.unwrap_or(true);
            let minimized = i.viewport().minimized.unwrap_or(false);
            let p_down = i.pointer.any_down();
            let active = !i.events.is_empty()
                || p_down
                || i.pointer.any_pressed()
                || i.pointer.any_released()
                || !i.raw.dropped_files.is_empty();
            (focused, minimized, p_down, active)
        });

        // Применяем изменения темы, масштаба (после отпускания мыши) и режима анимаций
        if self.s.theme != self.applied_theme {
            theme::apply_theme(ctx, self.s.theme);
            self.applied_theme = self.s.theme;
        }
        let clamped_scale = self.s.ui_scale.clamp(0.85, 1.25);
        if (clamped_scale - self.applied_ui_scale).abs() > 0.005 && !pointer_down_now {
            ctx.set_zoom_factor(clamped_scale);
            self.applied_ui_scale = clamped_scale;
        }
        if self.s.animations_enabled != self.applied_animations {
            let anims = self.s.animations_enabled;
            ctx.style_mut(|st| {
                st.animation_time = if anims { theme::ANIM_DURATION_SEC } else { 0.0 };
            });
            self.applied_animations = anims;
        }

        let pal = self.palette();
        let game_up = self.is_game_running();
        let game_pid = self.game_pid();
        let effectively_hidden = if self.main_hwnd != 0 {
            crate::tray::is_window_really_hidden(self.main_hwnd)
        } else {
            minimized
        };
        let is_hidden_now = effectively_hidden && !restored_from_tray;
        self.window_minimized.store(is_hidden_now, Ordering::Relaxed);
        let allow_timers = !is_hidden_now && !minimized;
        let tray_acted = pending_play || restored_from_tray;
        let visibility_transition =
            minimized != self.was_minimized || effectively_hidden != self.was_hidden;

        // Если окно потеряло фокус ОС, снимаем фокус с полей ввода, чтобы мигающий курсор не пробуждал рендер
        if (!focused || !allow_timers) && !restored_from_tray {
            if let Some(focused_id) = ctx.memory(|m| m.focused()) {
                ctx.memory_mut(|m| m.surrender_focus(focused_id));
            }
        }

        let cur_booster_opts = (
            self.s.auto_high_priority,
            self.s.ram_trim_on_minimize,
            self.s.boost_timer_1ms,
            self.s.boost_power_plan,
            self.s.boost_disable_cpu0,
            self.s.pause_wallpaper_on_game,
        );
        if self.last_booster_opts != cur_booster_opts {
            if let Some(ref m) = self.monitor {
                m.set_booster_options(
                    cur_booster_opts.0,
                    cur_booster_opts.1,
                    cur_booster_opts.2,
                    cur_booster_opts.3,
                    cur_booster_opts.4,
                    cur_booster_opts.5,
                );
                self.last_booster_opts = cur_booster_opts;
            }
        }
        if self.last_auto_english_layout != self.s.auto_english_layout {
            if let Some(ref m) = self.monitor {
                m.set_auto_english_layout(self.s.auto_english_layout);
            }
            self.last_auto_english_layout = self.s.auto_english_layout;
        }

        // При сворачивании окна прячем в трей без SW_HIDE (исключаем холостой спин eframe) и сбрасываем лишнюю память
        if !restored_from_tray
            && !self.was_minimized
            && minimized
            && self.restore_repaint_frames == 0
        {
            if self.code_modal.is_none() {
                self.editor_ui.shrink_caches();
                if !self.gi_editor_dirty {
                    self.gi_editor_text.shrink_to_fit();
                }
                if !self.ae_editor_dirty {
                    self.ae_editor_text.shrink_to_fit();
                }
                if !self.vid_editor_dirty {
                    self.vid_editor_text.shrink_to_fit();
                }
            }
            if self.s.minimize_to_tray && self.main_hwnd != 0 {
                crate::tray::hide_window_to_tray_ui_thread(self.main_hwnd);
                self.hidden_in_tray = true;
            }
            if self.s.ram_trim_on_minimize {
                game_booster::trim_memory();
                self.cached_ram_bytes = game_booster::current_working_set_bytes();
            }
            if let Some(ref m) = self.monitor {
                m.wake_now();
            }
        } else if !self.was_game_running && game_up {
            if self.s.ram_trim_on_minimize {
                game_booster::trim_memory();
                self.cached_ram_bytes = game_booster::current_working_set_bytes();
            }
            if let Some(ref m) = self.monitor {
                m.wake_now();
            }
        } else if (self.was_hidden && !effectively_hidden)
            || (self.was_minimized && !minimized)
            || crate::tray::should_sync_tray_restore_state(
                self.hidden_in_tray,
                effectively_hidden,
                minimized,
            )
        {
            if self.hidden_in_tray && self.main_hwnd != 0 {
                crate::tray::bring_window_to_front_ui_thread(self.main_hwnd);
                self.hidden_in_tray = false;
            } else if self.hidden_in_tray {
                self.hidden_in_tray = false;
            }
            self.restore_repaint_frames = self.restore_repaint_frames.max(4);
            ctx.request_repaint();
            ctx.request_repaint_after(Duration::from_millis(80));
            if let Some(ref m) = self.monitor {
                m.wake_now();
            }
        }
        self.was_minimized = minimized;
        self.was_hidden = effectively_hidden;
        self.was_game_running = game_up;

        if self.last_rpc_sync.0 != self.s.discord_rpc
            || self.last_rpc_sync.1 != self.s.game_path
            || self.last_rpc_sync.2 != self.s.steam_path
            || self.last_rpc_sync.3 != self.s.gameinfo.active_preset
            || self.last_rpc_sync.4 != game_up
            || self.last_rpc_sync.5 != game_pid
        {
            if let Some(ref rpc) = self.discord_rpc {
                rpc.sync(&self.s, game_up, game_pid);
                self.last_rpc_sync = (
                    self.s.discord_rpc.clone(),
                    self.s.game_path.clone(),
                    self.s.steam_path.clone(),
                    self.s.gameinfo.active_preset.clone(),
                    game_up,
                    game_pid,
                );
            }
        }

        let watcher_changed = self.last_watcher_game_up != game_up
            || self.last_watcher_key.0 != self.s.steam_path
            || self.last_watcher_key.1 != self.s.game_path
            || self.last_watcher_key.2 != self.s.gameinfo;
        if watcher_changed {
            if let Some(ref mut w) = self.gi_watcher {
                w.sync_config(&self.s, game_up);
                self.last_watcher_key = (
                    self.s.steam_path.clone(),
                    self.s.game_path.clone(),
                    self.s.gameinfo.clone(),
                );
                self.last_watcher_game_up = game_up;
            }
        }

        let mut gi_notified = false;
        if let Some(res) = self
            .gi_watcher
            .as_ref()
            .and_then(GameInfoWatcher::take_notification)
        {
            gi_notified = true;
            match res {
                Ok(report) => {
                    if report.is_patch_adaptation {
                        self.patch_banner = Some(report.message.clone());
                    }
                    self.set_status(true, report.message);
                    self.refresh_gi_state();
                }
                Err(e) => {
                    self.sfx(UiSound::Error);
                    self.set_status(false, e);
                    self.refresh_gi_state();
                }
            }
        }

        // При сворачивании окна сохраняем несохранённые настройки, но НИКОГДА не делаем ранний return;
        // (иначе eframe очистит буфер OpenGL и вызовет SwapBuffers с пустым чёрным кадром).
        let may_have_settings_delta = had_user_input
            || had_io_event
            || tray_acted
            || gi_notified
            || visibility_transition
            || self.pending_save_since.is_some()
            || !self.previews_synced;
        if effectively_hidden
            && !restored_from_tray
            && (visibility_transition || had_io_event || self.pending_save_since.is_some())
            && self.s != self.saved
        {
            let already_saving = self
                .saving_settings_snapshot
                .as_ref()
                .is_some_and(|snap| snap == &self.s);
            if !already_saving {
                self.saving_settings_snapshot = Some(self.s.clone());
                self.send_disk(DiskCmd::SaveSettings {
                    settings: Box::new(self.s.clone()),
                });
            }
        }

        if self.restore_repaint_frames > 0 {
            self.restore_repaint_frames -= 1;
            ctx.request_repaint();
            if self.restore_repaint_frames == 0 {
                ctx.request_repaint_after(Duration::from_millis(80));
            }
        }

        // Обработка перетащенных модов (.vpk)
        let dropped_paths: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        if !dropped_paths.is_empty() {
            let has_supported = dropped_paths.iter().any(|p| {
                p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("vpk"))
            });
            if has_supported || self.tab == Tab::Mods {
                if self.tab != Tab::Mods {
                    self.switch_tab(ctx, Tab::Mods);
                }
                self.sfx(UiSound::Success);
                self.send_disk(DiskCmd::InstallDroppedFiles {
                    paths: dropped_paths,
                    game_path: PathBuf::from(&self.s.game_path),
                });
            }
        }

        self.refresh_live_telemetry(ctx);

        // Таймеры пасхалок и уведомлений
        let now_inst = Instant::now();
        let mut easter_active = false;
        let mut occult_glow_t = 0.0_f32;
        if let Some(until) = self.occult_easter_until {
            if now_inst >= until {
                self.occult_easter_until = None;
                if let Some((prev_ok, prev_msg)) = self.easter_prev_status.take() {
                    self.status_ok = prev_ok;
                    self.status = prev_msg;
                }
            } else {
                let rem = until.saturating_duration_since(now_inst).as_secs_f32();
                occult_glow_t = (rem / 0.65).clamp(0.0, 1.0);
                easter_active = true;
            }
        }
        let mut midnight_glow_t = 0.0_f32;
        if let Some(until) = self.midnight_easter_until {
            if now_inst >= until {
                self.midnight_easter_until = None;
                if self.occult_easter_until.is_none() {
                    if let Some((prev_ok, prev_msg)) = self.easter_prev_status.take() {
                        self.status_ok = prev_ok;
                        self.status = prev_msg;
                    }
                }
            } else {
                let rem = until.saturating_duration_since(now_inst).as_secs_f32();
                midnight_glow_t = (rem / 0.55).clamp(0.0, 1.0);
                easter_active = true;
            }
        }
        if easter_active && allow_timers {
            ctx.request_repaint_after(Duration::from_millis(33));
        }
        if let Some(until) = self.toast_until {
            if now_inst >= until {
                self.toast_until = None;
            } else if allow_timers && focused {
                let rem = until.saturating_duration_since(now_inst);
                ctx.request_repaint_after(rem + Duration::from_millis(50));
            }
        }

        // ---- 1. Компактная левая боковая панель (180px)
        egui::SidePanel::left("tabs")
            .resizable(false)
            .exact_width(180.0)
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                let panel_rect = ui.max_rect();
                ui.painter().rect_filled(panel_rect, 0.0, theme::BG_SLATE);
                ui.painter().line_segment(
                    [
                        egui::pos2(panel_rect.right() - 1.0, panel_rect.top()),
                        egui::pos2(panel_rect.right() - 1.0, panel_rect.bottom()),
                    ],
                    egui::Stroke::new(1.0_f32, theme::BORDER_SUBTLE),
                );

                egui::Frame::NONE
                    .inner_margin(egui::Margin::symmetric(12, 14))
                    .show(ui, |ui| {
                        if theme::paint_cursed_apple_seal_compact(
                            ui,
                            self.avatar.id(),
                            &pal,
                            occult_glow_t,
                        )
                        .clicked()
                        {
                            let click_now = Instant::now();
                            self.logo_click_times.push(click_now);
                            self.logo_click_times.retain(|&t| {
                                click_now.duration_since(t) <= Duration::from_secs(3)
                            });
                            if self.logo_click_times.len() >= 7 {
                                self.logo_click_times.clear();
                                if self.easter_prev_status.is_none() {
                                    self.easter_prev_status =
                                        Some((self.status_ok, self.status.clone()));
                                }
                                let phrase = OCCULT_EASTER_PHRASES
                                    [self.occult_phrase_idx % OCCULT_EASTER_PHRASES.len()];
                                self.occult_phrase_idx = self.occult_phrase_idx.wrapping_add(1);
                                self.status_ok = true;
                                self.status = phrase.to_owned();
                                self.toast_until = Some(click_now + Duration::from_secs(3));
                                self.occult_easter_until =
                                    Some(click_now + Duration::from_secs(3));
                                self.sfx(UiSound::Success);
                                ctx.request_repaint();
                            }
                        }

                        ui.add_space(10.0);
                        let mut next_tab: Option<Tab> = None;
                        for t in Tab::ALL {
                            if theme::nav_tab_button(
                                ui,
                                self.tab == t,
                                t.icon(),
                                t.title(),
                                &pal,
                            )
                            .on_hover_text(t.tooltip())
                            .clicked()
                            {
                                next_tab = Some(t);
                            }
                            ui.add_space(6.0);
                        }
                        if let Some(t) = next_tab {
                            self.switch_tab(ctx, t);
                        }

                        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                            ui.label(theme::mono_text(
                                concat!("v", env!("CARGO_PKG_VERSION")),
                                10.5,
                                theme::TEXT_MUTED,
                            ));
                            if game_up {
                                ui.add_space(8.0);
                                if theme::crimson_button(
                                    ui,
                                    Some(Icon::Power),
                                    "Закрыть игру",
                                    egui::vec2(ui.available_width(), 28.0),
                                    true,
                                )
                                .on_hover_text("Завершить процесс Deadlock")
                                .clicked()
                                {
                                    self.sfx(UiSound::Click);
                                    match tools::kill_deadlock() {
                                        Ok(msg) => self.set_status(true, msg),
                                        Err(e) => {
                                            self.sfx(UiSound::Error);
                                            self.set_status(false, e);
                                        }
                                    }
                                }
                                ui.add_space(6.0);
                                ui.horizontal(|ui| {
                                    let (r, _) = ui.allocate_exact_size(
                                        egui::vec2(8.0, 12.0),
                                        egui::Sense::hover(),
                                    );
                                    ui.painter().circle_filled(r.center(), 3.0, theme::SOUL_TEAL);
                                    let boost_tip = match (
                                        self.is_priority_boosted(),
                                        self.is_affinity_optimized(),
                                    ) {
                                        (true, true) => "Высокий приоритет ЦП и свободное 0-е ядро активны",
                                        (true, false) => "Высокий приоритет ЦП активен для Deadlock",
                                        (false, true) => "0-е ядро освобождено от нагрузки игры",
                                        (false, false) => "Deadlock сейчас запущен",
                                    };
                                    ui.label(theme::mono_text(
                                        "В ИГРЕ",
                                        10.5,
                                        theme::SOUL_TEAL,
                                    ))
                                    .on_hover_text(boost_tip);
                                });
                            }
                        });
                    });
            });

        // ---- 2. Нижний статус-бар (ровно 1 компактная строка высотой 28px)
        egui::TopBottomPanel::bottom("status_bar")
            .exact_height(28.0)
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                let status_glow = occult_glow_t.max(midnight_glow_t * 0.85);
                ui.painter().rect_filled(rect, 0.0, theme::BG_SLATE);
                ui.painter().line_segment(
                    [egui::pos2(rect.left(), rect.top()), egui::pos2(rect.right(), rect.top())],
                    egui::Stroke::new(
                        1.0_f32 + 0.6 * status_glow,
                        theme::BORDER_SUBTLE.lerp_to_gamma(theme::SOUL_TEAL, status_glow),
                    ),
                );

                egui::Frame::NONE
                    .inner_margin(egui::Margin::symmetric(14, 4))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            // Слева: живой индикатор защиты gameinfo.gi
                            let (dot_col, ind_text, ind_tip, can_click_ind) =
                                if !self.s.gameinfo.enabled {
                                    (
                                        theme::TEXT_MUTED,
                                        "Защита gameinfo.gi: Выкл",
                                        "Автозащита отключена (включается в Настройках)",
                                        false,
                                    )
                                } else {
                                    match &self.gi_status {
                                        SyncStatus::UpToDate { active_preset, .. } => (
                                            theme::SOUL_TEAL,
                                            "Защита gameinfo.gi: Активна",
                                            active_preset.as_str(),
                                            false,
                                        ),
                                        SyncStatus::ExternalChangeDetected { .. } => (
                                            pal.accent_light,
                                            "Защита gameinfo.gi: Нужна адаптация",
                                            "Нажмите, чтобы адаптировать профиль после патча Valve",
                                            true,
                                        ),
                                        SyncStatus::GameNotFound => (
                                            theme::CRIMSON,
                                            "Защита gameinfo.gi: Папка не найдена",
                                            "Нажмите, чтобы указать папку Deadlock в Настройках",
                                            true,
                                        ),
                                    }
                                };

                            let (dot_r, _) = ui.allocate_exact_size(
                                egui::vec2(10.0, 14.0),
                                egui::Sense::hover(),
                            );
                            ui.painter().circle_filled(dot_r.center(), 3.4, dot_col);

                            let lbl_resp = ui
                                .add(
                                    egui::Label::new(
                                        RichText::new(ind_text).size(12.0).color(dot_col),
                                    )
                                    .sense(if can_click_ind {
                                        egui::Sense::click()
                                    } else {
                                        egui::Sense::hover()
                                    }),
                                )
                                .on_hover_text(ind_tip);
                            if can_click_ind && lbl_resp.hovered() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            if can_click_ind && lbl_resp.clicked() {
                                if matches!(self.gi_status, SyncStatus::GameNotFound) {
                                    self.switch_tab(ctx, Tab::Settings);
                                } else {
                                    self.check_gi_patch_now();
                                }
                            }

                            // Справа: кнопка звука + память лаунчера
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let sound_active =
                                    self.s.ui_sound_enabled && self.s.ui_sound_volume > 0.01;
                                let (snd_rect, snd_resp) = ui.allocate_exact_size(
                                    egui::vec2(24.0, 18.0),
                                    egui::Sense::click(),
                                );
                                if snd_resp.hovered() {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                                let snd_col = if sound_active {
                                    theme::TEXT_CREAM
                                } else {
                                    theme::TEXT_MUTED
                                };
                                theme::paint_icon(
                                    ui.painter(),
                                    egui::Rect::from_center_size(
                                        snd_rect.center(),
                                        egui::vec2(13.0, 13.0),
                                    ),
                                    if sound_active {
                                        Icon::VolumeOn
                                    } else {
                                        Icon::VolumeOff
                                    },
                                    snd_col,
                                    1.4,
                                );
                                if snd_resp
                                    .on_hover_text(if sound_active {
                                        "Звук интерфейса: Вкл (нажмите, чтобы выключить)"
                                    } else {
                                        "Звук интерфейса: Выкл (нажмите, чтобы включить)"
                                    })
                                    .clicked()
                                {
                                    self.s.ui_sound_enabled = !self.s.ui_sound_enabled;
                                    if self.s.ui_sound_enabled && self.s.ui_sound_volume <= 0.01 {
                                        self.s.ui_sound_volume = 0.45;
                                    }
                                    self.sfx(UiSound::Toggle);
                                }

                                ui.add_space(6.0);
                                let ram_text = game_booster::format_ram_mb(self.cached_ram_bytes);
                                let ram_resp = ui
                                    .add(
                                        egui::Label::new(theme::mono_text(
                                            &ram_text,
                                            11.5,
                                            theme::TEXT_MUTED,
                                        ))
                                        .sense(egui::Sense::click()),
                                    )
                                    .on_hover_text("Память лаунчера — нажмите, чтобы сжать");
                                if ram_resp.hovered() {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                                if ram_resp.clicked() {
                                    self.sfx(UiSound::Click);
                                    game_booster::trim_memory();
                                    self.cached_ram_bytes =
                                        game_booster::current_working_set_bytes();
                                    self.set_status(true, "Память лаунчера сжата");
                                }

                                // Центр: краткое уведомление о действии или ошибке
                                let show_toast = !self.status_ok
                                    || self.heavy_busy
                                    || easter_active
                                    || self.toast_until.is_some();
                                if show_toast && !self.status.is_empty() {
                                    ui.with_layout(
                                        egui::Layout::left_to_right(egui::Align::Center),
                                        |ui| {
                                            ui.add_space(8.0);
                                            let msg_col = if !self.status_ok {
                                                theme::CRIMSON
                                            } else if easter_active {
                                                theme::SOUL_TEAL
                                            } else {
                                                theme::TEXT_MUTED
                                            };
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(&self.status)
                                                        .size(11.5)
                                                        .color(msg_col),
                                                )
                                                .truncate(),
                                            );
                                        },
                                    );
                                }
                            });
                        });
                    });
            });

        // ---- 3. Центральная рабочая область с воздухом (24×20px)
        let now = ctx.input(|i| i.time);
        let ease_t = if self.s.animations_enabled {
            let raw_t =
                ((now - self.tab_switched_at) as f32 / theme::ANIM_DURATION_SEC).clamp(0.0, 1.0);
            if raw_t < 1.0 && allow_timers {
                ctx.request_repaint();
            }
            egui::emath::easing::quadratic_out(raw_t)
        } else {
            1.0
        };

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                let crect = ui.max_rect();
                ui.painter().rect_filled(crect, 0.0, theme::BG_NOIR);

                egui::Frame::NONE
                    .inner_margin(egui::Margin::symmetric(24, 20))
                    .show(ui, |ui| {
                        ui.set_opacity(0.28 + 0.72 * ease_t);
                        if ease_t < 0.999 {
                            ui.add_space((1.0 - ease_t) * 5.0);
                        }

                        let mut trigger_update: Option<(String, String)> = None;
                        if let Some((ref new_ver, ref download_url)) = self.update_available {
                            let label = if self.update_applying {
                                format!("Обновление до v{new_ver}…")
                            } else {
                                format!("Обновить до v{new_ver}")
                            };
                            ui.horizontal(|ui| {
                                if theme::brass_primary_button(
                                    ui,
                                    Some(Icon::Refresh),
                                    &label,
                                    egui::vec2(0.0, 28.0),
                                    !self.update_applying,
                                    &pal,
                                )
                                .clicked()
                                {
                                    trigger_update = Some((new_ver.clone(), download_url.clone()));
                                }
                            });
                            ui.add_space(10.0);
                        }
                        if let Some((ver, url)) = trigger_update {
                            self.sfx(UiSound::Click);
                            self.start_self_update(ctx, ver, url);
                        }

                        let mut dismiss_banner = false;
                        if let Some(ref banner_msg) = self.patch_banner {
                            theme::accent_banner_frame(
                                ui,
                                Color32::from_rgb(20, 34, 31),
                                theme::SOUL_TEAL,
                                |ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(banner_msg)
                                                .color(theme::SOUL_TEAL)
                                                .strong(),
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if theme::brass_secondary_button(
                                                    ui,
                                                    None,
                                                    "Скрыть",
                                                    egui::vec2(0.0, 24.0),
                                                    true,
                                                    &pal,
                                                )
                                                .clicked()
                                                {
                                                    dismiss_banner = true;
                                                }
                                            },
                                        );
                                    });
                                },
                            );
                            ui.add_space(12.0);
                        }
                        if dismiss_banner {
                            self.patch_banner = None;
                        }

                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .show(ui, |ui| match self.tab {
                                Tab::Home => self.ui_home(ui, ctx),
                                Tab::Configs => self.ui_configs(ui, ctx),
                                Tab::Mods => self.ui_mods(ui, ctx),
                                Tab::Utilities => self.ui_utilities(ui),
                                Tab::Settings => self.ui_settings(ui, ctx),
                            });
                    });
            });

        // Модальные окна поверх интерфейса
        self.ui_modals(ctx);

        // ---- Автосохранение настроек с дебаунсом 400 мс (асинхронно)
        // Не сравниваем `self.s != self.saved` на абсолютно спокойных кадрах, если не было ввода/событий.
        if !pointer_down_now {
            if may_have_settings_delta && self.s != self.saved {
                self.refresh_cached_previews();
                self.previews_synced = true;

                match plan_settings_autosave(
                    false,
                    true,
                    true,
                    &mut self.pending_save_since,
                    now,
                ) {
                    AutosaveStep::ScheduleRepaint(delay) => {
                        ctx.request_repaint_after(delay);
                    }
                    AutosaveStep::TriggerSaveNow => {
                        let already_saving = self
                            .saving_settings_snapshot
                            .as_ref()
                            .is_some_and(|snap| snap == &self.s);
                        if !already_saving {
                            self.saving_settings_snapshot = Some(self.s.clone());
                            self.send_disk(DiskCmd::SaveSettings {
                                settings: Box::new(self.s.clone()),
                            });
                        }
                    }
                    AutosaveStep::NoOp => {}
                }
            } else if may_have_settings_delta {
                self.pending_save_since = None;
                if !self.previews_synced {
                    self.refresh_cached_previews();
                    self.previews_synced = true;
                }
            }
        } else {
            self.previews_synced = false;
        }

        if self.startup_stage == StartupStage::PendingFirstFrame {
            self.startup_stage = StartupStage::SpawnDeferred;
            ctx.request_repaint();
        }

        if ctx.input(|i| i.viewport().close_requested()) {
            self.shutdown_all_services();
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.shutdown_all_services();
    }
}

// ============================================================ Вспомогательные функции

/// Назначает окну нативные иконки `ICON_BIG` и `ICON_SMALL` из `.rsrc` и возвращает `HWND` окна.
#[cfg(windows)]
fn apply_native_window_icons_from_resource() -> Option<usize> {
    use std::ffi::c_void;

    const GW_OWNER: u32 = 4;
    const IMAGE_ICON: u32 = 1;
    const LR_SHARED: u32 = 0x8000;
    const SM_CXICON: i32 = 11;
    const SM_CYICON: i32 = 12;
    const SM_CXSMICON: i32 = 49;
    const SM_CYSMICON: i32 = 50;
    const WM_SETICON: u32 = 0x0080;
    const ICON_SMALL: usize = 0;
    const ICON_BIG: usize = 1;
    const GCLP_HICON: i32 = -14;
    const GCLP_HICONSM: i32 = -34;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentThreadId() -> u32;
        fn GetModuleHandleW(lp_module_name: *const u16) -> *mut c_void;
    }
    #[link(name = "user32")]
    extern "system" {
        fn EnumThreadWindows(
            dw_thread_id: u32,
            lpfn: unsafe extern "system" fn(*mut c_void, isize) -> i32,
            l_param: isize,
        ) -> i32;
        fn IsWindowVisible(h_wnd: *mut c_void) -> i32;
        fn GetWindow(h_wnd: *mut c_void, u_cmd: u32) -> *mut c_void;
        fn GetWindowTextW(h_wnd: *mut c_void, lp_string: *mut u16, n_max_count: i32) -> i32;
        fn GetSystemMetrics(n_index: i32) -> i32;
        fn LoadImageW(
            h_inst: *mut c_void,
            name: *const u16,
            type_: u32,
            cx: i32,
            cy: i32,
            fu_load: u32,
        ) -> *mut c_void;
        fn SendMessageW(h_wnd: *mut c_void, msg: u32, w_param: usize, l_param: isize) -> isize;
        fn SetClassLongPtrW(h_wnd: *mut c_void, n_index: i32, dw_new_long: isize) -> usize;
    }

    unsafe extern "system" fn enum_cb(hwnd: *mut c_void, l_param: isize) -> i32 {
        let out = &mut *(l_param as *mut *mut c_void);
        if IsWindowVisible(hwnd) != 0 && GetWindow(hwnd, GW_OWNER).is_null() {
            let mut buf = [0u16; 256];
            let copied = GetWindowTextW(hwnd, buf.as_mut_ptr(), 256);
            if copied > 0 {
                if let Some(slice) = buf.get(..copied as usize) {
                    let title = String::from_utf16_lossy(slice);
                    if title.contains("ShaurMeaw") {
                        *out = hwnd;
                        return 0;
                    }
                }
            }
        }
        1
    }

    unsafe {
        let mut target_hwnd: *mut c_void = std::ptr::null_mut();
        EnumThreadWindows(
            GetCurrentThreadId(),
            enum_cb,
            (&raw mut target_hwnd) as isize,
        );
        if target_hwnd.is_null() {
            return None;
        }

        let h_inst = GetModuleHandleW(std::ptr::null());
        if h_inst.is_null() {
            return Some(target_hwnd as usize);
        }

        let res_id_1 = std::ptr::without_provenance::<u16>(1);
        let big_w = GetSystemMetrics(SM_CXICON).max(32);
        let big_h = GetSystemMetrics(SM_CYICON).max(32);
        let sm_w = GetSystemMetrics(SM_CXSMICON).max(16);
        let sm_h = GetSystemMetrics(SM_CYSMICON).max(16);

        let hicon_big = LoadImageW(h_inst, res_id_1, IMAGE_ICON, big_w, big_h, LR_SHARED);
        let hicon_small = LoadImageW(h_inst, res_id_1, IMAGE_ICON, sm_w, sm_h, LR_SHARED);

        if !hicon_big.is_null() {
            SendMessageW(target_hwnd, WM_SETICON, ICON_BIG, hicon_big as isize);
            SetClassLongPtrW(target_hwnd, GCLP_HICON, hicon_big as isize);
        }
        if !hicon_small.is_null() {
            SendMessageW(target_hwnd, WM_SETICON, ICON_SMALL, hicon_small as isize);
            SetClassLongPtrW(target_hwnd, GCLP_HICONSM, hicon_small as isize);
        }

        Some(target_hwnd as usize)
    }
}

#[cfg(not(windows))]
fn apply_native_window_icons_from_resource() -> Option<usize> {
    None
}


fn is_midnight_hunt_time(hour: u16, minute: u16) -> bool {
    hour < 4 || (hour == 4 && minute == 0)
}

fn is_midnight_hunt_now() -> bool {
    #[cfg(windows)]
    {
        #[repr(C)]
        #[derive(Default)]
        struct SystemTime {
            year: u16,
            month: u16,
            day_of_week: u16,
            day: u16,
            hour: u16,
            minute: u16,
            second: u16,
            milliseconds: u16,
        }

        #[link(name = "kernel32")]
        extern "system" {
            fn GetLocalTime(lp_system_time: *mut SystemTime);
        }

        let mut st = SystemTime::default();
        unsafe { GetLocalTime(&mut st) };
        is_midnight_hunt_time(st.hour, st.minute)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn test_setup_style_loads_windows_fonts_and_emojis() {
        let ctx = egui::Context::default();
        theme::setup_fonts_and_style(&ctx, Theme::ShaurMeaw);

        let mut prop_width = 0.0f32;
        let mut mono_width = 0.0f32;
        let mut serif_width = 0.0f32;
        let mut symbols_width = 0.0f32;
        let _ = ctx.run(Default::default(), |ctx| {
            ctx.fonts(|f| {
                prop_width = f
                    .layout_no_wrap(
                        "Оккультный нуар ShaurMeaw".to_owned(),
                        egui::FontId::proportional(14.5),
                        theme::TEXT_CREAM,
                    )
                    .size()
                    .x;
                symbols_width = f
                    .layout_no_wrap(
                        "«»×—•…→∞─◆".to_owned(),
                        egui::FontId::proportional(14.5),
                        theme::TEXT_CREAM,
                    )
                    .size()
                    .x;
                mono_width = f
                    .layout_no_wrap(
                        "// Комментарий gameinfo.gi".to_owned(),
                        egui::FontId::monospace(13.0),
                        theme::TEXT_CREAM,
                    )
                    .size()
                    .x;
                serif_width = f
                    .layout_no_wrap(
                        "SHAURMEAW • ПРОФИЛИ".to_owned(),
                        egui::FontId::new(15.0, theme::serif_family()),
                        theme::BRASS_LIGHT,
                    )
                    .size()
                    .x;
            });
        });

        assert!(prop_width > 0.0, "Пропорциональный шрифт должен рисовать текст");
        assert!(symbols_width > 0.0, "Пропорциональный шрифт должен рисовать спецсимволы интерфейса");
        assert!(mono_width > 0.0, "Моноширинный шрифт должен рисовать кириллицу");
        assert!(serif_width > 0.0, "Шрифт с засечками Art Deco должен рисовать заголовки");
    }

    #[test]
    fn test_midnight_hunt_boundaries() {
        assert!(is_midnight_hunt_time(0, 0));
        assert!(is_midnight_hunt_time(2, 36));
        assert!(is_midnight_hunt_time(3, 59));
        assert!(is_midnight_hunt_time(4, 0));
        assert!(!is_midnight_hunt_time(4, 1));
        assert!(!is_midnight_hunt_time(12, 0));
        assert!(!is_midnight_hunt_time(23, 59));
    }

    #[test]
    fn test_autosave_debounce_intermediate_repaint_reschedules_and_flush_saves() {
        let mut pending_since: Option<f64> = None;

        // Кадр 1 (t = 10.00): первичное изменение запускает таймер дебаунса
        assert_eq!(
            plan_settings_autosave(false, true, true, &mut pending_since, 10.00),
            AutosaveStep::ScheduleRepaint(Duration::from_millis(420))
        );
        assert_eq!(pending_since, Some(10.00));

        // Кадр 2 (t = 10.10): промежуточный перерендер на 100 мс не должен терять таймер
        let step_mid = plan_settings_autosave(false, true, true, &mut pending_since, 10.10);
        match step_mid {
            AutosaveStep::ScheduleRepaint(delay) => {
                assert!(
                    delay >= Duration::from_millis(50) && delay <= Duration::from_millis(330),
                    "ожидалась перепланировка остатка дебаунса, получено: {delay:?}"
                );
            }
            other => panic!("промежуточный перерендер потерял таймер автосохранения: {other:?}"),
        }

        // Кадр 3 (t = 10.42): дебаунс истёк -> сохраняем
        assert_eq!(
            plan_settings_autosave(false, true, true, &mut pending_since, 10.42),
            AutosaveStep::TriggerSaveNow
        );

        // Выход до истечения дебаунса -> синхронный флаш в temp_dir
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("shaurmeaw_autosave_flush_{nanos}"));
        let cfg_path = tmp_dir.join("settings.json");

        let saved_initial = Settings::default();
        let mut saved = saved_initial.clone();
        let mut current = saved_initial;
        current.fps_max = 180;
        let mut snap = Some(current.clone());

        let flushed = flush_unsaved_settings_with(
            &current,
            &mut saved,
            &mut pending_since,
            &mut snap,
            |s| Settings::save_to_path(&cfg_path, s),
        )
        .expect("синхронный сброс должен успешно сохраниться");

        assert!(flushed);
        assert_eq!(saved.fps_max, 180);
        assert_eq!(pending_since, None);
        assert_eq!(snap, None);
        let loaded = Settings::load_from_path(&cfg_path).expect("settings.json должен читаться");
        assert_eq!(loaded.fps_max, 180);

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
