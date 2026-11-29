//! Вкладка «Конфиги» (`autoexec.cfg` и `video.txt`).

use super::*;

impl LauncherApp {
    // ============================================================ Вкладка 2: Конфиги (autoexec.cfg и video.txt)

    fn read_ae_preset_text(&self, name: &str) -> Option<String> {
        if name == MODE_BUILDER {
            Some(config_gen::build_autoexec(&self.s))
        } else {
            self.cache
                .read()
                .ae_texts
                .get(name)
                .cloned()
                .or_else(|| autoexec_presets::read_preset(name).ok())
        }
    }

    fn read_vid_preset_text(&self, name: &str) -> Option<String> {
        self.cache
            .read()
            .vid_texts
            .get(name)
            .cloned()
            .or_else(|| video_presets::read_preset(name).ok())
    }

    fn ui_new_dashed_card(
        ui: &mut egui::Ui,
        col_w: f32,
        id_salt: &str,
        label: &str,
        tooltip: &str,
        pal: &Palette,
    ) -> bool {
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(col_w, 122.0), egui::Sense::click());
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let hover_t = ui.ctx().animate_bool_with_time_and_easing(
            resp.id.with(("new_cfg_hover", id_salt)),
            resp.hovered(),
            ui.style().animation_time,
            egui::emath::easing::quadratic_out,
        );
        if ui.is_rect_visible(rect) {
            let fill = theme::BG_MANUSCRIPT.lerp_to_gamma(theme::SURFACE_CARD, hover_t);
            ui.painter().rect_filled(rect, 4.0, fill);
            let stroke_col = pal.accent_border.lerp_to_gamma(pal.accent_light, hover_t);
            theme::paint_dashed_rect(
                ui.painter(),
                rect.shrink(1.0),
                egui::Stroke::new(1.3_f32, stroke_col),
                6.0,
                5.0,
            );
            let label_col = theme::TEXT_MUTED.lerp_to_gamma(pal.accent_light, hover_t);
            let ic_r = egui::Rect::from_center_size(
                egui::pos2(rect.center().x, rect.center().y - 12.0),
                egui::vec2(18.0, 18.0),
            );
            theme::paint_icon(ui.painter(), ic_r, Icon::Plus, label_col, 1.6);
            let galley = ui.painter().layout_no_wrap(
                label.to_owned(),
                egui::FontId::proportional(14.0),
                label_col,
            );
            ui.painter().galley(
                egui::pos2(
                    rect.center().x - galley.size().x * 0.5,
                    rect.center().y + 6.0,
                ),
                galley,
                label_col,
            );
        }
        resp.on_hover_text(tooltip).clicked()
    }

    pub(super) fn ui_configs(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let pal = self.palette();

        ui.horizontal(|ui| {
            ui.label(theme::serif_heading("КОНФИГИ", 14.5, pal.accent_light));
            ui.add_space(12.0);
            if theme::deco_chip(
                ui,
                self.config_subtab == ConfigSubTab::Autoexec,
                "autoexec.cfg",
                &pal,
            )
            .clicked()
            {
                self.sfx(UiSound::Click);
                self.config_subtab = ConfigSubTab::Autoexec;
            }
            if theme::deco_chip(
                ui,
                self.config_subtab == ConfigSubTab::Video,
                "video.txt",
                &pal,
            )
            .clicked()
            {
                self.sfx(UiSound::Click);
                self.config_subtab = ConfigSubTab::Video;
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (folder_path, folder_tip) = match self.config_subtab {
                    ConfigSubTab::Autoexec => (
                        Settings::autoexec_presets_dir(),
                        "Открыть папку профилей autoexec.cfg",
                    ),
                    ConfigSubTab::Video => (
                        Settings::video_presets_dir(),
                        "Открыть папку профилей video.txt",
                    ),
                };
                if theme::brass_secondary_button(
                    ui,
                    Some(Icon::Folder),
                    "Открыть папку",
                    egui::vec2(0.0, 28.0),
                    true,
                    &pal,
                )
                .on_hover_text(folder_tip)
                .clicked()
                {
                    self.sfx(UiSound::Click);
                    self.open_dir(folder_path, true);
                }
            });
        });

        ui.add_space(12.0);

        match self.config_subtab {
            ConfigSubTab::Autoexec => self.ui_configs_autoexec(ui, ctx, &pal),
            ConfigSubTab::Video => self.ui_configs_video(ui, ctx, &pal),
        }
    }

    fn ui_configs_autoexec(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        pal: &Palette,
    ) {
        let game = PathBuf::from(&self.s.game_path);
        let active_name = self.s.autoexec_preset.clone();
        let right_reserved = if self.has_autoexec_bak { 370.0 } else { 236.0 };

        // ---- Hero-карточка active autoexec
        theme::card_frame(ui, pal, true, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_max_width((ui.available_width() - right_reserved).max(160.0));
                    ui.label(theme::serif_heading(
                        "АКТИВНЫЙ AUTOEXEC.CFG",
                        10.5,
                        theme::TEXT_MUTED,
                    ));
                    ui.add_space(3.0);
                    let hero_name = if active_name.trim().is_empty() {
                        "Не выбран"
                    } else {
                        active_name.as_str()
                    };
                    ui.add(
                        egui::Label::new(theme::serif_heading(hero_name, 18.0, theme::TEXT_CREAM))
                            .truncate(),
                    );
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        let (dot_col, state_txt) = if !self.paths_game_ok {
                            (theme::CRIMSON, "Укажите папку Deadlock в Настройках")
                        } else if active_name == MODE_BUILDER {
                            (theme::SOUL_TEAL, "Соберётся из настроек Конструктора")
                        } else {
                            (
                                theme::SOUL_TEAL,
                                "Готов к записи в game/citadel/cfg/autoexec.cfg",
                            )
                        };
                        let (r, _) =
                            ui.allocate_exact_size(egui::vec2(8.0, 12.0), egui::Sense::hover());
                        ui.painter().circle_filled(r.center(), 3.2, dot_col);
                        ui.label(RichText::new(state_txt).size(12.5).color(dot_col));
                    });
                });

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::brass_primary_button(
                        ui,
                        Some(Icon::Save),
                        "ЗАПИСАТЬ AUTOEXEC",
                        egui::vec2(215.0, 44.0),
                        true,
                        pal,
                    )
                    .on_hover_text("Записать выбранный autoexec.cfg в папку игры")
                    .clicked()
                    {
                        self.sfx(UiSound::Click);
                        self.write_autoexec();
                    }
                    if self.has_autoexec_bak
                        && theme::brass_secondary_button(
                            ui,
                            Some(Icon::Restore),
                            "Восстановить .bak",
                            egui::vec2(0.0, 44.0),
                            true,
                            pal,
                        )
                        .on_hover_text("Восстановить прежний autoexec.cfg из резервной копии")
                        .clicked()
                    {
                        self.sfx(UiSound::Click);
                        self.send_disk(DiskCmd::RestoreAutoexecBak {
                            game_path: game.clone(),
                        });
                    }
                });
            });
        });

        ui.add_space(12.0);

        // ---- Переключатели автоматизации
        theme::card_frame(ui, pal, false, |ui| {
            if theme::setting_toggle_row(
                ui,
                "Обновлять autoexec.cfg перед каждым запуском",
                "Перезаписывает конфиг активным профилем перед каждым стартом Deadlock.",
                &mut self.s.write_autoexec_on_launch,
                pal,
            )
            .changed()
            {
                self.sfx(UiSound::Toggle);
            }
            ui.add_space(8.0);
            if theme::setting_toggle_row(
                ui,
                "Выполнять при старте игры (+exec autoexec)",
                "Передаёт параметр +exec autoexec, чтобы движок сразу применил команды.",
                &mut self.s.exec_autoexec,
                pal,
            )
            .changed()
            {
                self.sfx(UiSound::Toggle);
            }
        });

        ui.add_space(14.0);
        ui.horizontal(|ui| {
            ui.label(theme::serif_heading(
                "ПРОФИЛИ AUTOEXEC.CFG",
                13.5,
                pal.accent_light,
            ));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::brass_secondary_button(
                    ui,
                    Some(Icon::Edit),
                    "Редактор кода",
                    egui::vec2(0.0, 28.0),
                    true,
                    pal,
                )
                .on_hover_text("Редактор autoexec.cfg с поиском, командами и справочником Deadlock")
                .clicked()
                {
                    self.sfx(UiSound::Click);
                    let target = self.preferred_editor_preset(ConfigKind::Autoexec);
                    self.open_code_editor(ConfigKind::Autoexec, &target);
                }
            });
        });
        ui.add_space(10.0);

        // ---- Сетка профилей autoexec.cfg + Конструктор + кнопка "+ Новый autoexec"
        let avail_w = ui.available_width();
        let gap = 14.0_f32;
        let cols: usize = if avail_w >= 560.0 { 2 } else { 1 };
        let col_w = ((avail_w - gap * (cols.saturating_sub(1) as f32)) / cols as f32).max(220.0);

        enum AeCardCmd {
            Apply(String),
            EditCode(String),
            CopyText(String),
            ExportFile(String),
            Delete(String),
            OpenNewModal,
        }

        let mut card_cmd: Option<AeCardCmd> = None;
        let presets_len = self.ae_presets.len();
        let total_items = presets_len + 2;

        for row_start in (0..total_items).step_by(cols) {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for offset in 0..cols {
                    let idx = row_start + offset;
                    if idx >= total_items {
                        break;
                    }
                    ui.allocate_ui_with_layout(
                        egui::vec2(col_w, 122.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.set_min_width(col_w);
                            ui.set_max_width(col_w);

                            if idx < presets_len + 1 {
                                let entry_opt = self.ae_presets.get(idx);
                                let (name, is_builder) = if let Some(entry) = entry_opt {
                                    (entry.name.as_str(), false)
                                } else {
                                    (MODE_BUILDER, true)
                                };
                                let is_active = name == active_name;

                                theme::card_frame(ui, pal, is_active, |ui| {
                                    ui.horizontal(|ui| {
                                        let title_w = (ui.available_width() - 34.0).max(100.0);
                                        ui.allocate_ui(egui::vec2(title_w, 24.0), |ui| {
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(name)
                                                        .size(15.0)
                                                        .strong()
                                                        .color(theme::TEXT_CREAM),
                                                )
                                                .truncate(),
                                            )
                                            .on_hover_ui(|ui| {
                                                if let Some(entry) = entry_opt {
                                                    ui.label(format!(
                                                        "Изменён: {}\nРазмер: {}",
                                                        entry.modified_label,
                                                        tools::format_size(entry.size_bytes)
                                                    ));
                                                } else {
                                                    ui.label("Собирает autoexec.cfg из настроек графики, прицела и биндов");
                                                }
                                            });
                                        });
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                let dots_resp = theme::dots_menu_button(ui, pal)
                                                    .on_hover_text("Действия с профилем");
                                                let popup_id =
                                                    ui.make_persistent_id(("ae_menu", name));
                                                if dots_resp.clicked() {
                                                    self.sfx(UiSound::Click);
                                                    ui.memory_mut(|m| m.toggle_popup(popup_id));
                                                }
                                                egui::popup_below_widget(
                                                    ui,
                                                    popup_id,
                                                    &dots_resp,
                                                    egui::PopupCloseBehavior::CloseOnClick,
                                                    |ui| {
                                                        ui.set_min_width(178.0);
                                                        let code_lbl = if is_builder {
                                                            "Посмотреть код"
                                                        } else {
                                                            "Редактировать код"
                                                        };
                                                        if ui.button(code_lbl).clicked() {
                                                            card_cmd = Some(AeCardCmd::EditCode(
                                                                name.to_owned(),
                                                            ));
                                                        }
                                                        if ui.button("Скопировать текст").clicked() {
                                                            card_cmd = Some(AeCardCmd::CopyText(
                                                                name.to_owned(),
                                                            ));
                                                        }
                                                        if ui
                                                            .button("Сохранить копию (.cfg)…")
                                                            .clicked()
                                                        {
                                                            card_cmd = Some(AeCardCmd::ExportFile(
                                                                name.to_owned(),
                                                            ));
                                                        }
                                                        ui.separator();
                                                        let can_del = !is_builder
                                                            && name
                                                                != autoexec_presets::PRESET_SHAURMEAW
                                                            && name
                                                                != autoexec_presets::PRESET_VALVE;
                                                        let del_text = RichText::new("Удалить")
                                                            .color(if can_del {
                                                                theme::CRIMSON
                                                            } else {
                                                                theme::TEXT_MUTED
                                                            });
                                                        if ui
                                                            .add_enabled(
                                                                can_del,
                                                                egui::Button::new(del_text),
                                                            )
                                                            .clicked()
                                                        {
                                                            card_cmd = Some(AeCardCmd::Delete(
                                                                name.to_owned(),
                                                            ));
                                                        }
                                                    },
                                                );
                                            },
                                        );
                                    });

                                    ui.add_space(6.0);
                                    if is_active {
                                        theme::badge_pill(ui, "Активен", theme::SOUL_TEAL, true);
                                    } else if is_builder {
                                        theme::badge_pill(ui, "Конструктор", pal.accent, false);
                                    } else {
                                        theme::badge_pill(ui, "Готов", theme::TEXT_MUTED, false);
                                    }

                                    ui.add_space(10.0);
                                    let btn_lbl = if is_active {
                                        "Записать снова"
                                    } else {
                                        "Выбрать"
                                    };
                                    if theme::brass_secondary_button(
                                        ui,
                                        None,
                                        btn_lbl,
                                        egui::vec2(ui.available_width(), 30.0),
                                        true,
                                        pal,
                                    )
                                    .clicked()
                                    {
                                        card_cmd = Some(AeCardCmd::Apply(name.to_owned()));
                                    }
                                });
                            } else if Self::ui_new_dashed_card(
                                ui,
                                col_w,
                                "ae",
                                "Новый autoexec",
                                "Сохранить текущий autoexec.cfg игры или импортировать .cfg",
                                pal,
                            ) {
                                card_cmd = Some(AeCardCmd::OpenNewModal);
                            }
                        },
                    );
                }
            });
            ui.add_space(gap);
        }

        match card_cmd {
            Some(AeCardCmd::Apply(name)) => {
                self.sfx(UiSound::Click);
                if !self.ae_editor_dirty || self.selected_ae_preset == name {
                    self.select_ae_preset(&name);
                }
                self.apply_ae_preset(&name);
            }
            Some(AeCardCmd::EditCode(name)) => {
                self.sfx(UiSound::Click);
                self.open_code_editor(ConfigKind::Autoexec, &name);
            }
            Some(AeCardCmd::CopyText(name)) => {
                if let Some(body) = self.read_ae_preset_text(&name) {
                    ctx.copy_text(body);
                    self.sfx(UiSound::Success);
                    self.set_status(true, format!("Текст «{name}» скопирован в буфер обмена"));
                } else {
                    self.sfx(UiSound::Error);
                    self.set_status(false, "Не удалось прочитать содержимое профиля");
                }
            }
            Some(AeCardCmd::ExportFile(name)) => {
                self.sfx(UiSound::Click);
                let text = self.read_ae_preset_text(&name).unwrap_or_default();
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("Config", &["cfg", "txt"])
                    .set_file_name(format!("{name}.cfg"))
                    .save_file()
                {
                    if let Err(e) =
                        crate::fs_safe::atomic_write_with_retry(&path, text.as_bytes())
                    {
                        self.sfx(UiSound::Error);
                        self.set_status(false, format!("Не удалось сохранить файл: {e}"));
                    } else {
                        self.sfx(UiSound::Success);
                        self.set_status(true, format!("Копия сохранена: {}", path.display()));
                    }
                }
            }
            Some(AeCardCmd::Delete(name)) => {
                self.sfx(UiSound::Click);
                if self.s.autoexec_preset == name {
                    self.s.autoexec_preset = autoexec_presets::PRESET_SHAURMEAW.to_owned();
                    self.select_ae_preset(autoexec_presets::PRESET_SHAURMEAW);
                }
                self.send_disk(DiskCmd::DeleteAePreset {
                    name,
                    game_path: game,
                });
            }
            Some(AeCardCmd::OpenNewModal) => {
                self.sfx(UiSound::Click);
                self.new_cfg_modal = Some(ConfigSubTab::Autoexec);
            }
            None => {}
        }

        // ---- Сворачиваемый конструктор графики, лимита FPS, прицела и биндов
        theme::card_frame(ui, pal, false, |ui| {
            egui::CollapsingHeader::new("Конструктор графики, лимита FPS, прицела и биндов")
                .id_salt("cfg_ae_builder")
                .default_open(false)
                .show(ui, |ui| {
                    ui.add_space(6.0);
                    self.ui_builder_controls(ui, pal);
                });
        });
    }

    fn ui_configs_video(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, pal: &Palette) {
        let game = PathBuf::from(&self.s.game_path);
        let steam_dir = PathBuf::from(&self.s.steam_path);
        let active_name = self.s.video_preset.clone();
        let targets_count = self.vid_targets.len();
        let targets_tip = if self.vid_targets.is_empty() {
            "Папки Steam userdata или citadel\\cfg пока не найдены".to_owned()
        } else {
            self.vid_targets
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join("\n")
        };

        // ---- Hero-карточка active video.txt
        theme::card_frame(ui, pal, true, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_max_width((ui.available_width() - 375.0).max(160.0));
                    ui.label(theme::serif_heading(
                        "АКТИВНЫЙ VIDEO.TXT",
                        10.5,
                        theme::TEXT_MUTED,
                    ));
                    ui.add_space(3.0);
                    let hero_name = if active_name.trim().is_empty() {
                        "Не выбран"
                    } else {
                        active_name.as_str()
                    };
                    ui.add(
                        egui::Label::new(theme::serif_heading(hero_name, 18.0, theme::TEXT_CREAM))
                            .truncate(),
                    );
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        let (dot_col, state_txt) = if targets_count == 0 {
                            (
                                theme::CRIMSON,
                                "Файлы video.txt не найдены — проверьте папку Steam/игры".to_owned(),
                            )
                        } else {
                            (
                                theme::SOUL_TEAL,
                                format!("Целевых файлов video.txt: {targets_count}"),
                            )
                        };
                        let (r, _) =
                            ui.allocate_exact_size(egui::vec2(8.0, 12.0), egui::Sense::hover());
                        ui.painter().circle_filled(r.center(), 3.2, dot_col);
                        ui.label(RichText::new(state_txt).size(12.5).color(dot_col))
                            .on_hover_text(targets_tip);
                    });
                });

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::brass_primary_button(
                        ui,
                        Some(Icon::Play),
                        "ПРИМЕНИТЬ VIDEO.TXT",
                        egui::vec2(215.0, 44.0),
                        !active_name.trim().is_empty(),
                        pal,
                    )
                    .on_hover_text("Записать выбранные настройки видео для Deadlock")
                    .clicked()
                    {
                        self.sfx(UiSound::Click);
                        self.select_vid_preset(&active_name);
                        self.apply_vid_preset(&active_name);
                    }
                    if theme::brass_secondary_button(
                        ui,
                        Some(Icon::Restore),
                        "Сбросить к Valve",
                        egui::vec2(0.0, 44.0),
                        true,
                        pal,
                    )
                    .on_hover_text("Удалит video.txt, чтобы Deadlock заново создал настройки экрана")
                    .clicked()
                    {
                        self.sfx(UiSound::Click);
                        self.send_disk(DiskCmd::ResetVidAutogen {
                            settings: Box::new(self.s.clone()),
                        });
                    }
                });
            });
        });

        ui.add_space(12.0);

        // ---- Параметры video.txt
        theme::card_frame(ui, pal, false, |ui| {
            if theme::setting_toggle_row(
                ui,
                "Применять video.txt перед каждым запуском",
                "Обновляет файл video.txt выбранным профилем при старте Deadlock.",
                &mut self.s.write_video_on_launch,
                pal,
            )
            .changed()
            {
                self.sfx(UiSound::Toggle);
            }
            ui.add_space(8.0);
            if theme::setting_toggle_row(
                ui,
                "Сохранять ID вашей видеокарты (VendorID / DeviceID)",
                "Не даёт игре сбросить настройки при переносе конфига с чужого ПК.",
                &mut self.s.video_preserve_gpu_ids,
                pal,
            )
            .changed()
            {
                self.sfx(UiSound::Toggle);
            }
            ui.add_space(8.0);
            if theme::setting_toggle_row(
                ui,
                "Сохранять текущее разрешение экрана и герцовку",
                "Оставляет ваше родное разрешение и частоту экрана вместо значений из пресета.",
                &mut self.s.video_preserve_resolution,
                pal,
            )
            .changed()
            {
                self.sfx(UiSound::Toggle);
            }
            ui.add_space(8.0);
            if theme::setting_toggle_row(
                ui,
                "Применять для всех аккаунтов Steam на ПК",
                "Записывает video.txt сразу во все найденные профили Steam userdata.",
                &mut self.s.video_apply_all_accounts,
                pal,
            )
            .changed()
            {
                self.sfx(UiSound::Toggle);
                self.refresh_vid_targets();
            }
            ui.add_space(8.0);
            if theme::setting_toggle_row(
                ui,
                "Защита от перезаписи игрой (Только чтение)",
                "Ставит атрибут «Только для чтения», чтобы Deadlock не перезаписывал настройки видео.",
                &mut self.s.video_set_readonly,
                pal,
            )
            .changed()
            {
                self.sfx(UiSound::Toggle);
            }
        });

        ui.add_space(14.0);
        ui.horizontal(|ui| {
            ui.label(theme::serif_heading(
                "ПРОФИЛИ VIDEO.TXT",
                13.5,
                pal.accent_light,
            ));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::brass_secondary_button(
                    ui,
                    Some(Icon::Edit),
                    "Редактор кода",
                    egui::vec2(0.0, 28.0),
                    true,
                    pal,
                )
                .on_hover_text("Редактор video.txt с поиском, параметрами графики и справочником")
                .clicked()
                {
                    self.sfx(UiSound::Click);
                    let target = self.preferred_editor_preset(ConfigKind::Video);
                    self.open_code_editor(ConfigKind::Video, &target);
                }
            });
        });
        ui.add_space(10.0);

        // ---- Сетка профилей video.txt + кнопка "+ Новый video.txt"
        let avail_w = ui.available_width();
        let gap = 14.0_f32;
        let cols: usize = if avail_w >= 560.0 { 2 } else { 1 };
        let col_w = ((avail_w - gap * (cols.saturating_sub(1) as f32)) / cols as f32).max(220.0);

        enum VidCardCmd {
            Apply(String),
            EditCode(String),
            CopyText(String),
            ExportFile(String),
            Delete(String),
            OpenNewModal,
        }

        let mut card_cmd: Option<VidCardCmd> = None;
        let total_items = self.vid_presets.len() + 1;

        for row_start in (0..total_items).step_by(cols) {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for offset in 0..cols {
                    let idx = row_start + offset;
                    if idx >= total_items {
                        break;
                    }
                    ui.allocate_ui_with_layout(
                        egui::vec2(col_w, 122.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.set_min_width(col_w);
                            ui.set_max_width(col_w);

                            if let Some(entry) = self.vid_presets.get(idx) {
                                let is_active = entry.name == active_name;
                                theme::card_frame(ui, pal, is_active, |ui| {
                                    ui.horizontal(|ui| {
                                        let title_w = (ui.available_width() - 34.0).max(100.0);
                                        ui.allocate_ui(egui::vec2(title_w, 24.0), |ui| {
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(&entry.name)
                                                        .size(15.0)
                                                        .strong()
                                                        .color(theme::TEXT_CREAM),
                                                )
                                                .truncate(),
                                            )
                                            .on_hover_ui(|ui| {
                                                ui.label(format!(
                                                    "Изменён: {}\nРазмер: {}",
                                                    entry.modified_label,
                                                    tools::format_size(entry.size_bytes)
                                                ));
                                            });
                                        });
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                let dots_resp = theme::dots_menu_button(ui, pal)
                                                    .on_hover_text("Действия с профилем");
                                                let popup_id = ui
                                                    .make_persistent_id(("vid_menu", &entry.name));
                                                if dots_resp.clicked() {
                                                    self.sfx(UiSound::Click);
                                                    ui.memory_mut(|m| m.toggle_popup(popup_id));
                                                }
                                                egui::popup_below_widget(
                                                    ui,
                                                    popup_id,
                                                    &dots_resp,
                                                    egui::PopupCloseBehavior::CloseOnClick,
                                                    |ui| {
                                                        ui.set_min_width(178.0);
                                                        if ui.button("Редактировать код").clicked() {
                                                            card_cmd = Some(VidCardCmd::EditCode(
                                                                entry.name.clone(),
                                                            ));
                                                        }
                                                        if ui.button("Скопировать текст").clicked() {
                                                            card_cmd = Some(VidCardCmd::CopyText(
                                                                entry.name.clone(),
                                                            ));
                                                        }
                                                        if ui
                                                            .button("Сохранить копию (.txt)…")
                                                            .clicked()
                                                        {
                                                            card_cmd =
                                                                Some(VidCardCmd::ExportFile(
                                                                    entry.name.clone(),
                                                                ));
                                                        }
                                                        ui.separator();
                                                        let can_del = entry.name
                                                            != video_presets::PRESET_SHAURMEAW
                                                            && entry.name
                                                                != video_presets::PRESET_VALVE;
                                                        let del_text = RichText::new("Удалить")
                                                            .color(if can_del {
                                                                theme::CRIMSON
                                                            } else {
                                                                theme::TEXT_MUTED
                                                            });
                                                        if ui
                                                            .add_enabled(
                                                                can_del,
                                                                egui::Button::new(del_text),
                                                            )
                                                            .clicked()
                                                        {
                                                            card_cmd = Some(VidCardCmd::Delete(
                                                                entry.name.clone(),
                                                            ));
                                                        }
                                                    },
                                                );
                                            },
                                        );
                                    });

                                    ui.add_space(6.0);
                                    if is_active {
                                        theme::badge_pill(ui, "Активен", theme::SOUL_TEAL, true);
                                    } else {
                                        theme::badge_pill(ui, "Готов", theme::TEXT_MUTED, false);
                                    }

                                    ui.add_space(10.0);
                                    let btn_lbl = if is_active {
                                        "Применить снова"
                                    } else {
                                        "Выбрать"
                                    };
                                    if theme::brass_secondary_button(
                                        ui,
                                        None,
                                        btn_lbl,
                                        egui::vec2(ui.available_width(), 30.0),
                                        true,
                                        pal,
                                    )
                                    .clicked()
                                    {
                                        card_cmd = Some(VidCardCmd::Apply(entry.name.clone()));
                                    }
                                });
                            } else if Self::ui_new_dashed_card(
                                ui,
                                col_w,
                                "vid",
                                "Новый video.txt",
                                "Сохранить текущий video.txt игры или импортировать .txt/.cfg",
                                pal,
                            ) {
                                card_cmd = Some(VidCardCmd::OpenNewModal);
                            }
                        },
                    );
                }
            });
            ui.add_space(gap);
        }

        match card_cmd {
            Some(VidCardCmd::Apply(name)) => {
                self.sfx(UiSound::Click);
                if !self.vid_editor_dirty || self.selected_vid_preset == name {
                    self.select_vid_preset(&name);
                }
                self.apply_vid_preset(&name);
            }
            Some(VidCardCmd::EditCode(name)) => {
                self.sfx(UiSound::Click);
                self.open_code_editor(ConfigKind::Video, &name);
            }
            Some(VidCardCmd::CopyText(name)) => {
                if let Some(body) = self.read_vid_preset_text(&name) {
                    ctx.copy_text(body);
                    self.sfx(UiSound::Success);
                    self.set_status(true, format!("Текст «{name}» скопирован в буфер обмена"));
                } else {
                    self.sfx(UiSound::Error);
                    self.set_status(false, "Не удалось прочитать содержимое профиля");
                }
            }
            Some(VidCardCmd::ExportFile(name)) => {
                self.sfx(UiSound::Click);
                let text = self.read_vid_preset_text(&name).unwrap_or_default();
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("Video config", &["txt", "cfg"])
                    .set_file_name(format!("{name}.txt"))
                    .save_file()
                {
                    if let Err(e) =
                        crate::fs_safe::atomic_write_with_retry(&path, text.as_bytes())
                    {
                        self.sfx(UiSound::Error);
                        self.set_status(false, format!("Не удалось сохранить файл: {e}"));
                    } else {
                        self.sfx(UiSound::Success);
                        self.set_status(true, format!("Копия сохранена: {}", path.display()));
                    }
                }
            }
            Some(VidCardCmd::Delete(name)) => {
                self.sfx(UiSound::Click);
                if self.s.video_preset == name {
                    self.s.video_preset = video_presets::PRESET_SHAURMEAW.to_owned();
                    self.select_vid_preset(video_presets::PRESET_SHAURMEAW);
                }
                self.send_disk(DiskCmd::DeleteVidPreset {
                    name,
                    steam_path: steam_dir,
                    game_path: game,
                    apply_all: self.s.video_apply_all_accounts,
                });
            }
            Some(VidCardCmd::OpenNewModal) => {
                self.sfx(UiSound::Click);
                self.new_cfg_modal = Some(ConfigSubTab::Video);
            }
            None => {}
        }
    }

}
