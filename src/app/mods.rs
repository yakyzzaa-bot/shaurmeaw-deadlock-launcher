//! Вкладка «Моды (.vpk)» с поддержкой Drag & Drop и проверкой целостности.

use super::*;

impl LauncherApp {
    // ============================================================ Вкладка 3: Моды (.vpk)

    pub(super) fn ui_mods(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let pal = self.palette();
        let game = PathBuf::from(&self.s.game_path);

        ui.horizontal(|ui| {
            ui.label(theme::serif_heading(
                "МОДЫ (.VPK)",
                14.5,
                pal.accent_light,
            ));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let dots_resp =
                    theme::dots_menu_button(ui, &pal).on_hover_text("Дополнительные действия");
                let popup_id = ui.make_persistent_id("mods_header_menu");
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
                        ui.set_min_width(220.0);
                        if ui.button("Обновить список").clicked() {
                            self.sfx(UiSound::Click);
                            self.refresh_addons();
                        }
                        if ui
                            .add_enabled(
                                !self.addon_mods.is_empty() && !self.hashing_addons,
                                egui::Button::new(if self.hashing_addons {
                                    "Проверка файлов…"
                                } else {
                                    "Проверить целостность (.vpk)"
                                }),
                            )
                            .clicked()
                        {
                            self.ensure_background_services();
                            if self.io_worker.is_some() {
                                self.hashing_addons = true;
                                self.set_status(true, "Проверка целостности установленных модов…");
                                if let Some(ref w) = self.io_worker {
                                    w.send_heavy(HeavyCmd::HashAddonsParallel {
                                        game_path: game.clone(),
                                    });
                                }
                            } else {
                                self.sfx(UiSound::Error);
                                self.set_status(false, "Фоновый обработчик ещё не готов");
                            }
                        }
                        ui.separator();
                        let can_valve = !self.is_game_running() && !self.is_bg_busy();
                        if ui
                            .add_enabled(
                                can_valve,
                                egui::Button::new(
                                    RichText::new("Полный возврат в оригинал Valve")
                                        .color(theme::CRIMSON),
                                ),
                            )
                            .on_hover_text(
                                "Отключит все .vpk моды (в .disabled), восстановит gameinfo.gi/autoexec/video и уберёт -condebug из Steam",
                            )
                            .clicked()
                        {
                            self.reset_all_to_valve();
                        }
                    },
                );

                if theme::brass_secondary_button(
                    ui,
                    Some(Icon::Folder),
                    "Открыть папку",
                    egui::vec2(0.0, 28.0),
                    true,
                    &pal,
                )
                .on_hover_text("Открыть папку модов игры (addons)")
                .clicked()
                {
                    self.open_dir(tools::addons_dir(&game), true);
                }
            });
        });

        ui.add_space(12.0);

        // ---- Зона Drag & Drop сверху
        let hovering_file = ctx.input(|i| !i.raw.hovered_files.is_empty());
        let drop_w = ui.available_width();
        let (drop_rect, drop_resp) =
            ui.allocate_exact_size(egui::vec2(drop_w, 92.0), egui::Sense::click());
        if drop_resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let drop_hover_t = ui.ctx().animate_bool_with_time_and_easing(
            drop_resp.id.with("drop_zone"),
            drop_resp.hovered() || hovering_file,
            ui.style().animation_time,
            egui::emath::easing::quadratic_out,
        );
        if ui.is_rect_visible(drop_rect) {
            let p = ui.painter();
            let fill = if hovering_file {
                theme::BG_MANUSCRIPT.lerp_to_gamma(Color32::from_rgb(20, 38, 34), 0.85)
            } else {
                theme::BG_MANUSCRIPT.lerp_to_gamma(theme::SURFACE_CARD, drop_hover_t)
            };
            p.rect_filled(drop_rect, 4.0, fill);
            let stroke_col = if hovering_file {
                theme::SOUL_TEAL
            } else {
                pal.accent_border.lerp_to_gamma(pal.accent_light, drop_hover_t)
            };
            theme::paint_dashed_rect(
                p,
                drop_rect.shrink(1.0),
                egui::Stroke::new(if hovering_file { 1.8_f32 } else { 1.3_f32 }, stroke_col),
                7.0,
                5.0,
            );

            let title_col = if hovering_file {
                theme::SOUL_TEAL
            } else {
                theme::TEXT_CREAM
            };
            let ic_rect = egui::Rect::from_center_size(
                egui::pos2(drop_rect.center().x, drop_rect.center().y - 16.0),
                egui::vec2(20.0, 20.0),
            );
            theme::paint_icon(p, ic_rect, Icon::Drop, stroke_col, 1.6);

            let g1 = p.layout_no_wrap(
                "Перетащите файлы .vpk сюда для установки мода".to_owned(),
                egui::FontId::proportional(14.0),
                title_col,
            );
            p.galley(
                egui::pos2(drop_rect.center().x - g1.size().x * 0.5, drop_rect.center().y),
                g1,
                title_col,
            );
            let g2 = p.layout_no_wrap(
                "или нажмите, чтобы выбрать файл с компьютера".to_owned(),
                egui::FontId::proportional(11.5),
                theme::TEXT_MUTED,
            );
            p.galley(
                egui::pos2(drop_rect.center().x - g2.size().x * 0.5, drop_rect.center().y + 18.0),
                g2,
                theme::TEXT_MUTED,
            );
        }
        if drop_resp.clicked() {
            self.sfx(UiSound::Click);
            if let Some(files) = rfd::FileDialog::new()
                .add_filter("Моды Deadlock (.vpk)", &["vpk"])
                .pick_files()
            {
                if !files.is_empty() {
                    self.send_disk(DiskCmd::InstallDroppedFiles {
                        paths: files,
                        game_path: game.clone(),
                    });
                }
            }
        }

        if self.dmm_conflicts > 0 {
            ui.add_space(10.0);
            theme::accent_banner_frame(
                ui,
                Color32::from_rgb(38, 22, 24),
                theme::CRIMSON,
                |ui| {
                    ui.horizontal(|ui| {
                        let (ic_r, _) = ui.allocate_exact_size(
                            egui::vec2(14.0, 14.0),
                            egui::Sense::hover(),
                        );
                        theme::paint_icon(ui.painter(), ic_r, Icon::Alert, theme::CRIMSON, 1.5);
                        theme::badge_pill(ui, "Конфликт", theme::CRIMSON, false);
                        ui.label(
                            RichText::new(format!(
                                "Обнаружено возможных пересечений модов: {}",
                                self.dmm_conflicts
                            ))
                            .color(theme::TEXT_CREAM),
                        );
                    });
                },
            );
        }

        ui.add_space(14.0);
        ui.label(theme::serif_heading(
            "УСТАНОВЛЕННЫЕ МОДЫ (.VPK)",
            12.5,
            pal.accent_light,
        ));
        ui.add_space(8.0);

        if self.addon_mods.is_empty() {
            theme::card_frame(ui, &pal, false, |ui| {
                ui.label(
                    RichText::new("Пока нет ни одного установленного .vpk мода.")
                        .color(theme::TEXT_MUTED),
                );
            });
        } else {
            let mut toggle_mod_path: Option<PathBuf> = None;
            for entry in &self.addon_mods {
                let mut tip = format!("Размер: {}", tools::format_size(entry.size_bytes));
                if let Some(hex) = self.addon_hashes.get(&entry.path) {
                    let short = hex.get(..12).unwrap_or(hex.as_str());
                    tip.push_str(&format!("\nКонтрольная сумма: {short}…"));
                }
                theme::card_frame(ui, &pal, entry.enabled, |ui| {
                    let mut on = entry.enabled;
                    if theme::setting_toggle_row(ui, &entry.name, &tip, &mut on, &pal).changed() {
                        toggle_mod_path = Some(entry.path.clone());
                    }
                });
                ui.add_space(8.0);
            }
            if let Some(path) = toggle_mod_path {
                self.sfx(UiSound::Toggle);
                self.send_disk(DiskCmd::ToggleAddonMod {
                    path,
                    game_path: game,
                });
            }
        }
    }

}
