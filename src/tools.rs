//! Утилиты: мониторинг процессов Steam/Deadlock, очистка кэша/дампов, бэкап и профили.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use crate::game_booster::{self, WinEvent};
use crate::settings::Settings;
use crate::steam;

/// Возвращает корневую папку Windows (`%SystemRoot%` / `%WINDIR%`), обычно `C:\Windows` или `E:\Windows`.
pub fn windows_root() -> PathBuf {
    for var in ["SystemRoot", "WINDIR"] {
        if let Ok(val) = std::env::var(var) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed);
            }
        }
    }
    PathBuf::from(r"C:\Windows")
}

/// Возвращает полный путь к утилите в корне Windows (например, `explorer.exe`).
pub fn windir_exe(name: &str) -> PathBuf {
    let candidate = windows_root().join(name);
    if candidate.is_file() {
        candidate
    } else {
        PathBuf::from(name)
    }
}

/// Фоновый мониторинг запущенных процессов Steam и Deadlock (`deadlock.exe` + fallback `project8.exe`).
pub struct ProcessMonitor {
    steam_running: Arc<AtomicBool>,
    game_running: Arc<AtomicBool>,
    game_pid: Arc<AtomicU32>,
    boosted_pid: Arc<AtomicU32>,
    affinity_pid: Arc<AtomicU32>,
    auto_high_priority: Arc<AtomicBool>,
    ram_trim_on_game: Arc<AtomicBool>,
    boost_timer_1ms: Arc<AtomicBool>,
    boost_power_plan: Arc<AtomicBool>,
    boost_disable_cpu0: Arc<AtomicBool>,
    pause_wallpaper: Arc<AtomicBool>,
    auto_english_layout: Arc<AtomicBool>,
    shutdown: Arc<AtomicBool>,
    wake: Option<Arc<WinEvent>>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl ProcessMonitor {
    pub fn spawn(
        ctx: eframe::egui::Context,
        initial: &Settings,
        window_minimized: Arc<AtomicBool>,
        game_running: Arc<AtomicBool>,
        extra_wakes: Vec<Arc<WinEvent>>,
    ) -> Self {
        let steam_running = Arc::new(AtomicBool::new(false));
        let game_pid = Arc::new(AtomicU32::new(0));
        let boosted_pid = Arc::new(AtomicU32::new(0));
        let affinity_pid = Arc::new(AtomicU32::new(0));
        let auto_high_priority = Arc::new(AtomicBool::new(initial.auto_high_priority));
        let ram_trim_on_game = Arc::new(AtomicBool::new(initial.ram_trim_on_minimize));
        let boost_timer_1ms = Arc::new(AtomicBool::new(initial.boost_timer_1ms));
        let boost_power_plan = Arc::new(AtomicBool::new(initial.boost_power_plan));
        let boost_disable_cpu0 = Arc::new(AtomicBool::new(initial.boost_disable_cpu0));
        let pause_wallpaper = Arc::new(AtomicBool::new(initial.pause_wallpaper_on_game));
        let auto_english_layout = Arc::new(AtomicBool::new(initial.auto_english_layout));
        let shutdown = Arc::new(AtomicBool::new(false));
        let wake = WinEvent::new().map(Arc::new);

        let s_flag = Arc::clone(&steam_running);
        let g_flag = Arc::clone(&game_running);
        let pid_flag = Arc::clone(&game_pid);
        let boost_flag = Arc::clone(&boosted_pid);
        let affinity_flag = Arc::clone(&affinity_pid);
        let prio_flag = Arc::clone(&auto_high_priority);
        let trim_flag = Arc::clone(&ram_trim_on_game);
        let timer_flag = Arc::clone(&boost_timer_1ms);
        let power_flag = Arc::clone(&boost_power_plan);
        let cpu0_flag = Arc::clone(&boost_disable_cpu0);
        let wp_flag = Arc::clone(&pause_wallpaper);
        let en_flag = Arc::clone(&auto_english_layout);
        let min_flag = Arc::clone(&window_minimized);
        let stop_flag = Arc::clone(&shutdown);
        let wake_bg = wake.as_ref().map(Arc::clone);

        let worker = std::thread::Builder::new()
            .name("shaurmeaw-procs".to_owned())
            .stack_size(512 * 1024)
            .spawn(move || {
                let mut prev_steam = false;
                let mut prev_game = false;
                let mut cached_steam_ident: Option<crate::win32_util::ProcessIdentity> = None;
                let mut cached_game_ident: Option<crate::win32_util::ProcessIdentity> = None;
                let mut last_steam_rescan = Instant::now() - Duration::from_secs(10);
                let mut last_boosted_pid = 0u32;
                let mut last_affinity_pid = 0u32;
                let mut layout_switched_pid = 0u32;
                let mut session_boost = crate::pc_optimizer::GameSessionBoost::new();

                loop {
                    if stop_flag.load(Ordering::Relaxed) {
                        if last_affinity_pid != 0 {
                            let _ = game_booster::restore_process_affinity(last_affinity_pid);
                        }
                        let _ = game_booster::restore_launcher_priority();
                        session_boost.restore_all();
                        break;
                    }

                    let (steam, pid_opt) = check_pids_or_scan(
                        &mut cached_steam_ident,
                        &mut cached_game_ident,
                        &mut last_steam_rescan,
                    );
                    let game = pid_opt.is_some();
                    let pid = pid_opt.unwrap_or(0);
                    let want_boost = prio_flag.load(Ordering::Relaxed);
                    let want_timer = timer_flag.load(Ordering::Relaxed);
                    let want_power = power_flag.load(Ordering::Relaxed);
                    let want_no_cpu0 = cpu0_flag.load(Ordering::Relaxed);
                    let want_wp = wp_flag.load(Ordering::Relaxed);

                    let mut boost_changed = false;
                    if pid == 0 {
                        layout_switched_pid = 0;
                        if last_boosted_pid != 0
                            || last_affinity_pid != 0
                            || game_booster::is_launcher_throttled()
                            || session_boost.is_any_active()
                        {
                            last_boosted_pid = 0;
                            last_affinity_pid = 0;
                            boost_flag.store(0, Ordering::Relaxed);
                            affinity_flag.store(0, Ordering::Relaxed);
                            let _ = game_booster::restore_launcher_priority();
                            session_boost.restore_all();
                            boost_changed = true;
                        }
                    } else {
                        if want_boost {
                            if pid != last_boosted_pid && game_booster::set_process_high_priority(pid)
                            {
                                last_boosted_pid = pid;
                                boost_flag.store(pid, Ordering::Relaxed);
                                game_booster::set_launcher_low_priority();
                                boost_changed = true;
                            } else if last_boosted_pid == pid
                                && !game_booster::is_launcher_throttled()
                            {
                                game_booster::set_launcher_low_priority();
                                boost_changed = true;
                            }
                        } else if last_boosted_pid != 0 || game_booster::is_launcher_throttled() {
                            last_boosted_pid = 0;
                            boost_flag.store(0, Ordering::Relaxed);
                            game_booster::restore_launcher_priority();
                            boost_changed = true;
                        }

                        if session_boost.sync_for_game(pid, want_power, want_timer, want_wp) {
                            boost_changed = true;
                        }

                        if want_no_cpu0 {
                            if pid != last_affinity_pid
                                && game_booster::optimize_process_affinity_no_cpu0(pid)
                            {
                                last_affinity_pid = pid;
                                affinity_flag.store(pid, Ordering::Relaxed);
                                boost_changed = true;
                            }
                        } else if last_affinity_pid != 0 {
                            let _ = game_booster::restore_process_affinity(last_affinity_pid);
                            last_affinity_pid = 0;
                            affinity_flag.store(0, Ordering::Relaxed);
                            boost_changed = true;
                        }

                        if en_flag.load(Ordering::Relaxed)
                            && layout_switched_pid != pid
                            && game_booster::switch_process_window_to_english_layout(pid)
                        {
                            layout_switched_pid = pid;
                        }
                    }

                    // Сразу после запуска игры сжимаем рабочий набор ОЗУ лаунчера
                    if !prev_game && game && trim_flag.load(Ordering::Relaxed) {
                        game_booster::trim_memory();
                    }

                    s_flag.store(steam, Ordering::Relaxed);
                    g_flag.store(game, Ordering::Release);
                    pid_flag.store(pid, Ordering::Relaxed);

                    if game != prev_game {
                        for w in &extra_wakes {
                            w.signal();
                        }
                    }

                    if steam != prev_steam || game != prev_game || boost_changed {
                        prev_steam = steam;
                        prev_game = game;
                        if !min_flag.load(Ordering::Relaxed) {
                            ctx.request_repaint();
                        }
                    } else {
                        prev_game = game;
                    }

                    if stop_flag.load(Ordering::Relaxed) {
                        if last_affinity_pid != 0 {
                            let _ = game_booster::restore_process_affinity(last_affinity_pid);
                        }
                        let _ = game_booster::restore_launcher_priority();
                        session_boost.restore_all();
                        break;
                    }

                    // Событийное ожидание завершения игры (OpenProcess SYNCHRONIZE + WaitForMultipleObjects)
                    // с graceful fallback на поллинг при ERROR_ACCESS_DENIED и мгновенным выходом по wake.
                    let (timeout_ms, fallback_poll_ms) = if pid != 0 {
                        if en_flag.load(Ordering::Relaxed) && layout_switched_pid != pid {
                            (2000u32, 2000u32)
                        } else {
                            (15000u32, 3000u32)
                        }
                    } else if min_flag.load(Ordering::Relaxed) {
                        let t = if steam { 6000u32 } else { 15000u32 };
                        (t, t)
                    } else {
                        (4000u32, 4000u32)
                    };
                    wait_monitor_tick(wake_bg.as_deref(), cached_game_ident, timeout_ms, fallback_poll_ms);
                }
            })
            .ok();

        Self {
            steam_running,
            game_running,
            game_pid,
            boosted_pid,
            affinity_pid,
            auto_high_priority,
            ram_trim_on_game,
            boost_timer_1ms,
            boost_power_plan,
            boost_disable_cpu0,
            pause_wallpaper,
            auto_english_layout,
            shutdown,
            wake,
            worker,
        }
    }

    pub fn set_booster_options(
        &self,
        auto_prio: bool,
        ram_trim: bool,
        timer_1ms: bool,
        power_plan: bool,
        disable_cpu0: bool,
        pause_wallpaper: bool,
    ) {
        self.auto_high_priority.store(auto_prio, Ordering::Relaxed);
        self.ram_trim_on_game.store(ram_trim, Ordering::Relaxed);
        self.boost_timer_1ms.store(timer_1ms, Ordering::Relaxed);
        self.boost_power_plan.store(power_plan, Ordering::Relaxed);
        self.boost_disable_cpu0.store(disable_cpu0, Ordering::Relaxed);
        self.pause_wallpaper.store(pause_wallpaper, Ordering::Relaxed);
        if let Some(ref w) = self.wake {
            w.signal();
        }
    }

    /// Обновляет флаг автопереключения раскладки игры на английскую (EN).
    pub fn set_auto_english_layout(&self, enabled: bool) {
        self.auto_english_layout.store(enabled, Ordering::Relaxed);
        if let Some(ref w) = self.wake {
            w.signal();
        }
    }

    /// Будит монитор сразу после изменения состояния окна / запуска игры.
    pub fn wake_now(&self) {
        if let Some(ref w) = self.wake {
            w.signal();
        }
    }

    pub fn is_steam_running(&self) -> bool {
        self.steam_running.load(Ordering::Relaxed)
    }

    pub fn is_game_running(&self) -> bool {
        self.game_running.load(Ordering::Relaxed)
    }

    pub fn is_priority_boosted(&self) -> bool {
        let cur = self.game_pid.load(Ordering::Relaxed);
        cur != 0 && self.boosted_pid.load(Ordering::Relaxed) == cur
    }

    pub fn is_affinity_optimized(&self) -> bool {
        let cur = self.game_pid.load(Ordering::Relaxed);
        cur != 0 && self.affinity_pid.load(Ordering::Relaxed) == cur
    }

    pub fn game_pid(&self) -> Option<u32> {
        let pid = self.game_pid.load(Ordering::Relaxed);
        (pid != 0).then_some(pid)
    }

    pub fn shutdown(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Some(ref w) = self.wake {
            w.signal();
        }
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
        let _ = game_booster::restore_launcher_priority();
    }
}

impl Drop for ProcessMonitor {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(windows)]
mod win_procs {
    use std::ffi::c_void;
    use std::time::{Duration, Instant};

    use crate::game_booster::WinEvent;
    use crate::win32_util::{
        self, ProcessIdentity, TerminateOutcome, WinHandle, MAX_WAIT_HANDLES,
        PROCESS_QUERY_LIMITED_INFORMATION, SYNCHRONIZE, WAIT_OBJECT_0, WAIT_TIMEOUT,
    };

    const GW_OWNER: u32 = 4;
    const WM_CLOSE: u32 = 0x0010;
    const STEAM_RESCAN_INTERVAL: Duration = Duration::from_secs(4);

    #[link(name = "user32")]
    extern "system" {
        fn EnumWindows(
            lp_enum_func: unsafe extern "system" fn(*mut c_void, isize) -> i32,
            l_param: isize,
        ) -> i32;
        fn IsWindowVisible(h_wnd: *mut c_void) -> i32;
        fn GetWindow(h_wnd: *mut c_void, u_cmd: u32) -> *mut c_void;
        fn GetWindowThreadProcessId(h_wnd: *mut c_void, lpdw_process_id: *mut u32) -> u32;
        fn PostMessageW(h_wnd: *mut c_void, msg: u32, w_param: usize, l_param: isize) -> i32;
    }

    /// Опрашивает процессы через Toolhelp32: возвращает `(steam_ident, deadlock_or_project8_ident)`.
    fn query_processes_idents() -> (Option<ProcessIdentity>, Option<ProcessIdentity>) {
        let mut steam_pid: Option<u32> = None;
        let mut deadlock_pid: Option<u32> = None;
        let mut fallback_pid: Option<u32> = None;

        win32_util::for_each_process(|entry| {
            let pid = entry.th32_process_id;
            if pid == 0 {
                return true;
            }
            if steam_pid.is_none() && win32_util::eq_utf16_ascii(&entry.sz_exe_file, b"steam.exe")
            {
                steam_pid = Some(pid);
            } else if deadlock_pid.is_none()
                && win32_util::eq_utf16_ascii(&entry.sz_exe_file, b"deadlock.exe")
            {
                deadlock_pid = Some(pid);
            } else if fallback_pid.is_none()
                && win32_util::eq_utf16_ascii(&entry.sz_exe_file, b"project8.exe")
            {
                fallback_pid = Some(pid);
            }
            !(steam_pid.is_some() && deadlock_pid.is_some())
        });

        let to_ident = |pid: u32| ProcessIdentity {
            pid,
            creation_time: win32_util::query_process_creation_time(pid),
        };
        (
            steam_pid.map(to_ident),
            deadlock_pid.or(fallback_pid).map(to_ident),
        )
    }

    /// Опрашивает процессы: `deadlock.exe` в приоритете и `project8.exe` как fallback.
    pub(super) fn query_processes() -> (bool, Option<u32>) {
        let (steam_ident, game_ident) = query_processes_idents();
        (steam_ident.is_some(), game_ident.map(|g| g.pid))
    }

    pub(super) fn should_rescan_steam(
        steam_alive: bool,
        last_rescan: Instant,
        now: Instant,
        interval: Duration,
    ) -> bool {
        !steam_alive && now.saturating_duration_since(last_rescan) >= interval
    }

    pub(super) fn should_post_wm_close_to_window(
        is_visible: bool,
        has_owner: bool,
        win_pid: u32,
        target_pids: &[u32],
    ) -> bool {
        is_visible && !has_owner && win_pid != 0 && target_pids.contains(&win_pid)
    }

    /// Пока игра запущена, проверяет её identity за O(1) без дорогого снимка,
    /// периодически пересканируя `steam.exe`, если статус Steam потерялся.
    pub(super) fn check_pids_or_scan(
        steam_ident: &mut Option<ProcessIdentity>,
        game_ident: &mut Option<ProcessIdentity>,
        last_steam_rescan: &mut Instant,
    ) -> (bool, Option<u32>) {
        if let Some(gi) = *game_ident {
            if win32_util::is_pid_identity_alive(gi, &[b"deadlock.exe", b"project8.exe"]) {
                let mut steam_alive = steam_ident
                    .is_some_and(|si| win32_util::is_pid_identity_alive(si, &[b"steam.exe"]));
                if !steam_alive {
                    *steam_ident = None;
                    let now = Instant::now();
                    if should_rescan_steam(false, *last_steam_rescan, now, STEAM_RESCAN_INTERVAL) {
                        *last_steam_rescan = now;
                        let (found_steam, _) = query_processes_idents();
                        *steam_ident = found_steam;
                        steam_alive = found_steam.is_some();
                    }
                }
                return (steam_alive, Some(gi.pid));
            }
            *game_ident = None;
        }
        let now = Instant::now();
        let (found_steam, found_game) = query_processes_idents();
        *last_steam_rescan = now;
        *steam_ident = found_steam;
        *game_ident = found_game;
        (found_steam.is_some(), found_game.map(|g| g.pid))
    }

    /// Ожидает пробуждение `wake` (shutdown/настройки) или завершение процесса `watch_ident`.
    /// Проверяет время создания процесса на том же хендле перед ожиданием (защита от PID-reuse).
    pub(super) fn wait_wake_or_pid(
        wake: Option<&WinEvent>,
        watch_ident: Option<ProcessIdentity>,
        timeout_ms: u32,
        fallback_poll_ms: u32,
    ) {
        let watch_pid = watch_ident.map_or(0, |i| i.pid);
        let proc_h = if let Some(ident) = watch_ident {
            let h_opt = WinHandle::open_process(
                SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
                ident.pid,
            )
            .or_else(|| WinHandle::open_process(SYNCHRONIZE, ident.pid));
            if let (Some(ref h), Some(expected_ct)) = (&h_opt, ident.creation_time) {
                if let Some(actual_ct) = win32_util::query_process_creation_time_by_handle(h) {
                    if actual_ct != expected_ct {
                        return;
                    }
                }
            }
            h_opt
        } else {
            None
        };

        if watch_pid != 0 && proc_h.is_none() {
            if let Some(ev) = wake {
                let handles = [ev.raw_handle()];
                let res = win32_util::wait_for_multiple_handles(&handles, false, fallback_poll_ms);
                if res != WAIT_OBJECT_0 && res != WAIT_TIMEOUT {
                    std::thread::sleep(Duration::from_millis(u64::from(fallback_poll_ms)));
                }
            } else {
                std::thread::sleep(Duration::from_millis(u64::from(fallback_poll_ms)));
            }
            return;
        }

        let mut handles = [std::ptr::null_mut(); 2];
        let mut count = 0usize;
        if let Some(ev) = wake {
            handles[count] = ev.raw_handle();
            count += 1;
        }
        if let Some(ref ph) = proc_h {
            handles[count] = ph.raw();
            count += 1;
        }

        if count == 0 {
            std::thread::sleep(Duration::from_millis(u64::from(timeout_ms)));
            return;
        }

        let res = win32_util::wait_for_multiple_handles(&handles[..count], false, timeout_ms);
        if res == u32::MAX {
            let sleep_for = if watch_pid != 0 {
                fallback_poll_ms
            } else {
                timeout_ms
            };
            std::thread::sleep(Duration::from_millis(u64::from(sleep_for)));
        }
    }

    fn collect_pids_by_names(names: &[&[u8]]) -> (bool, Vec<ProcessIdentity>) {
        let mut targets: Vec<ProcessIdentity> = Vec::new();
        let ok = win32_util::for_each_process(|entry| {
            let pid = entry.th32_process_id;
            if pid != 0
                && names
                    .iter()
                    .any(|&target| win32_util::eq_utf16_ascii(&entry.sz_exe_file, target))
                && !targets.iter().any(|t| t.pid == pid)
            {
                targets.push(ProcessIdentity {
                    pid,
                    creation_time: win32_util::query_process_creation_time(pid),
                });
            }
            true
        });
        (ok, targets)
    }

    /// Ждёт завершения конкретных `ProcessIdentity` через `SYNCHRONIZE` + `WaitForMultipleObjects`
    /// с защитой от PID-reuse и корректным ожиданием при `ERROR_ACCESS_DENIED`.
    pub(super) fn wait_pids_exit_verified(
        targets: &[ProcessIdentity],
        expected_names: &[&[u8]],
        timeout: Duration,
        fallback_step_ms: u64,
    ) -> bool {
        if targets.is_empty() {
            return true;
        }
        let deadline = Instant::now() + timeout;
        loop {
            let still_alive: Vec<ProcessIdentity> = targets
                .iter()
                .copied()
                .filter(|&t| win32_util::is_pid_identity_alive(t, expected_names))
                .collect();
            if still_alive.is_empty() {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let rem = deadline.saturating_duration_since(now);

            let mut handles = Vec::with_capacity(still_alive.len().min(MAX_WAIT_HANDLES));
            let mut raw_ptrs = Vec::with_capacity(still_alive.len().min(MAX_WAIT_HANDLES));
            let mut all_opened = still_alive.len() <= MAX_WAIT_HANDLES;
            let mut identity_changed = false;
            if all_opened {
                for &ident in &still_alive {
                    if let Some(h) = WinHandle::open_process(
                        SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
                        ident.pid,
                    ) {
                        if let Some(expected_ct) = ident.creation_time {
                            if let Some(actual_ct) =
                                win32_util::query_process_creation_time_by_handle(&h)
                            {
                                if actual_ct != expected_ct {
                                    identity_changed = true;
                                    break;
                                }
                            }
                        }
                        raw_ptrs.push(h.raw());
                        handles.push(h);
                    } else {
                        all_opened = false;
                        break;
                    }
                }
            }

            if identity_changed {
                drop(handles);
                continue;
            }

            if all_opened && !raw_ptrs.is_empty() {
                let rem_ms = u32::try_from(rem.as_millis()).unwrap_or(u32::MAX).max(1);
                let res = win32_util::wait_for_multiple_handles(&raw_ptrs, true, rem_ms);
                drop(handles);
                if res == WAIT_TIMEOUT {
                    return false;
                }
                if res < WAIT_OBJECT_0 + raw_ptrs.len() as u32 {
                    return true;
                }
            } else {
                drop(handles);
            }

            std::thread::sleep(rem.min(Duration::from_millis(fallback_step_ms)));
        }
    }

    /// Ждёт завершения всех процессов с указанными именами через `WaitForMultipleObjects` + fallback.
    pub(super) fn wait_processes_exit_by_names(names: &[&[u8]], timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            let (snap_ok, targets) = collect_pids_by_names(names);
            if snap_ok && targets.is_empty() {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let rem = deadline.saturating_duration_since(now);

            if !targets.is_empty() && !wait_pids_exit_verified(&targets, names, rem, 150) {
                return false;
            }
            if !snap_ok {
                std::thread::sleep(rem.min(Duration::from_millis(150)));
            }
        }
    }

    /// Сначала аккуратно посылает `WM_CLOSE` видимым главным окнам целевого PID, ждёт до `grace_ms`,
    /// и применяет верифицированный `TerminateProcess` только к процессам, не закрывшимся штатно.
    pub(super) fn close_or_terminate_by_name(
        target_ascii_lower: &[u8],
        grace_ms: u32,
    ) -> Result<usize, String> {
        let (snap_ok, targets) = collect_pids_by_names(&[target_ascii_lower]);
        if !snap_ok {
            return Err("Не удалось получить снимок процессов Windows".into());
        }
        if targets.is_empty() {
            return Err("Не удалось закрыть Deadlock (возможно, игра уже закрыта)".into());
        }

        let raw_pids: Vec<u32> = targets.iter().map(|t| t.pid).collect();
        struct CloseSearch<'a> {
            pids: &'a [u32],
            posted: bool,
        }

        unsafe extern "system" fn enum_close_cb(hwnd: *mut c_void, l_param: isize) -> i32 {
            let state = &mut *(l_param as *mut CloseSearch<'_>);
            let is_visible = IsWindowVisible(hwnd) != 0;
            let has_owner = !GetWindow(hwnd, GW_OWNER).is_null();
            let mut win_pid = 0u32;
            let _ = GetWindowThreadProcessId(hwnd, &raw mut win_pid);
            if should_post_wm_close_to_window(is_visible, has_owner, win_pid, state.pids)
                && PostMessageW(hwnd, WM_CLOSE, 0, 0) != 0
            {
                state.posted = true;
            }
            1
        }

        let mut search = CloseSearch {
            pids: &raw_pids,
            posted: false,
        };
        unsafe {
            let _ = EnumWindows(enum_close_cb, (&raw mut search) as isize);
        }

        let names = [target_ascii_lower];
        if search.posted && grace_ms > 0 {
            let _ = wait_pids_exit_verified(
                &targets,
                &names,
                Duration::from_millis(u64::from(grace_ms)),
                50,
            );
        }

        let mut handled = 0usize;
        let mut access_denied = false;
        for &target in &targets {
            match win32_util::terminate_pid_verified(target, &names, 1) {
                TerminateOutcome::AlreadyExited
                | TerminateOutcome::Terminated
                | TerminateOutcome::PidReused => {
                    handled += 1;
                }
                TerminateOutcome::Failed => {
                    access_denied = true;
                }
            }
        }

        if handled > 0 {
            Ok(handled)
        } else if access_denied {
            Err("Нет прав для завершения процесса Deadlock (возможно, игра запущена от имени администратора)".into())
        } else {
            Err("Не удалось закрыть Deadlock (возможно, игра уже закрыта)".into())
        }
    }
}

#[cfg(windows)]
fn wait_monitor_tick(
    wake: Option<&WinEvent>,
    watch_ident: Option<crate::win32_util::ProcessIdentity>,
    timeout_ms: u32,
    fallback_poll_ms: u32,
) {
    win_procs::wait_wake_or_pid(wake, watch_ident, timeout_ms, fallback_poll_ms);
}

#[cfg(not(windows))]
fn wait_monitor_tick(
    wake: Option<&WinEvent>,
    _watch_ident: Option<()>,
    timeout_ms: u32,
    _fallback_poll_ms: u32,
) {
    use crate::game_booster::{wait_event_or_dirs, WaitOutcome};
    if let Some(ev) = wake {
        if matches!(wait_event_or_dirs(ev, &[], timeout_ms), WaitOutcome::Error) {
            std::thread::sleep(Duration::from_millis(u64::from(timeout_ms)));
        }
    } else {
        std::thread::sleep(Duration::from_millis(u64::from(timeout_ms)));
    }
}

#[cfg(windows)]
fn query_processes() -> (bool, Option<u32>) {
    win_procs::query_processes()
}

#[cfg(not(windows))]
fn query_processes() -> (bool, Option<u32>) {
    (false, None)
}

#[cfg(windows)]
fn check_pids_or_scan(
    steam_ident: &mut Option<crate::win32_util::ProcessIdentity>,
    game_ident: &mut Option<crate::win32_util::ProcessIdentity>,
    last_steam_rescan: &mut Instant,
) -> (bool, Option<u32>) {
    win_procs::check_pids_or_scan(steam_ident, game_ident, last_steam_rescan)
}

#[cfg(not(windows))]
fn check_pids_or_scan(
    _steam_ident: &mut Option<()>,
    _game_ident: &mut Option<()>,
    _last_steam_rescan: &mut Instant,
) -> (bool, Option<u32>) {
    (false, None)
}

/// Проверяет, запущен ли Steam прямо сейчас (`steam.exe`).
pub fn is_steam_running() -> bool {
    query_processes().0
}

/// Проверяет, запущен ли Deadlock прямо сейчас (`deadlock.exe` или `project8.exe`).
pub fn is_deadlock_running() -> bool {
    query_processes().1.is_some()
}

#[cfg(not(windows))]
fn wait_until_exited(timeout: Duration, mut still_running: impl FnMut() -> bool) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    while still_running() {
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    true
}

/// Ждёт завершения процесса Deadlock до указанного таймаута (`true` — процесс вышел).
pub fn wait_deadlock_exit(timeout: Duration) -> bool {
    #[cfg(windows)]
    {
        win_procs::wait_processes_exit_by_names(&[b"deadlock.exe", b"project8.exe"], timeout)
    }
    #[cfg(not(windows))]
    {
        wait_until_exited(timeout, is_deadlock_running)
    }
}

/// Ждёт завершения процесса Steam до указанного таймаута (`true` — процесс вышел).
pub fn wait_steam_exit(timeout: Duration) -> bool {
    #[cfg(windows)]
    {
        win_procs::wait_processes_exit_by_names(&[b"steam.exe"], timeout)
    }
    #[cfg(not(windows))]
    {
        wait_until_exited(timeout, is_steam_running)
    }
}

/// Запускает штатное завершение клиента Steam (`steam.exe -shutdown`) без консольного окна.
pub fn request_steam_shutdown(steam_path: &Path) -> Result<(), String> {
    let configured = steam_path.join("steam.exe");
    let exe_opt = if !steam_path.as_os_str().is_empty() && configured.is_file() {
        Some(configured)
    } else {
        steam::find_steam_path().map(|p| p.join("steam.exe"))
    };
    let exe = exe_opt
        .filter(|p| p.is_file())
        .ok_or_else(|| "steam.exe не найден — не удалось закрыть Steam".to_owned())?;

    let mut cmd = std::process::Command::new(&exe);
    cmd.arg("-shutdown");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("Не удалось отправить команду завершения Steam: {e}"))
}

/// Аккуратно закрывает процесс Deadlock (`WM_CLOSE` до 1000 мс с fallback на `TerminateProcess`).
pub fn kill_deadlock() -> Result<String, String> {
    #[cfg(windows)]
    {
        if win_procs::close_or_terminate_by_name(b"deadlock.exe", 1000).is_ok() {
            return Ok("Процесс Deadlock (deadlock.exe) завершён".into());
        }
        if win_procs::close_or_terminate_by_name(b"project8.exe", 1000).is_ok() {
            return Ok("Процесс Deadlock (project8.exe) завершён".into());
        }
        Err("Не удалось закрыть Deadlock (возможно, игра уже закрыта)".into())
    }
    #[cfg(not(windows))]
    {
        Err("Завершение процесса поддерживается только в Windows".into())
    }
}

// ============================================================ кэш и дампы

#[derive(Default, Clone, Debug)]
pub struct CacheStats {
    pub shader_bytes: u64,
    pub shader_files: usize,
    pub dump_bytes: u64,
    pub dump_files: usize,
    pub shader_vpk_updated: Option<String>,
}

/// Возвращает папки кэша шейдеров Deadlock во всех библиотеках Steam и рядом с игрой.
fn shader_cache_dirs(steam_path: &Path, game_path: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut push_if_exists = |dir: PathBuf| {
        if dir.is_dir() && !out.contains(&dir) {
            out.push(dir);
        }
    };

    if steam_path.exists() {
        for lib in steam::library_folders(steam_path) {
            push_if_exists(lib.join("steamapps").join("shadercache").join(steam::APP_ID));
        }
    }
    if let Some(steamapps) = game_path.parent().and_then(|p| p.parent()) {
        push_if_exists(steamapps.join("shadercache").join(steam::APP_ID));
    }
    out
}

/// Возвращает дату последнего обновления `shaders_pc_000.vpk` / `shaders_vulkan_000.vpk`.
fn latest_shader_vpk_label(game_path: &Path) -> Option<String> {
    let citadel = game_path.join("game").join("citadel");
    let mut latest: Option<SystemTime> = None;
    for name in ["shaders_pc_000.vpk", "shaders_vulkan_000.vpk"] {
        if let Ok(meta) = fs::metadata(citadel.join(name)) {
            if let Ok(mod_t) = meta.modified() {
                if latest.is_none_or(|prev| mod_t > prev) {
                    latest = Some(mod_t);
                }
            }
        }
    }
    latest.map(crate::gameinfo_presets::format_system_time_human)
}

/// Возвращает список файлов краш-дампов (`*.mdmp`) в корне игры и `game\bin\win64`.
fn crash_dump_files(game_path: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for dir in [
        game_path.to_path_buf(),
        game_path.join("game").join("bin").join("win64"),
    ] {
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_file()
                    && p.extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("mdmp"))
                {
                    out.push(p);
                }
            }
        }
    }
    out
}

fn dir_size(path: &Path) -> (u64, usize) {
    let mut bytes = 0u64;
    let mut files = 0usize;
    if let Ok(entries) = fs::read_dir(path) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                let (b, f) = dir_size(&p);
                bytes += b;
                files += f;
            } else if let Ok(meta) = entry.metadata() {
                bytes += meta.len();
                files += 1;
            }
        }
    }
    (bytes, files)
}

/// Подсчитывает размер кэша шейдеров, краш-дампов и дату обновления VPK-шейдеров Valve.
pub fn scan_cache(steam_path: &Path, game_path: &Path) -> CacheStats {
    let ((shader_vpk_updated, (shader_bytes, shader_files)), (dump_bytes, dump_files)) =
        std::thread::scope(|s| {
            let shader_job = s.spawn(|| {
                let label = latest_shader_vpk_label(game_path);
                let mut bytes = 0u64;
                let mut files = 0usize;
                for dir in shader_cache_dirs(steam_path, game_path) {
                    let (b, f) = dir_size(&dir);
                    bytes += b;
                    files += f;
                }
                (label, (bytes, files))
            });
            let dumps = {
                let mut bytes = 0u64;
                let mut files = 0usize;
                for dump in crash_dump_files(game_path) {
                    if let Ok(meta) = fs::metadata(&dump) {
                        bytes += meta.len();
                        files += 1;
                    }
                }
                (bytes, files)
            };
            (shader_job.join().unwrap_or((None, (0, 0))), dumps)
        });

    CacheStats {
        shader_bytes,
        shader_files,
        dump_bytes,
        dump_files,
        shader_vpk_updated,
    }
}

fn clear_shader_cache_in_dirs(dirs: &[PathBuf], game_running: bool) -> Result<String, String> {
    if game_running {
        return Err(
            "Нельзя очищать кэш шейдеров, пока запущен Deadlock. Закройте игру и повторите попытку."
                .into(),
        );
    }
    if dirs.is_empty() {
        return Ok("Кэш шейдеров уже пуст".into());
    }

    let mut freed = 0u64;
    for dir in dirs {
        let (b, _) = dir_size(dir);
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                let res = if p.is_dir() {
                    fs::remove_dir_all(&p)
                } else {
                    fs::remove_file(&p)
                };
                if let Err(e) = res {
                    return Err(format!("Не удалось удалить {}: {e}", p.display()));
                }
            }
        }
        freed += b;
    }

    Ok(format!(
        "Кэш шейдеров Vulkan/DX11 очищен (освобождено {})",
        format_size(freed)
    ))
}

/// Безопасно очищает кэш шейдеров Deadlock (проверяет, что игра не запущена).
pub fn clear_shader_cache(steam_path: &Path, game_path: &Path) -> Result<String, String> {
    let dirs = shader_cache_dirs(steam_path, game_path);
    clear_shader_cache_in_dirs(&dirs, is_deadlock_running())
}

/// Удаляет файлы краш-дампов (`*.mdmp`).
pub fn clear_crash_dumps(game_path: &Path) -> Result<String, String> {
    let dumps = crash_dump_files(game_path);
    if dumps.is_empty() {
        return Ok("Краш-дампы не найдены".into());
    }

    let mut freed = 0u64;
    let mut count = 0usize;
    for dump in dumps {
        if let Ok(meta) = fs::metadata(&dump) {
            freed += meta.len();
        }
        fs::remove_file(&dump)
            .map_err(|e| format!("Не удалось удалить {}: {e}", dump.display()))?;
        count += 1;
    }

    Ok(format!(
        "Удалено дампов: {count} (освобождено {})",
        format_size(freed)
    ))
}

pub fn format_size(bytes: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    const KB: f64 = 1024.0;
    if bytes as f64 >= MB {
        format!("{:.1} МБ", bytes as f64 / MB)
    } else if bytes as f64 >= KB {
        format!("{:.0} КБ", bytes as f64 / KB)
    } else {
        format!("{bytes} Б")
    }
}

// ============================================================ бэкап autoexec

fn find_autoexec_backup(game_path: &Path) -> Option<PathBuf> {
    let in_cfg = steam::cfg_dir(game_path).join("autoexec.cfg.bak");
    if in_cfg.is_file() {
        return Some(in_cfg);
    }
    let in_backups = Settings::gameinfo_backups_dir().join("autoexec.cfg.bak");
    in_backups.is_file().then_some(in_backups)
}

pub fn has_autoexec_backup(game_path: &Path) -> bool {
    find_autoexec_backup(game_path).is_some()
}

pub fn restore_autoexec_backup(game_path: &Path) -> Result<String, String> {
    let dir = steam::cfg_dir(game_path);
    let citadel = game_path.join("game").join("citadel");
    let dst = crate::fs_safe::ensure_safe_path_within(&dir.join("autoexec.cfg"), &citadel)?;
    let bak = find_autoexec_backup(game_path)
        .ok_or_else(|| "Файл резервной копии autoexec.cfg.bak не найден".to_owned())?;
    let bytes = crate::fs_safe::read_bytes_with_retry(&bak)
        .map_err(|e| format!("Не удалось прочитать бэкап: {e}"))?;
    crate::fs_safe::atomic_write_with_retry(&dst, &bytes)
        .map_err(|e| format!("Не удалось восстановить бэкап: {e}"))?;
    Ok("Оригинальный autoexec.cfg восстановлен из бэкапа".into())
}

// ============================================================ профили и экспорт

fn sanitize_profile_name(raw: &str) -> Result<String, String> {
    crate::fs_safe::sanitize_filename(raw)
}

pub fn list_profiles() -> Vec<String> {
    let mut names = Vec::new();
    if let Ok(entries) = fs::read_dir(Settings::profiles_dir()) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("json"))
            {
                if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                    names.push(stem.to_owned());
                }
            }
        }
    }
    names.sort();
    names
}

pub fn save_profile(name: &str, settings: &Settings) -> Result<String, String> {
    let clean = sanitize_profile_name(name)?;
    let dir = Settings::profiles_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("Не удалось создать папку профилей: {e}"))?;
    let path = crate::fs_safe::ensure_safe_path_within(&dir.join(format!("{clean}.json")), &dir)?;
    let json = serde_json::to_string_pretty(settings).map_err(|e| e.to_string())?;
    crate::fs_safe::atomic_write_with_retry(&path, json.as_bytes())
        .map_err(|e| format!("Не удалось сохранить профиль: {e}"))?;
    Ok(clean)
}

pub fn load_profile(name: &str, current: &Settings) -> Result<Settings, String> {
    let clean = sanitize_profile_name(name)?;
    let dir = Settings::profiles_dir();
    if !dir.exists() {
        return Err(format!("Профиль «{clean}» не найден"));
    }
    let path = crate::fs_safe::ensure_safe_path_within(&dir.join(format!("{clean}.json")), &dir)?;
    let text = crate::fs_safe::read_text_lossy_with_retry(&path)
        .map_err(|e| format!("Не удалось прочитать профиль: {e}"))?;
    let mut loaded: Settings =
        serde_json::from_str(&text).map_err(|e| format!("Повреждённый файл профиля: {e}"))?;
    // Сохраняем текущие пути к Steam и игре, если в профиле они пустые или недействительные
    if loaded.steam_path.is_empty() || !Path::new(&loaded.steam_path).exists() {
        loaded.steam_path = current.steam_path.clone();
    }
    if loaded.game_path.is_empty() || !steam::is_valid_game_dir(Path::new(&loaded.game_path)) {
        loaded.game_path = current.game_path.clone();
    }
    Ok(loaded)
}

pub fn delete_profile(name: &str) -> Result<(), String> {
    let clean = sanitize_profile_name(name)?;
    let dir = Settings::profiles_dir();
    if !dir.exists() {
        return Err(format!("Профиль «{clean}» не найден"));
    }
    let path = crate::fs_safe::ensure_safe_path_within(&dir.join(format!("{clean}.json")), &dir)?;
    fs::remove_file(&path).map_err(|e| format!("Не удалось удалить профиль: {e}"))
}

pub fn export_settings(path: &Path, settings: &Settings) -> Result<(), String> {
    if crate::fs_safe::is_path_reparse_or_symlink(path) {
        return Err("Экспорт настроек через символическую ссылку заблокирован".into());
    }
    let json = serde_json::to_string_pretty(settings).map_err(|e| e.to_string())?;
    crate::fs_safe::atomic_write_with_retry(path, json.as_bytes())
        .map_err(|e| format!("Не удалось экспортировать файл: {e}"))
}

pub fn import_settings(path: &Path, current: &Settings) -> Result<Settings, String> {
    let text = crate::fs_safe::read_safe_import_text(path, 2 * 1024 * 1024)?;
    let mut loaded: Settings =
        serde_json::from_str(&text).map_err(|e| format!("Некорректный JSON настроек: {e}"))?;
    if loaded.steam_path.is_empty() || !Path::new(&loaded.steam_path).exists() {
        loaded.steam_path = current.steam_path.clone();
    }
    if loaded.game_path.is_empty() || !steam::is_valid_game_dir(Path::new(&loaded.game_path)) {
        loaded.game_path = current.game_path.clone();
    }
    if !loaded.discord_rpc.app_icon_url.trim().is_empty()
        && crate::security::validate_user_external_url(&loaded.discord_rpc.app_icon_url).is_err()
    {
        loaded.discord_rpc.app_icon_url.clear();
    }
    Ok(loaded)
}

// ============================================================ ярлык рабочего стола (--play)

pub fn desktop_shortcut_path() -> Option<PathBuf> {
    let profile = std::env::var_os("USERPROFILE")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)?;
    let desktop = if profile.join("Desktop").is_dir() {
        profile.join("Desktop")
    } else if profile.join("OneDrive").join("Desktop").is_dir() {
        profile.join("OneDrive").join("Desktop")
    } else {
        profile.join("Desktop")
    };
    Some(desktop.join("Deadlock (ShaurMeaw).lnk"))
}

pub fn has_desktop_shortcut() -> bool {
    desktop_shortcut_path().is_some_and(|p| p.is_file())
}

#[cfg(windows)]
mod win_shortcut {
    use std::ffi::{c_void, OsStr};
    use std::path::Path;
    use std::ptr::null_mut;

    use crate::win32_util::to_wide_os_z;

    const COINIT_APARTMENTTHREADED: u32 = 0x2;
    const CLSCTX_INPROC_SERVER: u32 = 0x1;
    const RPC_E_CHANGED_MODE: i32 = 0x8001_0106u32 as i32;

    #[repr(C)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    // Системные идентификаторы COM из shlguid.h / objidl.h
    const CLSID_SHELL_LINK: Guid = Guid {
        data1: 0x0002_1401,
        data2: 0x0000,
        data3: 0x0000,
        data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };
    const IID_ISHELL_LINK_W: Guid = Guid {
        data1: 0x0002_14F9,
        data2: 0x0000,
        data3: 0x0000,
        data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };
    const IID_IPERSIST_FILE: Guid = Guid {
        data1: 0x0000_010B,
        data2: 0x0000,
        data3: 0x0000,
        data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };

    #[repr(C)]
    struct IShellLinkW {
        lp_vtbl: *const IShellLinkWVtbl,
    }

    #[repr(C)]
    struct IShellLinkWVtbl {
        query_interface: unsafe extern "system" fn(
            *mut IShellLinkW,
            *const Guid,
            *mut *mut c_void,
        ) -> i32,
        _add_ref: unsafe extern "system" fn(*mut IShellLinkW) -> u32,
        release: unsafe extern "system" fn(*mut IShellLinkW) -> u32,
        _get_path: *const c_void,
        _get_id_list: *const c_void,
        _set_id_list: *const c_void,
        _get_description: *const c_void,
        set_description: unsafe extern "system" fn(*mut IShellLinkW, *const u16) -> i32,
        _get_working_directory: *const c_void,
        set_working_directory: unsafe extern "system" fn(*mut IShellLinkW, *const u16) -> i32,
        _get_arguments: *const c_void,
        set_arguments: unsafe extern "system" fn(*mut IShellLinkW, *const u16) -> i32,
        _get_hotkey: *const c_void,
        _set_hotkey: *const c_void,
        _get_show_cmd: *const c_void,
        _set_show_cmd: *const c_void,
        _get_icon_location: *const c_void,
        set_icon_location: unsafe extern "system" fn(*mut IShellLinkW, *const u16, i32) -> i32,
        _set_relative_path: *const c_void,
        _resolve: *const c_void,
        set_path: unsafe extern "system" fn(*mut IShellLinkW, *const u16) -> i32,
    }

    #[repr(C)]
    struct IPersistFile {
        lp_vtbl: *const IPersistFileVtbl,
    }

    #[repr(C)]
    struct IPersistFileVtbl {
        _query_interface: *const c_void,
        _add_ref: *const c_void,
        release: unsafe extern "system" fn(*mut IPersistFile) -> u32,
        _get_class_id: *const c_void,
        _is_dirty: *const c_void,
        _load: *const c_void,
        save: unsafe extern "system" fn(*mut IPersistFile, *const u16, i32) -> i32,
        _save_completed: *const c_void,
        _get_cur_file: *const c_void,
    }

    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(pv_reserved: *mut c_void, dw_co_init: u32) -> i32;
        fn CoUninitialize();
        fn CoCreateInstance(
            rclsid: *const Guid,
            p_unk_outer: *mut c_void,
            dw_cls_context: u32,
            riid: *const Guid,
            ppv: *mut *mut c_void,
        ) -> i32;
    }

    struct CoGuard {
        should_uninit: bool,
    }

    impl CoGuard {
        fn init() -> Result<Self, String> {
            let hr = unsafe { CoInitializeEx(null_mut(), COINIT_APARTMENTTHREADED) };
            // В GUI-потоке eframe/rfd COM уже может быть инициализирован с другим режимом (MTA/STA)
            if hr == RPC_E_CHANGED_MODE {
                return Ok(Self { should_uninit: false });
            }
            if hr < 0 {
                return Err(format!("CoInitializeEx ошибка: 0x{:08X}", hr as u32));
            }
            Ok(Self { should_uninit: true })
        }
    }

    impl Drop for CoGuard {
        fn drop(&mut self) {
            if self.should_uninit {
                unsafe { CoUninitialize() };
            }
        }
    }

    struct ShellLinkGuard(*mut IShellLinkW);

    impl Drop for ShellLinkGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { ((*(*self.0).lp_vtbl).release)(self.0) };
            }
        }
    }

    struct PersistFileGuard(*mut IPersistFile);

    impl Drop for PersistFileGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { ((*(*self.0).lp_vtbl).release)(self.0) };
            }
        }
    }

    fn check_hr(hr: i32, stage: &str) -> Result<(), String> {
        if hr < 0 {
            Err(format!("Не удалось создать ярлык ({stage}: 0x{:08X})", hr as u32))
        } else {
            Ok(())
        }
    }

    /// Нативно создаёт `.lnk` через COM-интерфейсы `IShellLinkW` и `IPersistFile` без запуска PowerShell/WSH.
    pub(super) fn create_shortcut_at(
        lnk: &Path,
        exe: &Path,
        args: &str,
        wd: &Path,
        description: &str,
    ) -> Result<(), String> {
        let _co = CoGuard::init()?;

        let mut link_raw: *mut c_void = null_mut();
        check_hr(
            unsafe {
                CoCreateInstance(
                    &CLSID_SHELL_LINK,
                    null_mut(),
                    CLSCTX_INPROC_SERVER,
                    &IID_ISHELL_LINK_W,
                    &mut link_raw,
                )
            },
            "CoCreateInstance",
        )?;
        if link_raw.is_null() {
            return Err("COM вернул пустой указатель IShellLinkW".into());
        }
        let link = ShellLinkGuard(link_raw as *mut IShellLinkW);

        let exe_w = to_wide_os_z(exe.as_os_str());
        let args_w = to_wide_os_z(OsStr::new(args));
        let wd_w = to_wide_os_z(wd.as_os_str());
        let desc_w = to_wide_os_z(OsStr::new(description));
        let lnk_w = to_wide_os_z(lnk.as_os_str());

        unsafe {
            let vt = &*(*link.0).lp_vtbl;
            check_hr((vt.set_path)(link.0, exe_w.as_ptr()), "SetPath")?;
            check_hr((vt.set_arguments)(link.0, args_w.as_ptr()), "SetArguments")?;
            check_hr((vt.set_working_directory)(link.0, wd_w.as_ptr()), "SetWorkingDirectory")?;
            check_hr((vt.set_icon_location)(link.0, exe_w.as_ptr(), 0), "SetIconLocation")?;
            check_hr((vt.set_description)(link.0, desc_w.as_ptr()), "SetDescription")?;

            let mut pf_raw: *mut c_void = null_mut();
            check_hr((vt.query_interface)(link.0, &IID_IPERSIST_FILE, &mut pf_raw), "QueryInterface")?;
            if pf_raw.is_null() {
                return Err("COM вернул пустой указатель IPersistFile".into());
            }
            let pf = PersistFileGuard(pf_raw as *mut IPersistFile);
            let pf_vt = &*(*pf.0).lp_vtbl;
            check_hr((pf_vt.save)(pf.0, lnk_w.as_ptr(), 1), "IPersistFile::Save")?;
        }

        Ok(())
    }
}

pub fn create_desktop_shortcut() -> Result<PathBuf, String> {
    let lnk = desktop_shortcut_path()
        .ok_or_else(|| "Не удалось определить папку Рабочего стола (%USERPROFILE%)".to_owned())?;
    let raw_exe = std::env::current_exe()
        .map_err(|e| format!("Не удалось определить путь к ShaurMeaw.exe: {e}"))?;
    let exe = crate::fs_safe::strip_win32_verbatim_prefix(&raw_exe);
    let wd = exe
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));

    if let Some(parent) = lnk.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Не удалось создать папку Рабочего стола: {e}"))?;
    }

    #[cfg(windows)]
    {
        win_shortcut::create_shortcut_at(
            &lnk,
            &exe,
            "--play",
            &wd,
            "Запуск Deadlock через ShaurMeaw (автообновление конфигов)",
        )?;
        Ok(lnk)
    }
    #[cfg(not(windows))]
    {
        let _ = (exe, wd);
        Err("Создание ярлыков .lnk поддерживается только в Windows".into())
    }
}

pub fn remove_desktop_shortcut() -> Result<(), String> {
    if let Some(lnk) = desktop_shortcut_path() {
        if lnk.exists() {
            fs::remove_file(&lnk)
                .map_err(|e| format!("Не удалось удалить ярлык {}: {e}", lnk.display()))?;
        }
    }
    Ok(())
}

// ============================================================ инспектор модов (addons/*.vpk)

#[derive(Clone, Debug)]
pub struct AddonModEntry {
    pub name: String,
    pub path: PathBuf,
    pub size_bytes: u64,
    pub enabled: bool,
}

pub fn addons_dir(game_path: &Path) -> PathBuf {
    game_path.join("game").join("citadel").join("addons")
}

pub fn list_addon_mods(game_path: &Path) -> Vec<AddonModEntry> {
    let dir = addons_dir(game_path);
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };

    let mut list = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let Some(fname) = p.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        let lower = fname.to_ascii_lowercase();
        let (enabled, base_name) = if let Some(prefix_len) = lower
            .strip_suffix(".vpk.disabled")
            .map(|s| s.len())
        {
            let Some(stem) = fname.get(..prefix_len) else {
                continue;
            };
            (false, format!("{stem}.vpk"))
        } else if lower.ends_with(".vpk") {
            (true, fname.to_owned())
        } else {
            continue;
        };

        let size_bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
        list.push(AddonModEntry {
            name: base_name,
            path: p,
            size_bytes,
            enabled,
        });
    }

    list.sort_by_key(|a| a.name.to_lowercase());
    list
}

/// Переключает состояние VPK-мода (`.vpk` <-> `.vpk.disabled`). Возвращает `true`, если мод включён.
pub fn toggle_addon_mod(path: &Path) -> Result<bool, String> {
    let fname = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| "Некорректное имя файла мода".to_owned())?;
    let lower = fname.to_ascii_lowercase();

    let (new_name, target_enabled) = if lower.ends_with(".vpk.disabled") {
        let trimmed_len = fname.len().saturating_sub(".disabled".len());
        let base = fname
            .get(..trimmed_len)
            .ok_or_else(|| "Некорректная UTF-8 граница имени мода".to_owned())?;
        (base.to_owned(), true)
    } else if lower.ends_with(".vpk") {
        (format!("{fname}.disabled"), false)
    } else {
        return Err("Ожидался файл с расширением .vpk или .vpk.disabled".into());
    };

    let parent = path
        .parent()
        .ok_or_else(|| "Некорректный путь к моду".to_owned())?;
    if crate::fs_safe::is_path_reparse_or_symlink(path) {
        return Err("Операции с символическими ссылками заблокированы".into());
    }
    let raw_dst = path.with_file_name(new_name);
    let dst = crate::fs_safe::ensure_safe_path_within(&raw_dst, parent)?;
    fs::rename(path, &dst).map_err(|e| format!("Не удалось переключить мод: {e}"))?;
    Ok(target_enabled)
}

/// Безопасно отключает все активные `.vpk`-моды (переименовывая в `.vpk.disabled`) без удаления файлов.
pub fn disable_all_addon_mods(game_path: &Path) -> Result<usize, String> {
    let mut disabled = 0usize;
    for entry in list_addon_mods(game_path) {
        if entry.enabled {
            let now_enabled = toggle_addon_mod(&entry.path)?;
            if !now_enabled {
                disabled += 1;
            }
        }
    }
    Ok(disabled)
}

/// Параллельно считает потоковый SHA-256 (чанки по 64 КБ через `std::thread::scope`) для всех модов `addons/`.
pub fn hash_addon_mods_parallel(mods: &[AddonModEntry]) -> Vec<(PathBuf, Result<String, String>)> {
    if mods.is_empty() {
        return Vec::new();
    }
    let workers = mods
        .len()
        .min(
            std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4),
        )
        .max(1);
    let next_idx = AtomicUsize::new(0);

    let per_worker = std::thread::scope(|s| {
        let mut handles = Vec::with_capacity(workers);
        for _ in 0..workers {
            handles.push(s.spawn(|| {
                let mut local = Vec::new();
                loop {
                    let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                    let Some(entry) = mods.get(idx) else {
                        break;
                    };
                    let res = crate::gameinfo_sync::sha256_file_streaming(&entry.path)
                        .map_err(|e| format!("Ошибка SHA-256 ({}): {e}", entry.name));
                    local.push((idx, entry.path.clone(), res));
                }
                local
            }));
        }
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap_or_default())
            .collect::<Vec<_>>()
    });

    let mut ordered: Vec<(usize, PathBuf, Result<String, String>)> = per_worker;
    ordered.sort_by_key(|(idx, _, _)| *idx);
    ordered
        .into_iter()
        .map(|(_, path, res)| (path, res))
        .collect()
}

pub fn read_dmm_conflicts_count(game_path: &Path) -> usize {
    let path = addons_dir(game_path).join(".dmm-conflicts.json");
    let Ok(text) = fs::read_to_string(path) else {
        return 0;
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) else {
        return 0;
    };
    match val {
        serde_json::Value::Array(arr) => arr.len(),
        serde_json::Value::Object(obj) => obj.len(),
        _ => 0,
    }
}

// ============================================================ установка модов (.vpk) через Drag & Drop

pub fn install_dropped_files(paths: &[PathBuf], game_path: &Path) -> Result<String, String> {
    if !steam::is_valid_game_dir(game_path) {
        return Err("Папка Deadlock не найдена — сначала укажите её в Настройках".into());
    }
    let mut vpk_installed = 0usize;
    let mut last_name = String::new();

    for src in paths {
        if !src.is_file() {
            continue;
        }
        let is_vpk = src
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("vpk"));
        if !is_vpk {
            continue;
        }
        if crate::fs_safe::is_path_reparse_or_symlink(src) {
            return Err(format!(
                "Установка мода {} через символическую ссылку заблокирована",
                src.display()
            ));
        }
        let raw_stem = src
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("custom");
        let clean_stem = crate::fs_safe::sanitize_filename(raw_stem)?;

        let dir = addons_dir(game_path);
        fs::create_dir_all(&dir)
            .map_err(|e| format!("Не удалось создать папку addons: {e}"))?;
        let fname = format!("{clean_stem}.vpk");
        let citadel = game_path.join("game").join("citadel");
        let dst = crate::fs_safe::ensure_safe_path_within(&dir.join(&fname), &dir)?;
        let _ = crate::fs_safe::ensure_safe_path_within(&dst, &citadel)?;
        crate::fs_safe::clear_readonly(&dst);
        fs::copy(src, &dst)
            .map_err(|e| format!("Не удалось скопировать мод {fname}: {e}"))?;
        vpk_installed += 1;
        last_name = fname;
    }

    if vpk_installed == 0 {
        return Err("Поддерживаются только файлы модов (.vpk)".into());
    }

    if vpk_installed == 1 {
        Ok(format!("Установлен мод: {last_name}"))
    } else {
        Ok(format!("Установлено модов (.vpk): {vpk_installed}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::UNIX_EPOCH;

    #[test]
    #[cfg(windows)]
    fn test_windows_system_tools_resolve() {
        assert!(windir_exe("explorer.exe").is_file());
    }

    #[test]
    #[cfg(windows)]
    fn test_native_com_shortcut_creates_valid_lnk() {
        let root = std::env::temp_dir().join(format!(
            "shaurmeaw_lnk_test_{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        let lnk = root.join("test_shortcut.lnk");
        let exe = std::env::current_exe().unwrap();
        let wd = exe.parent().unwrap();

        win_shortcut::create_shortcut_at(&lnk, &exe, "--play", wd, "Test Shortcut").unwrap();
        let bytes = fs::read(&lnk).unwrap();
        assert!(bytes.len() >= 76, "Файл .lnk слишком короткий");
        assert_eq!(&bytes[0..4], &[0x4C, 0x00, 0x00, 0x00], "Неверный заголовок MS-SHLLINK");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    #[cfg(windows)]
    fn test_win32_process_snapshot_queries_cleanly() {
        #[cfg(target_arch = "x86_64")]
        assert_eq!(size_of::<crate::win32_util::ProcessEntry32W>(), 568);

        let steam_w: Vec<u16> = "Steam.EXE\0".encode_utf16().collect();
        let game_w: Vec<u16> = "DEADLOCK.EXE\0".encode_utf16().collect();
        let fallback_w: Vec<u16> = "PROJECT8.EXE\0".encode_utf16().collect();
        let helper_w: Vec<u16> = "steamwebhelper.exe\0".encode_utf16().collect();

        assert!(crate::win32_util::eq_utf16_ascii(&steam_w, b"steam.exe"));
        assert!(crate::win32_util::eq_utf16_ascii(&game_w, b"deadlock.exe"));
        assert!(crate::win32_util::eq_utf16_ascii(&fallback_w, b"project8.exe"));
        assert!(!crate::win32_util::eq_utf16_ascii(&helper_w, b"steam.exe"));
        assert!(!crate::win32_util::eq_utf16_ascii(&steam_w, b"steamwebhelper.exe"));

        // O(1) проверка собственного процесса
        assert!(crate::win32_util::is_pid_alive(std::process::id()));
        assert!(!crate::win32_util::is_pid_alive(0));

        // Проверяем, что нативный опрос процессов Windows выполняется без паники
        let _ = query_processes();
    }

    #[test]
    fn test_clear_shader_cache_blocks_when_game_running_and_cleans_dirs() {
        let root = std::env::temp_dir().join(format!(
            "shaurmeaw_shadercache_test_{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let sc_dir = root.join("steamapps").join("shadercache").join("1422450");
        let vulkan_dir = sc_dir.join("FOSSILIZE_VULKAN");
        let dx_dir = sc_dir.join("DX11_CACHE");
        fs::create_dir_all(&vulkan_dir).unwrap();
        fs::create_dir_all(&dx_dir).unwrap();
        let vk_file = vulkan_dir.join("pipeline.foz");
        let dx_file = dx_dir.join("shader.bin");
        fs::write(&vk_file, b"vulkan_cache_data").unwrap();
        fs::write(&dx_file, b"dx11_cache_data").unwrap();

        // Пока игра запущена, очистка отклоняется, файлы не удаляются
        let blocked = clear_shader_cache_in_dirs(std::slice::from_ref(&sc_dir), true);
        assert!(blocked.is_err());
        assert!(vk_file.is_file());
        assert!(dx_file.is_file());

        // Когда игра закрыта, очистка удаляет всё содержимое подпапок
        let msg = clear_shader_cache_in_dirs(std::slice::from_ref(&sc_dir), false).unwrap();
        assert!(msg.contains("Vulkan/DX11"));
        assert!(!vk_file.exists());
        assert!(!dx_file.exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_addons_list_toggle_and_conflicts() {
        let root = std::env::temp_dir().join(format!(
            "shaurmeaw_addons_test_{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let addons = addons_dir(&root);
        fs::create_dir_all(&addons).unwrap();

        let vpk1 = addons.join("pak01_dir.vpk");
        let vpk2 = addons.join("pak02_dir.vpk.disabled");
        fs::write(&vpk1, b"123").unwrap();
        fs::write(&vpk2, b"4567").unwrap();
        fs::write(addons.join(".dmm-conflicts.json"), "[{\"a\":1},{\"b\":2}]").unwrap();

        let mods = list_addon_mods(&root);
        assert_eq!(mods.len(), 2);
        assert_eq!(mods[0].name, "pak01_dir.vpk");
        assert!(mods[0].enabled);
        assert_eq!(mods[1].name, "pak02_dir.vpk");
        assert!(!mods[1].enabled);
        assert_eq!(read_dmm_conflicts_count(&root), 2);

        // Выключаем pak01_dir.vpk
        assert!(!toggle_addon_mod(&vpk1).unwrap());
        assert!(addons.join("pak01_dir.vpk.disabled").is_file());
        // Включаем pak02_dir.vpk.disabled
        assert!(toggle_addon_mod(&vpk2).unwrap());
        assert!(addons.join("pak02_dir.vpk").is_file());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_hash_addon_mods_parallel_computes_all_vpk_hashes() {
        let root = std::env::temp_dir().join(format!(
            "shaurmeaw_addons_hash_test_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let addons = addons_dir(&root);
        fs::create_dir_all(&addons).unwrap();

        let payloads: [(&str, Vec<u8>); 4] = [
            ("pak01_dir.vpk", b"alpha mod".to_vec()),
            ("pak02_dir.vpk", vec![0x5Au8; 70 * 1024]),
            ("pak03_dir.vpk.disabled", b"disabled mod bytes".to_vec()),
            ("pak04_dir.vpk", vec![0x11u8; 130 * 1024 + 7]),
        ];
        for (name, data) in &payloads {
            fs::write(addons.join(name), data).unwrap();
        }

        let mods = list_addon_mods(&root);
        assert_eq!(mods.len(), 4);

        let hashes = hash_addon_mods_parallel(&mods);
        assert_eq!(hashes.len(), 4);
        for (entry, (path, res)) in mods.iter().zip(hashes.iter()) {
            assert_eq!(&entry.path, path);
            let raw = fs::read(&entry.path).unwrap();
            let expected = crate::gameinfo_sync::sha256_hex(&raw);
            assert_eq!(res.as_ref().unwrap(), &expected);
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_install_dropped_vpk_roundtrip() {
        let root = std::env::temp_dir().join(format!(
            "shaurmeaw_drop_install_test_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let game = root.join("Deadlock");
        let citadel = game.join("game").join("citadel");
        let staging = root.join("incoming");
        fs::create_dir_all(&citadel).unwrap();
        fs::create_dir_all(&staging).unwrap();
        fs::write(citadel.join("gameinfo.gi"), "GameInfo {}").unwrap();

        let src_vpk = staging.join("skin_pack.vpk");
        fs::write(&src_vpk, b"CUSTOM_VPK_BYTES").unwrap();

        let msg = install_dropped_files(&[src_vpk], &game).unwrap();
        assert!(msg.contains("skin_pack.vpk"));

        assert_eq!(
            fs::read(addons_dir(&game).join("skin_pack.vpk")).unwrap(),
            b"CUSTOM_VPK_BYTES"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_disable_all_addon_mods_disables_only_enabled_vpk() {
        let root = std::env::temp_dir().join(format!(
            "shaurmeaw_disable_mods_test_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let game = root.join("Deadlock");
        let addons = addons_dir(&game);
        fs::create_dir_all(&addons).unwrap();
        fs::write(addons.join("hud.vpk"), b"1").unwrap();
        fs::write(addons.join("sound.vpk"), b"2").unwrap();
        fs::write(addons.join("already_off.vpk.disabled"), b"3").unwrap();

        let count = disable_all_addon_mods(&game).unwrap();
        assert_eq!(count, 2);
        assert!(addons.join("hud.vpk.disabled").is_file());
        assert!(addons.join("sound.vpk.disabled").is_file());
        assert!(addons.join("already_off.vpk.disabled").is_file());
        assert_eq!(disable_all_addon_mods(&game).unwrap(), 0);

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn test_wait_processes_exit_event_and_timeout() {
        let missing_start = std::time::Instant::now();
        assert!(win_procs::wait_processes_exit_by_names(
            &[b"__shaurmeaw_nonexistent_proc_xyz__.exe"],
            Duration::from_millis(300)
        ));
        assert!(missing_start.elapsed() < Duration::from_millis(250));

        assert!(win_procs::wait_pids_exit_verified(
            &[],
            &[],
            Duration::from_millis(50),
            10
        ));
        let self_pid = std::process::id();
        let self_ident = crate::win32_util::ProcessIdentity {
            pid: self_pid,
            creation_time: crate::win32_util::query_process_creation_time(self_pid),
        };
        assert!(!win_procs::wait_pids_exit_verified(
            &[self_ident],
            &[],
            Duration::from_millis(30),
            10
        ));
        // Если creation_time изменился (имитация PID reuse), wait_pids_exit_verified сразу считает исходный процесс завершённым
        assert!(win_procs::wait_pids_exit_verified(
            &[crate::win32_util::ProcessIdentity {
                pid: self_pid,
                creation_time: Some(1),
            }],
            &[],
            Duration::from_millis(200),
            10
        ));
    }

    #[cfg(windows)]
    #[test]
    fn test_rescan_steam_when_missing_and_wm_close_ignores_hidden_windows() {
        let base = std::time::Instant::now();
        let interval = Duration::from_secs(4);
        assert!(!win_procs::should_rescan_steam(true, base, base + Duration::from_secs(10), interval));
        assert!(!win_procs::should_rescan_steam(false, base, base + Duration::from_secs(1), interval));
        assert!(win_procs::should_rescan_steam(false, base, base + Duration::from_secs(5), interval));

        assert!(!win_procs::should_post_wm_close_to_window(false, false, 123, &[123]));
        assert!(!win_procs::should_post_wm_close_to_window(true, true, 123, &[123]));
        assert!(!win_procs::should_post_wm_close_to_window(true, false, 999, &[123]));
        assert!(win_procs::should_post_wm_close_to_window(true, false, 123, &[123]));
    }
}
