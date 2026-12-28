use super::*;

#[path = "settings_group.rs"]
mod group;
use group::GroupBox;

#[path = "settings_cards.rs"]
mod cards;

pub(super) fn choice_style(selected: bool, palette: &Palette) -> Style {
    if selected {
        Style::default()
            .fg(palette.accent_foreground())
            .bg(palette.accent)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(palette.text).bg(palette.panel_bg)
    }
}

pub(super) fn muted_style(palette: &Palette) -> Style {
    Style::default().fg(palette.overlay1).bg(palette.panel_bg)
}

pub(super) fn draw_choice_hover(
    buffer: &mut Buffer,
    rect: Rect,
    label: &str,
    selected: bool,
    current: bool,
    hovered: bool,
    palette: &Palette,
) {
    let style = if selected {
        choice_style(true, palette)
    } else if hovered {
        Style::default()
            .fg(palette.text)
            .bg(palette.active_row_bg)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(palette.text).bg(palette.panel_bg)
    };
    buffer.set_style(rect, style);
    let marker = if selected {
        "▸"
    } else if hovered {
        "›"
    } else {
        " "
    };
    let current = if current { " ✓" } else { "" };
    put_text(
        buffer,
        rect.x,
        rect.y,
        rect.width,
        &format!(" {marker} {label}{current}"),
        style,
    );
}

fn compact_width(area: Rect) -> bool {
    area.width < 90 || area.height < 24
}

fn popup_for_area(area: Rect) -> Option<Rect> {
    let wide = area.width >= 96 && area.height >= 28;
    let width = if wide {
        area.width
            .saturating_sub(8)
            .clamp(96, 124)
            .min(area.width.saturating_sub(4))
    } else {
        area.width
            .saturating_sub(4)
            .clamp(60, 86)
            .min(area.width.saturating_sub(2))
    };
    let height = if wide {
        area.height
            .saturating_sub(4)
            .clamp(28, 40)
            .min(area.height.saturating_sub(2))
    } else {
        area.height
            .saturating_sub(2)
            .clamp(18, 28)
            .min(area.height.saturating_sub(1))
    };
    // ensure minimum usable
    let width = width.max(56).min(area.width);
    let height = height.max(16).min(area.height);
    popup(area, width, height)
}

fn section_hint(section: ClientSettingsSection) -> &'static str {
    match section {
        ClientSettingsSection::Theme => "preview locally, apply to save",
        ClientSettingsSection::Indicators => "pick how agent state is shown",
        ClientSettingsSection::Sound => "background events only; audition anytime",
        ClientSettingsSection::Toast => "delivery style and Herdr duration",
        ClientSettingsSection::Integrations => "status from endpoint; install is explicit",
    }
}

pub(super) fn render_settings_overlay(
    buffer: &mut Buffer,
    settings: &ClientSettingsOverlay,
    integration_updates_available: bool,
    palette: &Palette,
) -> Option<OverlayRender> {
    let popup = popup_for_area(buffer.area)?;
    let inner = panel(buffer, popup, palette.accent, palette.panel_bg)?;
    if inner.width < 28 || inner.height < 6 {
        // Too small for full settings UI; still show a visible close hint so
        // the active modal is not invisible while capturing input.
        let msg = "Settings  Esc close";
        let y = inner.y;
        put_text(
            buffer,
            inner.x.saturating_add(1),
            y,
            inner.width.saturating_sub(2),
            msg,
            Style::default()
                .fg(palette.text)
                .bg(palette.panel_bg)
                .add_modifier(Modifier::BOLD),
        );
        return Some(OverlayRender {
            area: popup,
            primary: Rect::default(),
            cancel: Rect::new(
                inner.x.saturating_add(1),
                y,
                display_width(msg).min(inner.width.saturating_sub(2)),
                1,
            ),
            settings_popup: popup,
            settings_tabs: Vec::new(),
            settings_choices: Vec::new(),
            ..OverlayRender::default()
        });
    }
    if inner.width < 40 || inner.height < 12 {
        let msg = "Settings";
        let y = inner.y;
        put_text(
            buffer,
            inner.x.saturating_add(1),
            y,
            inner.width.saturating_sub(2),
            msg,
            Style::default().fg(palette.text).bg(palette.panel_bg),
        );
        if inner.height > 2 {
            put_text(
                buffer,
                inner.x.saturating_add(1),
                y + 1,
                inner.width.saturating_sub(2),
                "Resize to edit settings.",
                Style::default().fg(palette.overlay1).bg(palette.panel_bg),
            );
        }
        let close = Rect::new(
            inner.x.saturating_add(1),
            inner.bottom().saturating_sub(1),
            "Esc close".len() as u16,
            1,
        );
        if inner.height > 1 {
            put_text(
                buffer,
                close.x,
                close.y,
                close.width,
                "Esc close",
                Style::default()
                    .fg(palette.accent)
                    .bg(palette.panel_bg)
                    .add_modifier(Modifier::BOLD),
            );
        }
        return Some(OverlayRender {
            area: popup,
            primary: Rect::default(),
            cancel: close,
            settings_popup: popup,
            settings_tabs: Vec::new(),
            settings_choices: Vec::new(),
            ..OverlayRender::default()
        });
    }

    let compact = compact_width(inner);

    // Header
    put_text(
        buffer,
        inner.x.saturating_add(1),
        inner.y,
        inner.width.saturating_sub(2),
        "Settings",
        Style::default()
            .fg(palette.text)
            .bg(palette.panel_bg)
            .add_modifier(Modifier::BOLD),
    );
    let close_hit = if inner.width > 6 {
        let x = inner.right().saturating_sub(2);
        let rect = Rect::new(x, inner.y, 1, 1);
        let hovered = settings.hover_choice == Some(usize::MAX);
        let style = if hovered {
            Style::default()
                .fg(palette.red)
                .bg(palette.active_row_bg)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(palette.overlay1).bg(palette.panel_bg)
        };
        buffer.set_style(rect, style);
        put_text(buffer, rect.x, rect.y, 1, "×", style);
        Some(rect)
    } else {
        None
    };
    let (hint, hint_style) = if let Some(error) = settings.save_error.as_deref() {
        (
            error,
            Style::default()
                .fg(palette.red)
                .bg(palette.panel_bg)
                .add_modifier(Modifier::BOLD),
        )
    } else {
        (section_hint(settings.section), muted_style(palette))
    };
    put_text(
        buffer,
        inner.x.saturating_add(1),
        inner.y + 1,
        inner.width.saturating_sub(2),
        hint,
        hint_style,
    );

    let integration_badge = integration_updates_available
        || settings
            .integrations
            .iter()
            .any(|integration| integration.state == crate::api::schema::IntegrationState::Outdated);

    let mut tab_hits = Vec::new();
    let content: Rect;

    if compact {
        // Compact top nav
        let nav_y = inner.y + 2;
        let nav_left = inner.x.saturating_add(1);
        let nav_right = inner.right().saturating_sub(1);
        let mut items: Vec<(ClientSettingsSection, String, u16, bool)> = Vec::new();
        for section in ClientSettingsSection::ALL {
            let badge = *section == ClientSettingsSection::Integrations && integration_badge;
            let label = if badge {
                format!("●{} ", section.label())
            } else {
                format!("{} ", section.label())
            };
            let w = display_width(&label);
            items.push((*section, label, w, badge));
        }
        let active_idx = items
            .iter()
            .position(|(s, _, _, _)| *s == settings.section)
            .unwrap_or(0);
        let mut start = 0usize;
        loop {
            let mut x = nav_left;
            let mut active_end: Option<u16> = None;
            for (i, (_, _, w, _)) in items.iter().enumerate().skip(start) {
                let next = x.saturating_add(*w);
                if next > nav_right && i > start {
                    break;
                }
                if i == active_idx {
                    active_end = Some(next);
                }
                x = next.saturating_add(1);
            }
            if active_end.is_some() || start >= active_idx {
                break;
            }
            start += 1;
        }
        let mut x = nav_left;
        for (section, label, w, badge) in items.iter().skip(start) {
            if x.saturating_add(*w) > nav_right && x > nav_left {
                break;
            }
            let rect = Rect::new(x, nav_y, (*w).min(nav_right.saturating_sub(x)), 1);
            let active = *section == settings.section;
            let hovered = settings.hover_section == Some(*section) && !active;
            let style = if active {
                Style::default()
                    .fg(palette.accent_foreground())
                    .bg(palette.accent)
                    .add_modifier(Modifier::BOLD)
            } else if hovered {
                Style::default()
                    .fg(palette.text)
                    .bg(palette.active_row_bg)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(palette.overlay1).bg(palette.panel_bg)
            };
            buffer.set_style(rect, style);
            put_text(buffer, rect.x, rect.y, rect.width, label, style);
            if *badge && !active {
                put_text(
                    buffer,
                    rect.x,
                    rect.y,
                    1,
                    "●",
                    Style::default()
                        .fg(palette.accent)
                        .bg(style.bg.unwrap_or(palette.panel_bg))
                        .add_modifier(Modifier::BOLD),
                );
            }
            tab_hits.push((rect, *section));
            x = x.saturating_add(*w).saturating_add(1);
        }
        // separator
        for sx in inner.x..inner.right() {
            if let Some(cell) = buffer.cell_mut((sx, inner.y + 3)) {
                cell.set_symbol("─");
                cell.set_style(Style::default().fg(palette.surface0).bg(palette.panel_bg));
            }
        }
        content = Rect::new(
            inner.x.saturating_add(1),
            inner.y + 4,
            inner.width.saturating_sub(2),
            inner.height.saturating_sub(7),
        );
    } else {
        // Wide left nav
        let nav_w = 18u16.min(inner.width.saturating_sub(34));
        let nav_x = inner.x.saturating_add(1);
        let nav_y = inner.y + 3;
        let nav_h = inner.height.saturating_sub(6);
        // nav box
        for y in nav_y..nav_y.saturating_add(nav_h) {
            for x in nav_x..nav_x.saturating_add(nav_w) {
                if let Some(cell) = buffer.cell_mut((x, y)) {
                    cell.set_symbol(" ");
                    cell.set_style(Style::default().bg(palette.panel_bg).fg(palette.text));
                }
            }
            if let Some(cell) = buffer.cell_mut((nav_x + nav_w, y)) {
                cell.set_symbol("│");
                cell.set_style(Style::default().fg(palette.surface0).bg(palette.panel_bg));
            }
        }
        for (i, section) in ClientSettingsSection::ALL.iter().enumerate() {
            let y = nav_y + i as u16;
            if y >= nav_y + nav_h {
                break;
            }
            let rect = Rect::new(nav_x, y, nav_w, 1);
            let active = *section == settings.section;
            let hovered = settings.hover_section == Some(*section) && !active;
            let badge = *section == ClientSettingsSection::Integrations && integration_badge;
            let style = if active {
                Style::default()
                    .fg(palette.accent_foreground())
                    .bg(palette.accent)
                    .add_modifier(Modifier::BOLD)
            } else if hovered {
                Style::default().fg(palette.text).bg(palette.active_row_bg)
            } else {
                Style::default().fg(palette.overlay1).bg(palette.panel_bg)
            };
            buffer.set_style(rect, style);
            let marker = if active { "▸" } else { " " };
            let name = section.label();
            let mut label = format!(" {marker} {name}");
            // pad/truncate
            let pad = nav_w;
            let visible = display_width(&label);
            if visible < pad {
                label.push_str(&" ".repeat((pad - visible) as usize));
            }
            put_text(buffer, rect.x, rect.y, rect.width, &label, style);
            if badge {
                let dot_x = rect.x + 1;
                let dot_style = if active {
                    Style::default()
                        .fg(palette.accent_foreground())
                        .bg(palette.accent)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default()
                        .fg(palette.accent)
                        .bg(style.bg.unwrap_or(palette.panel_bg))
                        .add_modifier(Modifier::BOLD)
                };
                put_text(buffer, dot_x, rect.y, 1, "●", dot_style);
            }
            tab_hits.push((rect, *section));
        }
        content = Rect::new(
            nav_x + nav_w + 2,
            inner.y + 3,
            inner.width.saturating_sub(nav_w + 4),
            inner.height.saturating_sub(6),
        );
    }

    let mut choice_hits = Vec::new();
    match settings.section {
        ClientSettingsSection::Theme => {
            cards::draw(buffer, content, settings, palette, &mut choice_hits);
        }
        ClientSettingsSection::Indicators => {
            render_indicators(buffer, content, settings, palette, &mut choice_hits);
        }
        ClientSettingsSection::Sound => {
            render_sound(buffer, content, settings, palette, &mut choice_hits);
        }
        ClientSettingsSection::Toast => {
            render_toast(buffer, content, settings, palette, &mut choice_hits);
        }
        ClientSettingsSection::Integrations => {
            render_integrations(buffer, content, settings, palette, &mut choice_hits);
        }
    }

    if let Some(rect) = close_hit {
        push_hit(&mut choice_hits, rect, usize::MAX);
    }

    // Footer / buttons
    let installable = settings
        .integrations
        .iter()
        .any(super::settings::integration_needs_install);
    let is_integrations = settings.section == ClientSettingsSection::Integrations;
    let show_primary = !is_integrations || installable;
    let dirty = settings.dirty;
    let wide_footer = inner.width >= 84;
    let button_y = inner.bottom().saturating_sub(1);
    let close_label = if show_primary {
        " esc cancel "
    } else {
        " esc close "
    };

    let primary_label = if is_integrations {
        " ↵ install "
    } else {
        " ↵ apply "
    };
    let primary_style = if is_integrations || dirty {
        Style::default()
            .fg(palette.accent_foreground())
            .bg(palette.accent)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default()
            .fg(palette.overlay1)
            .bg(palette.surface0)
            .add_modifier(Modifier::BOLD)
    };
    let close_style = Style::default()
        .fg(palette.text)
        .bg(palette.surface0)
        .add_modifier(Modifier::BOLD);

    let (primary, close) = if wide_footer {
        let close_w = display_width(close_label)
            .max(12)
            .min(inner.width.saturating_sub(2));
        let close = Rect::new(inner.right().saturating_sub(close_w), button_y, close_w, 1);
        let primary = if show_primary {
            let primary_w = display_width(primary_label)
                .max(10)
                .min(close.x.saturating_sub(inner.x + 2));
            Rect::new(
                close.x.saturating_sub(primary_w + 2),
                button_y,
                primary_w,
                1,
            )
        } else {
            Rect::default()
        };
        if show_primary {
            button(buffer, primary, primary_label, primary_style);
        }
        button(buffer, close, close_label, close_style);
        (primary, close)
    } else {
        let close_w = display_width(close_label).max(12);
        let primary_w = display_width(primary_label).max(10);
        let labels: Vec<u16> = if show_primary {
            vec![primary_w, close_w]
        } else {
            vec![close_w]
        };
        let buttons = row(inner, &labels, 2, inner.height.saturating_sub(1));
        let (primary, close) = if show_primary {
            (buttons[0], buttons[1])
        } else {
            (Rect::default(), buttons[0])
        };
        if show_primary {
            button(buffer, primary, primary_label, primary_style);
        }
        button(buffer, close, close_label, close_style);
        (primary, close)
    };

    let hint = footer_hint(settings, wide_footer, show_primary);
    let hint_row = if wide_footer {
        inner.bottom().saturating_sub(1)
    } else {
        inner.bottom().saturating_sub(2)
    };
    let mut footer_x = inner.x.saturating_add(1);
    let left_button = if show_primary { primary.x } else { close.x };
    let mut footer_limit = if wide_footer {
        left_button.saturating_sub(1)
    } else {
        inner.right().saturating_sub(1)
    };

    if dirty && footer_limit > footer_x {
        let marker = "Unsaved changes";
        let marker_w = display_width(marker);
        if wide_footer {
            let start = footer_limit.saturating_sub(marker_w);
            if start > footer_x {
                put_text(
                    buffer,
                    start,
                    hint_row,
                    marker_w.min(footer_limit.saturating_sub(start)),
                    marker,
                    Style::default()
                        .fg(palette.yellow)
                        .bg(palette.panel_bg)
                        .add_modifier(Modifier::BOLD),
                );
                footer_limit = start.saturating_sub(2);
            } else {
                let mw = marker_w.min(footer_limit.saturating_sub(footer_x));
                put_text(
                    buffer,
                    footer_x,
                    hint_row,
                    mw,
                    marker,
                    Style::default()
                        .fg(palette.yellow)
                        .bg(palette.panel_bg)
                        .add_modifier(Modifier::BOLD),
                );
                footer_x = footer_x.saturating_add(mw).saturating_add(2);
            }
        } else {
            let right_bound = inner.right().saturating_sub(1);
            let start = right_bound.saturating_sub(marker_w);
            if start > footer_x {
                put_text(
                    buffer,
                    start,
                    hint_row,
                    marker_w.min(right_bound.saturating_sub(start)),
                    marker,
                    Style::default()
                        .fg(palette.yellow)
                        .bg(palette.panel_bg)
                        .add_modifier(Modifier::BOLD),
                );
                footer_limit = start.saturating_sub(2);
            } else {
                let mw = marker_w.min(right_bound.saturating_sub(footer_x));
                put_text(
                    buffer,
                    footer_x,
                    hint_row,
                    mw,
                    marker,
                    Style::default()
                        .fg(palette.yellow)
                        .bg(palette.panel_bg)
                        .add_modifier(Modifier::BOLD),
                );
                footer_x = footer_x.saturating_add(mw).saturating_add(2);
            }
        }
    }

    if footer_limit > footer_x {
        put_text(
            buffer,
            footer_x,
            hint_row,
            footer_limit.saturating_sub(footer_x),
            hint,
            muted_style(palette),
        );
    }

    Some(OverlayRender {
        area: popup,
        primary,
        cancel: close,
        settings_popup: popup,
        settings_tabs: tab_hits,
        settings_choices: choice_hits,
        ..OverlayRender::default()
    })
}

fn footer_hint(
    settings: &ClientSettingsOverlay,
    wide_footer: bool,
    show_primary: bool,
) -> &'static str {
    match settings.section {
        ClientSettingsSection::Theme if wide_footer => "↑↓←→ browse  Space select  Tab section",
        ClientSettingsSection::Theme => "↑↓←→ move  Space select  Tab section",
        ClientSettingsSection::Sound => "↑↓ move  Space select/play  Tab section",
        ClientSettingsSection::Integrations if show_primary => {
            "↑↓ scroll  Space/Enter install  Tab section"
        }
        ClientSettingsSection::Integrations => "↑↓ scroll  Tab section",
        ClientSettingsSection::Indicators | ClientSettingsSection::Toast => {
            "↑↓ move  Space select  Tab section"
        }
    }
}

fn push_hit(hits: &mut Vec<(Rect, usize)>, rect: Rect, idx: usize) {
    if rect.width > 0 && rect.height > 0 {
        hits.push((rect, idx));
    }
}

fn draw_section_title(
    buffer: &mut Buffer,
    area: Rect,
    title: &str,
    subtitle: &str,
    palette: &Palette,
) -> u16 {
    if area.width == 0 || area.height == 0 {
        return 0;
    }
    put_text(
        buffer,
        area.x,
        area.y,
        area.width,
        title,
        Style::default()
            .fg(palette.text)
            .bg(palette.panel_bg)
            .add_modifier(Modifier::BOLD),
    );
    if area.height > 1 && !subtitle.is_empty() {
        put_text(
            buffer,
            area.x,
            area.y + 1,
            area.width,
            subtitle,
            muted_style(palette),
        );
        2
    } else {
        1
    }
}

struct RowMark {
    index: usize,
    selected: bool,
    current: bool,
    hovered: bool,
}

fn draw_option_row(
    buffer: &mut Buffer,
    rect: Rect,
    label: &str,
    mark: RowMark,
    palette: &Palette,
    hits: &mut Vec<(Rect, usize)>,
) {
    if rect.width == 0 || rect.height == 0 {
        return;
    }
    draw_choice_hover(
        buffer,
        rect,
        label,
        mark.selected,
        mark.current,
        mark.hovered,
        palette,
    );
    push_hit(hits, rect, mark.index);
}

fn draw_action_row(
    buffer: &mut Buffer,
    rect: Rect,
    label: &str,
    mark: RowMark,
    palette: &Palette,
    hits: &mut Vec<(Rect, usize)>,
) {
    if rect.width == 0 || rect.height == 0 {
        return;
    }
    let style = if mark.selected {
        choice_style(true, palette)
    } else if mark.hovered {
        Style::default()
            .fg(palette.accent)
            .bg(palette.active_row_bg)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(palette.accent).bg(palette.panel_bg)
    };
    buffer.set_style(rect, style);
    let marker = if mark.selected {
        "▸"
    } else if mark.hovered {
        "›"
    } else {
        " "
    };
    put_text(
        buffer,
        rect.x,
        rect.y,
        rect.width,
        &format!(" {marker} {label}"),
        style,
    );
    push_hit(hits, rect, mark.index);
}

#[path = "settings_pages.rs"]
mod pages;
use pages::{render_indicators, render_sound, render_toast};

fn integration_state_label(
    state: crate::api::schema::IntegrationState,
    palette: &Palette,
) -> (&'static str, ratatui::style::Color) {
    match state {
        crate::api::schema::IntegrationState::Current => ("current", palette.green),
        crate::api::schema::IntegrationState::Outdated => ("update available", palette.yellow),
        crate::api::schema::IntegrationState::NotInstalled => ("not installed", palette.overlay0),
    }
}

fn render_integrations(
    buffer: &mut Buffer,
    area: Rect,
    settings: &ClientSettingsOverlay,
    palette: &Palette,
    hits: &mut Vec<(Rect, usize)>,
) {
    let wide = area.width >= 56 && area.height >= 10;
    if wide {
        render_integrations_grouped(buffer, area, settings, palette, hits);
    } else {
        render_integrations_compact(buffer, area, settings, palette, hits);
    }
}

fn render_integrations_grouped(
    buffer: &mut Buffer,
    area: Rect,
    settings: &ClientSettingsOverlay,
    palette: &Palette,
    hits: &mut Vec<(Rect, usize)>,
) {
    let msg_count = settings.integration_messages.len();
    let show_activity = msg_count > 0 && area.height >= 8;
    if (msg_count > 0 && !show_activity) || area.height < 3 {
        render_integrations_compact(buffer, area, settings, palette, hits);
        return;
    }

    let y = area.y;
    let remaining = area.bottom().saturating_sub(y);

    let activity_h = if show_activity {
        let want = (msg_count.min(4) as u16).saturating_add(2);
        want.clamp(3, remaining.saturating_sub(4))
    } else {
        0
    };
    let list_h = remaining.saturating_sub(activity_h);
    let list_area = Rect::new(area.x, y, area.width, list_h);
    let list_inner = GroupBox::draw(buffer, list_area, "Integrations", palette);

    if list_inner.height > 0 && list_inner.width > 0 {
        let mut inner_y = list_inner.y;
        if settings.loading_integrations {
            put_text(
                buffer,
                list_inner.x,
                inner_y,
                list_inner.width,
                "Loading integration status...",
                muted_style(palette),
            );
            inner_y = inner_y.saturating_add(1);
        }
        if settings.installing_integrations && inner_y < list_inner.bottom() {
            put_text(
                buffer,
                list_inner.x,
                inner_y,
                list_inner.width,
                "Installing integration...",
                Style::default().fg(palette.yellow).bg(palette.panel_bg),
            );
            inner_y = inner_y.saturating_add(1);
        }

        if settings.integrations.is_empty() && !settings.loading_integrations {
            if inner_y < list_inner.bottom() {
                put_text(
                    buffer,
                    list_inner.x,
                    inner_y,
                    list_inner.width,
                    "No integration status available.",
                    muted_style(palette),
                );
            }
        } else if !settings.integrations.is_empty() && inner_y < list_inner.bottom() {
            let list_rect = Rect::new(
                list_inner.x,
                inner_y,
                list_inner.width,
                list_inner.bottom().saturating_sub(inner_y),
            );
            draw_integration_list(buffer, list_rect, settings, palette, hits);
        }
    }

    if show_activity {
        let msg_area = Rect::new(area.x, y.saturating_add(list_h), area.width, activity_h);
        let msg_inner = GroupBox::draw(buffer, msg_area, "Activity", palette);
        if msg_inner.height > 0 && msg_inner.width > 0 {
            let max_msg = msg_inner.height as usize;
            let start = msg_count.saturating_sub(max_msg);
            for (i, line) in settings.integration_messages.iter().skip(start).enumerate() {
                let yy = msg_inner.y.saturating_add(i as u16);
                if yy >= msg_inner.bottom() {
                    break;
                }
                put_text(
                    buffer,
                    msg_inner.x,
                    yy,
                    msg_inner.width,
                    line,
                    muted_style(palette),
                );
            }
        }
    }
}

fn render_integrations_compact(
    buffer: &mut Buffer,
    area: Rect,
    settings: &ClientSettingsOverlay,
    palette: &Palette,
    hits: &mut Vec<(Rect, usize)>,
) {
    let mut y = area.y
        + draw_section_title(
            buffer,
            area,
            "Integrations",
            "Endpoint status. Install runs independently.",
            palette,
        );
    y = y.saturating_add(1);

    if settings.loading_integrations && settings.integrations.is_empty() {
        put_text(
            buffer,
            area.x,
            y,
            area.width,
            "Loading integration status...",
            muted_style(palette),
        );
        return;
    }
    if settings.loading_integrations {
        put_text(
            buffer,
            area.x,
            y,
            area.width,
            "Loading integration status...",
            muted_style(palette),
        );
        y += 1;
    }
    if settings.installing_integrations {
        put_text(
            buffer,
            area.x,
            y.min(area.bottom().saturating_sub(1)),
            area.width,
            "Installing integration...",
            Style::default().fg(palette.yellow).bg(palette.panel_bg),
        );
        y += 1;
    }

    if settings.integrations.is_empty()
        && !settings.loading_integrations
        && !settings.installing_integrations
    {
        put_text(
            buffer,
            area.x,
            y.min(area.bottom().saturating_sub(1)),
            area.width,
            "No integration status available.",
            muted_style(palette),
        );
        y += 1;
    }

    let msg_count = settings.integration_messages.len();
    let msg_reserve = if msg_count == 0 {
        0
    } else {
        (msg_count.min(4) as u16).saturating_add(2)
    };
    let list_h = area.bottom().saturating_sub(y).saturating_sub(msg_reserve);
    let list_area = Rect::new(area.x, y, area.width, list_h);
    draw_integration_list(buffer, list_area, settings, palette, hits);

    if msg_count > 0 && y + 1 < area.bottom() {
        y = area
            .bottom()
            .saturating_sub(msg_reserve)
            .max(y.saturating_add(settings.integrations.len().min(list_h as usize) as u16));
        if y + 1 < area.bottom() {
            put_text(
                buffer,
                area.x,
                y,
                area.width,
                "Recent",
                Style::default()
                    .fg(palette.overlay1)
                    .bg(palette.panel_bg)
                    .add_modifier(Modifier::BOLD),
            );
            y += 1;
            let max_msg = area.bottom().saturating_sub(y) as usize;
            let start = msg_count.saturating_sub(max_msg);
            for line in settings.integration_messages.iter().skip(start) {
                if y >= area.bottom() {
                    break;
                }
                put_text(buffer, area.x, y, area.width, line, muted_style(palette));
                y += 1;
            }
        }
    }
}

fn draw_integration_list(
    buffer: &mut Buffer,
    area: Rect,
    settings: &ClientSettingsOverlay,
    palette: &Palette,
    hits: &mut Vec<(Rect, usize)>,
) {
    if area.height == 0 || area.width == 0 {
        return;
    }
    let max_visible = area.height as usize;
    let scroll = settings.integration_scroll.min(
        settings
            .integrations
            .len()
            .saturating_sub(max_visible.max(1)),
    );
    let hovered = settings.hover_choice;
    let wide_list = area.width >= 40;
    let label_col = if wide_list {
        settings
            .integrations
            .iter()
            .map(|info| display_width(info.label.as_str()))
            .max()
            .unwrap_or(0)
    } else {
        0
    };

    let mut y = area.y;
    if scroll > 0 {
        let indicator = format!("↑ {scroll}");
        let w = display_width(&indicator).min(area.width);
        let x = area.right().saturating_sub(w);
        put_text(buffer, x, y, w, &indicator, muted_style(palette));
    }

    for (row_idx, info) in settings
        .integrations
        .iter()
        .enumerate()
        .skip(scroll)
        .take(max_visible.max(1))
    {
        if y >= area.bottom() {
            break;
        }
        let rect = Rect::new(area.x, y, area.width, 1);
        let selected = settings.selected == row_idx;
        let hovered_row = hovered == Some(row_idx);
        let base = if selected {
            choice_style(true, palette)
        } else if hovered_row {
            Style::default().fg(palette.text).bg(palette.active_row_bg)
        } else {
            Style::default().fg(palette.text).bg(palette.panel_bg)
        };
        buffer.set_style(rect, base);
        let marker = if selected {
            "▸"
        } else if hovered_row {
            "›"
        } else {
            " "
        };
        let (status, scolor) = integration_state_label(info.state, palette);
        let avail = if info.available { "" } else { " (not found)" };
        let label_w = display_width(info.label.as_str());
        let gap = if wide_list {
            label_col.saturating_sub(label_w) + 2
        } else {
            2
        };
        let prefix = format!(" {marker} {}{}", info.label, " ".repeat(gap as usize));
        let prefix_w = display_width(&prefix);
        put_text(buffer, rect.x, rect.y, rect.width, &prefix, base);
        let status_x = rect.x.saturating_add(prefix_w);
        if status_x < rect.right() {
            let sstyle = Style::default()
                .fg(scolor)
                .bg(base.bg.unwrap_or(palette.panel_bg))
                .add_modifier(Modifier::BOLD);
            put_text(
                buffer,
                status_x,
                rect.y,
                rect.right().saturating_sub(status_x),
                status,
                sstyle,
            );
        }
        let avail_x = status_x.saturating_add(display_width(status));
        if !avail.is_empty() && avail_x < rect.right() {
            put_text(
                buffer,
                avail_x,
                rect.y,
                rect.right().saturating_sub(avail_x),
                avail,
                base,
            );
        }
        push_hit(hits, rect, row_idx);
        y += 1;
    }

    let remaining = settings
        .integrations
        .len()
        .saturating_sub(scroll + max_visible.max(1));
    if remaining > 0 && y < area.bottom() {
        put_text(
            buffer,
            area.x,
            y,
            area.width,
            &format!("  … {remaining} more (scroll)"),
            muted_style(palette),
        );
    }
}
