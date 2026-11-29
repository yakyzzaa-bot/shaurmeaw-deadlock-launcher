//! Безопасная системная оптимизация ПК в 1–2 клика без UAC и без правки `HKLM`.

use std::fs;
use std::path::{Path, PathBuf};

/// Итог очистки временных файлов и системных кэшей.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct JunkCleanReport {
    pub freed_bytes: u64,
    pub freed_mb: u64,
    pub removed_files: usize,
}

/// Итог сжатия рабочего набора памяти процессов `steamwebhelper.exe`.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct SteamTrimReport {
    pub trimmed_procs: u32,
    pub freed_mb: u64,
}

/// Текущая загрузка физической оперативной памяти системы.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemoryStats {
    pub used_bytes: u64,
    pub total_bytes: u64,
    #[allow(dead_code)]
    pub load_pct: u32,
}

impl MemoryStats {
    /// Короткая метка для бейджа во вкладке «Утилиты», например `ОЗУ: 11.4 / 32 ГБ`.
    pub fn badge_label(&self) -> String {
        const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
        let used_gb = self.used_bytes as f64 / GIB;
        let total_gb = (self.total_bytes as f64 / GIB).round();
        format!("ОЗУ: {used_gb:.1} / {total_gb:.0} ГБ")
    }
}

/// Переводит байты в округлённые вниз мегабайты (МиБ).
pub fn bytes_to_mb(bytes: u64) -> u64 {
    bytes / (1024 * 1024)
}

#[cfg(windows)]
fn is_reparse_or_symlink(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    meta.file_type().is_symlink() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
}

#[cfg(not(windows))]
fn is_reparse_or_symlink(meta: &fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

fn should_skip_temp_entry(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|name| {
            let lower = name.to_ascii_lowercase();
            lower.starts_with("shaurmeaw") || lower.starts_with("shaurmeaw_")
        })
}

fn local_app_data_dir() -> Option<PathBuf> {
    if let Some(val) = std::env::var_os("LOCALAPPDATA") {
        let p = PathBuf::from(val);
        if !p.as_os_str().is_empty() {
            return Some(p);
        }
    }
    std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .map(|p| p.join("AppData").join("Local"))
}

fn push_unique_dir(out: &mut Vec<PathBuf>, dir: PathBuf) {
    if dir.is_dir() && !out.contains(&dir) {
        out.push(dir);
    }
}

fn common_junk_dirs() -> Vec<(PathBuf, bool)> {
    let mut dirs = Vec::new();
    let temp = std::env::temp_dir();
    if temp.is_dir() {
        dirs.push((temp, true));
    }

    if let Some(local) = local_app_data_dir() {
        for sub in [
            ["NVIDIA", "DXCache"].as_slice(),
            ["NVIDIA", "GLCache"].as_slice(),
            ["AMD", "DxCache"].as_slice(),
            ["D3DSCache"].as_slice(),
            ["Steam", "htmlcache"].as_slice(),
        ] {
            let mut p = local.clone();
            for seg in sub {
                p.push(seg);
            }
            if p.is_dir() {
                dirs.push((p, false));
            }
        }
    }
    dirs
}

fn deadlock_shader_dirs(steam_path: &Path, game_path: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if !steam_path.as_os_str().is_empty() && steam_path.exists() {
        push_unique_dir(
            &mut out,
            steam_path
                .join("steamapps")
                .join("shadercache")
                .join(crate::steam::APP_ID),
        );
        for lib in crate::steam::library_folders(steam_path) {
            push_unique_dir(
                &mut out,
                lib.join("steamapps")
                    .join("shadercache")
                    .join(crate::steam::APP_ID),
            );
        }
    }
    if let Some(steamapps) = game_path.parent().and_then(|p| p.parent()) {
        push_unique_dir(
            &mut out,
            steamapps
                .join("shadercache")
                .join(crate::steam::APP_ID),
        );
    }
    out
}

fn deadlock_dump_files(game_path: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if game_path.as_os_str().is_empty() {
        return out;
    }
    for dir in [
        game_path.to_path_buf(),
        game_path.join("game").join("bin").join("win64"),
    ] {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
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
    out
}

fn scan_dir_recursive(dir: &Path, skip_shaurmeaw: bool) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut bytes = 0u64;
    for entry in entries.flatten() {
        let p = entry.path();
        if skip_shaurmeaw && should_skip_temp_entry(&p) {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&p) else {
            continue;
        };
        if is_reparse_or_symlink(&meta) {
            continue;
        }
        if meta.is_dir() {
            bytes = bytes.saturating_add(scan_dir_recursive(&p, skip_shaurmeaw));
        } else if meta.is_file() {
            bytes = bytes.saturating_add(meta.len());
        }
    }
    bytes
}

fn clean_dir_contents(dir: &Path, skip_shaurmeaw: bool, report: &mut JunkCleanReport) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if skip_shaurmeaw && should_skip_temp_entry(&p) {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&p) else {
            continue;
        };
        if is_reparse_or_symlink(&meta) {
            continue;
        }
        if meta.is_dir() {
            clean_dir_contents(&p, skip_shaurmeaw, report);
            let _ = fs::remove_dir(&p);
        } else if meta.is_file() {
            let len = meta.len();
            if fs::remove_file(&p).is_ok() {
                report.freed_bytes = report.freed_bytes.saturating_add(len);
                report.removed_files = report.removed_files.saturating_add(1);
            }
        }
    }
}

/// Подсчитывает общий размер временных файлов и кэшей ПК/Steam/GPU (в байтах).
pub fn scan_junk(steam_path: &Path, game_path: &Path, game_running: bool) -> u64 {
    let include_game_targets = !game_running && !crate::tools::is_deadlock_running();
    let mut total = 0u64;

    for (dir, is_temp) in common_junk_dirs() {
        total = total.saturating_add(scan_dir_recursive(&dir, is_temp));
    }

    if include_game_targets {
        for shader_dir in deadlock_shader_dirs(steam_path, game_path) {
            total = total.saturating_add(scan_dir_recursive(&shader_dir, false));
        }
        for dump in deadlock_dump_files(game_path) {
            if let Ok(meta) = fs::symlink_metadata(&dump) {
                if meta.is_file() && !is_reparse_or_symlink(&meta) {
                    total = total.saturating_add(meta.len());
                }
            }
        }
    }
    total
}

/// Безопасно очищает кэши ПК, GPU, браузера Steam, дампы крашей и шейдеры Deadlock,
/// тихо пропуская заблокированные ОС файлы.
pub fn clean_junk(steam_path: &Path, game_path: &Path, game_running: bool) -> JunkCleanReport {
    let include_game_targets = !game_running && !crate::tools::is_deadlock_running();
    let mut report = JunkCleanReport::default();

    for (dir, is_temp) in common_junk_dirs() {
        clean_dir_contents(&dir, is_temp, &mut report);
    }

    if include_game_targets {
        for shader_dir in deadlock_shader_dirs(steam_path, game_path) {
            clean_dir_contents(&shader_dir, false, &mut report);
        }
        for dump in deadlock_dump_files(game_path) {
            if let Ok(meta) = fs::symlink_metadata(&dump) {
                if meta.is_file() && !is_reparse_or_symlink(&meta) {
                    let len = meta.len();
                    if fs::remove_file(&dump).is_ok() {
                        report.freed_bytes = report.freed_bytes.saturating_add(len);
                        report.removed_files = report.removed_files.saturating_add(1);
                    }
                }
            }
        }
    }

    report.freed_mb = bytes_to_mb(report.freed_bytes);
    report
}

#[cfg(windows)]
mod win_impl {
    use std::ffi::c_void;
    use std::mem::zeroed;
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};

    use crate::win32_util::{
        self, WinGuid, WinHandle, GUID_HIGH_PERFORMANCE, PROCESS_QUERY_LIMITED_INFORMATION,
        PROCESS_SET_QUOTA,
    };

    use super::{MemoryStats, SteamTrimReport};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    const SPI_GETMOUSE: u32 = 0x0003;
    const SPI_SETMOUSE: u32 = 0x0004;
    const SPIF_UPDATEINIFILE: u32 = 0x0001;
    const SPIF_SENDCHANGE: u32 = 0x0002;

    #[repr(C)]
    pub(super) struct MemoryStatusEx {
        dw_length: u32,
        dw_memory_load: u32,
        ull_total_phys: u64,
        ull_avail_phys: u64,
        ull_total_page_file: u64,
        ull_avail_page_file: u64,
        ull_total_virtual: u64,
        ull_avail_virtual: u64,
        ull_avail_extended_virtual: u64,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalMemoryStatusEx(lp_buffer: *mut MemoryStatusEx) -> i32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn SystemParametersInfoW(
            ui_action: u32,
            ui_param: u32,
            pv_param: *mut c_void,
            f_win_ini: u32,
        ) -> i32;
    }

    fn find_wallpaper_engine_exe() -> Option<PathBuf> {
        let mut found = None;
        win32_util::for_each_process(|entry| {
            if win32_util::eq_utf16_ascii(&entry.sz_exe_file, b"wallpaper64.exe")
                || win32_util::eq_utf16_ascii(&entry.sz_exe_file, b"wallpaper32.exe")
            {
                if let Some(p) = win32_util::query_process_exe_path(entry.th32_process_id) {
                    if p.is_file() {
                        found = Some(p);
                        return false;
                    }
                }
            }
            true
        });
        found
    }

    fn send_wallpaper_control(exe: &Path, action: &str) -> bool {
        Command::new(exe)
            .args(["-control", action])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_ok()
    }

    /// Сжимает рабочий набор памяти всех процессов `steamwebhelper.exe`,
    /// возвращая суммарный объём освобождённых мегабайт.
    pub fn trim_steam_ram_detailed() -> SteamTrimReport {
        let mut rep = SteamTrimReport::default();
        let mut freed_bytes = 0u64;

        win32_util::for_each_process(|entry| {
            if win32_util::eq_utf16_ascii(&entry.sz_exe_file, b"steamwebhelper.exe")
                && entry.th32_process_id != 0
            {
                if let Some(h) = WinHandle::open_process(
                    PROCESS_SET_QUOTA | PROCESS_QUERY_LIMITED_INFORMATION,
                    entry.th32_process_id,
                ) {
                    let before = win32_util::working_set_bytes(&h).unwrap_or(0);
                    if win32_util::empty_working_set_os(&h) {
                        rep.trimmed_procs = rep.trimmed_procs.saturating_add(1);
                        if let Some(after) = win32_util::working_set_bytes(&h) {
                            freed_bytes = freed_bytes.saturating_add(before.saturating_sub(after));
                        }
                    }
                }
            }
            true
        });

        rep.freed_mb = super::bytes_to_mb(freed_bytes);
        rep
    }

    /// Сжимает рабочий набор ОЗУ `steamwebhelper.exe`, возвращает объём сжатой памяти (МБ).
    #[allow(dead_code)]
    pub fn trim_steam_ram() -> u64 {
        trim_steam_ram_detailed().freed_mb
    }

    /// Скрыто сбрасывает DNS-кэш Windows (`ipconfig /flushdns`) без окна консоли.
    pub fn flush_dns() -> bool {
        let sys_ipconfig = crate::tools::windows_root().join("System32").join("ipconfig.exe");
        let exe = if sys_ipconfig.is_file() {
            sys_ipconfig
        } else {
            PathBuf::from("ipconfig.exe")
        };
        Command::new(exe)
            .arg("/flushdns")
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    /// Проверяет состояние системного параметра «Повышенная точность указателя».
    pub fn is_mouse_accel_enabled() -> bool {
        let mut params = [0i32; 3];
        unsafe {
            SystemParametersInfoW(
                SPI_GETMOUSE,
                0,
                params.as_mut_ptr().cast::<c_void>(),
                0,
            ) != 0
                && params[2] != 0
        }
    }

    /// Включает или отключает «Повышенную точность указателя» Windows (`params[2]`).
    pub fn set_mouse_accel(enabled: bool) -> bool {
        let mut params = [6i32, 10, 1];
        unsafe {
            let _ = SystemParametersInfoW(
                SPI_GETMOUSE,
                0,
                params.as_mut_ptr().cast::<c_void>(),
                0,
            );
            if enabled && params[0] == 0 && params[1] == 0 {
                params[0] = 6;
                params[1] = 10;
            }
            params[2] = i32::from(enabled);
            SystemParametersInfoW(
                SPI_SETMOUSE,
                0,
                params.as_mut_ptr().cast::<c_void>(),
                SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
            ) != 0
        }
    }

    /// Считывает текущую загрузку физической ОЗУ через `GlobalMemoryStatusEx`.
    pub fn get_memory_stats() -> Option<MemoryStats> {
        unsafe {
            let mut ms: MemoryStatusEx = zeroed();
            ms.dw_length = size_of::<MemoryStatusEx>() as u32;
            if GlobalMemoryStatusEx(&raw mut ms) == 0 || ms.ull_total_phys == 0 {
                return None;
            }
            Some(MemoryStats {
                used_bytes: ms.ull_total_phys.saturating_sub(ms.ull_avail_phys),
                total_bytes: ms.ull_total_phys,
                load_pct: ms.dw_memory_load,
            })
        }
    }

    fn open_windows_uri(uri: &str) -> Result<(), String> {
        Command::new(crate::tools::windir_exe("explorer.exe"))
            .arg(uri)
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Не удалось открыть настройки Windows ({uri}): {e}"))
    }

    /// Открывает раздел Windows «Игровой режим».
    pub fn open_gaming_mode_settings() -> Result<(), String> {
        open_windows_uri("ms-settings:gaming-gamemode")
    }

    /// Открывает раздел Windows «Настройки графики» (выбор GPU и HAGS).
    pub fn open_graphics_settings() -> Result<(), String> {
        open_windows_uri("ms-settings:display-advancedgraphics")
    }

    /// RAII-контроллер временных игровых ускорителей на время активного матча Deadlock.
    /// Гарантирует полный откат схемы питания, 1 мс таймера и паузы Wallpaper Engine в `Drop`.
    pub struct GameSessionBoost {
        saved_power_guid: Option<WinGuid>,
        timer_1ms_active: bool,
        paused_wallpaper_exe: Option<PathBuf>,
        power_checked_pid: u32,
        wallpaper_checked_pid: u32,
    }

    impl GameSessionBoost {
        pub fn new() -> Self {
            Self {
                saved_power_guid: None,
                timer_1ms_active: false,
                paused_wallpaper_exe: None,
                power_checked_pid: 0,
                wallpaper_checked_pid: 0,
            }
        }
    }

    impl Default for GameSessionBoost {
        fn default() -> Self {
            Self::new()
        }
    }

    impl GameSessionBoost {
        pub fn is_any_active(&self) -> bool {
            self.saved_power_guid.is_some()
                || self.timer_1ms_active
                || self.paused_wallpaper_exe.is_some()
                || self.power_checked_pid != 0
                || self.wallpaper_checked_pid != 0
        }

        fn activate_power_plan(&mut self) -> bool {
            if self.saved_power_guid.is_some() {
                return false;
            }
            let Some(cur_guid) = win32_util::active_power_scheme() else {
                return false;
            };
            if cur_guid == GUID_HIGH_PERFORMANCE {
                return false;
            }
            if win32_util::set_power_scheme(&GUID_HIGH_PERFORMANCE) {
                self.saved_power_guid = Some(cur_guid);
                true
            } else {
                false
            }
        }

        fn restore_power_plan(&mut self) -> bool {
            let Some(prev) = self.saved_power_guid.take() else {
                return false;
            };
            win32_util::set_power_scheme(&prev)
        }

        /// Синхронизирует ускорители для активного процесса игры `pid`.
        /// Возвращает `true`, если изменилось наблюдаемое состояние бустов.
        pub fn sync_for_game(
            &mut self,
            pid: u32,
            want_power: bool,
            want_timer: bool,
            want_wallpaper: bool,
        ) -> bool {
            if pid == 0 {
                let had_any = self.is_any_active();
                self.restore_all();
                return had_any;
            }

            let mut changed = false;

            if want_power {
                if self.power_checked_pid != pid {
                    if self.activate_power_plan() {
                        changed = true;
                    }
                    self.power_checked_pid = pid;
                }
            } else {
                self.power_checked_pid = 0;
                if self.restore_power_plan() {
                    changed = true;
                }
            }

            if want_timer {
                if !self.timer_1ms_active && win32_util::time_begin_period(1) {
                    self.timer_1ms_active = true;
                    changed = true;
                }
            } else if self.timer_1ms_active {
                win32_util::time_end_period(1);
                self.timer_1ms_active = false;
                changed = true;
            }

            if want_wallpaper {
                if self.wallpaper_checked_pid != pid {
                    self.wallpaper_checked_pid = pid;
                    if self.paused_wallpaper_exe.is_none() {
                        if let Some(exe) = find_wallpaper_engine_exe() {
                            if send_wallpaper_control(&exe, "pause") {
                                self.paused_wallpaper_exe = Some(exe);
                                changed = true;
                            }
                        }
                    }
                }
            } else {
                self.wallpaper_checked_pid = 0;
                if let Some(exe) = self.paused_wallpaper_exe.take() {
                    let _ = send_wallpaper_control(&exe, "play");
                    changed = true;
                }
            }

            changed
        }

        /// Безопасно откатывает все активные бусты времени матча.
        pub fn restore_all(&mut self) {
            self.power_checked_pid = 0;
            self.wallpaper_checked_pid = 0;
            let _ = self.restore_power_plan();
            if self.timer_1ms_active {
                win32_util::time_end_period(1);
                self.timer_1ms_active = false;
            }
            if let Some(exe) = self.paused_wallpaper_exe.take() {
                let _ = send_wallpaper_control(&exe, "play");
            }
        }
    }

    impl Drop for GameSessionBoost {
        fn drop(&mut self) {
            self.restore_all();
        }
    }

    #[cfg(test)]
    pub(super) fn memory_status_struct_size() -> usize {
        size_of::<MemoryStatusEx>()
    }
}

#[cfg(not(windows))]
mod win_impl {
    use super::{MemoryStats, SteamTrimReport};

    pub fn trim_steam_ram_detailed() -> SteamTrimReport {
        SteamTrimReport::default()
    }

    #[allow(dead_code)]
    pub fn trim_steam_ram() -> u64 {
        0
    }

    pub fn flush_dns() -> bool {
        false
    }

    pub fn is_mouse_accel_enabled() -> bool {
        false
    }

    pub fn set_mouse_accel(_enabled: bool) -> bool {
        false
    }

    pub fn get_memory_stats() -> Option<MemoryStats> {
        None
    }

    pub fn open_gaming_mode_settings() -> Result<(), String> {
        Err("Поддерживается только в Windows".to_owned())
    }

    pub fn open_graphics_settings() -> Result<(), String> {
        Err("Поддерживается только в Windows".to_owned())
    }

    pub struct GameSessionBoost;

    impl GameSessionBoost {
        pub fn new() -> Self {
            Self
        }
    }

    impl Default for GameSessionBoost {
        fn default() -> Self {
            Self::new()
        }
    }

    impl GameSessionBoost {

        pub fn is_any_active(&self) -> bool {
            false
        }

        pub fn sync_for_game(
            &mut self,
            _pid: u32,
            _want_power: bool,
            _want_timer: bool,
            _want_wallpaper: bool,
        ) -> bool {
            false
        }

        pub fn restore_all(&mut self) {}
    }

    impl Drop for GameSessionBoost {
        fn drop(&mut self) {}
    }
}

pub use win_impl::{
    flush_dns, get_memory_stats, is_mouse_accel_enabled, open_gaming_mode_settings,
    open_graphics_settings, set_mouse_accel, trim_steam_ram_detailed, GameSessionBoost,
};
#[allow(unused_imports)]
pub use win_impl::trim_steam_ram;

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn test_memory_stats_abi_and_read() {
        assert_eq!(win_impl::memory_status_struct_size(), 64);
        let stats = get_memory_stats().expect("GlobalMemoryStatusEx должен возвращать ОЗУ");
        assert!(stats.total_bytes > 0);
        assert!(stats.badge_label().starts_with("ОЗУ: "));
    }

    #[cfg(windows)]
    #[test]
    fn test_mouse_accel_read_does_not_fail() {
        let _ = is_mouse_accel_enabled();
    }

    #[test]
    fn test_clean_dir_contents_removes_files_and_skips_prefix() {
        let root = std::env::temp_dir().join(format!("pc_opt_test_{}", std::process::id()));
        let sub = root.join("nested");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&sub).unwrap();
        fs::write(sub.join("junk.tmp"), vec![1u8; 4096]).unwrap();
        fs::write(root.join("shaurmeaw_keep.tmp"), vec![2u8; 1024]).unwrap();

        assert_eq!(scan_dir_recursive(&root, true), 4096);
        let mut rep = JunkCleanReport::default();
        clean_dir_contents(&root, true, &mut rep);
        assert_eq!(rep.freed_bytes, 4096);
        assert_eq!(rep.removed_files, 1);
        assert!(root.join("shaurmeaw_keep.tmp").is_file());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_game_session_boost_idle_drop_is_safe() {
        let mut boost = GameSessionBoost::new();
        assert!(!boost.is_any_active());
        assert!(!boost.sync_for_game(0, false, false, false));
        boost.restore_all();
    }
}
