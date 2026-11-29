//! Модальный редактор конфигов (`gameinfo.gi`, `autoexec.cfg`, `video.txt`) и поиск/замена.

use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum NavDecision {
    ProceedImmediately,
    AskConfirmation,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum PendingDirtyNav {
    SwitchKind(ConfigKind),
    SwitchPreset(ConfigKind, String),
}

pub(super) fn compute_editor_modal_bounds(screen_size: egui::Vec2) -> (egui::Vec2, egui::Vec2, egui::Vec2) {
    let max_size = (screen_size - egui::vec2(16.0, 16.0)).max(egui::vec2(320.0, 260.0));
    let min_size = egui::vec2(320.0, 260.0).min(max_size);
    let default_size = egui::vec2(980.0, 640.0).min(max_size);
    (default_size, min_size, max_size)
}

pub(super) fn decide_dirty_navigation(
    is_dirty: bool,
    current_preset: &str,
    target_preset: &str,
    switching_kind: bool,
) -> NavDecision {
    if is_dirty && (switching_kind || current_preset != target_preset) {
        NavDecision::AskConfirmation
    } else {
        NavDecision::ProceedImmediately
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum EditorViewMode {
    #[default]
    Code,
    Commands,
}

/// Кэшированное состояние поиска, режима «Команды» и справочника в модальном редакторе конфигов.
pub(super) struct EditorUiState {
    pub(super) view_mode: EditorViewMode,
    pub(super) search_query: String,
    pub(super) replace_query: String,
    pub(super) show_replace: bool,
    pub(super) case_sensitive: bool,
    pub(super) active_match: usize,
    pub(super) scroll_to_line: Option<usize>,
    pub(super) select_char_range: Option<(usize, usize)>,
    pub(super) focus_search_box: bool,
    pub(super) catalog_open: bool,
    pub(super) catalog_category: String,
    pub(super) catalog_filter: String,
    pub(super) custom_key: String,
    pub(super) custom_value: String,
    pub(super) cmd_only_active: bool,
    pub(super) text_rev: u64,
    pub(super) parsed_key: Option<(ConfigKind, u64)>,
    pub(super) match_key: Option<(ConfigKind, u64, String, bool)>,
    pub(super) filtered_key: Option<(ConfigKind, u64, String, bool)>,
    pub(super) cached_line_count: usize,
    pub(super) cached_matches: Vec<TextMatch>,
    pub(super) cached_entries: Vec<ParsedEntry>,
    pub(super) cached_filtered_entries: Vec<usize>,
    pub(super) cached_present_keys: HashSet<String>,
    pub(super) cached_brace_check: Option<BraceCheck>,
    pub(super) pending_dirty_nav: Option<PendingDirtyNav>,
    pub(super) galley_cache: theme::ManuscriptGalleyCache,
}

impl Default for EditorUiState {
    fn default() -> Self {
        Self {
            view_mode: EditorViewMode::Code,
            search_query: String::new(),
            replace_query: String::new(),
            show_replace: false,
            case_sensitive: false,
            active_match: 0,
            scroll_to_line: None,
            select_char_range: None,
            focus_search_box: false,
            catalog_open: true,
            catalog_category: String::new(),
            catalog_filter: String::new(),
            custom_key: String::new(),
            custom_value: String::new(),
            cmd_only_active: false,
            text_rev: 1,
            parsed_key: None,
            match_key: None,
            filtered_key: None,
            cached_line_count: 1,
            cached_matches: Vec::new(),
            cached_entries: Vec::new(),
            cached_filtered_entries: Vec::new(),
            cached_present_keys: HashSet::new(),
            cached_brace_check: None,
            pending_dirty_nav: None,
            galley_cache: theme::ManuscriptGalleyCache::default(),
        }
    }
}

impl EditorUiState {
    /// Освобождает все кэши разметки, поиска и списка команд редактора из оперативной памяти.
    pub(super) fn shrink_caches(&mut self) {
        self.parsed_key = None;
        self.match_key = None;
        self.filtered_key = None;
        self.scroll_to_line = None;
        self.select_char_range = None;
        self.cached_matches = Vec::new();
        self.cached_entries = Vec::new();
        self.cached_filtered_entries = Vec::new();
        self.cached_present_keys = HashSet::new();
        self.cached_brace_check = None;
        self.galley_cache.shrink();
    }
}


impl LauncherApp {
    pub(super) fn preferred_editor_preset(&self, kind: ConfigKind) -> String {
        match kind {
            ConfigKind::GameInfo => {
                if self.gi_editor_dirty && !self.selected_gi_preset.is_empty() {
                    self.selected_gi_preset.clone()
                } else if !self.s.gameinfo.active_preset.is_empty() {
                    self.s.gameinfo.active_preset.clone()
                } else if !self.selected_gi_preset.is_empty() {
                    self.selected_gi_preset.clone()
                } else {
                    self.gi_presets
                        .first()
                        .map(|p| p.name.clone())
                        .unwrap_or_default()
                }
            }
            ConfigKind::Autoexec => {
                if self.ae_editor_dirty
                    && !self.selected_ae_preset.is_empty()
                    && self.selected_ae_preset != MODE_BUILDER
                {
                    self.selected_ae_preset.clone()
                } else if !self.s.autoexec_preset.is_empty()
                    && self.s.autoexec_preset != MODE_BUILDER
                {
                    self.s.autoexec_preset.clone()
                } else if !self.selected_ae_preset.is_empty()
                    && self.selected_ae_preset != MODE_BUILDER
                {
                    self.selected_ae_preset.clone()
                } else {
                    self.ae_presets
                        .iter()
                        .find(|p| p.name != MODE_BUILDER)
                        .map(|p| p.name.clone())
                        .unwrap_or_else(|| MODE_BUILDER.to_owned())
                }
            }
            ConfigKind::Video => {
                if self.vid_editor_dirty && !self.selected_vid_preset.is_empty() {
                    self.selected_vid_preset.clone()
                } else if !self.s.video_preset.is_empty() {
                    self.s.video_preset.clone()
                } else if !self.selected_vid_preset.is_empty() {
                    self.selected_vid_preset.clone()
                } else {
                    self.vid_presets
                        .first()
                        .map(|p| p.name.clone())
                        .unwrap_or_default()
                }
            }
        }
    }

    fn is_kind_dirty(&self, kind: ConfigKind) -> bool {
        match kind {
            ConfigKind::GameInfo => self.gi_editor_dirty,
            ConfigKind::Autoexec => self.ae_editor_dirty,
            ConfigKind::Video => self.vid_editor_dirty,
        }
    }

    fn selected_preset_for(&self, kind: ConfigKind) -> &str {
        match kind {
            ConfigKind::GameInfo => &self.selected_gi_preset,
            ConfigKind::Autoexec => &self.selected_ae_preset,
            ConfigKind::Video => &self.selected_vid_preset,
        }
    }

    fn discard_dirty_for_kind(&mut self, kind: ConfigKind) {
        let sel = self.selected_preset_for(kind).to_owned();
        let orig = {
            let r = self.cache.read();
            match kind {
                ConfigKind::GameInfo => r.gi_texts.get(&sel).cloned(),
                ConfigKind::Autoexec => r.ae_texts.get(&sel).cloned(),
                ConfigKind::Video => r.vid_texts.get(&sel).cloned(),
            }
        };
        match kind {
            ConfigKind::GameInfo => {
                if let Some(txt) = orig {
                    self.gi_editor_text = txt;
                }
                self.gi_editor_dirty = false;
            }
            ConfigKind::Autoexec => {
                if let Some(txt) = orig {
                    self.ae_editor_text = txt;
                }
                self.ae_editor_dirty = false;
            }
            ConfigKind::Video => {
                if let Some(txt) = orig {
                    self.vid_editor_text = txt;
                }
                self.vid_editor_dirty = false;
            }
        }
        self.editor_ui.text_rev = self.editor_ui.text_rev.wrapping_add(1);
    }

    fn apply_pending_dirty_nav(&mut self, nav: PendingDirtyNav) {
        match nav {
            PendingDirtyNav::SwitchPreset(target_kind, next_preset) => {
                self.open_code_editor(target_kind, &next_preset);
            }
            PendingDirtyNav::SwitchKind(next_kind) => {
                let target = self.preferred_editor_preset(next_kind);
                self.open_code_editor(next_kind, &target);
            }
        }
    }

    pub(super) fn open_code_editor(&mut self, kind: ConfigKind, preset_name: &str) {
        let name = if preset_name.trim().is_empty() {
            self.preferred_editor_preset(kind)
        } else {
            preset_name.to_owned()
        };

        if !name.is_empty() {
            let cur_dirty = self.is_kind_dirty(kind);
            let cur_sel = self.selected_preset_for(kind);
            if cur_dirty && cur_sel != name {
                // Не теряем несохранённые правки молча: запрашиваем подтверждение внутри модалки
                self.editor_ui.pending_dirty_nav =
                    Some(PendingDirtyNav::SwitchPreset(kind, name));
                self.code_modal = Some(kind);
                return;
            }
            match kind {
                ConfigKind::GameInfo => {
                    if self.selected_gi_preset != name
                        || (!self.gi_editor_dirty && self.gi_editor_text.is_empty())
                    {
                        self.select_gi_preset(&name);
                    }
                }
                ConfigKind::Autoexec => {
                    if self.selected_ae_preset != name
                        || (!self.ae_editor_dirty && self.ae_editor_text.is_empty())
                    {
                        self.select_ae_preset(&name);
                    }
                }
                ConfigKind::Video => {
                    if self.selected_vid_preset != name
                        || (!self.vid_editor_dirty && self.vid_editor_text.is_empty())
                    {
                        self.select_vid_preset(&name);
                    }
                }
            }
        }

        self.editor_ui.pending_dirty_nav = None;
        self.editor_ui.catalog_category.clear();
        self.editor_ui.scroll_to_line = None;
        self.editor_ui.select_char_range = None;
        self.editor_ui.text_rev = self.editor_ui.text_rev.wrapping_add(1);
        self.code_modal = Some(kind);
    }


    fn sync_editor_cache(ui_state: &mut EditorUiState, kind: ConfigKind, text: &str) {
        let rev = ui_state.text_rev;
        if ui_state.parsed_key != Some((kind, rev)) {
            ui_state.cached_line_count = text.bytes().filter(|&b| b == b'\n').count() + 1;
            ui_state.cached_entries = config_editor::parse_config_entries(text, kind);
            ui_state.cached_present_keys = ui_state
                .cached_entries
                .iter()
                .map(|e| e.key.to_ascii_lowercase())
                .collect();
            ui_state.cached_brace_check = if kind.is_vdf() {
                Some(config_editor::validate_vdf_braces(text))
            } else {
                None
            };
            ui_state.parsed_key = Some((kind, rev));
        }

        let need_matches = ui_state
            .match_key
            .as_ref()
            .map(|(k, r, q, cs)| {
                *k != kind || *r != rev || q != &ui_state.search_query || *cs != ui_state.case_sensitive
            })
            .unwrap_or(true);
        if need_matches {
            ui_state.cached_matches = config_editor::find_all_matches(
                text,
                &ui_state.search_query,
                ui_state.case_sensitive,
            );
            if ui_state.cached_matches.is_empty()
                || ui_state.active_match >= ui_state.cached_matches.len()
            {
                ui_state.active_match = 0;
            }
            ui_state.match_key = Some((
                kind,
                rev,
                ui_state.search_query.clone(),
                ui_state.case_sensitive,
            ));
        }
    }

    fn sync_filtered_entries(ui_state: &mut EditorUiState, kind: ConfigKind) {
        let rev = ui_state.text_rev;
        let need_filter = ui_state
            .filtered_key
            .as_ref()
            .map(|(k, r, q, oa)| {
                *k != kind
                    || *r != rev
                    || q != &ui_state.search_query
                    || *oa != ui_state.cmd_only_active
            })
            .unwrap_or(true);
        if !need_filter {
            return;
        }

        let q_lower = ui_state.search_query.trim().to_lowercase();
        let only_active = ui_state.cmd_only_active;
        ui_state.cached_filtered_entries.clear();

        for (idx, entry) in ui_state.cached_entries.iter().enumerate() {
            if only_active && entry.commented {
                continue;
            }
            if !q_lower.is_empty() {
                let catalog_info = config_editor::describe_command(kind, &entry.key);
                let matches_entry = entry.key.to_lowercase().contains(&q_lower)
                    || entry.value.to_lowercase().contains(&q_lower)
                    || entry.section.to_lowercase().contains(&q_lower)
                    || entry
                        .inline_comment
                        .as_deref()
                        .unwrap_or("")
                        .to_lowercase()
                        .contains(&q_lower)
                    || catalog_info
                        .map(|c| c.summary_ru.to_lowercase().contains(&q_lower))
                        .unwrap_or(false);
                if !matches_entry {
                    continue;
                }
            }
            ui_state.cached_filtered_entries.push(idx);
        }

        ui_state.filtered_key = Some((
            kind,
            rev,
            ui_state.search_query.clone(),
            only_active,
        ));
    }

    fn jump_editor_to_match(ui_state: &mut EditorUiState, text: &str, idx: usize) {
        let Some(m) = ui_state.cached_matches.get(idx).copied() else {
            return;
        };
        ui_state.active_match = idx;
        ui_state.scroll_to_line = Some(m.line_idx);
        let start_c = text.get(..m.start_byte).map(|s| s.chars().count()).unwrap_or(0);
        let match_c = text
            .get(m.start_byte..m.end_byte)
            .map(|s| s.chars().count())
            .unwrap_or(0);
        ui_state.select_char_range = Some((start_c, start_c + match_c));
    }

    fn save_editor_preset(&mut self, kind: ConfigKind, sel_name: String, and_apply: bool) {
        if sel_name.is_empty() || (kind == ConfigKind::Autoexec && sel_name == MODE_BUILDER) {
            return;
        }
        let (preset_kind, content, source_url, settings_box) = match kind {
            ConfigKind::GameInfo => {
                let source_url = self
                    .gi_presets
                    .iter()
                    .find(|p| p.name == sel_name)
                    .and_then(|p| p.source_url.clone());
                let mut s_copy = self.s.clone();
                if and_apply {
                    s_copy.gameinfo.active_preset = sel_name.clone();
                    self.s.gameinfo.active_preset = sel_name.clone();
                }
                (
                    PresetKind::GameInfo,
                    self.gi_editor_text.clone(),
                    source_url,
                    Box::new(s_copy),
                )
            }
            ConfigKind::Autoexec => {
                if and_apply {
                    self.s.autoexec_preset = sel_name.clone();
                }
                (
                    PresetKind::Autoexec,
                    self.ae_editor_text.clone(),
                    None,
                    Box::new(self.s.clone()),
                )
            }
            ConfigKind::Video => {
                if and_apply {
                    self.s.video_preset = sel_name.clone();
                }
                (
                    PresetKind::Video,
                    self.vid_editor_text.clone(),
                    None,
                    Box::new(self.s.clone()),
                )
            }
        };

        self.send_disk(DiskCmd::SavePresetText {
            kind: preset_kind,
            name: sel_name,
            content,
            source_url,
            and_apply,
            settings: Some(settings_box),
        });
    }

    fn revert_editor_preset(&mut self, kind: ConfigKind, sel_name: &str) {
        let orig = {
            let r = self.cache.read();
            match kind {
                ConfigKind::GameInfo => r.gi_texts.get(sel_name).cloned(),
                ConfigKind::Autoexec => r.ae_texts.get(sel_name).cloned(),
                ConfigKind::Video => r.vid_texts.get(sel_name).cloned(),
            }
        };
        if let Some(txt) = orig {
            match kind {
                ConfigKind::GameInfo => {
                    self.gi_editor_text = txt;
                    self.gi_editor_dirty = false;
                }
                ConfigKind::Autoexec => {
                    self.ae_editor_text = txt;
                    self.ae_editor_dirty = false;
                }
                ConfigKind::Video => {
                    self.vid_editor_text = txt;
                    self.vid_editor_dirty = false;
                }
            }
            self.editor_ui.text_rev = self.editor_ui.text_rev.wrapping_add(1);
            self.sfx(UiSound::Click);
            self.set_status(true, format!("Правки в «{sel_name}» отменены"));
        }
    }

    pub(super) fn ui_modal_code_editor(&mut self, ctx: &egui::Context, kind: ConfigKind, pal: &Palette) {
        let mut open = true;
        let sel_name = match kind {
            ConfigKind::GameInfo => self.selected_gi_preset.clone(),
            ConfigKind::Autoexec => self.selected_ae_preset.clone(),
            ConfigKind::Video => self.selected_vid_preset.clone(),
        };
        let is_builder_preview = kind == ConfigKind::Autoexec && sel_name == MODE_BUILDER;
        let interactive = !is_builder_preview && !sel_name.is_empty();
        let can_revert = interactive
            && match kind {
                ConfigKind::GameInfo => {
                    self.gi_editor_dirty && self.cache.read().gi_texts.contains_key(&sel_name)
                }
                ConfigKind::Autoexec => {
                    self.ae_editor_dirty && self.cache.read().ae_texts.contains_key(&sel_name)
                }
                ConfigKind::Video => {
                    self.vid_editor_dirty && self.cache.read().vid_texts.contains_key(&sel_name)
                }
            };

        let preset_names: Vec<String> = match kind {
            ConfigKind::GameInfo => self.gi_presets.iter().map(|p| p.name.clone()).collect(),
            ConfigKind::Autoexec => self.ae_presets.iter().map(|p| p.name.clone()).collect(),
            ConfigKind::Video => self.vid_presets.iter().map(|p| p.name.clone()).collect(),
        };

        let (def_win_size, min_win_size, max_win_size) =
            compute_editor_modal_bounds(ctx.screen_rect().size());
        let title = format!(
            "Редактор конфигов • {} — {}",
            kind.display_name(),
            if sel_name.is_empty() {
                "нет пресета"
            } else {
                sel_name.as_str()
            }
        );

        #[derive(Clone, Copy)]
        enum DirtyChoice {
            Save,
            Discard,
            Cancel,
        }

        let mut switch_kind: Option<ConfigKind> = None;
        let mut switch_preset: Option<String> = None;
        let mut dirty_choice: Option<DirtyChoice> = None;
        let mut save_action: Option<bool> = None; // Some(false) = сохранить, Some(true) = сохранить и применить
        let mut want_revert = false;
        let mut pending_status: Option<(bool, String)> = None;
        let mut pending_sfx: Option<UiSound> = None;

        // Глобальные горячие клавиши внутри модального редактора
        let (ctrl_f, ctrl_s, ctrl_shift_s, f3_next, f3_prev) = ctx.input(|i| {
            (
                i.modifiers.command && i.key_pressed(egui::Key::F),
                i.modifiers.command && !i.modifiers.shift && i.key_pressed(egui::Key::S),
                i.modifiers.command && i.modifiers.shift && i.key_pressed(egui::Key::S),
                !i.modifiers.shift && i.key_pressed(egui::Key::F3),
                i.modifiers.shift && i.key_pressed(egui::Key::F3),
            )
        });
        if ctrl_f {
            self.editor_ui.focus_search_box = true;
        }
        if ctrl_shift_s && interactive {
            save_action = Some(true);
        } else if ctrl_s && interactive {
            save_action = Some(false);
        }

        // В режиме Конструктора переиспользуем кэшированный предпросмотр без сборки строки на каждом кадре
        let mut builder_text_buf = if is_builder_preview {
            self.cached_ae_preview.clone()
        } else {
            String::new()
        };

        egui::Window::new(title)
            .id(egui::Id::new("unified_config_editor_modal"))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .default_size(def_win_size)
            .min_size(min_win_size)
            .max_size(max_win_size)
            .frame(
                egui::Frame::window(&ctx.style())
                    .fill(theme::BG_SLATE)
                    .stroke(egui::Stroke::new(1.2_f32, pal.accent))
                    .inner_margin(egui::Margin::same(14)),
            )
            .show(ctx, |ui| {
                if let Some(ref nav) = self.editor_ui.pending_dirty_nav {
                    let target_desc = match nav {
                        PendingDirtyNav::SwitchKind(next_k) => {
                            format!("перейти к «{}»", next_k.display_name())
                        }
                        PendingDirtyNav::SwitchPreset(_, next_p) => {
                            format!("открыть «{next_p}»")
                        }
                    };
                    egui::Frame::new()
                        .fill(theme::SURFACE_CARD)
                        .stroke(egui::Stroke::new(1.0_f32, theme::BRASS))
                        .corner_radius(4)
                        .inner_margin(egui::Margin::symmetric(10, 6))
                        .show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new(format!(
                                        "Несохранённые правки в «{sel_name}» перед тем как {target_desc}:"
                                    ))
                                    .size(12.0)
                                    .color(theme::BRASS_LIGHT),
                                );
                                if ui.small_button("Сохранить").clicked() {
                                    dirty_choice = Some(DirtyChoice::Save);
                                }
                                if ui.small_button("Отбросить").clicked() {
                                    dirty_choice = Some(DirtyChoice::Discard);
                                }
                                if ui.small_button("Отмена").clicked() {
                                    dirty_choice = Some(DirtyChoice::Cancel);
                                }
                            });
                        });
                    ui.add_space(6.0);
                }

                // Синхронизируем кэш разбора и совпадений с актуальным буфером
                let (buf_ref, dirty_flag): (&mut String, &mut bool) = if is_builder_preview {
                    // В режиме Конструктора используется временный read-only буфер
                    (
                        &mut builder_text_buf,
                        &mut self.ae_editor_dirty,
                    )
                } else {
                    match kind {
                        ConfigKind::GameInfo => (&mut self.gi_editor_text, &mut self.gi_editor_dirty),
                        ConfigKind::Autoexec => (&mut self.ae_editor_text, &mut self.ae_editor_dirty),
                        ConfigKind::Video => (&mut self.vid_editor_text, &mut self.vid_editor_dirty),
                    }
                };

                Self::sync_editor_cache(&mut self.editor_ui, kind, buf_ref);

                if !self.editor_ui.cached_matches.is_empty() {
                    if f3_next {
                        let next = (self.editor_ui.active_match + 1)
                            % self.editor_ui.cached_matches.len();
                        Self::jump_editor_to_match(&mut self.editor_ui, buf_ref, next);
                    } else if f3_prev {
                        let len = self.editor_ui.cached_matches.len();
                        let prev = (self.editor_ui.active_match + len - 1) % len;
                        Self::jump_editor_to_match(&mut self.editor_ui, buf_ref, prev);
                    }
                }

                // ---- Верхняя панель 1: выбор конфига, пресета, режима (Код / Команды) и Справочника
                ui.horizontal_wrapped(|ui| {
                    for k in [ConfigKind::GameInfo, ConfigKind::Autoexec, ConfigKind::Video] {
                        let r = theme::deco_chip(ui, k == kind, k.display_name(), pal);
                        if r.clicked() && k != kind {
                            switch_kind = Some(k);
                        }
                    }

                    ui.add_space(6.0);
                    ui.label(theme::mono_text("Пресет:", 11.5, theme::TEXT_MUTED));
                    egui::ComboBox::from_id_salt(("cfg_ed_preset_combo", kind))
                        .width(175.0)
                        .selected_text(if sel_name.is_empty() {
                            "—"
                        } else {
                            sel_name.as_str()
                        })
                        .show_ui(ui, |ui| {
                            for p in &preset_names {
                                let label = if p == MODE_BUILDER {
                                    "Конструктор (только чтение)".to_owned()
                                } else {
                                    p.clone()
                                };
                                if ui.selectable_label(*p == sel_name, label).clicked() && *p != sel_name {
                                    switch_preset = Some(p.clone());
                                }
                            }
                        });

                    ui.add_space(6.0);
                    if theme::deco_chip(
                        ui,
                        self.editor_ui.view_mode == EditorViewMode::Code,
                        "Код",
                        pal,
                    )
                    .clicked()
                    {
                        self.editor_ui.view_mode = EditorViewMode::Code;
                    }
                    let cmd_label = format!("Команды ({})", self.editor_ui.cached_entries.len());
                    if theme::deco_chip(
                        ui,
                        self.editor_ui.view_mode == EditorViewMode::Commands,
                        &cmd_label,
                        pal,
                    )
                    .on_hover_text("Удобное визуальное редактирование параметров, значений и комментариев")
                    .clicked()
                    {
                        self.editor_ui.view_mode = EditorViewMode::Commands;
                    }

                    ui.add_space(6.0);
                    let cat_btn = theme::deco_chip(
                        ui,
                        self.editor_ui.catalog_open,
                        "Справочник команд",
                        pal,
                    )
                    .on_hover_text("Встроенная база популярных команд Deadlock с описанием на русском");
                    if cat_btn.clicked() {
                        self.editor_ui.catalog_open = !self.editor_ui.catalog_open;
                    }
                });

                ui.add_space(6.0);

                // ---- Панель 2: Поиск и Замена (Ctrl+F)
                theme::card_frame(ui, pal, false, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        let search_resp = ui.add(
                            egui::TextEdit::singleline(&mut self.editor_ui.search_query)
                                .id_salt("cfg_ed_search_input")
                                .desired_width(230.0)
                                .hint_text("Поиск команды, значения или описания (Ctrl+F)…"),
                        );
                        if self.editor_ui.focus_search_box {
                            search_resp.request_focus();
                            self.editor_ui.focus_search_box = false;
                        }

                        if search_resp.changed() {
                            Self::sync_editor_cache(&mut self.editor_ui, kind, buf_ref);
                            self.editor_ui.active_match = 0;
                            if self.editor_ui.view_mode == EditorViewMode::Code
                                && !self.editor_ui.cached_matches.is_empty()
                            {
                                Self::jump_editor_to_match(&mut self.editor_ui, buf_ref, 0);
                            }
                        }

                        if !self.editor_ui.search_query.is_empty()
                            && search_resp.lost_focus()
                            && ui.input(|i| i.key_pressed(egui::Key::Enter))
                        {
                            search_resp.request_focus();
                            if !self.editor_ui.cached_matches.is_empty() {
                                let len = self.editor_ui.cached_matches.len();
                                let back = ui.input(|i| i.modifiers.shift);
                                let next = if back {
                                    (self.editor_ui.active_match + len - 1) % len
                                } else {
                                    (self.editor_ui.active_match + 1) % len
                                };
                                Self::jump_editor_to_match(&mut self.editor_ui, buf_ref, next);
                            }
                        }

                        if !self.editor_ui.search_query.is_empty()
                            && ui
                                .small_button("×")
                                .on_hover_text("Очистить поиск (Esc)")
                                .clicked()
                        {
                            self.editor_ui.search_query.clear();
                            Self::sync_editor_cache(&mut self.editor_ui, kind, buf_ref);
                        }

                        let match_total = self.editor_ui.cached_matches.len();
                        let counter_txt = if self.editor_ui.search_query.is_empty() {
                            "0 / 0".to_owned()
                        } else if match_total == 0 {
                            "Не найдено".to_owned()
                        } else {
                            format!("{} / {}", self.editor_ui.active_match + 1, match_total)
                        };
                        let counter_color = if !self.editor_ui.search_query.is_empty() && match_total == 0 {
                            theme::CRIMSON
                        } else if match_total > 0 {
                            pal.accent_light
                        } else {
                            theme::TEXT_MUTED
                        };
                        ui.label(theme::mono_text(counter_txt, 11.5, counter_color));

                        if ui
                            .add_enabled(match_total > 0, egui::Button::new("▲"))
                            .on_hover_text("Предыдущее совпадение (Shift+F3)")
                            .clicked()
                        {
                            self.editor_ui.view_mode = EditorViewMode::Code;
                            let prev = (self.editor_ui.active_match + match_total - 1) % match_total;
                            Self::jump_editor_to_match(&mut self.editor_ui, buf_ref, prev);
                        }
                        if ui
                            .add_enabled(match_total > 0, egui::Button::new("▼"))
                            .on_hover_text("Следующее совпадение (F3 / Enter)")
                            .clicked()
                        {
                            self.editor_ui.view_mode = EditorViewMode::Code;
                            let next = (self.editor_ui.active_match + 1) % match_total;
                            Self::jump_editor_to_match(&mut self.editor_ui, buf_ref, next);
                        }

                        if theme::deco_chip(ui, self.editor_ui.case_sensitive, "Аа", pal)
                            .on_hover_text("Учитывать регистр букв при поиске")
                            .clicked()
                        {
                            self.editor_ui.case_sensitive = !self.editor_ui.case_sensitive;
                            Self::sync_editor_cache(&mut self.editor_ui, kind, buf_ref);
                            if self.editor_ui.view_mode == EditorViewMode::Code
                                && !self.editor_ui.cached_matches.is_empty()
                            {
                                let active_idx = self.editor_ui.active_match;
                                Self::jump_editor_to_match(&mut self.editor_ui, buf_ref, active_idx);
                            }
                        }

                        if interactive
                            && theme::deco_chip(ui, self.editor_ui.show_replace, "Замена", pal)
                                .on_hover_text("Показать панель замены текста")
                                .clicked()
                        {
                            self.editor_ui.show_replace = !self.editor_ui.show_replace;
                        }
                    });

                    if interactive && self.editor_ui.show_replace {
                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(theme::mono_text("Заменить на:", 11.5, theme::TEXT_MUTED));
                            ui.add(
                                egui::TextEdit::singleline(&mut self.editor_ui.replace_query)
                                    .id_salt("cfg_ed_replace_input")
                                    .desired_width(210.0)
                                    .hint_text("Новое значение или текст…"),
                            );
                            let can_rep = !self.editor_ui.search_query.is_empty()
                                && !self.editor_ui.cached_matches.is_empty();
                            if ui
                                .add_enabled(can_rep, egui::Button::new("Заменить"))
                                .on_hover_text("Заменить текущее выделенное совпадение")
                                .clicked()
                            {
                                if let Some(m) = self
                                    .editor_ui
                                    .cached_matches
                                    .get(self.editor_ui.active_match)
                                    .copied()
                                {
                                    *buf_ref = config_editor::replace_match(
                                        buf_ref,
                                        m,
                                        &self.editor_ui.replace_query,
                                    );
                                    *dirty_flag = true;
                                    self.editor_ui.text_rev =
                                        self.editor_ui.text_rev.wrapping_add(1);
                                    Self::sync_editor_cache(&mut self.editor_ui, kind, buf_ref);
                                    if !self.editor_ui.cached_matches.is_empty() {
                                        let next_i = self
                                            .editor_ui
                                            .active_match
                                            .min(self.editor_ui.cached_matches.len() - 1);
                                        Self::jump_editor_to_match(
                                            &mut self.editor_ui,
                                            buf_ref,
                                            next_i,
                                        );
                                    }
                                }
                            }
                            if ui
                                .add_enabled(can_rep, egui::Button::new("Заменить всё"))
                                .on_hover_text("Заменить все найденные совпадения в файле")
                                .clicked()
                            {
                                let (updated, cnt) = config_editor::replace_all_matches(
                                    buf_ref,
                                    &self.editor_ui.search_query,
                                    &self.editor_ui.replace_query,
                                    self.editor_ui.case_sensitive,
                                );
                                if cnt > 0 {
                                    *buf_ref = updated;
                                    *dirty_flag = true;
                                    self.editor_ui.text_rev =
                                        self.editor_ui.text_rev.wrapping_add(1);
                                    Self::sync_editor_cache(&mut self.editor_ui, kind, buf_ref);
                                    pending_status = Some((true, format!("Заменено вхождений: {cnt}")));
                                }
                            }
                        });
                    }
                });

                if is_builder_preview {
                    ui.add_space(6.0);
                    theme::card_frame(ui, pal, true, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new(
                                    "Профиль «Конструктор» собирается автоматически и открыт только для чтения.",
                                )
                                .size(12.0)
                                .color(pal.accent_light),
                            );
                            if let Some(first_ae) = self
                                .ae_presets
                                .iter()
                                .find(|p| p.name != MODE_BUILDER)
                                .map(|p| p.name.clone())
                            {
                                let label = format!("Редактировать «{first_ae}»");
                                if theme::brass_secondary_button(
                                    ui,
                                    Some(Icon::Edit),
                                    &label,
                                    egui::vec2(0.0, 24.0),
                                    true,
                                    pal,
                                )
                                .clicked()
                                {
                                    switch_preset = Some(first_ae);
                                }
                            }
                        });
                    });
                }

                ui.add_space(8.0);

                // ---- Основная двухпанельная область: (Код / Команды) + (Справочник команд)
                let total_w = ui.available_width();
                let show_cat = self.editor_ui.catalog_open && total_w >= 700.0;
                let cat_w = if show_cat { 320.0_f32 } else { 0.0_f32 };
                let left_w = if show_cat {
                    (total_w - cat_w - 14.0).max(310.0)
                } else {
                    total_w
                };
                let body_max_h = (ui.available_height() - 8.0).max(260.0);
                let body_top_y = ui.cursor().min.y;

                ui.horizontal_top(|ui| {
                    // ЛЕВАЯ КОЛОНКА: Редактор кода или Режим команд
                    ui.vertical(|ui| {
                        ui.set_width(left_w);
                        ui.set_max_width(left_w);

                        match self.editor_ui.view_mode {
                            EditorViewMode::Code => {
                                let hl_mode = match kind {
                                    ConfigKind::GameInfo | ConfigKind::Video => HighlightMode::Vdf,
                                    ConfigKind::Autoexec => HighlightMode::Cfg,
                                };
                                let id_salt = match kind {
                                    ConfigKind::GameInfo => "modal_gi_editor",
                                    ConfigKind::Autoexec => {
                                        if is_builder_preview {
                                            "modal_ae_builder"
                                        } else {
                                            "modal_ae_editor"
                                        }
                                    }
                                    ConfigKind::Video => "modal_vid_editor",
                                };
                                let pending_scroll = self.editor_ui.scroll_to_line.take();
                                let pending_select = self.editor_ui.select_char_range.take();
                                let active_m = if self.editor_ui.cached_matches.is_empty() {
                                    None
                                } else {
                                    Some(self.editor_ui.active_match)
                                };
                                let search_sig = {
                                    use std::hash::{Hash, Hasher};
                                    let mut h = std::collections::hash_map::DefaultHasher::new();
                                    self.editor_ui.search_query.hash(&mut h);
                                    self.editor_ui.case_sensitive.hash(&mut h);
                                    active_m.hash(&mut h);
                                    self.editor_ui.cached_matches.len().hash(&mut h);
                                    h.finish()
                                };
                                let opts = theme::CodeEditorOptions {
                                    search: theme::CodeEditorSearch {
                                        matches: &self.editor_ui.cached_matches,
                                        active_match: active_m,
                                        scroll_to_line: pending_scroll,
                                        select_char_range: pending_select,
                                    },
                                    brace_check: self.editor_ui.cached_brace_check,
                                    can_revert,
                                    line_count: Some(self.editor_ui.cached_line_count),
                                    galley_cache: Some(&mut self.editor_ui.galley_cache),
                                    galley_search_sig: search_sig,
                                };
                                let display_title = if sel_name.is_empty() {
                                    kind.display_name()
                                } else {
                                    sel_name.as_str()
                                };
                                let is_dirty_display = !is_builder_preview && *dirty_flag;
                                let code_scroll_h = (body_max_h
                                    - if is_builder_preview { 54.0 } else { 90.0 })
                                .max(180.0);
                                let (hdr, changed) = theme::code_editor_manuscript(
                                    ui,
                                    id_salt,
                                    display_title,
                                    buf_ref,
                                    interactive,
                                    20,
                                    code_scroll_h,
                                    self.s.editor_font_size,
                                    hl_mode,
                                    is_dirty_display,
                                    !is_builder_preview,
                                    interactive,
                                    None,
                                    opts,
                                    pal,
                                );
                                if changed && interactive {
                                    *dirty_flag = true;
                                    self.editor_ui.text_rev =
                                        self.editor_ui.text_rev.wrapping_add(1);
                                }
                                if hdr.font_smaller {
                                    self.s.editor_font_size =
                                        (self.s.editor_font_size - 1.0).clamp(11.0, 18.0);
                                }
                                if hdr.font_larger {
                                    self.s.editor_font_size =
                                        (self.s.editor_font_size + 1.0).clamp(11.0, 18.0);
                                }
                                if let Some(err_line) = hdr.jump_to_brace_error {
                                    self.editor_ui.scroll_to_line = Some(err_line);
                                }
                                if hdr.revert {
                                    want_revert = true;
                                }
                                if hdr.save {
                                    save_action = Some(false);
                                } else if hdr.save_and_apply {
                                    save_action = Some(true);
                                }
                            }
                            EditorViewMode::Commands => {
                                // Панель действий для режима «Команды»: 2 чистые строки без наложений
                                theme::card_frame(ui, pal, false, |ui| {
                                    ui.horizontal_wrapped(|ui| {
                                        if theme::deco_chip(
                                            ui,
                                            self.editor_ui.cmd_only_active,
                                            "Только активные",
                                            pal,
                                        )
                                        .on_hover_text("Скрыть закомментированные (//) строки")
                                        .clicked()
                                        {
                                            self.editor_ui.cmd_only_active =
                                                !self.editor_ui.cmd_only_active;
                                        }

                                        if let Some(bc) = self.editor_ui.cached_brace_check {
                                            if bc.balanced {
                                                theme::badge_pill(
                                                    ui,
                                                    "{} OK",
                                                    theme::SOUL_TEAL,
                                                    false,
                                                );
                                            } else {
                                                theme::badge_pill(
                                                    ui,
                                                    "⚠ ОШИБКА СКОБОК",
                                                    theme::CRIMSON,
                                                    false,
                                                );
                                            }
                                        }
                                    });

                                    if !is_builder_preview {
                                        ui.add_space(6.0);
                                        ui.horizontal_wrapped(|ui| {
                                            if theme::brass_primary_button(
                                                ui,
                                                Some(Icon::Save),
                                                "СОХРАНИТЬ И ПРИМЕНИТЬ",
                                                egui::vec2(0.0, 26.0),
                                                interactive,
                                                pal,
                                            )
                                            .clicked()
                                            {
                                                save_action = Some(true);
                                            }
                                            if theme::brass_secondary_button(
                                                ui,
                                                Some(Icon::Save),
                                                "СОХРАНИТЬ",
                                                egui::vec2(0.0, 26.0),
                                                interactive,
                                                pal,
                                            )
                                            .clicked()
                                            {
                                                save_action = Some(false);
                                            }
                                            if can_revert
                                                && theme::brass_secondary_button(
                                                    ui,
                                                    Some(Icon::Restore),
                                                    "ОТКАТИТЬ",
                                                    egui::vec2(0.0, 26.0),
                                                    true,
                                                    pal,
                                                )
                                                .clicked()
                                            {
                                                want_revert = true;
                                            }
                                        });
                                    }
                                });

                                ui.add_space(6.0);
                                Self::sync_filtered_entries(&mut self.editor_ui, kind);
                                let mut pending_val_edit: Option<(usize, String)> = None;
                                let mut pending_toggle_comment: Option<usize> = None;
                                let mut pending_jump_line: Option<usize> = None;
                                let cmd_used = (ui.cursor().min.y - body_top_y).max(0.0);
                                let cmd_scroll_h = (body_max_h - cmd_used - 6.0).max(150.0);
                                let total_filtered = self.editor_ui.cached_filtered_entries.len();

                                if total_filtered == 0 {
                                    ui.add_space(18.0);
                                    ui.label(
                                        RichText::new(
                                            "Ни одной команды не найдено. Очистите поиск или добавьте команду из Справочника справа.",
                                        )
                                        .size(12.5)
                                        .color(theme::TEXT_MUTED),
                                    );
                                } else {
                                    // Виртуализированный список: рисуем только видимые строки из row_range
                                    egui::ScrollArea::vertical()
                                        .id_salt(("cfg_ed_commands_scroll", kind))
                                        .max_height(cmd_scroll_h)
                                        .show_rows(ui, 84.0, total_filtered, |ui, row_range| {
                                            if let Some(visible_indices) =
                                                self.editor_ui.cached_filtered_entries.get(row_range)
                                            {
                                                for &entry_idx in visible_indices {
                                                    let Some(entry) =
                                                        self.editor_ui.cached_entries.get(entry_idx)
                                                    else {
                                                        continue;
                                                    };
                                                    let catalog_info = config_editor::describe_command(
                                                        kind,
                                                        &entry.key,
                                                    );

                                                    egui::Frame::new()
                                                        .fill(if entry.commented {
                                                            theme::BG_MANUSCRIPT
                                                        } else {
                                                            theme::SURFACE_CARD
                                                        })
                                                        .stroke(egui::Stroke::new(
                                                            1.0_f32,
                                                            theme::BORDER_SUBTLE,
                                                        ))
                                                        .corner_radius(2)
                                                        .inner_margin(egui::Margin::symmetric(10, 6))
                                                        .show(ui, |ui| {
                                                            ui.set_min_width(ui.available_width());
                                                            ui.set_min_height(72.0);
                                                            ui.set_max_height(72.0);

                                                            // Строка 1: переключатель ВКЛ/ВЫКЛ, имя команды и раздел
                                                            ui.horizontal(|ui| {
                                                                let (cmt_txt, cmt_col) =
                                                                    if entry.commented {
                                                                        ("ВЫКЛ //", theme::TEXT_MUTED)
                                                                    } else {
                                                                        ("ВКЛ", theme::SOUL_TEAL)
                                                                    };
                                                                if ui
                                                                    .add_enabled(
                                                                        interactive,
                                                                        egui::Button::new(
                                                                            theme::mono_text(
                                                                                cmt_txt,
                                                                                10.5,
                                                                                cmt_col,
                                                                            ),
                                                                        ),
                                                                    )
                                                                    .on_hover_text(if entry.commented {
                                                                        "Раскомментировать строку"
                                                                    } else {
                                                                        "Закомментировать строку (//)"
                                                                    })
                                                                    .clicked()
                                                                {
                                                                    pending_toggle_comment =
                                                                        Some(entry.line_idx);
                                                                }

                                                                let mut key_rt = theme::mono_text(
                                                                    &entry.key,
                                                                    12.5,
                                                                    if entry.commented {
                                                                        theme::TEXT_MUTED
                                                                    } else {
                                                                        pal.accent_light
                                                                    },
                                                                );
                                                                if entry.commented {
                                                                    key_rt = key_rt.strikethrough();
                                                                }
                                                                ui.add(
                                                                    egui::Label::new(key_rt)
                                                                        .truncate(),
                                                                );
                                                                ui.add(
                                                                    egui::Label::new(
                                                                        theme::mono_text(
                                                                            format!(
                                                                                "• {}",
                                                                                entry.section
                                                                            ),
                                                                            10.0,
                                                                            theme::TEXT_MUTED,
                                                                        ),
                                                                    )
                                                                    .truncate(),
                                                                );
                                                            });

                                                            // Строка 2: комментарий или описание из справочника
                                                            let hint_line = entry
                                                                .inline_comment
                                                                .as_deref()
                                                                .or_else(|| {
                                                                    catalog_info
                                                                        .map(|c| c.summary_ru)
                                                                });
                                                            if let Some(desc) = hint_line {
                                                                ui.add(
                                                                    egui::Label::new(
                                                                        RichText::new(desc)
                                                                            .size(11.0)
                                                                            .color(theme::TEXT_MUTED),
                                                                    )
                                                                    .truncate(),
                                                                )
                                                                .on_hover_text(desc);
                                                            } else {
                                                                ui.add_space(15.0);
                                                            }

                                                            // Строка 3: поле значения, быстрое переключение и переход к строке
                                                            ui.add_space(3.0);
                                                            ui.horizontal(|ui| {
                                                                ui.label(theme::mono_text(
                                                                    "Значение:",
                                                                    11.0,
                                                                    theme::TEXT_MUTED,
                                                                ));

                                                                if interactive {
                                                                    let mut val_buf =
                                                                        entry.value.clone();
                                                                    let ed = egui::TextEdit::singleline(
                                                                        &mut val_buf,
                                                                    )
                                                                    .id_salt((
                                                                        "cmd_val",
                                                                        kind,
                                                                        entry.line_idx,
                                                                    ))
                                                                    .font(egui::FontId::monospace(
                                                                        12.0,
                                                                    ))
                                                                    .desired_width(150.0);
                                                                    if ui.add(ed).changed() {
                                                                        pending_val_edit = Some((
                                                                            entry.line_idx,
                                                                            val_buf,
                                                                        ));
                                                                    }

                                                                    let trimmed_v =
                                                                        entry.value.trim();
                                                                    let toggled = if trimmed_v
                                                                        == "0"
                                                                    {
                                                                        Some("1")
                                                                    } else if trimmed_v == "1" {
                                                                        Some("0")
                                                                    } else if trimmed_v
                                                                        .eq_ignore_ascii_case(
                                                                            "true",
                                                                        )
                                                                    {
                                                                        Some("false")
                                                                    } else if trimmed_v
                                                                        .eq_ignore_ascii_case(
                                                                            "false",
                                                                        )
                                                                    {
                                                                        Some("true")
                                                                    } else {
                                                                        None
                                                                    };
                                                                    if let Some(next_v) = toggled {
                                                                        if ui
                                                                            .small_button("⇄")
                                                                            .on_hover_text(format!(
                                                                                "Переключить на «{next_v}»"
                                                                            ))
                                                                            .clicked()
                                                                        {
                                                                            pending_val_edit =
                                                                                Some((
                                                                                    entry.line_idx,
                                                                                    next_v
                                                                                        .to_owned(),
                                                                                ));
                                                                        }
                                                                    }
                                                                } else {
                                                                    ui.label(theme::mono_text(
                                                                        &entry.value,
                                                                        12.0,
                                                                        theme::SOUL_TEAL,
                                                                    ));
                                                                }

                                                                let line_lbl = format!(
                                                                    "стр. {}",
                                                                    entry.line_idx + 1
                                                                );
                                                                if ui
                                                                    .small_button(line_lbl)
                                                                    .on_hover_text(
                                                                        "Перейти к этой строке в коде",
                                                                    )
                                                                    .clicked()
                                                                {
                                                                    pending_jump_line =
                                                                        Some(entry.line_idx);
                                                                }
                                                            });
                                                        });
                                                }
                                            }
                                        });
                                }

                                if let Some((line_idx, new_val)) = pending_val_edit {
                                    *buf_ref = config_editor::set_line_value(
                                        buf_ref,
                                        kind,
                                        line_idx,
                                        &new_val,
                                    );
                                    *dirty_flag = true;
                                    self.editor_ui.text_rev =
                                        self.editor_ui.text_rev.wrapping_add(1);
                                }
                                if let Some(line_idx) = pending_toggle_comment {
                                    *buf_ref =
                                        config_editor::toggle_line_comment(buf_ref, line_idx);
                                    *dirty_flag = true;
                                    self.editor_ui.text_rev =
                                        self.editor_ui.text_rev.wrapping_add(1);
                                }
                                if let Some(line_idx) = pending_jump_line {
                                    self.editor_ui.view_mode = EditorViewMode::Code;
                                    self.editor_ui.scroll_to_line = Some(line_idx);
                                }
                            }
                        }
                    });

                    // ПРАВАЯ КОЛОНКА: Встроенный справочник команд Deadlock
                    if show_cat {
                        ui.add_space(6.0);
                        ui.vertical(|ui| {
                            ui.set_width(cat_w);
                            ui.set_max_width(cat_w);

                            theme::card_frame(ui, pal, false, |ui| {
                                let cat_col_top = ui.cursor().min.y;
                                ui.label(theme::serif_heading(
                                    "СПРАВОЧНИК КОМАНД",
                                    12.5,
                                    pal.accent_light,
                                ));
                                ui.add_space(4.0);
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.editor_ui.catalog_filter)
                                        .id_salt("cfg_ed_cat_filter")
                                        .desired_width(ui.available_width())
                                        .hint_text("Фильтр по справочнику…"),
                                );
                                ui.add_space(5.0);

                                ui.horizontal_wrapped(|ui| {
                                    if theme::deco_chip(
                                        ui,
                                        self.editor_ui.catalog_category.is_empty(),
                                        "Все",
                                        pal,
                                    )
                                    .clicked()
                                    {
                                        self.editor_ui.catalog_category.clear();
                                    }
                                    for cat in config_editor::categories_for(kind) {
                                        if theme::deco_chip(
                                            ui,
                                            self.editor_ui.catalog_category == cat,
                                            cat,
                                            pal,
                                        )
                                        .clicked()
                                        {
                                            self.editor_ui.catalog_category = cat.to_owned();
                                        }
                                    }
                                });

                                ui.add_space(6.0);
                                let cat_q = self.editor_ui.catalog_filter.trim().to_lowercase();
                                let sel_cat = self.editor_ui.catalog_category.clone();
                                let mut insert_req: Option<(&'static str, &'static str, &'static str)> =
                                    None;
                                let mut find_req: Option<&'static str> = None;
                                let used_top = (ui.cursor().min.y - cat_col_top).max(0.0);
                                let footer_reserve = if interactive { 78.0 } else { 10.0 };
                                let cat_scroll_h =
                                    (body_max_h - used_top - footer_reserve - 16.0).max(120.0);

                                egui::ScrollArea::vertical()
                                    .id_salt(("cfg_ed_catalog_scroll", kind))
                                    .max_height(cat_scroll_h)
                                    .show(ui, |ui| {
                                        for item in config_editor::catalog_for(kind) {
                                            if !sel_cat.is_empty() && item.category != sel_cat {
                                                continue;
                                            }
                                            if !cat_q.is_empty()
                                                && !item.key.to_lowercase().contains(&cat_q)
                                                && !item.summary_ru.to_lowercase().contains(&cat_q)
                                                && !item.category.to_lowercase().contains(&cat_q)
                                            {
                                                continue;
                                            }

                                            let already_present = self
                                                .editor_ui
                                                .cached_present_keys
                                                .contains(&item.key.to_ascii_lowercase());

                                            egui::Frame::new()
                                                .fill(theme::SURFACE_ELEVATED)
                                                .stroke(egui::Stroke::new(
                                                    1.0_f32,
                                                    theme::BORDER_SUBTLE,
                                                ))
                                                .corner_radius(2)
                                                .inner_margin(egui::Margin::same(8))
                                                .show(ui, |ui| {
                                                    ui.set_min_width(ui.available_width());
                                                    ui.add(
                                                        egui::Label::new(theme::mono_text(
                                                            item.key,
                                                            12.0,
                                                            pal.accent_light,
                                                        ))
                                                        .wrap(),
                                                    );
                                                    let rec_line = if item.recommended_value.is_empty()
                                                    {
                                                        format!("Раздел: {}", item.target_section)
                                                    } else {
                                                        format!(
                                                            "Рек.: {} • Умолч.: {}",
                                                            item.recommended_value,
                                                            item.default_value
                                                        )
                                                    };
                                                    ui.add(
                                                        egui::Label::new(theme::mono_text(
                                                            rec_line,
                                                            10.5,
                                                            theme::SOUL_TEAL,
                                                        ))
                                                        .wrap(),
                                                    );
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(item.summary_ru)
                                                                .size(11.0)
                                                                .color(theme::TEXT_MUTED),
                                                        )
                                                        .wrap(),
                                                    );
                                                    ui.add_space(4.0);
                                                    ui.horizontal_wrapped(|ui| {
                                                        if already_present {
                                                            theme::badge_pill(
                                                                ui,
                                                                "В файле",
                                                                theme::SOUL_TEAL,
                                                                false,
                                                            );
                                                            if ui
                                                                .small_button("Найти")
                                                                .on_hover_text(
                                                                    "Перейти к этой команде в файле",
                                                                )
                                                                .clicked()
                                                            {
                                                                find_req = Some(item.key);
                                                            }
                                                        } else if interactive
                                                            && ui
                                                                .small_button("+ Добавить")
                                                                .on_hover_text(format!(
                                                                    "Вставить в раздел {} со значением «{}»",
                                                                    item.target_section,
                                                                    item.recommended_value
                                                                ))
                                                                .clicked()
                                                        {
                                                            insert_req = Some((
                                                                item.target_section,
                                                                item.key,
                                                                item.recommended_value,
                                                            ));
                                                        }
                                                    });
                                                });
                                            ui.add_space(5.0);
                                        }
                                    });

                                if let Some(key) = find_req {
                                    self.editor_ui.search_query = key.to_owned();
                                    Self::sync_editor_cache(&mut self.editor_ui, kind, buf_ref);
                                    if !self.editor_ui.cached_matches.is_empty() {
                                        Self::jump_editor_to_match(&mut self.editor_ui, buf_ref, 0);
                                    }
                                    pending_sfx = Some(UiSound::Click);
                                }
                                if let Some((sec, key, val)) = insert_req {
                                    let (new_text, line_idx) = config_editor::insert_command_smart(
                                        buf_ref,
                                        kind,
                                        sec,
                                        key,
                                        val,
                                        None,
                                    );
                                    *buf_ref = new_text;
                                    *dirty_flag = true;
                                    self.editor_ui.text_rev =
                                        self.editor_ui.text_rev.wrapping_add(1);
                                    self.editor_ui.scroll_to_line = Some(line_idx);
                                    pending_sfx = Some(UiSound::Success);
                                    pending_status =
                                        Some((true, format!("Команда «{key}» добавлена")));
                                }

                                // Быстрое добавление произвольной команды
                                if interactive {
                                    ui.add_space(6.0);
                                    ui.separator();
                                    ui.add_space(4.0);
                                    ui.label(theme::mono_text(
                                        "Своя команда:",
                                        11.0,
                                        theme::TEXT_MUTED,
                                    ));
                                    ui.horizontal(|ui| {
                                        let row_w = ui.available_width();
                                        let key_w = (row_w * 0.50).max(80.0);
                                        let val_w = (row_w - key_w - 42.0).max(52.0);
                                        ui.add(
                                            egui::TextEdit::singleline(
                                                &mut self.editor_ui.custom_key,
                                            )
                                            .id_salt("cfg_ed_custom_key")
                                            .desired_width(key_w)
                                            .hint_text("команда"),
                                        );
                                        ui.add(
                                            egui::TextEdit::singleline(
                                                &mut self.editor_ui.custom_value,
                                            )
                                            .id_salt("cfg_ed_custom_val")
                                            .desired_width(val_w)
                                            .hint_text("знач."),
                                        );
                                        let can_add =
                                            !self.editor_ui.custom_key.trim().is_empty();
                                        if ui
                                            .add_enabled(can_add, egui::Button::new("+"))
                                            .on_hover_text("Добавить свою команду в конфиг")
                                            .clicked()
                                        {
                                            let k = self.editor_ui.custom_key.trim().to_owned();
                                            let v = self.editor_ui.custom_value.trim().to_owned();
                                            let def_sec = match kind {
                                                ConfigKind::GameInfo => "ConVars",
                                                ConfigKind::Video => "video.cfg",
                                                ConfigKind::Autoexec => "Autoexec",
                                            };
                                            let (new_text, line_idx) =
                                                config_editor::insert_command_smart(
                                                    buf_ref,
                                                    kind,
                                                    def_sec,
                                                    &k,
                                                    &v,
                                                    None,
                                                );
                                            *buf_ref = new_text;
                                            *dirty_flag = true;
                                            self.editor_ui.text_rev =
                                                self.editor_ui.text_rev.wrapping_add(1);
                                            self.editor_ui.scroll_to_line = Some(line_idx);
                                            self.editor_ui.custom_key.clear();
                                            self.editor_ui.custom_value.clear();
                                            pending_sfx = Some(UiSound::Success);
                                            pending_status =
                                                Some((true, format!("Команда «{k}» добавлена")));
                                        }
                                    });
                                }
                            });
                        });
                    }
                });
            });

        if let Some(snd) = pending_sfx {
            self.sfx(snd);
        }
        if let Some((ok, msg)) = pending_status {
            self.set_status(ok, msg);
        }
        if want_revert {
            self.revert_editor_preset(kind, &sel_name);
        }
        if let Some(and_apply) = save_action {
            self.save_editor_preset(kind, sel_name.clone(), and_apply);
        }
        match dirty_choice {
            Some(DirtyChoice::Save) => {
                self.sfx(UiSound::Success);
                self.save_editor_preset(kind, sel_name.clone(), false);
                match kind {
                    ConfigKind::GameInfo => self.gi_editor_dirty = false,
                    ConfigKind::Autoexec => self.ae_editor_dirty = false,
                    ConfigKind::Video => self.vid_editor_dirty = false,
                }
                if let Some(nav) = self.editor_ui.pending_dirty_nav.take() {
                    self.apply_pending_dirty_nav(nav);
                }
            }
            Some(DirtyChoice::Discard) => {
                self.sfx(UiSound::Click);
                self.discard_dirty_for_kind(kind);
                if let Some(nav) = self.editor_ui.pending_dirty_nav.take() {
                    self.apply_pending_dirty_nav(nav);
                }
            }
            Some(DirtyChoice::Cancel) => {
                self.sfx(UiSound::Click);
                self.editor_ui.pending_dirty_nav = None;
            }
            None => {}
        }

        let cur_dirty = self.is_kind_dirty(kind);
        if let Some(next_preset) = switch_preset {
            self.sfx(UiSound::Click);
            match decide_dirty_navigation(cur_dirty, &sel_name, &next_preset, false) {
                NavDecision::AskConfirmation => {
                    self.editor_ui.pending_dirty_nav =
                        Some(PendingDirtyNav::SwitchPreset(kind, next_preset));
                }
                NavDecision::ProceedImmediately => {
                    self.open_code_editor(kind, &next_preset);
                }
            }
        } else if let Some(next_kind) = switch_kind {
            self.sfx(UiSound::Click);
            match decide_dirty_navigation(cur_dirty, &sel_name, &sel_name, true) {
                NavDecision::AskConfirmation => {
                    self.editor_ui.pending_dirty_nav =
                        Some(PendingDirtyNav::SwitchKind(next_kind));
                }
                NavDecision::ProceedImmediately => {
                    let target = self.preferred_editor_preset(next_kind);
                    self.open_code_editor(next_kind, &target);
                }
            }
        }

        if !open {
            self.close_code_modal();
        }
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_editor_ui_state_shrink_caches_frees_editor_and_galley_caches() {
        let mut state = EditorUiState::default();
        let mut text = "\"GameInfo\"\n{\n    \"ConVars\"\n    {\n        \"fps_max\" \"240\"\n    }\n}\n".to_owned();
        state.text_rev = 7;
        state.parsed_key = Some((ConfigKind::GameInfo, 7));
        state.match_key = Some((ConfigKind::GameInfo, 7, "fps".to_owned(), false));
        state.filtered_key = Some((ConfigKind::GameInfo, 7, "fps".to_owned(), false));
        state.scroll_to_line = Some(4);
        state.select_char_range = Some((0, 7));
        state.cached_matches.push(TextMatch {
            start_byte: 0,
            end_byte: 3,
            line_idx: 4,
            col_char: 9,
        });
        state.cached_entries.push(ParsedEntry {
            line_idx: 4,
            section: "ConVars".to_owned(),
            key: "fps_max".to_owned(),
            value: "240".to_owned(),
            quoted: true,
            commented: false,
            inline_comment: None,
        });
        state.cached_filtered_entries.push(0);
        state.cached_present_keys.insert("fps_max".to_owned());
        state.cached_brace_check = Some(BraceCheck {
            balanced: true,
            open_count: 2,
            close_count: 2,
            first_error_line: None,
        });

        let ctx = egui::Context::default();
        theme::setup_fonts_and_style(&ctx, crate::settings::Theme::ShaurMeaw);
        let pal = theme::Palette::from_theme(crate::settings::Theme::ShaurMeaw);
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let opts = theme::CodeEditorOptions {
                    search: theme::CodeEditorSearch {
                        matches: &state.cached_matches,
                        active_match: Some(0),
                        scroll_to_line: None,
                        select_char_range: None,
                    },
                    brace_check: state.cached_brace_check,
                    can_revert: false,
                    line_count: Some(7),
                    galley_cache: Some(&mut state.galley_cache),
                    galley_search_sig: 42,
                };
                let _ = theme::code_editor_manuscript(
                    ui,
                    "test_editor",
                    "gameinfo.gi",
                    &mut text,
                    true,
                    12,
                    240.0,
                    13.0,
                    theme::HighlightMode::Vdf,
                    false,
                    false,
                    false,
                    None,
                    opts,
                    &pal,
                );
            });
        });

        assert!(state.galley_cache.is_populated());

        state.shrink_caches();

        assert!(state.parsed_key.is_none());
        assert!(state.match_key.is_none());
        assert!(state.filtered_key.is_none());
        assert!(state.scroll_to_line.is_none());
        assert!(state.select_char_range.is_none());
        assert!(state.cached_matches.is_empty());
        assert!(state.cached_entries.is_empty());
        assert!(state.cached_filtered_entries.is_empty());
        assert!(state.cached_present_keys.is_empty());
        assert!(state.cached_brace_check.is_none());
        assert!(!state.galley_cache.is_populated());
    }

    #[test]
    fn test_editor_modal_bounds_fit_640x440_scaled_and_dirty_guard_prompts() {
        // При окне 640x440 и масштабе 1.25 логический размер экрана равен 512x352.
        let screen = egui::vec2(512.0, 352.0);
        let (def_sz, min_sz, max_sz) = compute_editor_modal_bounds(screen);
        assert!(
            max_sz.x <= screen.x && max_sz.y <= screen.y,
            "max_size={max_sz:?} не должен вылезать за viewport {screen:?}"
        );
        assert!(min_sz.x <= max_sz.x && min_sz.y <= max_sz.y);
        assert!(def_sz.x <= max_sz.x && def_sz.y <= max_sz.y);

        assert_eq!(
            decide_dirty_navigation(true, "PresetA", "PresetB", false),
            NavDecision::AskConfirmation
        );
        assert_eq!(
            decide_dirty_navigation(true, "PresetA", "PresetA", true),
            NavDecision::AskConfirmation
        );
        assert_eq!(
            decide_dirty_navigation(true, "PresetA", "PresetA", false),
            NavDecision::ProceedImmediately
        );
        assert_eq!(
            decide_dirty_navigation(false, "PresetA", "PresetB", false),
            NavDecision::ProceedImmediately
        );
    }
}
