//! Единый потокобезопасный HTTPS-клиент поверх системного Windows `winhttp.dll`.
//!
//! Обеспечивает:
//! - строгий TLS 1.2 / 1.3 с системной проверкой сертификатов ОС (без отключения валидации);
//! - автоматический выбор прокси (`WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY` с fallback на `DEFAULT_PROXY`);
//! - ручную обработку редиректов (`WINHTTP_OPTION_REDIRECT_POLICY_NEVER`) с проверкой каждого hop;
//! - защиту заголовков от CRLF/NUL-инъекций и потоковое чтение чанками без буферизации бинарников в RAM.

use std::time::Duration;

pub const DEFAULT_MAX_REDIRECTS: usize = 5;
pub const STREAM_BUF_SIZE: usize = 32 * 1024;

/// Параметры HTTPS-запроса для `win_http`.
pub struct HttpRequestOptions<'a> {
    pub user_agent: &'a str,
    pub accept: Option<&'a str>,
    pub connect_timeout_ms: i32,
    pub receive_timeout_ms: i32,
    pub total_deadline: Duration,
    pub max_redirects: usize,
}

/// Проверяет значение HTTP-заголовка: запрещает пустой `User-Agent`, `\r`, `\n` и нулевой байт.
pub fn validate_header_value(val: &str) -> Result<(), String> {
    if val.trim().is_empty() {
        return Err("HTTP-заголовок не может быть пустым".to_owned());
    }
    if val.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0) {
        return Err("HTTP-заголовок содержит недопустимые управляющие символы".to_owned());
    }
    Ok(())
}

fn normalize_url_path(raw: &str) -> String {
    let trailing_slash = raw == "/"
        || raw.ends_with('/')
        || raw == "."
        || raw == ".."
        || raw.ends_with("/.")
        || raw.ends_with("/..");
    let mut out: Vec<&str> = Vec::new();
    for seg in raw.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                let _ = out.pop();
            }
            s => out.push(s),
        }
    }
    if out.is_empty() {
        return "/".to_owned();
    }
    let mut joined = String::with_capacity(raw.len().max(2));
    for s in out {
        joined.push('/');
        joined.push_str(s);
    }
    if trailing_slash {
        joined.push('/');
    }
    joined
}

/// Разрешает абсолютный или относительный заголовок `Location` относительно `base_url`,
/// строго блокируя понижение протокола (`http://`), protocol-relative `//` и небезопасные схемы.
pub fn resolve_redirect_location(base_url: &str, location: &str) -> Result<String, String> {
    let trimmed = location.trim();
    if trimmed.is_empty()
        || trimmed
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
    {
        return Err("Некорректный заголовок Location при перенаправлении".to_owned());
    }

    if trimmed
        .get(..8)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("https://"))
    {
        return Ok(format!("https://{}", &trimmed[8..]));
    }

    if trimmed.starts_with("//") {
        return Err("Заблокировано перенаправление со скрытой схемой '//'".to_owned());
    }

    let first_delim = trimmed.find(['/', '?', '#']).unwrap_or(trimmed.len());
    if trimmed[..first_delim].contains(':') {
        return Err("Заблокирован небезопасный протокол перенаправления".to_owned());
    }

    let base_parts = crate::security::parse_https_url_parts(base_url)?;
    let mut origin = format!("https://{}", base_parts.host);
    if let Some(port) = base_parts.port {
        origin.push(':');
        origin.push_str(port);
    }

    let base_without_frag = base_parts.path.split('#').next().unwrap_or("/");
    let (base_path_raw, base_query_opt) = match base_without_frag.split_once('?') {
        Some((p, q)) => (if p.is_empty() { "/" } else { p }, Some(q)),
        None => (
            if base_without_frag.is_empty() {
                "/"
            } else {
                base_without_frag
            },
            None,
        ),
    };
    let base_path_norm = normalize_url_path(base_path_raw);

    if trimmed.starts_with('#') {
        return match base_query_opt {
            Some(q) => Ok(format!("{origin}{base_path_norm}?{q}{trimmed}")),
            None => Ok(format!("{origin}{base_path_norm}{trimmed}")),
        };
    }

    if trimmed.starts_with('?') {
        return Ok(format!("{origin}{base_path_norm}{trimmed}"));
    }

    let suffix_idx = trimmed.find(['?', '#']).unwrap_or(trimmed.len());
    let (rel_path, rel_suffix) = trimmed.split_at(suffix_idx);

    if rel_path.starts_with('/') {
        let norm = normalize_url_path(rel_path);
        return Ok(format!("{origin}{norm}{rel_suffix}"));
    }

    let dir_prefix = match base_path_norm.rfind('/') {
        Some(idx) => &base_path_norm[..=idx],
        None => "/",
    };
    let combined = format!("{dir_prefix}{rel_path}");
    let norm = normalize_url_path(&combined);
    Ok(format!("{origin}{norm}{rel_suffix}"))
}

/// Ограниченный по объёму накопитель UTF-8 текста с проверкой на нулевые байты.
pub struct LimitedUtf8Sink {
    buf: Vec<u8>,
    max_bytes: usize,
    reject_nul: bool,
}

impl LimitedUtf8Sink {
    pub fn new(max_bytes: usize, reject_nul: bool) -> Self {
        Self {
            buf: Vec::with_capacity(max_bytes.min(8 * 1024)),
            max_bytes,
            reject_nul,
        }
    }

    pub fn push_chunk(&mut self, chunk: &[u8]) -> Result<(), String> {
        if self.buf.len().saturating_add(chunk.len()) > self.max_bytes {
            return Err(format!(
                "Скачиваемый ответ превышает допустимый лимит {} байт",
                self.max_bytes
            ));
        }
        if self.reject_nul && chunk.contains(&0) {
            return Err("Скачанный ответ содержит бинарные нулевые байты вместо текста".to_owned());
        }
        self.buf.extend_from_slice(chunk);
        Ok(())
    }

    pub fn finish(self) -> Result<String, String> {
        String::from_utf8(self.buf)
            .map_err(|_| "Скачанный файл не является валидным UTF-8 текстом".to_owned())
    }
}

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use std::mem::zeroed;
    use std::ptr::{null, null_mut};
    use std::time::Instant;

    use crate::win32_util::{last_error, to_wide_z};

    use super::{
        resolve_redirect_location, validate_header_value, HttpRequestOptions, LimitedUtf8Sink,
        STREAM_BUF_SIZE,
    };

    const WINHTTP_ACCESS_TYPE_DEFAULT_PROXY: u32 = 0;
    const WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY: u32 = 4;
    const WINHTTP_FLAG_SECURE: u32 = 0x0080_0000;
    const WINHTTP_OPTION_SECURE_PROTOCOLS: u32 = 84;
    const WINHTTP_OPTION_REDIRECT_POLICY: u32 = 88;
    const WINHTTP_OPTION_REDIRECT_POLICY_NEVER: u32 = 0;
    const WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2: u32 = 0x0000_0800;
    const WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3: u32 = 0x0000_2000;
    const WINHTTP_QUERY_STATUS_CODE: u32 = 19;
    const WINHTTP_QUERY_LOCATION: u32 = 33;
    const WINHTTP_QUERY_FLAG_NUMBER: u32 = 0x2000_0000;
    const INTERNET_SCHEME_HTTP: i32 = 1;
    const INTERNET_SCHEME_HTTPS: i32 = 2;
    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;

    #[repr(C)]
    struct UrlComponentsW {
        dw_struct_size: u32,
        lpsz_scheme: *mut u16,
        dw_scheme_length: u32,
        n_scheme: i32,
        lpsz_host_name: *mut u16,
        dw_host_name_length: u32,
        n_port: u16,
        lpsz_user_name: *mut u16,
        dw_user_name_length: u32,
        lpsz_password: *mut u16,
        dw_password_length: u32,
        lpsz_url_path: *mut u16,
        dw_url_path_length: u32,
        lpsz_extra_info: *mut u16,
        dw_extra_info_length: u32,
    }

    #[link(name = "winhttp")]
    extern "system" {
        fn WinHttpOpen(
            psz_agent_w: *const u16,
            dw_access_type: u32,
            psz_proxy_w: *const u16,
            psz_proxy_bypass_w: *const u16,
            dw_flags: u32,
        ) -> *mut c_void;
        fn WinHttpCloseHandle(h_internet: *mut c_void) -> i32;
        fn WinHttpSetTimeouts(
            h_internet: *mut c_void,
            n_resolve_timeout: i32,
            n_connect_timeout: i32,
            n_send_timeout: i32,
            n_receive_timeout: i32,
        ) -> i32;
        fn WinHttpSetOption(
            h_internet: *mut c_void,
            dw_option: u32,
            lp_buffer: *const c_void,
            dw_buffer_length: u32,
        ) -> i32;
        fn WinHttpCrackUrl(
            pwsz_url: *const u16,
            dw_url_length: u32,
            dw_flags: u32,
            lp_url_components: *mut UrlComponentsW,
        ) -> i32;
        fn WinHttpConnect(
            h_session: *mut c_void,
            pswz_server_name: *const u16,
            n_server_port: u16,
            dw_reserved: u32,
        ) -> *mut c_void;
        fn WinHttpOpenRequest(
            h_connect: *mut c_void,
            pwsz_verb: *const u16,
            pwsz_object_name: *const u16,
            pwsz_version: *const u16,
            pwsz_referrer: *const u16,
            ppwsz_accept_types: *const *const u16,
            dw_flags: u32,
        ) -> *mut c_void;
        fn WinHttpSendRequest(
            h_request: *mut c_void,
            lpsz_headers: *const u16,
            dw_headers_length: u32,
            lp_optional: *mut c_void,
            dw_optional_length: u32,
            dw_total_length: u32,
            dw_context: usize,
        ) -> i32;
        fn WinHttpReceiveResponse(h_request: *mut c_void, lp_reserved: *mut c_void) -> i32;
        fn WinHttpQueryHeaders(
            h_request: *mut c_void,
            dw_info_level: u32,
            pwsz_name: *const u16,
            lp_buffer: *mut c_void,
            lpdw_buffer_length: *mut u32,
            lpdw_index: *mut u32,
        ) -> i32;
        fn WinHttpReadData(
            h_request: *mut c_void,
            lp_buffer: *mut c_void,
            dw_number_of_bytes_to_read: u32,
            lpdw_number_of_bytes_read: *mut u32,
        ) -> i32;
    }

    struct HttpHandle(*mut c_void);

    impl Drop for HttpHandle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = WinHttpCloseHandle(self.0);
                }
                self.0 = null_mut();
            }
        }
    }

    #[derive(Debug, PartialEq, Eq)]
    pub struct ParsedUrl {
        pub is_https: bool,
        pub host: String,
        pub port: u16,
        pub path_and_query: String,
    }

    fn last_err(stage: &str) -> String {
        let code = last_error();
        format!("Ошибка сети WinHTTP ({stage}, код {code})")
    }

    pub(super) fn compute_hop_timeouts_ms(
        connect_ms: i32,
        receive_ms: i32,
        total_deadline: std::time::Duration,
        elapsed: std::time::Duration,
    ) -> Option<(i32, i32)> {
        let rem = total_deadline.checked_sub(elapsed)?;
        if rem.is_zero() {
            return None;
        }
        let rem_ms = i32::try_from(rem.as_millis()).unwrap_or(i32::MAX).max(1);
        Some((connect_ms.clamp(1, rem_ms), receive_ms.clamp(1, rem_ms)))
    }

    type IdnToAsciiFn = unsafe extern "system" fn(u32, *const u16, i32, *mut u16, i32) -> i32;

    fn resolve_idn_to_ascii_fn(
    ) -> Option<(&'static crate::win32_util::LoadedModule, IdnToAsciiFn)> {
        use std::sync::OnceLock;
        static API: OnceLock<Option<(crate::win32_util::LoadedModule, IdnToAsciiFn)>> =
            OnceLock::new();
        API.get_or_init(|| {
            for dll in ["normaliz.dll", "kernel32.dll"] {
                if let Some(module) = crate::win32_util::LoadedModule::load_system32(dll) {
                    if let Some(raw) = module.get_proc(b"IdnToAscii\0") {
                        // Безопасно: прототип IdnToAscii из MSDN; LoadedModule удерживается в OnceLock.
                        let func =
                            unsafe { std::mem::transmute::<*const c_void, IdnToAsciiFn>(raw) };
                        return Some((module, func));
                    }
                }
            }
            None
        })
        .as_ref()
        .map(|(m, f)| (m, *f))
    }

    fn idn_to_ascii(host: &str) -> Result<String, String> {
        if host.is_ascii() {
            return Ok(host.to_owned());
        }
        let Some((_mod_guard, idn_fn)) = resolve_idn_to_ascii_fn() else {
            return Err("Системная поддержка IDN (Normaliz.dll) недоступна".into());
        };
        let wide: Vec<u16> = host.encode_utf16().collect();
        let in_len =
            i32::try_from(wide.len()).map_err(|_| "Слишком длинное доменное имя".to_owned())?;
        if in_len == 0 {
            return Err("В ссылке не указан хост".into());
        }
        let needed = unsafe { idn_fn(0, wide.as_ptr(), in_len, null_mut(), 0) };
        if needed <= 0 {
            return Err(last_err("преобразование IDN-домена"));
        }
        let mut out = vec![0u16; needed as usize];
        let written = unsafe { idn_fn(0, wide.as_ptr(), in_len, out.as_mut_ptr(), needed) };
        if written <= 0 {
            return Err(last_err("преобразование IDN-домена"));
        }
        Ok(String::from_utf16_lossy(&out[..written as usize])
            .trim_end_matches('\0')
            .to_owned())
    }

    /// Разбирает URL через `WinHttpCrackUrl`, отрезая `#fragment` и приводя IDN к Punycode.
    pub fn crack_url(url: &str) -> Result<ParsedUrl, String> {
        let trimmed = url.trim();
        let before_frag = trimmed.split('#').next().unwrap_or(trimmed);
        let url_no_nul: Vec<u16> = before_frag.encode_utf16().collect();
        if url_no_nul.is_empty() || url_no_nul.contains(&0) {
            return Err("Укажите корректный URL".into());
        }
        let buf_len = url_no_nul.len() + 16;
        let mut scheme = vec![0u16; buf_len];
        let mut host = vec![0u16; buf_len];
        let mut path = vec![0u16; buf_len];
        let mut extra = vec![0u16; buf_len];

        let mut url_z = url_no_nul.clone();
        url_z.push(0);

        let mut comps: UrlComponentsW = unsafe { zeroed() };
        comps.dw_struct_size = size_of::<UrlComponentsW>() as u32;
        comps.lpsz_scheme = scheme.as_mut_ptr();
        comps.dw_scheme_length = scheme.len() as u32;
        comps.lpsz_host_name = host.as_mut_ptr();
        comps.dw_host_name_length = host.len() as u32;
        comps.lpsz_url_path = path.as_mut_ptr();
        comps.dw_url_path_length = path.len() as u32;
        comps.lpsz_extra_info = extra.as_mut_ptr();
        comps.dw_extra_info_length = extra.len() as u32;

        let ok = unsafe {
            WinHttpCrackUrl(
                url_z.as_ptr(),
                url_no_nul.len() as u32,
                0,
                &raw mut comps,
            )
        };
        if ok == 0 {
            return Err(last_err("разбор URL"));
        }

        let is_https = match comps.n_scheme {
            INTERNET_SCHEME_HTTPS => true,
            INTERNET_SCHEME_HTTP => false,
            _ => return Err("Поддерживаются только ссылки https://".into()),
        };

        let host_len = (comps.dw_host_name_length as usize).min(host.len());
        let host_raw = String::from_utf16_lossy(&host[..host_len]);
        if host_raw.is_empty() {
            return Err("В ссылке не указан хост".into());
        }
        let host_s = idn_to_ascii(&host_raw)?;

        let path_len = (comps.dw_url_path_length as usize).min(path.len());
        let extra_len = (comps.dw_extra_info_length as usize).min(extra.len());
        let path_s = String::from_utf16_lossy(&path[..path_len]);
        let extra_raw = String::from_utf16_lossy(&extra[..extra_len]);
        let extra_s = extra_raw.split('#').next().unwrap_or(&extra_raw);
        let mut path_and_query = if path_s.is_empty() {
            format!("/{extra_s}")
        } else {
            format!("{path_s}{extra_s}")
        };
        if !path_and_query.starts_with('/') {
            path_and_query.insert(0, '/');
        }

        Ok(ParsedUrl {
            is_https,
            host: host_s,
            port: comps.n_port,
            path_and_query,
        })
    }

    fn query_location_header(req_handle: *mut c_void) -> Result<String, String> {
        let mut byte_len: u32 = 0;
        let ok = unsafe {
            WinHttpQueryHeaders(
                req_handle,
                WINHTTP_QUERY_LOCATION,
                null(),
                null_mut(),
                &raw mut byte_len,
                null_mut(),
            )
        };
        if ok == 0 {
            let err = last_error();
            if err != ERROR_INSUFFICIENT_BUFFER {
                return Err("Сервер вернул перенаправление без заголовка Location".to_owned());
            }
        }
        if byte_len == 0 || byte_len > 16 * 1024 {
            return Err("Некорректный или слишком длинный заголовок Location".to_owned());
        }

        let u16_len = (byte_len as usize).div_ceil(2) + 1;
        let mut buf = vec![0u16; u16_len];
        let mut actual_bytes = byte_len;
        if unsafe {
            WinHttpQueryHeaders(
                req_handle,
                WINHTTP_QUERY_LOCATION,
                null(),
                buf.as_mut_ptr().cast::<c_void>(),
                &raw mut actual_bytes,
                null_mut(),
            )
        } == 0
        {
            return Err(last_err("чтение заголовка Location"));
        }
        let char_count = (actual_bytes as usize / 2).min(buf.len());
        let raw = String::from_utf16_lossy(&buf[..char_count]);
        let clean = raw.trim_end_matches('\0').trim().to_owned();
        if clean.is_empty() {
            return Err("Сервер вернул пустой заголовок Location".to_owned());
        }
        Ok(clean)
    }

    /// Выполняет потоковый HTTPS GET с ручной проверкой каждого хопа редиректа, DNS-защитой и системным TLS.
    pub fn get_streaming<AllowFn, ChunkFn>(
        initial_url: &str,
        opts: &HttpRequestOptions<'_>,
        allow_url: AllowFn,
        mut on_chunk: ChunkFn,
    ) -> Result<(), String>
    where
        AllowFn: Fn(&str) -> Result<(), String>,
        ChunkFn: FnMut(&[u8]) -> Result<(), String>,
    {
        validate_header_value(opts.user_agent)?;
        let accept_header = match opts.accept {
            Some(a) => {
                validate_header_value(a)?;
                Some(to_wide_z(&format!("Accept: {a}\r\n")))
            }
            None => None,
        };

        let started = Instant::now();
        let ua_w = to_wide_z(opts.user_agent.trim());

        let raw_session = unsafe {
            let automatic = WinHttpOpen(
                ua_w.as_ptr(),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                null(),
                null(),
                0,
            );
            if automatic.is_null() {
                // Запасной режим прокси для Windows 7 / систем без WinHTTP automatic proxy
                WinHttpOpen(
                    ua_w.as_ptr(),
                    WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
                    null(),
                    null(),
                    0,
                )
            } else {
                automatic
            }
        };
        if raw_session.is_null() {
            return Err(last_err("WinHttpOpen"));
        }
        let session = HttpHandle(raw_session);

        unsafe {
            let _ = WinHttpSetTimeouts(
                session.0,
                opts.connect_timeout_ms,
                opts.connect_timeout_ms,
                opts.connect_timeout_ms,
                opts.receive_timeout_ms,
            );
            let mut tls_both =
                WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2 | WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3;
            if WinHttpSetOption(
                session.0,
                WINHTTP_OPTION_SECURE_PROTOCOLS,
                std::ptr::from_ref(&tls_both).cast::<c_void>(),
                size_of::<u32>() as u32,
            ) == 0
            {
                tls_both = WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2;
                let _ = WinHttpSetOption(
                    session.0,
                    WINHTTP_OPTION_SECURE_PROTOCOLS,
                    std::ptr::from_ref(&tls_both).cast::<c_void>(),
                    size_of::<u32>() as u32,
                );
            }
            let redir_never = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
            let _ = WinHttpSetOption(
                session.0,
                WINHTTP_OPTION_REDIRECT_POLICY,
                std::ptr::from_ref(&redir_never).cast::<c_void>(),
                size_of::<u32>() as u32,
            );
        }

        let method_w = to_wide_z("GET");
        let mut current_url = initial_url.trim().to_owned();

        for hop in 0..=opts.max_redirects {
            let Some((hop_conn_ms, hop_recv_ms)) = compute_hop_timeouts_ms(
                opts.connect_timeout_ms,
                opts.receive_timeout_ms,
                opts.total_deadline,
                started.elapsed(),
            ) else {
                return Err("Превышен общий таймаут HTTPS-загрузки".to_owned());
            };

            allow_url(&current_url)?;
            crate::security::verify_host_public_dns(&current_url)?;

            let parsed = crack_url(&current_url)?;
            if !parsed.is_https {
                return Err("Разрешены только защищённые ссылки https://".to_owned());
            }

            let host_w = to_wide_z(&parsed.host);
            let raw_conn = unsafe { WinHttpConnect(session.0, host_w.as_ptr(), parsed.port, 0) };
            if raw_conn.is_null() {
                return Err(last_err("WinHttpConnect"));
            }
            let conn = HttpHandle(raw_conn);

            let object_w = to_wide_z(&parsed.path_and_query);
            let raw_req = unsafe {
                WinHttpOpenRequest(
                    conn.0,
                    method_w.as_ptr(),
                    object_w.as_ptr(),
                    null(),
                    null(),
                    null(),
                    WINHTTP_FLAG_SECURE,
                )
            };
            if raw_req.is_null() {
                return Err(last_err("WinHttpOpenRequest"));
            }
            let req = HttpHandle(raw_req);

            unsafe {
                let _ = WinHttpSetTimeouts(
                    req.0,
                    hop_conn_ms,
                    hop_conn_ms,
                    hop_conn_ms,
                    hop_recv_ms,
                );
                let redir_never = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
                let _ = WinHttpSetOption(
                    req.0,
                    WINHTTP_OPTION_REDIRECT_POLICY,
                    std::ptr::from_ref(&redir_never).cast::<c_void>(),
                    size_of::<u32>() as u32,
                );
            }

            let (hdr_ptr, hdr_len) = match accept_header {
                Some(ref hdr_w) => (hdr_w.as_ptr(), hdr_w.len().saturating_sub(1) as u32),
                None => (null(), 0),
            };

            if unsafe { WinHttpSendRequest(req.0, hdr_ptr, hdr_len, null_mut(), 0, 0, 0) } == 0 {
                return Err(last_err("отправка запроса"));
            }
            if unsafe { WinHttpReceiveResponse(req.0, null_mut()) } == 0 {
                return Err(last_err("получение ответа"));
            }

            let mut status: u32 = 0;
            let mut status_len = size_of::<u32>() as u32;
            if unsafe {
                WinHttpQueryHeaders(
                    req.0,
                    WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                    null(),
                    (&raw mut status).cast::<c_void>(),
                    &raw mut status_len,
                    null_mut(),
                )
            } == 0
            {
                return Err(last_err("чтение HTTP-статуса"));
            }

            if matches!(status, 301 | 302 | 303 | 307 | 308) {
                if hop == opts.max_redirects {
                    return Err("Превышено допустимое число HTTP-перенаправлений".to_owned());
                }
                let loc = query_location_header(req.0)?;
                current_url = resolve_redirect_location(&current_url, &loc)?;
                continue;
            }

            if status != 200 {
                return Err(format!("Сервер вернул HTTP-статус {status} (ожидался 200)"));
            }

            let mut chunk_buf = [0u8; STREAM_BUF_SIZE];
            loop {
                if let Some((c_ms, r_ms)) = compute_hop_timeouts_ms(
                    opts.connect_timeout_ms,
                    opts.receive_timeout_ms,
                    opts.total_deadline,
                    started.elapsed(),
                ) {
                    unsafe {
                        let _ = WinHttpSetTimeouts(req.0, c_ms, c_ms, c_ms, r_ms);
                    }
                } else {
                    return Err("Превышен таймаут чтения ответа сервера".to_owned());
                }
                let mut read_n: u32 = 0;
                if unsafe {
                    WinHttpReadData(
                        req.0,
                        chunk_buf.as_mut_ptr().cast::<c_void>(),
                        chunk_buf.len() as u32,
                        &raw mut read_n,
                    )
                } == 0
                {
                    return Err(last_err("чтение тела ответа"));
                }
                if read_n == 0 {
                    break;
                }
                on_chunk(&chunk_buf[..read_n as usize])?;
            }

            return Ok(());
        }

        Err("Превышено допустимое число HTTP-перенаправлений".to_owned())
    }

    /// Скачивает ограниченный по размеру UTF-8 текст с проверкой на нулевые байты.
    pub fn get_utf8_limited<AllowFn>(
        url: &str,
        opts: &HttpRequestOptions<'_>,
        max_bytes: usize,
        reject_nul: bool,
        allow_url: AllowFn,
    ) -> Result<String, String>
    where
        AllowFn: Fn(&str) -> Result<(), String>,
    {
        let mut sink = LimitedUtf8Sink::new(max_bytes, reject_nul);
        get_streaming(url, opts, allow_url, |chunk| sink.push_chunk(chunk))?;
        sink.finish()
    }
}

#[cfg(not(windows))]
mod imp {
    use super::HttpRequestOptions;

    pub fn get_streaming<AllowFn, ChunkFn>(
        _initial_url: &str,
        _opts: &HttpRequestOptions<'_>,
        _allow_url: AllowFn,
        _on_chunk: ChunkFn,
    ) -> Result<(), String>
    where
        AllowFn: Fn(&str) -> Result<(), String>,
        ChunkFn: FnMut(&[u8]) -> Result<(), String>,
    {
        Err("HTTPS-транспорт WinHTTP поддерживается только в Windows".to_owned())
    }

    pub fn get_utf8_limited<AllowFn>(
        _url: &str,
        _opts: &HttpRequestOptions<'_>,
        _max_bytes: usize,
        _reject_nul: bool,
        _allow_url: AllowFn,
    ) -> Result<String, String>
    where
        AllowFn: Fn(&str) -> Result<(), String>,
    {
        Err("HTTPS-транспорт WinHTTP поддерживается только в Windows".to_owned())
    }
}

pub use imp::{get_streaming, get_utf8_limited};

#[cfg(all(windows, test))]
pub use imp::crack_url;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_resolve_redirect_location_absolute_and_relative() {
        let base = "https://github.com/yakyzzaa-bot/shaurmeaw-deadlock-launcher/releases/download/v1.0.1/ShaurMeaw.exe?download=1";

        let abs = resolve_redirect_location(
            base,
            "HTTPS://objects.githubusercontent.com/github-production-release-asset/ShaurMeaw.exe",
        )
        .expect("https redirect should pass");
        assert_eq!(
            abs,
            "https://objects.githubusercontent.com/github-production-release-asset/ShaurMeaw.exe"
        );

        let root_rel = resolve_redirect_location(base, "/yakyzzaa-bot/repo/file.exe?raw=1")
            .expect("root-relative redirect should resolve against origin");
        assert_eq!(root_rel, "https://github.com/yakyzzaa-bot/repo/file.exe?raw=1");

        let path_rel = resolve_redirect_location(base, "sub/SHA256SUMS.txt")
            .expect("path-relative redirect should resolve against directory");
        assert_eq!(
            path_rel,
            "https://github.com/yakyzzaa-bot/shaurmeaw-deadlock-launcher/releases/download/v1.0.1/sub/SHA256SUMS.txt"
        );

        let query_rel = resolve_redirect_location(
            "https://cdn.example.org/cfg/gameinfo.gi?old=1#top",
            "?token=abc",
        )
        .expect("query-relative redirect should keep file name");
        assert_eq!(query_rel, "https://cdn.example.org/cfg/gameinfo.gi?token=abc");

        let dot_rel = resolve_redirect_location(
            "https://cdn.example.org/v1/dir/file.txt",
            "../v2/./preset.gi?x=1",
        )
        .expect("dot segments should normalize");
        assert_eq!(dot_rel, "https://cdn.example.org/v1/v2/preset.gi?x=1");

        let frag_rel = resolve_redirect_location(
            "https://cdn.example.org/cfg/gameinfo.gi?v=1",
            "#section",
        )
        .expect("fragment-relative redirect should preserve path and query");
        assert_eq!(
            frag_rel,
            "https://cdn.example.org/cfg/gameinfo.gi?v=1#section"
        );

        assert!(resolve_redirect_location(base, "http://github.com/downgrade").is_err());
        assert!(resolve_redirect_location(base, "//evil.com/payload.exe").is_err());
        assert!(resolve_redirect_location(base, "javascript:alert(1)").is_err());
        assert!(resolve_redirect_location(base, "https://github.com/bad\r\nHeader: x").is_err());
        assert!(resolve_redirect_location(base, "").is_err());
    }

    #[test]
    fn test_validate_header_value_blocks_crlf_and_nul() {
        assert!(validate_header_value("ShaurMeaw-Launcher/1.0").is_ok());
        assert!(validate_header_value("application/vnd.github+json").is_ok());
        assert!(validate_header_value("").is_err());
        assert!(validate_header_value("   ").is_err());
        assert!(validate_header_value("agent\r\nInjected: 1").is_err());
        assert!(validate_header_value("agent\nnext").is_err());
        assert!(validate_header_value("agent\0nul").is_err());
    }

    #[test]
    fn test_limited_utf8_sink_enforces_limit_nul_and_multibyte_boundaries() {
        // Разрыв многобайтового UTF-8 символа «Ш» (0xD0 0xA8) между двумя чанками должен склеиться без ошибок
        let sample = "Шаур".as_bytes();
        let mut sink = LimitedUtf8Sink::new(16, true);
        assert!(sink.push_chunk(&sample[..1]).is_ok());
        assert!(sink.push_chunk(&sample[1..]).is_ok());
        assert_eq!(sink.finish().expect("valid UTF-8 across chunks"), "Шаур");

        // Превышение лимита отклоняется сразу
        let mut small = LimitedUtf8Sink::new(4, true);
        assert!(small.push_chunk(b"123").is_ok());
        assert!(small.push_chunk(b"45").is_err());

        // Нулевой байт в текстовом ответе отклоняется сразу
        let mut no_nul = LimitedUtf8Sink::new(32, true);
        assert!(no_nul.push_chunk(b"abc\0def").is_err());

        // Невалидный UTF-8 отклоняется в finish()
        let mut bad_utf8 = LimitedUtf8Sink::new(16, true);
        assert!(bad_utf8.push_chunk(&[0xFF, 0xFE]).is_ok());
        assert!(bad_utf8.finish().is_err());
    }

    #[cfg(windows)]
    #[test]
    fn test_crack_url_strips_fragment_and_converts_idn_to_punycode() {
        let parsed = crack_url("https://пример.рф/cfg/gameinfo.gi?raw=1#part")
            .expect("IDN https URL should parse");
        assert_eq!(parsed.host, "xn--e1afmkfd.xn--p1ai");
        assert_eq!(parsed.path_and_query, "/cfg/gameinfo.gi?raw=1");

        // Расчёт остатка бюджета total_deadline урезает таймауты хопа и возвращает None при истечении
        assert_eq!(
            imp::compute_hop_timeouts_ms(
                10_000,
                30_000,
                Duration::from_secs(10),
                Duration::from_millis(8_500)
            ),
            Some((1_500, 1_500))
        );
        assert_eq!(
            imp::compute_hop_timeouts_ms(
                10_000,
                30_000,
                Duration::from_secs(10),
                Duration::from_secs(11)
            ),
            None
        );
    }
}
