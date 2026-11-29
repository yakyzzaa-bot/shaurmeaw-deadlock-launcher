//! Ограничение на запуск единственного экземпляра лаунчера через именованный Mutex Windows.

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;

    use crate::win32_util::{last_error, to_wide_z, WinHandle};

    const ERROR_ACCESS_DENIED: u32 = 5;
    const ERROR_ALREADY_EXISTS: u32 = 183;
    const GW_OWNER: u32 = 4;
    const SYNCHRONIZE: u32 = 0x0010_0000;

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateMutexW(
            lp_mutex_attributes: *mut c_void,
            b_initial_owner: i32,
            lp_name: *const u16,
        ) -> *mut c_void;
        fn OpenMutexW(
            dw_desired_access: u32,
            b_inherit_handle: i32,
            lp_name: *const u16,
        ) -> *mut c_void;
    }

    #[link(name = "user32")]
    extern "system" {
        fn FindWindowW(lp_class_name: *const u16, lp_window_name: *const u16) -> *mut c_void;
        fn EnumWindows(
            lp_enum_func: unsafe extern "system" fn(*mut c_void, isize) -> i32,
            l_param: isize,
        ) -> i32;
        fn GetWindow(h_wnd: *mut c_void, u_cmd: u32) -> *mut c_void;
        fn GetWindowTextW(h_wnd: *mut c_void, lp_string: *mut u16, n_max_count: i32) -> i32;
    }

    /// RAII-обёртка над именованным системным мьютексом Windows.
    pub struct SingleInstanceGuard {
        _handle: Option<WinHandle>,
    }

    impl SingleInstanceGuard {
        /// Захватывает именованный мьютекс. Возвращает `None`, если экземпляр уже запущен.
        pub fn acquire(mutex_name: &str) -> Option<Self> {
            let wide = to_wide_z(mutex_name);
            let Some(handle) = WinHandle::new(unsafe {
                CreateMutexW(std::ptr::null_mut(), 1, wide.as_ptr())
            }) else {
                // Fail-open: в нестандартной песочнице не блокируем старт приложения.
                return Some(Self { _handle: None });
            };
            if last_error() == ERROR_ALREADY_EXISTS {
                return None;
            }
            Some(Self {
                _handle: Some(handle),
            })
        }

        /// Незахватная проверка: активен ли уже именованный мьютекс другого экземпляра.
        pub fn is_active(mutex_name: &str) -> bool {
            let wide = to_wide_z(mutex_name);
            let raw = unsafe { OpenMutexW(SYNCHRONIZE, 0, wide.as_ptr()) };
            if let Some(_handle) = WinHandle::new(raw) {
                return true;
            }
            last_error() == ERROR_ACCESS_DENIED
        }
    }

    struct EnumSearch<'a> {
        substr: &'a str,
        found: *mut c_void,
    }

    unsafe extern "system" fn enum_windows_cb(hwnd: *mut c_void, l_param: isize) -> i32 {
        let search = &mut *(l_param as *mut EnumSearch<'_>);
        if !GetWindow(hwnd, GW_OWNER).is_null() {
            return 1;
        }

        let mut buf = [0u16; 256];
        let copied = GetWindowTextW(hwnd, buf.as_mut_ptr(), 256);
        if copied > 0 {
            if let Some(slice) = buf.get(..copied as usize) {
                let title = String::from_utf16_lossy(slice);
                if title.contains(search.substr) {
                    search.found = hwnd;
                    return 0;
                }
            }
        }
        1
    }

    /// Приводит окно существующего экземпляра на передний план со снятием `WS_EX_TOOLWINDOW`
    /// и возвратом на видимую область монитора.
    pub(crate) fn restore_existing_hwnd(hwnd: *mut c_void) {
        if !hwnd.is_null() {
            crate::tray::bring_window_to_front_ui_thread(hwnd as usize);
        }
    }

    /// Находит главное окно первого экземпляра по точному заголовку (или подстроке) и выводит его на передний план.
    pub fn focus_existing_window(exact_title: &str, fallback_substr: &str) -> bool {
        let wide_title = to_wide_z(exact_title);
        let mut hwnd = unsafe { FindWindowW(std::ptr::null(), wide_title.as_ptr()) };
        if hwnd.is_null() && !fallback_substr.is_empty() {
            let mut search = EnumSearch {
                substr: fallback_substr,
                found: std::ptr::null_mut(),
            };
            unsafe {
                let _ = EnumWindows(
                    enum_windows_cb,
                    std::ptr::from_mut(&mut search) as isize,
                );
            }
            hwnd = search.found;
        }
        if hwnd.is_null() {
            return false;
        }

        restore_existing_hwnd(hwnd);
        true
    }
}

#[cfg(not(windows))]
mod imp {
    pub struct SingleInstanceGuard;

    impl SingleInstanceGuard {
        pub fn acquire(_mutex_name: &str) -> Option<Self> {
            Some(Self)
        }

        pub fn is_active(_mutex_name: &str) -> bool {
            false
        }
    }

    pub fn focus_existing_window(_exact_title: &str, _fallback_substr: &str) -> bool {
        false
    }
}

pub use imp::{focus_existing_window, SingleInstanceGuard};
#[cfg(all(windows, test))]
pub(crate) use imp::restore_existing_hwnd;

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn test_single_instance_mutex_blocks_duplicate_and_releases_on_drop() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(1);
        let name = format!("Local\\ShaurMeaw_TestMutex_{}_{}", std::process::id(), nanos);

        let first = SingleInstanceGuard::acquire(&name);
        assert!(first.is_some(), "Первый захват мьютекса должен быть успешным");
        assert!(
            SingleInstanceGuard::is_active(&name),
            "is_active должен видеть активный мьютекс без повторного захвата"
        );

        let second = SingleInstanceGuard::acquire(&name);
        assert!(second.is_none(), "Повторный захват того же мьютекса должен отклоняться");

        drop(first);
        assert!(
            !SingleInstanceGuard::is_active(&name),
            "После Drop мьютекс не должен считаться активным"
        );

        let third = SingleInstanceGuard::acquire(&name);
        assert!(third.is_some(), "После Drop первого guard мьютекс должен освобождаться");
    }
}
