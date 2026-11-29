//! Модуль 2: Автоматическое отслеживание обновлений (SHA-256 / mtime / Steam buildid)
//! и умное слияние (Smart Merge) KeyValues для `gameinfo.gi`.

mod kv_parser;
mod smart_merge;
mod watcher;

pub use kv_parser::find_closing_quote;
#[allow(unused_imports)]
pub use kv_parser::find_section_body;
pub use smart_merge::smart_merge;
pub use watcher::GameInfoWatcher;
pub(crate) use watcher::GameInfoSyncCore;

use std::fs;
use std::io::{BufRead, BufReader, ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::fs_safe::{atomic_write_with_retry, read_bytes_with_retry, read_text_lossy_with_retry};
use crate::gameinfo_presets::{self, CLEAN_VANILLA_MARKER};
use crate::settings::{GameInfoConfig, Settings};
use crate::steam;

use kv_parser::{parse_quoted_value, strip_quoted_key};
use smart_merge::LEGACY_CONVARS_START;

pub const SMART_MARKER_PREFIX: &str = "// [ShaurMeaw SmartMerge]";
pub const LEGACY_AUTHOR_HEADER: &str = "//  discord : ShaurMeaw";

pub fn gameinfo_path(game_path: &Path) -> PathBuf {
    game_path.join("game").join("citadel").join("gameinfo.gi")
}

pub fn vanilla_backup_path(game_path: &Path) -> PathBuf {
    game_path
        .join("game")
        .join("citadel")
        .join("gameinfo_vanilla_backup.gi")
}

fn citadel_dir(game_path: &Path) -> PathBuf {
    game_path.join("game").join("citadel")
}

fn write_citadel_file(game_path: &Path, target: &Path, bytes: &[u8]) -> Result<(), String> {
    let root = citadel_dir(game_path);
    let safe_target = crate::fs_safe::ensure_safe_path_within(target, &root)?;
    atomic_write_with_retry(&safe_target, bytes).map_err(|e| e.to_string())
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
#[serde(default)]
pub struct GameInfoState {
    pub active_preset: String,
    pub last_applied_sha256: Option<String>,
    pub last_applied_mtime_secs: Option<u64>,
    pub last_applied_build_id: Option<String>,
    pub last_vanilla_sha256: Option<String>,
}

impl GameInfoState {
    pub fn load() -> Self {
        Self::load_from(&Settings::gameinfo_state_path())
    }

    pub fn load_from(path: &Path) -> Self {
        read_text_lossy_with_retry(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        self.save_to(&Settings::gameinfo_state_path())
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .ok_or_else(|| "Некорректный путь к файлу состояния gameinfo_state.json".to_owned())?;
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        let safe_path = crate::fs_safe::ensure_safe_path_within(path, parent)?;
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        atomic_write_with_retry(&safe_path, json.as_bytes()).map_err(|e| e.to_string())
    }
}

#[derive(Clone, Debug)]
pub struct SyncReport {
    pub message: String,
    pub is_patch_adaptation: bool,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum SyncStatus {
    GameNotFound,
    UpToDate {
        active_preset: String,
        sha256_short: String,
        build_id: Option<String>,
        has_vanilla_backup: bool,
    },
    ExternalChangeDetected {
        reason: String,
        build_id: Option<String>,
        has_vanilla_backup: bool,
    },
}

// ============================================================ мониторинг и применение

/// Быстрый поиск `appmanifest_1422450.acf` без разбора `libraryfolders.vdf`, если манифест рядом.
pub(crate) fn steam_manifest_path(steam_path: &Path, game_path: &Path) -> Option<PathBuf> {
    let manifest_name = format!("appmanifest_{}.acf", steam::APP_ID);

    if let Some(steamapps) = game_path.parent().and_then(|p| p.parent()) {
        let direct = steamapps.join(&manifest_name);
        if direct.is_file() {
            return Some(direct);
        }
    }

    if steam_path.exists() {
        for lib in steam::library_folders(steam_path) {
            let candidate = lib.join("steamapps").join(&manifest_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    None
}

pub fn read_steam_build_id(steam_path: &Path, game_path: &Path) -> Option<String> {
    let manifest = steam_manifest_path(steam_path, game_path)?;
    let file = crate::fs_safe::open_file_with_retry(&manifest).ok()?;
    let mut reader = BufReader::with_capacity(16 * 1024, file);
    let mut line_buf = Vec::with_capacity(256);

    loop {
        line_buf.clear();
        let n = reader.read_until(b'\n', &mut line_buf).ok()?;
        if n == 0 {
            break;
        }
        let line = String::from_utf8_lossy(&line_buf);
        if let Some(after_key) = strip_quoted_key(line.trim(), "buildid") {
            if let Some(val) = parse_quoted_value(after_key.trim_start()) {
                if !val.is_empty() {
                    return Some(val);
                }
            }
        }
    }
    None
}

pub fn inspect_status(steam_path: &Path, game_path: &Path, state: &GameInfoState) -> SyncStatus {
    let gi_path = gameinfo_path(game_path);
    if !gi_path.exists() {
        return SyncStatus::GameNotFound;
    }

    let has_vanilla_backup = vanilla_backup_path(game_path).exists();
    let build_id = read_steam_build_id(steam_path, game_path);

    let Ok(bytes) = read_bytes_with_retry(&gi_path) else {
        return SyncStatus::GameNotFound;
    };
    let cur_sha = sha256_hex(&bytes);
    let sha256_short = cur_sha.chars().take(12).collect::<String>();
    let text = String::from_utf8_lossy(&bytes);
    let first_line = text.trim_start_matches('\u{feff}').lines().next().unwrap_or("").trim();

    if let Some(ref expected) = state.last_applied_sha256 {
        if expected != &cur_sha {
            return SyncStatus::ExternalChangeDetected {
                reason: "Файл gameinfo.gi изменён извне (вероятно, патч Valve или проверка файлов)"
                    .into(),
                build_id,
                has_vanilla_backup,
            };
        }
    } else if !first_line.starts_with(SMART_MARKER_PREFIX) {
        return SyncStatus::ExternalChangeDetected {
            reason: "Профиль ещё не адаптирован через Smart Merge".into(),
            build_id,
            has_vanilla_backup,
        };
    }

    if let Some(ref cur_build) = build_id {
        if state.last_applied_build_id.as_deref() != Some(cur_build.as_str()) {
            return SyncStatus::ExternalChangeDetected {
                reason: format!("Обнаружен новый билд Steam ({cur_build})"),
                build_id,
                has_vanilla_backup,
            };
        }
    }

    let active = if state.active_preset.is_empty() {
        gameinfo_presets::DEFAULT_PRESET_SHAURMEAW.to_owned()
    } else {
        state.active_preset.clone()
    };

    SyncStatus::UpToDate {
        active_preset: active,
        sha256_short,
        build_id,
        has_vanilla_backup,
    }
}

pub fn apply_preset(s: &Settings, preset_name: &str) -> Result<SyncReport, String> {
    apply_preset_in_dirs(
        &Settings::gameinfo_presets_dir(),
        &Settings::gameinfo_backups_dir(),
        &Settings::gameinfo_state_path(),
        Path::new(&s.steam_path),
        Path::new(&s.game_path),
        &s.gameinfo,
        preset_name,
    )
}

pub fn check_and_adapt_if_patched(s: &Settings) -> Result<Option<SyncReport>, String> {
    check_and_adapt_in_dirs(
        &Settings::gameinfo_presets_dir(),
        &Settings::gameinfo_backups_dir(),
        &Settings::gameinfo_state_path(),
        Path::new(&s.steam_path),
        Path::new(&s.game_path),
        &s.gameinfo,
    )
}

pub fn apply_preset_in_dirs(
    presets_dir: &Path,
    backups_dir: &Path,
    state_path: &Path,
    steam_path: &Path,
    game_path: &Path,
    cfg: &GameInfoConfig,
    preset_name: &str,
) -> Result<SyncReport, String> {
    let gi_path = gameinfo_path(game_path);
    if !gi_path.exists() {
        return Err("Файл game\\citadel\\gameinfo.gi не найден — проверьте путь к Deadlock".into());
    }

    let preset_text = gameinfo_presets::read_preset_in(presets_dir, preset_name)?;

    // Перед любой перезаписью создаём бэкап с датой и временем в backups/
    let _ = gameinfo_presets::create_timestamped_backup_in(backups_dir, game_path)?;

    let current = read_text_lossy_with_retry(&gi_path)
        .map_err(|e| format!("Не удалось прочитать gameinfo.gi: {e}"))?;
    let bak_path = vanilla_backup_path(game_path);

    let (new_vanilla, old_vanilla) = if !is_custom_file(&current) {
        // Текущий файл в игре — свежая официальная ваниль Valve!
        let old = read_text_lossy_with_retry(&bak_path)
            .ok()
            .filter(|b| !is_custom_file(b));
        write_citadel_file(game_path, &bak_path, current.as_bytes())
            .map_err(|e| format!("Не удалось сохранить gameinfo_vanilla_backup.gi: {e}"))?;
        (current, old)
    } else if bak_path.exists() {
        let bak = read_text_lossy_with_retry(&bak_path)
            .map_err(|e| format!("Не удалось прочитать gameinfo_vanilla_backup.gi: {e}"))?;
        if !is_custom_file(&bak) {
            (bak.clone(), Some(bak))
        } else {
            // Бэкап был повреждён кастомным файлом — берём встроенный официальный оригинал Valve
            let builtin = crate::embedded::valve_vanilla_gi();
            let _ = write_citadel_file(game_path, &bak_path, builtin.as_bytes());
            (builtin, None)
        }
    } else {
        // У пользователя уже стоял кастомный/модовый gameinfo.gi, а ванильного бэкапа ещё не было:
        // сохраняем встроенный официальный оригинал Valve как чистую базу
        let builtin = crate::embedded::valve_vanilla_gi();
        let _ = write_citadel_file(game_path, &bak_path, builtin.as_bytes());
        (builtin, None)
    };

    let build_id = read_steam_build_id(steam_path, game_path);
    let clean_vanilla_mode = is_clean_vanilla_preset(preset_name, &preset_text);
    let merged = smart_merge(
        &new_vanilla,
        &preset_text,
        old_vanilla.as_deref(),
        cfg,
        preset_name,
        build_id.as_deref(),
    )?;

    write_citadel_file(game_path, &gi_path, merged.as_bytes())
        .map_err(|e| format!("Не удалось записать gameinfo.gi: {e}"))?;

    let applied_sha = sha256_hex(merged.as_bytes());
    let vanilla_sha = sha256_hex(new_vanilla.as_bytes());
    let mtime = file_mtime_secs(&gi_path);

    let state = GameInfoState {
        active_preset: preset_name.to_owned(),
        last_applied_sha256: Some(applied_sha),
        last_applied_mtime_secs: mtime,
        last_applied_build_id: build_id,
        last_vanilla_sha256: Some(vanilla_sha),
    };
    state.save_to(state_path)?;

    let message = if clean_vanilla_mode {
        format!("Записан официальный gameinfo.gi от Valve (без модов, профиль [{preset_name}])")
    } else {
        format!("Профиль [{preset_name}] адаптирован и применён к gameinfo.gi")
    };

    Ok(SyncReport {
        message,
        is_patch_adaptation: false,
    })
}

pub fn check_and_adapt_in_dirs(
    presets_dir: &Path,
    backups_dir: &Path,
    state_path: &Path,
    steam_path: &Path,
    game_path: &Path,
    cfg: &GameInfoConfig,
) -> Result<Option<SyncReport>, String> {
    if !cfg.enabled {
        return Ok(None);
    }

    let state = GameInfoState::load_from(state_path);
    let status = inspect_status(steam_path, game_path, &state);
    let SyncStatus::ExternalChangeDetected { .. } = status else {
        return Ok(None);
    };

    let gi_path = gameinfo_path(game_path);
    if !gi_path.exists() {
        return Ok(None);
    }

    // Определяем активный профиль
    let preset_name = resolve_active_preset_name(presets_dir, cfg, &state)?;
    let preset_text = gameinfo_presets::read_preset_in(presets_dir, &preset_name)?;

    // 1. Бэкап текущего файла с датой и временем в backups/
    let _ = gameinfo_presets::create_timestamped_backup_in(backups_dir, game_path)?;

    // 2. Сравниваем с предыдущей ванилью (old_vanilla) и сохраняем новую официальную в gameinfo_vanilla_backup.gi
    let bak_path = vanilla_backup_path(game_path);
    let old_vanilla = read_text_lossy_with_retry(&bak_path)
        .ok()
        .filter(|b| !is_custom_file(b));
    let current = read_text_lossy_with_retry(&gi_path)
        .map_err(|e| format!("Не удалось прочитать gameinfo.gi: {e}"))?;

    let new_vanilla = if !is_custom_file(&current) {
        write_citadel_file(game_path, &bak_path, current.as_bytes())
            .map_err(|e| format!("Не удалось сохранить gameinfo_vanilla_backup.gi: {e}"))?;
        if is_clean_vanilla_preset(&preset_name, &preset_text) {
            let _ = gameinfo_presets::save_preset_in(
                presets_dir,
                gameinfo_presets::DEFAULT_PRESET_VALVE,
                &current,
                None,
            );
        }
        current
    } else if let Some(ref bak) = old_vanilla {
        bak.clone()
    } else {
        let builtin = crate::embedded::valve_vanilla_gi();
        let _ = write_citadel_file(game_path, &bak_path, builtin.as_bytes());
        builtin
    };

    let build_id = read_steam_build_id(steam_path, game_path);
    let merged = smart_merge(
        &new_vanilla,
        &preset_text,
        old_vanilla.as_deref(),
        cfg,
        &preset_name,
        build_id.as_deref(),
    )?;

    write_citadel_file(game_path, &gi_path, merged.as_bytes())
        .map_err(|e| format!("Не удалось записать gameinfo.gi: {e}"))?;

    let new_state = GameInfoState {
        active_preset: preset_name.clone(),
        last_applied_sha256: Some(sha256_hex(merged.as_bytes())),
        last_applied_mtime_secs: file_mtime_secs(&gi_path),
        last_applied_build_id: build_id,
        last_vanilla_sha256: Some(sha256_hex(new_vanilla.as_bytes())),
    };
    new_state.save_to(state_path)?;

    Ok(Some(SyncReport {
        message: format!(
            "Обнаружен патч Deadlock. Ваш профиль [{preset_name}] успешно адаптирован и применен"
        ),
        is_patch_adaptation: true,
    }))
}

pub fn restore_vanilla(game_path: &Path) -> Result<String, String> {
    let bak = vanilla_backup_path(game_path);
    let dst = gameinfo_path(game_path);
    if !bak.exists() {
        return Err("Официальная копия gameinfo_vanilla_backup.gi пока не создана".into());
    }

    let _ = gameinfo_presets::create_timestamped_backup(game_path)?;
    let bytes = read_bytes_with_retry(&bak)
        .map_err(|e| format!("Не удалось прочитать gameinfo_vanilla_backup.gi: {e}"))?;
    write_citadel_file(game_path, &dst, &bytes)
        .map_err(|e| format!("Не удалось восстановить ванильный gameinfo.gi: {e}"))?;

    // Обновляем состояние под чистый оригинал без лишнего чтения с диска
    let mut state = GameInfoState::load();
    state.last_applied_sha256 = Some(sha256_hex(&bytes));
    state.last_applied_mtime_secs = file_mtime_secs(&dst);
    let _ = state.save();
    Ok("Восстановлен оригинальный официальный gameinfo.gi (из gameinfo_vanilla_backup.gi)".into())
}

/// Скачивает свежий официальный `gameinfo.gi` Valve со SteamDB, обновляет
/// `gameinfo_vanilla_backup.gi` и пресет «Официальный от Valve (без модов)».
pub fn refresh_official_vanilla_from_steamdb(game_path: &Path) -> Result<String, String> {
    let official = gameinfo_presets::fetch_official_valve_from_steamdb()?;
    if game_path.join("game").join("citadel").exists() {
        let bak = vanilla_backup_path(game_path);
        write_citadel_file(game_path, &bak, official.as_bytes())
            .map_err(|e| format!("Не удалось обновить gameinfo_vanilla_backup.gi: {e}"))?;
    }
    Ok("Свежий официальный gameinfo.gi Valve скачан со SteamDB".into())
}

fn resolve_active_preset_name(
    presets_dir: &Path,
    cfg: &GameInfoConfig,
    state: &GameInfoState,
) -> Result<String, String> {
    let migrated_cfg = if cfg.active_preset == gameinfo_presets::LEGACY_PRESET_VANILLA {
        gameinfo_presets::DEFAULT_PRESET_VALVE
    } else {
        cfg.active_preset.as_str()
    };
    let migrated_state = if state.active_preset == gameinfo_presets::LEGACY_PRESET_VANILLA {
        gameinfo_presets::DEFAULT_PRESET_VALVE
    } else {
        state.active_preset.as_str()
    };

    let candidates = [
        migrated_cfg,
        migrated_state,
        gameinfo_presets::DEFAULT_PRESET_SHAURMEAW,
    ];
    for c in candidates {
        if !c.trim().is_empty() && gameinfo_presets::read_preset_in(presets_dir, c).is_ok() {
            return Ok(c.to_owned());
        }
    }
    gameinfo_presets::list_presets_in(presets_dir)
        .into_iter()
        .next()
        .map(|e| e.name)
        .ok_or_else(|| "В папке presets/ нет ни одного профиля gameinfo.gi".to_owned())
}

pub fn is_clean_vanilla_preset(preset_name: &str, preset_text: &str) -> bool {
    preset_name == gameinfo_presets::DEFAULT_PRESET_VALVE
        || preset_name == gameinfo_presets::LEGACY_PRESET_VANILLA
        || preset_text.contains(CLEAN_VANILLA_MARKER)
}

fn is_custom_file(content: &str) -> bool {
    let clean = content.trim_start_matches('\u{feff}');
    let first = clean.lines().next().unwrap_or("").trim();
    if first.starts_with(SMART_MARKER_PREFIX)
        || first.starts_with("// [ShaurMeaw GameInfo Patcher]")
        || first.eq_ignore_ascii_case(LEGACY_AUTHOR_HEADER)
    {
        return true;
    }

    if clean.contains(LEGACY_CONVARS_START) {
        return true;
    }

    // Если в SearchPaths (не в комментариях) вписаны пути модов
    for line in clean.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("//") {
            continue;
        }
        let code = trimmed.split("//").next().unwrap_or("").to_ascii_lowercase();
        if code.contains("citadel/addons") || code.contains("citadel/dmm_localization_default") {
            return true;
        }
    }

    false
}

pub(crate) fn file_mtime_secs(path: &Path) -> Option<u64> {
    fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
}

// ============================================================ SHA-256 (на базе sha2)

/// Инкрементальный построитель SHA-256 (FIPS 180-4) поверх оптимизированного крейта `sha2`.
pub struct Sha256Hasher(Sha256);

impl Sha256Hasher {
    pub fn new() -> Self {
        Self(Sha256::new())
    }

    pub fn update(&mut self, data: &[u8]) {
        if !data.is_empty() {
            self.0.update(data);
        }
    }

    pub fn finalize_hex(self) -> String {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let digest = self.0.finalize();
        let mut hex = String::with_capacity(64);
        for &byte in digest.as_slice() {
            hex.push(HEX[(byte >> 4) as usize] as char);
            hex.push(HEX[(byte & 0x0F) as usize] as char);
        }
        hex
    }
}

impl Default for Sha256Hasher {
    fn default() -> Self {
        Self::new()
    }
}

/// Вычисляет SHA-256 (FIPS 180-4) в виде lowercase hex-строки (64 символа).
pub fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256Hasher::new();
    hasher.update(data);
    hasher.finalize_hex()
}

/// Потоково вычисляет SHA-256 файла чанками по 64 КБ без загрузки файла в RAM.
pub fn sha256_file_streaming(path: &Path) -> std::io::Result<String> {
    let file = crate::fs_safe::open_file_with_retry(path)?;
    let mut reader = BufReader::with_capacity(crate::fs_safe::STREAM_CHUNK_SIZE, file);
    let mut chunk = [0u8; crate::fs_safe::STREAM_CHUNK_SIZE];
    let mut hasher = Sha256Hasher::new();

    loop {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => hasher.update(&chunk[..n]),
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(hasher.finalize_hex())
}

// ============================================================ автозапуск синхронизации

#[cfg(windows)]
const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(windows)]
const RUN_VALUE: &str = "ShaurMeawGameInfo";

pub fn is_autostart_enabled() -> bool {
    #[cfg(windows)]
    {
        use winreg::enums::HKEY_CURRENT_USER;
        use winreg::RegKey;
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        if let Ok(key) = hkcu.open_subkey(RUN_SUBKEY) {
            return key.get_value::<String, _>(RUN_VALUE).is_ok();
        }
    }
    false
}

pub fn set_autostart(enabled: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        use winreg::enums::HKEY_CURRENT_USER;
        use winreg::RegKey;
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let (key, _) = hkcu
            .create_subkey(RUN_SUBKEY)
            .map_err(|e| format!("Не удалось открыть автозагрузку Windows: {e}"))?;

        if enabled {
            let raw_exe = std::env::current_exe()
                .map_err(|e| format!("Не удалось определить путь к exe: {e}"))?;
            let exe = crate::fs_safe::strip_win32_verbatim_prefix(&raw_exe);
            let cmd = format!("\"{}\" --sync-gameinfo", exe.display());
            key.set_value(RUN_VALUE, &cmd)
                .map_err(|e| format!("Не удалось добавить в автозагрузку: {e}"))?;
        } else {
            let _ = key.delete_value(RUN_VALUE);
        }
    }
    Ok(())
}

// ============================================================ юнит-тесты

#[cfg(test)]
mod tests {
    use super::*;
    use super::kv_parser::{extract_top_level_kvs_map, replace_kv_line};
    use super::smart_merge::CONVARS_START;

    const SAMPLE_NEW_VANILLA: &str = r#""GameInfo"
{
    game        "citadel"
    title       "Citadel"
    tonemapping 1
    PGIVersion  "NEW_VALVE_PGI_HASH_2026"

    FileSystem
    {
        SearchPaths
        {
            Game_UILanguage     citadel_*LANGUAGE*
            Game_LowViolence    citadel_lv
            Game                citadel/new_valve_dlc
            Mod                 citadel
            Write               citadel
            Game                citadel
            Mod                 core
            Write               core
            Game                core
        }
    }

    RenderSystem
    {
        "NewValveRenderFlag" "1"
    }

    SceneSystem
    {
        GpuLightBinner 1
        FogCachedShadowAtlasWidth 2048
        FogCachedShadowAtlasHeight 2048
        FogCachedShadowTileSize 256
        CSMCascadeResolution 1024
        SunLightManagerCount 4
        SunLightManagerCountTools 4
        DefaultShadowTextureWidth 1024
        DefaultShadowTextureHeight 1024
        DynamicShadowResolution 1024
        TransformTextureRowCount 2048
        NonTexturedGradientFog 1
        CubemapFog 1
        VolumetricFog 1
        "NewValveSceneSetting" "42"
        WellKnownLightCookies
        {
            "blank" "materials/effects/lightcookies/blank.vtex"
        }
    }

    ConVars
    {
        "rate"
        {
            "min"       "98304"
            "default"   "786432"
        }
        "fps_max" "400"
        "new_valve_convar" "123"
    }
}
"#;

    fn count_braces(s: &str) -> (usize, usize) {
        let mut open = 0usize;
        let mut close = 0usize;
        for line in s.lines() {
            let mut in_str = false;
            let bytes = line.as_bytes();
            let mut i = 0;
            while i < bytes.len() {
                if !in_str && bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                    break;
                }
                if bytes[i] == b'"' {
                    in_str = !in_str;
                } else if !in_str && bytes[i] == b'{' {
                    open += 1;
                } else if !in_str && bytes[i] == b'}' {
                    close += 1;
                }
                i += 1;
            }
        }
        (open, close)
    }

    #[test]
    fn test_sha256_nist_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        // Двухблочный NIST-вектор (длина 56 байт — граница padding)
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn test_smart_merge_shaurmeaw_preset_onto_new_valve_patch() {
        let shaurmeaw_preset = crate::embedded::shaurmeaw_gi();
        let cfg = GameInfoConfig::default();
        let out = smart_merge(
            SAMPLE_NEW_VANILLA,
            &shaurmeaw_preset,
            None,
            &cfg,
            "ShaurMeaw (Мой конфиг)",
            Some("99887766"),
        )
        .unwrap();

        assert!(out.starts_with("// [ShaurMeaw SmartMerge] preset=\"ShaurMeaw (Мой конфиг)\" build=99887766"));
        // Сохранены свежие ключи Valve
        assert!(out.contains("PGIVersion  \"NEW_VALVE_PGI_HASH_2026\""));
        assert!(out.contains("citadel/new_valve_dlc"));
        assert!(out.contains("\"NewValveRenderFlag\" \"1\""));
        assert!(out.contains("TransformTextureRowCount 2048"));
        assert!(out.contains("\"NewValveSceneSetting\" \"42\""));
        assert!(out.contains("\"new_valve_convar\" \"123\""));

        // Перенесены модовые пути и обнулён SceneSystem
        assert!(out.contains("citadel/dmm_localization_default"));
        assert!(out.contains("citadel/addons"));
        assert!(out.contains("tonemapping 0"));
        assert!(out.contains("FogCachedShadowAtlasWidth 0"));
        assert!(out.contains("DynamicShadowResolution 0"));
        assert!(out.contains("VolumetricFog 0"));
        assert!(out.contains("Tonemapping 0"));

        // Перенесены ConVars ShaurMeaw
        assert!(out.contains("\"r_aspectratio\" \"2.3\""));
        assert!(out.contains(CONVARS_START));

        let (o, c) = count_braces(&out);
        assert_eq!(o, c, "Нарушен баланс фигурных скобок: open={o}, close={c}");
    }

    #[test]
    fn test_smart_merge_three_way_friend_preset() {
        let old_vanilla = r#""GameInfo"
{
    tonemapping 1
    FileSystem
    {
        SearchPaths
        {
            Mod citadel
            Game citadel
        }
    }
    SceneSystem
    {
        TransformTextureRowCount 1024
        DynamicShadowResolution 512
    }
    ConVars
    {
        "fps_max" "400"
    }
}"#;
        let friend_preset = r#""GameInfo"
{
    tonemapping 0
    FileSystem
    {
        SearchPaths
        {
            Game citadel/friend_mods
            Mod citadel
            Game citadel
        }
    }
    SceneSystem
    {
        TransformTextureRowCount 1024
        DynamicShadowResolution 0
    }
    ConVars
    {
        "fps_max" "144"
        "friend_custom_cvar" "42"
    }
}"#;

        let cfg = GameInfoConfig::default();
        let out = smart_merge(
            SAMPLE_NEW_VANILLA,
            friend_preset,
            Some(old_vanilla),
            &cfg,
            "Конфиг друга",
            Some("555"),
        )
        .unwrap();

        // Апдейт Valve TransformTextureRowCount (1024 -> 2048) сохранился!
        assert!(out.contains("TransformTextureRowCount 2048"));
        // Новый путь Valve сохранился + добавлен путь друга
        assert!(out.contains("citadel/new_valve_dlc"));
        assert!(out.contains("citadel/friend_mods"));
        // Отличия друга перенеслись
        assert!(out.contains("tonemapping 0"));
        assert!(out.contains("DynamicShadowResolution 0"));
        assert!(out.contains("\"fps_max\" \"144\""));
        assert!(out.contains("\"friend_custom_cvar\" \"42\""));
        assert!(out.contains("\"new_valve_convar\" \"123\""));

        let (o, c) = count_braces(&out);
        assert_eq!(o, c);
    }

    #[test]
    fn test_smart_merge_mods_only_and_clean_vanilla() {
        let cfg = GameInfoConfig::default();
        let mods_preset = r#""GameInfo"
{
    FileSystem
    {
        SearchPaths
        {
            Game citadel/addons
            Mod citadel
        }
    }
}"#;
        let mods_out =
            smart_merge(SAMPLE_NEW_VANILLA, mods_preset, None, &cfg, "Для модов", Some("1")).unwrap();
        assert!(mods_out.contains("citadel/addons"));
        assert!(mods_out.contains("DynamicShadowResolution 1024"));

        let clean_out = smart_merge(
            SAMPLE_NEW_VANILLA,
            "// [ShaurMeaw Clean Vanilla Preset]\n",
            None,
            &cfg,
            gameinfo_presets::DEFAULT_PRESET_VALVE,
            Some("1"),
        )
        .unwrap();
        assert!(!clean_out.contains("citadel/addons"));
        assert!(!clean_out.contains(SMART_MARKER_PREFIX));
        assert!(clean_out.contains("PGIVersion  \"NEW_VALVE_PGI_HASH_2026\""));
    }

    #[test]
    fn test_switch_from_custom_shaurmeaw_to_official_valve_without_prior_backup() {
        let root = std::env::temp_dir().join(format!(
            "shaurmeaw_switch_valve_test_{}",
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let presets_dir = root.join("presets");
        let backups_dir = root.join("backups");
        let state_path = root.join("gameinfo_state.json");
        let steam_dir = root.join("Steam");
        let game_dir = steam_dir.join("steamapps").join("common").join("Deadlock");
        let citadel_dir = game_dir.join("game").join("citadel");
        fs::create_dir_all(&citadel_dir).unwrap();
        fs::create_dir_all(steam_dir.join("steamapps")).unwrap();

        fs::write(
            steam_dir.join("steamapps").join("appmanifest_1422450.acf"),
            "\"AppState\"\n{\n    \"buildid\" \"26770241\"\n}\n",
        )
        .unwrap();

        // Ситуация как у пользователя: в игре изначально стоит кастомный gameinfo.gi, а бэкапа ванили ещё нет!
        fs::write(
            citadel_dir.join("gameinfo.gi"),
            crate::embedded::shaurmeaw_gi(),
        )
        .unwrap();

        gameinfo_presets::ensure_default_presets_in(&presets_dir).unwrap();
        let cfg = GameInfoConfig::default();

        let report = apply_preset_in_dirs(
            &presets_dir,
            &backups_dir,
            &state_path,
            &steam_dir,
            &game_dir,
            &cfg,
            gameinfo_presets::DEFAULT_PRESET_VALVE,
        )
        .unwrap();
        assert!(report.message.contains("официальный gameinfo.gi"));

        let gi_after = fs::read_to_string(citadel_dir.join("gameinfo.gi")).unwrap();
        assert!(!gi_after.contains(SMART_MARKER_PREFIX));
        assert!(!gi_after.contains(LEGACY_AUTHOR_HEADER));
        assert!(!gi_after.contains("citadel/addons"));
        assert!(!gi_after.contains("r_aspectratio"));
        assert!(gi_after.contains("PGIVersion \"48C04ECA"));

        // Статус должен показать UpToDate с активным пресетом Valve
        let state = GameInfoState::load_from(&state_path);
        match inspect_status(&steam_dir, &game_dir, &state) {
            SyncStatus::UpToDate { active_preset, .. } => {
                assert_eq!(active_preset, gameinfo_presets::DEFAULT_PRESET_VALVE);
            }
            other => panic!("Ожидался UpToDate, получено: {other:?}"),
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_switch_from_custom_shaurmeaw_to_mods_only_without_prior_backup() {
        let root = std::env::temp_dir().join(format!(
            "shaurmeaw_switch_mods_test_{}",
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let presets_dir = root.join("presets");
        let backups_dir = root.join("backups");
        let state_path = root.join("gameinfo_state.json");
        let steam_dir = root.join("Steam");
        let game_dir = steam_dir.join("steamapps").join("common").join("Deadlock");
        let citadel_dir = game_dir.join("game").join("citadel");
        fs::create_dir_all(&citadel_dir).unwrap();
        fs::create_dir_all(steam_dir.join("steamapps")).unwrap();

        fs::write(
            citadel_dir.join("gameinfo.gi"),
            crate::embedded::shaurmeaw_gi(),
        )
        .unwrap();

        gameinfo_presets::ensure_default_presets_in(&presets_dir).unwrap();
        let cfg = GameInfoConfig::default();

        apply_preset_in_dirs(
            &presets_dir,
            &backups_dir,
            &state_path,
            &steam_dir,
            &game_dir,
            &cfg,
            gameinfo_presets::DEFAULT_PRESET_MODS,
        )
        .unwrap();

        let gi_after = fs::read_to_string(citadel_dir.join("gameinfo.gi")).unwrap();
        assert!(gi_after.contains("citadel/addons"));
        assert!(!gi_after.contains("r_aspectratio"));
        assert!(!gi_after.contains("CORE QUALITY"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_patch_detection_workflow_with_backups() {
        let root = std::env::temp_dir().join(format!(
            "shaurmeaw_sync_test_{}",
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let presets_dir = root.join("presets");
        let backups_dir = root.join("backups");
        let state_path = root.join("gameinfo_state.json");
        let steam_dir = root.join("Steam");
        let game_dir = steam_dir.join("steamapps").join("common").join("Deadlock");
        let citadel_dir = game_dir.join("game").join("citadel");
        fs::create_dir_all(&citadel_dir).unwrap();
        fs::create_dir_all(steam_dir.join("steamapps")).unwrap();

        fs::write(
            steam_dir.join("steamapps").join("appmanifest_1422450.acf"),
            "\"AppState\"\n{\n    \"buildid\" \"10001\"\n}\n",
        )
        .unwrap();
        fs::write(citadel_dir.join("gameinfo.gi"), SAMPLE_NEW_VANILLA).unwrap();

        gameinfo_presets::ensure_default_presets_in(&presets_dir).unwrap();
        let cfg = GameInfoConfig {
            active_preset: gameinfo_presets::DEFAULT_PRESET_SHAURMEAW.to_owned(),
            ..Default::default()
        };

        // 1. Первичное применение пресета
        let first_report = apply_preset_in_dirs(
            &presets_dir,
            &backups_dir,
            &state_path,
            &steam_dir,
            &game_dir,
            &cfg,
            &cfg.active_preset,
        )
        .unwrap();
        assert!(!first_report.is_patch_adaptation);
        assert!(vanilla_backup_path(&game_dir).exists());

        // Проверим, что повторная проверка без изменений ничего не делает
        assert!(check_and_adapt_in_dirs(
            &presets_dir,
            &backups_dir,
            &state_path,
            &steam_dir,
            &game_dir,
            &cfg,
        )
        .unwrap()
        .is_none());

        // 2. Имитируем патч Valve: Steam перезаписывает gameinfo.gi и обновляет buildid
        let patched_by_valve = SAMPLE_NEW_VANILLA.replace(
            "NEW_VALVE_PGI_HASH_2026",
            "VALVE_PATCH_2026_NOV_HASH",
        );
        fs::write(citadel_dir.join("gameinfo.gi"), patched_by_valve).unwrap();
        fs::write(
            steam_dir.join("steamapps").join("appmanifest_1422450.acf"),
            "\"AppState\"\n{\n    \"buildid\" \"10002\"\n}\n",
        )
        .unwrap();

        // 3. Проверяем автодетект и Smart Merge
        let adapt_report = check_and_adapt_in_dirs(
            &presets_dir,
            &backups_dir,
            &state_path,
            &steam_dir,
            &game_dir,
            &cfg,
        )
        .unwrap()
        .expect("Патч должен быть обнаружен");

        assert!(adapt_report.is_patch_adaptation);
        assert_eq!(
            adapt_report.message,
            "Обнаружен патч Deadlock. Ваш профиль [ShaurMeaw (Мой конфиг)] успешно адаптирован и применен"
        );

        let result_gi = fs::read_to_string(citadel_dir.join("gameinfo.gi")).unwrap();
        assert!(result_gi.contains("VALVE_PATCH_2026_NOV_HASH"));
        assert!(result_gi.contains("citadel/addons"));
        assert!(result_gi.contains("\"r_aspectratio\" \"2.3\""));
        assert!(gameinfo_presets::list_backups_in(&backups_dir).len() >= 2);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_smart_merge_performance_fps_preset_onto_new_valve_patch() {
        let perf_preset = crate::embedded::performance_fps_gi();
        let patched_valve = crate::embedded::valve_vanilla_gi()
            .replace(
                "48C04ECAFC6448F8D3F41F0AA3A15D065501751CF45FBE32DF6CB951BC4F7F6E",
                "NEW_VALVE_PATCH_2026_OPT",
            )
            .replace(
                "ComputeShaderSkinning 1",
                "ComputeShaderSkinning 1\n\t\tNewValvePatchKey 777",
            );

        let cfg = GameInfoConfig::default();
        let out = smart_merge(
            &patched_valve,
            &perf_preset,
            None,
            &cfg,
            gameinfo_presets::DEFAULT_PRESET_PERFORMANCE_FPS,
            Some("33445566"),
        )
        .unwrap();

        assert!(out.starts_with(
            "// [ShaurMeaw SmartMerge] preset=\"Перформанс FPS (OptimizationLock 4.0)\" build=33445566"
        ));
        // Сохранены свежие ключи Valve
        assert!(out.contains("NEW_VALVE_PATCH_2026_OPT"));
        assert!(out.contains("NewValvePatchKey 777"));

        // Перенесены SearchPaths (custom + addons)
        assert!(out.contains("citadel/custom"));
        assert!(out.contains("citadel/addons"));

        // SceneSystem FPS-оптимизации
        assert!(out.contains("HDRFrameBuffer"));
        assert!(out.contains("ParticleBufferSize"));

        // RenderSystem / WorldRenderer / Particles FPS-оптимизации
        assert!(out.contains("ExecuteQueuedCommandBuffers"));
        assert!(out.contains("MaxPreloadTextureResolution"));
        assert!(out.contains("GrassCastsShadows\t\t\t\t0"));
        assert!(out.contains("ParticlesFoggedByDefault"));

        // ConVars FPS-оптимизации
        assert!(out.contains("sc_clutter_enable"));
        assert!(out.contains("r_citadel_shadow_quality"));
        assert!(out.contains("r_farz"));

        let (o, c) = count_braces(&out);
        assert_eq!(o, c, "Нарушен баланс скобок: open={o}, close={c}");
    }

    #[test]
    fn test_smart_merge_ultra_fps_preset_and_tweak_overrides() {
        let ultra_fps_preset = crate::embedded::ultra_fps_gi();
        let patched_valve = crate::embedded::valve_vanilla_gi().replace(
            "48C04ECAFC6448F8D3F41F0AA3A15D065501751CF45FBE32DF6CB951BC4F7F6E",
            "VALVE_ULTRA_FPS_TEST_HASH",
        );

        let cfg = GameInfoConfig {
            fov_preset: crate::settings::FovPreset::Fov90,
            hide_hp_names: true,
            bright_outlines: true,
            no_flash_lights: true,
            no_camera_shake: true,
            cpu_threads_boost: true,
            ..Default::default()
        };

        let out = smart_merge(
            &patched_valve,
            &ultra_fps_preset,
            None,
            &cfg,
            gameinfo_presets::DEFAULT_PRESET_ULTRA_FPS,
            Some("44556677"),
        )
        .unwrap();

        assert!(out.starts_with(
            "// [ShaurMeaw SmartMerge] preset=\"Ультра FPS (Без теней и тумана)\" build=44556677"
        ));
        assert!(out.contains("VALVE_ULTRA_FPS_TEST_HASH"));
        assert!(out.contains("citadel/addons"));
        assert!(out.contains("CSMCascadeResolution 0"));
        assert!(out.contains("VolumetricFog 0"));
        assert!(out.contains("r_aspectratio"));
        assert!(out.contains("\"2.15\""));
        assert!(out.contains("cl_glow_brightness"));
        assert!(out.contains("\"1.5\""));
        assert!(out.contains("citadel_unit_status_hide_names"));
        assert!(out.contains("r_muzzleflashbrightness"));
        assert!(out.contains("r_threaded_particles"));

        let (o, c) = count_braces(&out);
        assert_eq!(o, c, "Нарушен баланс скобок: open={o}, close={c}");
    }

    #[test]
    fn test_smart_merge_preserves_november_2026_build_6864_sections() {
        let mut nov_vanilla = crate::embedded::valve_vanilla_gi()
            .replace(
                "48C04ECAFC6448F8D3F41F0AA3A15D065501751CF45FBE32DF6CB951BC4F7F6E",
                "NOV_2026_BUILD_6864_HASH",
            )
            .replace(
                "Game\t\t\t\tcitadel",
                "Game\t\t\t\tcitadel_patch\r\n\t\t\tGame\t\t\t\tcitadel",
            )
            .replace(
                "\"net_gather_child_fields_only\" \"1\"",
                "\"net_gather_child_fields_only\" \"1\"\r\n\t\t\"r_nov2026_new_cvar\" \"1\"",
            );
        if let Some(pos) = nov_vanilla.rfind('}') {
            nov_vanilla.insert_str(
                pos,
                "\n    ShaderSystem\n    {\n        VulkanPipelineCache 1\n    }\n    NetworkSystem\n    {\n        NetChannelMaxFragments 64\n    }\n",
            );
        }
        assert!(nov_vanilla.contains("citadel_patch"));
        assert!(nov_vanilla.contains("r_nov2026_new_cvar"));

        let cfg = GameInfoConfig::default();
        let out = smart_merge(
            &nov_vanilla,
            &crate::embedded::shaurmeaw_gi(),
            None,
            &cfg,
            gameinfo_presets::DEFAULT_PRESET_SHAURMEAW,
            Some("26764805"),
        )
        .unwrap();

        assert!(out.contains("NOV_2026_BUILD_6864_HASH"));
        assert!(out.contains("ShaderSystem"));
        assert!(out.contains("VulkanPipelineCache 1"));
        assert!(out.contains("NetworkSystem"));
        assert!(out.contains("NetChannelMaxFragments 64"));
        assert!(out.contains("citadel_patch"));
        assert!(out.contains("r_nov2026_new_cvar"));
        assert!(out.contains("citadel/addons"));

        let (o, c) = count_braces(&out);
        assert_eq!(o, c, "Нарушен баланс скобок: open={o}, close={c}");
    }

    #[test]
    fn test_kv_parser_handles_escaped_quotes_multiline_and_cyrillic() {
        let vdf = concat!(
            "\"GameInfo\"\n",
            "{\n",
            "    title \"Deadlock \\\"Я\\\" {тест}\"\n",
            "    \"multiline\" \"строка 1\n",
            "    { внутри строки } // не секция\n",
            "    строка 3\"\n",
            "    tonemapping 1 // комментарий // в конце\n",
            "    FileSystem\n",
            "    {\n",
            "        SearchPaths\n",
            "        {\n",
            "            Game citadel\n",
            "        }\n",
            "    }\n",
            "    ConVars\n",
            "    {\n",
            "        fps_max 400\n",
            "    }\n",
            "}\n",
        );

        let (gs, ge) = find_section_body(vdf, "GameInfo").expect("секция GameInfo должна находиться");
        let kvs = extract_top_level_kvs_map(&vdf[gs..ge]);
        assert_eq!(kvs.get("tonemapping").map(String::as_str), Some("1"));
        assert!(kvs.get("title").is_some_and(|t| t.contains("\\\"Я\\\"")));

        let line_bare = "    fps_max 400 // max";
        let replaced = replace_kv_line(line_bare, "fps_max", "240 0").unwrap();
        assert_eq!(replaced, "    fps_max \"240 0\" // max");
    }

    #[test]
    fn test_sha256_streaming_matches_in_memory_across_chunk_boundaries() {
        let root = std::env::temp_dir().join(format!(
            "shaurmeaw_sha256_stream_{}_{}",
            std::process::id(),
            UNIX_EPOCH.elapsed().map(|d| d.as_nanos()).unwrap_or(1)
        ));
        fs::create_dir_all(&root).unwrap();

        let payload: Vec<u8> = (0..(150 * 1024 + 317))
            .map(|i| ((i * 73 + 19) % 256) as u8)
            .collect();
        let path = root.join("large_mod.vpk");
        fs::write(&path, &payload).unwrap();

        let expected = sha256_hex(&payload);
        let streamed = sha256_file_streaming(&path).unwrap();
        assert_eq!(streamed, expected);

        let empty_path = root.join("empty.vpk");
        fs::write(&empty_path, b"").unwrap();
        assert_eq!(sha256_file_streaming(&empty_path).unwrap(), sha256_hex(b""));

        let _ = fs::remove_dir_all(&root);
    }
}
