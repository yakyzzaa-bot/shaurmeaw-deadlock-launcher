//! Поиск Steam и установленной игры Deadlock на любом диске и в реестре Windows.

use std::path::{Path, PathBuf};

use zeroize::Zeroize;

/// Steam AppID игры Deadlock.
pub const APP_ID: &str = "1422450";

/// Проверяет, похожа ли папка на установленный клиент Steam.
pub fn is_valid_steam_dir(path: &Path) -> bool {
    !path.as_os_str().is_empty() && path.join("steam.exe").is_file()
}

/// Пытается восстановить корень Steam по пути к Deadlock (`...\Steam\steamapps\common\Deadlock`).
pub fn infer_steam_from_game(game: &Path) -> Option<PathBuf> {
    let steam_candidate = game.ancestors().nth(3)?;
    is_valid_steam_dir(steam_candidate).then(|| steam_candidate.to_path_buf())
}

/// Ищет папку Steam: через реестр Windows (HKCU/HKLM), переменные окружения и на всех дисках.
pub fn find_steam_path() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
        use winreg::RegKey;

        // HKCU\Software\Valve\Steam -> SteamPath / SteamExe
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        if let Ok(key) = hkcu.open_subkey(r"Software\Valve\Steam") {
            if let Ok(p) = key.get_value::<String, _>("SteamPath") {
                let path = PathBuf::from(p.replace('/', "\\"));
                if is_valid_steam_dir(&path) {
                    return Some(path);
                }
            }
            if let Ok(exe) = key.get_value::<String, _>("SteamExe") {
                let exe_path = PathBuf::from(exe.replace('/', "\\"));
                if let Some(parent) = exe_path.parent() {
                    if is_valid_steam_dir(parent) {
                        return Some(parent.to_path_buf());
                    }
                }
            }
        }

        // HKLM -> InstallPath (32-bit и 64-bit ветки)
        let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
        for sub in [r"SOFTWARE\WOW6432Node\Valve\Steam", r"SOFTWARE\Valve\Steam"] {
            if let Ok(key) = hklm.open_subkey(sub) {
                if let Ok(p) = key.get_value::<String, _>("InstallPath") {
                    let path = PathBuf::from(p.replace('/', "\\"));
                    if is_valid_steam_dir(&path) {
                        return Some(path);
                    }
                }
            }
        }
    }

    // Стандартные пути через переменные окружения
    for var in ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"] {
        if let Ok(base) = std::env::var(var) {
            let trimmed = base.trim();
            if !trimmed.is_empty() {
                let candidate = PathBuf::from(trimmed).join("Steam");
                if is_valid_steam_dir(&candidate) {
                    return Some(candidate);
                }
            }
        }
    }

    // Сканирование типовых папок Steam на всех существующих дисках C:\ .. Z:\
    for drive in b'C'..=b'Z' {
        let root_str = format!("{}:\\", drive as char);
        let root = Path::new(&root_str);
        if !root.exists() {
            continue;
        }
        for rel in [
            "Steam",
            r"Program Files (x86)\Steam",
            r"Program Files\Steam",
            r"Games\Steam",
            r"SteamLibrary\Steam",
        ] {
            let candidate = root.join(rel);
            if is_valid_steam_dir(&candidate) {
                return Some(candidate);
            }
        }
    }

    None
}

fn push_unique_lib(libs: &mut Vec<PathBuf>, candidate: PathBuf) {
    let norm = candidate
        .to_string_lossy()
        .trim_end_matches(['\\', '/'])
        .to_ascii_lowercase();
    if norm.is_empty() {
        return;
    }
    let duplicate = libs.iter().any(|l| {
        l.to_string_lossy()
            .trim_end_matches(['\\', '/'])
            .to_ascii_lowercase()
            == norm
    });
    if !duplicate {
        libs.push(candidate);
    }
}

/// Разбирает содержимое `libraryfolders.vdf` (как новый формат с `"path"`, так и старый `"1" "D:\\..."`).
pub fn parse_library_folders_vdf(text: &str, base_steam: &Path) -> Vec<PathBuf> {
    let mut libs = Vec::new();
    if !base_steam.as_os_str().is_empty() {
        push_unique_lib(&mut libs, base_steam.to_path_buf());
    }

    for line in text.lines() {
        let Some((key_raw, val_raw)) = parse_vdf_kv(line) else {
            continue;
        };
        let key = key_raw.trim();
        let val = val_raw.trim();
        if val.is_empty() {
            continue;
        }

        let is_modern_path = key.eq_ignore_ascii_case("path");
        let is_legacy_numeric_path = !key.is_empty()
            && key.bytes().all(|b| b.is_ascii_digit())
            && (val.contains(":\\") || val.contains(":/") || val.starts_with("\\\\"));

        if is_modern_path || is_legacy_numeric_path {
            let normalized = val.replace("\\\\", "\\").replace('/', "\\");
            push_unique_lib(&mut libs, PathBuf::from(normalized));
        }
    }

    libs
}

/// Возвращает все библиотеки Steam из `steamapps/libraryfolders.vdf`.
pub fn library_folders(steam: &Path) -> Vec<PathBuf> {
    let vdf = steam.join("steamapps").join("libraryfolders.vdf");
    match crate::fs_safe::read_text_lossy_with_retry(&vdf) {
        Ok(text) => parse_library_folders_vdf(&text, steam),
        Err(_) => {
            let mut libs = Vec::new();
            if !steam.as_os_str().is_empty() {
                libs.push(steam.to_path_buf());
            }
            libs
        }
    }
}

/// Ищет Deadlock: в библиотеках указанного Steam, в реестре Uninstall и на всех дисках C:\..Z:\.
pub fn find_deadlock_anywhere(steam_hint: Option<&Path>) -> Option<PathBuf> {
    if let Some(steam) = steam_hint {
        if !steam.as_os_str().is_empty() && steam.exists() {
            if let Some(found) = library_folders(steam)
                .into_iter()
                .map(|lib| lib.join("steamapps").join("common").join("Deadlock"))
                .find(|candidate| is_valid_game_dir(candidate))
            {
                return Some(found);
            }
        }
    }

    #[cfg(windows)]
    {
        use winreg::enums::HKEY_LOCAL_MACHINE;
        use winreg::RegKey;

        let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
        for sub in [
            format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Steam App {APP_ID}"),
            format!(r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\Steam App {APP_ID}"),
        ] {
            if let Ok(key) = hklm.open_subkey(sub) {
                if let Ok(loc) = key.get_value::<String, _>("InstallLocation") {
                    let candidate = PathBuf::from(loc.replace('/', "\\"));
                    if is_valid_game_dir(&candidate) {
                        return Some(candidate);
                    }
                }
            }
        }
    }

    for drive in b'C'..=b'Z' {
        let root_str = format!("{}:\\", drive as char);
        let root = Path::new(&root_str);
        if !root.exists() {
            continue;
        }
        for rel in [
            r"SteamLibrary\steamapps\common\Deadlock",
            r"Steam\steamapps\common\Deadlock",
            r"Games\Steam\steamapps\common\Deadlock",
            r"Games\SteamLibrary\steamapps\common\Deadlock",
            r"Program Files (x86)\Steam\steamapps\common\Deadlock",
            r"Program Files\Steam\steamapps\common\Deadlock",
        ] {
            let candidate = root.join(rel);
            if is_valid_game_dir(&candidate) {
                return Some(candidate);
            }
        }
    }

    None
}

/// Похоже ли это на корневую папку Deadlock.
pub fn is_valid_game_dir(game: &Path) -> bool {
    game.join("game").join("citadel").exists()
}

/// Папка с конфигами: Deadlock\game\citadel\cfg
pub fn cfg_dir(game: &Path) -> PathBuf {
    game.join("game").join("citadel").join("cfg")
}

/// Исполняемый файл игры: `deadlock.exe` (приоритетно) или fallback `project8.exe`.
pub fn game_exe(game: &Path) -> PathBuf {
    let win64 = game.join("game").join("bin").join("win64");
    let primary = win64.join("deadlock.exe");
    if primary.exists() {
        return primary;
    }
    let fallback = win64.join("project8.exe");
    if fallback.exists() {
        return fallback;
    }
    primary
}

const STEAM_ID64_BASE: u64 = 76_561_197_960_265_728;

#[derive(Default)]
struct VdfLineState {
    in_quotes: bool,
    escape: bool,
    cur: String,
}

enum VdfEvent {
    Atom(String),
    OpenBrace,
    CloseBrace(usize),
}

fn parse_vdf_line_events(line: &str, state: &mut VdfLineState) -> Vec<VdfEvent> {
    let mut events = Vec::new();
    let mut prev_slash = false;
    let src = if !state.in_quotes {
        line.trim_start_matches('\u{FEFF}')
    } else {
        line
    };
    let bom_offset = line.len() - src.len();

    for (idx, ch) in src.char_indices() {
        if state.in_quotes {
            if state.escape {
                match ch {
                    'n' => state.cur.push('\n'),
                    'r' => state.cur.push('\r'),
                    't' => state.cur.push('\t'),
                    _ => state.cur.push(ch),
                }
                state.escape = false;
            } else if ch == '\\' {
                state.escape = true;
            } else if ch == '"' {
                state.in_quotes = false;
                events.push(VdfEvent::Atom(std::mem::take(&mut state.cur)));
            } else {
                state.cur.push(ch);
            }
        } else {
            if ch == '/' && prev_slash {
                break;
            }
            prev_slash = ch == '/';
            match ch {
                '"' => state.in_quotes = true,
                '{' => events.push(VdfEvent::OpenBrace),
                '}' => events.push(VdfEvent::CloseBrace(bom_offset + idx)),
                _ => {}
            }
        }
    }

    if state.in_quotes {
        state.cur.push('\n');
    }

    events
}

fn parse_vdf_line(line: &str) -> (Vec<String>, i32) {
    let mut state = VdfLineState::default();
    let events = parse_vdf_line_events(line, &mut state);
    let mut tokens = Vec::new();
    let mut brace_delta = 0i32;
    for ev in events {
        match ev {
            VdfEvent::Atom(s) => tokens.push(s),
            VdfEvent::OpenBrace => brace_delta += 1,
            VdfEvent::CloseBrace(_) => brace_delta -= 1,
        }
    }
    (tokens, brace_delta)
}

fn parse_vdf_kv(line: &str) -> Option<(String, String)> {
    let (mut tokens, _) = parse_vdf_line(line);
    if tokens.len() >= 2 {
        let v = tokens.swap_remove(1);
        let k = tokens.swap_remove(0);
        Some((k, v))
    } else {
        None
    }
}

/// Извлекает `"PersonaName"` из `userdata\<id>\config\localconfig.vdf`.
pub fn parse_localconfig_persona(text: &str) -> Option<String> {
    for line in text.lines() {
        if let Some((key, val)) = parse_vdf_kv(line) {
            if key.eq_ignore_ascii_case("PersonaName") {
                let nick = val.trim();
                if !nick.is_empty() {
                    return Some(nick.to_owned());
                }
            }
        }
    }
    None
}

#[derive(Default)]
struct LoginUserEntry {
    steam_id64: u64,
    persona_name: String,
    most_recent: bool,
    auto_login: bool,
    timestamp: u64,
}

/// Извлекает ник активного пользователя из `config\loginusers.vdf` с учётом `ActiveUser`.
pub fn parse_loginusers_persona(text: &str, active_user_id: Option<u32>) -> Option<String> {
    let mut entries: Vec<LoginUserEntry> = Vec::new();
    let mut depth: i32 = 0;
    let mut pending_id: Option<u64> = None;
    let mut current: Option<LoginUserEntry> = None;

    for line in text.lines() {
        let (tokens, delta) = parse_vdf_line(line);
        let prev_depth = depth;
        let next_depth = (depth + delta).max(0);

        if prev_depth == 1 {
            if let [first] = tokens.as_slice() {
                if let Ok(sid) = first.trim().parse::<u64>() {
                    pending_id = Some(sid);
                }
            }
        }

        if prev_depth < 2 && next_depth >= 2 {
            if let Some(sid) = pending_id.take() {
                current = Some(LoginUserEntry {
                    steam_id64: sid,
                    ..Default::default()
                });
            }
        }

        if prev_depth == 2 || next_depth == 2 {
            if let Some(ref mut entry) = current {
                if let [k_raw, v_raw, ..] = tokens.as_slice() {
                    let key = k_raw.trim();
                    let val = v_raw.trim();
                    if key.eq_ignore_ascii_case("PersonaName") {
                        entry.persona_name = val.to_owned();
                    } else if key.eq_ignore_ascii_case("MostRecent") {
                        entry.most_recent = val == "1";
                    } else if key.eq_ignore_ascii_case("AutoLogin") {
                        entry.auto_login = val == "1";
                    } else if key.eq_ignore_ascii_case("timestamp") {
                        entry.timestamp = val.parse::<u64>().unwrap_or(0);
                    }
                }
            }
        }

        if prev_depth >= 2 && next_depth < 2 {
            if let Some(entry) = current.take() {
                if !entry.persona_name.is_empty() {
                    entries.push(entry);
                }
            }
        }

        depth = next_depth;
    }

    if let Some(entry) = current.take() {
        if !entry.persona_name.is_empty() {
            entries.push(entry);
        }
    }

    if entries.is_empty() {
        return None;
    }

    if let Some(uid) = active_user_id.filter(|&u| u > 0) {
        let target_sid = STEAM_ID64_BASE + uid as u64;
        if let Some(found) = entries.iter().find(|e| e.steam_id64 == target_sid) {
            return Some(found.persona_name.clone());
        }
    }

    entries
        .into_iter()
        .max_by_key(|e| (e.most_recent, e.auto_login, e.timestamp))
        .map(|e| e.persona_name)
}

/// Читает ID активного пользователя Steam из реестра Windows (`HKCU\Software\Valve\Steam\ActiveProcess\ActiveUser`).
pub fn active_steam_user_id() -> Option<u32> {
    #[cfg(windows)]
    {
        use winreg::enums::HKEY_CURRENT_USER;
        use winreg::RegKey;

        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        if let Ok(key) = hkcu.open_subkey(r"Software\Valve\Steam\ActiveProcess") {
            if let Ok(uid) = key.get_value::<u32, _>("ActiveUser") {
                if uid > 0 {
                    return Some(uid);
                }
            }
        }
    }
    None
}

/// Определяет текущий отображаемый ник игрока из Steam (`localconfig.vdf` / `loginusers.vdf`).
pub fn current_persona_name(steam_dir: &Path) -> Option<String> {
    let resolved_root;
    let root = if !steam_dir.as_os_str().is_empty() && steam_dir.exists() {
        steam_dir
    } else {
        resolved_root = find_steam_path()?;
        resolved_root.as_path()
    };

    let active_uid = active_steam_user_id();
    if let Some(uid) = active_uid {
        let localconfig = root
            .join("userdata")
            .join(uid.to_string())
            .join("config")
            .join("localconfig.vdf");
        if let Ok(mut bytes) = std::fs::read(&localconfig) {
            let nick = {
                let text = String::from_utf8_lossy(&bytes);
                parse_localconfig_persona(&text)
            };
            bytes.zeroize();
            if nick.is_some() {
                return nick;
            }
        }
    }

    let loginusers = root.join("config").join("loginusers.vdf");
    if let Ok(mut bytes) = std::fs::read(&loginusers) {
        let nick = {
            let text = String::from_utf8_lossy(&bytes);
            parse_loginusers_persona(&text, active_uid)
        };
        bytes.zeroize();
        if nick.is_some() {
            return nick;
        }
    }

    None
}

fn escape_vdf_value(val: &str) -> String {
    let mut out = String::with_capacity(val.len() + 8);
    for ch in val.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(ch),
        }
    }
    out
}

fn is_apps_deadlock_stack(stack: &[String]) -> bool {
    let len = stack.len();
    if len < 2 || stack[len - 1] != APP_ID || !stack[len - 2].eq_ignore_ascii_case("apps") {
        return false;
    }
    // В полном `localconfig.vdf` секция с `LaunchOptions` всегда находится под `"Steam" -> "apps"`,
    // в отличие от `"WebStorage" -> "apps"` или `"depots"`.
    if stack
        .iter()
        .any(|s| s.eq_ignore_ascii_case("webstorage") || s.eq_ignore_ascii_case("depots"))
    {
        return false;
    }
    len == 2 || stack[len - 3].eq_ignore_ascii_case("steam")
}

fn split_launch_args_preserving_quotes(s: &str) -> Vec<&str> {
    let mut args = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let start = i;
        let mut in_quotes = false;
        while i < bytes.len() {
            let b = bytes[i];
            if b == b'"' {
                in_quotes = !in_quotes;
                i += 1;
            } else if !in_quotes && b.is_ascii_whitespace() {
                break;
            } else {
                i += 1;
            }
        }
        args.push(&s[start..i]);
    }
    args
}

fn is_condebug_arg(arg: &str) -> bool {
    arg.eq_ignore_ascii_case("-condebug") || arg.eq_ignore_ascii_case("\"-condebug\"")
}

fn contains_condebug_flag(launch_options: &str) -> bool {
    split_launch_args_preserving_quotes(launch_options)
        .into_iter()
        .any(is_condebug_arg)
}

enum DeadlockVdfAction {
    AlreadyPresent { line_idx: usize, cur_val: String },
    ReplaceLaunchOptions { line_idx: usize, cur_val: String },
    InsertBeforeClose {
        close_line_idx: usize,
        close_brace_byte_idx: usize,
    },
    NotFound,
}

fn inspect_deadlock_vdf(text: &str) -> DeadlockVdfAction {
    let mut stack: Vec<String> = Vec::new();
    let mut pending_key: Option<String> = None;
    let mut target_depth: Option<usize> = None;
    let mut found_launch_opts: Option<(usize, String)> = None;
    let mut line_state = VdfLineState::default();

    for (idx, raw_line) in text.split_inclusive('\n').enumerate() {
        let body = raw_line
            .strip_suffix("\r\n")
            .or_else(|| raw_line.strip_suffix('\n'))
            .unwrap_or(raw_line);
        let events = parse_vdf_line_events(body, &mut line_state);

        for ev in events {
            match ev {
                VdfEvent::Atom(tok) => {
                    if let Some(key) = pending_key.take() {
                        if let Some(depth) = target_depth {
                            if stack.len() == depth && key.eq_ignore_ascii_case("LaunchOptions") {
                                if contains_condebug_flag(&tok) {
                                    return DeadlockVdfAction::AlreadyPresent {
                                        line_idx: idx,
                                        cur_val: tok,
                                    };
                                }
                                found_launch_opts = Some((idx, tok));
                            }
                        }
                    } else {
                        pending_key = Some(tok);
                    }
                }
                VdfEvent::OpenBrace => {
                    let section = pending_key.take().unwrap_or_default();
                    stack.push(section);
                    if target_depth.is_none() && is_apps_deadlock_stack(&stack) {
                        target_depth = Some(stack.len());
                    }
                }
                VdfEvent::CloseBrace(close_brace_byte_idx) => {
                    pending_key = None;
                    stack.pop();
                    if let Some(depth) = target_depth {
                        if stack.len() < depth {
                            return match found_launch_opts {
                                Some((line_idx, cur_val)) => {
                                    DeadlockVdfAction::ReplaceLaunchOptions { line_idx, cur_val }
                                }
                                None => DeadlockVdfAction::InsertBeforeClose {
                                    close_line_idx: idx,
                                    close_brace_byte_idx,
                                },
                            };
                        }
                    }
                }
            }
        }
    }

    match found_launch_opts {
        Some((line_idx, cur_val)) => {
            DeadlockVdfAction::ReplaceLaunchOptions { line_idx, cur_val }
        }
        None => DeadlockVdfAction::NotFound,
    }
}

/// Проверяет, прописан ли уже `-condebug` в блоке `apps -> 1422450 -> LaunchOptions` файла `localconfig.vdf`.
#[cfg(test)]
pub fn has_deadlock_condebug_in_vdf(text: &str) -> bool {
    matches!(
        inspect_deadlock_vdf(text),
        DeadlockVdfAction::AlreadyPresent { .. }
    )
}

fn replace_quoted_launch_options_in_line(raw: &str, escaped_val: &str) -> Option<String> {
    let mut in_quotes = false;
    let mut escape = false;
    let mut prev_slash = false;
    let mut q_start = 0usize;
    let mut tok_decoded = String::new();
    let mut expect_key = true;
    let mut after_launch_options_key = false;

    for (idx, ch) in raw.char_indices() {
        if in_quotes {
            if escape {
                match ch {
                    'n' => tok_decoded.push('\n'),
                    'r' => tok_decoded.push('\r'),
                    't' => tok_decoded.push('\t'),
                    _ => tok_decoded.push(ch),
                }
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == '"' {
                in_quotes = false;
                let span_end = idx + ch.len_utf8();
                if expect_key {
                    expect_key = false;
                    after_launch_options_key = tok_decoded.eq_ignore_ascii_case("LaunchOptions");
                } else if after_launch_options_key {
                    let mut out = String::with_capacity(raw.len() + escaped_val.len());
                    out.push_str(&raw[..q_start]);
                    out.push('"');
                    out.push_str(escaped_val);
                    out.push('"');
                    out.push_str(&raw[span_end..]);
                    return Some(out);
                } else {
                    expect_key = true;
                    after_launch_options_key = false;
                }
                tok_decoded.clear();
            } else {
                tok_decoded.push(ch);
            }
        } else {
            if ch == '/' && prev_slash {
                break;
            }
            prev_slash = ch == '/';
            if ch == '"' {
                in_quotes = true;
                q_start = idx;
                tok_decoded.clear();
            } else if ch == '{' || ch == '}' {
                expect_key = true;
                after_launch_options_key = false;
            }
        }
    }
    None
}

fn rewrite_launch_options_line(lines: &mut [String], line_idx: usize, new_val: &str) -> bool {
    let Some(raw) = lines.get(line_idx).cloned() else {
        return false;
    };
    let (body, eol) = if let Some(b) = raw.strip_suffix("\r\n") {
        (b, "\r\n")
    } else if let Some(b) = raw.strip_suffix('\n') {
        (b, "\n")
    } else {
        (raw.as_str(), "")
    };
    let escaped = escape_vdf_value(new_val);
    if let Some(in_place) = replace_quoted_launch_options_in_line(&raw, &escaped) {
        lines[line_idx] = in_place;
        return true;
    }
    let indent_len = body.len() - body.trim_start_matches(char::is_whitespace).len();
    let indent = &body[..indent_len];
    lines[line_idx] = format!("{indent}\"LaunchOptions\"\t\t\"{escaped}\"{eol}");
    true
}

/// Добавляет `-condebug` в `LaunchOptions` для Deadlock (`1422450`) внутри секции `apps` в `localconfig.vdf`.
/// Возвращает `None`, если секция не найдена или `-condebug` уже прописан.
pub fn ensure_deadlock_condebug_in_vdf(text: &str) -> Option<String> {
    let action = inspect_deadlock_vdf(text);
    let default_eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = text.split_inclusive('\n').map(str::to_owned).collect();

    match action {
        DeadlockVdfAction::AlreadyPresent { .. } | DeadlockVdfAction::NotFound => None,
        DeadlockVdfAction::ReplaceLaunchOptions { line_idx, cur_val } => {
            let new_val = if cur_val.trim().is_empty() {
                "-condebug".to_owned()
            } else {
                format!("{} -condebug", cur_val.trim_end())
            };
            rewrite_launch_options_line(&mut lines, line_idx, &new_val).then(|| lines.concat())
        }
        DeadlockVdfAction::InsertBeforeClose {
            close_line_idx,
            close_brace_byte_idx,
        } => {
            let close_raw = lines.get(close_line_idx)?;
            let close_body = close_raw
                .strip_suffix("\r\n")
                .or_else(|| close_raw.strip_suffix('\n'))
                .unwrap_or(close_raw);
            let close_indent_len =
                close_body.len() - close_body.trim_start_matches(char::is_whitespace).len();
            let close_indent = &close_body[..close_indent_len];

            // Если закрывающая скобка стоит в однострочном блоке (например `"1422450" { }`),
            // вставляем пару `"LaunchOptions"` прямо перед `}`, сохраняя валидный VDF.
            if close_brace_byte_idx > close_indent_len && close_brace_byte_idx <= close_raw.len() {
                let prefix = &close_raw[..close_brace_byte_idx];
                let suffix = &close_raw[close_brace_byte_idx..];
                let sep = if prefix.ends_with(char::is_whitespace) { "" } else { " " };
                lines[close_line_idx] = format!("{prefix}{sep}\"LaunchOptions\" \"-condebug\" {suffix}");
                return Some(lines.concat());
            }

            let inserted = format!("{close_indent}\t\"LaunchOptions\"\t\t\"-condebug\"{default_eol}");
            lines.insert(close_line_idx, inserted);
            Some(lines.concat())
        }
    }
}

/// Убирает только флаг `-condebug` из `LaunchOptions` для Deadlock (`1422450`),
/// сохраняя остальные аргументы запуска игрока и форматирование `localconfig.vdf`.
pub fn remove_deadlock_condebug_in_vdf(text: &str) -> Option<String> {
    let DeadlockVdfAction::AlreadyPresent { line_idx, cur_val } = inspect_deadlock_vdf(text)
    else {
        return None;
    };
    let mut lines: Vec<String> = text.split_inclusive('\n').map(str::to_owned).collect();
    let kept: Vec<&str> = split_launch_args_preserving_quotes(&cur_val)
        .into_iter()
        .filter(|arg| !is_condebug_arg(arg))
        .collect();
    let new_val = kept.join(" ");
    rewrite_launch_options_line(&mut lines, line_idx, &new_val).then(|| lines.concat())
}

fn resolve_userdata_dir(steam_dir: &Path) -> Result<PathBuf, String> {
    let resolved_root;
    let root = if !steam_dir.as_os_str().is_empty() && steam_dir.exists() {
        steam_dir
    } else {
        resolved_root = find_steam_path().ok_or_else(|| "Папка Steam не найдена".to_owned())?;
        resolved_root.as_path()
    };

    let userdata = root.join("userdata");
    if !userdata.is_dir() {
        return Err(format!(
            "Папка профилей Steam не найдена: {}",
            userdata.display()
        ));
    }
    Ok(userdata)
}

fn transform_localconfigs_condebug<F>(
    userdata: &Path,
    create_backup: bool,
    transform: F,
) -> Result<usize, String>
where
    F: Fn(&str) -> Option<String>,
{
    let entries = std::fs::read_dir(userdata)
        .map_err(|e| format!("Не удалось прочитать {}: {e}", userdata.display()))?;
    let mut patched = 0usize;

    for entry in entries.flatten() {
        let vdf = entry.path().join("config").join("localconfig.vdf");
        if !vdf.is_file() {
            continue;
        }
        let safe_vdf = crate::fs_safe::ensure_safe_path_within(&vdf, userdata)?;
        let mut raw_bytes = crate::fs_safe::read_bytes_with_retry(&safe_vdf)
            .map_err(|e| format!("Не удалось прочитать {}: {e}", safe_vdf.display()))?;
        let updated_opt = {
            let text = String::from_utf8_lossy(&raw_bytes);
            transform(&text)
        };
        let Some(mut updated) = updated_opt else {
            raw_bytes.zeroize();
            continue;
        };

        if create_backup {
            let bak = crate::fs_safe::ensure_safe_path_within(
                &safe_vdf.with_file_name("localconfig.vdf.shaurmeaw.bak"),
                userdata,
            )?;
            if !bak.exists() {
                let bak_res = crate::fs_safe::atomic_write_with_retry(&bak, &raw_bytes);
                if let Err(e) = bak_res {
                    raw_bytes.zeroize();
                    updated.zeroize();
                    return Err(format!("Не удалось создать бэкап {}: {e}", bak.display()));
                }
            }
        }
        raw_bytes.zeroize();
        let write_res = crate::fs_safe::atomic_write_with_retry(&safe_vdf, updated.as_bytes());
        updated.zeroize();
        write_res.map_err(|e| format!("Не удалось записать {}: {e}", safe_vdf.display()))?;
        patched += 1;
    }

    Ok(patched)
}

/// Прописывает `-condebug` в `userdata\*\config\localconfig.vdf` для всех профилей, где есть Deadlock (`1422450`).
/// Перед изменением создаёт однократную резервную копию `localconfig.vdf.shaurmeaw.bak`.
pub fn patch_localconfigs_with_condebug(steam_dir: &Path) -> Result<usize, String> {
    let userdata = resolve_userdata_dir(steam_dir)?;
    transform_localconfigs_condebug(&userdata, true, ensure_deadlock_condebug_in_vdf)
}

/// Проверяет, прописан ли флаг `-condebug` для Deadlock хотя бы в одном `localconfig.vdf`.
pub fn has_any_localconfig_condebug(steam_dir: &Path) -> bool {
    let Ok(userdata) = resolve_userdata_dir(steam_dir) else {
        return false;
    };
    let Ok(entries) = std::fs::read_dir(&userdata) else {
        return false;
    };
    for entry in entries.flatten() {
        let vdf = entry.path().join("config").join("localconfig.vdf");
        if !vdf.is_file() {
            continue;
        }
        let Ok(safe_vdf) = crate::fs_safe::ensure_safe_path_within(&vdf, &userdata) else {
            continue;
        };
        let Ok(mut raw_bytes) = crate::fs_safe::read_bytes_with_retry(&safe_vdf) else {
            continue;
        };
        let found = {
            let text = String::from_utf8_lossy(&raw_bytes);
            matches!(inspect_deadlock_vdf(&text), DeadlockVdfAction::AlreadyPresent { .. })
        };
        raw_bytes.zeroize();
        if found {
            return true;
        }
    }
    false
}

/// Убирает флаг `-condebug` из `userdata\*\config\localconfig.vdf` для всех профилей, где он прописан.
/// Если папка Steam или `userdata` не найдена — возвращает `Ok(0)`.
pub fn unpatch_localconfigs_condebug(steam_dir: &Path) -> Result<usize, String> {
    let Ok(userdata) = resolve_userdata_dir(steam_dir) else {
        return Ok(0);
    };
    transform_localconfigs_condebug(&userdata, false, remove_deadlock_condebug_in_vdf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn test_parse_library_folders_modern_and_legacy_vdf() {
        let vdf = r#"
"libraryfolders"
{
    "0"
    {
        "path"		"C:\\Program Files (x86)\\Steam"
        "label"		""
        "contentid"		"123456"
    }
    "1"		"D:\\SteamLibrary"
    "2"		"e:/Games/SteamLibrary/"
    "3"		"C:\\Program Files (x86)\\Steam\\"
    "TimeNextStatsReport"		"1700000000"
}
"#;
        let base = PathBuf::from(r"C:\Program Files (x86)\Steam");
        let libs = parse_library_folders_vdf(vdf, &base);
        assert_eq!(libs.len(), 3);
        assert_eq!(libs[0], PathBuf::from(r"C:\Program Files (x86)\Steam"));
        assert_eq!(libs[1], PathBuf::from(r"D:\SteamLibrary"));
        assert_eq!(libs[2], PathBuf::from(r"e:\Games\SteamLibrary\"));
    }

    #[test]
    fn test_infer_steam_from_game() {
        let root = std::env::temp_dir().join(format!(
            "shaurmeaw_steam_infer_test_{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let game = root.join("steamapps").join("common").join("Deadlock");
        std::fs::create_dir_all(game.join("game").join("citadel")).unwrap();
        std::fs::write(root.join("steam.exe"), b"").unwrap();

        assert_eq!(infer_steam_from_game(&game), Some(root.clone()));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn test_parse_loginusers_persona_active_user_and_fallbacks() {
        let vdf = r#"
"users"
{
	"76561197960365728"
	{
		"AccountName"		"test_account_1"
		"PersonaName"		"TestPlayer"
		"AutoLogin"		"1"
		"timestamp"		"1700000100"
	}
	"76561197960465728"
	{
		"AccountName"		"test_account_2"
		"PersonaName"		"SecondPlayer"
		"MostRecent"		"1"
		"AutoLogin"		"0"
		"timestamp"		"1700000200"
	}
	"76561198000000001"
	{
		"AccountName"		"third"
		"PersonaName"		"ThirdPlayer"
		"timestamp"		"1700000000"
	}
}
"#;
        // 1. Приоритет активного ActiveUser из реестра (76561197960265728 + 100000 = 76561197960365728)
        assert_eq!(
            parse_loginusers_persona(vdf, Some(100_000)).as_deref(),
            Some("TestPlayer")
        );
        // 2. Fallback без ActiveUser -> MostRecent = "1"
        assert_eq!(
            parse_loginusers_persona(vdf, None).as_deref(),
            Some("SecondPlayer")
        );

        // 3. Fallback без MostRecent -> AutoLogin = "1", иначе максимальный timestamp
        let vdf_no_recent = r#"
"users"
{
	"76561197960365728"
	{
		"PersonaName"		"TestPlayer"
		"AutoLogin"		"1"
		"timestamp"		"100"
	}
	"76561198000000001"
	{
		"PersonaName"		"Second"
		"AutoLogin"		"0"
		"timestamp"		"999"
	}
}
"#;
        assert_eq!(
            parse_loginusers_persona(vdf_no_recent, None).as_deref(),
            Some("TestPlayer")
        );

        let vdf_ts_only = r#"
"users"
{
	"76561197960365728"
	{
		"PersonaName"		"Older"
		"timestamp"		"100"
	}
	"76561198000000001"
	{
		"PersonaName"		"Newer"
		"timestamp"		"999"
	}
}
"#;
        assert_eq!(
            parse_loginusers_persona(vdf_ts_only, None).as_deref(),
            Some("Newer")
        );
    }

    #[test]
    fn test_parse_localconfig_persona() {
        let local = r#"
"UserLocalConfigStore"
{
	"friends"
	{
		"PersonaName"		"TestPlayer"
	}
}
"#;
        assert_eq!(parse_localconfig_persona(local).as_deref(), Some("TestPlayer"));
    }

    #[test]
    fn test_ensure_deadlock_condebug_patches_apps_launch_options_and_keeps_hex_blobs() {
        let hex_line =
            "\t\t\"1422450\"\t\t\"3200000004000000f746935bdeadbeef1422450\"";
        let vdf = format!(
            "\"UserLocalConfigStore\"\r\n\
{{\r\n\
\t\"AppInfo\"\r\n\
\t{{\r\n\
{hex_line}\r\n\
\t}}\r\n\
\t\"Software\"\r\n\
\t{{\r\n\
\t\t\"Valve\"\r\n\
\t\t{{\r\n\
\t\t\t\"Steam\"\r\n\
\t\t\t{{\r\n\
\t\t\t\t\"apps\"\r\n\
\t\t\t\t{{\r\n\
\t\t\t\t\t\"1422450\"\r\n\
\t\t\t\t\t{{\r\n\
\t\t\t\t\t\t\"LastPlayed\"\t\t\"1700000100\"\r\n\
\t\t\t\t\t\t\"LaunchOptions\"\t\t\"+exec autoexec.cfg -high \"\r\n\
\t\t\t\t\t}}\r\n\
\t\t\t\t}}\r\n\
\t\t\t}}\r\n\
\t\t}}\r\n\
\t}}\r\n\
\t\"WebStorage\"\r\n\
\t{{\r\n\
\t\t\"apps\"\r\n\
\t\t{{\r\n\
\t\t\t\"1422450\"\r\n\
\t\t\t{{\r\n\
\t\t\t\t\"DefaultLaunchOption\"\t\t\"0\"\r\n\
\t\t\t}}\r\n\
\t\t}}\r\n\
\t}}\r\n\
}}\r\n"
        );

        assert!(!has_deadlock_condebug_in_vdf(&vdf));
        let patched = ensure_deadlock_condebug_in_vdf(&vdf)
            .expect("должен добавить -condebug в существующую строку LaunchOptions");

        assert!(has_deadlock_condebug_in_vdf(&patched));
        assert!(patched.contains("\"LaunchOptions\"\t\t\"+exec autoexec.cfg -high -condebug\"\r\n"));
        assert!(patched.contains(hex_line));
        assert!(!patched.contains("\"DefaultLaunchOption\"\t\t\"0\"\r\n\t\t\t\"LaunchOptions\""));
        assert!(ensure_deadlock_condebug_in_vdf(&patched).is_none());
    }

    #[test]
    fn test_ensure_deadlock_condebug_inserts_launch_options_when_missing() {
        let vdf = "\"UserLocalConfigStore\"\n\
{\n\
\t\"Software\"\n\
\t{\n\
\t\t\"Valve\"\n\
\t\t{\n\
\t\t\t\"Steam\"\n\
\t\t\t{\n\
\t\t\t\t\"apps\"\n\
\t\t\t\t{\n\
\t\t\t\t\t\"1422450\"\n\
\t\t\t\t\t{\n\
\t\t\t\t\t\t\"LastPlayed\"\t\t\"1700000100\"\n\
\t\t\t\t\t\t\"cloud\"\n\
\t\t\t\t\t\t{\n\
\t\t\t\t\t\t\t\"last_sync_state\"\t\t\"synchronized\"\n\
\t\t\t\t\t\t}\n\
\t\t\t\t\t}\n\
\t\t\t\t}\n\
\t\t\t}\n\
\t\t}\n\
\t}\n\
}\n";

        assert!(!has_deadlock_condebug_in_vdf(vdf));
        let patched = ensure_deadlock_condebug_in_vdf(vdf)
            .expect("должен вставить новую строку LaunchOptions перед закрывающей скобкой 1422450");
        assert!(has_deadlock_condebug_in_vdf(&patched));
        assert!(patched.contains("\t\t\t\t\t\t\"LaunchOptions\"\t\t\"-condebug\"\n\t\t\t\t\t}\n"));
        assert!(ensure_deadlock_condebug_in_vdf(&patched).is_none());
    }

    #[test]
    fn test_remove_deadlock_condebug_preserves_other_launch_options() {
        let vdf_multi = "\"UserLocalConfigStore\"\r\n\
{\r\n\
\t\"Software\"\r\n\
\t{\r\n\
\t\t\"Valve\"\r\n\
\t\t{\r\n\
\t\t\t\"Steam\"\r\n\
\t\t\t{\r\n\
\t\t\t\t\"apps\"\r\n\
\t\t\t\t{\r\n\
\t\t\t\t\t\"1422450\"\r\n\
\t\t\t\t\t{\r\n\
\t\t\t\t\t\t\"LaunchOptions\"\t\t\"+exec autoexec.cfg -condebug -high\"\r\n\
\t\t\t\t\t}\r\n\
\t\t\t\t}\r\n\
\t\t\t}\r\n\
\t\t}\r\n\
\t}\r\n\
}\r\n";

        let cleaned = remove_deadlock_condebug_in_vdf(vdf_multi)
            .expect("должен убрать только -condebug, оставив остальные флаги");
        assert!(!has_deadlock_condebug_in_vdf(&cleaned));
        assert!(cleaned.contains("\"LaunchOptions\"\t\t\"+exec autoexec.cfg -high\"\r\n"));
        assert!(remove_deadlock_condebug_in_vdf(&cleaned).is_none());

        let vdf_only = vdf_multi.replace("+exec autoexec.cfg -condebug -high", "-condebug");
        let root = std::env::temp_dir().join(format!(
            "shaurmeaw_unpatch_vdf_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let cfg_dir = root.join("userdata").join("12345").join("config");
        std::fs::create_dir_all(&cfg_dir).unwrap();
        let vdf_path = cfg_dir.join("localconfig.vdf");
        std::fs::write(&vdf_path, vdf_only.as_bytes()).unwrap();

        assert!(has_any_localconfig_condebug(&root));
        assert_eq!(unpatch_localconfigs_condebug(&root).unwrap(), 1);
        assert!(!has_any_localconfig_condebug(&root));
        let after = std::fs::read_to_string(&vdf_path).unwrap();
        assert!(after.contains("\"LaunchOptions\"\t\t\"\"\r\n"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn test_vdf_multiline_quotes_singleline_block_and_preserve_quoted_spaces() {
        let vdf_multiline = "\"UserLocalConfigStore\"\n\
{\n\
\t\"Notes\"\t\t\"line1 {\n\t} line2\"\n\
\t\"Software\"\n\
\t{\n\
\t\t\"Valve\"\n\
\t\t{\n\
\t\t\t\"Steam\"\n\
\t\t\t{\n\
\t\t\t\t\"apps\"\n\
\t\t\t\t{\n\
\t\t\t\t\t\"1422450\"\n\
\t\t\t\t\t{\n\
\t\t\t\t\t\t\"LaunchOptions\"\t\t\"+exec \\\"my  cfg.cfg\\\" -condebug -high\"\n\
\t\t\t\t\t}\n\
\t\t\t\t}\n\
\t\t\t}\n\
\t\t}\n\
\t}\n\
}\n";

        assert!(
            has_deadlock_condebug_in_vdf(vdf_multiline),
            "многострочные кавычки со скобками выше по файлу не должны сбивать стек VDF"
        );
        let cleaned = remove_deadlock_condebug_in_vdf(vdf_multiline)
            .expect("должен убрать только -condebug");
        assert!(
            cleaned.contains("+exec \\\"my  cfg.cfg\\\" -high"),
            "двойной пробел внутри кавыченного аргумента должен сохраняться: {cleaned}"
        );

        let vdf_one_line = "\"UserLocalConfigStore\"\n{\n\t\"Software\"\n\t{\n\t\t\"Valve\"\n\t\t{\n\t\t\t\"Steam\"\n\t\t\t{\n\t\t\t\t\"apps\"\n\t\t\t\t{\n\t\t\t\t\t\"1422450\" { \"LaunchOptions\" \"-novid\" }\n\t\t\t\t}\n\t\t\t}\n\t\t}\n\t}\n}\n";
        let patched_one_line = ensure_deadlock_condebug_in_vdf(vdf_one_line)
            .expect("однострочный блок 1422450 должен патчиться -condebug");
        assert!(has_deadlock_condebug_in_vdf(&patched_one_line));
    }
}
