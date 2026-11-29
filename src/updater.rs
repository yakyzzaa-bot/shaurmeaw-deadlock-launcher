//! Автообновление лаунчера через GitHub Releases (`yakyzzaa-bot/shaurmeaw-deadlock-launcher`).

use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{self, Command};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use serde::Deserialize;
use sha2::{Digest, Sha256};

pub const GITHUB_OWNER: &str = "yakyzzaa-bot";
pub const GITHUB_REPO: &str = "shaurmeaw-deadlock-launcher";

const USER_AGENT: &str = "ShaurMeaw-Launcher";
const OLD_BACKUP_NAME: &str = "ShaurMeaw_old.exe.bak";
const UPDATE_TMP_NAME: &str = "ShaurMeaw_update.tmp";
const SUMS_ASSET_NAME: &str = "SHA256SUMS.txt";
const MIN_VALID_EXE_BYTES: u64 = 64 * 1024;
const MAX_RELEASE_JSON_BYTES: usize = 256 * 1024;
const MAX_SUMS_BYTES: usize = 64 * 1024;
const MAX_UPDATE_EXE_BYTES: u64 = 128 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;
const RENAME_RETRY_ATTEMPTS: u8 = 20;
const RENAME_RETRY_BASE_DELAY: Duration = Duration::from_millis(25);
const PE_HEADER_PREFIX_BYTES: usize = 4096;
const IMAGE_FILE_DLL: u16 = 0x2000;

/// Исключает одновременную работу `cleanup_old_binary` и `stage_and_swap_update` с общим `.bak`.
static UPDATE_FS_LOCK: Mutex<()> = Mutex::new(());

#[derive(Deserialize)]
struct GitHubRelease {
    #[serde(default)]
    tag_name: String,
    #[serde(default)]
    assets: Vec<GitHubAsset>,
}

#[derive(Deserialize)]
struct GitHubAsset {
    #[serde(default)]
    name: String,
    #[serde(default)]
    browser_download_url: String,
}

fn has_unsafe_url_path(path_with_query: &str) -> bool {
    let path_only = path_with_query.split(['?', '#']).next().unwrap_or("/");
    if path_only.is_empty() || !path_only.starts_with('/') {
        return true;
    }
    let lower_raw = path_only.to_ascii_lowercase();
    if lower_raw.contains("%2f")
        || lower_raw.contains("%5c")
        || lower_raw.contains("%00")
        || lower_raw.contains("%0a")
        || lower_raw.contains("%0d")
        || path_only.contains("//")
    {
        return true;
    }
    for seg in path_only[1..].split('/') {
        if seg.is_empty() {
            return true;
        }
        let decoded_dots = seg.replace("%2e", ".").replace("%2E", ".");
        if decoded_dots == "."
            || decoded_dots == ".."
            || decoded_dots.trim_matches('.').is_empty()
        {
            return true;
        }
    }
    false
}

/// Разрешает загрузку обновлений только с официального репозитория GitHub или GitHub release-storage.
pub fn is_allowed_update_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed
        .bytes()
        .any(|b| b < 0x20 || b == 0x7F || b == b'\\')
    {
        return false;
    }
    let Ok(parts) = crate::security::parse_https_url_parts(trimmed) else {
        return false;
    };
    if parts.port.is_some() {
        return false;
    }
    if has_unsafe_url_path(parts.path) {
        return false;
    }

    let host = parts.host.to_ascii_lowercase();
    let path_only = parts.path.split(['?', '#']).next().unwrap_or("");
    if host == "github.com" {
        let expected_prefix = format!("/{GITHUB_OWNER}/{GITHUB_REPO}/releases/");
        return path_only.len() > expected_prefix.len()
            && path_only
                .get(..expected_prefix.len())
                .is_some_and(|p| p.eq_ignore_ascii_case(&expected_prefix));
    }
    if host == "objects.githubusercontent.com" {
        const ASSET_PREFIX: &str = "/github-production-release-asset-";
        return path_only.starts_with(ASSET_PREFIX)
            && path_only
                .get(ASSET_PREFIX.len()..)
                .is_some_and(|rest| rest.contains('/') && !rest.starts_with('/'));
    }
    false
}

/// Удаляет временный бэкап `ShaurMeaw_old.exe.bak` рядом с `.exe`, оставшийся после прошлого обновления.
pub fn cleanup_old_binary() {
    let _guard = UPDATE_FS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(cur_exe) = env::current_exe() else {
        return;
    };
    let Some(exe_dir) = cur_exe.parent() else {
        return;
    };
    let Ok(bak_path) =
        crate::fs_safe::ensure_safe_path_within(&exe_dir.join(OLD_BACKUP_NAME), exe_dir)
    else {
        return;
    };
    let _ = remove_file_with_retry(&bak_path, 10, Duration::from_millis(50));
}

fn remove_file_with_retry(path: &Path, attempts: u8, delay: Duration) -> io::Result<()> {
    let total = attempts.max(1);
    for attempt in 0..total {
        if !path.exists() {
            return Ok(());
        }
        crate::fs_safe::clear_readonly(path);
        match fs::remove_file(path) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) if attempt + 1 >= total => return Err(e),
            Err(_) if !delay.is_zero() => thread::sleep(delay),
            Err(_) => {}
        }
    }
    Ok(())
}

#[cfg(test)]
fn rename_with_retry(from: &Path, to: &Path, attempts: u8, delay: Duration) -> io::Result<()> {
    let total = attempts.max(1);
    for attempt in 0..total {
        crate::fs_safe::clear_readonly(to);
        match fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) if attempt + 1 >= total => return Err(e),
            Err(_) if !delay.is_zero() => thread::sleep(delay),
            Err(_) => {}
        }
    }
    Err(io::Error::other("Не удалось переименовать файл"))
}

fn rename_with_progressive_retry(
    from: &Path,
    to: &Path,
    attempts: u8,
    base_delay: Duration,
) -> io::Result<()> {
    let total = attempts.max(1);
    for attempt in 0..total {
        crate::fs_safe::clear_readonly(from);
        crate::fs_safe::clear_readonly(to);
        match fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) if attempt + 1 >= total => return Err(e),
            Err(_) if !base_delay.is_zero() => {
                let wait = base_delay
                    .saturating_mul(u32::from(attempt) + 1)
                    .min(Duration::from_millis(250));
                thread::sleep(wait);
            }
            Err(_) => {}
        }
    }
    Err(io::Error::other("Не удалось переименовать файл"))
}

/// Проверяет права на запись в папку исполняемого файла ДО скачивания обновления.
pub fn preflight_dir_writable(exe_dir: &Path) -> Result<(), String> {
    if !exe_dir.is_dir() {
        return Err(format!(
            "Папка лаунчера недоступна: {}",
            exe_dir.display()
        ));
    }
    let probe_name = format!(".shaurmeaw_write_probe_{}.tmp", process::id());
    let probe_path = crate::fs_safe::ensure_safe_path_within(&exe_dir.join(&probe_name), exe_dir)?;

    let write_res = (|| -> io::Result<()> {
        let mut f = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&probe_path)?;
        f.write_all(b"ok")?;
        f.sync_all()?;
        Ok(())
    })();

    let _ = remove_file_with_retry(&probe_path, 4, Duration::from_millis(25));
    write_res.map_err(|e| {
        format!(
            "Нет прав на запись в папку лаунчера ({}): {e}. Перенесите ShaurMeaw.exe из защищённой папки (например, Program Files) или запустите от администратора.",
            exe_dir.display()
        )
    })
}

fn swap_binaries_with_all_ops<R1, R2, R3, FC>(
    current_exe: &Path,
    tmp_path: &Path,
    bak_path: &Path,
    mut rename_cur_to_bak: R1,
    mut rename_tmp_to_cur: R2,
    mut rollback_bak_to_cur: R3,
    mut fallback_copy_bak_to_cur: FC,
) -> Result<(), String>
where
    R1: FnMut(&Path, &Path) -> io::Result<()>,
    R2: FnMut(&Path, &Path) -> io::Result<()>,
    R3: FnMut(&Path, &Path) -> io::Result<()>,
    FC: FnMut(&Path, &Path) -> io::Result<u64>,
{
    if let Err(e) = remove_file_with_retry(bak_path, RENAME_RETRY_ATTEMPTS, RENAME_RETRY_BASE_DELAY) {
        let _ = remove_file_with_retry(tmp_path, 4, Duration::from_millis(30));
        return Err(format!(
            "Не удалось очистить старую резервную копию .exe: {e}"
        ));
    }

    if let Err(e) = rename_cur_to_bak(current_exe, bak_path) {
        let _ = remove_file_with_retry(tmp_path, 4, Duration::from_millis(30));
        return Err(format!("Не удалось освободить текущий .exe: {e}"));
    }

    if let Err(install_err) = rename_tmp_to_cur(tmp_path, current_exe) {
        let mut restored_ok = rollback_bak_to_cur(bak_path, current_exe).is_ok();
        if !restored_ok && !current_exe.exists() && bak_path.exists() {
            let expected_bak_len = fs::metadata(bak_path).map(|m| m.len()).ok();
            if let (Some(bak_len), Ok(copied)) = (
                expected_bak_len,
                fallback_copy_bak_to_cur(bak_path, current_exe),
            ) {
                if bak_len > 0
                    && copied == bak_len
                    && fs::metadata(current_exe).is_ok_and(|m| m.len() == bak_len)
                {
                    restored_ok = true;
                } else {
                    let _ = remove_file_with_retry(current_exe, 4, Duration::from_millis(25));
                }
            }
        }
        let _ = remove_file_with_retry(tmp_path, 4, Duration::from_millis(30));

        if restored_ok {
            return Err(format!(
                "Не удалось установить новый .exe ({install_err}). Прежний ShaurMeaw.exe восстановлен."
            ));
        }
        return Err(format!(
            "Не удалось установить новый .exe ({install_err}); автооткат не завершён, копия осталась в {}",
            bak_path.display()
        ));
    }

    Ok(())
}

fn swap_binaries_with_ops<R1, R2, R3>(
    current_exe: &Path,
    tmp_path: &Path,
    bak_path: &Path,
    rename_cur_to_bak: R1,
    rename_tmp_to_cur: R2,
    rollback_bak_to_cur: R3,
) -> Result<(), String>
where
    R1: FnMut(&Path, &Path) -> io::Result<()>,
    R2: FnMut(&Path, &Path) -> io::Result<()>,
    R3: FnMut(&Path, &Path) -> io::Result<()>,
{
    swap_binaries_with_all_ops(
        current_exe,
        tmp_path,
        bak_path,
        rename_cur_to_bak,
        rename_tmp_to_cur,
        rollback_bak_to_cur,
        |src, dst| fs::copy(src, dst),
    )
}

fn swap_executable_files(current_exe: &Path, tmp_path: &Path, bak_path: &Path) -> Result<(), String> {
    swap_binaries_with_ops(
        current_exe,
        tmp_path,
        bak_path,
        |src, dst| {
            rename_with_progressive_retry(src, dst, RENAME_RETRY_ATTEMPTS, RENAME_RETRY_BASE_DELAY)
        },
        |src, dst| {
            rename_with_progressive_retry(src, dst, RENAME_RETRY_ATTEMPTS, RENAME_RETRY_BASE_DELAY)
        },
        |src, dst| {
            rename_with_progressive_retry(src, dst, RENAME_RETRY_ATTEMPTS, RENAME_RETRY_BASE_DELAY)
        },
    )
}

/// Проверяет последний релиз на GitHub. Возвращает `Some((новая_версия, url_на_exe))`,
/// если версия на GitHub строго выше текущей `CARGO_PKG_VERSION`. При любой ошибке возвращает `None`.
pub fn check_update() -> Option<(String, String)> {
    let url = format!("https://api.github.com/repos/{GITHUB_OWNER}/{GITHUB_REPO}/releases/latest");
    let opts = crate::win_http::HttpRequestOptions {
        user_agent: USER_AGENT,
        accept: Some("application/vnd.github+json"),
        connect_timeout_ms: 6_000,
        receive_timeout_ms: 10_000,
        total_deadline: Duration::from_secs(10),
        max_redirects: MAX_REDIRECTS,
    };

    let body = crate::win_http::get_utf8_limited(
        &url,
        &opts,
        MAX_RELEASE_JSON_BYTES,
        true,
        crate::security::validate_github_url,
    )
    .ok()?;
    let release = serde_json::from_str::<GitHubRelease>(&body).ok()?;

    let current_ver = semver::Version::parse(env!("CARGO_PKG_VERSION")).ok()?;
    let remote_ver = parse_remote_version(&release.tag_name)?;
    if remote_ver <= current_ver {
        return None;
    }

    let exe_url = pick_exe_asset(&release.assets)?;
    Some((remote_ver.to_string(), exe_url))
}

fn validate_allowed_update_url(url: &str) -> Result<(), String> {
    if is_allowed_update_url(url) {
        Ok(())
    } else {
        Err("Запрещённый или недоверенный URL при загрузке обновления".to_owned())
    }
}

/// Скачивает `SHA256SUMS.txt` и новый `.exe` потоково (с одновременным расчётом SHA-256 и проверкой `MZ`),
/// проверяет права записи и подменяет текущий исполняемый файл с retry и гарантированным откатом.
pub fn stage_and_swap_update(download_url: &str) -> Result<PathBuf, String> {
    let _guard = UPDATE_FS_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    if !is_allowed_update_url(download_url) {
        return Err("Небезопасная или недоверенная ссылка на обновление".to_owned());
    }

    let (sums_url, asset_name) = resolve_sums_url(download_url)?;
    let current_exe = env::current_exe()
        .map_err(|e| format!("Не удалось определить путь к текущему .exe: {e}"))?;
    let exe_dir = current_exe
        .parent()
        .ok_or_else(|| "Не удалось определить папку текущего .exe".to_owned())?;

    let safe_current_exe = crate::fs_safe::ensure_safe_path_within(&current_exe, exe_dir)?;
    let tmp_path = crate::fs_safe::ensure_safe_path_within(&exe_dir.join(UPDATE_TMP_NAME), exe_dir)?;
    let bak_path = crate::fs_safe::ensure_safe_path_within(&exe_dir.join(OLD_BACKUP_NAME), exe_dir)?;

    preflight_dir_writable(exe_dir)?;

    let sums_opts = crate::win_http::HttpRequestOptions {
        user_agent: USER_AGENT,
        accept: None,
        connect_timeout_ms: 10_000,
        receive_timeout_ms: 15_000,
        total_deadline: Duration::from_secs(20),
        max_redirects: MAX_REDIRECTS,
    };
    let sums_text = crate::win_http::get_utf8_limited(
        &sums_url,
        &sums_opts,
        MAX_SUMS_BYTES,
        true,
        validate_allowed_update_url,
    )
    .map_err(|e| format!("Не удалось скачать {SUMS_ASSET_NAME} для проверки подлинности: {e}"))?;
    let expected_sha256 = parse_expected_sha256(&sums_text, &asset_name)?;

    let exe_opts = crate::win_http::HttpRequestOptions {
        user_agent: USER_AGENT,
        accept: None,
        connect_timeout_ms: 10_000,
        receive_timeout_ms: 30_000,
        total_deadline: Duration::from_secs(120),
        max_redirects: MAX_REDIRECTS,
    };

    stream_verified_pe_to_file(
        &tmp_path,
        &expected_sha256,
        MIN_VALID_EXE_BYTES,
        MAX_UPDATE_EXE_BYTES,
        |sink| {
            crate::win_http::get_streaming(
                download_url,
                &exe_opts,
                validate_allowed_update_url,
                sink,
            )
            .map_err(|e| format!("Не удалось скачать обновление: {e}"))
        },
    )?;

    swap_executable_files(&safe_current_exe, &tmp_path, &bak_path)?;
    Ok(crate::fs_safe::strip_win32_verbatim_prefix(
        &safe_current_exe,
    ))
}

/// Формирует аргументы перезапуска после самообновления.
pub fn build_post_update_args(current_pid: u32) -> Vec<String> {
    if current_pid != 0 {
        vec![
            "--post-update".to_owned(),
            "--wait-pid".to_owned(),
            current_pid.to_string(),
        ]
    } else {
        vec!["--post-update".to_owned()]
    }
}

/// Запускает обновлённый экземпляр лаунчера с флагом `--post-update`.
pub fn spawn_post_update_process(launch_exe: &Path) -> Result<(), String> {
    let clean_exe = crate::fs_safe::strip_win32_verbatim_prefix(launch_exe);
    Command::new(&clean_exe)
        .args(build_post_update_args(process::id()))
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Обновление установлено, но не удалось перезапустить лаунчер: {e}"))
}

fn encode_lower_hex_digest(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut hex = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        hex.push(HEX[(byte >> 4) as usize] as char);
        hex.push(HEX[(byte & 0x0F) as usize] as char);
    }
    hex
}

/// Проверяет префикс PE-заголовка: сигнатуру `MZ`, `e_lfanew` -> `PE\0\0` и отсутствие флага `IMAGE_FILE_DLL`
/// строго без выхода за границы буфера.
fn validate_pe_exe_prefix(prefix: &[u8]) -> Result<(), String> {
    if prefix.get(0..2) != Some(b"MZ") {
        return Err("Скачанный файл повреждён или не является исполняемым .exe".to_owned());
    }
    let Some(lfanew_bytes) = prefix.get(0x3C..0x40) else {
        return Err("Скачанный файл повреждён или имеет неполный заголовок PE".to_owned());
    };
    let e_lfanew = u32::from_le_bytes([
        lfanew_bytes[0],
        lfanew_bytes[1],
        lfanew_bytes[2],
        lfanew_bytes[3],
    ]) as usize;
    let Some(coff_end) = e_lfanew.checked_add(24) else {
        return Err("Некорректное смещение PE-заголовка в скачанном .exe".to_owned());
    };
    if e_lfanew < 0x40 || coff_end > prefix.len() {
        return Err("Скачанный файл повреждён или не содержит валидного PE-заголовка".to_owned());
    }
    if prefix.get(e_lfanew..e_lfanew + 4) != Some(b"PE\0\0") {
        return Err("Скачанный файл не содержит сигнатуру Windows PE".to_owned());
    }
    let Some(char_bytes) = prefix.get(e_lfanew + 22..e_lfanew + 24) else {
        return Err("Неполный COFF-заголовок в скачанном .exe".to_owned());
    };
    let characteristics = u16::from_le_bytes([char_bytes[0], char_bytes[1]]);
    if (characteristics & IMAGE_FILE_DLL) != 0 {
        return Err("Скачанный файл является DLL-библиотекой, а не исполняемым .exe".to_owned());
    }
    Ok(())
}

/// Потоково записывает чанки обновления в `dst`, одновременно контролируя `max_bytes`,
/// заголовок PE (`MZ`, `PE\0\0`, `!IMAGE_FILE_DLL` из первых 4 КБ), `min_bytes` и итоговый `SHA-256`.
/// При любой ошибке гарантированно удаляет временный файл `dst`.
fn stream_verified_pe_to_file<DriveFn>(
    dst: &Path,
    expected_sha256: &str,
    min_bytes: u64,
    max_bytes: u64,
    drive_chunks: DriveFn,
) -> Result<(), String>
where
    DriveFn: FnOnce(&mut dyn FnMut(&[u8]) -> Result<(), String>) -> Result<(), String>,
{
    let stream_res = (|| -> Result<(), String> {
        crate::fs_safe::clear_readonly(dst);
        let mut file =
            File::create(dst).map_err(|e| format!("Ошибка создания файла обновления: {e}"))?;
        let mut hasher = Sha256::new();
        let mut total = 0u64;
        let mut header_buf = Vec::with_capacity(PE_HEADER_PREFIX_BYTES);
        let mut header_checked = false;

        let mut on_chunk = |chunk: &[u8]| -> Result<(), String> {
            if chunk.is_empty() {
                return Ok(());
            }
            total = total.saturating_add(chunk.len() as u64);
            if total > max_bytes {
                return Err("Превышен максимальный размер файла обновления".to_owned());
            }

            if header_buf.len() < PE_HEADER_PREFIX_BYTES {
                let need = PE_HEADER_PREFIX_BYTES - header_buf.len();
                let take = need.min(chunk.len());
                header_buf.extend_from_slice(&chunk[..take]);
                if header_buf.len() >= 2 && header_buf.get(0..2) != Some(b"MZ") {
                    return Err(
                        "Скачанный файл повреждён или не является исполняемым .exe".to_owned(),
                    );
                }
                if !header_checked && header_buf.len() == PE_HEADER_PREFIX_BYTES {
                    validate_pe_exe_prefix(&header_buf)?;
                    header_checked = true;
                }
            }

            hasher.update(chunk);
            file.write_all(chunk)
                .map_err(|e| format!("Ошибка сохранения файла обновления: {e}"))?;
            Ok(())
        };

        drive_chunks(&mut on_chunk)?;

        if total < min_bytes {
            return Err("Скачанный файл повреждён или не является исполняемым .exe".to_owned());
        }
        if !header_checked {
            validate_pe_exe_prefix(&header_buf)?;
        }

        file.sync_all()
            .map_err(|e| format!("Ошибка сброса файла обновления на диск: {e}"))?;
        drop(file);

        let digest = hasher.finalize();
        let actual = encode_lower_hex_digest(digest.as_slice());
        if !actual.eq_ignore_ascii_case(expected_sha256) {
            return Err(format!(
                "Проверка целостности SHA-256 не пройдена (ожидалась {expected_sha256}, получена {actual})"
            ));
        }
        Ok(())
    })();

    if stream_res.is_err() {
        let _ = remove_file_with_retry(dst, 4, Duration::from_millis(30));
    }
    stream_res
}

fn resolve_sums_url(download_url: &str) -> Result<(String, String), String> {
    if !is_allowed_update_url(download_url) {
        return Err("Недопустимый URL загрузки обновления".to_owned());
    }
    let without_suffix = download_url
        .split(['?', '#'])
        .next()
        .unwrap_or(download_url);
    let Some(slash_idx) = without_suffix.rfind('/') else {
        return Err("Некорректный путь в URL обновления".to_owned());
    };
    let asset_name = &without_suffix[slash_idx + 1..];
    if asset_name.is_empty() {
        return Err("В URL обновления отсутствует имя файла".to_owned());
    }
    let sums_url = format!("{}{}", &without_suffix[..=slash_idx], SUMS_ASSET_NAME);
    if !is_allowed_update_url(&sums_url) {
        return Err("Недопустимый URL для файла SHA256SUMS.txt".to_owned());
    }
    Ok((sums_url, asset_name.to_owned()))
}

fn parse_expected_sha256(sums_text: &str, target_filename: &str) -> Result<String, String> {
    let target_lower = target_filename.trim().to_ascii_lowercase();
    for raw_line in sums_text.lines() {
        let line = raw_line.trim().trim_start_matches('\u{feff}');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(hash_raw) = parts.next() else {
            continue;
        };
        let Some(name_raw) = parts.next() else {
            continue;
        };
        let clean_name = name_raw.trim_start_matches('*').trim_start_matches("./");
        if clean_name.eq_ignore_ascii_case(&target_lower) {
            if hash_raw.len() != 64 || !hash_raw.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err("Некорректный формат SHA-256 в SHA256SUMS.txt".to_owned());
            }
            return Ok(hash_raw.to_ascii_lowercase());
        }
    }
    Err(format!(
        "В {SUMS_ASSET_NAME} не найдена контрольная сумма для «{target_filename}»"
    ))
}

#[cfg(test)]
fn compute_file_sha256(path: &Path) -> Result<String, String> {
    use std::io::Read;
    let mut file = File::open(path)
        .map_err(|e| format!("Не удалось открыть загруженный файл для проверки SHA-256: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let read_n = file
            .read(&mut buf)
            .map_err(|e| format!("Ошибка чтения загруженного файла при проверке SHA-256: {e}"))?;
        if read_n == 0 {
            break;
        }
        hasher.update(&buf[..read_n]);
    }
    let digest = hasher.finalize();
    Ok(encode_lower_hex_digest(digest.as_slice()))
}

#[cfg(test)]
fn verify_downloaded_file(path: &Path, expected_sha256: &str) -> Result<(), String> {
    if !is_valid_pe_exe(path) {
        return Err("Скачанный файл повреждён или не является исполняемым .exe".to_owned());
    }
    let actual = compute_file_sha256(path)?;
    if actual != expected_sha256 {
        return Err(format!(
            "Проверка целостности SHA-256 не пройдена (ожидалась {expected_sha256}, получена {actual})"
        ));
    }
    Ok(())
}

fn parse_remote_version(tag: &str) -> Option<semver::Version> {
    let trimmed = tag.trim().trim_start_matches(['v', 'V']);
    semver::Version::parse(trimmed).ok()
}

fn pick_exe_asset(assets: &[GitHubAsset]) -> Option<String> {
    let mut fallback: Option<&str> = None;
    for asset in assets {
        if !is_allowed_update_url(&asset.browser_download_url) {
            continue;
        }
        let lower = asset.name.to_ascii_lowercase();
        if lower.ends_with(".exe") {
            if lower.contains("shaurmeaw") {
                return Some(asset.browser_download_url.clone());
            }
            if fallback.is_none() {
                fallback = Some(asset.browser_download_url.as_str());
            }
        }
    }
    fallback.map(str::to_owned)
}

#[cfg(test)]
fn is_valid_pe_exe(path: &Path) -> bool {
    use std::io::Read;
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if meta.len() < MIN_VALID_EXE_BYTES {
        return false;
    }
    let Ok(mut f) = File::open(path) else {
        return false;
    };
    let mut buf = vec![0u8; PE_HEADER_PREFIX_BYTES];
    let Ok(n) = f.read(&mut buf) else {
        return false;
    };
    buf.truncate(n);
    validate_pe_exe_prefix(&buf).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn test_parse_remote_version_strips_v_prefix() {
        assert_eq!(
            parse_remote_version("v1.2.3"),
            Some(semver::Version::new(1, 2, 3))
        );
        assert_eq!(
            parse_remote_version(" V2.0.1 "),
            Some(semver::Version::new(2, 0, 1))
        );
        assert!(parse_remote_version("invalid").is_none());
    }

    #[test]
    fn test_is_allowed_update_url_strict_allowlist() {
        assert!(is_allowed_update_url(
            "https://github.com/yakyzzaa-bot/shaurmeaw-deadlock-launcher/releases/download/v1.0.1/ShaurMeaw.exe"
        ));
        assert!(is_allowed_update_url(
            "https://objects.githubusercontent.com/github-production-release-asset-123/ShaurMeaw.exe"
        ));

        assert!(!is_allowed_update_url(
            "http://github.com/yakyzzaa-bot/shaurmeaw-deadlock-launcher/releases/download/v1.0.1/ShaurMeaw.exe"
        ));
        assert!(!is_allowed_update_url(
            "https://github.com/yakyzzaa-bot/shaurmeaw-deadlock-launcher-evil/releases/download/v1.0.1/ShaurMeaw.exe"
        ));
        assert!(!is_allowed_update_url(
            "https://github.com/other/repo/releases/download/v1.0.1/ShaurMeaw.exe"
        ));
        assert!(!is_allowed_update_url(
            "https://evil@github.com/yakyzzaa-bot/shaurmeaw-deadlock-launcher/releases/download/v1.0.1/ShaurMeaw.exe"
        ));
        assert!(!is_allowed_update_url(
            "https://github.com:8443/yakyzzaa-bot/shaurmeaw-deadlock-launcher/releases/download/v1.0.1/ShaurMeaw.exe"
        ));
        assert!(!is_allowed_update_url("https://example.com/ShaurMeaw.exe"));
        assert!(!is_allowed_update_url("https://objects.githubusercontent.com/"));
        assert!(!is_allowed_update_url(
            "https://github.com/yakyzzaa-bot/shaurmeaw-deadlock-launcher/../../other/repo/releases/download/v1/ShaurMeaw.exe"
        ));
        assert!(!is_allowed_update_url(
            "https://github.com/yakyzzaa-bot/shaurmeaw-deadlock-launcher/releases/%2e%2e/issues/1"
        ));
        assert!(!is_allowed_update_url(
            "https://objects.githubusercontent.com/evil-bucket/payload.exe"
        ));
        assert!(!is_allowed_update_url(
            "https://objects.githubusercontent.com/github-production-release-asset-123/../other/ShaurMeaw.exe"
        ));
    }

    #[test]
    fn test_pick_exe_asset_prefers_shaurmeaw_trusted_https_exe() {
        let base = "https://github.com/yakyzzaa-bot/shaurmeaw-deadlock-launcher/releases/download/v1.0.1";
        let assets = vec![
            GitHubAsset {
                name: "SHA256SUMS.txt".to_owned(),
                browser_download_url: format!("{base}/SHA256SUMS.txt"),
            },
            GitHubAsset {
                name: "ShaurMeaw.exe".to_owned(),
                browser_download_url: "https://example.com/ShaurMeaw.exe".to_owned(),
            },
            GitHubAsset {
                name: "other.exe".to_owned(),
                browser_download_url: format!("{base}/other.exe"),
            },
            GitHubAsset {
                name: "ShaurMeaw.exe".to_owned(),
                browser_download_url: format!("{base}/ShaurMeaw.exe"),
            },
            GitHubAsset {
                name: "ShaurMeaw_insecure.exe".to_owned(),
                browser_download_url: "http://github.com/yakyzzaa-bot/shaurmeaw-deadlock-launcher/releases/download/v1.0.1/ShaurMeaw.exe".to_owned(),
            },
        ];
        assert_eq!(
            pick_exe_asset(&assets).as_deref(),
            Some("https://github.com/yakyzzaa-bot/shaurmeaw-deadlock-launcher/releases/download/v1.0.1/ShaurMeaw.exe")
        );
    }

    #[test]
    fn test_post_update_args_include_wait_pid() {
        assert_eq!(
            build_post_update_args(4242),
            vec![
                "--post-update".to_owned(),
                "--wait-pid".to_owned(),
                "4242".to_owned()
            ]
        );
        assert_eq!(build_post_update_args(0), vec!["--post-update".to_owned()]);
    }

    #[test]
    fn test_resolve_sums_url_and_parse_expected_sha256() {
        let url = "https://github.com/yakyzzaa-bot/shaurmeaw-deadlock-launcher/releases/download/v1.0.1/ShaurMeaw.exe?download=1";
        let Ok((sums_url, filename)) = resolve_sums_url(url) else {
            panic!("resolve_sums_url should succeed for official release URL");
        };
        assert_eq!(
            sums_url,
            "https://github.com/yakyzzaa-bot/shaurmeaw-deadlock-launcher/releases/download/v1.0.1/SHA256SUMS.txt"
        );
        assert_eq!(filename, "ShaurMeaw.exe");

        let sample_sums = "\u{feff}AABBCCDDEEFF00112233445566778899AABBCCDDEEFF00112233445566778899 *ShaurMeaw.exe\r\n";
        let Ok(parsed) = parse_expected_sha256(sample_sums, &filename) else {
            panic!("parse_expected_sha256 should match ShaurMeaw.exe");
        };
        assert_eq!(
            parsed,
            "aabbccddeeff00112233445566778899aabbccddeeff00112233445566778899"
        );
        assert!(parse_expected_sha256("short *ShaurMeaw.exe", &filename).is_err());
        assert!(parse_expected_sha256(sample_sums, "Other.exe").is_err());
    }

    fn make_minimal_pe_payload(total_len: usize, fill: u8, is_dll: bool) -> Vec<u8> {
        let len = total_len.max(0x80);
        let mut payload = vec![fill; len];
        payload[0] = b'M';
        payload[1] = b'Z';
        let lfanew: u32 = 0x40;
        payload[0x3C..0x40].copy_from_slice(&lfanew.to_le_bytes());
        let pe = lfanew as usize;
        payload[pe..pe + 4].copy_from_slice(b"PE\0\0");
        let chars: u16 = if is_dll { IMAGE_FILE_DLL } else { 0x0002 };
        payload[pe + 22..pe + 24].copy_from_slice(&chars.to_le_bytes());
        payload
    }

    #[test]
    fn test_verify_downloaded_file_checks_pe_header_and_sha256() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "shaurmeaw_updater_test_{}_{nanos}",
            std::process::id()
        ));
        if let Err(e) = fs::create_dir_all(&root) {
            panic!("create temp dir failed: {e}");
        }

        let exe_path = root.join("ShaurMeaw_update.tmp");
        let mut payload = make_minimal_pe_payload((MIN_VALID_EXE_BYTES as usize) + 64, 0x90, false);
        if let Err(e) = fs::write(&exe_path, &payload) {
            panic!("write temp exe failed: {e}");
        }

        let Ok(actual_hash) = compute_file_sha256(&exe_path) else {
            panic!("compute_file_sha256 should succeed");
        };
        assert!(verify_downloaded_file(&exe_path, &actual_hash).is_ok());

        let wrong_hash = "0".repeat(64);
        assert!(verify_downloaded_file(&exe_path, &wrong_hash).is_err());

        payload[0] = b'X';
        if let Err(e) = fs::write(&exe_path, &payload) {
            panic!("overwrite temp exe failed: {e}");
        }
        assert!(verify_downloaded_file(&exe_path, &actual_hash).is_err());

        let _ = fs::remove_dir_all(&root);
    }

    fn make_temp_test_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "shaurmeaw_{tag}_{}_{nanos}",
            std::process::id()
        ));
        if let Err(e) = fs::create_dir_all(&dir) {
            panic!("create temp dir failed: {e}");
        }
        dir
    }

    #[test]
    fn test_preflight_dir_writable_succeeds_and_cleans_probe() {
        let root = make_temp_test_dir("preflight_ok");
        assert!(preflight_dir_writable(&root).is_ok());

        let has_leftover_probe = fs::read_dir(&root)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .any(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with(".shaurmeaw_write_probe_")
            });
        assert!(!has_leftover_probe, "Временный probe-файл должен удаляться");

        let missing = root.join("nonexistent_dir");
        assert!(preflight_dir_writable(&missing).is_err());

        let file_instead_of_dir = root.join("plain_file.txt");
        if let Err(e) = fs::write(&file_instead_of_dir, b"x") {
            panic!("write plain file failed: {e}");
        }
        assert!(preflight_dir_writable(&file_instead_of_dir).is_err());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_rename_with_retry_recovers_after_transient_locks() {
        let root = make_temp_test_dir("retry_rename");
        let src = root.join("a.tmp");
        let dst = root.join("b.exe");
        if let Err(e) = fs::write(&src, b"payload") {
            panic!("write src failed: {e}");
        }

        // Пока целевой файл удаляется в фоне или исходный временно недоступен — пробуем повторы:
        // симулируем временное отсутствие src на первых 2 итерациях через отложенное создание в том же потоке нельзя,
        // поэтому проверяем 2 отказа при отсутствии файла, затем создание на 3-й попытке в соседнем потоке.
        let delayed_src = root.join("delayed.tmp");
        let writer_src = delayed_src.clone();
        let handle = thread::spawn(move || {
            thread::sleep(Duration::from_millis(60));
            let _ = fs::write(&writer_src, b"recovered");
        });

        let res = rename_with_retry(&delayed_src, &dst, 12, Duration::from_millis(25));
        let _ = handle.join();
        assert!(res.is_ok(), "rename_with_retry должен дождаться готовности файла: {res:?}");
        assert_eq!(fs::read(&dst).ok().as_deref(), Some(b"recovered".as_slice()));
        assert!(!delayed_src.exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_swap_binaries_rolls_back_when_second_rename_fails() {
        let root = make_temp_test_dir("swap_rollback");
        let cur = root.join("ShaurMeaw.exe");
        let tmp = root.join(UPDATE_TMP_NAME);
        let bak = root.join(OLD_BACKUP_NAME);
        if let Err(e) = fs::write(&cur, b"OLD_EXE") {
            panic!("write cur failed: {e}");
        }
        if let Err(e) = fs::write(&tmp, b"NEW_EXE") {
            panic!("write tmp failed: {e}");
        }
        if let Err(e) = fs::write(&bak, b"STALE_BAK") {
            panic!("write stale bak failed: {e}");
        }

        let res = swap_binaries_with_ops(
            &cur,
            &tmp,
            &bak,
            |from, to| fs::rename(from, to),
            |_from, _to| Err(io::Error::from(io::ErrorKind::PermissionDenied)),
            |from, to| fs::rename(from, to),
        );

        assert!(res.is_err());
        assert!(cur.exists(), "Прежний .exe должен быть гарантированно восстановлен");
        assert_eq!(fs::read(&cur).ok().as_deref(), Some(b"OLD_EXE".as_slice()));
        assert!(!tmp.exists(), "Временный файл должен быть удалён при откате");
        assert!(!bak.exists(), "Бэкап должен вернуться на место текущего .exe");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_swap_binaries_readonly_bak_and_partial_fallback_copy_not_reported_ok() {
        let root = make_temp_test_dir("swap_ro_partial");
        let cur = root.join("ShaurMeaw.exe");
        let tmp = root.join(UPDATE_TMP_NAME);
        let bak = root.join(OLD_BACKUP_NAME);
        fs::write(&cur, b"OLD_EXE").unwrap();
        fs::write(&tmp, b"NEW_EXE").unwrap();
        fs::write(&bak, b"STALE_RO_BAK").unwrap();

        let mut perms = fs::metadata(&bak).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&bak, perms).unwrap();

        // Подменяем fallback fs::copy через swap_binaries_with_ops так, чтобы проверить:
        // 1) Read-Only .bak должен спокойно удалиться перед свопом,
        // 2) Если rollback не удался, частичный файл на месте current_exe (имитация битой копии)
        //    не должен давать сообщение "Прежний ShaurMeaw.exe восстановлен."
        let cur_broken = cur.clone();
        let res = swap_binaries_with_ops(
            &cur,
            &tmp,
            &bak,
            |from, to| fs::rename(from, to),
            |_from, _to| Err(io::Error::from(io::ErrorKind::PermissionDenied)),
            |_from, _to| {
                // Имитируем провал rename + порчу current_exe частичным файлом
                let _ = fs::write(&cur_broken, b"X");
                Err(io::Error::from(io::ErrorKind::PermissionDenied))
            },
        );
        let err = res.expect_err("откат при порванной копии обязан вернуть ошибку");
        assert!(
            !err.contains("Прежний ShaurMeaw.exe восстановлен"),
            "нельзя рапортовать восстановление при битом файле, получено: {err}"
        );

        // Отдельно проверяем частичный fallback fs::copy (скопировано < expected_bak_len):
        let bak_2 = root.join("bak2.bak");
        let cur_2 = root.join("cur2.exe");
        let tmp_2 = root.join("tmp2.tmp");
        fs::write(&cur_2, b"OLD_EXE_FULL").unwrap();
        fs::write(&tmp_2, b"NEW_EXE_FULL").unwrap();
        let res_partial_copy = swap_binaries_with_all_ops(
            &cur_2,
            &tmp_2,
            &bak_2,
            |from, to| fs::rename(from, to),
            |_from, _to| Err(io::Error::from(io::ErrorKind::PermissionDenied)),
            |_from, _to| Err(io::Error::from(io::ErrorKind::PermissionDenied)),
            |_from, to| {
                fs::write(to, b"PART")?;
                Ok(4)
            },
        );
        let err2 = res_partial_copy.expect_err("частичное копирование при откате обязано давать ошибку отката");
        assert!(!err2.contains("Прежний ShaurMeaw.exe восстановлен"), "{err2}");
        assert!(!cur_2.exists(), "неполная копия .exe должна быть удалена");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_swap_binaries_preserves_current_when_first_rename_fails() {
        let root = make_temp_test_dir("swap_first_fail");
        let cur = root.join("ShaurMeaw.exe");
        let tmp = root.join(UPDATE_TMP_NAME);
        let bak = root.join(OLD_BACKUP_NAME);
        if let Err(e) = fs::write(&cur, b"OLD_EXE") {
            panic!("write cur failed: {e}");
        }
        if let Err(e) = fs::write(&tmp, b"NEW_EXE") {
            panic!("write tmp failed: {e}");
        }

        let res = swap_binaries_with_ops(
            &cur,
            &tmp,
            &bak,
            |_from, _to| Err(io::Error::from(io::ErrorKind::PermissionDenied)),
            |from, to| fs::rename(from, to),
            |from, to| fs::rename(from, to),
        );

        assert!(res.is_err());
        assert_eq!(fs::read(&cur).ok().as_deref(), Some(b"OLD_EXE".as_slice()));
        assert!(!tmp.exists(), "Временный файл должен быть удалён");
        assert!(!bak.exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_stream_verified_pe_to_file_validates_mz_limits_and_sha256_on_the_fly() {
        let root = make_temp_test_dir("stream_pe");
        let dst = root.join(UPDATE_TMP_NAME);

        // Если старый .tmp помечен Read-Only, загрузка обязана снять атрибут и перезаписать его
        fs::write(&dst, b"stale_ro").unwrap();
        let mut perms = fs::metadata(&dst).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&dst, perms).unwrap();

        let payload = make_minimal_pe_payload(1024, 0x41, false);
        let expected = encode_lower_hex_digest(Sha256::digest(&payload).as_slice());

        // 1. Успешная потоковая запись дробными чанками (включая по 1 байту в начале)
        assert!(stream_verified_pe_to_file(&dst, &expected, 256, 2048, |sink| {
            sink(&payload[..1])?;
            sink(&payload[1..2])?;
            sink(&payload[2..500])?;
            sink(&payload[500..])?;
            Ok(())
        })
        .is_ok());
        assert_eq!(fs::read(&dst).ok().as_deref(), Some(payload.as_slice()));

        // 2. Ранний обрыв, если первые 2 байта не MZ
        let mut second_chunk_called = false;
        let bad_mz = stream_verified_pe_to_file(&dst, &expected, 256, 2048, |sink| {
            sink(b"PK\x03\x04")?;
            second_chunk_called = true;
            sink(&payload[4..])?;
            Ok(())
        });
        assert!(bad_mz.is_err());
        assert!(!second_chunk_called, "Поток должен обрываться сразу после проверки MZ");
        assert!(!dst.exists(), "Невалидный .tmp должен удаляться");

        // 3. Превышение max_bytes
        let over_limit = stream_verified_pe_to_file(&dst, &expected, 256, 512, |sink| {
            sink(&payload[..400])?;
            sink(&payload[400..])?;
            Ok(())
        });
        assert!(over_limit.is_err());
        assert!(!dst.exists());

        // 4. Меньше min_bytes
        let too_small = stream_verified_pe_to_file(&dst, &expected, 2048, 4096, |sink| {
            sink(&payload)?;
            Ok(())
        });
        assert!(too_small.is_err());
        assert!(!dst.exists());

        // 5. Неверный SHA-256 при корректных PE и размере
        let wrong_hash = "f".repeat(64);
        let bad_sha = stream_verified_pe_to_file(&dst, &wrong_hash, 256, 2048, |sink| {
            sink(&payload)?;
            Ok(())
        });
        assert!(bad_sha.is_err());
        assert!(!dst.exists());

        // 6. Отсечение DLL и мусорного e_lfanew без паник
        let dll_payload = make_minimal_pe_payload(1024, 0x90, true);
        let dll_hash = encode_lower_hex_digest(Sha256::digest(&dll_payload).as_slice());
        assert!(stream_verified_pe_to_file(&dst, &dll_hash, 256, 2048, |sink| {
            sink(&dll_payload)?;
            Ok(())
        })
        .is_err());

        let mut bad_lfanew = make_minimal_pe_payload(5000, 0x90, false);
        bad_lfanew[0x3C..0x40].copy_from_slice(&0xFFFF_FFF0u32.to_le_bytes());
        let bad_lf_hash = encode_lower_hex_digest(Sha256::digest(&bad_lfanew).as_slice());
        assert!(stream_verified_pe_to_file(&dst, &bad_lf_hash, 256, 8192, |sink| {
            sink(&bad_lfanew)?;
            Ok(())
        })
        .is_err());

        let _ = fs::remove_dir_all(&root);
    }
}
