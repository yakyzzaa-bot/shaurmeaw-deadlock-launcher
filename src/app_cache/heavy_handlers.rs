//! Обработчики тяжёлых сетевых, файловых и хеширующих команд `HeavyCmd`.

use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use crossbeam_channel::Sender;

use crate::game_booster;
use crate::gameinfo_presets;
use crate::gameinfo_sync;
use crate::launcher;
use crate::settings::Settings;
use crate::steam;
use crate::tools;
use crate::video_presets;

use super::io_worker::{
    emit, emit_heavy_status, prepare_launch_configs, stop_deadlock_and_wait, HeavyCmd, IoEvent,
    UiNotifier,
};
use super::SharedAppCache;

pub(super) fn handle_heavy_cmd(
    cmd: HeavyCmd,
    cache: &SharedAppCache,
    tx: &Sender<IoEvent>,
    ctx: &UiNotifier,
) {
    match cmd {
        HeavyCmd::ScanCache {
            steam_path,
            game_path,
        } => {
            let stats = tools::scan_cache(&steam_path, &game_path);
            {
                let mut w = cache.write();
                w.cache_stats = Some(stats);
            }
            cache.bump_revision();
            emit(tx, ctx, IoEvent::CacheScanned);
        }
        HeavyCmd::ClearShaderCache {
            steam_path,
            game_path,
        } => {
            let res = tools::clear_shader_cache(&steam_path, &game_path);
            let ok = res.is_ok();
            let msg = match res {
                Ok(m) => {
                    let stats = tools::scan_cache(&steam_path, &game_path);
                    let mut w = cache.write();
                    w.cache_stats = Some(stats);
                    drop(w);
                    cache.bump_revision();
                    m
                }
                Err(e) => e,
            };
            emit(
                tx,
                ctx,
                IoEvent::HeavyFinished {
                    ok,
                    msg,
                    select_gi: None,
                    gi_text: None,
                    clear_url_inputs: false,
                    refresh_valve_editor: false,
                },
            );
        }
        HeavyCmd::ClearCrashDumps {
            steam_path,
            game_path,
        } => {
            let res = tools::clear_crash_dumps(&game_path);
            let ok = res.is_ok();
            let msg = match res {
                Ok(m) => {
                    let stats = tools::scan_cache(&steam_path, &game_path);
                    let mut w = cache.write();
                    w.cache_stats = Some(stats);
                    drop(w);
                    cache.bump_revision();
                    m
                }
                Err(e) => e,
            };
            emit(
                tx,
                ctx,
                IoEvent::HeavyFinished {
                    ok,
                    msg,
                    select_gi: None,
                    gi_text: None,
                    clear_url_inputs: false,
                    refresh_valve_editor: false,
                },
            );
        }
        HeavyCmd::ManualOptimize {
            steam_path,
            game_path,
            game_running,
            before_ram,
        } => {
            let mut parts: Vec<String> = Vec::new();
            if !game_running {
                if let Ok(msg) = tools::clear_shader_cache(&steam_path, &game_path) {
                    if msg != "Кэш шейдеров уже пуст" {
                        parts.push(msg);
                    }
                }
                if let Ok(dumps) = tools::clear_crash_dumps(&game_path) {
                    if dumps != "Краш-дампы не найдены" {
                        parts.push(dumps);
                    }
                }
                let clog = game_booster::console_log_path(&game_path);
                if let Ok(Some(freed)) = game_booster::clean_console_log_if_oversized(
                    &clog,
                    game_booster::CONSOLE_LOG_MAX_BYTES,
                    false,
                ) {
                    parts.push(format!("console.log обрезан (−{})", tools::format_size(freed)));
                }
                let stats = tools::scan_cache(&steam_path, &game_path);
                let mut w = cache.write();
                w.cache_stats = Some(stats);
            } else {
                parts.push("игра запущена: кэш и console.log не тронуты".to_owned());
            }

            let console_log_bytes = game_booster::console_log_size(&game_path);
            {
                let mut w = cache.write();
                w.console_log_bytes = console_log_bytes;
            }
            cache.bump_revision();

            emit(
                tx,
                ctx,
                IoEvent::ManualOptimized {
                    before_ram,
                    console_log_bytes,
                    parts,
                },
            );
        }
        HeavyCmd::ImportGiUrl {
            url,
            name,
            steam_path,
            game_path,
        } => match gameinfo_presets::import_from_url(&url, &name) {
            Ok(created) => {
                let text = gameinfo_presets::read_preset(&created).unwrap_or_default();
                cache.reload_gameinfo_domain(&steam_path, &game_path, None);
                {
                    let mut w = cache.write();
                    w.gi_texts.insert(created.clone(), text.clone());
                }
                cache.bump_revision();
                emit(
                    tx,
                    ctx,
                    IoEvent::HeavyFinished {
                        ok: true,
                        msg: format!("Профиль «{created}» скачан по ссылке"),
                        select_gi: Some(created),
                        gi_text: Some(text),
                        clear_url_inputs: true,
                        refresh_valve_editor: false,
                    },
                );
            }
            Err(e) => emit(
                tx,
                ctx,
                IoEvent::HeavyFinished {
                    ok: false,
                    msg: e,
                    select_gi: None,
                    gi_text: None,
                    clear_url_inputs: false,
                    refresh_valve_editor: false,
                },
            ),
        },
        HeavyCmd::RefreshGiUrl {
            name,
            steam_path,
            game_path,
        } => match gameinfo_presets::refresh_from_url(&name) {
            Ok(updated) => {
                let text = gameinfo_presets::read_preset(&updated).unwrap_or_default();
                cache.reload_gameinfo_domain(&steam_path, &game_path, None);
                {
                    let mut w = cache.write();
                    w.gi_texts.insert(updated.clone(), text.clone());
                }
                cache.bump_revision();
                emit(
                    tx,
                    ctx,
                    IoEvent::HeavyFinished {
                        ok: true,
                        msg: format!("Профиль «{updated}» обновлён по ссылке"),
                        select_gi: Some(updated),
                        gi_text: Some(text),
                        clear_url_inputs: false,
                        refresh_valve_editor: false,
                    },
                );
            }
            Err(e) => emit(
                tx,
                ctx,
                IoEvent::HeavyFinished {
                    ok: false,
                    msg: e,
                    select_gi: None,
                    gi_text: None,
                    clear_url_inputs: false,
                    refresh_valve_editor: false,
                },
            ),
        },
        HeavyCmd::RefreshSteamDb {
            game_path,
            steam_path,
        } => match gameinfo_sync::refresh_official_vanilla_from_steamdb(&game_path) {
            Ok(msg) => {
                let valve_text =
                    gameinfo_presets::read_preset(gameinfo_presets::DEFAULT_PRESET_VALVE)
                        .unwrap_or_default();
                cache.reload_gameinfo_domain(&steam_path, &game_path, None);
                {
                    let mut w = cache.write();
                    w.gi_texts.insert(
                        gameinfo_presets::DEFAULT_PRESET_VALVE.to_owned(),
                        valve_text.clone(),
                    );
                }
                cache.bump_revision();
                emit(
                    tx,
                    ctx,
                    IoEvent::HeavyFinished {
                        ok: true,
                        msg,
                        select_gi: None,
                        gi_text: Some(valve_text),
                        clear_url_inputs: false,
                        refresh_valve_editor: true,
                    },
                );
            }
            Err(e) => emit(
                tx,
                ctx,
                IoEvent::HeavyFinished {
                    ok: false,
                    msg: e,
                    select_gi: None,
                    gi_text: None,
                    clear_url_inputs: false,
                    refresh_valve_editor: false,
                },
            ),
        },
        HeavyCmd::HashAddonsParallel { game_path } => {
            let mods = tools::list_addon_mods(&game_path);
            let hashed = tools::hash_addon_mods_parallel(&mods);
            let mut ok_count = 0usize;
            let mut err_count = 0usize;
            {
                let mut w = cache.write();
                w.addon_hashes.clear();
                for (path, res) in hashed {
                    match res {
                        Ok(hex) => {
                            ok_count += 1;
                            w.addon_hashes.insert(path, hex);
                        }
                        Err(_) => {
                            err_count += 1;
                        }
                    }
                }
            }
            cache.bump_revision();
            let (ok, msg) = if err_count == 0 {
                (
                    true,
                    format!("SHA-256 посчитан (64 КБ чанки, параллельно) для {ok_count} модов"),
                )
            } else {
                (
                    false,
                    format!("SHA-256: готово {ok_count}, ошибок {err_count}"),
                )
            };
            emit(tx, ctx, IoEvent::AddonsHashed { ok, msg });
        }
        HeavyCmd::ScanPcJunk {
            steam_path,
            game_path,
            game_running,
        } => {
            let bytes = crate::pc_optimizer::scan_junk(&steam_path, &game_path, game_running);
            emit(tx, ctx, IoEvent::PcJunkScanned { bytes });
        }
        HeavyCmd::OneClickPcOptimize {
            steam_path,
            game_path,
            game_running,
        } => {
            let clean_rep = crate::pc_optimizer::clean_junk(&steam_path, &game_path, game_running);
            let steam_rep = crate::pc_optimizer::trim_steam_ram_detailed();
            let dns_ok = crate::pc_optimizer::flush_dns();
            let _ = game_booster::trim_memory();

            if !game_running {
                let stats = tools::scan_cache(&steam_path, &game_path);
                {
                    let mut w = cache.write();
                    w.cache_stats = Some(stats);
                }
                cache.bump_revision();
            }

            let remaining_junk_bytes =
                crate::pc_optimizer::scan_junk(&steam_path, &game_path, game_running);

            let clean_part = if clean_rep.freed_mb > 0 {
                format!("Очищено {} МБ", clean_rep.freed_mb)
            } else if clean_rep.freed_bytes > 0 {
                format!("Очищено {}", tools::format_size(clean_rep.freed_bytes))
            } else if clean_rep.removed_files > 0 {
                format!("Удалено {} файлов", clean_rep.removed_files)
            } else {
                "Кэш уже чист".to_owned()
            };

            let steam_part = if steam_rep.trimmed_procs > 0 {
                if steam_rep.freed_mb > 0 {
                    format!("Steam сжат (−{} МБ)", steam_rep.freed_mb)
                } else {
                    "Steam сжат".to_owned()
                }
            } else {
                "Steam не запущен".to_owned()
            };

            let dns_part = if dns_ok {
                "DNS сброшен"
            } else {
                "DNS без изменений"
            };

            let summary = format!("{clean_part} • {steam_part} • {dns_part}");
            emit(
                tx,
                ctx,
                IoEvent::PcOptimized {
                    summary,
                    remaining_junk_bytes,
                },
            );
        }
        HeavyCmd::RelaunchWithCondebug { settings } => {
            let _ = settings.save();
            if let Err(e) = stop_deadlock_and_wait(
                Duration::from_millis(1500),
                "Не удалось закрыть Deadlock — закройте игру вручную и попробуйте снова",
            ) {
                emit_heavy_status(tx, ctx, false, e);
                return;
            }
            if let Err(e) = prepare_launch_configs(&settings, false, cache) {
                emit_heavy_status(tx, ctx, false, e);
                return;
            }
            match launcher::launch(&settings) {
                Ok(_) => {
                    if settings.ram_trim_on_minimize {
                        game_booster::trim_memory();
                    }
                    emit_heavy_status(
                        tx,
                        ctx,
                        true,
                        "Deadlock перезапускается с -condebug — смена героев в Discord активна!",
                    );
                }
                Err(e) => emit_heavy_status(tx, ctx, false, e),
            }
        }
        HeavyCmd::InstallCondebugToSteam { settings } => {
            let _ = settings.save();
            if let Err(e) = stop_deadlock_and_wait(
                Duration::from_millis(1000),
                "Не удалось закрыть Deadlock — закройте игру вручную и нажмите кнопку ещё раз",
            ) {
                emit_heavy_status(tx, ctx, false, e);
                return;
            }
            let steam_root = PathBuf::from(&settings.steam_path);
            if tools::is_steam_running() {
                if let Err(e) = tools::request_steam_shutdown(&steam_root) {
                    emit_heavy_status(tx, ctx, false, e);
                    return;
                }
                if !tools::wait_steam_exit(Duration::from_secs(18)) {
                    emit_heavy_status(
                        tx,
                        ctx,
                        false,
                        "Steam не успел закрыться автоматически — закройте Steam вручную и нажмите кнопку ещё раз",
                    );
                    return;
                }
                thread::sleep(Duration::from_millis(500));
            }
            let patched = match steam::patch_localconfigs_with_condebug(&steam_root) {
                Ok(n) => n,
                Err(e) => {
                    emit_heavy_status(tx, ctx, false, e);
                    return;
                }
            };
            if let Err(e) = prepare_launch_configs(&settings, false, cache) {
                emit_heavy_status(tx, ctx, false, e);
                return;
            }
            match launcher::launch(&settings) {
                Ok(_) => {
                    if settings.ram_trim_on_minimize {
                        game_booster::trim_memory();
                    }
                    emit_heavy_status(
                        tx,
                        ctx,
                        true,
                        format!(
                            "Флаг -condebug навсегда добавлен в Steam (профилей: {patched}). Запускаем Deadlock…"
                        ),
                    );
                }
                Err(e) => emit_heavy_status(tx, ctx, false, e),
            }
        }
        HeavyCmd::ResetAllToValve { settings } => {
            if tools::is_deadlock_running() {
                emit(
                    tx,
                    ctx,
                    IoEvent::ResetToValveCompleted {
                        ok: false,
                        msg: "Закройте Deadlock перед полным возвратом к оригиналу Valve"
                            .to_owned(),
                        gi_ok: false,
                        ae_ok: false,
                        vid_ok: false,
                    },
                );
                return;
            }

            let gi_presets = Settings::gameinfo_presets_dir();
            let gi_backups = Settings::gameinfo_backups_dir();
            let gi_state = Settings::gameinfo_state_path();
            let ae_presets = Settings::autoexec_presets_dir();
            let vid_presets = Settings::video_presets_dir();
            let active_user = video_presets::active_steam_user_id();
            let dirs = ResetValveDirs {
                gi_presets: &gi_presets,
                gi_backups: &gi_backups,
                gi_state: &gi_state,
                ae_presets: &ae_presets,
                vid_presets: &vid_presets,
                vid_backups: &gi_backups,
                active_video_user: active_user.as_deref(),
            };

            let (ok, msg, gi_ok, ae_ok, vid_ok) =
                reset_all_to_valve_in(&settings, cache, &dirs, |sp| {
                    if tools::is_steam_running() {
                        tools::request_steam_shutdown(sp)?;
                        if !tools::wait_steam_exit(Duration::from_secs(18)) {
                            return Err("Steam не успел закрыться автоматически — закройте Steam вручную и повторите".to_owned());
                        }
                        thread::sleep(Duration::from_millis(500));
                    }
                    Ok(())
                });

            emit(
                tx,
                ctx,
                IoEvent::ResetToValveCompleted {
                    ok,
                    msg,
                    gi_ok,
                    ae_ok,
                    vid_ok,
                },
            );
        }
        HeavyCmd::Shutdown => {}
    }
}

struct ResetValveDirs<'a> {
    gi_presets: &'a Path,
    gi_backups: &'a Path,
    gi_state: &'a Path,
    ae_presets: &'a Path,
    vid_presets: &'a Path,
    vid_backups: &'a Path,
    active_video_user: Option<&'a str>,
}

/// Полностью откатывает `gameinfo.gi`, `autoexec.cfg`, `video.txt`, аддон-моды и `-condebug` в `localconfig.vdf`
/// к состоянию по умолчанию Valve внутри заданных каталогов и обновляет in-memory кэш лаунчера.
fn reset_all_to_valve_in(
    settings: &Settings,
    cache: &SharedAppCache,
    dirs: &ResetValveDirs<'_>,
    prepare_steam_write: impl FnOnce(&Path) -> Result<(), String>,
) -> (bool, String, bool, bool, bool) {
    let sp = PathBuf::from(&settings.steam_path);
    let gp = PathBuf::from(&settings.game_path);

    let _ = gameinfo_presets::ensure_default_presets_in(dirs.gi_presets);
    let mut gi_settings = settings.clone();
    gi_settings.gameinfo.active_preset = gameinfo_presets::DEFAULT_PRESET_VALVE.to_owned();
    let gi_res = gameinfo_sync::apply_preset_in_dirs(
        dirs.gi_presets,
        dirs.gi_backups,
        dirs.gi_state,
        &sp,
        &gp,
        &gi_settings.gameinfo,
        gameinfo_presets::DEFAULT_PRESET_VALVE,
    )
    .map(|r| r.message);

    let ae_res = launcher::reset_autoexec_to_valve(&gp);
    let vid_res = video_presets::reset_video_for_valve_autogen_in(
        dirs.vid_backups,
        settings,
        dirs.active_video_user,
    );
    let mods_res = tools::disable_all_addon_mods(&gp);

    let steam_res: Result<usize, String> = if steam::has_any_localconfig_condebug(&sp) {
        match prepare_steam_write(&sp) {
            Ok(()) => steam::unpatch_localconfigs_condebug(&sp),
            Err(e) => Err(e),
        }
    } else {
        Ok(0)
    };

    cache.reload_gameinfo_domain_in(dirs.gi_presets, dirs.gi_backups, &sp, &gp, None, false);
    cache.reload_autoexec_domain_in(dirs.ae_presets, &gp, None, false);
    cache.reload_video_domain_in(
        dirs.vid_presets,
        &sp,
        &gp,
        settings.video_apply_all_accounts,
        None,
        false,
    );
    cache.reload_addons_domain(&gp);

    let gi_ok = gi_res.is_ok();
    let ae_ok = ae_res.is_ok();
    let vid_ok = vid_res.is_ok();

    let mut errors = Vec::new();
    let mut summary = Vec::new();
    match &gi_res {
        Ok(_) => summary.push("gameinfo.gi: оригинал Valve".to_owned()),
        Err(e) => errors.push(format!("gameinfo.gi: {e}")),
    }
    match &ae_res {
        Ok(m) => summary.push(m.clone()),
        Err(e) => errors.push(format!("autoexec.cfg: {e}")),
    }
    match &vid_res {
        Ok(m) => summary.push(m.clone()),
        Err(e) => errors.push(format!("video.txt: {e}")),
    }
    match &mods_res {
        Ok(0) => {}
        Ok(n) => summary.push(format!("отключено модов (.vpk): {n}")),
        Err(e) => errors.push(format!("моды: {e}")),
    }
    match &steam_res {
        Ok(0) => {}
        Ok(n) => summary.push(format!("убран -condebug из Steam (профилей: {n})")),
        Err(e) => errors.push(format!("Steam: {e}")),
    }

    let ok = errors.is_empty();
    let msg = if ok {
        format!(
            "Полный возврат в оригинал Valve выполнен • {}",
            summary.join(" • ")
        )
    } else {
        format!("Частичный откат — ошибки: {}", errors.join("; "))
    };

    (ok, msg, gi_ok, ae_ok, vid_ok)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn test_reset_all_to_valve_restores_configs_mods_and_steam_in_temp_dirs() {
        let root = std::env::temp_dir().join(format!(
            "shaurmeaw_reset_valve_full_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let steam_dir = root.join("Steam");
        let steamapps = steam_dir.join("steamapps");
        let game_dir = steamapps.join("common").join("Deadlock");
        let bin_dir = game_dir.join("game").join("bin").join("win64");
        let citadel_dir = game_dir.join("game").join("citadel");
        let cfg_dir = citadel_dir.join("cfg");
        let addons_dir = citadel_dir.join("addons");
        let userdata_cfg = steam_dir.join("userdata").join("77777777").join("config");
        let userdata_vid = steam_dir
            .join("userdata")
            .join("77777777")
            .join(steam::APP_ID)
            .join("local")
            .join("cfg");
        let gi_presets = root.join("gi_presets");
        let gi_backups = root.join("gi_backups");
        let gi_state = root.join("gameinfo_state.json");
        let ae_presets = root.join("ae_presets");
        let vid_presets = root.join("vid_presets");

        for d in [
            &steamapps,
            &bin_dir,
            &cfg_dir,
            &addons_dir,
            &userdata_cfg,
            &userdata_vid,
            &gi_presets,
            &gi_backups,
            &ae_presets,
            &vid_presets,
        ] {
            fs::create_dir_all(d).unwrap();
        }
        fs::write(bin_dir.join("deadlock.exe"), b"").unwrap();
        fs::write(
            steamapps.join("appmanifest_1422450.acf"),
            "\"AppState\"\n{\n    \"buildid\" \"60001\"\n}\n",
        )
        .unwrap();

        // Модифицированный gameinfo.gi и официальный бэкап/пресеты
        fs::write(citadel_dir.join("gameinfo.gi"), crate::embedded::ultra_fps_gi()).unwrap();
        gameinfo_presets::ensure_default_presets_in(&gi_presets).unwrap();

        // Сгенерированный autoexec.cfg с резервной копией оригинала .bak
        fs::write(
            cfg_dir.join("autoexec.cfg"),
            format!("{}\nfps_max 144\n", crate::config_gen::MARKER),
        )
        .unwrap();
        fs::write(cfg_dir.join("autoexec.cfg.bak"), "sensitivity 1.8\n").unwrap();

        // Оба video.txt (в cfg и в userdata профиля)
        fs::write(cfg_dir.join("video.txt"), "\"video.cfg\"\n{\n    \"setting.cpu_level\" \"0\"\n}\n").unwrap();
        fs::write(
            userdata_vid.join("video.txt"),
            "\"video.cfg\"\n{\n    \"setting.cpu_level\" \"0\"\n}\n",
        )
        .unwrap();

        // Активный и уже отключённый .vpk моды
        fs::write(addons_dir.join("pak99_custom.vpk"), b"vpk").unwrap();
        fs::write(addons_dir.join("pak98_old.vpk.disabled"), b"vpk").unwrap();

        // localconfig.vdf с -condebug и пользовательскими флагами запуска
        let localconfig = userdata_cfg.join("localconfig.vdf");
        fs::write(
            &localconfig,
            "\"UserLocalConfigStore\"\r\n\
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
            }\r\n",
        )
        .unwrap();
        assert!(steam::has_any_localconfig_condebug(&steam_dir));

        let settings = Settings {
            steam_path: steam_dir.display().to_string(),
            game_path: game_dir.display().to_string(),
            video_apply_all_accounts: true,
            ..Default::default()
        };

        let cache = SharedAppCache::new();
        let rev_before = cache.revision();
        let dirs = ResetValveDirs {
            gi_presets: &gi_presets,
            gi_backups: &gi_backups,
            gi_state: &gi_state,
            ae_presets: &ae_presets,
            vid_presets: &vid_presets,
            vid_backups: &gi_backups,
            active_video_user: Some("77777777"),
        };

        let (ok, msg, gi_ok, ae_ok, vid_ok) =
            reset_all_to_valve_in(&settings, &cache, &dirs, |_| Ok(()));

        assert!(ok, "Ожидался полный успешный откат Valve, получено: {msg}");
        assert!(gi_ok && ae_ok && vid_ok);
        assert!(msg.contains("Полный возврат в оригинал Valve выполнен"));
        assert!(msg.contains("отключено модов (.vpk): 1"));
        assert!(msg.contains("убран -condebug из Steam"));

        // Проверяем состояние файлов после отката (нормализуя возможный CRLF/LF пресета)
        let restored_gi = fs::read_to_string(citadel_dir.join("gameinfo.gi")).unwrap();
        assert_eq!(
            restored_gi.replace("\r\n", "\n"),
            crate::embedded::valve_vanilla_gi().replace("\r\n", "\n")
        );
        assert_eq!(
            fs::read_to_string(cfg_dir.join("autoexec.cfg")).unwrap(),
            "sensitivity 1.8\n"
        );
        assert!(!cfg_dir.join("video.txt").exists());
        assert!(!userdata_vid.join("video.txt").exists());
        assert!(!addons_dir.join("pak99_custom.vpk").exists());
        assert!(addons_dir.join("pak99_custom.vpk.disabled").is_file());
        assert!(addons_dir.join("pak98_old.vpk.disabled").is_file());
        assert!(!steam::has_any_localconfig_condebug(&steam_dir));
        let vdf_after = fs::read_to_string(&localconfig).unwrap();
        assert!(vdf_after.contains("+exec autoexec.cfg"));
        assert!(vdf_after.contains("-high"));
        assert!(!vdf_after.contains("-condebug"));

        // Проверяем обновление in-memory кэша
        let snap = cache.read();
        assert!(snap.addon_mods.iter().all(|m| !m.enabled));
        assert_eq!(snap.addon_mods.len(), 2);
        drop(snap);
        assert!(cache.revision() > rev_before);

        let _ = fs::remove_dir_all(&root);
    }
}
