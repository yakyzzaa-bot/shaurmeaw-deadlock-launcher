//! Криптографическая защита локальных пользовательских данных (Windows DPAPI + `zeroize`)
//! и централизованный фильтр разрешённых исходящих сетевых URL.

use std::net::{IpAddr, ToSocketAddrs};

use serde::{Deserialize, Deserializer, Serializer};
use zeroize::{Zeroize, Zeroizing};

const DPAPI_PREFIX: &str = "dpapi:";
const MAX_DPAPI_HEX_LEN: usize = 256 * 1024;

#[cfg(windows)]
const DPAPI_ENTROPY: &[u8] = b"ShaurMeaw::DeadlockLauncher::v1";

#[cfg(windows)]
mod dpapi {
    use std::ffi::c_void;

    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };
    use zeroize::{Zeroize, Zeroizing};

    use super::DPAPI_ENTROPY;

    struct DpapiOutBlob(CRYPT_INTEGER_BLOB);

    impl Drop for DpapiOutBlob {
        fn drop(&mut self) {
            if !self.0.pbData.is_null() {
                if self.0.cbData > 0 {
                    // Безопасно: буфер выделен CryptProtectData/CryptUnprotectData длиной cbData байт
                    unsafe {
                        let slice =
                            std::slice::from_raw_parts_mut(self.0.pbData, self.0.cbData as usize);
                        slice.zeroize();
                    }
                }
                unsafe {
                    let _ = LocalFree(Some(HLOCAL(self.0.pbData.cast::<c_void>())));
                }
                self.0.pbData = std::ptr::null_mut();
                self.0.cbData = 0;
            }
        }
    }

    pub(super) fn protect(plain_bytes: &[u8]) -> Result<Vec<u8>, String> {
        let mut input = Zeroizing::new(plain_bytes.to_vec());
        let len_u32 = u32::try_from(input.len())
            .map_err(|_| "Слишком длинное секретное значение для DPAPI".to_owned())?;
        let entropy_len = u32::try_from(DPAPI_ENTROPY.len())
            .map_err(|_| "Некорректная длина энтропии DPAPI".to_owned())?;

        let in_blob = CRYPT_INTEGER_BLOB {
            cbData: len_u32,
            pbData: input.as_mut_ptr(),
        };
        let entropy_blob = CRYPT_INTEGER_BLOB {
            cbData: entropy_len,
            pbData: DPAPI_ENTROPY.as_ptr().cast_mut(),
        };
        let mut out_blob = CRYPT_INTEGER_BLOB::default();

        unsafe {
            CryptProtectData(
                &raw const in_blob,
                PCWSTR::null(),
                Some(&raw const entropy_blob),
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &raw mut out_blob,
            )
        }
        .map_err(|e| format!("Ошибка шифрования Windows DPAPI: {e}"))?;

        let guard = DpapiOutBlob(out_blob);
        if guard.0.pbData.is_null() || guard.0.cbData == 0 {
            return Err("Windows DPAPI вернул пустой защищённый блок".into());
        }
        let slice = unsafe { std::slice::from_raw_parts(guard.0.pbData, guard.0.cbData as usize) };
        Ok(slice.to_vec())
    }

    pub(super) fn unprotect(cipher_bytes: &[u8]) -> Result<Zeroizing<Vec<u8>>, String> {
        if cipher_bytes.is_empty() {
            return Err("Пустой блок DPAPI".into());
        }
        let mut input = Zeroizing::new(cipher_bytes.to_vec());
        let len_u32 = u32::try_from(input.len())
            .map_err(|_| "Слишком большой зашифрованный блок DPAPI".to_owned())?;
        let entropy_len = u32::try_from(DPAPI_ENTROPY.len())
            .map_err(|_| "Некорректная длина энтропии DPAPI".to_owned())?;

        let in_blob = CRYPT_INTEGER_BLOB {
            cbData: len_u32,
            pbData: input.as_mut_ptr(),
        };
        let entropy_blob = CRYPT_INTEGER_BLOB {
            cbData: entropy_len,
            pbData: DPAPI_ENTROPY.as_ptr().cast_mut(),
        };
        let mut out_blob = CRYPT_INTEGER_BLOB::default();

        unsafe {
            CryptUnprotectData(
                &raw const in_blob,
                None,
                Some(&raw const entropy_blob),
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &raw mut out_blob,
            )
        }
        .map_err(|e| format!("Не удалось расшифровать блок DPAPI: {e}"))?;

        let guard = DpapiOutBlob(out_blob);
        if guard.0.pbData.is_null() || guard.0.cbData == 0 {
            return Ok(Zeroizing::new(Vec::new()));
        }
        let slice = unsafe { std::slice::from_raw_parts(guard.0.pbData, guard.0.cbData as usize) };
        Ok(Zeroizing::new(slice.to_vec()))
    }
}

fn encode_lower_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(DPAPI_PREFIX.len() + bytes.len() * 2);
    out.push_str(DPAPI_PREFIX);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0F) as usize] as char);
    }
    out
}

fn decode_hex_bytes(hex: &str) -> Option<Zeroizing<Vec<u8>>> {
    if hex.is_empty() || hex.len() > MAX_DPAPI_HEX_LEN || !hex.len().is_multiple_of(2) {
        return None;
    }
    let bytes = hex.as_bytes();
    let mut out = Zeroizing::new(Vec::with_capacity(bytes.len() / 2));
    for &[hi_b, lo_b] in bytes.as_chunks::<2>().0 {
        let hi = (hi_b as char).to_digit(16)? as u8;
        let lo = (lo_b as char).to_digit(16)? as u8;
        out.push((hi << 4) | lo);
    }
    Some(out)
}

/// Шифрует непустую строку с помощью Windows DPAPI (`CryptProtectData`), затирая промежуточные буферы.
pub fn protect_secret(plain: &str) -> Result<String, String> {
    if plain.trim().is_empty() {
        return Ok(String::new());
    }
    #[cfg(windows)]
    {
        let mut plain_buf = Zeroizing::new(plain.as_bytes().to_vec());
        let cipher = dpapi::protect(&plain_buf)?;
        plain_buf.zeroize();
        Ok(encode_lower_hex(&cipher))
    }
    #[cfg(not(windows))]
    {
        let _ = (encode_lower_hex, DPAPI_PREFIX);
        Ok(plain.to_owned())
    }
}

/// Расшифровывает строку формата `"dpapi:<hex>"` через Windows DPAPI.
/// При ошибке расшифровки на другом ПК возвращает пустую строку; обычные старые значения пропускает как есть.
pub fn unprotect_secret(stored: &str) -> String {
    if stored.is_empty() {
        return String::new();
    }
    let Some(hex_part) = stored.strip_prefix(DPAPI_PREFIX) else {
        return stored.to_owned();
    };
    #[cfg(windows)]
    {
        let Some(mut cipher) = decode_hex_bytes(hex_part) else {
            return String::new();
        };
        let Ok(mut plain_bytes) = dpapi::unprotect(&cipher) else {
            cipher.zeroize();
            return String::new();
        };
        cipher.zeroize();
        let taken = std::mem::take(&mut *plain_bytes);
        String::from_utf8(taken).unwrap_or_default()
    }
    #[cfg(not(windows))]
    {
        let _ = decode_hex_bytes(hex_part);
        String::new()
    }
}

/// Serde-адаптер: шифрует строку через Windows DPAPI при записи JSON и расшифровывает при чтении.
pub mod serde_dpapi_string {
    use super::*;

    pub fn serialize<S>(val: &str, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut protected = Zeroizing::new(protect_secret(val).map_err(serde::ser::Error::custom)?);
        let res = serializer.serialize_str(&protected);
        protected.zeroize();
        res
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<String, D::Error>
    where
        D: Deserializer<'de>,
    {
        let mut raw = Zeroizing::new(String::deserialize(deserializer)?);
        let plain = unprotect_secret(&raw);
        raw.zeroize();
        Ok(plain)
    }
}

/// Serde-адаптер для `Option<String>` (например, URL-источник пресета в `meta.json`).
pub mod serde_dpapi_opt_string {
    use super::*;

    pub fn serialize<S>(val: &Option<String>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match val.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(plain) => {
                let mut protected =
                    Zeroizing::new(protect_secret(plain).map_err(serde::ser::Error::custom)?);
                let res = serializer.serialize_some(protected.as_str());
                protected.zeroize();
                res
            }
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let opt = Option::<String>::deserialize(deserializer)?;
        let Some(mut raw) = opt else {
            return Ok(None);
        };
        let plain = unprotect_secret(&raw);
        raw.zeroize();
        let trimmed = plain.trim();
        if trimmed.is_empty() {
            Ok(None)
        } else {
            Ok(Some(plain))
        }
    }
}

pub(crate) struct HttpsUrlParts<'a> {
    pub host: &'a str,
    pub port: Option<&'a str>,
    pub path: &'a str,
}

pub(crate) fn parse_https_url_parts(url: &str) -> Result<HttpsUrlParts<'_>, String> {
    let trimmed = url.trim();
    if trimmed.is_empty()
        || trimmed
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
    {
        return Err("Ссылка содержит недопустимые символы или пробелы".into());
    }
    let rest = trimmed
        .strip_prefix("https://")
        .ok_or_else(|| "Разрешены только защищённые ссылки https://".to_owned())?;

    let (authority, path) = match rest.find(['/', '?', '#']) {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if authority.is_empty() || authority.contains('@') {
        return Err("Некорректный или небезопасный домен в ссылке".into());
    }

    let (host, port) = if let Some(after_open) = authority.strip_prefix('[') {
        let close = after_open
            .find(']')
            .ok_or_else(|| "Некорректный IPv6-адрес в ссылке".to_owned())?;
        let h = &after_open[..close];
        let rem = &after_open[close + 1..];
        let p = if let Some(p_str) = rem.strip_prefix(':') {
            Some(p_str)
        } else if rem.is_empty() {
            None
        } else {
            return Err("Некорректный порт в ссылке".into());
        };
        (h, p)
    } else if let Some((h, p)) = authority.split_once(':') {
        if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
            return Err("Некорректный порт в ссылке".into());
        }
        (h, Some(p))
    } else {
        (authority, None)
    };

    if host.is_empty() || host.contains(':') {
        return Err("Некорректное имя хоста в ссылке".into());
    }

    Ok(HttpsUrlParts { host, port, path })
}

fn is_forbidden_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let oct = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
                || v4.is_documentation()
                || oct[0] == 0
                || (oct[0] == 100 && (oct[1] & 0b1100_0000) == 64)
        }
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_forbidden_ip(IpAddr::V4(mapped));
            }
            let seg0 = v6.segments()[0];
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (seg0 & 0xfe00) == 0xfc00
                || (seg0 & 0xffc0) == 0xfe80
        }
    }
}

/// Разрешает сетевые запросы только к официальным доменам GitHub (`api.github.com`, `github.com`,
/// `objects.githubusercontent.com`, `raw.githubusercontent.com`) строго по HTTPS.
pub fn validate_github_url(url: &str) -> Result<(), String> {
    let parts = parse_https_url_parts(url)?;
    if let Some(port) = parts.port {
        if port != "443" {
            return Err("Разрешён только стандартный HTTPS-порт 443 для GitHub".into());
        }
    }
    let host = parts.host.to_ascii_lowercase();
    if matches!(
        host.as_str(),
        "api.github.com"
            | "github.com"
            | "objects.githubusercontent.com"
            | "raw.githubusercontent.com"
    ) {
        Ok(())
    } else {
        Err(format!("Домен «{}» не входит в белый список GitHub", parts.host))
    }
}

/// Проверяет пользовательский HTTPS-URL перед скачиванием пресета или открытием в браузере,
/// блокируя `http://`, `localhost`, `.local` и любые локальные/приватные IP-адреса.
pub fn validate_user_external_url(url: &str) -> Result<(), String> {
    let parts = parse_https_url_parts(url)?;
    let host_lower = parts.host.trim_end_matches('.').to_ascii_lowercase();
    if host_lower.is_empty()
        || host_lower == "localhost"
        || host_lower.ends_with(".localhost")
        || host_lower.ends_with(".local")
        || host_lower.ends_with(".internal")
        || host_lower.ends_with(".localdomain")
    {
        return Err("Локальные и внутренние сетевые адреса заблокированы".into());
    }

    if let Ok(ip) = host_lower.parse::<IpAddr>() {
        if is_forbidden_ip(ip) {
            return Err("Локальные и приватные IP-адреса заблокированы".into());
        }
        return Ok(());
    }

    // Блокируем числовые / шестнадцатеричные / восьмеричные IP-обфускации (например, 2130706433 или 0x7f.1)
    let looks_numeric_obfuscated = host_lower
        .bytes()
        .all(|b| b.is_ascii_hexdigit() || b == b'.' || b == b'x');
    if looks_numeric_obfuscated || !host_lower.contains('.') {
        return Err("Укажите публичное доменное имя в ссылке https://".into());
    }

    Ok(())
}

/// Проверяет внешний пользовательский URL и убеждается через системный DNS,
/// что домен не резолвится в локальные/приватные IP (защита от DNS Rebinding).
pub fn verify_host_public_dns(url: &str) -> Result<(), String> {
    validate_user_external_url(url)?;
    let parts = parse_https_url_parts(url)?;
    let port: u16 = match parts.port {
        Some(p) => p
            .parse::<u16>()
            .map_err(|_| "Некорректный порт в ссылке".to_owned())?,
        None => 443,
    };
    let addrs: Vec<_> = (parts.host, port)
        .to_socket_addrs()
        .map_err(|e| format!("Не удалось разрешить домен {}: {e}", parts.host))?
        .collect();
    if addrs.is_empty() {
        return Err(format!(
            "Домен {} не вернул ни одного IP-адреса",
            parts.host
        ));
    }
    for addr in addrs {
        if is_forbidden_ip(addr.ip()) {
            return Err(
                "Домен ссылки указывает на запрещённый локальный или внутренний IP-адрес".into(),
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn test_dpapi_roundtrip_and_legacy_fallback() {
        let secret = "123456789012345678";
        let encrypted = protect_secret(secret).expect("DPAPI шифрование должно работать в Windows");
        assert!(encrypted.starts_with(DPAPI_PREFIX));
        assert!(!encrypted.contains(secret));

        let restored = unprotect_secret(&encrypted);
        assert_eq!(restored, secret);

        // Пустое значение и старые незашифрованные значения не ломаются
        assert_eq!(protect_secret("   ").expect("пустая строка"), "");
        assert_eq!(unprotect_secret(""), "");
        assert_eq!(
            unprotect_secret("https://example.com/icon.png"),
            "https://example.com/icon.png"
        );
        // Невалидный dpapi-блоб безопасно сбрасывается в пустую строку
        assert_eq!(unprotect_secret("dpapi:not_hex_data"), "");
        assert_eq!(unprotect_secret("dpapi:"), "");
    }

    #[test]
    fn test_validate_github_and_user_external_urls() {
        assert!(validate_github_url("https://api.github.com/repos/a/b/releases/latest").is_ok());
        assert!(validate_github_url("https://github.com/a/b/releases/download/v1.0/a.exe").is_ok());
        assert!(validate_github_url("https://objects.githubusercontent.com/github-production-release-asset/1").is_ok());
        assert!(validate_github_url("https://raw.githubusercontent.com/SteamDatabase/GameTracking-Deadlock/master/game/citadel/gameinfo.gi").is_ok());
        assert!(validate_github_url("http://github.com/a/b").is_err());
        assert!(validate_github_url("https://evil.github.com/a/b").is_err());
        assert!(validate_github_url("https://github.com@evil.com/a/b").is_err());
        assert!(validate_github_url("https://github.com:8443/a/b").is_err());

        assert!(validate_user_external_url("https://gist.githubusercontent.com/user/hash/raw/gameinfo.gi").is_ok());
        assert!(validate_user_external_url("https://tracklock.gg").is_ok());
        assert!(validate_user_external_url("http://example.com/gameinfo.gi").is_err());
        assert!(validate_user_external_url("https://localhost/gameinfo.gi").is_err());
        assert!(validate_user_external_url("https://printer.local/gameinfo.gi").is_err());
        assert!(validate_user_external_url("https://127.0.0.1/gameinfo.gi").is_err());
        assert!(validate_user_external_url("https://192.168.1.10/gameinfo.gi").is_err());
        assert!(validate_user_external_url("https://10.0.0.5/gameinfo.gi").is_err());
        assert!(validate_user_external_url("https://172.16.0.1/gameinfo.gi").is_err());
        assert!(validate_user_external_url("https://169.254.169.254/latest/meta-data").is_err());
        assert!(validate_user_external_url("https://[::1]/gameinfo.gi").is_err());
        assert!(validate_user_external_url("https://[::ffff:127.0.0.1]/gameinfo.gi").is_err());
        assert!(validate_user_external_url("https://[fe80::1]/gameinfo.gi").is_err());
        assert!(validate_user_external_url("https://2130706433/gameinfo.gi").is_err());
        assert!(verify_host_public_dns("https://127.0.0.1/gameinfo.gi").is_err());
        assert!(verify_host_public_dns("https://localhost/gameinfo.gi").is_err());
    }

    #[test]
    fn test_ssrf_ipv4_mapped_and_host_edge_cases() {
        use std::net::{IpAddr, Ipv6Addr};

        // IPv4-mapped IPv6 адреса во всех запрещённых диапазонах
        let mapped_private = [
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "::ffff:172.16.5.4",
            "::ffff:192.168.1.42",
            "::ffff:169.254.169.254",
            "::ffff:100.64.0.1",
            "::ffff:0.0.0.0",
        ];
        for raw in mapped_private {
            let ip: Ipv6Addr = raw.parse().unwrap();
            assert!(
                is_forbidden_ip(IpAddr::V6(ip)),
                "{raw} обязан распознаваться как запрещённый IPv4-mapped IPv6"
            );
            let url = format!("https://[{raw}]/gameinfo.gi");
            assert!(
                validate_user_external_url(&url).is_err(),
                "{url} должен блокироваться SSRF-валидатором"
            );
            assert!(
                verify_host_public_dns(&url).is_err(),
                "{url} не должен проходить verify_host_public_dns"
            );
        }

        // Чистые IPv6: unspecified, ULA (fc00::/7), multicast, link-local
        for raw in ["::", "fc00::1", "fd12:3456::1", "ff02::1", "fe80::1"] {
            let ip: IpAddr = raw.parse().unwrap();
            assert!(is_forbidden_ip(ip), "IPv6 {raw} должен быть запрещён");
            assert!(validate_user_external_url(&format!("https://[{raw}]/a")).is_err());
        }

        // Чистый публичный IPv4 допустим в предикате (проверка от ложных срабатываний)
        assert!(!is_forbidden_ip("1.1.1.1".parse().unwrap()));
        assert!(!is_forbidden_ip("2606:4700:4700::1111".parse().unwrap()));

        // Граничные домены, обфускация IP, нестандартные схемы, userinfo и слеши
        for bad in [
            "https://100.64.0.1/gameinfo.gi",
            "https://0.0.0.0/gameinfo.gi",
            "https://169.254.0.1/gameinfo.gi",
            "https://localhost./gameinfo.gi",
            "https://api.localhost/gameinfo.gi",
            "https://LOCALHOST/gameinfo.gi",
            "https://nas.localdomain/gameinfo.gi",
            "https://service.internal/gameinfo.gi",
            "https://0177.0.0.1/gameinfo.gi",
            "https://0x7f.0.0.1/gameinfo.gi",
            "https://user:pass@example.org/gameinfo.gi",
            "https://example.org\\evil/gameinfo.gi",
            "https://example.org:abc/gameinfo.gi",
            "file:///C:/Windows/System32/drivers/etc/hosts",
            "javascript:alert(1)",
        ] {
            assert!(
                validate_user_external_url(bad).is_err(),
                "Небезопасный URL не отклонён: {bad}"
            );
        }

        // Разрешённые внешние и GitHub URL, а также отклоняемые подмены GitHub
        assert!(validate_user_external_url("https://cdn.example.org/presets/gameinfo.gi").is_ok());
        assert!(validate_github_url("https://raw.github.com/a/b/main/a.gi").is_err());
        assert!(validate_github_url("https://github.com.evil.com/a/b").is_err());
        assert!(validate_github_url("https://user:pass@github.com/a/b").is_err());
        assert!(validate_github_url("https://api.github.com:444/repos/a/b").is_err());
    }
}
