//! Алгоритм умного 3-way/2-way слияния пресетов `gameinfo.gi` с ванильным файлом Valve.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use crate::settings::GameInfoConfig;

use super::kv_parser::*;
use super::{is_clean_vanilla_preset, LEGACY_AUTHOR_HEADER, SMART_MARKER_PREFIX};

const SCENE_START: &str = "// [ShaurMeaw SceneSystem - Start]";
const SCENE_END: &str = "// [ShaurMeaw SceneSystem - End]";
pub(super) const CONVARS_START: &str = "// [ShaurMeaw ConVars - Start]";
const CONVARS_END: &str = "// [ShaurMeaw ConVars - End]";
pub(super) const LEGACY_CONVARS_START: &str = "// ================ CORE QUALITY ================";

const DMM_START: &str = "// Deadlock Mod Manager - Start";
const DMM_END: &str = "// Deadlock Mod Manager - End";

/// Ключи `SceneSystem`, отвечающие за отключение теней/тумана/tonemapping даже при 2-way merge.
const SCENE_SYSTEM_GRAPHICS_KEYS: [&str; 13] = [
    "FogCachedShadowAtlasWidth",
    "FogCachedShadowAtlasHeight",
    "FogCachedShadowTileSize",
    "CSMCascadeResolution",
    "SunLightManagerCount",
    "SunLightManagerCountTools",
    "DefaultShadowTextureWidth",
    "DefaultShadowTextureHeight",
    "DynamicShadowResolution",
    "NonTexturedGradientFog",
    "CubemapFog",
    "VolumetricFog",
    "Tonemapping",
];

/// Служебные поля верхнего уровня `GameInfo`, которые никогда не перетираются из пресета.
const PROTECTED_GAMEINFO_KEYS: [&str; 6] = [
    "PGIVersion",
    "DisallowGameInfoConditionals",
    "game",
    "title",
    "type",
    "GameData",
];


// ============================================================ Smart Merge (KeyValues / VDF)

/// Умное слияние: берёт за основу свежий официальный `new_vanilla` и переносит
/// кастомные отличия из `preset_text` (SearchPaths, SceneSystem, ConVars, параметры GameInfo).
pub fn smart_merge(
    new_vanilla: &str,
    preset_text: &str,
    old_vanilla: Option<&str>,
    cfg: &GameInfoConfig,
    preset_name: &str,
    build_id: Option<&str>,
) -> Result<String, String> {
    let clean_vanilla = strip_header_lines(&normalize_nl(new_vanilla));
    let clean_preset = strip_header_lines(&normalize_nl(preset_text));
    let clean_old = old_vanilla.map(|s| strip_header_lines(&normalize_nl(s)));

    // Чистый официальный режим Valve: отдаём чистый официальный файл без шапок SmartMerge и модов
    if is_clean_vanilla_preset(preset_name, &clean_preset) || clean_preset.trim().is_empty() {
        let mut out = clean_vanilla.trim_start_matches('\n').to_owned();
        if !out.ends_with('\n') {
            out.push('\n');
        }
        return Ok(out.replace('\n', "\r\n"));
    }

    let build_label = build_id.unwrap_or("unknown");
    let header = format!("{SMART_MARKER_PREFIX} preset=\"{preset_name}\" build={build_label}\n");

    let mut result = clean_vanilla;

    // 1. PGIVersion (только если пользователь явно попросил комментировать)
    if cfg.comment_pgi_version {
        result = comment_out_gameinfo_pgi(&result);
    }

    // 2. Верхний уровень GameInfo (например, tonemapping 0)
    result = merge_gameinfo_top_level(&result, &clean_preset, clean_old.as_deref());

    // 3. Слой SearchPaths (переносим добавленные пути модов из пресета)
    result = merge_search_paths(&result, &clean_preset)?;

    // 4. Слой SceneSystem (3-way или 2-way перенос обнулённых/изменённых параметров)
    result = merge_scene_system(&result, &clean_preset, clean_old.as_deref())?;

    // 4.1. Дополнительные FPS-секции движка (RenderSystem, WorldRenderer, AnimationSystem, Particles)
    for (section_name, start_marker, end_marker) in [
        (
            "RenderSystem",
            "// [ShaurMeaw RenderSystem - Start]",
            "// [ShaurMeaw RenderSystem - End]",
        ),
        (
            "WorldRenderer",
            "// [ShaurMeaw WorldRenderer - Start]",
            "// [ShaurMeaw WorldRenderer - End]",
        ),
        (
            "AnimationSystem",
            "// [ShaurMeaw AnimationSystem - Start]",
            "// [ShaurMeaw AnimationSystem - End]",
        ),
        (
            "Particles",
            "// [ShaurMeaw Particles - Start]",
            "// [ShaurMeaw Particles - End]",
        ),
    ] {
        result = merge_optional_kv_section(
            &result,
            &clean_preset,
            clean_old.as_deref(),
            section_name,
            start_marker,
            end_marker,
        );
    }

    // 5. Слой ConVars (перенос добавленных/изменённых ConVars с сохранением новых Valve-полей)
    result = merge_convars(&result, &clean_preset, clean_old.as_deref(), cfg)?;

    let mut final_text = format!(
        "{header}{LEGACY_AUTHOR_HEADER}\n\n{}",
        result.trim_start_matches('\n')
    );
    if !final_text.ends_with('\n') {
        final_text.push('\n');
    }
    Ok(final_text.replace('\n', "\r\n"))
}

fn normalize_nl(s: &str) -> String {
    s.trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .replace('\r', "\n")
}

fn strip_header_lines(text: &str) -> String {
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.peek() {
        let t = line.trim();
        if t.is_empty()
            || t.starts_with(SMART_MARKER_PREFIX)
            || t.starts_with("// [ShaurMeaw GameInfo Patcher]")
            || t.eq_ignore_ascii_case(LEGACY_AUTHOR_HEADER)
        {
            lines.next();
        } else {
            break;
        }
    }
    lines.collect::<Vec<_>>().join("\n") + if text.ends_with('\n') { "\n" } else { "" }
}

fn comment_out_gameinfo_pgi(text: &str) -> String {
    let Some((gi_s, gi_e)) = find_section_body(text, "GameInfo") else {
        return text.to_owned();
    };
    let body = map_top_level_lines(&text[gi_s..gi_e], |line| {
        let trimmed = line.trim_start();
        if trimmed.starts_with("//") {
            return line.to_owned();
        }
        if starts_with_key_token(trimmed, "PGIVersion")
            || starts_with_key_token(trimmed, "DisallowGameInfoConditionals")
        {
            let indent_len = line.len() - trimmed.len();
            format!("{}//{}", &line[..indent_len], trimmed)
        } else {
            line.to_owned()
        }
    });
    format!("{}{}{}", &text[..gi_s], body, &text[gi_e..])
}

fn merge_gameinfo_top_level(vanilla: &str, preset: &str, old_vanilla: Option<&str>) -> String {
    let Some((v_s, v_e)) = find_section_body(vanilla, "GameInfo") else {
        return vanilla.to_owned();
    };
    let Some((p_s, p_e)) = find_section_body(preset, "GameInfo") else {
        return vanilla.to_owned();
    };

    let p_kvs = extract_top_level_kvs(&preset[p_s..p_e]);
    let v_kvs = extract_top_level_kvs_map(&vanilla[v_s..v_e]);
    let o_kvs = old_vanilla
        .and_then(|o| find_section_body(o, "GameInfo").map(|(s, e)| extract_top_level_kvs_map(&o[s..e])));

    let mut overrides: HashMap<String, (String, String)> = HashMap::new();
    for (key, val, _) in p_kvs {
        if PROTECTED_GAMEINFO_KEYS
            .iter()
            .any(|p| p.eq_ignore_ascii_case(&key))
        {
            continue;
        }
        let kl = key.to_ascii_lowercase();
        let should_apply = match &o_kvs {
            Some(old) => old.get(&kl).map(String::as_str) != Some(val.as_str()),
            None => {
                v_kvs.get(&kl).map(String::as_str) != Some(val.as_str())
                    && (val == "0" || val.eq_ignore_ascii_case("false"))
            }
        };
        if should_apply {
            overrides.insert(kl, (key, val));
        }
    }

    if overrides.is_empty() {
        return vanilla.to_owned();
    }

    let new_body = map_top_level_lines(&vanilla[v_s..v_e], |line| {
        if let Some((k, _)) = parse_kv_pair(line) {
            if let Some((_, new_val)) = overrides.get(&k.to_ascii_lowercase()) {
                if let Some(replaced) = replace_kv_line(line, &k, new_val) {
                    return replaced;
                }
            }
        }
        line.to_owned()
    });

    format!("{}{}{}", &vanilla[..v_s], new_body, &vanilla[v_e..])
}

fn merge_search_paths(vanilla: &str, preset: &str) -> Result<String, String> {
    let Some((p_gi_s, p_gi_e)) = find_section_body(preset, "GameInfo") else {
        return Ok(vanilla.to_owned());
    };
    let Some((p_fs_s, p_fs_e)) = find_section_body(&preset[p_gi_s..p_gi_e], "FileSystem") else {
        return Ok(vanilla.to_owned());
    };
    let Some((p_sp_s, p_sp_e)) =
        find_section_body(&preset[p_gi_s + p_fs_s..p_gi_s + p_fs_e], "SearchPaths")
    else {
        return Ok(vanilla.to_owned());
    };
    let preset_sp = &preset[p_gi_s + p_fs_s + p_sp_s..p_gi_s + p_fs_s + p_sp_e];
    let preset_paths = extract_top_level_kvs(preset_sp);
    if preset_paths.is_empty() {
        return Ok(vanilla.to_owned());
    }

    let (v_gi_s, v_gi_e) = find_section_body(vanilla, "GameInfo")
        .ok_or_else(|| "В официальном gameinfo.gi не найдена секция GameInfo".to_owned())?;
    let v_gi_body = &vanilla[v_gi_s..v_gi_e];

    let (v_fs_s, v_fs_e) = find_section_body(v_gi_body, "FileSystem")
        .ok_or_else(|| "В официальном gameinfo.gi не найдена секция FileSystem".to_owned())?;
    let fs_abs_s = v_gi_s + v_fs_s;
    let fs_abs_e = v_gi_s + v_fs_e;
    let v_fs_body = &vanilla[fs_abs_s..fs_abs_e];

    let (v_sp_s, v_sp_e) = find_section_body(v_fs_body, "SearchPaths")
        .ok_or_else(|| "В FileSystem не найдена секция SearchPaths".to_owned())?;
    let v_sp_body = &v_fs_body[v_sp_s..v_sp_e];

    let existing_set: HashSet<(String, String)> = extract_top_level_kvs(v_sp_body)
        .into_iter()
        .map(|(k, v, _)| (k.to_ascii_lowercase(), v.to_ascii_lowercase()))
        .collect();

    let format_tok = |tok: &str| -> String {
        let needs_quotes = tok.is_empty()
            || tok
                .chars()
                .any(|c| c.is_whitespace() || matches!(c, '"' | '{' | '}' | ';'))
            || tok.contains("//");
        if !needs_quotes {
            return tok.to_owned();
        }
        let escaped = tok.replace('"', "\\\"");
        format!("\"{escaped}\"")
    };

    let indent = detect_line_indent(v_sp_body, "Mod").unwrap_or("            ");
    let mut to_insert = String::new();
    for (k, v, _) in preset_paths {
        let pair = (k.to_ascii_lowercase(), v.to_ascii_lowercase());
        if !existing_set.contains(&pair) {
            let k_fmt = format_tok(&k);
            let v_fmt = format_tok(&v);
            let _ = writeln!(to_insert, "{indent}{k_fmt:<20}{v_fmt}");
        }
    }

    if to_insert.is_empty() {
        return Ok(vanilla.to_owned());
    }

    let new_sp_body = if let Some(mod_pos) = find_top_level_key_line_start(v_sp_body, "Mod") {
        format!("{}{}{}", &v_sp_body[..mod_pos], to_insert, &v_sp_body[mod_pos..])
    } else if let Some(nl) = v_sp_body.find('\n') {
        format!("{}\n{}{}", &v_sp_body[..nl], to_insert, &v_sp_body[nl + 1..])
    } else {
        format!("\n{to_insert}{v_sp_body}")
    };

    let mut new_fs_body = format!("{}{}{}", &v_fs_body[..v_sp_s], new_sp_body, &v_fs_body[v_sp_e..]);

    if !new_fs_body.contains(DMM_START) {
        if let Some(sp_key_pos) = find_top_level_key_line_start(&new_fs_body, "SearchPaths") {
            if let Some((_, sp_end)) = find_section_body(&new_fs_body, "SearchPaths") {
                let after_brace = new_fs_body[sp_end..]
                    .find('\n')
                    .map(|off| sp_end + off + 1)
                    .unwrap_or(new_fs_body.len());
                new_fs_body = format!(
                    "{}{DMM_START}\n{}{DMM_END}\n{}",
                    &new_fs_body[..sp_key_pos],
                    &new_fs_body[sp_key_pos..after_brace],
                    &new_fs_body[after_brace..]
                );
            }
        }
    }

    Ok(format!(
        "{}{}{}",
        &vanilla[..fs_abs_s],
        new_fs_body,
        &vanilla[fs_abs_e..]
    ))
}

fn merge_scene_system(
    vanilla: &str,
    preset: &str,
    old_vanilla: Option<&str>,
) -> Result<String, String> {
    let Some((p_gi_s, p_gi_e)) = find_section_body(preset, "GameInfo") else {
        return Ok(vanilla.to_owned());
    };
    let Some((p_ss_s, p_ss_e)) = find_section_body(&preset[p_gi_s..p_gi_e], "SceneSystem") else {
        return Ok(vanilla.to_owned());
    };
    let p_kvs = extract_top_level_kvs(&preset[p_gi_s + p_ss_s..p_gi_s + p_ss_e]);
    if p_kvs.is_empty() {
        return Ok(vanilla.to_owned());
    }

    let (v_gi_s, v_gi_e) = find_section_body(vanilla, "GameInfo")
        .ok_or_else(|| "В официальном gameinfo.gi не найдена секция GameInfo".to_owned())?;
    let Some((v_ss_s, v_ss_e)) = find_section_body(&vanilla[v_gi_s..v_gi_e], "SceneSystem") else {
        return Ok(vanilla.to_owned());
    };
    let ss_abs_s = v_gi_s + v_ss_s;
    let ss_abs_e = v_gi_s + v_ss_e;

    let mut ss_body = remove_marker_block(&vanilla[ss_abs_s..ss_abs_e], SCENE_START, SCENE_END);
    let v_kvs = extract_top_level_kvs_map(&ss_body);
    let o_kvs = old_vanilla.and_then(|o| {
        let (gs, ge) = find_section_body(o, "GameInfo")?;
        let (ss, se) = find_section_body(&o[gs..ge], "SceneSystem")?;
        Some(extract_top_level_kvs_map(&o[gs + ss..gs + se]))
    });

    // Собираем отличия, которые нужно применить к ванили
    let mut desired: Vec<(String, String, String)> = Vec::new();
    let mut desired_map: HashMap<String, String> = HashMap::new();
    for (k, val, raw_line) in p_kvs {
        let kl = k.to_ascii_lowercase();
        let take = match &o_kvs {
            Some(old) => old.get(&kl).map(String::as_str) != Some(val.as_str()),
            None => {
                let in_gfx_list = SCENE_SYSTEM_GRAPHICS_KEYS
                    .iter()
                    .any(|g| g.eq_ignore_ascii_case(&k));
                let zero_or_false = val == "0" || val.eq_ignore_ascii_case("false");
                let differs_from_vanilla = v_kvs.get(&kl).map(String::as_str) != Some(val.as_str());
                differs_from_vanilla && (in_gfx_list || zero_or_false || !v_kvs.contains_key(&kl))
            }
        };
        if take {
            if !desired_map.contains_key(&kl) {
                desired.push((k.clone(), val.clone(), raw_line));
            }
            desired_map.insert(kl, val);
        }
    }

    if desired.is_empty() {
        return Ok(vanilla.to_owned());
    }

    let mut applied_in_place = HashSet::new();
    ss_body = map_top_level_lines(&ss_body, |line| {
        if let Some((k, _)) = parse_kv_pair(line) {
            let kl = k.to_ascii_lowercase();
            if let Some(new_val) = desired_map.get(&kl) {
                if let Some(replaced) = replace_kv_line(line, &k, new_val) {
                    applied_in_place.insert(kl);
                    return replaced;
                }
            }
        }
        line.to_owned()
    });

    let missing: Vec<(String, String, String)> = desired
        .into_iter()
        .filter(|(k, _, _)| !applied_in_place.contains(&k.to_ascii_lowercase()))
        .collect();

    if !missing.is_empty() {
        let indent = detect_any_kv_indent(&ss_body).unwrap_or("        ");
        let mut block = String::new();
        let _ = writeln!(block, "{indent}{SCENE_START}");
        for (_, _, raw) in missing {
            let _ = writeln!(block, "{indent}{}", raw.trim());
        }
        let _ = writeln!(block, "{indent}{SCENE_END}");

        let trimmed_end = ss_body.trim_end_matches([' ', '\t', '\n']);
        let trailing_ws = &ss_body[trimmed_end.len()..];
        let closing_indent = trailing_ws.rsplit('\n').next().unwrap_or("    ");
        ss_body = format!("{trimmed_end}\n\n{block}{closing_indent}");
    }

    Ok(format!(
        "{}{}{}",
        &vanilla[..ss_abs_s],
        ss_body,
        &vanilla[ss_abs_e..]
    ))
}

fn merge_optional_kv_section(
    vanilla: &str,
    preset: &str,
    old_vanilla: Option<&str>,
    section_name: &str,
    start_marker: &str,
    end_marker: &str,
) -> String {
    let Some((p_gi_s, p_gi_e)) = find_section_body(preset, "GameInfo") else {
        return vanilla.to_owned();
    };
    let Some((p_sec_s, p_sec_e)) = find_section_body(&preset[p_gi_s..p_gi_e], section_name) else {
        return vanilla.to_owned();
    };
    let p_kvs = extract_top_level_kvs(&preset[p_gi_s + p_sec_s..p_gi_s + p_sec_e]);
    if p_kvs.is_empty() {
        return vanilla.to_owned();
    }

    let Some((v_gi_s, v_gi_e)) = find_section_body(vanilla, "GameInfo") else {
        return vanilla.to_owned();
    };
    let Some((v_sec_s, v_sec_e)) = find_section_body(&vanilla[v_gi_s..v_gi_e], section_name)
    else {
        return vanilla.to_owned();
    };
    let sec_abs_s = v_gi_s + v_sec_s;
    let sec_abs_e = v_gi_s + v_sec_e;

    let mut sec_body = remove_marker_block(&vanilla[sec_abs_s..sec_abs_e], start_marker, end_marker);
    let v_kvs = extract_top_level_kvs_map(&sec_body);
    let o_kvs = old_vanilla.and_then(|o| {
        let (gs, ge) = find_section_body(o, "GameInfo")?;
        let (ss, se) = find_section_body(&o[gs..ge], section_name)?;
        Some(extract_top_level_kvs_map(&o[gs + ss..gs + se]))
    });

    let mut desired: Vec<(String, String, String)> = Vec::new();
    let mut desired_map: HashMap<String, String> = HashMap::new();
    for (k, val, raw_line) in p_kvs {
        let kl = k.to_ascii_lowercase();
        let take = match &o_kvs {
            Some(old) => old.get(&kl).map(String::as_str) != Some(val.as_str()),
            None => {
                let differs_from_vanilla = v_kvs.get(&kl).map(String::as_str) != Some(val.as_str());
                let is_zero_or_false = val == "0" || val.eq_ignore_ascii_case("false");
                differs_from_vanilla && (!v_kvs.contains_key(&kl) || is_zero_or_false)
            }
        };
        if take {
            if !desired_map.contains_key(&kl) {
                desired.push((k.clone(), val.clone(), raw_line));
            }
            desired_map.insert(kl, val);
        }
    }

    if desired.is_empty() {
        return vanilla.to_owned();
    }

    let mut applied_in_place = HashSet::new();
    sec_body = map_top_level_lines(&sec_body, |line| {
        if let Some((k, _)) = parse_kv_pair(line) {
            let kl = k.to_ascii_lowercase();
            if let Some(new_val) = desired_map.get(&kl) {
                if let Some(replaced) = replace_kv_line(line, &k, new_val) {
                    applied_in_place.insert(kl);
                    return replaced;
                }
            }
        }
        line.to_owned()
    });

    let missing: Vec<(String, String, String)> = desired
        .into_iter()
        .filter(|(k, _, _)| !applied_in_place.contains(&k.to_ascii_lowercase()))
        .collect();

    if !missing.is_empty() {
        let indent = detect_any_kv_indent(&sec_body).unwrap_or("        ");
        let mut block = String::new();
        let _ = writeln!(block, "{indent}{start_marker}");
        for (_, _, raw) in missing {
            let _ = writeln!(block, "{indent}{}", raw.trim());
        }
        let _ = writeln!(block, "{indent}{end_marker}");

        let trimmed_end = sec_body.trim_end_matches([' ', '\t', '\n']);
        let trailing_ws = &sec_body[trimmed_end.len()..];
        let closing_indent = trailing_ws.rsplit('\n').next().unwrap_or("    ");
        sec_body = format!("{trimmed_end}\n\n{block}{closing_indent}");
    }

    format!(
        "{}{}{}",
        &vanilla[..sec_abs_s],
        sec_body,
        &vanilla[sec_abs_e..]
    )
}

fn collect_extra_convar_overrides(cfg: &GameInfoConfig) -> Vec<(&'static str, String)> {
    let mut extra = Vec::new();

    if !cfg.use_quick_tweaks {
        if let Some(fov) = cfg.fov_preset.aspect_ratio() {
            extra.push(("r_aspectratio", fov.to_owned()));
        }
    }
    if cfg.hide_hp_names {
        extra.push(("citadel_unit_status_hide_names", "true".to_owned()));
    }
    if cfg.bright_outlines {
        extra.push(("cl_glow_brightness", "1.5".to_owned()));
    }
    if cfg.no_flash_lights {
        extra.push(("r_muzzleflashbrightness", "0".to_owned()));
        extra.push(("r_citadel_disable_particle_lights", "true".to_owned()));
    }
    if cfg.no_camera_shake {
        extra.push(("citadel_camera_wobble_disable", "true".to_owned()));
        extra.push(("citadel_melee_shake_amplitude", "0".to_owned()));
        extra.push(("citadel_melee_shake_duration", "0".to_owned()));
    }
    if cfg.cpu_threads_boost {
        extra.push(("r_threaded_particles", "1".to_owned()));
        extra.push(("cl_threaded_bone_setup", "1".to_owned()));
        extra.push(("anim_allow_asynchronous_animation", "1".to_owned()));
        extra.push(("host_thread_mode", "2".to_owned()));
        extra.push(("r_shader_execute_only_pre_compiled", "1".to_owned()));
    }

    extra
}

fn merge_convars(
    vanilla: &str,
    preset: &str,
    old_vanilla: Option<&str>,
    cfg: &GameInfoConfig,
) -> Result<String, String> {
    let extra_overrides = collect_extra_convar_overrides(cfg);
    let p_cv_body = find_section_body(preset, "GameInfo")
        .and_then(|(p_gi_s, p_gi_e)| {
            find_section_body(&preset[p_gi_s..p_gi_e], "ConVars")
                .map(|(p_cv_s, p_cv_e)| &preset[p_gi_s + p_cv_s..p_gi_s + p_cv_e])
        })
        .unwrap_or("");

    if p_cv_body.is_empty() && !cfg.use_quick_tweaks && extra_overrides.is_empty() {
        return Ok(vanilla.to_owned());
    }

    let (v_gi_s, v_gi_e) = find_section_body(vanilla, "GameInfo")
        .ok_or_else(|| "В официальном gameinfo.gi не найдена секция GameInfo".to_owned())?;
    let Some((v_cv_s, v_cv_e)) = find_section_body(&vanilla[v_gi_s..v_gi_e], "ConVars") else {
        return Ok(vanilla.to_owned());
    };
    let cv_abs_s = v_gi_s + v_cv_s;
    let cv_abs_e = v_gi_s + v_cv_e;

    // Очищаем базу ConVars от старых вставленных блоков ShaurMeaw
    let mut cv_body = remove_marker_block(&vanilla[cv_abs_s..cv_abs_e], CONVARS_START, CONVARS_END);
    cv_body = remove_legacy_convars_block(&cv_body);

    let v_kvs = extract_top_level_kvs_map(&cv_body);
    let o_kvs = old_vanilla.and_then(|o| {
        let (gs, ge) = find_section_body(o, "GameInfo")?;
        let (cs, ce) = find_section_body(&o[gs..ge], "ConVars")?;
        Some(extract_top_level_kvs_map(&o[gs + cs..gs + ce]))
    });

    // Подготавливаем карту быстрых ползунков (если включены)
    let fov_s = format!("{:.2}", cfg.fov_aspect_ratio);
    let gamma_s = format!("{:.2}", cfg.gamma);
    let pool_s = cfg.texture_pool_mb.to_string();
    let mip_s = cfg.texture_mip_bias.to_string();
    let sh_s = if cfg.shadows_enabled { "1" } else { "0" };
    let quick_pairs: [(&str, &str); 6] = [
        ("r_aspectratio", &fov_s),
        ("r_fullscreen_gamma", &gamma_s),
        ("r_texture_pool_size", &pool_s),
        ("r_texture_stream_mip_bias", &mip_s),
        ("r_shadows", sh_s),
        ("lb_enable_shadow_casting", sh_s),
    ];

    // Определяем, какие однострочные ConVars пресета являются кастомными (отличаются от ванили)
    let mut selected_keys: HashMap<String, String> = HashMap::new();
    for (k, val, _) in extract_top_level_kvs(p_cv_body) {
        let kl = k.to_ascii_lowercase();
        let take = match &o_kvs {
            Some(old) => old.get(&kl).map(String::as_str) != Some(val.as_str()),
            None => v_kvs.get(&kl).map(String::as_str) != Some(val.as_str()),
        };
        if take {
            selected_keys.insert(kl, val);
        }
    }

    let mut override_keys: HashSet<String> = HashSet::new();
    for (ek, ev) in &extra_overrides {
        let kl = ek.to_ascii_lowercase();
        selected_keys.insert(kl.clone(), ev.clone());
        override_keys.insert(kl);
    }

    if cfg.use_quick_tweaks {
        for (qk, qv) in quick_pairs {
            let kl = qk.to_ascii_lowercase();
            selected_keys.insert(kl.clone(), qv.to_owned());
            override_keys.insert(kl);
        }
    }

    if selected_keys.is_empty() {
        return Ok(format!(
            "{}{}{}",
            &vanilla[..cv_abs_s],
            cv_body,
            &vanilla[cv_abs_e..]
        ));
    }

    // 1. Те кастомные ConVars, которые уже есть в новом ванильном ConVars — обновляем in-place
    let mut updated_in_place = HashSet::new();
    cv_body = map_top_level_lines(&cv_body, |line| {
        if let Some((k, _)) = parse_kv_pair(line) {
            let kl = k.to_ascii_lowercase();
            if let Some(new_val) = selected_keys.get(&kl) {
                if let Some(replaced) = replace_kv_line(line, &k, new_val) {
                    updated_in_place.insert(kl);
                    return replaced;
                }
            }
        }
        line.to_owned()
    });

    // 2. Все остальные ConVars собираем из тела пресета (сохраняя красивые заголовки // === и комментарии)
    let mut block_lines: Vec<String> = Vec::new();
    let mut appended_keys = HashSet::new();
    let mut pending_headers: Vec<String> = Vec::new();
    let mut tracker = KvLineTracker::default();

    for raw_line in p_cv_body.lines() {
        let (prev_depth, next_depth, started_in_quotes) = tracker.advance(raw_line);
        let only_top = prev_depth == 0 && next_depth == 0 && !started_in_quotes;

        if !only_top {
            continue;
        }

        let trimmed = raw_line.trim();
        if trimmed == CONVARS_START || trimmed == CONVARS_END {
            continue;
        }
        if trimmed.is_empty() {
            if !block_lines.is_empty() && !block_lines.last().is_some_and(String::is_empty) {
                pending_headers.push(String::new());
            }
            continue;
        }
        if trimmed.starts_with("//") {
            // Заголовки секций вроде // ================ FOV ================
            if trimmed.starts_with("// ===") {
                pending_headers.push(trimmed.to_owned());
            }
            continue;
        }

        if let Some((k, _)) = parse_kv_pair(raw_line) {
            let kl = k.to_ascii_lowercase();
            if selected_keys.contains_key(&kl)
                && !updated_in_place.contains(&kl)
                && !appended_keys.contains(&kl)
            {
                for h in pending_headers.drain(..) {
                    block_lines.push(h);
                }
                let mut line_out = raw_line.trim_end().to_owned();
                if override_keys.contains(&kl) {
                    if let Some(qv) = selected_keys.get(&kl) {
                        if let Some(replaced) = replace_kv_line(&line_out, &k, qv) {
                            line_out = replaced;
                        }
                    }
                }
                block_lines.push(line_out);
                appended_keys.insert(kl);
            } else {
                pending_headers.clear();
            }
        }
    }

    // 3. Дописываем активные FPS/HUD-твики и ползунки, которых не было ни в ванили, ни в пресете
    for (ek, ev) in &extra_overrides {
        let kl = ek.to_ascii_lowercase();
        let val_to_write = selected_keys.get(&kl).map(String::as_str).unwrap_or(ev);
        if !updated_in_place.contains(&kl) && !appended_keys.contains(&kl) {
            block_lines.push(format!("\"{ek}\" \"{val_to_write}\""));
            appended_keys.insert(kl);
        }
    }

    if cfg.use_quick_tweaks {
        for (qk, qv) in quick_pairs {
            let kl = qk.to_ascii_lowercase();
            if !updated_in_place.contains(&kl) && !appended_keys.contains(&kl) {
                block_lines.push(format!("\"{qk}\" \"{qv}\""));
                appended_keys.insert(kl);
            }
        }
    }

    if !block_lines.is_empty() {
        let trimmed_end = cv_body.trim_end_matches([' ', '\t', '\n']);
        let trailing_ws = &cv_body[trimmed_end.len()..];
        let closing_indent = trailing_ws.rsplit('\n').next().unwrap_or("    ");

        let joined = block_lines.join("\n");
        cv_body = format!(
            "{trimmed_end}\n\n{CONVARS_START}\n{}\n{CONVARS_END}\n{closing_indent}",
            joined.trim()
        );
    }

    Ok(format!(
        "{}{}{}",
        &vanilla[..cv_abs_s],
        cv_body,
        &vanilla[cv_abs_e..]
    ))
}

fn remove_legacy_convars_block(cv_body: &str) -> String {
    if let Some(legacy_pos) = cv_body.find(LEGACY_CONVARS_START) {
        let line_start = cv_body[..legacy_pos]
            .rfind('\n')
            .map(|p| p + 1)
            .unwrap_or(0);
        let tail = &cv_body[line_start..];
        if let Some(rate_rel) = find_top_level_key_line_start(tail, "rate") {
            return format!("{}{}", &cv_body[..line_start], &tail[rate_rel..]);
        }
        let trailing = cv_body.rsplit('\n').next().unwrap_or("    ");
        return format!("{}\n{trailing}", cv_body[..line_start].trim_end());
    }
    cv_body.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_smart_merge_quotes_search_paths_with_spaces() {
        let vanilla = "\"GameInfo\"\n{\n    FileSystem\n    {\n        SearchPaths\n        {\n            Game    citadel\n            Mod     citadel\n        }\n    }\n    \"ConVars\"\n    {\n    }\n}\n";
        let preset = "\"GameInfo\"\n{\n    FileSystem\n    {\n        SearchPaths\n        {\n            Game    \"citadel/my custom mods\"\n            Game    citadel\n        }\n    }\n}\n";
        let merged = merge_search_paths(vanilla, preset).expect("merge_search_paths ok");
        assert!(
            merged.contains("\"citadel/my custom mods\""),
            "SearchPaths с пробелами должен быть взят в двойные кавычки:\n{merged}"
        );
    }
}
