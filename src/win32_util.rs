//! Единые безопасные RAII-обёртки и системные утилиты Win32 FFI.
//!
//! Изолирует общие низкоуровневые вызовы Windows API (`CloseHandle`, `LocalFree`,
//! `LoadLibraryExW(..., LOAD_LIBRARY_SEARCH_SYSTEM32)`, `CreateToolhelp32Snapshot`,
//! `OpenProcess`, `K32GetProcessMemoryInfo`, `PowrProf`) без дублирования `unsafe`-кода
//! в доменных модулях (`game_booster`, `pc_optimizer`, `tools`, `win_http`, `tray`, `single_instance`).

#[cfg(windows)]
mod imp {
    use std::ffi::{c_void, OsStr, OsString};
    use std::mem::zeroed;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::PathBuf;
    #[cfg(test)]
    use std::path::Path;
    use std::ptr::{null, null_mut};
    use std::sync::OnceLock;

    pub const PROCESS_TERMINATE: u32 = 0x0001;
    pub const PROCESS_SET_QUOTA: u32 = 0x0100;
    pub const PROCESS_SET_INFORMATION: u32 = 0x0200;
    pub const PROCESS_QUERY_INFORMATION: u32 = 0x0400;
    pub const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    pub const SYNCHRONIZE: u32 = 0x0010_0000;

    pub const HIGH_PRIORITY_CLASS: u32 = 0x0000_0080;
    pub const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
    pub const NORMAL_PRIORITY_CLASS: u32 = 0x0000_0020;

    pub const STILL_ACTIVE: u32 = 259;
    pub const ERROR_ACCESS_DENIED: u32 = 5;
    pub const ERROR_INVALID_PARAMETER: u32 = 87;
    pub const WAIT_OBJECT_0: u32 = 0x0000_0000;
    pub const WAIT_TIMEOUT: u32 = 0x0000_0102;
    pub const MAX_WAIT_HANDLES: usize = 64;

    const TH32CS_SNAPPROCESS: u32 = 0x0000_0002;
    const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x0000_0800;
    const INVALID_HANDLE_VALUE: *mut c_void = (-1isize) as *mut c_void;

    #[repr(C)]
    #[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
    pub struct WinFileTime {
        pub low: u32,
        pub high: u32,
    }

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub struct ProcessIdentity {
        pub pid: u32,
        pub creation_time: Option<u64>,
    }

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub enum TerminateOutcome {
        AlreadyExited,
        Terminated,
        PidReused,
        Failed,
    }

    #[repr(C)]
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub struct WinGuid {
        pub data1: u32,
        pub data2: u16,
        pub data3: u16,
        pub data4: [u8; 8],
    }

    /// Стандартный GUID схемы питания Windows «Высокая производительность» (`8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c`).
    pub const GUID_HIGH_PERFORMANCE: WinGuid = WinGuid {
        data1: 0x8c5e_7fda,
        data2: 0xe8bf,
        data3: 0x4a96,
        data4: [0x9a, 0x85, 0xa6, 0xe2, 0x3a, 0x8c, 0x63, 0x5c],
    };

    #[repr(C)]
    pub struct ProcessMemoryCounters {
        pub cb: u32,
        pub page_fault_count: u32,
        pub peak_working_set_size: usize,
        pub working_set_size: usize,
        pub quota_peak_paged_pool_usage: usize,
        pub quota_paged_pool_usage: usize,
        pub quota_peak_non_paged_pool_usage: usize,
        pub quota_non_paged_pool_usage: usize,
        pub pagefile_usage: usize,
        pub peak_pagefile_usage: usize,
    }

    #[repr(C)]
    pub struct ProcessEntry32W {
        pub dw_size: u32,
        pub cnt_usage: u32,
        pub th32_process_id: u32,
        pub th32_default_heap_id: usize,
        pub th32_module_id: u32,
        pub cnt_threads: u32,
        pub th32_parent_process_id: u32,
        pub pc_pri_class_base: i32,
        pub dw_flags: u32,
        pub sz_exe_file: [u16; 260],
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetLastError() -> u32;
        fn GetCurrentProcess() -> *mut c_void;
        fn OpenProcess(
            dw_desired_access: u32,
            b_inherit_handle: i32,
            dw_process_id: u32,
        ) -> *mut c_void;
        fn CloseHandle(h_object: *mut c_void) -> i32;
        fn LocalFree(h_mem: *mut c_void) -> *mut c_void;
        fn LoadLibraryExW(
            lp_lib_file_name: *const u16,
            h_file: *mut c_void,
            dw_flags: u32,
        ) -> *mut c_void;
        fn FreeLibrary(h_lib_module: *mut c_void) -> i32;
        fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const u8) -> *const c_void;

        fn CreateToolhelp32Snapshot(dw_flags: u32, th32_process_id: u32) -> *mut c_void;
        fn Process32FirstW(h_snapshot: *mut c_void, lppe: *mut ProcessEntry32W) -> i32;
        fn Process32NextW(h_snapshot: *mut c_void, lppe: *mut ProcessEntry32W) -> i32;
        fn GetExitCodeProcess(h_process: *mut c_void, lp_exit_code: *mut u32) -> i32;
        fn GetProcessTimes(
            h_process: *mut c_void,
            lp_creation_time: *mut WinFileTime,
            lp_exit_time: *mut WinFileTime,
            lp_kernel_time: *mut WinFileTime,
            lp_user_time: *mut WinFileTime,
        ) -> i32;
        fn TerminateProcess(h_process: *mut c_void, u_exit_code: u32) -> i32;
        fn QueryFullProcessImageNameW(
            h_process: *mut c_void,
            dw_flags: u32,
            lp_exe_name: *mut u16,
            lpdw_size: *mut u32,
        ) -> i32;

        fn SetPriorityClass(h_process: *mut c_void, dw_priority_class: u32) -> i32;
        fn GetProcessAffinityMask(
            h_process: *mut c_void,
            lp_process_affinity_mask: *mut usize,
            lp_system_affinity_mask: *mut usize,
        ) -> i32;
        fn SetProcessAffinityMask(h_process: *mut c_void, dw_process_affinity_mask: usize) -> i32;

        fn K32EmptyWorkingSet(h_process: *mut c_void) -> i32;
        fn K32GetProcessMemoryInfo(
            h_process: *mut c_void,
            ppsmem_counters: *mut ProcessMemoryCounters,
            cb: u32,
        ) -> i32;
        fn SetProcessWorkingSetSize(
            h_process: *mut c_void,
            dw_minimum_working_set_size: usize,
            dw_maximum_working_set_size: usize,
        ) -> i32;

        fn CreateEventW(
            lp_event_attributes: *mut c_void,
            b_manual_reset: i32,
            b_initial_state: i32,
            lp_name: *const u16,
        ) -> *mut c_void;
        fn SetEvent(h_event: *mut c_void) -> i32;
        fn WaitForMultipleObjects(
            n_count: u32,
            lp_handles: *const *mut c_void,
            b_wait_all: i32,
            dw_milliseconds: u32,
        ) -> u32;
    }

    #[link(name = "winmm")]
    extern "system" {
        fn timeBeginPeriod(u_period: u32) -> u32;
        fn timeEndPeriod(u_period: u32) -> u32;
    }

    /// RAII-обёртка над системным дескриптором Windows (`CloseHandle` в `Drop`).
    pub struct WinHandle(*mut c_void);

    // Безопасно: дескрипторы ядра Windows (Event, Process, Mutex) допускают передачу/синхронизацию между потоками.
    unsafe impl Send for WinHandle {}
    unsafe impl Sync for WinHandle {}

    impl WinHandle {
        pub fn new(raw: *mut c_void) -> Option<Self> {
            (!raw.is_null() && raw != INVALID_HANDLE_VALUE).then_some(Self(raw))
        }

        pub fn open_process(desired_access: u32, pid: u32) -> Option<Self> {
            if pid == 0 {
                return None;
            }
            Self::new(unsafe { OpenProcess(desired_access, 0, pid) })
        }

        pub fn raw(&self) -> *mut c_void {
            self.0
        }
    }

    impl Drop for WinHandle {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                unsafe {
                    let _ = CloseHandle(self.0);
                }
                self.0 = null_mut();
            }
        }
    }

    /// RAII-обёртка над буфером памяти Windows, выделенным через `LocalAlloc` (`LocalFree` в `Drop`).
    pub struct LocalMemGuard(*mut c_void);

    impl LocalMemGuard {
        pub fn new(ptr: *mut c_void) -> Option<Self> {
            (!ptr.is_null()).then_some(Self(ptr))
        }
    }

    impl Drop for LocalMemGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = LocalFree(self.0);
                }
                self.0 = null_mut();
            }
        }
    }

    /// RAII-обёртка над динамически загруженным `HMODULE` (`FreeLibrary` в `Drop`).
    pub struct LoadedModule(*mut c_void);

    // Безопасно: HMODULE и адреса экспортируемых системных функций процесса постоянны до выгрузки.
    unsafe impl Send for LoadedModule {}
    unsafe impl Sync for LoadedModule {}

    impl LoadedModule {
        /// Загружает системную DLL строго из каталога `System32`, защищая от DLL hijacking.
        pub fn load_system32(dll_name: &str) -> Option<Self> {
            let trimmed = dll_name.trim();
            if trimmed.is_empty()
                || trimmed.contains('\\')
                || trimmed.contains('/')
                || trimmed.contains('\0')
            {
                return None;
            }
            let wide = to_wide_z(trimmed);
            let h = unsafe { LoadLibraryExW(wide.as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
            if !h.is_null() {
                return Some(Self(h));
            }
            // Fallback строго по абсолютному пути System32 (никогда не ищем по текущему каталогу)
            let sys32_path = crate::tools::windows_root().join("System32").join(trimmed);
            if sys32_path.is_file() {
                let path_w = to_wide_os_z(sys32_path.as_os_str());
                let h_abs = unsafe {
                    LoadLibraryExW(path_w.as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32)
                };
                if !h_abs.is_null() {
                    return Some(Self(h_abs));
                }
            }
            None
        }

        /// Возвращает адрес экспортируемой функции по NUL-терминированному ASCII-имени.
        pub fn get_proc(&self, proc_name_z: &[u8]) -> Option<*const c_void> {
            if !proc_name_z.ends_with(&[0]) {
                return None;
            }
            let ptr = unsafe { GetProcAddress(self.0, proc_name_z.as_ptr()) };
            (!ptr.is_null()).then_some(ptr)
        }
    }

    impl Drop for LoadedModule {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = FreeLibrary(self.0);
                }
                self.0 = null_mut();
            }
        }
    }

    type PowerGetActiveSchemeFn = unsafe extern "system" fn(*mut c_void, *mut *mut WinGuid) -> u32;
    type PowerSetActiveSchemeFn = unsafe extern "system" fn(*mut c_void, *const WinGuid) -> u32;

    /// Потокобезопасный клиент `powrprof.dll`, удерживающий `HMODULE` на весь срок жизни указателей.
    pub struct PowrProfApi {
        _module: LoadedModule,
        get_active_scheme: PowerGetActiveSchemeFn,
        set_active_scheme: PowerSetActiveSchemeFn,
    }

    impl PowrProfApi {
        pub fn load() -> Option<Self> {
            let module = LoadedModule::load_system32("powrprof.dll")?;
            let get_raw = module.get_proc(b"PowerGetActiveScheme\0")?;
            let set_raw = module.get_proc(b"PowerSetActiveScheme\0")?;
            // Безопасно: сигнатуры соответствуют MSDN PowrProf API и модуль удерживается внутри Self.
            let get_active_scheme =
                unsafe { std::mem::transmute::<*const c_void, PowerGetActiveSchemeFn>(get_raw) };
            let set_active_scheme =
                unsafe { std::mem::transmute::<*const c_void, PowerSetActiveSchemeFn>(set_raw) };
            Some(Self {
                _module: module,
                get_active_scheme,
                set_active_scheme,
            })
        }

        pub fn active_scheme(&self) -> Option<WinGuid> {
            let mut cur_ptr: *mut WinGuid = null_mut();
            let status = unsafe { (self.get_active_scheme)(null_mut(), &raw mut cur_ptr) };
            let guard = LocalMemGuard::new(cur_ptr.cast::<c_void>())?;
            if status != 0 {
                return None;
            }
            let guid = unsafe { *cur_ptr };
            drop(guard);
            Some(guid)
        }

        pub fn set_scheme(&self, guid: &WinGuid) -> bool {
            unsafe { (self.set_active_scheme)(null_mut(), guid) == 0 }
        }
    }

    fn powrprof_api() -> Option<&'static PowrProfApi> {
        static API: OnceLock<Option<PowrProfApi>> = OnceLock::new();
        API.get_or_init(PowrProfApi::load).as_ref()
    }

    pub fn active_power_scheme() -> Option<WinGuid> {
        powrprof_api()?.active_scheme()
    }

    pub fn set_power_scheme(guid: &WinGuid) -> bool {
        powrprof_api().is_some_and(|api| api.set_scheme(guid))
    }

    /// Преобразует срез `str` в UTF-16 строку с завершающим `NUL` (`\0`) для Win32 API.
    pub fn to_wide_z(s: &str) -> Vec<u16> {
        OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    /// Преобразует `OsStr` (например, путь к файлу) в UTF-16 строку с завершающим `NUL` (`\0`).
    pub fn to_wide_os_z(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    /// O(tlen) zero-allocation сравнение UTF-16 имени (до `NUL`) с ASCII-строкой в нижнем регистре.
    pub fn eq_utf16_ascii(wide: &[u16], target_ascii_lower: &[u8]) -> bool {
        let tlen = target_ascii_lower.len();
        if wide.len() < tlen || wide.get(tlen).is_some_and(|&c| c != 0) {
            return false;
        }
        wide[..tlen]
            .iter()
            .zip(target_ascii_lower)
            .all(|(&w, &b)| w <= 0x7F && (w as u8).to_ascii_lowercase() == b)
    }

    pub fn last_error() -> u32 {
        unsafe { GetLastError() }
    }

    pub fn time_begin_period(period_ms: u32) -> bool {
        unsafe { timeBeginPeriod(period_ms) == 0 }
    }

    pub fn time_end_period(period_ms: u32) {
        unsafe {
            let _ = timeEndPeriod(period_ms);
        }
    }

    pub fn create_auto_reset_event() -> Option<WinHandle> {
        WinHandle::new(unsafe { CreateEventW(null_mut(), 0, 0, null()) })
    }

    pub fn set_event(ev: &WinHandle) {
        unsafe {
            let _ = SetEvent(ev.raw());
        }
    }

    pub fn wait_for_multiple_handles(
        handles: &[*mut c_void],
        wait_all: bool,
        timeout_ms: u32,
    ) -> u32 {
        let count = handles.len().min(MAX_WAIT_HANDLES);
        if count == 0 {
            return u32::MAX;
        }
        unsafe { WaitForMultipleObjects(count as u32, handles.as_ptr(), i32::from(wait_all), timeout_ms) }
    }

    pub fn trim_current_working_set() -> bool {
        unsafe {
            let h = GetCurrentProcess();
            let a = K32EmptyWorkingSet(h) != 0;
            let b = SetProcessWorkingSetSize(h, usize::MAX, usize::MAX) != 0;
            a || b
        }
    }

    pub fn current_working_set_bytes() -> u64 {
        unsafe {
            let mut pmc: ProcessMemoryCounters = zeroed();
            pmc.cb = size_of::<ProcessMemoryCounters>() as u32;
            if K32GetProcessMemoryInfo(GetCurrentProcess(), &raw mut pmc, pmc.cb) != 0 {
                pmc.working_set_size as u64
            } else {
                0
            }
        }
    }

    pub fn working_set_bytes(proc_h: &WinHandle) -> Option<u64> {
        unsafe {
            let mut pmc: ProcessMemoryCounters = zeroed();
            pmc.cb = size_of::<ProcessMemoryCounters>() as u32;
            (K32GetProcessMemoryInfo(proc_h.raw(), &raw mut pmc, pmc.cb) != 0)
                .then_some(pmc.working_set_size as u64)
        }
    }

    pub fn empty_working_set_os(proc_h: &WinHandle) -> bool {
        unsafe { SetProcessWorkingSetSize(proc_h.raw(), usize::MAX, usize::MAX) != 0 }
    }

    pub fn set_process_priority_class(pid: Option<u32>, priority_class: u32) -> bool {
        match pid {
            Some(p) => {
                let Some(h) = WinHandle::open_process(PROCESS_SET_INFORMATION, p) else {
                    return false;
                };
                unsafe { SetPriorityClass(h.raw(), priority_class) != 0 }
            }
            None => unsafe { SetPriorityClass(GetCurrentProcess(), priority_class) != 0 },
        }
    }

    /// Обновляет маску аффинности процесса: вычисляет целевую маску по `(proc_mask, sys_mask)`
    /// и вызывает `SetProcessAffinityMask` только при необходимости.
    pub fn update_process_affinity(
        pid: u32,
        compute_target: impl FnOnce(usize, usize) -> Option<usize>,
    ) -> bool {
        let Some(h) = WinHandle::open_process(PROCESS_SET_INFORMATION | PROCESS_QUERY_INFORMATION, pid)
        else {
            return false;
        };
        let mut proc_mask: usize = 0;
        let mut sys_mask: usize = 0;
        if unsafe { GetProcessAffinityMask(h.raw(), &raw mut proc_mask, &raw mut sys_mask) } == 0
            || sys_mask == 0
        {
            return false;
        }
        let Some(target) = compute_target(proc_mask, sys_mask) else {
            return false;
        };
        if proc_mask == target {
            true
        } else {
            unsafe { SetProcessAffinityMask(h.raw(), target) != 0 }
        }
    }

    /// Классифицирует причину отказа `OpenProcess` для проверки жизни процесса.
    pub(crate) fn classify_open_process_failure(err: u32, in_snapshot: Option<bool>) -> bool {
        match err {
            ERROR_ACCESS_DENIED => in_snapshot.unwrap_or(true),
            ERROR_INVALID_PARAMETER => false,
            _ => false,
        }
    }

    /// Проверяет совпадение процесса по времени запуска и/или имени exe (защита от PID-reuse).
    pub(crate) fn matches_pid_identity(
        expected_creation: Option<u64>,
        actual_creation: Option<u64>,
        expected_names_ascii_lower: &[&[u8]],
        actual_exe_path: Option<&str>,
    ) -> bool {
        if let (Some(ec), Some(ac)) = (expected_creation, actual_creation) {
            if ec != ac {
                return false;
            }
        }
        if !expected_names_ascii_lower.is_empty() {
            if let Some(path) = actual_exe_path {
                let Some(fname) = std::path::Path::new(path).file_name().and_then(|s| s.to_str())
                else {
                    return false;
                };
                let matched = expected_names_ascii_lower
                    .iter()
                    .any(|&target| match std::str::from_utf8(target) {
                        Ok(t) => fname.eq_ignore_ascii_case(t),
                        Err(_) => false,
                    });
                if !matched {
                    return false;
                }
            }
        }
        true
    }

    pub fn query_process_creation_time_by_handle(h: &WinHandle) -> Option<u64> {
        let mut ct = WinFileTime::default();
        let mut et = WinFileTime::default();
        let mut kt = WinFileTime::default();
        let mut ut = WinFileTime::default();
        let ok = unsafe {
            GetProcessTimes(
                h.raw(),
                &raw mut ct,
                &raw mut et,
                &raw mut kt,
                &raw mut ut,
            ) != 0
        };
        ok.then_some((u64::from(ct.high) << 32) | u64::from(ct.low))
    }

    pub fn query_process_creation_time(pid: u32) -> Option<u64> {
        let h = WinHandle::open_process(PROCESS_QUERY_LIMITED_INFORMATION, pid)?;
        query_process_creation_time_by_handle(&h)
    }

    pub fn query_exe_path_by_handle(h: &WinHandle) -> Option<PathBuf> {
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        if unsafe { QueryFullProcessImageNameW(h.raw(), 0, buf.as_mut_ptr(), &raw mut len) } == 0
            || len == 0
        {
            return None;
        }
        let slice = buf.get(..len as usize)?;
        Some(PathBuf::from(OsString::from_wide(slice)))
    }

    fn is_handle_still_active(h: &WinHandle) -> bool {
        let mut exit_code = 0u32;
        unsafe { GetExitCodeProcess(h.raw(), &raw mut exit_code) != 0 && exit_code == STILL_ACTIVE }
    }

    fn snapshot_pid_matches_names(pid: u32, expected_names_ascii_lower: &[&[u8]]) -> Option<bool> {
        if pid == 0 {
            return Some(false);
        }
        let mut found = false;
        let ok = for_each_process(|entry| {
            if entry.th32_process_id == pid {
                found = if expected_names_ascii_lower.is_empty() {
                    true
                } else {
                    expected_names_ascii_lower
                        .iter()
                        .any(|&target| eq_utf16_ascii(&entry.sz_exe_file, target))
                };
                return false;
            }
            true
        });
        ok.then_some(found)
    }

    /// O(1)-проверка, активен ли процесс с заданным PID с корректной обработкой `ERROR_ACCESS_DENIED`.
    #[allow(dead_code)]
    pub fn is_pid_alive(pid: u32) -> bool {
        if pid == 0 {
            return false;
        }
        if let Some(h) = WinHandle::open_process(PROCESS_QUERY_LIMITED_INFORMATION, pid) {
            return is_handle_still_active(&h);
        }
        classify_open_process_failure(last_error(), is_pid_in_snapshot(pid))
    }

    /// Проверяет, что процесс с заданным `ProcessIdentity` всё ещё жив и не был переиспользован другим exe.
    pub fn is_pid_identity_alive(
        ident: ProcessIdentity,
        expected_names_ascii_lower: &[&[u8]],
    ) -> bool {
        if ident.pid == 0 {
            return false;
        }
        if let Some(h) = WinHandle::open_process(PROCESS_QUERY_LIMITED_INFORMATION, ident.pid) {
            if !is_handle_still_active(&h) {
                return false;
            }
            let actual_ct = query_process_creation_time_by_handle(&h);
            let actual_exe = query_exe_path_by_handle(&h);
            return matches_pid_identity(
                ident.creation_time,
                actual_ct,
                expected_names_ascii_lower,
                actual_exe.as_deref().and_then(|p| p.to_str()),
            );
        }
        let err = last_error();
        let snap = snapshot_pid_matches_names(ident.pid, expected_names_ascii_lower);
        classify_open_process_failure(err, snap)
    }

    /// Атомарно верифицирует PID через общий `WinHandle` (по времени создания и имени образа)
    /// перед вызовом `TerminateProcess`, исключая гонку переиспользования PID.
    pub fn terminate_pid_verified(
        ident: ProcessIdentity,
        expected_names_ascii_lower: &[&[u8]],
        exit_code: u32,
    ) -> TerminateOutcome {
        if ident.pid == 0 {
            return TerminateOutcome::AlreadyExited;
        }
        if let Some(h) =
            WinHandle::open_process(PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION, ident.pid)
        {
            if !is_handle_still_active(&h) {
                return TerminateOutcome::AlreadyExited;
            }
            let actual_ct = query_process_creation_time_by_handle(&h);
            let actual_exe = query_exe_path_by_handle(&h);
            if !matches_pid_identity(
                ident.creation_time,
                actual_ct,
                expected_names_ascii_lower,
                actual_exe.as_deref().and_then(|p| p.to_str()),
            ) {
                return TerminateOutcome::PidReused;
            }
            if unsafe { TerminateProcess(h.raw(), exit_code) != 0 } {
                return TerminateOutcome::Terminated;
            }
            return if is_handle_still_active(&h) {
                TerminateOutcome::Failed
            } else {
                TerminateOutcome::AlreadyExited
            };
        }

        if is_pid_identity_alive(ident, expected_names_ascii_lower) {
            TerminateOutcome::Failed
        } else {
            TerminateOutcome::AlreadyExited
        }
    }

    #[allow(dead_code)]
    pub fn terminate_pid(pid: u32, exit_code: u32) -> bool {
        matches!(
            terminate_pid_verified(
                ProcessIdentity {
                    pid,
                    creation_time: None,
                },
                &[],
                exit_code
            ),
            TerminateOutcome::Terminated
        )
    }

    /// Проверяет наличие PID в снимке процессов `CreateToolhelp32Snapshot`.
    pub fn is_pid_in_snapshot(pid: u32) -> Option<bool> {
        if pid == 0 {
            return Some(false);
        }
        let mut found = false;
        let ok = for_each_process(|entry| {
            if entry.th32_process_id == pid {
                found = true;
                return false;
            }
            true
        });
        ok.then_some(found)
    }

    /// Ожидает завершения процесса `pid` до `timeout_ms` через `OpenProcess(SYNCHRONIZE)` + `WaitForMultipleObjects`
    /// с безопасным fallback на снимок процессов при `ERROR_ACCESS_DENIED`.
    pub fn wait_pid_exit(pid: u32, timeout_ms: u32) -> bool {
        if pid == 0 {
            return true;
        }
        if pid == std::process::id() {
            return false;
        }
        if let Some(h) = WinHandle::open_process(SYNCHRONIZE, pid) {
            let handles = [h.raw()];
            return wait_for_multiple_handles(&handles, false, timeout_ms) == WAIT_OBJECT_0;
        }
        if last_error() != ERROR_ACCESS_DENIED && is_pid_in_snapshot(pid) == Some(false) {
            return true;
        }
        let deadline = std::time::Instant::now()
            + std::time::Duration::from_millis(u64::from(timeout_ms));
        loop {
            if is_pid_in_snapshot(pid) == Some(false) {
                return true;
            }
            let now = std::time::Instant::now();
            if now >= deadline {
                return false;
            }
            std::thread::sleep(
                deadline
                    .saturating_duration_since(now)
                    .min(std::time::Duration::from_millis(50)),
            );
        }
    }

    /// Перебирает процессы через `CreateToolhelp32Snapshot`; остановка при возврате `false` из `visitor`.
    pub fn for_each_process(mut visitor: impl FnMut(&ProcessEntry32W) -> bool) -> bool {
        let Some(snap) = WinHandle::new(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) })
        else {
            return false;
        };

        let mut entry: ProcessEntry32W = unsafe { zeroed() };
        entry.dw_size = size_of::<ProcessEntry32W>() as u32;

        if unsafe { Process32FirstW(snap.raw(), &raw mut entry) } != 0 {
            loop {
                if !visitor(&entry)
                    || unsafe { Process32NextW(snap.raw(), &raw mut entry) } == 0
                {
                    break;
                }
            }
        }
        true
    }

    pub fn query_process_exe_path(pid: u32) -> Option<PathBuf> {
        let h = WinHandle::open_process(PROCESS_QUERY_LIMITED_INFORMATION, pid)?;
        query_exe_path_by_handle(&h)
    }

    #[cfg(test)]
    pub(crate) fn path_wide_len_for_test(p: &Path) -> usize {
        to_wide_os_z(p.as_os_str()).len()
    }
}

#[cfg(windows)]
pub use imp::*;

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn test_loaded_module_raii_and_powrprof_safety() {
        // Системная DLL powrprof.dll загружается из System32, и её символы резолвятся без утечки HMODULE
        let api = PowrProfApi::load().expect("powrprof.dll должен загружаться из System32");
        assert!(api.active_scheme().is_some());

        // Несуществующий символ и небезопасный путь отклоняются без утечки дескриптора
        let module = LoadedModule::load_system32("powrprof.dll").unwrap();
        assert!(module.get_proc(b"__ShaurMeawNonExistentSymbol__\0").is_none());
        assert!(module.get_proc(b"PowerGetActiveScheme").is_none()); // без завершающего NUL
        drop(module);

        assert!(LoadedModule::load_system32("..\\evil.dll").is_none());
        assert!(LoadedModule::load_system32("__nonexistent_shaurmeaw__.dll").is_none());
    }

    #[test]
    fn test_win32_structs_and_helpers_abi() {
        #[cfg(target_arch = "x86_64")]
        {
            assert_eq!(size_of::<ProcessMemoryCounters>(), 72);
            assert_eq!(size_of::<ProcessEntry32W>(), 568);
        }
        assert_eq!(size_of::<WinGuid>(), 16);
        assert_eq!(to_wide_z("ab"), vec![b'a' as u16, b'b' as u16, 0]);
        assert_eq!(path_wide_len_for_test(Path::new("abc")), 4);
        assert!(WinHandle::new(std::ptr::null_mut()).is_none());
        assert!(WinHandle::new((-1isize) as *mut std::ffi::c_void).is_none());
        assert!(WinHandle::open_process(PROCESS_QUERY_LIMITED_INFORMATION, 0).is_none());
        assert!(is_pid_alive(std::process::id()));
        assert!(!is_pid_alive(0));
        assert!(wait_pid_exit(0, 10));
        assert!(!wait_pid_exit(std::process::id(), 5));

        use std::os::windows::process::CommandExt;
        let cmd = crate::tools::windir_exe("cmd.exe");
        if cmd.is_file() {
            let mut child = std::process::Command::new(cmd)
                .args(["/C", "exit", "0"])
                .creation_flags(0x0800_0000)
                .spawn()
                .expect("cmd.exe должен запускаться");
            let child_pid = child.id();
            assert!(wait_pid_exit(child_pid, 3_000));
            let _ = child.wait();
        }
    }

    #[test]
    fn test_error_access_denied_is_alive_and_pid_identity_guard() {
        assert!(classify_open_process_failure(ERROR_ACCESS_DENIED, Some(true)));
        assert!(classify_open_process_failure(ERROR_ACCESS_DENIED, None));
        assert!(!classify_open_process_failure(ERROR_ACCESS_DENIED, Some(false)));
        assert!(!classify_open_process_failure(ERROR_INVALID_PARAMETER, Some(false)));

        assert!(!matches_pid_identity(
            Some(100),
            Some(200),
            &[b"deadlock.exe"],
            Some(r"C:\game\deadlock.exe")
        ));
        assert!(!matches_pid_identity(
            Some(100),
            Some(100),
            &[b"deadlock.exe"],
            Some(r"C:\Windows\System32\notepad.exe")
        ));
        assert!(matches_pid_identity(
            Some(100),
            Some(100),
            &[b"deadlock.exe"],
            Some(r"C:\Games\Deadlock\bin\DEADLOCK.EXE")
        ));

        // По реальному собственному PID: неверное время создания и имя надёжно блокируют убийство (PidReused)
        let self_pid = std::process::id();
        assert_eq!(
            terminate_pid_verified(
                ProcessIdentity {
                    pid: self_pid,
                    creation_time: Some(1),
                },
                &[b"deadlock.exe"],
                1
            ),
            TerminateOutcome::PidReused
        );
        assert_eq!(
            terminate_pid_verified(
                ProcessIdentity {
                    pid: self_pid,
                    creation_time: query_process_creation_time(self_pid),
                },
                &[b"deadlock.exe"],
                1
            ),
            TerminateOutcome::PidReused
        );
    }
}
