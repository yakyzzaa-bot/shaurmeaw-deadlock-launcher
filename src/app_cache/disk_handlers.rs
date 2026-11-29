//! Обработчики быстрых дисковых и реестровых команд `DiskCmd`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crossbeam_channel::Sender;

use crate::autoexec_presets::{self, MODE_BUILDER};
use crate::config_gen;
use crate::game_booster;
use crate::gameinfo_presets;
use crate::gameinfo_sync;
use crate::launcher;
use crate::settings::Settings;
use crate::steam;
use crate::tools;
use crate::video_presets;

use super::io_worker::{
    apply_ae_internal, apply_gi_internal, apply_vid_internal, auto_detect_paths_logic, emit,
    emit_res, prepare_launch_configs, refresh_tweaks_cache, DiskCmd, IoEvent, UiNotifier,
};
use super::{PresetKind, PresetWatcher, SharedAppCache};

pub(super) fn handle_disk_cmd(
    cmd: DiskCmd,
    cache: &SharedAppCache,
    watcher: &Arc<PresetWatcher>,
    tx: &Sender<IoEvent>,
    ctx: &UiNotifier,
) {
    match cmd {
        DiskCmd::StartupHydrate { mut initial } => {
            gameinfo_presets::ensure_default_presets();
            autoexec_presets::ensure_default_presets();
            video_presets::ensure_default_presets();

            let prev_steam = initial.steam_path.clone();
            let prev_game = initial.game_path.clone();
            let (mut status_ok, mut status_msg) = auto_detect_paths_logic(&mut initial, false);
            if initial.steam_path != prev_steam || initial.game_path != prev_game {
                let _ = initial.save();
            }
            let steam_path = PathBuf::from(&initial.steam_path);
            let game_path = PathBuf::from(&initial.game_path);

            if initial.discord_rpc.enabled
                && initial.discord_rpc.auto_condebug
                && !initial.steam_path.trim().is_empty()
                && !tools::is_steam_running()
            {
                let _ = steam::patch_localconfigs_with_condebug(&steam_path);
            }

            let mut patch_banner = None;
            if initial.gameinfo.enabled && initial.gameinfo.auto_watch_updates {
                match gameinfo_sync::check_and_adapt_if_patched(&initial) {
                    Ok(Some(report)) => {
                        if report.is_patch_adaptation {
                            patch_banner = Some(report.message.clone());
                        }
                        status_ok = true;
                        status_msg = report.message;
                    }
                    Ok(None) => {}
                    Err(e) => {
                        status_ok = false;
                        status_msg = e;
                    }
                }
            }

            cache.reload_gameinfo_domain(&steam_path, &game_path, None);
            cache.reload_autoexec_domain(&game_path, None);
            cache.reload_video_domain(
                &steam_path,
                &game_path,
                initial.video_apply_all_accounts,
                None,
            );
            cache.reload_profiles_domain();
            cache.reload_addons_domain(&game_path);
            cache.reload_paths_domain(&steam_path, &game_path);

            let (selected_gi_preset, selected_ae_preset, selected_vid_preset) = {
                let r = cache.read();
                let gi = if r
                    .gi_presets
                    .iter()
                    .any(|p| p.name == initial.gameinfo.active_preset)
                {
                    initial.gameinfo.active_preset.clone()
                } else {
                    r.gi_presets
                        .first()
                        .map(|p| p.name.clone())
                        .unwrap_or_else(|| initial.gameinfo.active_preset.clone())
                };
                let ae = if initial.autoexec_preset == MODE_BUILDER
                    || r.ae_presets.iter().any(|p| p.name == initial.autoexec_preset)
                {
                    initial.autoexec_preset.clone()
                } else {
                    autoexec_presets::PRESET_SHAURMEAW.to_owned()
                };
                let vid = if r.vid_presets.iter().any(|p| p.name == initial.video_preset) {
                    initial.video_preset.clone()
                } else {
                    video_presets::PRESET_SHAURMEAW.to_owned()
                };
                (gi, ae, vid)
            };

            let gi_text = gameinfo_presets::read_preset(&selected_gi_preset).unwrap_or_default();
            let ae_text = if selected_ae_preset == MODE_BUILDER {
                config_gen::build_autoexec(&initial)
            } else {
                autoexec_presets::read_preset(&selected_ae_preset).unwrap_or_default()
            };
            let vid_text = video_presets::read_preset(&selected_vid_preset).unwrap_or_default();

            let autostart_sync = gameinfo_sync::is_autostart_enabled();
            let has_shortcut = tools::has_desktop_shortcut();
            let console_log_bytes = game_booster::console_log_size(&game_path);
            let win_tweaks = game_booster::inspect_windows_tweaks(&game_path);

            {
                let mut w = cache.write();
                w.gi_texts.insert(selected_gi_preset.clone(), gi_text.clone());
                if selected_ae_preset != MODE_BUILDER {
                    w.ae_texts.insert(selected_ae_preset.clone(), ae_text.clone());
                }
                w.vid_texts.insert(selected_vid_preset.clone(), vid_text.clone());
                w.autostart_sync = autostart_sync;
                w.has_shortcut = has_shortcut;
                w.console_log_bytes = console_log_bytes;
                w.win_tweaks = Some(win_tweaks);
                w.hydrated = true;
            }
            cache.bump_revision();
            watcher.update_roots(&initial);

            emit(
                tx,
                ctx,
                IoEvent::StartupHydrated(Box::new(super::io_worker::StartupHydratedPayload {
                    settings: initial,
                    selected_gi_preset,
                    gi_text,
                    selected_ae_preset,
                    ae_text,
                    selected_vid_preset,
                    vid_text,
                    status_ok,
                    status_msg,
                    patch_banner,
                })),
            );
        }
        DiskCmd::SaveSettings { settings } => {
            let res = settings.save().map(|()| settings);
            emit(tx, ctx, IoEvent::SettingsSaved(res));
        }
        DiskCmd::ReadPresetText { kind, name } => {
            let result = match kind {
                PresetKind::GameInfo => gameinfo_presets::read_preset(&name),
                PresetKind::Autoexec => autoexec_presets::read_preset(&name),
                PresetKind::Video => video_presets::read_preset(&name),
            };
            if let Ok(ref text) = result {
                let mut w = cache.write();
                match kind {
                    PresetKind::GameInfo => {
                        w.gi_texts.insert(name.clone(), text.clone());
                    }
                    PresetKind::Autoexec => {
                        w.ae_texts.insert(name.clone(), text.clone());
                    }
                    PresetKind::Video => {
                        w.vid_texts.insert(name.clone(), text.clone());
                    }
                }
            }
            emit(tx, ctx, IoEvent::PresetTextLoaded { kind, name, result });
        }
        DiskCmd::SavePresetText {
            kind,
            name,
            content,
            source_url,
            and_apply,
            settings,
        } => {
            let save_res = match kind {
                PresetKind::GameInfo => {
                    let path = Settings::gameinfo_presets_dir().join(format!("{name}.gi"));
                    cache.mark_self_write(path);
                    gameinfo_presets::save_preset(&name, &content, source_url).map(|_| ())
                }
                PresetKind::Autoexec => {
                    let path = Settings::autoexec_presets_dir().join(format!("{name}.cfg"));
                    cache.mark_self_write(path);
                    autoexec_presets::save_preset(&name, &content).map(|_| ())
                }
                PresetKind::Video => {
                    let path = Settings::video_presets_dir().join(format!("{name}.txt"));
                    cache.mark_self_write(path);
                    video_presets::save_preset(&name, &content).map(|_| ())
                }
            };
            if save_res.is_ok() {
                {
                    let mut w = cache.write();
                    match kind {
                        PresetKind::GameInfo => {
                            w.gi_texts.insert(name.clone(), content.clone());
                        }
                        PresetKind::Autoexec => {
                            w.ae_texts.insert(name.clone(), content.clone());
                        }
                        PresetKind::Video => {
                            w.vid_texts.insert(name.clone(), content.clone());
                        }
                    }
                }
                if let Some(ref s) = settings {
                    let sp = PathBuf::from(&s.steam_path);
                    let gp = PathBuf::from(&s.game_path);
                    match kind {
                        PresetKind::GameInfo => cache.reload_gameinfo_domain(&sp, &gp, None),
                        PresetKind::Autoexec => cache.reload_autoexec_domain(&gp, None),
                        PresetKind::Video => {
                            cache.reload_video_domain(&sp, &gp, s.video_apply_all_accounts, None);
                        }
                    }
                } else {
                    cache.bump_revision();
                }
            }
            emit(
                tx,
                ctx,
                IoEvent::PresetSaved {
                    kind,
                    name: name.clone(),
                    and_apply,
                    result: save_res.clone(),
                },
            );
            if save_res.is_ok() && and_apply {
                if let Some(s) = settings {
                    match kind {
                        PresetKind::GameInfo => {
                            apply_gi_internal(&s, &name, cache, tx, ctx);
                        }
                        PresetKind::Autoexec => {
                            apply_ae_internal(&s, &name, cache, tx, ctx);
                        }
                        PresetKind::Video => {
                            apply_vid_internal(&s, &name, cache, tx, ctx);
                        }
                    }
                }
            }
        }
        DiskCmd::ApplyGiPreset { settings, name } => {
            apply_gi_internal(&settings, &name, cache, tx, ctx);
        }
        DiskCmd::DeleteGiPreset {
            name,
            steam_path,
            game_path,
        } => {
            let result = gameinfo_presets::delete_preset(&name);
            cache.reload_gameinfo_domain(&steam_path, &game_path, None);
            emit(
                tx,
                ctx,
                IoEvent::GiPresetDeleted {
                    deleted: name,
                    result,
                },
            );
        }
        DiskCmd::RenameGiPreset {
            old_name,
            new_name,
            steam_path,
            game_path,
        } => {
            let result = gameinfo_presets::rename_preset(&old_name, &new_name);
            cache.reload_gameinfo_domain(&steam_path, &game_path, None);
            emit(
                tx,
                ctx,
                IoEvent::GiPresetRenamed { old_name, result },
            );
        }
        DiskCmd::CreateGiFromCurrent {
            game_path,
            steam_path,
            name,
        } => {
            let res = gameinfo_presets::create_from_current(&game_path, &name);
            cache.reload_gameinfo_domain(&steam_path, &game_path, None);
            let status_msg = match &res {
                Ok(created) => format!("Профиль «{created}» создан из текущего файла игры"),
                Err(e) => e.clone(),
            };
            emit(
                tx,
                ctx,
                IoEvent::PresetCreatedOrImported {
                    kind: PresetKind::GameInfo,
                    select_name: res,
                    status_msg,
                },
            );
        }
        DiskCmd::ImportGiFile {
            src,
            steam_path,
            game_path,
        } => {
            let res = gameinfo_presets::import_from_file(&src, None);
            cache.reload_gameinfo_domain(&steam_path, &game_path, None);
            let status_msg = match &res {
                Ok(created) => format!("Импортирован профиль «{created}»"),
                Err(e) => e.clone(),
            };
            emit(
                tx,
                ctx,
                IoEvent::PresetCreatedOrImported {
                    kind: PresetKind::GameInfo,
                    select_name: res,
                    status_msg,
                },
            );
        }
        DiskCmd::RestoreGiBackup {
            backup_path,
            game_path,
            steam_path,
        } => {
            let res = gameinfo_presets::restore_backup(&backup_path, &game_path);
            cache.reload_gameinfo_domain(&steam_path, &game_path, None);
            match res {
                Ok(msg) => emit(tx, ctx, IoEvent::StatusOnly { ok: true, msg }),
                Err(msg) => emit(tx, ctx, IoEvent::StatusOnly { ok: false, msg }),
            }
        }
        DiskCmd::RestoreGiVanilla {
            game_path,
            steam_path,
        } => {
            let res = gameinfo_sync::restore_vanilla(&game_path);
            cache.reload_gameinfo_domain(&steam_path, &game_path, None);
            match res {
                Ok(msg) => emit(tx, ctx, IoEvent::StatusOnly { ok: true, msg }),
                Err(msg) => emit(tx, ctx, IoEvent::StatusOnly { ok: false, msg }),
            }
        }
        DiskCmd::CheckGiPatch { settings, explicit } => {
            let res = gameinfo_sync::check_and_adapt_if_patched(&settings);
            let sp = Path::new(&settings.steam_path);
            let gp = Path::new(&settings.game_path);
            cache.reload_gameinfo_domain(sp, gp, None);
            emit(
                tx,
                ctx,
                IoEvent::GiPatchChecked {
                    explicit,
                    report: res,
                },
            );
        }
        DiskCmd::RefreshGiState {
            steam_path,
            game_path,
        } => {
            cache.reload_gameinfo_domain(&steam_path, &game_path, None);
            emit(
                tx,
                ctx,
                IoEvent::StatusOnly {
                    ok: true,
                    msg: "Статус gameinfo.gi и список пресетов обновлены".to_owned(),
                },
            );
        }
        DiskCmd::ApplyAePreset { settings, name } => {
            apply_ae_internal(&settings, &name, cache, tx, ctx);
        }
        DiskCmd::DeleteAePreset { name, game_path } => {
            let res = autoexec_presets::delete_preset(&name);
            cache.reload_autoexec_domain(&game_path, None);
            match res {
                Ok(()) => emit(
                    tx,
                    ctx,
                    IoEvent::StatusOnly {
                        ok: true,
                        msg: format!("Пресет «{name}» удалён"),
                    },
                ),
                Err(msg) => emit(tx, ctx, IoEvent::StatusOnly { ok: false, msg }),
            }
        }
        DiskCmd::CreateAeFromCurrent { game_path, name } => {
            let res = autoexec_presets::create_from_current(&game_path, &name);
            cache.reload_autoexec_domain(&game_path, None);
            let status_msg = match &res {
                Ok(created) => format!("Создан пресет autoexec.cfg «{created}»"),
                Err(e) => e.clone(),
            };
            emit(
                tx,
                ctx,
                IoEvent::PresetCreatedOrImported {
                    kind: PresetKind::Autoexec,
                    select_name: res,
                    status_msg,
                },
            );
        }
        DiskCmd::ImportAeFile { src, game_path } => {
            let res = autoexec_presets::import_from_file(&src);
            cache.reload_autoexec_domain(&game_path, None);
            let status_msg = match &res {
                Ok(created) => format!("Импортирован пресет «{created}»"),
                Err(e) => e.clone(),
            };
            emit(
                tx,
                ctx,
                IoEvent::PresetCreatedOrImported {
                    kind: PresetKind::Autoexec,
                    select_name: res,
                    status_msg,
                },
            );
        }
        DiskCmd::WriteAutoexec { settings } => {
            let res = launcher::write_autoexec(&settings);
            cache.reload_autoexec_domain(Path::new(&settings.game_path), None);
            match res {
                Ok(p) => emit(
                    tx,
                    ctx,
                    IoEvent::StatusOnly {
                        ok: true,
                        msg: format!("autoexec.cfg записан: {}", p.display()),
                    },
                ),
                Err(msg) => emit(tx, ctx, IoEvent::StatusOnly { ok: false, msg }),
            }
        }
        DiskCmd::RestoreAutoexecBak { game_path } => {
            let res = tools::restore_autoexec_backup(&game_path);
            cache.reload_autoexec_domain(&game_path, None);
            match res {
                Ok(msg) => emit(tx, ctx, IoEvent::StatusOnly { ok: true, msg }),
                Err(msg) => emit(tx, ctx, IoEvent::StatusOnly { ok: false, msg }),
            }
        }
        DiskCmd::ApplyVidPreset { settings, name } => {
            apply_vid_internal(&settings, &name, cache, tx, ctx);
        }
        DiskCmd::DeleteVidPreset {
            name,
            steam_path,
            game_path,
            apply_all,
        } => {
            let res = video_presets::delete_preset(&name);
            cache.reload_video_domain(&steam_path, &game_path, apply_all, None);
            match res {
                Ok(()) => emit(
                    tx,
                    ctx,
                    IoEvent::StatusOnly {
                        ok: true,
                        msg: format!("Пресет «{name}» удалён"),
                    },
                ),
                Err(msg) => emit(tx, ctx, IoEvent::StatusOnly { ok: false, msg }),
            }
        }
        DiskCmd::CreateVidFromCurrent {
            steam_path,
            game_path,
            name,
            apply_all,
        } => {
            let res = video_presets::create_from_current(&steam_path, &game_path, &name);
            cache.reload_video_domain(&steam_path, &game_path, apply_all, None);
            let status_msg = match &res {
                Ok(created) => format!("Создан пресет video.txt «{created}»"),
                Err(e) => e.clone(),
            };
            emit(
                tx,
                ctx,
                IoEvent::PresetCreatedOrImported {
                    kind: PresetKind::Video,
                    select_name: res,
                    status_msg,
                },
            );
        }
        DiskCmd::ImportVidFile {
            src,
            steam_path,
            game_path,
            apply_all,
        } => {
            let res = video_presets::import_from_file(&src);
            cache.reload_video_domain(&steam_path, &game_path, apply_all, None);
            let status_msg = match &res {
                Ok(created) => format!("Импортирован пресет «{created}»"),
                Err(e) => e.clone(),
            };
            emit(
                tx,
                ctx,
                IoEvent::PresetCreatedOrImported {
                    kind: PresetKind::Video,
                    select_name: res,
                    status_msg,
                },
            );
        }
        DiskCmd::ResetVidAutogen { settings } => {
            let res = video_presets::reset_video_for_valve_autogen(&settings);
            cache.reload_video_domain(
                Path::new(&settings.steam_path),
                Path::new(&settings.game_path),
                settings.video_apply_all_accounts,
                None,
            );
            match res {
                Ok(msg) => emit(tx, ctx, IoEvent::StatusOnly { ok: true, msg }),
                Err(msg) => emit(tx, ctx, IoEvent::StatusOnly { ok: false, msg }),
            }
        }
        DiskCmd::RefreshVidTargets {
            steam_path,
            game_path,
            apply_all,
        } => {
            cache.reload_video_domain(&steam_path, &game_path, apply_all, None);
            ctx.request_repaint();
        }
        DiskCmd::SaveProfile { name, settings } => {
            let res = tools::save_profile(&name, &settings);
            cache.reload_profiles_domain();
            match res {
                Ok(saved_name) => emit(
                    tx,
                    ctx,
                    IoEvent::StatusOnly {
                        ok: true,
                        msg: format!("Профиль «{saved_name}» сохранён"),
                    },
                ),
                Err(msg) => emit(tx, ctx, IoEvent::StatusOnly { ok: false, msg }),
            }
        }
        DiskCmd::LoadProfile { name, current } => {
            let res = tools::load_profile(&name, &current);
            match res {
                Ok(loaded) => {
                    let _ = loaded.save();
                    let sp = PathBuf::from(&loaded.steam_path);
                    let gp = PathBuf::from(&loaded.game_path);
                    watcher.update_roots(&loaded);
                    cache.reload_paths_domain(&sp, &gp);
                    cache.reload_video_domain(&sp, &gp, loaded.video_apply_all_accounts, None);
                    cache.reload_autoexec_domain(&gp, None);
                    cache.reload_gameinfo_domain(&sp, &gp, None);
                    cache.reload_addons_domain(&gp);
                    emit(
                        tx,
                        ctx,
                        IoEvent::ProfileLoaded {
                            result: Ok(Box::new(loaded)),
                            status_msg: format!("Загружен профиль «{name}»"),
                        },
                    );
                }
                Err(e) => {
                    emit(
                        tx,
                        ctx,
                        IoEvent::ProfileLoaded {
                            result: Err(e.clone()),
                            status_msg: e,
                        },
                    );
                }
            }
        }
        DiskCmd::DeleteProfile { name } => {
            let res = tools::delete_profile(&name);
            cache.reload_profiles_domain();
            match res {
                Ok(()) => emit(
                    tx,
                    ctx,
                    IoEvent::StatusOnly {
                        ok: true,
                        msg: format!("Профиль «{name}» удалён"),
                    },
                ),
                Err(msg) => emit(tx, ctx, IoEvent::StatusOnly { ok: false, msg }),
            }
        }
        DiskCmd::ExportSettings { path, settings } => {
            let res = tools::export_settings(&path, &settings);
            match res {
                Ok(()) => emit(
                    tx,
                    ctx,
                    IoEvent::StatusOnly {
                        ok: true,
                        msg: format!("Настройки экспортированы: {}", path.display()),
                    },
                ),
                Err(msg) => emit(tx, ctx, IoEvent::StatusOnly { ok: false, msg }),
            }
        }
        DiskCmd::ImportSettings { path, current } => {
            let res = tools::import_settings(&path, &current);
            match res {
                Ok(loaded) => {
                    let _ = loaded.save();
                    let sp = PathBuf::from(&loaded.steam_path);
                    let gp = PathBuf::from(&loaded.game_path);
                    watcher.update_roots(&loaded);
                    cache.reload_paths_domain(&sp, &gp);
                    cache.reload_video_domain(&sp, &gp, loaded.video_apply_all_accounts, None);
                    cache.reload_autoexec_domain(&gp, None);
                    cache.reload_gameinfo_domain(&sp, &gp, None);
                    cache.reload_addons_domain(&gp);
                    emit(
                        tx,
                        ctx,
                        IoEvent::ProfileLoaded {
                            result: Ok(Box::new(loaded)),
                            status_msg: "Настройки импортированы из JSON".to_owned(),
                        },
                    );
                }
                Err(e) => {
                    emit(
                        tx,
                        ctx,
                        IoEvent::ProfileLoaded {
                            result: Err(e.clone()),
                            status_msg: e,
                        },
                    );
                }
            }
        }
        DiskCmd::RefreshAddons { game_path } => {
            cache.reload_addons_domain(&game_path);
            emit(
                tx,
                ctx,
                IoEvent::StatusOnly {
                    ok: true,
                    msg: "Список модов в addons/ обновлён".to_owned(),
                },
            );
        }
        DiskCmd::ToggleAddonMod { path, game_path } => {
            let res = tools::toggle_addon_mod(&path);
            cache.reload_addons_domain(&game_path);
            let msg = match res {
                Ok(true) => "Мод включён".to_owned(),
                Ok(false) => "Мод отключён".to_owned(),
                Err(e) => {
                    emit(tx, ctx, IoEvent::StatusOnly { ok: false, msg: e });
                    return;
                }
            };
            emit(tx, ctx, IoEvent::StatusOnly { ok: true, msg });
        }
        DiskCmd::InstallDroppedFiles { paths, game_path } => {
            let res = tools::install_dropped_files(&paths, &game_path);
            cache.reload_addons_domain(&game_path);
            match res {
                Ok(msg) => emit(tx, ctx, IoEvent::StatusOnly { ok: true, msg }),
                Err(msg) => emit(tx, ctx, IoEvent::StatusOnly { ok: false, msg }),
            }
        }
        DiskCmd::AutoDetectPaths { mut settings, force } => {
            let (status_ok, status_msg) = auto_detect_paths_logic(&mut settings, force);
            let sp = PathBuf::from(&settings.steam_path);
            let gp = PathBuf::from(&settings.game_path);
            watcher.update_roots(&settings);
            cache.reload_paths_domain(&sp, &gp);
            cache.reload_video_domain(&sp, &gp, settings.video_apply_all_accounts, None);
            cache.reload_autoexec_domain(&gp, None);
            cache.reload_gameinfo_domain(&sp, &gp, None);
            cache.reload_addons_domain(&gp);
            emit(
                tx,
                ctx,
                IoEvent::PathsDetected {
                    settings,
                    status_ok,
                    status_msg,
                },
            );
        }
        DiskCmd::RefreshPathsState {
            steam_path,
            game_path,
            apply_all,
        } => {
            cache.reload_paths_domain(&steam_path, &game_path);
            cache.reload_video_domain(&steam_path, &game_path, apply_all, None);
            cache.reload_gameinfo_domain(&steam_path, &game_path, None);
            cache.reload_addons_domain(&game_path);
            let fake_s = Settings {
                steam_path: steam_path.display().to_string(),
                game_path: game_path.display().to_string(),
                video_apply_all_accounts: apply_all,
                ..Default::default()
            };
            watcher.update_roots(&fake_s);
            ctx.request_repaint();
        }
        DiskCmd::InspectWindowsTweaks { game_path } => {
            let tw = game_booster::inspect_windows_tweaks(&game_path);
            {
                let mut w = cache.write();
                w.win_tweaks = Some(tw);
            }
            cache.bump_revision();
            ctx.request_repaint();
        }
        DiskCmd::SetWindowsGameMode { enable, game_path } => {
            let res = game_booster::set_windows_game_mode(enable).map(|()| {
                if enable {
                    "Игровой режим Windows включён".to_owned()
                } else {
                    "Игровой режим Windows отключён".to_owned()
                }
            });
            refresh_tweaks_cache(cache, &game_path);
            emit_res(tx, ctx, res);
        }
        DiskCmd::SetDisableGameDvr { disable, game_path } => {
            let res = game_booster::set_disable_game_dvr(disable).map(|()| {
                if disable {
                    "Фоновая запись Xbox Game DVR отключена".to_owned()
                } else {
                    "Настройки Xbox Game DVR возвращены".to_owned()
                }
            });
            refresh_tweaks_cache(cache, &game_path);
            emit_res(tx, ctx, res);
        }
        DiskCmd::SetDeadlockHighPerfGpu { enable, game_path } => {
            let res = game_booster::set_deadlock_high_perf_gpu(&game_path, enable).map(|()| {
                if enable {
                    "Для deadlock.exe задана дискретная GPU (High Performance)".to_owned()
                } else {
                    "Приоритет GPU для deadlock.exe сброшен".to_owned()
                }
            });
            refresh_tweaks_cache(cache, &game_path);
            emit_res(tx, ctx, res);
        }
        DiskCmd::SetDeadlockDisableFso { disable, game_path } => {
            let res = game_booster::set_deadlock_disable_fso(&game_path, disable).map(|()| {
                if disable {
                    "Fullscreen Optimizations отключены для deadlock.exe".to_owned()
                } else {
                    "Fullscreen Optimizations возвращены к стандарту".to_owned()
                }
            });
            refresh_tweaks_cache(cache, &game_path);
            emit_res(tx, ctx, res);
        }
        DiskCmd::ApplyAllWindowsTweaks { game_path } => {
            let res = game_booster::apply_all_windows_tweaks(&game_path);
            refresh_tweaks_cache(cache, &game_path);
            emit_res(tx, ctx, res);
        }
        DiskCmd::RevertAllWindowsTweaks { game_path } => {
            let res = game_booster::revert_all_windows_tweaks(&game_path);
            refresh_tweaks_cache(cache, &game_path);
            emit_res(tx, ctx, res);
        }
        DiskCmd::SetMouseAccel { enabled } => {
            let ok = crate::pc_optimizer::set_mouse_accel(enabled);
            let actual = crate::pc_optimizer::is_mouse_accel_enabled();
            emit(
                tx,
                ctx,
                IoEvent::MouseAccelUpdated {
                    enabled: actual,
                    ok,
                },
            );
        }
        DiskCmd::SetAutostart { enable } => {
            let res = gameinfo_sync::set_autostart(enable);
            let actual = gameinfo_sync::is_autostart_enabled();
            {
                let mut w = cache.write();
                w.autostart_sync = actual;
            }
            cache.bump_revision();
            match res {
                Ok(()) => emit(
                    tx,
                    ctx,
                    IoEvent::StatusOnly {
                        ok: true,
                        msg: if enable {
                            "Фоновая автопроверка при входе в Windows включена".to_owned()
                        } else {
                            "Автопроверка при старте Windows отключена".to_owned()
                        },
                    },
                ),
                Err(msg) => emit(tx, ctx, IoEvent::StatusOnly { ok: false, msg }),
            }
        }
        DiskCmd::ToggleDesktopShortcut { create } => {
            let (ok, msg) = if create {
                match tools::create_desktop_shortcut() {
                    Ok(p) => (true, format!("Ярлык создан на Рабочем столе: {}", p.display())),
                    Err(e) => (false, e),
                }
            } else {
                match tools::remove_desktop_shortcut() {
                    Ok(()) => (true, "Ярлык с рабочего стола удалён".to_owned()),
                    Err(e) => (false, e),
                }
            };
            let actual = tools::has_desktop_shortcut();
            {
                let mut w = cache.write();
                w.has_shortcut = actual;
            }
            cache.bump_revision();
            emit(tx, ctx, IoEvent::StatusOnly { ok, msg });
        }
        DiskCmd::TogglePortableMode { enable, settings } => {
            let result = if enable {
                settings.enable_portable_mode()
            } else {
                settings.disable_portable_mode()
            };
            if result.is_ok() {
                gameinfo_presets::ensure_default_presets();
                autoexec_presets::ensure_default_presets();
                video_presets::ensure_default_presets();
                let sp = Path::new(&settings.steam_path);
                let gp = Path::new(&settings.game_path);
                watcher.update_roots(&settings);
                cache.reload_paths_domain(sp, gp);
                cache.reload_profiles_domain();
                cache.reload_autoexec_domain(gp, Some(&[]));
                cache.reload_video_domain(sp, gp, settings.video_apply_all_accounts, Some(&[]));
                cache.reload_gameinfo_domain(sp, gp, Some(&[]));
            }
            emit(tx, ctx, IoEvent::PortableToggled { enable, result });
        }
        DiskCmd::OpenDir {
            path,
            ensure_exists,
        } => {
            if ensure_exists {
                let _ = std::fs::create_dir_all(&path);
            }
            if let Err(e) = launcher::open_folder(&path) {
                emit(tx, ctx, IoEvent::StatusOnly { ok: false, msg: e });
            }
        }
        DiskCmd::PlayLaunch {
            mut settings,
            game_running,
            sandbox,
        } => {
            if !steam::is_valid_steam_dir(Path::new(&settings.steam_path))
                || !steam::is_valid_game_dir(Path::new(&settings.game_path))
            {
                let _ = auto_detect_paths_logic(&mut settings, false);
            }
            if settings.discord_rpc.enabled
                && settings.discord_rpc.auto_condebug
                && !settings.steam_path.trim().is_empty()
                && !tools::is_steam_running()
            {
                let _ = steam::patch_localconfigs_with_condebug(Path::new(&settings.steam_path));
            }
            let _ = settings.save();
            let gp = PathBuf::from(&settings.game_path);

            let console_log_bytes = match prepare_launch_configs(&settings, game_running, cache) {
                Ok(bytes) => bytes,
                Err(e) => {
                    emit(
                        tx,
                        ctx,
                        IoEvent::PlayCompleted {
                            result: Err(e),
                            console_log_bytes: game_booster::console_log_size(&gp),
                            updated_settings: settings,
                        },
                    );
                    return;
                }
            };
            let res = if sandbox {
                launcher::launch_with_extra(&settings, &["+map", "street_test"])
                    .map(|_| "Запуск Deadlock на полигоне (Sandbox)…".to_owned())
            } else {
                launcher::launch(&settings)
            };
            if res.is_ok() && settings.ram_trim_on_minimize {
                game_booster::trim_memory();
            }
            emit(
                tx,
                ctx,
                IoEvent::PlayCompleted {
                    result: res,
                    console_log_bytes,
                    updated_settings: settings,
                },
            );
        }
        DiskCmd::Shutdown => {}
    }
}
