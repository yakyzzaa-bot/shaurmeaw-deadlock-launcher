//! Вкладка «Утилиты»: оптимизация ПК в 1 клик, Game Booster и обслуживание кэша.

use super::*;

impl LauncherApp {
    // ============================================================ Вкладка 3: Утилиты

    fn ui_pc_optimizer_card(
        &mut self,
        ui: &mut egui::Ui,
        pal: &Palette,
        steam_path: &Path,
        game_path: &Path,
        game_up: bool,
        bg_busy: bool,
    ) {
        let mut run_one_click = false;
        let mut disable_mouse_accel = false;
        let mut toggled = false;
        let mut open_game_mode = false;
        let mut open_graphics = false;

        let mem_label = self
            .cached_mem_stats
            .map(|m| m.badge_label())
            .unwrap_or_else(|| "ОЗУ: —".to_owned());
        let junk_label = match self.cached_junk_bytes {
            Some(bytes) => format!("Кэш: {} МБ", pc_optimizer::bytes_to_mb(bytes)),
            None => "Кэш: подсчёт…".to_owned(),
        };
        let junk_col = if self.cached_junk_bytes.is_some_and(|b| b >= 100 * 1024 * 1024) {
            pal.accent_light
        } else {
            theme::TEXT_CREAM
        };
        let mouse_on = self.cached_mouse_accel;

        theme::card_frame(ui, pal, true, |ui| {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::hover());
                theme::paint_icon(ui.painter(), r, Icon::Bolt, pal.accent_light, 1.6);
                ui.label(theme::serif_heading(
                    "ОПТИМИЗАЦИЯ ПК",
                    13.0,
                    pal.accent_light,
                ));
            });

            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                theme::badge_pill(ui, &mem_label, theme::TEXT_CREAM, false);
                theme::badge_pill(ui, &junk_label, junk_col, false);
                if mouse_on {
                    theme::badge_pill(ui, "Ускорение мыши: ВКЛ", pal.accent_light, true);
                    if theme::brass_secondary_button(
                        ui,
                        None,
                        "Отключить",
                        egui::vec2(0.0, 20.0),
                        true,
                        pal,
                    )
                    .on_hover_text("Выключает «Повышенную точность указателя» Windows для точного ввода 1:1")
                    .clicked()
                    {
                        disable_mouse_accel = true;
                    }
                } else {
                    theme::badge_pill(ui, "Ускорение мыши: ВЫКЛ", theme::SOUL_TEAL, true);
                }
            });

            ui.add_space(10.0);
            let btn_label = if bg_busy {
                "Оптимизация ПК…"
            } else {
                "Оптимизировать ПК в 1 клик"
            };
            if theme::brass_primary_button(
                ui,
                Some(Icon::Bolt),
                btn_label,
                egui::vec2(ui.available_width(), 34.0),
                !bg_busy,
                pal,
            )
            .on_hover_text(
                "В фоне очищает временные файлы и кэш GPU/Steam, сжимает ОЗУ Steam и сбрасывает DNS",
            )
            .clicked()
            {
                run_one_click = true;
            }

            if let Some(ref result_line) = self.pc_opt_last_result {
                ui.add_space(6.0);
                ui.label(
                    RichText::new(result_line)
                        .size(12.5)
                        .color(theme::SOUL_TEAL)
                        .strong(),
                );
            }

            ui.add_space(10.0);
            ui.separator();
            ui.add_space(6.0);

            ui.label(theme::serif_heading(
                "АВТО-БУСТ ВО ВРЕМЯ ИГРЫ",
                11.5,
                theme::TEXT_MUTED,
            ));
            ui.add_space(6.0);

            if theme::setting_toggle_row(
                ui,
                "Включать питание «Высокая производительность» в Deadlock",
                "Включается только на время матча и автоматически возвращает прежнюю схему при выходе.",
                &mut self.s.boost_power_plan,
                pal,
            )
            .changed()
            {
                toggled = true;
            }
            ui.add_space(4.0);
            if theme::setting_toggle_row(
                ui,
                "Повышенная точность таймера (1 ms) для плавного FPS",
                "Снижает микростаттеры и джиттер кадра в Windows, пока запущен Deadlock.",
                &mut self.s.boost_timer_1ms,
                pal,
            )
            .changed()
            {
                toggled = true;
            }
            ui.add_space(4.0);
            if theme::setting_toggle_row(
                ui,
                "Ставить на паузу Wallpaper Engine при входе в игру",
                "Приостанавливает живые обои на время матча и запускает обратно после закрытия игры.",
                &mut self.s.pause_wallpaper_on_game,
                pal,
            )
            .changed()
            {
                toggled = true;
            }

            ui.add_space(10.0);
            ui.horizontal_wrapped(|ui| {
                if theme::brass_secondary_button(
                    ui,
                    Some(Icon::External),
                    "Игровой режим Windows",
                    egui::vec2(0.0, 26.0),
                    true,
                    pal,
                )
                .on_hover_text("Открывает встроенный раздел «Игровой режим» в параметрах Windows")
                .clicked()
                {
                    open_game_mode = true;
                }
                if theme::brass_secondary_button(
                    ui,
                    Some(Icon::External),
                    "Выбор GPU / HAGS",
                    egui::vec2(0.0, 26.0),
                    true,
                    pal,
                )
                .on_hover_text("Открывает настройки графики Windows и аппаратного планирования GPU")
                .clicked()
                {
                    open_graphics = true;
                }
            });
        });

        if toggled {
            self.sfx(UiSound::Toggle);
        }
        if disable_mouse_accel {
            self.sfx(UiSound::Click);
            self.send_disk(DiskCmd::SetMouseAccel { enabled: false });
        }
        if run_one_click {
            self.sfx(UiSound::Click);
            self.send_heavy(
                "Оптимизация ПК",
                HeavyCmd::OneClickPcOptimize {
                    steam_path: steam_path.to_path_buf(),
                    game_path: game_path.to_path_buf(),
                    game_running: game_up,
                },
            );
        }
        if open_game_mode {
            match pc_optimizer::open_gaming_mode_settings() {
                Ok(()) => self.sfx(UiSound::Click),
                Err(e) => {
                    self.sfx(UiSound::Error);
                    self.set_status(false, e);
                }
            }
        }
        if open_graphics {
            match pc_optimizer::open_graphics_settings() {
                Ok(()) => self.sfx(UiSound::Click),
                Err(e) => {
                    self.sfx(UiSound::Error);
                    self.set_status(false, e);
                }
            }
        }
    }

    pub(super) fn ui_utilities(&mut self, ui: &mut egui::Ui) {
        let pal = self.palette();
        let game = PathBuf::from(&self.s.game_path);
        let steam_path = PathBuf::from(&self.s.steam_path);
        let game_up = self.is_game_running();
        let bg_busy = self.is_bg_busy();

        if self.cache_stats.is_none() {
            self.refresh_cache_stats();
        }
        if self.cached_win_tweaks.is_none() {
            self.refresh_windows_tweaks();
        }
        let need_pc_stats = self
            .last_pc_stats_at
            .is_none_or(|prev| prev.elapsed() >= Duration::from_secs(3));
        if need_pc_stats {
            self.refresh_pc_quick_stats();
        }
        if self.cached_junk_bytes.is_none() && !self.junk_scanning {
            self.request_pc_junk_scan();
        }

        ui.label(theme::serif_heading("УТИЛИТЫ", 14.5, pal.accent_light));
        ui.add_space(12.0);

        self.ui_pc_optimizer_card(ui, &pal, &steam_path, &game, game_up, bg_busy);
        ui.add_space(14.0);

        let avail_w = ui.available_width();
        let gap = 14.0_f32;
        let cols: usize = if avail_w >= 580.0 { 2 } else { 1 };
        let col_w = ((avail_w - gap * (cols.saturating_sub(1) as f32)) / cols as f32).max(220.0);

        enum UtilCmd {
            ClearShaders,
            OptimizeNow,
            OpenMapTimers,
            LaunchSandbox,
        }
        let mut util_cmd: Option<UtilCmd> = None;

        // 4 крупные карточки-действия в сетке 2×2
        for row_idx in 0..(4 / cols) {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for col_idx in 0..cols {
                    let card_idx = row_idx * cols + col_idx;
                    ui.allocate_ui_with_layout(
                        egui::vec2(col_w, 132.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.set_min_width(col_w);
                            ui.set_max_width(col_w);

                            match card_idx {
                                0 => theme::card_frame(ui, &pal, false, |ui| {
                                    ui.horizontal(|ui| {
                                        let (r, _) = ui.allocate_exact_size(
                                            egui::vec2(16.0, 16.0),
                                            egui::Sense::hover(),
                                        );
                                        theme::paint_icon(
                                            ui.painter(),
                                            r,
                                            Icon::Trash,
                                            pal.accent_light,
                                            1.5,
                                        );
                                        ui.label(
                                            RichText::new("Очистить кэш шейдеров")
                                                .size(15.0)
                                                .strong()
                                                .color(theme::TEXT_CREAM),
                                        );
                                    });
                                    ui.add_space(6.0);
                                    ui.label(
                                        RichText::new("Убирает статтеры и фризы после патчей Valve")
                                            .color(theme::TEXT_MUTED)
                                            .size(12.5),
                                    );
                                    ui.add_space(12.0);
                                    let stats = self.cache_stats.clone().unwrap_or_default();
                                    let shader_tip = if game_up {
                                        "Закройте Deadlock перед очисткой кэша шейдеров".to_owned()
                                    } else {
                                        let mut t = format!(
                                            "Удаляет {} ({} файлов кэша)",
                                            tools::format_size(stats.shader_bytes),
                                            stats.shader_files
                                        );
                                        if let Some(ref vpk_dt) = stats.shader_vpk_updated {
                                            t.push_str(&format!("\nШейдеры игры обновлены: {vpk_dt}"));
                                        }
                                        t
                                    };
                                    if theme::brass_secondary_button(
                                        ui,
                                        None,
                                        "Очистить",
                                        egui::vec2(ui.available_width(), 32.0),
                                        !game_up && !bg_busy,
                                        &pal,
                                    )
                                    .on_hover_text(shader_tip)
                                    .clicked()
                                    {
                                        util_cmd = Some(UtilCmd::ClearShaders);
                                    }
                                }),
                                1 => theme::card_frame(ui, &pal, true, |ui| {
                                    ui.horizontal(|ui| {
                                        let (r, _) = ui.allocate_exact_size(
                                            egui::vec2(16.0, 16.0),
                                            egui::Sense::hover(),
                                        );
                                        theme::paint_icon(
                                            ui.painter(),
                                            r,
                                            Icon::Bolt,
                                            pal.accent_light,
                                            1.5,
                                        );
                                        ui.label(
                                            RichText::new("Оптимизация памяти и логов")
                                                .size(15.0)
                                                .strong()
                                                .color(theme::TEXT_CREAM),
                                        );
                                    });
                                    ui.add_space(6.0);
                                    ui.label(
                                        RichText::new(
                                            "Сжимает ОЗУ лаунчера и чистит старый console.log",
                                        )
                                        .color(theme::TEXT_MUTED)
                                        .size(12.5),
                                    );
                                    ui.add_space(12.0);
                                    if theme::brass_primary_button(
                                        ui,
                                        None,
                                        "Ускорить",
                                        egui::vec2(ui.available_width(), 32.0),
                                        !bg_busy,
                                        &pal,
                                    )
                                    .on_hover_text(
                                        "Освобождает неиспользуемую память и обрезает огромный лог игры",
                                    )
                                    .clicked()
                                    {
                                        util_cmd = Some(UtilCmd::OptimizeNow);
                                    }
                                }),
                                2 => theme::card_frame(ui, &pal, false, |ui| {
                                    ui.horizontal(|ui| {
                                        let (r, _) = ui.allocate_exact_size(
                                            egui::vec2(16.0, 16.0),
                                            egui::Sense::hover(),
                                        );
                                        theme::paint_icon(
                                            ui.painter(),
                                            r,
                                            Icon::Timer,
                                            pal.accent_light,
                                            1.5,
                                        );
                                        ui.label(
                                            RichText::new("Тайминги карты")
                                                .size(15.0)
                                                .strong()
                                                .color(theme::TEXT_CREAM),
                                        );
                                    });
                                    ui.add_space(6.0);
                                    ui.label(
                                        RichText::new(
                                            "Шпаргалка спавна Урны Душ, Мид-Босса и рун",
                                        )
                                        .color(theme::TEXT_MUTED)
                                        .size(12.5),
                                    );
                                    ui.add_space(12.0);
                                    if theme::brass_secondary_button(
                                        ui,
                                        None,
                                        "Открыть трекер",
                                        egui::vec2(ui.available_width(), 32.0),
                                        true,
                                        &pal,
                                    )
                                    .on_hover_text("Открывает шпаргалку и таймер объектов карты")
                                    .clicked()
                                    {
                                        util_cmd = Some(UtilCmd::OpenMapTimers);
                                    }
                                }),
                                _ => theme::card_frame(ui, &pal, false, |ui| {
                                    ui.horizontal(|ui| {
                                        let (r, _) = ui.allocate_exact_size(
                                            egui::vec2(16.0, 16.0),
                                            egui::Sense::hover(),
                                        );
                                        theme::paint_icon(
                                            ui.painter(),
                                            r,
                                            Icon::Play,
                                            pal.accent_light,
                                            1.5,
                                        );
                                        ui.label(
                                            RichText::new("Запуск на полигоне (Sandbox)")
                                                .size(15.0)
                                                .strong()
                                                .color(theme::TEXT_CREAM),
                                        );
                                    });
                                    ui.add_space(6.0);
                                    ui.label(
                                        RichText::new(
                                            "Мгновенный тест пресета без поиска матча",
                                        )
                                        .color(theme::TEXT_MUTED)
                                        .size(12.5),
                                    );
                                    ui.add_space(12.0);
                                    if theme::brass_secondary_button(
                                        ui,
                                        None,
                                        "Тест",
                                        egui::vec2(ui.available_width(), 32.0),
                                        true,
                                        &pal,
                                    )
                                    .on_hover_text(
                                        "Сразу запускает тестовую карту для проверки FPS и настроек",
                                    )
                                    .clicked()
                                    {
                                        util_cmd = Some(UtilCmd::LaunchSandbox);
                                    }
                                }),
                            }
                        },
                    );
                }
            });
            ui.add_space(gap);
        }

        match util_cmd {
            Some(UtilCmd::ClearShaders) => {
                self.sfx(UiSound::Click);
                self.send_heavy(
                    "Очистка кэша шейдеров",
                    HeavyCmd::ClearShaderCache {
                        steam_path: steam_path.clone(),
                        game_path: game.clone(),
                    },
                );
            }
            Some(UtilCmd::OptimizeNow) => {
                self.sfx(UiSound::Click);
                self.run_manual_optimization();
            }
            Some(UtilCmd::OpenMapTimers) => {
                self.sfx(UiSound::Click);
                self.map_timers_modal_open = true;
            }
            Some(UtilCmd::LaunchSandbox) => {
                self.play_sandbox();
            }
            None => {}
        }

        // ---- Скрытые по умолчанию дополнительные инструменты (ни одного лишнего элемента на первом экране)
        ui.add_space(4.0);
        egui::CollapsingHeader::new("Дополнительные инструменты и профили")
            .id_salt("util_extra_collapsing")
            .default_open(false)
            .show(ui, |ui| {
                ui.add_space(8.0);
                // Быстрые профили оптимизации
                theme::card_frame(ui, &pal, false, |ui| {
                    ui.label(theme::serif_heading(
                        "БЫСТРЫЕ ПРОФИЛИ FPS",
                        12.0,
                        pal.accent_light,
                    ));
                    ui.add_space(8.0);
                    let mut chosen: Option<OptimizationProfile> = None;
                    ui.horizontal_wrapped(|ui| {
                        for p in [
                            OptimizationProfile::EsportsMaxFps,
                            OptimizationProfile::Balanced,
                            OptimizationProfile::StandardReset,
                        ] {
                            if theme::brass_secondary_button(
                                ui,
                                None,
                                p.label(),
                                egui::vec2(0.0, 28.0),
                                true,
                                &pal,
                            )
                            .clicked()
                            {
                                chosen = Some(p);
                            }
                        }
                    });
                    if let Some(p) = chosen {
                        self.sfx(UiSound::Success);
                        self.s.apply_optimization_profile(p);
                        self.refresh_cached_previews();
                        self.set_status(true, format!("Применён профиль: {}", p.label()));
                    }
                });

                ui.add_space(10.0);
                // Настройки Windows (без жаргона)
                let wt = self.cached_win_tweaks.unwrap_or_default();
                let mut tweak_cmd: Option<DiskCmd> = None;
                theme::card_frame(ui, &pal, false, |ui| {
                    ui.label(theme::serif_heading(
                        "ИГРОВЫЕ НАСТРОЙКИ WINDOWS",
                        12.0,
                        pal.accent_light,
                    ));
                    ui.add_space(8.0);
                    let mut game_mode = wt.game_mode_enabled;
                    if theme::setting_toggle_row(
                        ui,
                        "Игровой режим Windows",
                        "Приоритет распределения ресурсов для игр на уровне системы.",
                        &mut game_mode,
                        &pal,
                    )
                    .changed()
                    {
                        tweak_cmd = Some(DiskCmd::SetWindowsGameMode {
                            enable: game_mode,
                            game_path: game.clone(),
                        });
                    }
                    ui.add_space(4.0);
                    let mut no_dvr = wt.game_dvr_disabled;
                    if theme::setting_toggle_row(
                        ui,
                        "Отключить фоновую запись экрана (Game DVR)",
                        "Убирает лишние фоновые просадки FPS от записи Windows.",
                        &mut no_dvr,
                        &pal,
                    )
                    .changed()
                    {
                        tweak_cmd = Some(DiskCmd::SetDisableGameDvr {
                            disable: no_dvr,
                            game_path: game.clone(),
                        });
                    }
                    ui.add_space(4.0);
                    let mut gpu_hi = wt.gpu_high_perf;
                    if theme::setting_toggle_row(
                        ui,
                        "Максимальная производительность видеокарты",
                        "Закрепляет дискретную видеокарту за игрой Deadlock.",
                        &mut gpu_hi,
                        &pal,
                    )
                    .changed()
                    {
                        tweak_cmd = Some(DiskCmd::SetDeadlockHighPerfGpu {
                            enable: gpu_hi,
                            game_path: game.clone(),
                        });
                    }
                    ui.add_space(4.0);
                    let mut no_fso = wt.fso_disabled;
                    if theme::setting_toggle_row(
                        ui,
                        "Отключить экранную прослойку Windows",
                        "Может снизить задержку ввода в полноэкранном режиме.",
                        &mut no_fso,
                        &pal,
                    )
                    .changed()
                    {
                        tweak_cmd = Some(DiskCmd::SetDeadlockDisableFso {
                            disable: no_fso,
                            game_path: game.clone(),
                        });
                    }
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        if theme::brass_secondary_button(
                            ui,
                            Some(Icon::Check),
                            "Включить все сразу",
                            egui::vec2(0.0, 26.0),
                            true,
                            &pal,
                        )
                        .clicked()
                        {
                            tweak_cmd = Some(DiskCmd::ApplyAllWindowsTweaks {
                                game_path: game.clone(),
                            });
                        }
                        if theme::brass_secondary_button(
                            ui,
                            Some(Icon::Restore),
                            "Вернуть по умолчанию",
                            egui::vec2(0.0, 26.0),
                            true,
                            &pal,
                        )
                        .clicked()
                        {
                            tweak_cmd = Some(DiskCmd::RevertAllWindowsTweaks {
                                game_path: game.clone(),
                            });
                        }
                    });
                });
                if let Some(cmd) = tweak_cmd {
                    self.sfx(UiSound::Toggle);
                    self.send_disk(cmd);
                }

                ui.add_space(10.0);
                // Обслуживание и откат отчётов о сбоях
                let stats = self.cache_stats.clone().unwrap_or_default();
                theme::card_frame(ui, &pal, false, |ui| {
                    ui.label(theme::serif_heading(
                        "ОТЧЁТЫ О СБОЯХ И ПРОФИЛИ НАСТРОЕК",
                        12.0,
                        pal.accent_light,
                    ));
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(format!(
                            "Кэш шейдеров: {}  •  Файлы отчётов о сбоях: {} ({} шт.)",
                            tools::format_size(stats.shader_bytes),
                            tools::format_size(stats.dump_bytes),
                            stats.dump_files
                        ));
                    });
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        if theme::brass_secondary_button(
                            ui,
                            Some(Icon::Trash),
                            "Удалить отчёты о сбоях",
                            egui::vec2(0.0, 26.0),
                            !bg_busy,
                            &pal,
                        )
                        .clicked()
                        {
                            self.sfx(UiSound::Click);
                            self.send_heavy(
                                "Удаление отчётов о сбоях",
                                HeavyCmd::ClearCrashDumps {
                                    steam_path,
                                    game_path: game.clone(),
                                },
                            );
                        }
                        if theme::brass_secondary_button(
                            ui,
                            Some(Icon::Refresh),
                            "Обновить размеры",
                            egui::vec2(0.0, 26.0),
                            !self.cache_scanning,
                            &pal,
                        )
                        .clicked()
                        {
                            self.sfx(UiSound::Click);
                            self.refresh_cache_stats();
                        }
                        if theme::brass_secondary_button(
                            ui,
                            Some(Icon::Restore),
                            "Вернуть старый autoexec",
                            egui::vec2(0.0, 26.0),
                            self.has_autoexec_bak,
                            &pal,
                        )
                        .clicked()
                        {
                            self.sfx(UiSound::Click);
                            self.send_disk(DiskCmd::RestoreAutoexecBak {
                                game_path: game.clone(),
                            });
                        }
                        let valve_tip = if game_up {
                            "Закройте Deadlock перед полным возвратом к оригиналу Valve"
                        } else {
                            "В 1 клик откатит gameinfo.gi, autoexec.cfg, video.txt, отключит VPK-моды и уберёт -condebug из Steam"
                        };
                        if theme::crimson_button(
                            ui,
                            Some(Icon::Restore),
                            "Полный возврат в оригинал Valve",
                            egui::vec2(0.0, 26.0),
                            !game_up && !bg_busy,
                        )
                        .on_hover_text(valve_tip)
                        .clicked()
                        {
                            self.reset_all_to_valve();
                        }
                    });

                    ui.add_space(10.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.new_profile_name)
                                .hint_text("Название профиля настроек")
                                .desired_width(210.0),
                        );
                        if theme::brass_secondary_button(
                            ui,
                            Some(Icon::Save),
                            "Сохранить профиль",
                            egui::vec2(0.0, 26.0),
                            true,
                            &pal,
                        )
                        .clicked()
                        {
                            let name = self.new_profile_name.clone();
                            self.new_profile_name.clear();
                            self.send_disk(DiskCmd::SaveProfile {
                                name,
                                settings: Box::new(self.s.clone()),
                            });
                        }
                        if theme::brass_secondary_button(
                            ui,
                            Some(Icon::Copy),
                            "Экспорт файла",
                            egui::vec2(0.0, 26.0),
                            true,
                            &pal,
                        )
                        .clicked()
                        {
                            if let Some(path) = rfd::FileDialog::new()
                                .add_filter("Настройки", &["json"])
                                .set_file_name("shaurmeaw-profile.json")
                                .save_file()
                            {
                                self.send_disk(DiskCmd::ExportSettings {
                                    path,
                                    settings: Box::new(self.s.clone()),
                                });
                            }
                        }
                        if theme::brass_secondary_button(
                            ui,
                            Some(Icon::Import),
                            "Импорт файла",
                            egui::vec2(0.0, 26.0),
                            true,
                            &pal,
                        )
                        .clicked()
                        {
                            if let Some(path) = rfd::FileDialog::new()
                                .add_filter("Настройки", &["json"])
                                .pick_file()
                            {
                                self.send_disk(DiskCmd::ImportSettings {
                                    path,
                                    current: Box::new(self.s.clone()),
                                });
                            }
                        }
                    });
                    self.ui_profile_list(ui);
                });

                ui.add_space(10.0);
                // Полезные ссылки
                theme::card_frame(ui, &pal, false, |ui| {
                    ui.label(theme::serif_heading(
                        "ПОЛЕЗНЫЕ РЕСУРСЫ DEADLOCK",
                        12.0,
                        pal.accent_light,
                    ));
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        for (title, desc, url) in COMMUNITY_LINKS {
                            if theme::brass_secondary_button(
                                ui,
                                Some(Icon::External),
                                title,
                                egui::vec2(148.0, 28.0),
                                true,
                                &pal,
                            )
                            .on_hover_text(desc)
                            .clicked()
                                && crate::security::validate_user_external_url(url).is_ok()
                            {
                                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                            }
                        }
                    });
                });
            });
    }

}
