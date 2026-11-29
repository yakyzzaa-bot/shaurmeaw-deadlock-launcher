//! Вкладка «Главная» и кнопки быстрого исправления `-condebug`.

use super::*;

impl LauncherApp {
    pub(super) fn ui_home(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let pal = self.palette();
        let game = PathBuf::from(&self.s.game_path);
        let game_up = self.is_game_running();
        let active_name = self.s.gameinfo.active_preset.clone();
        let bg_busy = self.is_bg_busy();
        if let Some(ref rpc) = self.discord_rpc {
            rpc.snapshot_if_changed(&mut self.cached_rpc_rev, &mut self.cached_rpc_snap);
        }

        // ---- 1. Верхняя карточка запуска (Hero Card)
        theme::card_frame(ui, &pal, true, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_max_width((ui.available_width() - 252.0).max(180.0));
                    ui.label(theme::serif_heading(
                        "АКТИВНЫЙ ПРОФИЛЬ",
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
                        egui::Label::new(theme::serif_heading(hero_name, 19.0, theme::TEXT_CREAM))
                            .truncate(),
                    );
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        let (dot_col, state_txt) = if !self.paths_game_ok {
                            (theme::CRIMSON, "Укажите папку игры в Настройках")
                        } else if game_up {
                            (theme::SOUL_TEAL, "Deadlock сейчас запущен")
                        } else {
                            (theme::SOUL_TEAL, "Готов к запуску")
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
                        Some(Icon::Play),
                        "ИГРАТЬ В DEADLOCK",
                        egui::vec2(236.0, 48.0),
                        true,
                        &pal,
                    )
                    .on_hover_text("Запустить Deadlock с выбранным профилем конфигурации")
                    .clicked()
                    {
                        self.play();
                    }
                });
            });
        });

        if self.s.discord_rpc.enabled
            && self.s.discord_rpc.show_hero
            && self.cached_rpc_snap.missing_condebug
        {
            let mut home_condebug_act = CondebugFixAction::None;
            ui.add_space(12.0);
            theme::card_frame(ui, &pal, false, |ui| {
                ui.label(
                    RichText::new(
                        "⚠ Игра запущена из Steam без -condebug — смена героя не видна в Discord",
                    )
                    .color(pal.accent_light)
                    .strong()
                    .size(12.5),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "Нажмите «Перезапустить с -condebug» сейчас или один раз пропишите флаг в параметры запуска Steam, чтобы герои определялись даже при старте из библиотеки Steam.",
                    )
                    .color(theme::TEXT_MUTED)
                    .small(),
                );
                ui.add_space(8.0);
                home_condebug_act = render_condebug_fix_buttons(ui, &pal, bg_busy, false);
            });
            match home_condebug_act {
                CondebugFixAction::Relaunch => self.relaunch_with_condebug(),
                CondebugFixAction::InstallSteam => self.install_condebug_to_steam(),
                CondebugFixAction::CopyFlag | CondebugFixAction::None => {}
            }
        }

        ui.add_space(14.0);

        // ---- 2. Компактный заголовок сетки пресетов
        ui.horizontal(|ui| {
            ui.label(theme::serif_heading("ПРОФИЛИ", 13.5, pal.accent_light));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::brass_secondary_button(
                    ui,
                    Some(Icon::Settings),
                    "Твики и бэкапы",
                    egui::vec2(0.0, 28.0),
                    true,
                    &pal,
                )
                .on_hover_text("Угол обзора (FOV), визуальные настройки и архив резервных копий")
                .clicked()
                {
                    self.sfx(UiSound::Click);
                    self.gi_tweaks_modal_open = true;
                }
                if theme::brass_secondary_button(
                    ui,
                    Some(Icon::Edit),
                    "Редактор кода",
                    egui::vec2(0.0, 28.0),
                    true,
                    &pal,
                )
                .on_hover_text("Удобный редактор gameinfo.gi с поиском, командами и справочником")
                .clicked()
                {
                    self.sfx(UiSound::Click);
                    let target = self.preferred_editor_preset(ConfigKind::GameInfo);
                    self.open_code_editor(ConfigKind::GameInfo, &target);
                }
            });
        });
        ui.add_space(10.0);

        // ---- 3. Сетка карточек пресетов (2 колонки, максимум 3 элемента + кнопка «...»)
        let presets_count = self.gi_presets.len();
        let avail_w = ui.available_width();
        let gap = 14.0_f32;
        let cols: usize = if avail_w >= 560.0 { 2 } else { 1 };
        let col_w = ((avail_w - gap * (cols.saturating_sub(1) as f32)) / cols as f32).max(220.0);

        enum CardCmd {
            Apply(String),
            EditCode(String),
            Rename(String),
            Share(String),
            RefreshUrl(String),
            ExportFile(String),
            Delete(String),
            OpenNewModal,
        }

        let mut card_cmd: Option<CardCmd> = None;
        let total_items = presets_count + 1;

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

                            if let Some(entry) = self.gi_presets.get(idx) {
                                let is_active = entry.name == active_name;
                                theme::card_frame(ui, &pal, is_active, |ui| {
                                    // Элемент 1: Название пресета + меню «...» в углу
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
                                                let dots_resp = theme::dots_menu_button(ui, &pal)
                                                    .on_hover_text("Действия с профилем");
                                                let popup_id = ui
                                                    .make_persistent_id(("gi_menu", &entry.name));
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
                                                        if ui.button("Редактировать код").clicked()
                                                        {
                                                            card_cmd = Some(CardCmd::EditCode(
                                                                entry.name.clone(),
                                                            ));
                                                        }
                                                        if ui.button("Переименовать").clicked() {
                                                            card_cmd = Some(CardCmd::Rename(
                                                                entry.name.clone(),
                                                            ));
                                                        }
                                                        if ui
                                                            .button("Поделиться ссылкой")
                                                            .clicked()
                                                        {
                                                            card_cmd = Some(CardCmd::Share(
                                                                entry.name.clone(),
                                                            ));
                                                        }
                                                        if entry.source_url.is_some()
                                                            && ui
                                                                .add_enabled(
                                                                    !bg_busy,
                                                                    egui::Button::new(
                                                                        "Обновить из сети",
                                                                    ),
                                                                )
                                                                .clicked()
                                                        {
                                                            card_cmd = Some(CardCmd::RefreshUrl(
                                                                entry.name.clone(),
                                                            ));
                                                        }
                                                        if ui
                                                            .button("Сохранить копию (.gi)…")
                                                            .clicked()
                                                        {
                                                            card_cmd = Some(CardCmd::ExportFile(
                                                                entry.name.clone(),
                                                            ));
                                                        }
                                                        ui.separator();
                                                        let can_del = presets_count > 1;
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
                                                            card_cmd = Some(CardCmd::Delete(
                                                                entry.name.clone(),
                                                            ));
                                                        }
                                                    },
                                                );
                                            },
                                        );
                                    });

                                    ui.add_space(6.0);

                                    // Элемент 2: Короткий тег статуса
                                    if is_active {
                                        theme::badge_pill(ui, "Активен", theme::SOUL_TEAL, true);
                                    } else if entry.source_url.is_some() {
                                        theme::badge_pill(ui, "Обновлён", pal.accent, false);
                                    } else {
                                        theme::badge_pill(ui, "Готов", theme::TEXT_MUTED, false);
                                    }

                                    ui.add_space(10.0);

                                    // Элемент 3: Одна кнопка действия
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
                                        &pal,
                                    )
                                    .clicked()
                                    {
                                        card_cmd = Some(CardCmd::Apply(entry.name.clone()));
                                    }
                                });
                            } else {
                                // Карточка «+ Новый пресет» с пунктирной латунной рамкой
                                let (rect, resp) = ui.allocate_exact_size(
                                    egui::vec2(col_w, 122.0),
                                    egui::Sense::click(),
                                );
                                if resp.hovered() {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                                let hover_t = ui.ctx().animate_bool_with_time_and_easing(
                                    resp.id.with("new_card_hover"),
                                    resp.hovered(),
                                    ui.style().animation_time,
                                    egui::emath::easing::quadratic_out,
                                );
                                if ui.is_rect_visible(rect) {
                                    let fill = theme::BG_MANUSCRIPT
                                        .lerp_to_gamma(theme::SURFACE_CARD, hover_t);
                                    ui.painter().rect_filled(rect, 4.0, fill);
                                    let stroke_col =
                                        pal.accent_border.lerp_to_gamma(pal.accent_light, hover_t);
                                    theme::paint_dashed_rect(
                                        ui.painter(),
                                        rect.shrink(1.0),
                                        egui::Stroke::new(1.3_f32, stroke_col),
                                        6.0,
                                        5.0,
                                    );
                                    let label_col =
                                        theme::TEXT_MUTED.lerp_to_gamma(pal.accent_light, hover_t);
                                    let ic_r = egui::Rect::from_center_size(
                                        egui::pos2(rect.center().x, rect.center().y - 12.0),
                                        egui::vec2(18.0, 18.0),
                                    );
                                    theme::paint_icon(ui.painter(), ic_r, Icon::Plus, label_col, 1.6);
                                    let galley = ui.painter().layout_no_wrap(
                                        "Новый пресет".to_owned(),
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
                                if resp
                                    .on_hover_text("Создать, импортировать или загрузить пресет по ссылке")
                                    .clicked()
                                {
                                    card_cmd = Some(CardCmd::OpenNewModal);
                                }
                            }
                        },
                    );
                }
            });
            ui.add_space(gap);
        }

        match card_cmd {
            Some(CardCmd::Apply(name)) => {
                self.sfx(UiSound::Click);
                if !self.gi_editor_dirty || self.selected_gi_preset == name {
                    self.select_gi_preset(&name);
                }
                self.apply_gi_preset(&name);
            }
            Some(CardCmd::EditCode(name)) => {
                self.sfx(UiSound::Click);
                self.open_code_editor(ConfigKind::GameInfo, &name);
            }
            Some(CardCmd::Rename(name)) => {
                self.sfx(UiSound::Click);
                self.select_gi_preset(&name);
                self.rename_gi_name = name.clone();
                self.rename_modal_target = Some(name);
            }
            Some(CardCmd::Share(name)) => {
                let url_opt = self
                    .gi_presets
                    .iter()
                    .find(|p| p.name == name)
                    .and_then(|p| p.source_url.clone());
                if let Some(url) = url_opt {
                    ctx.copy_text(url);
                    self.sfx(UiSound::Success);
                    self.set_status(true, format!("Ссылка на пресет «{name}» скопирована"));
                } else {
                    let text = self
                        .cache
                        .read()
                        .gi_texts
                        .get(&name)
                        .cloned()
                        .or_else(|| gameinfo_presets::read_preset(&name).ok());
                    if let Some(body) = text {
                        ctx.copy_text(body);
                        self.sfx(UiSound::Success);
                        self.set_status(
                            true,
                            format!("Текст пресета «{name}» скопирован для отправки"),
                        );
                    } else {
                        self.sfx(UiSound::Error);
                        self.set_status(false, "Не удалось прочитать содержимое пресета");
                    }
                }
            }
            Some(CardCmd::RefreshUrl(name)) => {
                self.sfx(UiSound::Click);
                self.send_heavy(
                    &format!("Обновление «{name}»"),
                    HeavyCmd::RefreshGiUrl {
                        name,
                        steam_path: PathBuf::from(&self.s.steam_path),
                        game_path: game.clone(),
                    },
                );
            }
            Some(CardCmd::ExportFile(name)) => {
                self.sfx(UiSound::Click);
                let text = self
                    .cache
                    .read()
                    .gi_texts
                    .get(&name)
                    .cloned()
                    .or_else(|| gameinfo_presets::read_preset(&name).ok())
                    .unwrap_or_default();
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("GameInfo", &["gi", "txt"])
                    .set_file_name(format!("{name}.gi"))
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
            Some(CardCmd::Delete(name)) => {
                self.sfx(UiSound::Click);
                self.send_disk(DiskCmd::DeleteGiPreset {
                    name,
                    steam_path: PathBuf::from(&self.s.steam_path),
                    game_path: game,
                });
            }
            Some(CardCmd::OpenNewModal) => {
                self.sfx(UiSound::Click);
                self.new_preset_modal_open = true;
            }
            None => {}
        }
    }

}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CondebugFixAction {
    None,
    Relaunch,
    InstallSteam,
    CopyFlag,
}

pub(super) fn render_condebug_fix_buttons(
    ui: &mut egui::Ui,
    pal: &theme::Palette,
    bg_busy: bool,
    show_copy: bool,
) -> CondebugFixAction {
    let mut act = CondebugFixAction::None;
    ui.horizontal_wrapped(|ui| {
        if theme::brass_secondary_button(
            ui,
            Some(Icon::Refresh),
            "Перезапустить с -condebug",
            egui::vec2(0.0, 26.0),
            !bg_busy,
            pal,
        )
        .on_hover_text("Закрыть текущую игру и сразу запустить её с флагом -condebug через Steam")
        .clicked()
        {
            act = CondebugFixAction::Relaunch;
        }
        if theme::brass_secondary_button(
            ui,
            Some(Icon::Settings),
            "Прописать в Steam навсегда",
            egui::vec2(0.0, 26.0),
            !bg_busy,
            pal,
        )
        .on_hover_text(
            "Перезапустит Steam, добавит -condebug в свойства Deadlock и запустит игру",
        )
        .clicked()
        {
            act = CondebugFixAction::InstallSteam;
        }
        if show_copy
            && theme::brass_secondary_button(
                ui,
                Some(Icon::Copy),
                "Скопировать -condebug",
                egui::vec2(0.0, 26.0),
                true,
                pal,
            )
            .clicked()
        {
            act = CondebugFixAction::CopyFlag;
        }
    });
    act
}

