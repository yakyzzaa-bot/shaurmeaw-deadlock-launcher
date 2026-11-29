//! Обработка событий фонового `IoWorker` и синхронизация состояния из `SharedAppCache`.

use super::*;

impl LauncherApp {
    pub(super) fn sync_from_cache_if_changed(&mut self) {
        let cur_rev = self.cache.revision();
        if cur_rev == self.applied_cache_rev {
            return;
        }
        let r = self.cache.read();
        self.gi_presets.clone_from(&r.gi_presets);
        self.gi_backups.clone_from(&r.gi_backups);
        self.ae_presets.clone_from(&r.ae_presets);
        self.vid_presets.clone_from(&r.vid_presets);
        self.profiles.clone_from(&r.profiles);
        self.addon_mods.clone_from(&r.addon_mods);
        self.addon_hashes.clone_from(&r.addon_hashes);
        self.dmm_conflicts = r.dmm_conflicts;
        self.vid_targets.clone_from(&r.vid_targets);
        self.gi_status = r.gi_status.clone();
        self.has_vanilla_bak = r.has_vanilla_bak;
        self.has_autoexec_bak = r.has_autoexec_bak;
        self.paths_steam_ok = r.paths_steam_ok;
        self.paths_game_ok = r.paths_game_ok;
        self.is_portable = r.is_portable;
        self.cached_app_dir.clone_from(&r.cached_app_dir);
        self.cached_settings_file.clone_from(&r.cached_settings_file);
        self.autostart_sync = r.autostart_sync;
        self.has_shortcut = r.has_shortcut;
        self.cached_console_log_bytes = r.console_log_bytes;
        self.cached_win_tweaks = r.win_tweaks;
        self.cache_stats = r.cache_stats.clone();

        if r.hydrated {
            if !self.gi_editor_dirty {
                if let Some(txt) = r.gi_texts.get(&self.selected_gi_preset) {
                    if txt != &self.gi_editor_text {
                        self.gi_editor_text.clone_from(txt);
                        self.editor_ui.text_rev = self.editor_ui.text_rev.wrapping_add(1);
                    }
                }
            }
            if !self.ae_editor_dirty && self.selected_ae_preset != MODE_BUILDER {
                if let Some(txt) = r.ae_texts.get(&self.selected_ae_preset) {
                    if txt != &self.ae_editor_text {
                        self.ae_editor_text.clone_from(txt);
                        self.editor_ui.text_rev = self.editor_ui.text_rev.wrapping_add(1);
                    }
                }
            }
            if !self.vid_editor_dirty {
                if let Some(txt) = r.vid_texts.get(&self.selected_vid_preset) {
                    if txt != &self.vid_editor_text {
                        self.vid_editor_text.clone_from(txt);
                        self.editor_ui.text_rev = self.editor_ui.text_rev.wrapping_add(1);
                    }
                }
            }
        }
        drop(r);
        self.applied_cache_rev = cur_rev;
    }

    pub(super) fn poll_io_events(&mut self) -> bool {
        let mut events = Vec::new();
        if let Some(ref w) = self.io_worker {
            while let Some(ev) = w.try_recv() {
                events.push(ev);
            }
        }
        let had_events = !events.is_empty();
        for ev in events {
            self.handle_io_event(ev);
        }
        had_events
    }

    fn handle_io_event(&mut self, ev: IoEvent) {
        match ev {
            IoEvent::StartupHydrated(payload) => {
                let crate::app_cache::StartupHydratedPayload {
                    settings,
                    selected_gi_preset,
                    gi_text,
                    selected_ae_preset,
                    ae_text,
                    selected_vid_preset,
                    vid_text,
                    status_ok,
                    status_msg,
                    patch_banner,
                } = *payload;
                if self.s == self.saved {
                    self.s = *settings;
                    self.saved = self.s.clone();
                    self.refresh_cached_previews();
                    self.previews_synced = true;
                } else {
                    if !steam::is_valid_steam_dir(Path::new(&self.s.steam_path)) {
                        self.s.steam_path = settings.steam_path;
                    }
                    if !steam::is_valid_game_dir(Path::new(&self.s.game_path)) {
                        self.s.game_path = settings.game_path;
                    }
                }
                self.sync_from_cache_if_changed();
                if should_apply_hydrated_preset(self.gi_editor_dirty, self.user_picked_gi_preset) {
                    self.selected_gi_preset = selected_gi_preset;
                    self.gi_editor_text = gi_text;
                }
                if should_apply_hydrated_preset(self.ae_editor_dirty, self.user_picked_ae_preset) {
                    self.selected_ae_preset = selected_ae_preset;
                    self.ae_editor_text = ae_text;
                }
                if should_apply_hydrated_preset(self.vid_editor_dirty, self.user_picked_vid_preset) {
                    self.selected_vid_preset = selected_vid_preset;
                    self.vid_editor_text = vid_text;
                }
                if let Some(banner) = patch_banner {
                    self.patch_banner = Some(banner);
                }
                if self.midnight_easter_until.is_none() {
                    self.set_status(status_ok, status_msg);
                } else {
                    self.easter_prev_status = Some((status_ok, status_msg));
                }
            }
            IoEvent::SettingsSaved(res) => {
                self.saving_settings_snapshot = None;
                match res {
                    Ok(saved_s) => {
                        self.saved = *saved_s;
                        self.pending_save_since = None;
                    }
                    Err(e) => {
                        self.pending_save_since = None;
                        self.sfx(UiSound::Error);
                        self.set_status(false, format!("Не удалось сохранить настройки: {e}"));
                    }
                }
            }
            IoEvent::PresetTextLoaded { kind, name, result } => match result {
                Ok(text) => {
                    match kind {
                        PresetKind::GameInfo => {
                            if self.selected_gi_preset == name && !self.gi_editor_dirty {
                                self.gi_editor_text = text;
                                self.editor_ui.text_rev = self.editor_ui.text_rev.wrapping_add(1);
                            }
                        }
                        PresetKind::Autoexec => {
                            if self.selected_ae_preset == name && !self.ae_editor_dirty {
                                self.ae_editor_text = text;
                                self.editor_ui.text_rev = self.editor_ui.text_rev.wrapping_add(1);
                            }
                        }
                        PresetKind::Video => {
                            if self.selected_vid_preset == name && !self.vid_editor_dirty {
                                self.vid_editor_text = text;
                                self.editor_ui.text_rev = self.editor_ui.text_rev.wrapping_add(1);
                            }
                        }
                    }
                }
                Err(e) => {
                    self.sfx(UiSound::Error);
                    self.set_status(false, e);
                }
            },
            IoEvent::PresetSaved {
                kind,
                name,
                and_apply,
                result,
            } => match result {
                Ok(()) => {
                    match kind {
                        PresetKind::GameInfo if self.selected_gi_preset == name => {
                            self.gi_editor_dirty = false;
                        }
                        PresetKind::Autoexec if self.selected_ae_preset == name => {
                            self.ae_editor_dirty = false;
                        }
                        PresetKind::Video if self.selected_vid_preset == name => {
                            self.vid_editor_dirty = false;
                        }
                        _ => {}
                    }
                    self.sync_from_cache_if_changed();
                    if !and_apply {
                        self.sfx(UiSound::Success);
                        self.set_status(true, format!("Изменения в «{name}» сохранены"));
                    }
                }
                Err(e) => {
                    self.sfx(UiSound::Error);
                    self.set_status(false, e);
                }
            },
            IoEvent::PresetCreatedOrImported {
                kind,
                select_name,
                status_msg,
            } => {
                self.sync_from_cache_if_changed();
                match select_name {
                    Ok(created) => {
                        match kind {
                            PresetKind::GameInfo => {
                                self.new_gi_preset_name.clear();
                                self.new_preset_modal_open = false;
                                self.select_gi_preset(&created);
                            }
                            PresetKind::Autoexec => {
                                self.new_ae_preset_name.clear();
                                self.new_cfg_modal = None;
                                self.select_ae_preset(&created);
                            }
                            PresetKind::Video => {
                                self.new_vid_preset_name.clear();
                                self.new_cfg_modal = None;
                                self.select_vid_preset(&created);
                            }
                        }
                        self.sfx(UiSound::Success);
                        self.set_status(true, status_msg);
                    }
                    Err(e) => {
                        self.sfx(UiSound::Error);
                        self.set_status(false, e);
                    }
                }
            }
            IoEvent::GiPresetApplied { name, result } => {
                self.sync_from_cache_if_changed();
                match result {
                    Ok(msg) => {
                        self.s.gameinfo.active_preset = name;
                        self.sfx(UiSound::Success);
                        self.set_status(true, msg);
                    }
                    Err(e) => {
                        self.sfx(UiSound::Error);
                        self.set_status(false, e);
                    }
                }
            }
            IoEvent::GiPresetDeleted { deleted, result } => {
                self.sync_from_cache_if_changed();
                match result {
                    Ok(()) => {
                        if self.s.gameinfo.active_preset == deleted {
                            if let Some(first) = self.gi_presets.first() {
                                self.s.gameinfo.active_preset = first.name.clone();
                            }
                        }
                        if let Some(first) = self.gi_presets.first().map(|p| p.name.clone()) {
                            self.select_gi_preset(&first);
                        }
                        self.set_status(true, format!("Пресет «{deleted}» удалён"));
                    }
                    Err(e) => {
                        self.sfx(UiSound::Error);
                        self.set_status(false, e);
                    }
                }
            }
            IoEvent::GiPresetRenamed { old_name, result } => {
                self.sync_from_cache_if_changed();
                match result {
                    Ok(renamed) => {
                        if self.s.gameinfo.active_preset == old_name {
                            self.s.gameinfo.active_preset = renamed.clone();
                        }
                        self.rename_modal_target = None;
                        self.select_gi_preset(&renamed);
                        self.sfx(UiSound::Success);
                        self.set_status(true, format!("Пресет переименован в «{renamed}»"));
                    }
                    Err(e) => {
                        self.sfx(UiSound::Error);
                        self.set_status(false, e);
                    }
                }
            }
            IoEvent::GiPatchChecked { explicit, report } => {
                self.sync_from_cache_if_changed();
                match report {
                    Ok(Some(rep)) => {
                        if rep.is_patch_adaptation {
                            self.patch_banner = Some(rep.message.clone());
                        }
                        self.sfx(UiSound::Success);
                        self.set_status(true, rep.message);
                    }
                    Ok(None) if explicit => {
                        if let SyncStatus::UpToDate { active_preset, .. } = &self.gi_status {
                            self.set_status(
                                true,
                                format!("Пресет «{active_preset}» полностью актуален"),
                            );
                        }
                    }
                    Ok(None) => {}
                    Err(e) => {
                        self.sfx(UiSound::Error);
                        self.set_status(false, e);
                    }
                }
            }
            IoEvent::AePresetApplied { name, result } => {
                self.sync_from_cache_if_changed();
                match result {
                    Ok(p) => {
                        self.s.autoexec_preset = name;
                        self.sfx(UiSound::Success);
                        self.set_status(true, format!("autoexec.cfg записан: {}", p.display()));
                    }
                    Err(e) => {
                        self.sfx(UiSound::Error);
                        self.set_status(false, e);
                    }
                }
            }
            IoEvent::VidPresetApplied { name, result } => {
                self.sync_from_cache_if_changed();
                match result {
                    Ok(msg) => {
                        self.s.video_preset = name;
                        self.sfx(UiSound::Success);
                        self.set_status(true, msg);
                    }
                    Err(e) => {
                        self.sfx(UiSound::Error);
                        self.set_status(false, e);
                    }
                }
            }
            IoEvent::ProfileLoaded { result, status_msg } => {
                self.sync_from_cache_if_changed();
                match result {
                    Ok(loaded) => {
                        self.s = *loaded;
                        self.saved = self.s.clone();
                        self.pending_save_since = None;
                        self.refresh_cached_previews();
                        self.previews_synced = true;
                        if !self.gi_editor_dirty {
                            let target = self.s.gameinfo.active_preset.clone();
                            self.select_gi_preset(&target);
                        }
                        if !self.ae_editor_dirty {
                            let target = self.s.autoexec_preset.clone();
                            self.select_ae_preset(&target);
                        }
                        if !self.vid_editor_dirty {
                            let target = self.s.video_preset.clone();
                            self.select_vid_preset(&target);
                        }
                        self.sfx(UiSound::Success);
                        self.set_status(true, status_msg);
                    }
                    Err(e) => {
                        self.sfx(UiSound::Error);
                        self.set_status(false, e);
                    }
                }
            }
            IoEvent::ResetToValveCompleted {
                ok,
                msg,
                gi_ok,
                ae_ok,
                vid_ok,
            } => {
                self.heavy_busy = false;
                self.heavy_busy_label = None;
                self.sync_from_cache_if_changed();
                if gi_ok {
                    self.s.gameinfo.active_preset = gameinfo_presets::DEFAULT_PRESET_VALVE.to_owned();
                    if !self.gi_editor_dirty {
                        self.select_gi_preset(gameinfo_presets::DEFAULT_PRESET_VALVE);
                    }
                }
                if ae_ok {
                    self.s.autoexec_preset = autoexec_presets::PRESET_VALVE.to_owned();
                    self.s.write_autoexec_on_launch = false;
                    self.s.exec_autoexec = false;
                    if !self.ae_editor_dirty {
                        self.select_ae_preset(autoexec_presets::PRESET_VALVE);
                    }
                }
                if vid_ok {
                    self.s.write_video_on_launch = false;
                }
                if ok {
                    self.patch_banner = None;
                    if let Some(ref m) = self.monitor {
                        m.wake_now();
                    }
                    self.sfx(UiSound::Success);
                } else {
                    self.sfx(UiSound::Error);
                }
                self.set_status(ok, msg);
            }
            IoEvent::PathsDetected {
                settings,
                status_ok,
                status_msg,
            } => {
                self.s.steam_path = settings.steam_path;
                self.s.game_path = settings.game_path;
                self.sync_from_cache_if_changed();
                self.set_status(status_ok, status_msg);
            }
            IoEvent::PortableToggled { enable, result } => {
                self.sync_from_cache_if_changed();
                match result {
                    Ok(dir) => {
                        if !self.ae_editor_dirty {
                            let name = self.selected_ae_preset.clone();
                            self.select_ae_preset(&name);
                        }
                        if !self.vid_editor_dirty {
                            let name = self.selected_vid_preset.clone();
                            self.select_vid_preset(&name);
                        }
                        if !self.gi_editor_dirty {
                            let name = self.selected_gi_preset.clone();
                            self.select_gi_preset(&name);
                        }
                        self.saved = self.s.clone();
                        self.pending_save_since = None;
                        let msg = if enable {
                            format!("Портативный режим включён: {}", dir.display())
                        } else {
                            format!("Данные перенесены в %APPDATA%: {}", dir.display())
                        };
                        self.sfx(UiSound::Success);
                        self.set_status(true, msg);
                    }
                    Err(e) => {
                        self.sfx(UiSound::Error);
                        self.set_status(false, e);
                    }
                }
            }
            IoEvent::PlayCompleted {
                result,
                console_log_bytes,
                updated_settings,
            } => {
                self.sync_from_cache_if_changed();
                self.cached_console_log_bytes = console_log_bytes;
                if !steam::is_valid_steam_dir(Path::new(&self.s.steam_path))
                    && !updated_settings.steam_path.is_empty()
                {
                    self.s.steam_path = updated_settings.steam_path.clone();
                }
                if !steam::is_valid_game_dir(Path::new(&self.s.game_path))
                    && !updated_settings.game_path.is_empty()
                {
                    self.s.game_path = updated_settings.game_path.clone();
                }
                self.saved = *updated_settings;
                self.pending_save_since = None;
                match result {
                    Ok(msg) => {
                        self.set_status(true, msg);
                        if let Some(ref m) = self.monitor {
                            m.wake_now();
                        }
                        if self.s.ram_trim_on_minimize {
                            self.cached_ram_bytes = game_booster::current_working_set_bytes();
                        }
                    }
                    Err(e) => {
                        self.sfx(UiSound::Error);
                        self.set_status(false, e);
                    }
                }
            }
            IoEvent::StatusOnly { ok, msg } => {
                self.sync_from_cache_if_changed();
                if !ok {
                    self.sfx(UiSound::Error);
                }
                self.set_status(ok, msg);
            }
            IoEvent::CacheScanned => {
                self.cache_scanning = false;
                self.sync_from_cache_if_changed();
            }
            IoEvent::HeavyFinished {
                ok,
                msg,
                select_gi,
                gi_text,
                clear_url_inputs,
                refresh_valve_editor,
            } => {
                self.heavy_busy = false;
                self.heavy_busy_label = None;
                self.sync_from_cache_if_changed();
                if clear_url_inputs && ok {
                    self.url_gi_input.clear();
                    self.url_gi_name.clear();
                    self.new_preset_modal_open = false;
                }
                if let Some(name) = select_gi {
                    self.selected_gi_preset = name;
                    if let Some(txt) = gi_text {
                        self.gi_editor_text = txt;
                        self.gi_editor_dirty = false;
                    }
                } else if refresh_valve_editor
                    && self.selected_gi_preset == gameinfo_presets::DEFAULT_PRESET_VALVE
                    && !self.gi_editor_dirty
                {
                    if let Some(txt) = gi_text {
                        self.gi_editor_text = txt;
                    }
                }
                if ok {
                    if let Some(ref m) = self.monitor {
                        m.wake_now();
                    }
                    self.sfx(UiSound::Success);
                } else {
                    self.sfx(UiSound::Error);
                }
                self.set_status(ok, msg);
            }
            IoEvent::ManualOptimized {
                before_ram,
                console_log_bytes,
                parts,
            } => {
                self.heavy_busy = false;
                self.heavy_busy_label = None;
                self.sync_from_cache_if_changed();
                game_booster::trim_memory();
                let after_ram = game_booster::current_working_set_bytes();
                self.cached_ram_bytes = after_ram;
                self.cached_console_log_bytes = console_log_bytes;
                self.last_telemetry_at = Some(Instant::now());

                let ram_note = format!(
                    "Память: {} → {}",
                    game_booster::format_ram_mb(before_ram),
                    game_booster::format_ram_mb(after_ram)
                );
                self.sfx(UiSound::Success);
                if parts.is_empty() {
                    self.set_status(true, format!("Оптимизация завершена ({ram_note})"));
                } else {
                    self.set_status(true, format!("{ram_note} • {}", parts.join(" • ")));
                }
            }
            IoEvent::AddonsHashed { ok, msg } => {
                self.hashing_addons = false;
                self.sync_from_cache_if_changed();
                if ok {
                    self.sfx(UiSound::Success);
                } else {
                    self.sfx(UiSound::Error);
                }
                self.set_status(ok, msg);
            }
            IoEvent::MouseAccelUpdated { enabled, ok } => {
                self.cached_mouse_accel = enabled;
                if ok {
                    self.sfx(UiSound::Success);
                    self.set_status(
                        true,
                        if enabled {
                            "Ускорение мыши Windows включено".to_owned()
                        } else {
                            "Ускорение мыши Windows отключено (1:1 ввод)".to_owned()
                        },
                    );
                } else {
                    self.sfx(UiSound::Error);
                    self.set_status(false, "Не удалось изменить параметры мыши Windows");
                }
            }
            IoEvent::PcJunkScanned { bytes } => {
                self.junk_scanning = false;
                self.cached_junk_bytes = Some(bytes);
            }
            IoEvent::PcOptimized {
                summary,
                remaining_junk_bytes,
            } => {
                self.heavy_busy = false;
                self.heavy_busy_label = None;
                self.junk_scanning = false;
                self.cached_junk_bytes = Some(remaining_junk_bytes);
                self.cached_ram_bytes = game_booster::current_working_set_bytes();
                self.cached_mem_stats = pc_optimizer::get_memory_stats();
                self.last_pc_stats_at = Some(Instant::now());
                self.pc_opt_last_result = Some(summary.clone());
                self.sync_from_cache_if_changed();
                self.sfx(UiSound::Success);
                self.set_status(true, summary);
            }
        }
    }
}

pub(super) fn should_apply_hydrated_preset(dirty: bool, user_picked: bool) -> bool {
    !dirty && !user_picked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_startup_hydrated_does_not_overwrite_user_picked_preset() {
        assert!(should_apply_hydrated_preset(false, false));
        assert!(!should_apply_hydrated_preset(true, false));
        assert!(
            !should_apply_hydrated_preset(false, true),
            "пользователь уже выбрал пресет до завершения гидратации"
        );
    }
}
