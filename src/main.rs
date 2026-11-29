// В release-сборке не показываем чёрное окно консоли
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod app_cache;
mod autoexec_presets;
mod config_editor;
mod config_gen;
mod discord_rpc;
mod embedded;
mod fs_safe;
mod game_booster;
mod gameinfo_presets;
mod gameinfo_sync;
mod launcher;
mod map_timers;
mod pc_optimizer;
mod security;
mod settings;
mod sfx;
mod single_instance;
mod steam;
mod theme;
mod tools;
mod tray;
mod updater;
mod video_presets;
mod win32_util;
mod win_http;

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

const _: (log::LevelFilter, tracing::level_filters::LevelFilter) = (
    log::STATIC_MAX_LEVEL,
    tracing::level_filters::STATIC_MAX_LEVEL,
);

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use eframe::egui;

static SILENT_MODE: AtomicBool = AtomicBool::new(false);

fn write_crash_log(text: &str) -> Option<PathBuf> {
    let stamp = gameinfo_presets::format_timestamp_now();
    let payload = format!(
        "[{stamp}] ShaurMeaw v{} ({} / {})\r\n{}\r\n----------------------------------------\r\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        text.trim()
    );

    let candidates = [
        settings::Settings::crash_log_path(),
        std::env::temp_dir().join("ShaurMeaw_crash.log"),
    ];
    for path in candidates {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let existing_bytes = fs::read(&path).unwrap_or_default();
        let kept_bytes = if existing_bytes.len() > 64 * 1024 {
            let start = existing_bytes.len().saturating_sub(32 * 1024);
            let tail = existing_bytes.get(start..).unwrap_or(&[]);
            if let Some(nl) = tail.iter().position(|&b| b == b'\n') {
                tail.get(nl + 1..).unwrap_or(tail)
            } else {
                tail
            }
        } else {
            existing_bytes.as_slice()
        };
        let mut combined = String::from_utf8_lossy(kept_bytes).into_owned();
        combined.push_str(&payload);
        if fs_safe::atomic_write_with_retry(&path, combined.as_bytes()).is_ok() {
            return Some(path);
        }
    }
    None
}

fn show_error_dialog(message: &str) {
    if SILENT_MODE.load(Ordering::Relaxed) {
        return;
    }
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title("ShaurMeaw — ошибка запуска")
        .set_description(message)
        .set_buttons(rfd::MessageButtons::Ok)
        .show();
}

fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_owned()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "Неизвестная ошибка выполнения".to_owned()
        };

        let location = info
            .location()
            .map(|l| format!("{}:{}", l.file(), l.line()))
            .unwrap_or_else(|| "неизвестное место".to_owned());

        let log_body = format!("Критическая ошибка ({location}): {payload}");
        let log_path = write_crash_log(&log_body);

        let mut user_msg = format!(
            "Произошла критическая ошибка приложения:\n{payload}\n({location})\n\nПопробуйте запустить ShaurMeaw.exe --software или обновить драйвер видеокарты."
        );
        if let Some(p) = log_path {
            user_msg.push_str(&format!("\n\nЛог ошибки сохранён:\n{}", p.display()));
        }
        show_error_dialog(&user_msg);
    }));
}

fn fit_window_to_work_area(work_w: f32, work_h: f32) -> [f32; 2] {
    if work_w <= 100.0 || work_h <= 100.0 {
        return [1024.0, 680.0];
    }
    let w = (work_w * 0.92).clamp(640.0, 1080.0).min(work_w);
    let h = (work_h * 0.90).clamp(440.0, 720.0).min(work_h);
    [w, h]
}

fn initial_window_size() -> [f32; 2] {
    #[cfg(windows)]
    {
        use std::ffi::c_void;

        #[repr(C)]
        #[derive(Default)]
        struct WinRect {
            left: i32,
            top: i32,
            right: i32,
            bottom: i32,
        }

        const SPI_GETWORKAREA: u32 = 0x0030;
        const LOGPIXELSX: i32 = 88;

        #[link(name = "user32")]
        extern "system" {
            fn SystemParametersInfoW(
                ui_action: u32,
                ui_param: u32,
                pv_param: *mut c_void,
                f_win_ini: u32,
            ) -> i32;
            fn GetDC(h_wnd: *mut c_void) -> *mut c_void;
            fn ReleaseDC(h_wnd: *mut c_void, h_dc: *mut c_void) -> i32;
        }
        #[link(name = "gdi32")]
        extern "system" {
            fn GetDeviceCaps(hdc: *mut c_void, index: i32) -> i32;
        }

        unsafe {
            let mut rect = WinRect::default();
            if SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                std::ptr::from_mut(&mut rect).cast::<c_void>(),
                0,
            ) != 0
            {
                let hdc = GetDC(std::ptr::null_mut());
                let dpi = if !hdc.is_null() {
                    let raw = GetDeviceCaps(hdc, LOGPIXELSX);
                    ReleaseDC(std::ptr::null_mut(), hdc);
                    if raw >= 72 {
                        raw as f32
                    } else {
                        96.0
                    }
                } else {
                    96.0
                };
                let scale = dpi / 96.0;
                let work_w = (rect.right - rect.left) as f32 / scale;
                let work_h = (rect.bottom - rect.top) as f32 / scale;
                return fit_window_to_work_area(work_w, work_h);
            }
        }
    }

    fit_window_to_work_area(0.0, 0.0)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RendererMode {
    GlowHw,
    GlowGl120,
    GlowSw,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct RendererAttempt {
    label: &'static str,
    mode: RendererMode,
}

fn renderer_plan_from_args<'a>(args: impl Iterator<Item = &'a str>) -> Vec<RendererAttempt> {
    let mut software = false;
    let mut gl120 = false;

    for arg in args {
        match arg {
            "--software" => software = true,
            "--gl120" => gl120 = true,
            _ => {}
        }
    }

    let glow_hw = RendererAttempt {
        label: "OpenGL (аппаратный)",
        mode: RendererMode::GlowHw,
    };
    let glow_120 = RendererAttempt {
        label: "OpenGL (совместимый Gl120)",
        mode: RendererMode::GlowGl120,
    };
    let glow_sw = RendererAttempt {
        label: "OpenGL (программный)",
        mode: RendererMode::GlowSw,
    };

    if software {
        vec![glow_sw, glow_120, glow_hw]
    } else if gl120 {
        vec![glow_120, glow_hw, glow_sw]
    } else {
        vec![glow_hw, glow_120, glow_sw]
    }
}

fn renderer_plan() -> Vec<RendererAttempt> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    renderer_plan_from_args(args.iter().map(String::as_str))
}

fn load_and_resolve_settings() -> settings::Settings {
    let mut s = settings::Settings::load();

    if !steam::is_valid_steam_dir(Path::new(&s.steam_path)) {
        if let Some(p) = steam::find_steam_path() {
            s.steam_path = p.display().to_string();
        }
    }
    if !steam::is_valid_game_dir(Path::new(&s.game_path)) {
        let steam_hint = Path::new(&s.steam_path);
        let hint = (!s.steam_path.trim().is_empty() && steam_hint.exists()).then_some(steam_hint);
        if let Some(g) = steam::find_deadlock_anywhere(hint) {
            s.game_path = g.display().to_string();
            if !steam::is_valid_steam_dir(Path::new(&s.steam_path)) {
                if let Some(inferred) = steam::infer_steam_from_game(&g) {
                    s.steam_path = inferred.display().to_string();
                }
            }
        }
    }
    s
}

pub(crate) fn dll_search_order_flags() -> u32 {
    // LOAD_LIBRARY_SEARCH_DEFAULT_DIRS (0x1000) = APPLICATION_DIR | USER_DIRS | SYSTEM32:
    // полностью исключает CWD и %PATH%, не блокируя легитимные AddDllDirectory у Shell/OpenGL/WinMM.
    0x0000_1000
}

fn harden_dll_search_order() {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        extern "system" {
            fn SetDllDirectoryW(lp_path_name: *const u16) -> i32;
        }
        let empty: [u16; 1] = [0];
        unsafe {
            let _ = SetDllDirectoryW(empty.as_ptr());
        }
        if let Some(k32) = win32_util::LoadedModule::load_system32("kernel32.dll") {
            if let Some(proc_ptr) = k32.get_proc(b"SetDefaultDllDirectories\0") {
                type SetDefaultDllDirectoriesFn = unsafe extern "system" fn(u32) -> i32;
                let set_default = unsafe {
                    std::mem::transmute::<*const std::ffi::c_void, SetDefaultDllDirectoriesFn>(
                        proc_ptr,
                    )
                };
                unsafe {
                    let _ = set_default(dll_search_order_flags());
                }
            }
        }
    }
}

const POST_UPDATE_GUARD_MAX_ATTEMPTS: usize = 150;
const POST_UPDATE_GUARD_STEP_MS: u64 = 100;
const POST_UPDATE_WAIT_PARENT_MS: u32 = 12_000;

fn parse_post_update_wait_pid<'a>(args: impl Iterator<Item = &'a str>) -> (bool, Option<u32>) {
    let mut is_post = false;
    let mut wait_pid: Option<u32> = None;
    let mut expect_pid = false;

    for arg in args {
        if expect_pid {
            expect_pid = false;
            if let Ok(pid) = arg.trim().parse::<u32>() {
                if pid > 0 {
                    wait_pid = Some(pid);
                }
            }
            continue;
        }
        if arg == "--post-update" {
            is_post = true;
        } else if arg == "--wait-pid" {
            expect_pid = true;
        } else if let Some(val) = arg.strip_prefix("--wait-pid=") {
            if let Ok(pid) = val.trim().parse::<u32>() {
                if pid > 0 {
                    wait_pid = Some(pid);
                }
            }
        }
    }

    (is_post, wait_pid)
}

fn acquire_post_update_guard_with<T, W, A, S>(
    is_post_update: bool,
    wait_pid: Option<u32>,
    mut wait_parent: W,
    mut try_acquire: A,
    mut sleep_step: S,
) -> Option<T>
where
    W: FnMut(u32),
    A: FnMut() -> Option<T>,
    S: FnMut(std::time::Duration),
{
    let mut guard = try_acquire();
    if guard.is_none() && is_post_update {
        if let Some(pid) = wait_pid {
            wait_parent(pid);
            guard = try_acquire();
        }
        if guard.is_none() {
            for _ in 0..POST_UPDATE_GUARD_MAX_ATTEMPTS {
                sleep_step(std::time::Duration::from_millis(POST_UPDATE_GUARD_STEP_MS));
                guard = try_acquire();
                if guard.is_some() {
                    break;
                }
            }
        }
    }
    guard
}

fn format_startup_graphics_error(errors: &[String], log_path: Option<&Path>) -> String {
    let details = errors.join("\n");
    let has_sw_or_shader_err = errors.iter().any(|e| {
        let low = e.to_ascii_lowercase();
        e.contains("программный")
            || low.contains("opengl 1.1")
            || low.contains("shader")
            || low.contains("glsl")
            || low.contains("gdi")
            || low.contains("wgl")
            || low.contains("pixel format")
    });

    let mut msg = format!(
        "Не удалось открыть окно ShaurMeaw ни через один графический режим (OpenGL / Gl120 / программный):\n\n{details}"
    );
    if has_sw_or_shader_err {
        msg.push_str(
            "\n\nПричина: системный рендер Microsoft GDI Generic в Windows поддерживает только OpenGL 1.1 без видеодрайвера и не может компилировать шейдеры современного интерфейса (OpenGL 2.0+ / GLSL).",
        );
    }
    msg.push_str(
        "\n\nРекомендации:\n1. Установите или обновите драйвер видеокарты (NVIDIA / AMD / Intel) для аппаратного OpenGL 2.0+.\n2. Попробуйте запуск с ключом: ShaurMeaw.exe --gl120 (или --software при наличии программного OpenGL-рендера).",
    );
    if let Some(p) = log_path {
        msg.push_str(&format!("\n\nПодробный лог:\n{}", p.display()));
    }
    msg
}

const SINGLE_INSTANCE_MUTEX: &str = "Local\\ShaurMeaw_DeadlockLauncher_SingleInstance_v1";

fn validate_cli_play_paths_flags(
    mode: settings::LaunchMode,
    steam_ok: bool,
    game_ok: bool,
) -> Result<(), String> {
    if !game_ok {
        return Err(
            "Папка Deadlock не найдена или не содержит исполняемый файл игры.\nОткройте лаунчер и укажите правильный путь во вкладке «Пути»."
                .to_owned(),
        );
    }
    if mode == settings::LaunchMode::Steam && !steam_ok {
        return Err(
            "Папка Steam не найдена или невалидна для режима запуска через Steam.\nОткройте лаунчер и укажите путь во вкладке «Пути»."
                .to_owned(),
        );
    }
    Ok(())
}

fn validate_cli_play_paths(s: &settings::Settings) -> Result<(), String> {
    let steam_ok = !s.steam_path.trim().is_empty() && steam::is_valid_steam_dir(Path::new(&s.steam_path));
    let game_ok = !s.game_path.trim().is_empty() && steam::is_valid_game_dir(Path::new(&s.game_path));
    validate_cli_play_paths_flags(s.launch_mode, steam_ok, game_ok)
}

fn main() {
    harden_dll_search_order();
    install_panic_hook();

    if std::env::args().any(|a| a == "--sync-gameinfo") {
        if !single_instance::SingleInstanceGuard::is_active(SINGLE_INSTANCE_MUTEX) {
            updater::cleanup_old_binary();
        }
        SILENT_MODE.store(true, Ordering::Relaxed);
        gameinfo_presets::ensure_default_presets();
        let s = load_and_resolve_settings();
        let _ = gameinfo_sync::check_and_adapt_if_patched(&s);
        return;
    }

    if std::env::args().any(|a| a == "--play") {
        if !single_instance::SingleInstanceGuard::is_active(SINGLE_INSTANCE_MUTEX) {
            updater::cleanup_old_binary();
        }
        let s = load_and_resolve_settings();
        if let Err(e) = validate_cli_play_paths(&s) {
            show_error_dialog(&e);
            std::process::exit(1);
        }
        if s.discord_rpc.enabled && s.discord_rpc.auto_condebug && !tools::is_steam_running() {
            let _ = steam::patch_localconfigs_with_condebug(Path::new(&s.steam_path));
        }

        if s.gameinfo.enabled && s.gameinfo.rebuild_before_launch {
            gameinfo_presets::ensure_default_presets();
            if let Err(e) = gameinfo_sync::check_and_adapt_if_patched(&s) {
                show_error_dialog(&e);
                std::process::exit(1);
            }
        }
        if s.write_autoexec_on_launch {
            autoexec_presets::ensure_default_presets();
            if let Err(e) = launcher::write_autoexec(&s) {
                show_error_dialog(&e);
                std::process::exit(1);
            }
        }
        if s.write_video_on_launch {
            video_presets::ensure_default_presets();
            if let Err(e) = video_presets::apply_video_preset(&s, &s.video_preset) {
                show_error_dialog(&e);
                std::process::exit(1);
            }
        }
        if s.auto_clean_console_log {
            let clog = game_booster::console_log_path(Path::new(&s.game_path));
            let _ = game_booster::clean_console_log_if_oversized(
                &clog,
                game_booster::CONSOLE_LOG_MAX_BYTES,
                tools::is_deadlock_running(),
            );
        }
        if let Err(e) = launcher::launch(&s) {
            show_error_dialog(&e);
            std::process::exit(1);
        }
        return;
    }

    let (is_post_update, wait_pid) =
        parse_post_update_wait_pid(std::env::args().skip(1).collect::<Vec<_>>().iter().map(String::as_str));
    let single_guard = acquire_post_update_guard_with(
        is_post_update,
        wait_pid,
        |pid| {
            #[cfg(windows)]
            {
                let _ = win32_util::wait_pid_exit(pid, POST_UPDATE_WAIT_PARENT_MS);
            }
            #[cfg(not(windows))]
            {
                let _ = pid;
            }
        },
        || single_instance::SingleInstanceGuard::acquire(SINGLE_INSTANCE_MUTEX),
        std::thread::sleep,
    );
    let _single_instance = match single_guard {
        Some(guard) => guard,
        None => {
            single_instance::focus_existing_window("ShaurMeaw — Deadlock Launcher", "ShaurMeaw");
            return;
        }
    };

    let mut initial_settings = Some(settings::Settings::load());

    let icon = egui::IconData {
        rgba: embedded::icon_128_rgba(),
        width: 128,
        height: 128,
    };

    let win_size = initial_window_size();
    let plan = renderer_plan();
    let mut errors = Vec::new();
    let mut icon_opt = Some(icon);

    for (idx, attempt) in plan.iter().enumerate() {
        let mut viewport = egui::ViewportBuilder::default()
            .with_title("ShaurMeaw — Deadlock Launcher")
            .with_inner_size(win_size)
            .with_min_inner_size([640.0, 440.0]);
        let next_icon = if idx + 1 == plan.len() {
            icon_opt.take()
        } else {
            icon_opt.clone()
        };
        if let Some(ic) = next_icon {
            viewport = viewport.with_icon(ic);
        }

        let mut options = eframe::NativeOptions {
            viewport,
            centered: true,
            multisampling: 0,
            depth_buffer: 0,
            stencil_buffer: 0,
            dithering: false,
            run_and_return: true,
            ..Default::default()
        };

        match attempt.mode {
            RendererMode::GlowHw => {
                options.renderer = eframe::Renderer::Glow;
                options.hardware_acceleration = eframe::HardwareAcceleration::Preferred;
                options.shader_version = None;
            }
            RendererMode::GlowGl120 => {
                options.renderer = eframe::Renderer::Glow;
                options.hardware_acceleration = eframe::HardwareAcceleration::Preferred;
                options.shader_version = Some(eframe::egui_glow::ShaderVersion::Gl120);
            }
            RendererMode::GlowSw => {
                options.renderer = eframe::Renderer::Glow;
                options.hardware_acceleration = eframe::HardwareAcceleration::Off;
                options.shader_version = None;
            }
        }

        let mut preloaded = initial_settings.take();
        match eframe::run_native(
            "ShaurMeaw",
            options,
            Box::new(move |cc| {
                let s = preloaded.take().unwrap_or_else(settings::Settings::load);
                Ok(Box::new(app::LauncherApp::new(cc, s)))
            }),
        ) {
            Ok(()) => {
                drop(_single_instance);
                return;
            }
            Err(e) => errors.push(format!("{}: {e}", attempt.label)),
        }
    }

    let details = errors.join("\n");
    let log_path = write_crash_log(&format!(
        "Не удалось инициализировать ни один графический бэкенд:\n{details}"
    ));

    let msg = format_startup_graphics_error(&errors, log_path.as_deref());
    show_error_dialog(&msg);
    std::process::exit(1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_fit_window_to_work_area_laptop_and_desktop() {
        assert_eq!(fit_window_to_work_area(1920.0, 1040.0), [1080.0, 720.0]);
        assert_eq!(fit_window_to_work_area(1366.0, 728.0), [1080.0, 728.0 * 0.90]);
        assert_eq!(fit_window_to_work_area(1092.0, 582.0), [1004.64, 582.0 * 0.90]);
        assert_eq!(fit_window_to_work_area(910.0, 480.0), [837.2, 440.0]);
        assert_eq!(fit_window_to_work_area(0.0, 0.0), [1024.0, 680.0]);
    }

    #[test]
    fn test_renderer_plan_order_for_flags() {
        let def: Vec<_> = renderer_plan_from_args(std::iter::empty())
            .into_iter()
            .map(|a| a.mode)
            .collect();
        assert_eq!(
            def,
            vec![
                RendererMode::GlowHw,
                RendererMode::GlowGl120,
                RendererMode::GlowSw,
            ]
        );

        let sw: Vec<_> = renderer_plan_from_args(["--software"].into_iter())
            .into_iter()
            .map(|a| a.mode)
            .collect();
        assert_eq!(
            sw,
            vec![
                RendererMode::GlowSw,
                RendererMode::GlowGl120,
                RendererMode::GlowHw,
            ]
        );

        let gl120: Vec<_> = renderer_plan_from_args(["--gl120"].into_iter())
            .into_iter()
            .map(|a| a.mode)
            .collect();
        assert_eq!(
            gl120,
            vec![
                RendererMode::GlowGl120,
                RendererMode::GlowHw,
                RendererMode::GlowSw,
            ]
        );
    }

    #[test]
    fn test_parse_post_update_wait_pid_and_extended_retry_cycle() {
        assert_eq!(
            parse_post_update_wait_pid(["--post-update", "--wait-pid", "9876"].into_iter()),
            (true, Some(9876))
        );
        assert_eq!(
            parse_post_update_wait_pid(["--post-update", "--wait-pid=4321"].into_iter()),
            (true, Some(4321))
        );
        assert_eq!(
            parse_post_update_wait_pid(["--post-update", "--wait-pid", "0"].into_iter()),
            (true, None)
        );
        assert_eq!(
            parse_post_update_wait_pid(["--wait-pid", "abc", "--post-update"].into_iter()),
            (true, None)
        );

        let mut waited_for: Option<u32> = None;
        let mut attempts = 0usize;
        let guard = acquire_post_update_guard_with(
            true,
            Some(9876),
            |pid| {
                waited_for = Some(pid);
            },
            || {
                attempts += 1;
                (attempts >= 50).then_some(())
            },
            |_| {},
        );
        assert_eq!(waited_for, Some(9876));
        assert!(guard.is_some(), "post-update должен дождаться освобождения мьютекса > 3с");
    }

    #[test]
    fn test_startup_graphics_error_explains_gdi_opengl_11_on_software_failure() {
        let errs = vec![
            "OpenGL (аппаратный): pixel format error".to_owned(),
            "OpenGL (совместимый Gl120): WGL failed".to_owned(),
            "OpenGL (программный): OpenGL 1.1 is not supported for shaders".to_owned(),
        ];
        let msg = format_startup_graphics_error(&errs, None);
        assert!(
            msg.contains("OpenGL 1.1") && msg.contains("GDI"),
            "сообщение должно объяснять системный Microsoft GDI OpenGL 1.1: {msg}"
        );
        assert!(msg.contains("драйвер"));
    }

    #[test]
    fn test_validate_cli_play_paths_rejects_missing_game_or_steam() {
        assert!(validate_cli_play_paths_flags(settings::LaunchMode::Steam, false, false).is_err());
        assert!(validate_cli_play_paths_flags(settings::LaunchMode::Steam, false, true).is_err());
        assert!(validate_cli_play_paths_flags(settings::LaunchMode::Steam, true, false).is_err());
        assert!(validate_cli_play_paths_flags(settings::LaunchMode::Steam, true, true).is_ok());

        assert!(validate_cli_play_paths_flags(settings::LaunchMode::Direct, false, false).is_err());
        assert!(validate_cli_play_paths_flags(settings::LaunchMode::Direct, false, true).is_ok());
    }

    #[test]
    fn test_dll_search_order_flags_use_default_dirs_without_cwd() {
        let flags = dll_search_order_flags();
        assert_eq!(
            flags, 0x0000_1000,
            "должен использоваться LOAD_LIBRARY_SEARCH_DEFAULT_DIRS (0x1000) без CWD/%PATH%"
        );
        #[cfg(windows)]
        {
            let k32 = crate::win32_util::LoadedModule::load_system32("kernel32.dll")
                .expect("kernel32.dll должна загружаться из System32");
            assert!(
                k32.get_proc(b"SetDefaultDllDirectories\0").is_some(),
                "SetDefaultDllDirectories должна резолвиться из kernel32.dll"
            );
            harden_dll_search_order();
            assert!(
                crate::win32_util::LoadedModule::load_system32("opengl32.dll").is_some(),
                "opengl32.dll должен загружаться при активном SetDefaultDllDirectories(0x1000)"
            );
            assert!(
                crate::win32_util::LoadedModule::load_system32("winmm.dll").is_some(),
                "winmm.dll должен загружаться при активном SetDefaultDllDirectories(0x1000)"
            );
        }
    }
}
