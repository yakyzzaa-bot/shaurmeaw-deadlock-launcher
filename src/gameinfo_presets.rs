//! Модуль 1: Каталог и менеджер профилей (пресетов) `gameinfo.gi` и резервных копий.
//!
//! - Пресеты хранятся в `%APPDATA%\ShaurMeaw\presets\<имя>.gi` + `meta.json` (URL-источники).
//! - Резервные копии с датой и временем создаются в `%APPDATA%\ShaurMeaw\backups\`.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::settings::Settings;

pub const DEFAULT_PRESET_SHAURMEAW: &str = "ShaurMeaw (Мой конфиг)";
pub const DEFAULT_PRESET_PERFORMANCE_FPS: &str = "Перформанс FPS (OptimizationLock 4.0)";
pub const DEFAULT_PRESET_ULTRA_FPS: &str = "Ультра FPS (Без теней и тумана)";
pub const DEFAULT_PRESET_VALVE: &str = "Официальный от Valve (без модов)";
pub const DEFAULT_PRESET_MODS: &str = "Для модов";
pub const LEGACY_PRESET_VANILLA: &str = "Чистый оригинал";
pub const CLEAN_VANILLA_MARKER: &str = "// [ShaurMeaw Clean Vanilla Preset]";

pub const VALVE_STEAMDB_URL: &str =
    "https://raw.githubusercontent.com/SteamDatabase/GameTracking-Deadlock/master/game/citadel/gameinfo.gi";

const MODS_PRESET_CONTENT: &str = r#""GameInfo"
{
    FileSystem
    {
// Deadlock Mod Manager - Start
        SearchPaths
        {
            Game_UILanguage     citadel_*LANGUAGE*
            Game_LowViolence    citadel_lv
            Game                citadel/dmm_localization_default
            Game                citadel/addons
            Mod                 citadel
            Write               citadel
            Game                citadel
            Mod                 core
            Write               core
            Game                core
        }
// Deadlock Mod Manager - End
    }
}
"#;

const MAX_BACKUPS_TO_KEEP: usize = 40;

#[derive(Clone, Debug)]
pub struct PresetEntry {
    pub name: String,
    pub path: PathBuf,
    pub size_bytes: u64,
    pub modified_label: String,
    pub source_url: Option<String>,
}

#[derive(Clone, Debug)]
pub struct BackupEntry {
    pub name: String,
    pub path: PathBuf,
    pub size_bytes: u64,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
struct PresetMeta {
    #[serde(default, with = "crate::security::serde_dpapi_opt_string")]
    source_url: Option<String>,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
struct PresetsMetaFile {
    #[serde(default)]
    presets: HashMap<String, PresetMeta>,
}

// ============================================================ публичные обёртки

pub fn ensure_default_presets() {
    let _ = ensure_default_presets_in(&Settings::gameinfo_presets_dir());
}

pub fn read_preset(name: &str) -> Result<String, String> {
    read_preset_in(&Settings::gameinfo_presets_dir(), name)
}

pub fn save_preset(name: &str, content: &str, source_url: Option<String>) -> Result<String, String> {
    save_preset_in(&Settings::gameinfo_presets_dir(), name, content, source_url)
}

pub fn create_from_current(game_path: &Path, name: &str) -> Result<String, String> {
    create_from_current_in(&Settings::gameinfo_presets_dir(), game_path, name)
}

pub fn import_from_file(src: &Path, name_override: Option<&str>) -> Result<String, String> {
    import_from_file_in(&Settings::gameinfo_presets_dir(), src, name_override)
}

pub fn import_from_url(url: &str, name: &str) -> Result<String, String> {
    import_from_url_in(&Settings::gameinfo_presets_dir(), url, name)
}

pub fn refresh_from_url(name: &str) -> Result<String, String> {
    refresh_from_url_in(&Settings::gameinfo_presets_dir(), name)
}

pub fn fetch_official_valve_from_steamdb() -> Result<String, String> {
    fetch_official_valve_from_steamdb_in(&Settings::gameinfo_presets_dir())
}

pub fn rename_preset(old_name: &str, new_name: &str) -> Result<String, String> {
    rename_preset_in(&Settings::gameinfo_presets_dir(), old_name, new_name)
}

pub fn delete_preset(name: &str) -> Result<(), String> {
    delete_preset_in(&Settings::gameinfo_presets_dir(), name)
}

pub fn create_timestamped_backup(game_path: &Path) -> Result<Option<PathBuf>, String> {
    create_timestamped_backup_in(&Settings::gameinfo_backups_dir(), game_path)
}

pub fn restore_backup(backup_path: &Path, game_path: &Path) -> Result<String, String> {
    restore_backup_in(&Settings::gameinfo_backups_dir(), backup_path, game_path)
}

// ============================================================ реализация с явными папками

pub fn ensure_default_presets_in(dir: &Path) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("Не удалось создать папку presets: {e}"))?;
    let has_any = fs::read_dir(dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| {
            let p = e.path();
            p.is_file()
                && p.extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("gi"))
        });

    if !has_any {
        save_preset_in(
            dir,
            DEFAULT_PRESET_SHAURMEAW,
            &crate::embedded::shaurmeaw_gi(),
            None,
        )?;
        save_preset_in(
            dir,
            DEFAULT_PRESET_PERFORMANCE_FPS,
            &crate::embedded::performance_fps_gi(),
            None,
        )?;
        save_preset_in(
            dir,
            DEFAULT_PRESET_ULTRA_FPS,
            &crate::embedded::ultra_fps_gi(),
            None,
        )?;
        save_preset_in(
            dir,
            DEFAULT_PRESET_VALVE,
            &crate::embedded::valve_vanilla_gi(),
            None,
        )?;
        save_preset_in(dir, DEFAULT_PRESET_MODS, MODS_PRESET_CONTENT, None)?;
    } else {
        // Миграция со старой 2-строчной заглушки «Чистый оригинал» на полноценный файл Valve
        let legacy_path = dir.join(format!("{LEGACY_PRESET_VANILLA}.gi"));
        if legacy_path.exists() {
            if let Ok(txt) = fs::read_to_string(&legacy_path) {
                if txt.contains(CLEAN_VANILLA_MARKER) {
                    let _ = fs::remove_file(&legacy_path);
                }
            }
        }
        let perf_path = dir.join(format!("{DEFAULT_PRESET_PERFORMANCE_FPS}.gi"));
        if !perf_path.exists() {
            save_preset_in(
                dir,
                DEFAULT_PRESET_PERFORMANCE_FPS,
                &crate::embedded::performance_fps_gi(),
                None,
            )?;
        }
        let ultra_fps_path = dir.join(format!("{DEFAULT_PRESET_ULTRA_FPS}.gi"));
        if !ultra_fps_path.exists() {
            save_preset_in(
                dir,
                DEFAULT_PRESET_ULTRA_FPS,
                &crate::embedded::ultra_fps_gi(),
                None,
            )?;
        }
        let valve_path = dir.join(format!("{DEFAULT_PRESET_VALVE}.gi"));
        if !valve_path.exists() {
            save_preset_in(
                dir,
                DEFAULT_PRESET_VALVE,
                &crate::embedded::valve_vanilla_gi(),
                None,
            )?;
        }
    }
    Ok(())
}

pub fn list_presets_in(dir: &Path) -> Vec<PresetEntry> {
    let meta = load_meta(dir);
    let mut list = Vec::new();
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("gi"))
            {
                if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                    let meta_fs = entry.metadata().ok();
                    let size_bytes = meta_fs.as_ref().map(|m| m.len()).unwrap_or(0);
                    let modified_label = meta_fs
                        .and_then(|m| m.modified().ok())
                        .map(format_system_time_human)
                        .unwrap_or_else(|| "—".to_owned());
                    let source_url = meta
                        .presets
                        .get(stem)
                        .and_then(|m| m.source_url.clone())
                        .filter(|u| !u.trim().is_empty());
                    list.push(PresetEntry {
                        name: stem.to_owned(),
                        path: p,
                        size_bytes,
                        modified_label,
                        source_url,
                    });
                }
            }
        }
    }
    list.sort_by(|a, b| {
        preset_sort_rank(&a.name)
            .cmp(&preset_sort_rank(&b.name))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    list
}

fn preset_sort_rank(name: &str) -> u8 {
    if name == DEFAULT_PRESET_SHAURMEAW {
        0
    } else if name == DEFAULT_PRESET_PERFORMANCE_FPS {
        1
    } else if name == DEFAULT_PRESET_ULTRA_FPS {
        2
    } else if name == DEFAULT_PRESET_VALVE {
        3
    } else if name == DEFAULT_PRESET_MODS {
        4
    } else {
        5
    }
}

pub fn fetch_official_valve_from_steamdb_in(dir: &Path) -> Result<String, String> {
    crate::security::validate_github_url(VALVE_STEAMDB_URL)?;
    let content = download_url_text(VALVE_STEAMDB_URL, crate::security::validate_github_url)?;
    validate_gameinfo_text(&content)?;
    if !content.contains("SearchPaths") || !content.contains("ConVars") {
        return Err("Скачанный со SteamDB файл не содержит SearchPaths/ConVars".into());
    }
    save_preset_in(dir, DEFAULT_PRESET_VALVE, &content, None)?;
    Ok(content)
}

pub fn read_preset_in(dir: &Path, name: &str) -> Result<String, String> {
    let clean = sanitize_name(name)?;
    let path = crate::fs_safe::ensure_safe_path_within(&dir.join(format!("{clean}.gi")), dir)?;
    crate::fs_safe::read_text_lossy_with_retry(&path)
        .map_err(|e| format!("Не удалось прочитать пресет «{clean}»: {e}"))
}

pub fn save_preset_in(
    dir: &Path,
    name: &str,
    content: &str,
    source_url: Option<String>,
) -> Result<String, String> {
    let clean = sanitize_name(name)?;
    let path = crate::fs_safe::ensure_safe_path_within(&dir.join(format!("{clean}.gi")), dir)?;
    crate::fs_safe::atomic_write_with_retry(&path, content.as_bytes())
        .map_err(|e| format!("Не удалось сохранить пресет «{clean}»: {e}"))?;

    let mut meta = load_meta(dir);
    if let Some(url) = source_url.filter(|u| !u.trim().is_empty()) {
        meta.presets.insert(
            clean.clone(),
            PresetMeta {
                source_url: Some(url),
            },
        );
    }
    let _ = save_meta(dir, &meta);
    Ok(clean)
}

pub fn create_from_current_in(dir: &Path, game_path: &Path, name: &str) -> Result<String, String> {
    let gi = gameinfo_file(game_path);
    if !gi.exists() {
        return Err("Файл game\\citadel\\gameinfo.gi не найден в папке Deadlock".into());
    }
    let content = crate::fs_safe::read_text_lossy_with_retry(&gi)
        .map_err(|e| format!("Не удалось прочитать текущий gameinfo.gi: {e}"))?;
    save_preset_in(dir, name, &content, None)
}

pub fn import_from_file_in(
    dir: &Path,
    src: &Path,
    name_override: Option<&str>,
) -> Result<String, String> {
    let content = crate::fs_safe::read_safe_import_text(src, 2 * 1024 * 1024)?;
    validate_gameinfo_text(&content)?;

    let fallback_name = src
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Импортированный профиль");
    let raw_name = name_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback_name);

    save_preset_in(dir, raw_name, &content, None)
}

pub fn import_from_url_in(dir: &Path, url: &str, name: &str) -> Result<String, String> {
    let url = url.trim();
    crate::security::verify_host_public_dns(url)?;

    let content = download_url_text(url, crate::security::validate_user_external_url)?;
    validate_gameinfo_text(&content)?;

    let preset_name = if name.trim().is_empty() {
        guess_name_from_url(url)
    } else {
        name.trim().to_owned()
    };

    save_preset_in(dir, &preset_name, &content, Some(url.to_owned()))
}

pub fn refresh_from_url_in(dir: &Path, name: &str) -> Result<String, String> {
    let clean = sanitize_name(name)?;
    let meta = load_meta(dir);
    let url = meta
        .presets
        .get(&clean)
        .and_then(|m| m.source_url.as_deref())
        .ok_or_else(|| format!("У профиля «{clean}» не привязана Raw-ссылка"))?;

    crate::security::verify_host_public_dns(url)?;
    let content = download_url_text(url, crate::security::validate_user_external_url)?;
    validate_gameinfo_text(&content)?;
    save_preset_in(dir, &clean, &content, Some(url.to_owned()))
}

pub fn rename_preset_in(dir: &Path, old_name: &str, new_name: &str) -> Result<String, String> {
    let old_clean = sanitize_name(old_name)?;
    let new_clean = sanitize_name(new_name)?;
    if old_clean == new_clean {
        return Ok(new_clean);
    }

    let old_path =
        crate::fs_safe::ensure_safe_path_within(&dir.join(format!("{old_clean}.gi")), dir)?;
    let new_path =
        crate::fs_safe::ensure_safe_path_within(&dir.join(format!("{new_clean}.gi")), dir)?;
    if !old_path.exists() {
        return Err(format!("Пресет «{old_clean}» не найден"));
    }
    if new_path.exists() {
        return Err(format!("Пресет с именем «{new_clean}» уже существует"));
    }

    fs::rename(&old_path, &new_path)
        .map_err(|e| format!("Не удалось переименовать пресет: {e}"))?;

    let mut meta = load_meta(dir);
    if let Some(entry) = meta.presets.remove(&old_clean) {
        meta.presets.insert(new_clean.clone(), entry);
        let _ = save_meta(dir, &meta);
    }
    Ok(new_clean)
}

pub fn delete_preset_in(dir: &Path, name: &str) -> Result<(), String> {
    let clean = sanitize_name(name)?;
    let path = crate::fs_safe::ensure_safe_path_within(&dir.join(format!("{clean}.gi")), dir)?;
    if !path.exists() {
        return Err(format!("Пресет «{clean}» не найден"));
    }
    fs::remove_file(&path).map_err(|e| format!("Не удалось удалить пресет: {e}"))?;

    let mut meta = load_meta(dir);
    if meta.presets.remove(&clean).is_some() {
        let _ = save_meta(dir, &meta);
    }
    Ok(())
}

// ============================================================ бэкапы (backups/)

pub fn create_timestamped_backup_in(
    backups_dir: &Path,
    game_path: &Path,
) -> Result<Option<PathBuf>, String> {
    let gi = gameinfo_file(game_path);
    if !gi.exists() {
        return Ok(None);
    }

    fs::create_dir_all(backups_dir)
        .map_err(|e| format!("Не удалось создать папку backups: {e}"))?;

    let stamp = format_timestamp_now();
    let mut dst = backups_dir.join(format!("gameinfo_{stamp}.gi"));
    let mut idx = 1usize;
    while dst.exists() {
        dst = backups_dir.join(format!("gameinfo_{stamp}_{idx}.gi"));
        idx += 1;
    }

    let safe_dst = crate::fs_safe::ensure_safe_path_within(&dst, backups_dir)?;
    let bytes = crate::fs_safe::read_bytes_with_retry(&gi)
        .map_err(|e| format!("Не удалось прочитать gameinfo.gi: {e}"))?;
    crate::fs_safe::atomic_write_with_retry(&safe_dst, &bytes)
        .map_err(|e| format!("Не удалось создать бэкап gameinfo.gi: {e}"))?;

    rotate_backups(backups_dir, MAX_BACKUPS_TO_KEEP);
    Ok(Some(dst))
}

pub fn list_backups_in(backups_dir: &Path) -> Vec<BackupEntry> {
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir(backups_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("gi"))
            {
                let name = p
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("backup.gi")
                    .to_owned();
                let size_bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
                out.push(BackupEntry {
                    name,
                    path: p,
                    size_bytes,
                });
            }
        }
    }
    // Обратный порядок по имени `gameinfo_YYYY-MM-DD_HH-MM-SS.gi` -> свежие сверху
    out.sort_by(|a, b| b.name.cmp(&a.name));
    out
}

pub fn restore_backup_in(
    backups_dir: &Path,
    backup_path: &Path,
    game_path: &Path,
) -> Result<String, String> {
    if !crate::steam::is_valid_game_dir(game_path) {
        return Err("Папка Deadlock не найдена — укажите её во вкладке «Пути»".into());
    }
    if !backup_path.exists() {
        return Err("Файл бэкапа не найден".into());
    }
    let safe_bak = crate::fs_safe::ensure_safe_path_within(backup_path, backups_dir)?;
    let gi = gameinfo_file(game_path);
    if gi.exists() {
        let _ = create_timestamped_backup_in(backups_dir, game_path);
    } else if let Some(parent) = gi.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let citadel = game_path.join("game").join("citadel");
    let safe_gi = crate::fs_safe::ensure_safe_path_within(&gi, &citadel)?;

    let bytes = crate::fs_safe::read_bytes_with_retry(&safe_bak)
        .map_err(|e| format!("Не удалось прочитать бэкап: {e}"))?;
    crate::fs_safe::atomic_write_with_retry(&safe_gi, &bytes)
        .map_err(|e| format!("Не удалось восстановить бэкап: {e}"))?;
    let name = safe_bak
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("backup.gi");
    Ok(format!("Восстановлен бэкап {name}"))
}

fn rotate_backups(backups_dir: &Path, keep: usize) {
    let list = list_backups_in(backups_dir);
    for old in list.into_iter().skip(keep) {
        let _ = fs::remove_file(old.path);
    }
}

// ============================================================ вспомогательные

fn gameinfo_file(game_path: &Path) -> PathBuf {
    game_path.join("game").join("citadel").join("gameinfo.gi")
}

fn validate_gameinfo_text(text: &str) -> Result<(), String> {
    let clean = text.trim_start_matches('\u{feff}');
    if clean.trim().is_empty() {
        return Err("Файл не похож на корректный gameinfo.gi (пустой файл)".into());
    }
    if clean.contains(CLEAN_VANILLA_MARKER) {
        return Ok(());
    }
    let has_gameinfo_block = clean.lines().any(|line| {
        let trimmed = line.trim();
        if trimmed.starts_with("//") {
            return false;
        }
        let lower = trimmed.to_ascii_lowercase();
        lower == "gameinfo"
            || lower == "\"gameinfo\""
            || lower.starts_with("\"gameinfo\"")
            || lower.starts_with("gameinfo{")
            || lower.starts_with("gameinfo ")
            || lower.starts_with("gameinfo\t")
    });
    if !has_gameinfo_block || !clean.contains('{') || !clean.contains('}') {
        return Err("Файл не похож на корректный gameinfo.gi (не найдена секция GameInfo)".into());
    }
    Ok(())
}

pub fn sanitize_name(raw: &str) -> Result<String, String> {
    crate::fs_safe::sanitize_filename(raw)
        .map_err(|e| if e == "Введите корректное название" { "Введите корректное название профиля".into() } else { e })
}

fn download_url_text<F>(url: &str, allow_url: F) -> Result<String, String>
where
    F: Fn(&str) -> Result<(), String>,
{
    const MAX_DOWNLOAD_BYTES: usize = 2 * 1024 * 1024;
    let opts = crate::win_http::HttpRequestOptions {
        user_agent: concat!("ShaurMeaw/", env!("CARGO_PKG_VERSION")),
        accept: None,
        connect_timeout_ms: 10_000,
        receive_timeout_ms: 10_000,
        total_deadline: std::time::Duration::from_secs(10),
        max_redirects: crate::win_http::DEFAULT_MAX_REDIRECTS,
    };
    let text = crate::win_http::get_utf8_limited(url, &opts, MAX_DOWNLOAD_BYTES, true, allow_url)?;
    if text.trim().is_empty() {
        return Err("Сервер вернул пустой ответ".into());
    }
    Ok(text)
}

fn guess_name_from_url(url: &str) -> String {
    let without_suffix = url.split(['?', '#']).next().unwrap_or(url);
    let last_seg = without_suffix
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty() && !s.contains(':'))
        .unwrap_or("RemoteConfig");
    let lower = last_seg.to_ascii_lowercase();
    let stem = if lower.ends_with(".gi") && last_seg.len() > 3 {
        &last_seg[..last_seg.len() - 3]
    } else if lower.ends_with(".txt") && last_seg.len() > 4 {
        &last_seg[..last_seg.len() - 4]
    } else {
        last_seg
    };
    sanitize_name(stem).unwrap_or_else(|_| "Конфиг по ссылке".to_owned())
}

fn meta_path(dir: &Path) -> PathBuf {
    dir.join("meta.json")
}

fn load_meta(dir: &Path) -> PresetsMetaFile {
    crate::fs_safe::read_text_lossy_with_retry(&meta_path(dir))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_meta(dir: &Path, meta: &PresetsMetaFile) -> Result<(), String> {
    let json = serde_json::to_string_pretty(meta).map_err(|e| e.to_string())?;
    let safe = crate::fs_safe::ensure_safe_path_within(&meta_path(dir), dir)?;
    crate::fs_safe::atomic_write_with_retry(&safe, json.as_bytes()).map_err(|e| e.to_string())
}

/// Форматирует `SystemTime` в читаемую дату (`DD.MM.YYYY HH:MM`, UTC).
pub fn format_system_time_human(time: SystemTime) -> String {
    let Ok(dur) = time.duration_since(UNIX_EPOCH) else {
        return "—".to_owned();
    };
    let unix_secs = dur.as_secs() as i64;
    let days = unix_secs.div_euclid(86_400);
    let sod = unix_secs.rem_euclid(86_400);
    let hour = sod / 3600;
    let minute = (sod % 3600) / 60;
    let (year, month, day) = civil_from_days(days);
    format!("{day:02}.{month:02}.{year:04} {hour:02}:{minute:02}")
}

/// Форматирует текущее время (UTC) в `YYYY-MM-DD_HH-MM-SS` без внешних зависимостей.
pub fn format_timestamp_now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    format_unix_timestamp(secs)
}

fn format_unix_timestamp(unix_secs: i64) -> String {
    let days = unix_secs.div_euclid(86_400);
    let sod = unix_secs.rem_euclid(86_400);
    let hour = sod / 3600;
    let minute = (sod % 3600) / 60;
    let second = sod % 60;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}_{hour:02}-{minute:02}-{second:02}")
}

/// Алгоритм Говарда Хиннанта для преобразования дней с 1970-01-01 в (год, месяц, день).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    (year, m as u32, d as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_unix_timestamp_format() {
        assert_eq!(format_unix_timestamp(0), "1970-01-01_00-00-00");
        // 2026-11-21 00:00:00 UTC
        assert_eq!(format_unix_timestamp(1_795_219_200), "2026-11-21_00-00-00");
    }

    #[test]
    fn test_presets_crud_and_backups() {
        let root = std::env::temp_dir().join(format!(
            "shaurmeaw_presets_test_{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let presets_dir = root.join("presets");
        let backups_dir = root.join("backups");
        let game_dir = root.join("Deadlock");
        let gi_dir = game_dir.join("game").join("citadel");
        fs::create_dir_all(&gi_dir).unwrap();
        fs::write(gi_dir.join("gameinfo.gi"), "\"GameInfo\"\n{\n    game \"citadel\"\n}\n").unwrap();

        ensure_default_presets_in(&presets_dir).unwrap();
        let list = list_presets_in(&presets_dir);
        assert_eq!(list.len(), 5);
        assert_eq!(list[0].name, DEFAULT_PRESET_SHAURMEAW);
        assert_eq!(list[1].name, DEFAULT_PRESET_PERFORMANCE_FPS);
        assert_eq!(list[2].name, DEFAULT_PRESET_ULTRA_FPS);

        let created = create_from_current_in(&presets_dir, &game_dir, "Мой тест").unwrap();
        assert_eq!(created, "Мой тест");

        let renamed = rename_preset_in(&presets_dir, "Мой тест", "Тест 2").unwrap();
        assert_eq!(renamed, "Тест 2");
        assert!(read_preset_in(&presets_dir, "Тест 2").is_ok());

        let bak = create_timestamped_backup_in(&backups_dir, &game_dir).unwrap();
        assert!(bak.is_some());
        assert_eq!(list_backups_in(&backups_dir).len(), 1);

        delete_preset_in(&presets_dir, "Тест 2").unwrap();
        assert!(read_preset_in(&presets_dir, "Тест 2").is_err());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    #[cfg(windows)]
    fn test_winhttp_crack_url_parses_https_and_query() {
        let p = crate::win_http::crack_url(VALVE_STEAMDB_URL).unwrap();
        assert!(p.is_https);
        assert_eq!(p.host, "raw.githubusercontent.com");
        assert_eq!(p.port, 443);
        assert_eq!(
            p.path_and_query,
            "/SteamDatabase/GameTracking-Deadlock/master/game/citadel/gameinfo.gi"
        );

        let p2 = crate::win_http::crack_url("http://example.com:8080/cfg?a=1").unwrap();
        assert!(!p2.is_https);
        assert_eq!(p2.host, "example.com");
        assert_eq!(p2.port, 8080);
        assert_eq!(p2.path_and_query, "/cfg?a=1");

        assert!(crate::win_http::crack_url("file:///C:/test.txt").is_err());
    }

    #[test]
    fn test_validate_gameinfo_text_strict_checks() {
        assert!(validate_gameinfo_text("<html><body>hello</body></html>").is_err());
        assert!(validate_gameinfo_text("// just GameInfo in comment").is_err());
        assert!(validate_gameinfo_text("\"GameInfo\"\n{\n    game \"citadel\"\n}").is_ok());
        assert!(validate_gameinfo_text("GameInfo\n{\n    game \"citadel\"\n}").is_ok());
    }

    #[test]
    #[cfg(windows)]
    fn test_preset_meta_dpapi_encrypts_source_url() {
        let secret_url = "https://gist.githubusercontent.com/user/deadlock/raw/gameinfo.gi";
        let meta = PresetMeta {
            source_url: Some(secret_url.to_owned()),
        };
        let json = serde_json::to_string(&meta).expect("serialize meta");
        assert!(
            !json.contains("gist.githubusercontent.com"),
            "source_url должен быть зашифрован DPAPI в JSON"
        );
        assert!(json.contains("dpapi:"));
        let decoded: PresetMeta = serde_json::from_str(&json).expect("deserialize meta");
        assert_eq!(decoded.source_url.as_deref(), Some(secret_url));
    }

    #[test]
    fn test_restore_backup_rejects_invalid_game_dir_and_guess_name_strips_fragment_and_case() {
        let root = std::env::temp_dir().join(format!(
            "shaurmeaw_restore_guard_test_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let backups_dir = root.join("backups");
        let invalid_game_dir = root.join("not_a_deadlock_install");
        fs::create_dir_all(&backups_dir).unwrap();
        let bak_file = backups_dir.join("gameinfo_2026-11-29_00-00-00.gi");
        fs::write(&bak_file, "\"GameInfo\"\n{\n    game \"citadel\"\n}\n").unwrap();

        let res = restore_backup_in(&backups_dir, &bak_file, &invalid_game_dir);
        assert!(
            res.is_err(),
            "restore_backup_in обязан отклонять невалидную папку Deadlock до создания подпапок"
        );
        assert!(
            !invalid_game_dir.join("game").exists(),
            "невалидный путь не должен создавать каталог game/citadel"
        );

        assert_eq!(
            guess_name_from_url("https://example.com/cfg/MyConfig.GI#v2"),
            "MyConfig"
        );
        assert_eq!(
            guess_name_from_url("https://example.com/cfg/test_cfg.TXT?raw=1#section"),
            "test_cfg"
        );

        let _ = fs::remove_dir_all(&root);
    }
}
