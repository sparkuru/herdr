use super::state::ThemeSlot;
use super::*;
use crossterm::event::{KeyCode, KeyModifiers};

pub(super) fn normalized_theme_name(name: &str) -> String {
    name.to_lowercase().replace([' ', '_'], "-")
}

pub(super) fn indicator_index(style: crate::config::StatusIndicatorStyle) -> usize {
    usize::from(style == crate::config::StatusIndicatorStyle::Symbols)
}

const THEME_GALLERY_DOUBLE_CLICK: std::time::Duration = std::time::Duration::from_millis(500);

pub(super) fn toast_index(delivery: crate::config::ToastDelivery) -> usize {
    match delivery {
        crate::config::ToastDelivery::Off => 0,
        crate::config::ToastDelivery::Herdr => 1,
        crate::config::ToastDelivery::Terminal => 2,
        crate::config::ToastDelivery::System => 3,
    }
}

fn duration_seconds_for_choice(index: usize) -> Option<u64> {
    match index {
        4 => Some(0),
        5 => Some(3),
        6 => Some(5),
        7 => Some(10),
        _ => None,
    }
}

pub(super) const THEME_MODE_AUTO: usize = 0;
pub(super) const THEME_MODE_FIXED: usize = 1;
pub(super) const THEME_TRANSPARENT_TOGGLE: usize = 2;
pub(super) const THEME_SLOT_DARK: usize = 3;
pub(super) const THEME_SLOT_LIGHT: usize = 4;
pub(super) const THEME_NAME_START: usize = 5;

pub(super) const ORDERED_THEMES: &[&str] = crate::config::THEME_NAMES;

pub(super) fn theme_name_row_index(name: &str) -> usize {
    let normalized = normalized_theme_name(name);
    ORDERED_THEMES
        .iter()
        .position(|candidate| normalized_theme_name(candidate) == normalized)
        .unwrap_or(0)
}

pub(super) fn theme_choice_count(_settings: &ClientSettingsOverlay) -> usize {
    THEME_NAME_START + ORDERED_THEMES.len()
}

pub(super) fn integration_needs_install(info: &crate::api::schema::IntegrationInfo) -> bool {
    info.state == crate::api::schema::IntegrationState::Outdated
        || info.available && info.state == crate::api::schema::IntegrationState::NotInstalled
}

impl ClientShellState {
    pub(super) fn open_settings_overlay(&mut self) {
        let base_mode = match self.config.theme_runtime.mode {
            crate::config::ThemeMode::Auto => crate::config::ThemeMode::Auto,
            crate::config::ThemeMode::Fixed | crate::config::ThemeMode::Transparent => {
                crate::config::ThemeMode::Fixed
            }
        };
        let transparent = self.config.theme_runtime.is_transparent();
        let active_slot = if base_mode == crate::config::ThemeMode::Auto {
            ThemeSlot::Dark
        } else {
            ThemeSlot::Manual
        };
        let theme_cursor = theme_name_row_index(match active_slot {
            ThemeSlot::Dark => &self.config.theme_runtime.dark_name,
            ThemeSlot::Light => &self.config.theme_runtime.light_name,
            ThemeSlot::Manual => &self.config.theme_runtime.manual_name,
        });
        let selected = THEME_NAME_START + theme_cursor;
        let indicator_choice = indicator_index(self.config.status_indicators);
        let sound_choice = usize::from(!self.config.sound_enabled);
        let toast_choice = toast_index(self.config.toast_delivery);
        let duration_seconds = self.config.toast_duration_seconds;
        self.config.preview_transparent = None;
        self.overlay = Some(ClientShellOverlay::Settings(ClientSettingsOverlay {
            section: ClientSettingsSection::Theme,
            selected,
            original_theme_name: self.config.theme_runtime.manual_name.clone(),
            original_dark_name: self.config.theme_runtime.dark_name.clone(),
            original_light_name: self.config.theme_runtime.light_name.clone(),
            original_theme_mode: base_mode,
            original_transparent: transparent,
            theme_preview: None,
            dark_preview: None,
            light_preview: None,
            mode_preview: None,
            transparent_preview: None,
            active_slot,
            integrations: Vec::new(),
            integration_messages: Vec::new(),
            loading_integrations: false,
            installing_integrations: false,
            theme_cursor,
            indicator_choice,
            sound_choice,
            toast_choice,
            duration_seconds,
            dirty: false,
            hover_choice: None,
            hover_section: None,
            integration_scroll: 0,
            save_error: None,
            gallery_scroll: None,
            gallery_click: None,
            host_light: self.host_appearance.map(|appearance| {
                matches!(appearance, crate::terminal_theme::HostAppearance::Light)
            }),
        }));
    }

    fn selected_index_for_settings_section(&self, section: ClientSettingsSection) -> usize {
        match section {
            ClientSettingsSection::Theme => {
                if let Some(ClientShellOverlay::Settings(settings)) = self.overlay.as_ref() {
                    return THEME_NAME_START
                        + settings
                            .theme_cursor
                            .min(ORDERED_THEMES.len().saturating_sub(1));
                }
                let active = match self.config.theme_runtime.mode {
                    crate::config::ThemeMode::Auto => &self.config.theme_runtime.dark_name,
                    _ => &self.config.theme_runtime.manual_name,
                };
                THEME_NAME_START + theme_name_row_index(active)
            }
            ClientSettingsSection::Indicators => self
                .overlay
                .as_ref()
                .and_then(|o| match o {
                    ClientShellOverlay::Settings(s) => Some(s.indicator_choice),
                    _ => None,
                })
                .unwrap_or_else(|| indicator_index(self.config.status_indicators)),
            ClientSettingsSection::Sound => self
                .overlay
                .as_ref()
                .and_then(|o| match o {
                    ClientShellOverlay::Settings(s) => Some(s.sound_choice),
                    _ => None,
                })
                .unwrap_or_else(|| usize::from(!self.config.sound_enabled)),
            ClientSettingsSection::Toast => self
                .overlay
                .as_ref()
                .and_then(|o| match o {
                    ClientShellOverlay::Settings(s) => Some(s.toast_choice),
                    _ => None,
                })
                .unwrap_or_else(|| toast_index(self.config.toast_delivery)),
            ClientSettingsSection::Integrations => 0,
        }
    }

    pub(super) fn select_settings_section(
        &mut self,
        section: ClientSettingsSection,
        outcome: &mut ClientShellInput,
    ) {
        let selected = self.selected_index_for_settings_section(section);
        let request_integrations = matches!(section, ClientSettingsSection::Integrations)
            && matches!(
                self.overlay,
                Some(ClientShellOverlay::Settings(ClientSettingsOverlay {
                    loading_integrations: false,
                    installing_integrations: false,
                    ..
                }))
            );
        if let Some(ClientShellOverlay::Settings(settings)) = self.overlay.as_mut() {
            if settings.section == ClientSettingsSection::Theme
                && settings.selected >= THEME_NAME_START
            {
                settings.theme_cursor = settings.selected - THEME_NAME_START;
            }
            settings.section = section;
            settings.selected = selected;
            settings.hover_choice = None;
            settings.hover_section = None;
            settings.gallery_click = None;
        }
        if request_integrations {
            self.queue_integration_list(outcome, true);
        }
        outcome.repaint = true;
    }

    fn move_settings_section(&mut self, delta: isize, outcome: &mut ClientShellInput) {
        let Some(ClientShellOverlay::Settings(settings)) = self.overlay.as_ref() else {
            return;
        };
        let current = ClientSettingsSection::ALL
            .iter()
            .position(|section| *section == settings.section)
            .unwrap_or(0);
        let next = (current as isize + delta).rem_euclid(ClientSettingsSection::ALL.len() as isize)
            as usize;
        self.select_settings_section(ClientSettingsSection::ALL[next], outcome);
    }

    fn settings_choice_count(&self) -> usize {
        match self.overlay.as_ref() {
            Some(ClientShellOverlay::Settings(settings)) => match settings.section {
                ClientSettingsSection::Theme => theme_choice_count(settings),
                ClientSettingsSection::Indicators => 2,
                ClientSettingsSection::Sound => 4,
                ClientSettingsSection::Toast => 8,
                ClientSettingsSection::Integrations => settings.integrations.len(),
            },
            _ => 0,
        }
    }

    pub(super) fn move_settings_selection(&mut self, delta: isize) {
        let count = self.settings_choice_count();
        let mut preview_name = false;
        {
            let Some(ClientShellOverlay::Settings(settings)) = self.overlay.as_mut() else {
                return;
            };
            settings.gallery_click = None;
            settings.hover_choice = None;
            if count == 0 {
                settings.selected = 0;
                return;
            }
            let fixed_mode = settings.section == ClientSettingsSection::Theme
                && Self::theme_base_mode(settings) != crate::config::ThemeMode::Auto;
            let mut next = settings.selected as isize;
            let step = if delta >= 0 { 1 } else { -1 };
            let mut remaining = delta.abs().max(1);
            while remaining > 0 {
                let candidate = next + step;
                if candidate < 0 || candidate >= count as isize {
                    break;
                }
                next = candidate;
                let idx = next as usize;
                let disabled_slot =
                    fixed_mode && (idx == THEME_SLOT_DARK || idx == THEME_SLOT_LIGHT);
                if !disabled_slot {
                    remaining -= 1;
                }
            }
            settings.selected = next.clamp(0, count.saturating_sub(1) as isize) as usize;
            if settings.section == ClientSettingsSection::Theme {
                settings.gallery_scroll = None;
                if settings.selected >= THEME_NAME_START {
                    settings.theme_cursor = settings.selected - THEME_NAME_START;
                    preview_name = true;
                }
            }
        }
        if preview_name {
            self.preview_selected_theme_name();
        }
    }

    pub(super) fn select_settings_choice(&mut self, index: usize) {
        let count = self.settings_choice_count();
        if let Some(ClientShellOverlay::Settings(settings)) = self.overlay.as_mut() {
            if count > 0 {
                settings.selected = index.min(count - 1);
                if settings.section == ClientSettingsSection::Theme
                    && settings.selected >= THEME_NAME_START
                {
                    settings.theme_cursor = settings.selected - THEME_NAME_START;
                }
            }
        }
        if matches!(
            self.overlay,
            Some(ClientShellOverlay::Settings(ClientSettingsOverlay {
                section: ClientSettingsSection::Theme,
                ..
            }))
        ) {
            if index < THEME_NAME_START {
                let fixed_mode = self
                    .overlay
                    .as_ref()
                    .and_then(|o| match o {
                        ClientShellOverlay::Settings(s) => {
                            Some(Self::theme_base_mode(s) != crate::config::ThemeMode::Auto)
                        }
                        _ => None,
                    })
                    .unwrap_or(false);
                if fixed_mode && (index == THEME_SLOT_DARK || index == THEME_SLOT_LIGHT) {
                    return;
                }
                self.activate_selected_theme_control();
            } else {
                self.preview_selected_theme_name();
            }
        }
    }

    pub(super) fn scroll_theme_gallery(&mut self, delta_rows: isize) {
        let popup = self.hits.settings_popup;
        if popup.width == 0 || popup.height == 0 {
            return;
        }
        let (width, height) = super::theme_gallery::content_size(popup);
        let Some(ClientShellOverlay::Settings(settings)) = self.overlay.as_mut() else {
            return;
        };
        if settings.section != ClientSettingsSection::Theme {
            return;
        }
        let auto = Self::theme_gallery_is_auto(settings);
        let cursor = settings
            .theme_cursor
            .min(ORDERED_THEMES.len().saturating_sub(1));
        let gallery =
            super::theme_gallery::layout(width, height, auto, cursor, settings.gallery_scroll);
        let max_scroll = gallery.max_scroll as isize;
        let next = (gallery.scroll as isize + delta_rows).clamp(0, max_scroll) as usize;
        settings.gallery_scroll = Some(next);
        settings.gallery_click = None;
        settings.hover_choice = None;
    }

    pub(super) fn clear_theme_gallery_click(&mut self) {
        if let Some(ClientShellOverlay::Settings(settings)) = self.overlay.as_mut() {
            settings.gallery_click = None;
        }
    }

    pub(super) fn activate_theme_gallery_card(
        &mut self,
        index: usize,
        outcome: &mut ClientShellInput,
    ) {
        let now = std::time::Instant::now();
        let theme_index = index.saturating_sub(THEME_NAME_START);
        let double_click = match self.overlay.as_ref() {
            Some(ClientShellOverlay::Settings(settings)) => {
                settings.section == ClientSettingsSection::Theme
                    && settings.gallery_click.is_some_and(|(last, at)| {
                        last == theme_index
                            && now.saturating_duration_since(at) <= THEME_GALLERY_DOUBLE_CLICK
                    })
            }
            _ => false,
        };

        if double_click {
            self.clear_theme_gallery_click();
            self.select_settings_choice(index);
            self.apply_settings_choice(outcome);
            return;
        }

        if let Some(ClientShellOverlay::Settings(settings)) = self.overlay.as_mut() {
            settings.gallery_click = Some((theme_index, now));
        }
        self.select_settings_choice(index);
        outcome.repaint = true;
    }

    pub(super) fn move_theme_gallery_grid(&mut self, delta_x: isize, delta_y: isize) {
        let popup = self.hits.settings_popup;
        if popup.width == 0 || popup.height == 0 {
            self.move_settings_selection(if delta_y != 0 { delta_y } else { delta_x });
            return;
        }
        let (width, height) = super::theme_gallery::content_size(popup);

        let mut preview_theme = false;
        {
            let Some(ClientShellOverlay::Settings(settings)) = self.overlay.as_mut() else {
                return;
            };
            if settings.section != ClientSettingsSection::Theme {
                settings.gallery_click = None;
                settings.hover_choice = None;
                return;
            }
            if settings.selected < THEME_NAME_START {
                return;
            }
            let auto = Self::theme_gallery_is_auto(settings);
            let cursor = settings
                .theme_cursor
                .min(ORDERED_THEMES.len().saturating_sub(1));
            let gallery =
                super::theme_gallery::layout(width, height, auto, cursor, settings.gallery_scroll);
            if gallery.grid.is_empty() {
                return;
            }
            let mut pos = None;
            for (row_idx, row) in gallery.grid.iter().enumerate() {
                if let Some(col_idx) = row.iter().position(|idx| *idx == cursor) {
                    pos = Some((row_idx, col_idx));
                    break;
                }
            }
            let (row_idx, col_idx) = pos.unwrap_or((0, 0));
            if delta_y < 0 && row_idx == 0 {
                settings.gallery_click = None;
                settings.hover_choice = None;
                settings.gallery_scroll = None;
                let fixed_mode = Self::theme_base_mode(settings) != crate::config::ThemeMode::Auto;
                let mut idx = THEME_NAME_START as isize - 1;
                while idx >= 0 {
                    let control = idx as usize;
                    let disabled =
                        fixed_mode && (control == THEME_SLOT_DARK || control == THEME_SLOT_LIGHT);
                    if !disabled {
                        settings.selected = control;
                        break;
                    }
                    idx -= 1;
                }
            } else {
                let new_row = (row_idx as isize + delta_y)
                    .clamp(0, gallery.grid.len().saturating_sub(1) as isize)
                    as usize;
                let row = &gallery.grid[new_row];
                let new_col = if row.is_empty() {
                    0
                } else {
                    (col_idx as isize + delta_x).clamp(0, row.len().saturating_sub(1) as isize)
                        as usize
                };
                let next = row.get(new_col).copied().unwrap_or(cursor);
                settings.gallery_click = None;
                settings.hover_choice = None;
                settings.theme_cursor = next;
                settings.selected = THEME_NAME_START + next;
                settings.gallery_scroll = None;
                preview_theme = true;
            }
        }

        if preview_theme {
            self.preview_selected_theme_name();
        }
    }

    fn audition_sound(&self, sound: crate::sound::Sound) {
        crate::sound::play(sound, &self.config.sound_config);
    }

    pub(super) fn activate_settings_choice(
        &mut self,
        index: usize,
        outcome: &mut ClientShellInput,
    ) {
        let section = match self.overlay.as_ref() {
            Some(ClientShellOverlay::Settings(settings)) => settings.section,
            _ => return,
        };
        match section {
            ClientSettingsSection::Theme => {
                self.select_settings_choice(index);
                outcome.repaint = true;
            }
            ClientSettingsSection::Indicators => {
                if index > 1 {
                    return;
                }
                if let Some(ClientShellOverlay::Settings(settings)) = self.overlay.as_mut() {
                    settings.selected = index;
                    settings.indicator_choice = index;
                    settings.dirty = Self::settings_dirty(settings, &self.config);
                }
                outcome.repaint = true;
            }
            ClientSettingsSection::Sound => {
                if index <= 1 {
                    if let Some(ClientShellOverlay::Settings(settings)) = self.overlay.as_mut() {
                        settings.selected = index;
                        settings.sound_choice = index;
                        settings.dirty = Self::settings_dirty(settings, &self.config);
                    }
                } else if index == 2 {
                    if let Some(ClientShellOverlay::Settings(settings)) = self.overlay.as_mut() {
                        settings.selected = index;
                    }
                    self.audition_sound(crate::sound::Sound::Done);
                } else if index == 3 {
                    if let Some(ClientShellOverlay::Settings(settings)) = self.overlay.as_mut() {
                        settings.selected = index;
                    }
                    self.audition_sound(crate::sound::Sound::Request);
                }
                outcome.repaint = true;
            }
            ClientSettingsSection::Toast => {
                if index <= 3 {
                    if let Some(ClientShellOverlay::Settings(settings)) = self.overlay.as_mut() {
                        settings.selected = index;
                        settings.toast_choice = index;
                        settings.dirty = Self::settings_dirty(settings, &self.config);
                    }
                } else if let Some(seconds) = duration_seconds_for_choice(index) {
                    if let Some(ClientShellOverlay::Settings(settings)) = self.overlay.as_mut() {
                        settings.selected = index;
                        settings.duration_seconds = seconds;
                        settings.dirty = Self::settings_dirty(settings, &self.config);
                    }
                }
                outcome.repaint = true;
            }
            ClientSettingsSection::Integrations => {
                if let Some(ClientShellOverlay::Settings(settings)) = self.overlay.as_mut() {
                    settings.selected = index.min(settings.integrations.len().saturating_sub(1));
                }
                outcome.repaint = true;
            }
        }
    }

    pub(super) fn theme_base_mode(settings: &ClientSettingsOverlay) -> crate::config::ThemeMode {
        match settings
            .mode_preview
            .unwrap_or(settings.original_theme_mode)
        {
            crate::config::ThemeMode::Auto => crate::config::ThemeMode::Auto,
            crate::config::ThemeMode::Fixed | crate::config::ThemeMode::Transparent => {
                crate::config::ThemeMode::Fixed
            }
        }
    }

    pub(super) fn theme_gallery_is_auto(settings: &ClientSettingsOverlay) -> bool {
        Self::theme_base_mode(settings) == crate::config::ThemeMode::Auto
    }

    fn theme_transparent(settings: &ClientSettingsOverlay) -> bool {
        settings
            .transparent_preview
            .unwrap_or(settings.original_transparent)
    }

    fn ensure_theme_draft(settings: &mut ClientSettingsOverlay) {
        let has_draft = settings.mode_preview.is_some()
            || settings.transparent_preview.is_some()
            || settings.theme_preview.is_some()
            || settings.dark_preview.is_some()
            || settings.light_preview.is_some();
        if has_draft {
            return;
        }
        settings.mode_preview = Some(settings.original_theme_mode);
        settings.transparent_preview = Some(settings.original_transparent);
        settings.theme_preview = Some(settings.original_theme_name.clone());
        settings.dark_preview = Some(settings.original_dark_name.clone());
        settings.light_preview = Some(settings.original_light_name.clone());
    }

    fn preview_selected_theme_name(&mut self) {
        let Some(ClientShellOverlay::Settings(settings)) = self.overlay.as_mut() else {
            return;
        };
        if settings.selected < THEME_NAME_START {
            return;
        }
        let Some(name) = ORDERED_THEMES
            .get(settings.selected - THEME_NAME_START)
            .copied()
        else {
            return;
        };
        Self::ensure_theme_draft(settings);
        settings.theme_cursor = settings.selected - THEME_NAME_START;
        let base_mode = Self::theme_base_mode(settings);
        let active_slot = settings.active_slot;
        match active_slot {
            ThemeSlot::Dark if base_mode == crate::config::ThemeMode::Auto => {
                settings.dark_preview = Some(name.to_owned());
            }
            ThemeSlot::Light if base_mode == crate::config::ThemeMode::Auto => {
                settings.light_preview = Some(name.to_owned());
            }
            ThemeSlot::Manual => {
                settings.theme_preview = Some(name.to_owned());
            }
            ThemeSlot::Dark | ThemeSlot::Light => {
                settings.theme_preview = Some(name.to_owned());
            }
        }
        settings.dirty = Self::settings_dirty(settings, &self.config);
        self.refresh_host_palette();
    }
    fn activate_selected_theme_control(&mut self) {
        let Some(ClientShellOverlay::Settings(settings)) = self.overlay.as_mut() else {
            return;
        };
        let selected = settings.selected;
        let base_mode = Self::theme_base_mode(settings);
        let fixed_mode = base_mode != crate::config::ThemeMode::Auto;
        if fixed_mode && (selected == THEME_SLOT_DARK || selected == THEME_SLOT_LIGHT) {
            return;
        }
        Self::ensure_theme_draft(settings);
        match selected {
            THEME_MODE_AUTO => {
                settings.mode_preview = Some(crate::config::ThemeMode::Auto);
                if settings.active_slot == ThemeSlot::Manual {
                    settings.active_slot = ThemeSlot::Dark;
                }
            }
            THEME_MODE_FIXED => {
                settings.mode_preview = Some(crate::config::ThemeMode::Fixed);
                settings.active_slot = ThemeSlot::Manual;
            }
            THEME_TRANSPARENT_TOGGLE => {
                let current = settings
                    .transparent_preview
                    .unwrap_or(settings.original_transparent);
                settings.transparent_preview = Some(!current);
            }
            THEME_SLOT_DARK => {
                if base_mode == crate::config::ThemeMode::Auto {
                    settings.active_slot = ThemeSlot::Dark;
                }
            }
            THEME_SLOT_LIGHT => {
                if base_mode == crate::config::ThemeMode::Auto {
                    settings.active_slot = ThemeSlot::Light;
                }
            }
            _ => return,
        }
        settings.dirty = Self::settings_dirty(settings, &self.config);
        self.refresh_host_palette();
    }

    pub(super) fn cancel_settings_overlay(&mut self) {
        let is_settings = matches!(self.overlay, Some(ClientShellOverlay::Settings(_)));
        if !is_settings {
            return;
        }
        self.overlay = None;
        self.config.preview_transparent = None;
        self.refresh_host_palette();
    }

    fn theme_draft_values(
        settings: &ClientSettingsOverlay,
    ) -> (String, String, String, crate::config::ThemeMode, bool) {
        let manual = settings
            .theme_preview
            .clone()
            .unwrap_or_else(|| settings.original_theme_name.clone());
        let dark = settings
            .dark_preview
            .clone()
            .unwrap_or_else(|| settings.original_dark_name.clone());
        let light = settings
            .light_preview
            .clone()
            .unwrap_or_else(|| settings.original_light_name.clone());
        let base_mode = Self::theme_base_mode(settings);
        let transparent = Self::theme_transparent(settings);
        (manual, dark, light, base_mode, transparent)
    }

    fn settings_has_theme_changes(settings: &ClientSettingsOverlay) -> bool {
        let (manual, dark, light, mode, transparent) = Self::theme_draft_values(settings);
        manual != settings.original_theme_name
            || dark != settings.original_dark_name
            || light != settings.original_light_name
            || mode != settings.original_theme_mode
            || transparent != settings.original_transparent
    }

    pub(super) fn settings_dirty(
        settings: &ClientSettingsOverlay,
        config: &ClientShellConfig,
    ) -> bool {
        Self::settings_has_theme_changes(settings)
            || settings.indicator_choice != indicator_index(config.status_indicators)
            || (settings.sound_choice == 0) != config.sound_enabled
            || settings.toast_choice != toast_index(config.toast_delivery)
            || settings.duration_seconds != config.toast_duration_seconds
    }

    fn save_settings_batch(&mut self, outcome: &mut ClientShellInput) -> bool {
        let Some(ClientShellOverlay::Settings(settings)) = self.overlay.as_ref() else {
            return false;
        };

        let mut edits: Vec<crate::config::ConfigEdit<'_>> = Vec::new();
        let theme_values =
            Self::settings_has_theme_changes(settings).then(|| Self::theme_draft_values(settings));
        if let Some((manual, dark, light, mode, transparent)) = theme_values.as_ref() {
            edits.push(crate::config::ConfigEdit::Theme {
                name: manual,
                mode: *mode,
                transparent: *transparent,
                light_name: light,
                dark_name: dark,
            });
        }

        let indicator_changed =
            settings.indicator_choice != indicator_index(self.config.status_indicators);
        if indicator_changed {
            let style = if settings.indicator_choice == 0 {
                crate::config::StatusIndicatorStyle::Dots
            } else {
                crate::config::StatusIndicatorStyle::Symbols
            };
            edits.push(crate::config::ConfigEdit::StatusIndicators(style));
        }

        let sound_enabled = settings.sound_choice == 0;
        if sound_enabled != self.config.sound_enabled {
            edits.push(crate::config::ConfigEdit::Sound(sound_enabled));
        }

        if settings.toast_choice != toast_index(self.config.toast_delivery) {
            let delivery = match settings.toast_choice {
                0 => crate::config::ToastDelivery::Off,
                1 => crate::config::ToastDelivery::Herdr,
                2 => crate::config::ToastDelivery::Terminal,
                _ => crate::config::ToastDelivery::System,
            };
            edits.push(crate::config::ConfigEdit::ToastDelivery(delivery));
        }

        if settings.duration_seconds != self.config.toast_duration_seconds {
            edits.push(crate::config::ConfigEdit::ToastDuration(
                settings.duration_seconds,
            ));
        }

        if edits.is_empty() {
            return true;
        }

        if let Err(error) = crate::config::write_edit(crate::config::ConfigEdit::Batch(&edits)) {
            if let Some(ClientShellOverlay::Settings(settings)) = self.overlay.as_mut() {
                settings.save_error = Some(error);
            }
            outcome.repaint = true;
            return false;
        }

        if let Some(ClientShellOverlay::Settings(settings)) = self.overlay.as_mut() {
            settings.save_error = None;
        }
        self.reload_client_config();
        self.push_endpoint_method_with_kind(
            crate::api::schema::Method::ServerReloadConfig(
                crate::api::schema::EmptyParams::default(),
            ),
            PendingEndpointKind::ReloadConfig,
            outcome,
        );
        outcome.repaint = true;
        true
    }

    pub(super) fn apply_settings_choice(&mut self, outcome: &mut ClientShellInput) {
        let Some(ClientShellOverlay::Settings(settings)) = self.overlay.as_ref() else {
            return;
        };
        if settings.section == ClientSettingsSection::Integrations {
            self.install_recommended_integrations(outcome);
            return;
        }
        if self.save_settings_batch(outcome) {
            self.cancel_settings_overlay();
            outcome.repaint = true;
        }
    }
    fn queue_integration_list(&mut self, outcome: &mut ClientShellInput, clear_messages: bool) {
        if let Some(ClientShellOverlay::Settings(settings)) = self.overlay.as_mut() {
            settings.loading_integrations = true;
            if clear_messages {
                settings.integration_messages.clear();
            }
        }
        if !self.push_endpoint_method_with_kind(
            crate::api::schema::Method::IntegrationList(crate::api::schema::EmptyParams::default()),
            PendingEndpointKind::IntegrationList,
            outcome,
        ) {
            if let Some(ClientShellOverlay::Settings(settings)) = self.overlay.as_mut() {
                settings.loading_integrations = false;
            }
        }
    }

    fn install_recommended_integrations(&mut self, outcome: &mut ClientShellInput) {
        if self.pending_integration_installs > 0 {
            return;
        }
        let targets = match self.overlay.as_ref() {
            Some(ClientShellOverlay::Settings(settings)) => settings
                .integrations
                .iter()
                .filter(|integration| integration_needs_install(integration))
                .map(|integration| integration.target)
                .collect::<Vec<_>>(),
            _ => return,
        };
        if targets.is_empty() {
            return;
        }
        if let Some(ClientShellOverlay::Settings(settings)) = self.overlay.as_mut() {
            settings.installing_integrations = true;
            settings.integration_messages.clear();
        }
        self.pending_integration_installs = 0;
        for target in targets {
            if self.push_endpoint_method_with_kind(
                crate::api::schema::Method::IntegrationInstall(
                    crate::api::schema::IntegrationInstallParams { target },
                ),
                PendingEndpointKind::IntegrationInstall,
                outcome,
            ) {
                self.pending_integration_installs += 1;
            }
        }
        if self.pending_integration_installs == 0 {
            if let Some(ClientShellOverlay::Settings(settings)) = self.overlay.as_mut() {
                settings.installing_integrations = false;
            }
        }
        outcome.repaint = true;
    }

    pub(super) fn handle_settings_endpoint_result(
        &mut self,
        kind: PendingEndpointKind,
        result: Result<crate::api::schema::ResponseResult, ClientShellEndpointError>,
    ) -> (bool, Vec<ClientShellAction>) {
        match kind {
            PendingEndpointKind::IntegrationList => {
                if let Some(ClientShellOverlay::Settings(settings)) = self.overlay.as_mut() {
                    settings.loading_integrations = false;
                    match result {
                        Ok(crate::api::schema::ResponseResult::IntegrationList {
                            integrations,
                        }) => {
                            settings.integrations = integrations;
                            let max = settings.integrations.len().saturating_sub(1);
                            settings.selected = settings.selected.min(max);
                            settings.integration_scroll = settings.integration_scroll.min(max);
                        }
                        Ok(_) => {
                            self.set_endpoint_error(
                                "endpoint returned an unexpected integration list result",
                            );
                        }
                        Err(_) => {}
                    }
                }
                (true, Vec::new())
            }
            PendingEndpointKind::IntegrationInstall => {
                let cancelled = result
                    .as_ref()
                    .is_err_and(|error| error.code.as_deref() == Some("endpoint_cancelled"));
                self.pending_integration_installs =
                    self.pending_integration_installs.saturating_sub(1);
                if let Some(ClientShellOverlay::Settings(settings)) = self.overlay.as_mut() {
                    match result {
                        Ok(crate::api::schema::ResponseResult::IntegrationInstall {
                            details,
                            ..
                        }) => settings.integration_messages.extend(details.messages),
                        Ok(_) => settings
                            .integration_messages
                            .push("endpoint returned an unexpected integration result".into()),
                        Err(error) => settings.integration_messages.push(error.message),
                    }
                    settings.installing_integrations = self.pending_integration_installs > 0;
                }
                let actions = if !cancelled
                    && self.pending_integration_installs == 0
                    && matches!(self.overlay, Some(ClientShellOverlay::Settings(_)))
                {
                    let mut deferred = ClientShellInput::default();
                    self.queue_integration_list(&mut deferred, false);
                    deferred.actions
                } else {
                    Vec::new()
                };
                (true, actions)
            }
            _ => (false, Vec::new()),
        }
    }

    pub(super) fn route_settings_key(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) -> bool {
        if !matches!(self.overlay, Some(ClientShellOverlay::Settings(_))) {
            return false;
        }
        let (code, modifiers) = crate::config::normalize_key_combo((key.code, key.modifiers));
        if code == KeyCode::Esc {
            if !matches!(
                self.overlay,
                Some(ClientShellOverlay::Settings(ClientSettingsOverlay {
                    installing_integrations: true,
                    ..
                }))
            ) {
                self.cancel_settings_overlay();
                outcome.repaint = true;
            }
            return true;
        }
        if matches!(code, KeyCode::Tab) && modifiers.is_empty() {
            self.clear_theme_gallery_click();
            self.move_settings_section(1, outcome);
            return true;
        }
        if matches!(code, KeyCode::BackTab) && modifiers.difference(KeyModifiers::SHIFT).is_empty()
        {
            self.clear_theme_gallery_click();
            self.move_settings_section(-1, outcome);
            return true;
        }

        let section = match self.overlay.as_ref() {
            Some(ClientShellOverlay::Settings(settings)) => settings.section,
            _ => return true,
        };

        if matches!(code, KeyCode::Right | KeyCode::Char('l')) && modifiers.is_empty() {
            if section == ClientSettingsSection::Theme && code == KeyCode::Right {
                self.move_theme_gallery_grid(1, 0);
                outcome.repaint = true;
                return true;
            }
            self.clear_theme_gallery_click();
            self.move_settings_section(1, outcome);
            return true;
        }
        if matches!(code, KeyCode::Left | KeyCode::Char('h'))
            && modifiers.difference(KeyModifiers::SHIFT).is_empty()
        {
            if section == ClientSettingsSection::Theme && code == KeyCode::Left {
                self.move_theme_gallery_grid(-1, 0);
                outcome.repaint = true;
                return true;
            }
            self.clear_theme_gallery_click();
            self.move_settings_section(-1, outcome);
            return true;
        }
        if matches!(code, KeyCode::Up | KeyCode::Char('k')) && modifiers.is_empty() {
            if section == ClientSettingsSection::Integrations {
                if let Some(ClientShellOverlay::Settings(settings)) = self.overlay.as_mut() {
                    settings.integration_scroll = settings.integration_scroll.saturating_sub(1);
                }
                outcome.repaint = true;
                return true;
            }
            if section == ClientSettingsSection::Theme && code == KeyCode::Up {
                let on_card = matches!(
                    self.overlay.as_ref(),
                    Some(ClientShellOverlay::Settings(s)) if s.selected >= THEME_NAME_START
                );
                if on_card {
                    self.move_theme_gallery_grid(0, -1);
                } else {
                    self.move_settings_selection(-1);
                }
            } else {
                self.move_settings_selection(-1);
            }
            outcome.repaint = true;
            return true;
        }
        if matches!(code, KeyCode::Down | KeyCode::Char('j')) && modifiers.is_empty() {
            if section == ClientSettingsSection::Integrations {
                if let Some(ClientShellOverlay::Settings(settings)) = self.overlay.as_mut() {
                    let max = settings.integrations.len().saturating_sub(1);
                    settings.integration_scroll = (settings.integration_scroll + 1).min(max);
                }
                outcome.repaint = true;
                return true;
            }
            if section == ClientSettingsSection::Theme && code == KeyCode::Down {
                let on_card = matches!(
                    self.overlay.as_ref(),
                    Some(ClientShellOverlay::Settings(s)) if s.selected >= THEME_NAME_START
                );
                if on_card {
                    self.move_theme_gallery_grid(0, 1);
                } else {
                    self.move_settings_selection(1);
                }
            } else {
                self.move_settings_selection(1);
            }
            outcome.repaint = true;
            return true;
        }
        if matches!(code, KeyCode::Enter) && modifiers.is_empty() {
            self.clear_theme_gallery_click();
            self.apply_settings_choice(outcome);
            return true;
        }
        if matches!(code, KeyCode::Char(' ')) && modifiers.is_empty() {
            let (section, selected) = match self.overlay.as_ref() {
                Some(ClientShellOverlay::Settings(s)) => (s.section, s.selected),
                _ => return true,
            };
            match section {
                ClientSettingsSection::Theme => {
                    if selected < THEME_NAME_START {
                        self.clear_theme_gallery_click();
                        self.activate_selected_theme_control();
                        outcome.repaint = true;
                    } else {
                        // Space on theme name selects/previews; keep cursor stable.
                        self.clear_theme_gallery_click();
                        outcome.repaint = true;
                    }
                }
                ClientSettingsSection::Sound
                | ClientSettingsSection::Toast
                | ClientSettingsSection::Indicators => {
                    self.clear_theme_gallery_click();
                    self.activate_settings_choice(selected, outcome);
                }
                ClientSettingsSection::Integrations => {
                    self.clear_theme_gallery_click();
                    self.apply_settings_choice(outcome);
                }
            }
            return true;
        }
        true
    }
}
