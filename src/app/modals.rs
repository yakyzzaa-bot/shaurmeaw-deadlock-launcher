//! Модальные диалоги создания/переименования пресетов, твиков `gameinfo.gi` и таймеров карты.

use super::*;

impl LauncherApp {
    // ============================================================ Модальные окна

    fn any_modal_open(&self) -> bool {
        self.code_modal.is_some()
            || self.new_preset_modal_open
            || self.new_cfg_modal.is_some()
            || self.rename_modal_target.is_some()
            || self.gi_tweaks_modal_open
            || self.map_timers_modal_open
    }

    pub(super) fn close_code_modal(&mut self) {
        self.code_modal = None;
        self.editor_ui.pending_dirty_nav = None;
        self.editor_ui.shrink_caches();
    }

    fn close_top_modal(&mut self) {
        if self.code_modal.is_some() {
            self.close_code_modal();
        } else if self.rename_modal_target.is_some() {
            self.rename_modal_target = None;
        } else if self.new_preset_modal_open {
            self.new_preset_modal_open = false;
        } else if self.new_cfg_modal.is_some() {
            self.new_cfg_modal = None;
        } else if self.gi_tweaks_modal_open {
            self.gi_tweaks_modal_open = false;
        } else if self.map_timers_modal_open {
            self.map_timers_modal_open = false;
        }
    }

    pub(super) fn ui_modals(&mut self, ctx: &egui::Context) {
        if !self.any_modal_open() {
            return;
        }
        let pal = self.palette();

        // Затемняющая подложка под модальными окнами
        let screen_rect = ctx.screen_rect();
        egui::Area::new(egui::Id::new("modal_backdrop"))
            .order(egui::Order::Middle)
            .fixed_pos(screen_rect.min)
            .show(ctx, |ui| {
                let (r, _) = ui.allocate_exact_size(screen_rect.size(), egui::Sense::click());
                ui.painter().rect_filled(
                    r,
                    0.0,
                    Color32::from_rgba_unmultiplied(0x0B, 0x0C, 0x0E, 175),
                );
            });

        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            if self.code_modal.is_some() && !self.editor_ui.search_query.is_empty() {
                self.editor_ui.search_query.clear();
                self.editor_ui.cached_matches.clear();
                self.editor_ui.match_key = None;
                self.editor_ui.active_match = 0;
                return;
            }
            self.close_top_modal();
            return;
        }

        if let Some(kind) = self.code_modal {
            self.ui_modal_code_editor(ctx, kind, &pal);
        }
        if self.new_preset_modal_open {
            self.ui_modal_new_preset(ctx, &pal);
        }
        if let Some(sub) = self.new_cfg_modal {
            self.ui_modal_new_config(ctx, sub, &pal);
        }
        if let Some(target) = self.rename_modal_target.clone() {
            self.ui_modal_rename_preset(ctx, target, &pal);
        }
        if self.gi_tweaks_modal_open {
            self.ui_modal_gi_tweaks(ctx, &pal);
        }
        if self.map_timers_modal_open {
            self.ui_modal_map_timers(ctx, &pal);
        }
    }

    fn ui_modal_new_preset(&mut self, ctx: &egui::Context, pal: &Palette) {
        let mut open = true;
        let game = PathBuf::from(&self.s.game_path);
        let steam_path = PathBuf::from(&self.s.steam_path);
        let bg_busy = self.is_bg_busy();

        egui::Window::new("Новый пресет")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .default_width(470.0)
            .frame(
                egui::Frame::window(&ctx.style())
                    .fill(theme::BG_SLATE)
                    .stroke(egui::Stroke::new(1.2_f32, pal.accent))
                    .inner_margin(egui::Margin::same(16)),
            )
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for (idx, lbl) in [
                        (0u8, "Из текущей игры"),
                        (1, "Файл с ПК"),
                        (2, "По ссылке"),
                    ] {
                        if theme::deco_chip(ui, self.new_preset_tab == idx, lbl, pal).clicked() {
                            self.new_preset_tab = idx;
                        }
                    }
                });
                ui.add_space(12.0);

                match self.new_preset_tab {
                    0 => {
                        ui.label("Сохранить текущий файл gameinfo.gi из папки Deadlock как новый пресет:");
                        ui.add_space(6.0);
                        ui.add(
                            egui::TextEdit::singleline(&mut self.new_gi_preset_name)
                                .hint_text("Например: Мой конфиг")
                                .desired_width(ui.available_width()),
                        );
                        ui.add_space(12.0);
                        if theme::brass_primary_button(
                            ui,
                            Some(Icon::Plus),
                            "Создать",
                            egui::vec2(140.0, 32.0),
                            true,
                            pal,
                        )
                        .clicked()
                        {
                            self.send_disk(DiskCmd::CreateGiFromCurrent {
                                game_path: game.clone(),
                                steam_path: steam_path.clone(),
                                name: self.new_gi_preset_name.clone(),
                            });
                        }
                    }
                    1 => {
                        ui.label("Выберите готовый файл .gi или .txt на компьютере:");
                        ui.add_space(12.0);
                        if theme::brass_primary_button(
                            ui,
                            Some(Icon::Import),
                            "Выбрать файл…",
                            egui::vec2(170.0, 32.0),
                            true,
                            pal,
                        )
                        .clicked()
                        {
                            if let Some(path) = rfd::FileDialog::new()
                                .add_filter("GameInfo", &["gi", "txt"])
                                .pick_file()
                            {
                                self.send_disk(DiskCmd::ImportGiFile {
                                    src: path,
                                    steam_path: steam_path.clone(),
                                    game_path: game.clone(),
                                });
                            }
                        }
                    }
                    _ => {
                        ui.label("Прямая ссылка на конфиг (например, GitHub Gist Raw):");
                        ui.add_space(6.0);
                        ui.add(
                            egui::TextEdit::singleline(&mut self.url_gi_input)
                                .hint_text("https://gist.githubusercontent.com/.../raw/gameinfo.gi")
                                .desired_width(ui.available_width()),
                        );
                        ui.add_space(8.0);
                        ui.label("Название (необязательно):");
                        ui.add_space(4.0);
                        ui.add(
                            egui::TextEdit::singleline(&mut self.url_gi_name)
                                .hint_text("Конфиг друга")
                                .desired_width(ui.available_width()),
                        );
                        ui.add_space(12.0);
                        if theme::brass_primary_button(
                            ui,
                            Some(Icon::Globe),
                            "Скачать и добавить",
                            egui::vec2(190.0, 32.0),
                            !bg_busy,
                            pal,
                        )
                        .clicked()
                        {
                            let url = self.url_gi_input.clone();
                            let name = self.url_gi_name.clone();
                            self.send_heavy(
                                "Загрузка пресета по ссылке",
                                HeavyCmd::ImportGiUrl {
                                    url,
                                    name,
                                    steam_path,
                                    game_path: game,
                                },
                            );
                        }
                    }
                }
            });

        if !open {
            self.new_preset_modal_open = false;
        }
    }

    fn ui_modal_new_config(&mut self, ctx: &egui::Context, sub: ConfigSubTab, pal: &Palette) {
        let mut open = true;
        let game = PathBuf::from(&self.s.game_path);
        let steam_path = PathBuf::from(&self.s.steam_path);
        let title = match sub {
            ConfigSubTab::Autoexec => "Новый профиль autoexec.cfg",
            ConfigSubTab::Video => "Новый профиль video.txt",
        };

        egui::Window::new(title)
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .default_width(450.0)
            .frame(
                egui::Frame::window(&ctx.style())
                    .fill(theme::BG_SLATE)
                    .stroke(egui::Stroke::new(1.2_f32, pal.accent))
                    .inner_margin(egui::Margin::same(16)),
            )
            .show(ctx, |ui| {
                match sub {
                    ConfigSubTab::Autoexec => {
                        ui.label("Сохранить текущий autoexec.cfg из папки игры как новый профиль:");
                        ui.add_space(6.0);
                        ui.add(
                            egui::TextEdit::singleline(&mut self.new_ae_preset_name)
                                .hint_text("Например: Мой autoexec")
                                .desired_width(ui.available_width()),
                        );
                        ui.add_space(10.0);
                        if theme::brass_primary_button(
                            ui,
                            Some(Icon::Plus),
                            "Сохранить из текущей игры",
                            egui::vec2(230.0, 32.0),
                            true,
                            pal,
                        )
                        .clicked()
                        {
                            self.sfx(UiSound::Click);
                            self.send_disk(DiskCmd::CreateAeFromCurrent {
                                game_path: game.clone(),
                                name: self.new_ae_preset_name.clone(),
                            });
                        }

                        ui.add_space(12.0);
                        ui.separator();
                        ui.add_space(10.0);
                        ui.label("Или загрузите готовый файл .cfg / .txt с компьютера:");
                        ui.add_space(8.0);
                        if theme::brass_secondary_button(
                            ui,
                            Some(Icon::Import),
                            "Импортировать файл с ПК (.cfg / .txt)…",
                            egui::vec2(ui.available_width(), 32.0),
                            true,
                            pal,
                        )
                        .clicked()
                        {
                            self.sfx(UiSound::Click);
                            if let Some(path) = rfd::FileDialog::new()
                                .add_filter("Config", &["cfg", "txt"])
                                .pick_file()
                            {
                                self.send_disk(DiskCmd::ImportAeFile {
                                    src: path,
                                    game_path: game,
                                });
                            }
                        }
                    }
                    ConfigSubTab::Video => {
                        ui.label("Сохранить текущий video.txt игры как новый профиль графики:");
                        ui.add_space(6.0);
                        ui.add(
                            egui::TextEdit::singleline(&mut self.new_vid_preset_name)
                                .hint_text("Например: Мой video.txt")
                                .desired_width(ui.available_width()),
                        );
                        ui.add_space(10.0);
                        if theme::brass_primary_button(
                            ui,
                            Some(Icon::Plus),
                            "Сохранить из текущей игры",
                            egui::vec2(230.0, 32.0),
                            true,
                            pal,
                        )
                        .clicked()
                        {
                            self.sfx(UiSound::Click);
                            self.send_disk(DiskCmd::CreateVidFromCurrent {
                                steam_path: steam_path.clone(),
                                game_path: game.clone(),
                                name: self.new_vid_preset_name.clone(),
                                apply_all: self.s.video_apply_all_accounts,
                            });
                        }

                        ui.add_space(12.0);
                        ui.separator();
                        ui.add_space(10.0);
                        ui.label("Или загрузите готовый файл video.txt с компьютера:");
                        ui.add_space(8.0);
                        if theme::brass_secondary_button(
                            ui,
                            Some(Icon::Import),
                            "Импортировать файл с ПК (.cfg / .txt)…",
                            egui::vec2(ui.available_width(), 32.0),
                            true,
                            pal,
                        )
                        .clicked()
                        {
                            self.sfx(UiSound::Click);
                            if let Some(path) = rfd::FileDialog::new()
                                .add_filter("Video config", &["txt", "cfg"])
                                .pick_file()
                            {
                                self.send_disk(DiskCmd::ImportVidFile {
                                    src: path,
                                    steam_path,
                                    game_path: game,
                                    apply_all: self.s.video_apply_all_accounts,
                                });
                            }
                        }
                    }
                }
            });

        if !open {
            self.new_cfg_modal = None;
        }
    }

    fn ui_modal_rename_preset(&mut self, ctx: &egui::Context, old_name: String, pal: &Palette) {
        let mut open = true;
        let game = PathBuf::from(&self.s.game_path);
        let steam_path = PathBuf::from(&self.s.steam_path);

        egui::Window::new("Переименовать пресет")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .default_width(380.0)
            .frame(
                egui::Frame::window(&ctx.style())
                    .fill(theme::BG_SLATE)
                    .stroke(egui::Stroke::new(1.2_f32, pal.accent))
                    .inner_margin(egui::Margin::same(16)),
            )
            .show(ctx, |ui| {
                ui.label(RichText::new("Новое название:").color(theme::TEXT_CREAM));
                ui.add_space(6.0);
                ui.add(
                    egui::TextEdit::singleline(&mut self.rename_gi_name)
                        .desired_width(ui.available_width()),
                );
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if theme::brass_primary_button(
                        ui,
                        Some(Icon::Check),
                        "Сохранить",
                        egui::vec2(130.0, 30.0),
                        true,
                        pal,
                    )
                    .clicked()
                    {
                        self.send_disk(DiskCmd::RenameGiPreset {
                            old_name: old_name.clone(),
                            new_name: self.rename_gi_name.clone(),
                            steam_path,
                            game_path: game,
                        });
                    }
                    if theme::brass_secondary_button(
                        ui,
                        None,
                        "Отмена",
                        egui::vec2(100.0, 30.0),
                        true,
                        pal,
                    )
                    .clicked()
                    {
                        self.rename_modal_target = None;
                    }
                });
            });

        if !open {
            self.rename_modal_target = None;
        }
    }

    fn ui_modal_gi_tweaks(&mut self, ctx: &egui::Context, pal: &Palette) {
        let mut open = true;
        let game = PathBuf::from(&self.s.game_path);
        let steam_path = PathBuf::from(&self.s.steam_path);
        let bg_busy = self.is_bg_busy();

        egui::Window::new("Твики профиля и резервные копии")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .default_width(540.0)
            .frame(
                egui::Frame::window(&ctx.style())
                    .fill(theme::BG_SLATE)
                    .stroke(egui::Stroke::new(1.2_f32, pal.accent))
                    .inner_margin(egui::Margin::same(16)),
            )
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label("Угол обзора (FOV):");
                    for fov in FovPreset::ALL {
                        if theme::deco_chip(ui, self.s.gameinfo.fov_preset == fov, fov.label(), pal)
                            .clicked()
                        {
                            self.s.gameinfo.fov_preset = fov;
                        }
                    }
                });

                ui.add_space(8.0);
                ui.checkbox(
                    &mut self.s.gameinfo.hide_hp_names,
                    "Скрыть имена над полосками здоровья",
                );
                ui.checkbox(
                    &mut self.s.gameinfo.bright_outlines,
                    "Яркая обводка героев",
                );
                ui.checkbox(
                    &mut self.s.gameinfo.no_flash_lights,
                    "Убрать вспышки выстрелов и свечение эффектов",
                );
                ui.checkbox(
                    &mut self.s.gameinfo.no_camera_shake,
                    "Убрать покачивание камеры и тряску в бою",
                );
                ui.checkbox(
                    &mut self.s.gameinfo.cpu_threads_boost,
                    "Ускорение обработки анимаций и шейдеров на CPU",
                );

                ui.add_space(8.0);
                egui::CollapsingHeader::new("Тонкие параметры изображения")
                    .id_salt("modal_gi_sliders")
                    .default_open(false)
                    .show(ui, |ui| {
                        let gi = &mut self.s.gameinfo;
                        ui.checkbox(&mut gi.use_quick_tweaks, "Использовать значения ниже поверх пресета");
                        ui.add_enabled_ui(gi.use_quick_tweaks, |ui| {
                            ui.horizontal(|ui| {
                                ui.label("Соотношение FOV:");
                                ui.add(
                                    egui::Slider::new(&mut gi.fov_aspect_ratio, 1.20..=3.50)
                                        .fixed_decimals(2),
                                );
                            });
                            ui.horizontal(|ui| {
                                ui.label("Яркость (гамма):");
                                ui.add(
                                    egui::Slider::new(&mut gi.gamma, 0.80..=2.60)
                                        .fixed_decimals(2),
                                );
                            });
                            ui.horizontal(|ui| {
                                ui.label("Память текстур (МБ):");
                                ui.add(egui::Slider::new(&mut gi.texture_pool_mb, 128..=2048));
                            });
                            ui.horizontal(|ui| {
                                ui.label("Упрощение текстур:");
                                ui.add(egui::Slider::new(&mut gi.texture_mip_bias, 0..=16));
                            });
                            ui.checkbox(&mut gi.shadows_enabled, "Динамические тени");
                        });
                    });

                ui.add_space(10.0);
                ui.horizontal_wrapped(|ui| {
                    if theme::brass_primary_button(
                        ui,
                        Some(Icon::Check),
                        "Применить к профилю",
                        egui::vec2(190.0, 32.0),
                        !self.s.gameinfo.active_preset.trim().is_empty(),
                        pal,
                    )
                    .clicked()
                    {
                        let target = self.s.gameinfo.active_preset.clone();
                        self.apply_gi_preset(&target);
                    }
                    if theme::brass_secondary_button(
                        ui,
                        Some(Icon::Refresh),
                        "Проверить патч",
                        egui::vec2(0.0, 32.0),
                        true,
                        pal,
                    )
                    .clicked()
                    {
                        self.check_gi_patch_now();
                    }
                });

                ui.add_space(10.0);
                ui.separator();
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    if theme::brass_secondary_button(
                        ui,
                        Some(Icon::Restore),
                        "Вернуть оригинал Valve",
                        egui::vec2(0.0, 26.0),
                        self.has_vanilla_bak,
                        pal,
                    )
                    .clicked()
                    {
                        self.send_disk(DiskCmd::RestoreGiVanilla {
                            game_path: game.clone(),
                            steam_path: steam_path.clone(),
                        });
                    }
                    if theme::brass_secondary_button(
                        ui,
                        Some(Icon::Globe),
                        "Скачать оригинал (SteamDB)",
                        egui::vec2(0.0, 26.0),
                        !bg_busy,
                        pal,
                    )
                    .clicked()
                    {
                        self.send_heavy(
                            "Загрузка оригинального файла Valve",
                            HeavyCmd::RefreshSteamDb {
                                game_path: game.clone(),
                                steam_path,
                            },
                        );
                    }
                    if theme::brass_secondary_button(
                        ui,
                        Some(Icon::Folder),
                        "Папка бэкапов",
                        egui::vec2(0.0, 26.0),
                        true,
                        pal,
                    )
                    .clicked()
                    {
                        self.open_dir(Settings::gameinfo_backups_dir(), true);
                    }
                });

                if !self.gi_backups.is_empty() {
                    ui.add_space(6.0);
                    egui::CollapsingHeader::new(format!(
                        "История резервных копий ({})",
                        self.gi_backups.len()
                    ))
                    .id_salt("modal_gi_backups")
                    .default_open(false)
                    .show(ui, |ui| {
                        let mut restore_target: Option<PathBuf> = None;
                        egui::ScrollArea::vertical()
                            .max_height(130.0)
                            .show(ui, |ui| {
                                for b in &self.gi_backups {
                                    ui.horizontal(|ui| {
                                        ui.label(theme::mono_text(
                                            format!(
                                                "{} ({})",
                                                b.name,
                                                tools::format_size(b.size_bytes)
                                            ),
                                            11.5,
                                            theme::TEXT_CREAM,
                                        ));
                                        if theme::brass_secondary_button(
                                            ui,
                                            Some(Icon::Restore),
                                            "Восстановить",
                                            egui::vec2(0.0, 22.0),
                                            true,
                                            pal,
                                        )
                                        .clicked()
                                        {
                                            restore_target = Some(b.path.clone());
                                        }
                                    });
                                }
                            });
                        if let Some(bak_path) = restore_target {
                            self.send_disk(DiskCmd::RestoreGiBackup {
                                backup_path: bak_path,
                                game_path: game,
                                steam_path: PathBuf::from(&self.s.steam_path),
                            });
                        }
                    });
                }
            });

        if !open {
            self.gi_tweaks_modal_open = false;
        }
    }

    fn ui_modal_map_timers(&mut self, ctx: &egui::Context, pal: &Palette) {
        if self.map_timer.is_running() && !self.window_minimized.load(Ordering::Relaxed) {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
        let mut open = true;
        let elapsed = self.map_timer.elapsed_secs();

        egui::Window::new("Тайминги карты Deadlock")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .default_width(600.0)
            .frame(
                egui::Frame::window(&ctx.style())
                    .fill(theme::BG_SLATE)
                    .stroke(egui::Stroke::new(1.2_f32, pal.accent))
                    .inner_margin(egui::Margin::same(16)),
            )
            .show(ctx, |ui| {
                // Интерактивный таймер матча
                theme::card_frame(ui, pal, self.map_timer.is_running(), |ui| {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.label(theme::serif_heading(
                                "ВРЕМЯ МАТЧА",
                                10.5,
                                theme::TEXT_MUTED,
                            ));
                            ui.label(theme::mono_text(
                                map_timers::format_mm_ss(elapsed),
                                24.0,
                                if self.map_timer.is_running() {
                                    theme::SOUL_TEAL
                                } else {
                                    theme::TEXT_CREAM
                                },
                            ));
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if theme::brass_secondary_button(
                                ui,
                                Some(Icon::Restore),
                                "Сброс",
                                egui::vec2(0.0, 30.0),
                                true,
                                pal,
                            )
                            .clicked()
                            {
                                self.map_timer.reset();
                            }
                            if theme::brass_primary_button(
                                ui,
                                Some(Icon::Timer),
                                if self.map_timer.is_running() {
                                    "Пауза"
                                } else {
                                    "Старт"
                                },
                                egui::vec2(105.0, 30.0),
                                true,
                                pal,
                            )
                            .clicked()
                            {
                                self.map_timer.toggle();
                            }
                            for (lbl, delta) in
                                [("+1 мин", 60i64), ("+10с", 10), ("−10с", -10), ("−1 мин", -60)]
                            {
                                if theme::deco_chip(ui, false, lbl, pal).clicked() {
                                    self.map_timer.shift_secs(delta);
                                }
                            }
                        });
                    });
                });

                ui.add_space(12.0);
                egui::Grid::new("map_timers_grid")
                    .num_columns(3)
                    .striped(true)
                    .spacing([14.0, 8.0])
                    .show(ui, |ui| {
                        ui.label(theme::serif_heading("ОБЪЕКТ", 11.0, pal.accent_light));
                        ui.label(theme::serif_heading("РАСПИСАНИЕ", 11.0, pal.accent_light));
                        ui.label(theme::serif_heading("ДО СПАВНА", 11.0, pal.accent_light));
                        ui.end_row();

                        for obj in map_timers::OBJECTIVES {
                            let rem = map_timers::next_spawn_in_secs(
                                elapsed,
                                obj.first_spawn_sec,
                                obj.respawn_sec,
                            );
                            let soon = rem <= 30;
                            ui.label(
                                RichText::new(obj.name)
                                    .color(theme::TEXT_CREAM)
                                    .strong(),
                            )
                            .on_hover_text(format!("{} — {}", obj.category, obj.note));
                            ui.label(RichText::new(obj.schedule_hint).color(theme::TEXT_MUTED));
                            let rem_str = if rem == 0 {
                                "Сейчас!".to_owned()
                            } else {
                                map_timers::format_mm_ss(rem)
                            };
                            let rem_col = if soon {
                                theme::SOUL_TEAL
                            } else {
                                theme::TEXT_CREAM
                            };
                            ui.label(theme::mono_text(rem_str, 13.0, rem_col));
                            ui.end_row();
                        }
                    });
            });

        if !open {
            self.map_timers_modal_open = false;
        }
    }

}
