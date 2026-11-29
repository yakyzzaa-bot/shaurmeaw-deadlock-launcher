//! Вкладка «Настройки», конструктор `autoexec` и визуализация прицела.

use super::*;
use super::home::{render_condebug_fix_buttons, CondebugFixAction};

impl LauncherApp {
    pub(super) fn ui_profile_list(&mut self, ui: &mut egui::Ui) {
        let pal = self.palette();
        if self.profiles.is_empty() {
            return;
        }
        ui.add_space(6.0);
        let mut action_load: Option<String> = None;
        let mut action_del: Option<String> = None;
        for name in &self.profiles {
            ui.horizontal(|ui| {
                ui.label(RichText::new(name).color(pal.accent_light));
                if theme::brass_secondary_button(
                    ui,
                    Some(Icon::Play),
                    "Загрузить",
                    egui::vec2(0.0, 24.0),
                    true,
                    &pal,
                )
                .clicked()
                {
                    action_load = Some(name.clone());
                }
                if theme::crimson_button(
                    ui,
                    Some(Icon::Trash),
                    "",
                    egui::vec2(26.0, 24.0),
                    true,
                )
                .on_hover_text("Удалить сохранённый профиль")
                .clicked()
                {
                    action_del = Some(name.clone());
                }
            });
        }
        if let Some(name) = action_load {
            self.send_disk(DiskCmd::LoadProfile {
                name,
                current: Box::new(self.s.clone()),
            });
        }
        if let Some(name) = action_del {
            self.send_disk(DiskCmd::DeleteProfile { name });
        }
    }

    // ============================================================ Вкладка 5: Настройки (Progressive Disclosure)

    pub(super) fn ui_settings(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let pal = self.palette();
        let game = PathBuf::from(&self.s.game_path);

        ui.label(theme::serif_heading("НАСТРОЙКИ", 14.5, pal.accent_light));
        ui.add_space(12.0);

        // ---- Карточка 1: Игра и Пути
        theme::card_frame(ui, &pal, false, |ui| {
            ui.label(theme::serif_heading(
                "1. ИГРА И ПУТИ",
                13.0,
                pal.accent_light,
            ));
            ui.add_space(10.0);

            ui.horizontal(|ui| {
                ui.label(RichText::new("Папка Deadlock").color(theme::TEXT_CREAM));
                ui.add_space(6.0);
                if self.paths_game_ok {
                    theme::badge_pill(ui, "Автоопределено", theme::SOUL_TEAL, true);
                } else {
                    theme::badge_pill(ui, "Не найдено", theme::CRIMSON, true);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::brass_secondary_button(
                        ui,
                        None,
                        "Изменить",
                        egui::vec2(0.0, 28.0),
                        true,
                        &pal,
                    )
                    .on_hover_text("Выбрать папку с игрой Deadlock вручную")
                    .clicked()
                    {
                        self.sfx(UiSound::Click);
                        if let Some(p) = rfd::FileDialog::new().pick_folder() {
                            self.s.game_path = p.display().to_string();
                            self.refresh_paths_state();
                        }
                    }
                    if theme::brass_secondary_button(
                        ui,
                        Some(Icon::Refresh),
                        "Автопоиск",
                        egui::vec2(0.0, 28.0),
                        true,
                        &pal,
                    )
                    .on_hover_text("Найти папки Steam и Deadlock автоматически")
                    .clicked()
                    {
                        self.sfx(UiSound::Click);
                        self.auto_detect(true);
                    }
                });
            });

            let path_display = if self.s.game_path.trim().is_empty() {
                "Папка не выбрана — нажмите «Автопоиск» или «Изменить»".to_owned()
            } else {
                self.s.game_path.clone()
            };
            ui.add(
                egui::Label::new(theme::mono_text(&path_display, 11.5, theme::TEXT_MUTED))
                    .truncate(),
            )
            .on_hover_text(&path_display);

            ui.add_space(10.0);
            if theme::setting_toggle_row(
                ui,
                "Авто-EN раскладка при входе в игру",
                "При запуске Deadlock переключает клавиатуру окна игры на английский, чтобы бинды всегда срабатывали.",
                &mut self.s.auto_english_layout,
                &pal,
            )
            .changed()
            {
                self.sfx(UiSound::Toggle);
            }

            ui.add_space(8.0);
            egui::CollapsingHeader::new("Расширенные настройки запуска, графики и конфигов")
                .id_salt("settings_adv_game")
                .default_open(false)
                .show(ui, |ui| {
                    ui.add_space(6.0);
                    // Steam и режим запуска
                    ui.horizontal(|ui| {
                        let steam_badge = if self.is_steam_running() {
                            "Steam запущен"
                        } else if self.paths_steam_ok {
                            "Steam найден"
                        } else {
                            "Steam не найден"
                        };
                        ui.label("Папка Steam:")
                            .on_hover_text(steam_badge);
                        let w = (ui.available_width() - 108.0).clamp(150.0, 420.0);
                        if ui
                            .add(egui::TextEdit::singleline(&mut self.s.steam_path).desired_width(w))
                            .changed()
                        {
                            self.refresh_paths_state();
                        }
                        if theme::brass_secondary_button(
                            ui,
                            Some(Icon::Folder),
                            "Обзор…",
                            egui::vec2(0.0, 24.0),
                            true,
                            &pal,
                        )
                        .clicked()
                        {
                            if let Some(p) = rfd::FileDialog::new().pick_folder() {
                                self.s.steam_path = p.display().to_string();
                                self.refresh_paths_state();
                            }
                        }
                    });
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Способ запуска:");
                        ui.radio_value(&mut self.s.launch_mode, LaunchMode::Steam, "Через Steam");
                        ui.radio_value(
                            &mut self.s.launch_mode,
                            LaunchMode::Direct,
                            "Напрямую deadlock.exe",
                        );
                    });
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.checkbox(&mut self.s.novid, "Пропустить интро (-novid)")
                            .on_hover_text("Пропускает вступительный ролик при старте игры.");
                        ui.checkbox(&mut self.s.console, "Консоль (-console)")
                            .on_hover_text("Делает консоль разработчика доступной в игре.");
                        ui.checkbox(&mut self.s.high_priority, "Высокий приоритет (-high)")
                            .on_hover_text("Передаёт флаг приоритета в параметрах запуска.");
                        ui.checkbox(&mut self.s.nojoy, "Без геймпада (-nojoy)")
                            .on_hover_text("Отключает опрос контроллеров для экономии ресурсов.");
                        ui.checkbox(&mut self.s.dev, "Режим отладки (-dev)")
                            .on_hover_text("Включает расширенную отладку движка.");
                    });

                    ui.add_space(6.0);
                    egui::Grid::new("adv_launch_grid")
                        .num_columns(2)
                        .spacing([12.0, 8.0])
                        .show(ui, |ui| {
                            ui.label("Графический API:");
                            egui::ComboBox::from_id_salt("adv_render_api")
                                .width(240.0)
                                .selected_text(self.s.render_api.label())
                                .show_ui(ui, |ui| {
                                    for v in RenderApi::ALL {
                                        ui.selectable_value(&mut self.s.render_api, v, v.label());
                                    }
                                });
                            ui.end_row();

                            ui.label("Режим окна:");
                            egui::ComboBox::from_id_salt("adv_window_mode")
                                .width(240.0)
                                .selected_text(self.s.window_mode.label())
                                .show_ui(ui, |ui| {
                                    for v in WindowMode::ALL {
                                        ui.selectable_value(&mut self.s.window_mode, v, v.label());
                                    }
                                });
                            ui.end_row();

                            ui.label("Своё разрешение:");
                            ui.horizontal(|ui| {
                                ui.checkbox(&mut self.s.custom_resolution, "");
                                ui.add_enabled(
                                    self.s.custom_resolution,
                                    egui::DragValue::new(&mut self.s.width).range(640..=7680),
                                );
                                ui.label("×");
                                ui.add_enabled(
                                    self.s.custom_resolution,
                                    egui::DragValue::new(&mut self.s.height).range(480..=4320),
                                );
                            });
                            ui.end_row();

                            ui.label("Язык игры:");
                            let cur_lang = LANGUAGES
                                .iter()
                                .find(|(code, _)| *code == self.s.language)
                                .map(|(_, name)| *name)
                                .unwrap_or(self.s.language.as_str())
                                .to_owned();
                            egui::ComboBox::from_id_salt("adv_language")
                                .width(240.0)
                                .selected_text(cur_lang)
                                .show_ui(ui, |ui| {
                                    for (code, name) in LANGUAGES {
                                        ui.selectable_value(
                                            &mut self.s.language,
                                            code.to_owned(),
                                            name,
                                        );
                                    }
                                });
                            ui.end_row();

                            ui.label("Доп. параметры:");
                            ui.add(
                                egui::TextEdit::singleline(&mut self.s.extra_launch_args)
                                    .hint_text("например: -fullscreen_refresh 144")
                                    .desired_width(240.0),
                            );
                            ui.end_row();
                        });

                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        if !self.has_shortcut {
                            if theme::brass_secondary_button(
                                ui,
                                Some(Icon::Plus),
                                "Ярлык на рабочий стол",
                                egui::vec2(0.0, 26.0),
                                true,
                                &pal,
                            )
                            .on_hover_text("Запускает Deadlock с вашими конфигами в 1 клик")
                            .clicked()
                            {
                                self.send_disk(DiskCmd::ToggleDesktopShortcut { create: true });
                            }
                        } else if theme::crimson_button(
                            ui,
                            Some(Icon::Trash),
                            "Удалить ярлык",
                            egui::vec2(0.0, 26.0),
                            true,
                        )
                        .clicked()
                        {
                            self.send_disk(DiskCmd::ToggleDesktopShortcut { create: false });
                        }

                        if !self.is_portable {
                            if theme::brass_secondary_button(
                                ui,
                                Some(Icon::Archive),
                                "Портативный режим",
                                egui::vec2(0.0, 26.0),
                                true,
                                &pal,
                            )
                            .on_hover_text("Хранить все настройки рядом с ShaurMeaw.exe")
                            .clicked()
                            {
                                self.apply_portable_toggle(true);
                            }
                        } else if theme::brass_secondary_button(
                            ui,
                            Some(Icon::Restore),
                            "Хранить в профиле Windows",
                            egui::vec2(0.0, 26.0),
                            true,
                            &pal,
                        )
                        .clicked()
                        {
                            self.apply_portable_toggle(false);
                        }

                        if theme::brass_secondary_button(
                            ui,
                            Some(Icon::Folder),
                            "Папка игры",
                            egui::vec2(0.0, 26.0),
                            true,
                            &pal,
                        )
                        .clicked()
                        {
                            self.open(game.clone());
                        }
                    });

                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Профили autoexec и video:");
                        if theme::brass_secondary_button(
                            ui,
                            Some(Icon::Edit),
                            "Открыть autoexec.cfg",
                            egui::vec2(0.0, 26.0),
                            true,
                            &pal,
                        )
                        .on_hover_text("Перейти во вкладку «Конфиги» → autoexec.cfg")
                        .clicked()
                        {
                            self.config_subtab = ConfigSubTab::Autoexec;
                            self.switch_tab(ctx, Tab::Configs);
                        }
                        if theme::brass_secondary_button(
                            ui,
                            Some(Icon::Edit),
                            "Открыть video.txt",
                            egui::vec2(0.0, 26.0),
                            true,
                            &pal,
                        )
                        .on_hover_text("Перейти во вкладку «Конфиги» → video.txt")
                        .clicked()
                        {
                            self.config_subtab = ConfigSubTab::Video;
                            self.switch_tab(ctx, Tab::Configs);
                        }
                    });
                });
        });

        ui.add_space(14.0);

        // ---- Карточка 2: Система и Трей
        theme::card_frame(ui, &pal, false, |ui| {
            ui.label(theme::serif_heading(
                "2. СИСТЕМА И ТРЕЙ",
                13.0,
                pal.accent_light,
            ));
            ui.add_space(10.0);

            let mut autostart = self.autostart_sync;
            if theme::setting_toggle_row(
                ui,
                "Запускать с Windows",
                "Тихо проверяет защиту конфига при старте Windows, не открывая лишних окон.",
                &mut autostart,
                &pal,
            )
            .changed()
            {
                self.sfx(UiSound::Toggle);
                self.autostart_sync = autostart;
                self.send_disk(DiskCmd::SetAutostart { enable: autostart });
            }

            ui.add_space(8.0);
            if theme::setting_toggle_row(
                ui,
                "Сворачивать в трей",
                "При сворачивании окно уходит в значок около часов и почти не тратит память.",
                &mut self.s.minimize_to_tray,
                &pal,
            )
            .changed()
            {
                self.sfx(UiSound::Toggle);
            }

            ui.add_space(8.0);
            if theme::setting_toggle_row(
                ui,
                "Повышать приоритет FPS в игре",
                "Выдаёт игре высокий приоритет процессора и экономит ресурсы лаунчера во время матча.",
                &mut self.s.auto_high_priority,
                &pal,
            )
            .changed()
            {
                self.sfx(UiSound::Toggle);
            }

            ui.add_space(8.0);
            egui::CollapsingHeader::new("Расширенные настройки защиты, памяти и движка")
                .id_salt("settings_adv_sys")
                .default_open(false)
                .show(ui, |ui| {
                    ui.add_space(6.0);
                    ui.checkbox(
                        &mut self.s.gameinfo.enabled,
                        "Автозащита конфига от патчей Valve",
                    )
                    .on_hover_text("Аккуратно переносит ваши настройки, если обновление изменит файл игры.");
                    ui.add_enabled_ui(self.s.gameinfo.enabled, |ui| {
                        ui.checkbox(
                            &mut self.s.gameinfo.auto_watch_updates,
                            "Автоматически отслеживать обновления файла игры в фоне",
                        )
                        .on_hover_text("Мгновенно замечает перезапись после патчей Steam.");
                        ui.checkbox(
                            &mut self.s.gameinfo.rebuild_before_launch,
                            "Проверять целостность конфига перед каждым запуском игры",
                        )
                        .on_hover_text("Гарантирует актуальный профиль прямо перед стартом Deadlock.");
                    });

                    ui.add_space(4.0);
                    ui.checkbox(
                        &mut self.s.ram_trim_on_minimize,
                        "Экономия оперативной памяти при сворачивании и запуске игры",
                    )
                    .on_hover_text("Освобождает неиспользуемую память лаунчера до 3–8 МБ.");
                    ui.checkbox(
                        &mut self.s.boost_timer_1ms,
                        "Стабильная плавность кадров (точный системный таймер на время матча)",
                    )
                    .on_hover_text("Уменьшает разброс времени кадра Windows только пока открыт Deadlock.");
                    ui.checkbox(
                        &mut self.s.boost_power_plan,
                        "Питание «Высокая производительность» во время матча",
                    )
                    .on_hover_text("Автоматически возвращает прежний режим питания после выхода из игры.");
                    ui.checkbox(
                        &mut self.s.auto_clean_console_log,
                        "Автоочистка разросшегося файла console.log (> 50 МБ)",
                    )
                    .on_hover_text("Не даёт журналу игры тормозить запуск и забивать диск.");

                    let cpu_count = game_booster::logical_cpu_count();
                    ui.add_enabled(
                        cpu_count >= 6,
                        egui::Checkbox::new(
                            &mut self.s.boost_disable_cpu0,
                            "Снимать нагрузку системного 0-го ядра с игры (для CPU от 6 потоков)",
                        ),
                    )
                    .on_hover_text("Может убрать редкие микрофризы от фоновых прерываний Windows.");

                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Снижение задержки ввода:");
                        for (val, lbl) in [(0u8, "Выкл"), (1, "Вкл"), (2, "Усиленный")] {
                            if theme::deco_chip(ui, self.s.low_latency_mode == val, lbl, &pal)
                                .clicked()
                            {
                                self.s.low_latency_mode = val;
                            }
                        }
                    });
                    ui.checkbox(
                        &mut self.s.optimize_network,
                        "Оптимизация сетевого отклика (минимальная задержка пакетов)",
                    )
                    .on_hover_text("Настраивает оптимальный размер сетевого буфера Deadlock.");
                    ui.checkbox(
                        &mut self.s.optimize_audio_latency,
                        "Минимальная задержка звука в бою",
                    )
                    .on_hover_text("Ускоряет отклик аудиомикшера игры.");
                    ui.checkbox(
                        &mut self.s.disable_ragdolls_decals,
                        "Убрать физику тел и следы пуль (для слабого ПК)",
                    );
                    ui.checkbox(
                        &mut self.s.disable_shadows_autoexec,
                        "Отключить динамические тени",
                    );
                });
        });

        ui.add_space(14.0);

        // ---- Карточка 3: Discord Статус
        if let Some(ref rpc) = self.discord_rpc {
            rpc.snapshot_if_changed(&mut self.cached_rpc_rev, &mut self.cached_rpc_snap);
        }
        let snap_status = self.cached_rpc_snap.status;
        let snap_missing_condebug = self.cached_rpc_snap.missing_condebug;
        let bg_busy = self.is_bg_busy();
        let mut want_reconnect = false;
        let mut condebug_action = CondebugFixAction::None;
        theme::card_frame(ui, &pal, false, |ui| {
            ui.horizontal(|ui| {
                ui.label(theme::serif_heading(
                    "3. DISCORD СТАТУС",
                    13.0,
                    pal.accent_light,
                ));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let (badge_col, dot) = match snap_status {
                        RpcConnectionStatus::Connected => (theme::SOUL_TEAL, true),
                        RpcConnectionStatus::WaitingForGame
                        | RpcConnectionStatus::WaitingForDiscord
                        | RpcConnectionStatus::NeedsAppId => (pal.accent_light, true),
                        RpcConnectionStatus::Disabled => (theme::TEXT_MUTED, false),
                    };
                    theme::badge_pill(ui, snap_status.label(), badge_col, dot);
                });
            });
            ui.add_space(10.0);

            let rpc = &mut self.s.discord_rpc;
            if theme::setting_toggle_row(
                ui,
                "Включить статус в Discord",
                "Показывает в вашем профиле Discord текущую активность (ShaurLock).",
                &mut rpc.enabled,
                &pal,
            )
            .changed()
            {
                sfx::play(
                    UiSound::Toggle,
                    self.s.ui_sound_enabled,
                    self.s.ui_sound_volume,
                );
            }

            ui.add_enabled_ui(rpc.enabled, |ui| {
                if snap_missing_condebug {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(
                            "⚠ Игра запущена из Steam без -condebug — смена героя не пишется в console.log. Исправьте в 1 клик или добавьте флаг в свойства игры в Steam:",
                        )
                        .color(pal.accent_light)
                        .small(),
                    );
                    ui.add_space(4.0);
                    condebug_action = render_condebug_fix_buttons(ui, &pal, bg_busy, true);
                }
                ui.add_space(8.0);
                let hero_tip = format!(
                    "Автоматически определяет выбранного героя ({} персонажей Deadlock) и режим матча.",
                    crate::discord_rpc::HERO_COUNT
                );
                if theme::setting_toggle_row(
                    ui,
                    "Показывать героя и матч",
                    &hero_tip,
                    &mut rpc.show_hero,
                    &pal,
                )
                .changed()
                {
                    sfx::play(
                        UiSound::Toggle,
                        self.s.ui_sound_enabled,
                        self.s.ui_sound_volume,
                    );
                }

                ui.add_space(8.0);
                if theme::setting_toggle_row(
                    ui,
                    "Показывать название пресета",
                    "Отображает название вашего активного профиля настроек рядом со статусом.",
                    &mut rpc.show_preset,
                    &pal,
                )
                .changed()
                {
                    sfx::play(
                        UiSound::Toggle,
                        self.s.ui_sound_enabled,
                        self.s.ui_sound_volume,
                    );
                }

                ui.add_space(8.0);
                egui::CollapsingHeader::new("Расширенные настройки")
                    .id_salt("settings_adv_discord")
                    .default_open(false)
                    .show(ui, |ui| {
                        ui.add_space(6.0);
                        ui.checkbox(
                            &mut rpc.show_steam_name,
                            "Показывать никнейм из Steam",
                        )
                        .on_hover_text("Добавляет имя вашего аккаунта Steam в строку статуса.");
                        ui.checkbox(
                            &mut rpc.show_hero_icon,
                            "Показывать портрет выбранного героя",
                        )
                        .on_hover_text("Отображает стилизованный портрет персонажа Deadlock в стиле ShaurMeaw.");
                        ui.add_enabled(
                            !rpc.app_icon_url.trim().is_empty()
                                && rpc.show_hero
                                && rpc.show_hero_icon,
                            egui::Checkbox::new(
                                &mut rpc.hero_as_large_icon,
                                "Сделать портрет героя крупной картинкой",
                            ),
                        );
                        ui.checkbox(&mut rpc.show_timer, "Показывать длительность матча")
                            .on_hover_text("Запускает счётчик времени с начала карты.");
                        ui.checkbox(
                            &mut rpc.auto_condebug,
                            "Разрешать игре вести журнал событий для статуса",
                        )
                        .on_hover_text("Необходимо для точного определения героя и режима игры.");

                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Название в статусе:");
                            ui.add(
                                egui::TextEdit::singleline(&mut rpc.activity_name)
                                    .hint_text(format!(
                                        "По умолчанию: {}",
                                        crate::discord_rpc::DEFAULT_ACTIVITY_NAME
                                    ))
                                    .desired_width(210.0),
                            )
                            .on_hover_text("Заголовок карточки «Играет в …» в Discord (по умолчанию ShaurLock вместо Deadlock).");
                        });
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Application ID:");
                            ui.add(
                                egui::TextEdit::singleline(&mut rpc.client_id)
                                    .hint_text(format!(
                                        "По умолчанию: {}",
                                        crate::discord_rpc::DEFAULT_DISCORD_APP_ID
                                    ))
                                    .desired_width(210.0),
                            )
                            .on_hover_text("Оставьте пустым, чтобы использовать стандартный ID приложения Deadlock.");
                            if theme::brass_secondary_button(
                                ui,
                                None,
                                "Переподключить",
                                egui::vec2(0.0, 24.0),
                                true,
                                &pal,
                            )
                            .clicked()
                            {
                                want_reconnect = true;
                            }
                            if theme::brass_secondary_button(
                                ui,
                                None,
                                "Портал Discord",
                                egui::vec2(0.0, 24.0),
                                true,
                                &pal,
                            )
                            .clicked()
                            {
                                let dev_portal = "https://discord.com/developers/applications";
                                if crate::security::validate_user_external_url(dev_portal).is_ok() {
                                    ui.ctx().open_url(egui::OpenUrl::new_tab(dev_portal));
                                }
                            }
                        });
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Своя иконка (URL):");
                            ui.add(
                                egui::TextEdit::singleline(&mut rpc.app_icon_url)
                                    .hint_text("https://.../icon.png")
                                    .desired_width(240.0),
                            );
                        });
                        if crate::discord_rpc::is_local_filesystem_path(&rpc.app_icon_url) {
                            ui.label(
                                RichText::new("Укажите прямую https://-ссылку — локальные файлы C:\\ Discord не примет.")
                                    .color(theme::CRIMSON)
                                    .small(),
                            );
                        }
                        let act_title =
                            crate::discord_rpc::effective_activity_name(&rpc.activity_name);
                        let snap = &self.cached_rpc_snap;
                        if !snap.details.is_empty() {
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(format!(
                                    "Сейчас: {act_title} — {}  {}",
                                    snap.details, snap.state
                                ))
                                .color(theme::TEXT_MUTED)
                                .small(),
                            );
                        }
                    });
            });
        });
        if want_reconnect {
            self.sfx(UiSound::Click);
            if let Some(ref rpc) = self.discord_rpc {
                rpc.reconnect();
            }
        }
        match condebug_action {
            CondebugFixAction::Relaunch => self.relaunch_with_condebug(),
            CondebugFixAction::InstallSteam => self.install_condebug_to_steam(),
            CondebugFixAction::CopyFlag => {
                ui.ctx().copy_text("-condebug".to_owned());
                self.sfx(UiSound::Success);
                self.set_status(
                    true,
                    "Скопировано: -condebug — вставьте в «Параметры запуска» Deadlock в Steam",
                );
            }
            CondebugFixAction::None => {}
        }

        ui.add_space(14.0);

        // ---- Карточка 4: Звук и Внешний вид
        theme::card_frame(ui, &pal, false, |ui| {
            ui.label(theme::serif_heading(
                "4. ЗВУК И ВНЕШНИЙ ВИД",
                13.0,
                pal.accent_light,
            ));
            ui.add_space(10.0);

            if theme::setting_toggle_row(
                ui,
                "Звуки интерфейса",
                "Короткие тактильные отклики при нажатии кнопок и запуске Deadlock.",
                &mut self.s.ui_sound_enabled,
                &pal,
            )
            .changed()
            {
                self.sfx(UiSound::Toggle);
            }

            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Громкость звуков:").color(theme::TEXT_MUTED));
                let slider_resp = ui.add_enabled(
                    self.s.ui_sound_enabled,
                    egui::Slider::new(&mut self.s.ui_sound_volume, 0.0..=1.0)
                        .custom_formatter(|v, _| format!("{}%", (v * 100.0).round() as u32)),
                );
                if slider_resp.drag_stopped() {
                    self.sfx(UiSound::Click);
                }
            });

            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Палитра акцентов:").color(theme::TEXT_CREAM));
                for th in Theme::ALL {
                    if theme::deco_chip(ui, self.s.theme == th, th.label(), &pal).clicked() {
                        self.s.theme = th;
                        self.sfx(UiSound::Click);
                    }
                }
            });

            ui.add_space(8.0);
            egui::CollapsingHeader::new("Масштаб окна и анимации")
                .id_salt("settings_adv_appearance")
                .default_open(false)
                .show(ui, |ui| {
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Масштаб интерфейса:");
                        ui.add(
                            egui::Slider::new(&mut self.s.ui_scale, 0.85..=1.25)
                                .step_by(0.05)
                                .fixed_decimals(2),
                        );
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Шрифт редактора кода:");
                        ui.add(
                            egui::Slider::new(&mut self.s.editor_font_size, 11.0..=17.0)
                                .step_by(1.0)
                                .fixed_decimals(0),
                        );
                    });
                    ui.checkbox(
                        &mut self.s.animations_enabled,
                        "Плавные анимации переходов",
                    );
                });

            ui.add_space(12.0);
            ui.horizontal_wrapped(|ui| {
                let game_up = self.is_game_running();
                let bg_busy = self.is_bg_busy();
                let valve_tip = if game_up {
                    "Закройте Deadlock перед полным возвратом к оригиналу Valve"
                } else {
                    "В 1 клик вернёт чистые gameinfo.gi, autoexec.cfg и video.txt (с сохранением бэкапов), отключит все .vpk моды и уберёт -condebug из Steam"
                };
                if theme::crimson_button(
                    ui,
                    Some(Icon::Restore),
                    "Полный возврат в оригинал Valve",
                    egui::vec2(0.0, 30.0),
                    !game_up && !bg_busy,
                )
                .on_hover_text(valve_tip)
                .clicked()
                {
                    self.reset_all_to_valve();
                }

                if theme::brass_secondary_button(
                    ui,
                    None,
                    "Сбросить настройки лаунчера",
                    egui::vec2(0.0, 30.0),
                    true,
                    &pal,
                )
                .on_hover_text("Вернёт настройки лаунчера по умолчанию, сохранив пути к игре")
                .clicked()
                {
                    self.sfx(UiSound::Click);
                    let (steam_path, game_path, th) = (
                        self.s.steam_path.clone(),
                        self.s.game_path.clone(),
                        self.s.theme,
                    );
                    self.s = Settings {
                        steam_path,
                        game_path,
                        theme: th,
                        ..Settings::default()
                    };
                    self.refresh_vid_targets();
                    self.refresh_gi_state();
                    self.set_status(true, "Настройки сброшены (пути и тема сохранены)");
                }
            });
        });
    }

    pub(super) fn ui_builder_controls(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        ui.horizontal_wrapped(|ui| {
            ui.label("Пресет конструктора:");
            for p in Preset::ALL {
                if theme::brass_secondary_button(
                    ui,
                    None,
                    p.label(),
                    egui::vec2(0.0, 24.0),
                    true,
                    pal,
                )
                .clicked()
                {
                    self.s.apply_preset(p);
                    self.set_status(true, format!("Применён пресет «{}»", p.label()));
                }
            }
        });

        ui.add_space(4.0);
        let s = &mut self.s;
        ui.horizontal_wrapped(|ui| {
            ui.label("Лимит FPS:");
            ui.add(egui::Slider::new(&mut s.fps_max, 0..=1000).step_by(1.0));
            for v in [60, 144, 240, 360, 0] {
                let text = if v == 0 { "∞".to_owned() } else { v.to_string() };
                if theme::deco_chip(ui, s.fps_max == v, &text, pal).clicked() {
                    s.fps_max = v;
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut s.show_fps, "Показывать FPS");
            ui.checkbox(&mut s.no_focus_sleep, "Не снижать FPS в фоне");
            ui.checkbox(&mut s.sound_on_lost_focus, "Звук при свёрнутой игре");
        });

        ui.checkbox(
            &mut s.graphics.enabled,
            "Управлять качеством графики через autoexec",
        );
        ui.add_enabled_ui(s.graphics.enabled, |ui| {
            ui.horizontal_wrapped(|ui| {
                let g = &mut s.graphics;
                ui.checkbox(&mut g.ssao, "Затенение (SSAO)");
                ui.checkbox(&mut g.fog, "Туман");
                ui.checkbox(&mut g.outlines, "Обводка героев");
                ui.checkbox(&mut g.depth_of_field, "Размытие фона");
                ui.checkbox(&mut g.farfield, "Дальность объектов");
                ui.checkbox(&mut g.dashboard_hq, "Чёткое меню");
            });
            ui.horizontal(|ui| {
                ui.label("Детализация частиц:");
                ui.add(egui::Slider::new(&mut s.graphics.particle_detail, 0..=3));
            });
        });

        ui.add_space(4.0);
        let gp = &mut s.gameplay;
        ui.horizontal(|ui| {
            ui.checkbox(&mut gp.manage_volume, "Громкость в игре:");
            ui.add_enabled(
                gp.manage_volume,
                egui::Slider::new(&mut gp.volume, 0.0..=1.0).fixed_decimals(2),
            );
        });
        ui.horizontal(|ui| {
            ui.checkbox(&mut gp.manage_sensitivity, "Чувствительность мыши:");
            ui.add_enabled(
                gp.manage_sensitivity,
                egui::Slider::new(&mut gp.sensitivity, 0.1..=10.0).fixed_decimals(2),
            );
        });
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut gp.telemetry_fps, "HUD: FPS");
            ui.checkbox(&mut gp.telemetry_ping, "HUD: Пинг");
            ui.checkbox(&mut gp.telemetry_loss, "HUD: Потеря пакетов");
        });

        ui.add_space(6.0);
        let c = &mut s.crosshair;
        ui.checkbox(&mut c.enabled, "Свой прицел в autoexec");
        if c.enabled {
            let bg_idx = &mut self.crosshair_bg;
            ui.horizontal_top(|ui| {
                egui::Grid::new("adv_crosshair_grid")
                    .num_columns(2)
                    .spacing([10.0, 6.0])
                    .show(ui, |ui| {
                        ui.label("Цвет:");
                        ui.color_edit_button_srgb(&mut c.color);
                        ui.end_row();
                        ui.label("Зазор:");
                        ui.add(egui::Slider::new(&mut c.gap, 0.0..=30.0).step_by(1.0));
                        ui.end_row();
                        ui.label("Толщина:");
                        ui.add(egui::Slider::new(&mut c.width, 1.0..=10.0).step_by(1.0));
                        ui.end_row();
                        ui.label("Длина:");
                        ui.add(egui::Slider::new(&mut c.height, 0.0..=30.0).step_by(1.0));
                        ui.end_row();
                        ui.label("Точка:");
                        ui.add(egui::Slider::new(&mut c.dot_opacity, 0.0..=1.0));
                        ui.end_row();
                        ui.label("Обводка:");
                        ui.checkbox(&mut c.border, "");
                        ui.end_row();
                    });
                ui.add_space(14.0);
                ui.vertical(|ui| {
                    let bg = CROSSHAIR_BGS[*bg_idx % CROSSHAIR_BGS.len()].1;
                    draw_crosshair_preview(ui, c, bg, pal);
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        for (i, (label, _)) in CROSSHAIR_BGS.iter().enumerate() {
                            if theme::deco_chip(ui, *bg_idx == i, label, pal).clicked() {
                                *bg_idx = i;
                            }
                        }
                    });
                });
            });
        }

        ui.add_space(6.0);
        ui.label(RichText::new("Бинды клавиш:").strong());
        let mut remove_bind: Option<usize> = None;
        for (i, bind) in self.s.binds.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut bind.key).desired_width(80.0));
                ui.add(egui::TextEdit::singleline(&mut bind.command).desired_width(240.0));
                if theme::crimson_button(ui, Some(Icon::Trash), "", egui::vec2(26.0, 24.0), true)
                    .clicked()
                {
                    remove_bind = Some(i);
                }
            });
        }
        if let Some(i) = remove_bind {
            self.s.binds.remove(i);
        }
        if theme::brass_secondary_button(
            ui,
            Some(Icon::Plus),
            "Добавить бинд",
            egui::vec2(0.0, 24.0),
            true,
            pal,
        )
        .clicked()
        {
            self.s.binds.push(Bind::new("", ""));
        }
    }

}


/// Рисует предпросмотр прицела в оптическом визире Art Deco.
fn draw_crosshair_preview(ui: &mut egui::Ui, c: &Crosshair, bg: Color32, pal: &Palette) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(180.0, 180.0), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 2.0, bg);
    painter.rect_stroke(
        rect,
        2.0,
        egui::Stroke::new(1.0_f32, theme::BORDER_SUBTLE),
        egui::epaint::StrokeKind::Inside,
    );
    theme::paint_corner_brackets(
        &painter,
        rect.shrink(4.0),
        10.0,
        egui::Stroke::new(1.2_f32, pal.accent_border),
    );
    painter.circle_stroke(
        rect.center(),
        52.0,
        egui::Stroke::new(1.0_f32, pal.accent_border.gamma_multiply(0.4)),
    );

    let center = rect.center();
    let scale = 1.8;
    let w = c.width * scale;
    let h = c.height * scale;
    let gap = c.gap * scale;

    let alpha = (c.opacity.clamp(0.0, 1.0) * 255.0) as u8;
    let color = Color32::from_rgba_unmultiplied(c.color[0], c.color[1], c.color[2], alpha);
    let border = Color32::from_rgba_unmultiplied(0, 0, 0, alpha);

    if h > 0.0 && alpha > 0 {
        let pips = [
            egui::Rect::from_center_size(
                egui::pos2(center.x, center.y - gap - h / 2.0),
                egui::vec2(w, h),
            ),
            egui::Rect::from_center_size(
                egui::pos2(center.x, center.y + gap + h / 2.0),
                egui::vec2(w, h),
            ),
            egui::Rect::from_center_size(
                egui::pos2(center.x - gap - h / 2.0, center.y),
                egui::vec2(h, w),
            ),
            egui::Rect::from_center_size(
                egui::pos2(center.x + gap + h / 2.0, center.y),
                egui::vec2(h, w),
            ),
        ];
        for pip in pips {
            if c.border {
                painter.rect_filled(pip.expand(1.5), 0.0, border);
            }
            painter.rect_filled(pip, 0.0, color);
        }
    }

    let dot_r = (w / 2.0).max(1.5);
    if c.dot_outline_opacity > 0.0 {
        let a = (c.dot_outline_opacity.clamp(0.0, 1.0) * 255.0) as u8;
        painter.circle_filled(
            center,
            dot_r + 1.5,
            Color32::from_rgba_unmultiplied(0, 0, 0, a),
        );
    }
    if c.dot_opacity > 0.0 {
        let a = (c.dot_opacity.clamp(0.0, 1.0) * 255.0) as u8;
        painter.circle_filled(
            center,
            dot_r,
            Color32::from_rgba_unmultiplied(c.color[0], c.color[1], c.color[2], a),
        );
    }
}

