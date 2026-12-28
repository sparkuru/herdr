pub(super) use super::super::super::settings::{
    ORDERED_THEMES, THEME_MODE_AUTO, THEME_MODE_FIXED, THEME_NAME_START, THEME_SLOT_DARK,
    THEME_SLOT_LIGHT, THEME_TRANSPARENT_TOGGLE,
};
pub(super) use super::super::super::state::{ClientSettingsOverlay, ThemeSlot};
pub(super) use super::super::super::*;
use crate::client::shell::theme_gallery;
use ratatui::style::Color;

#[path = "theme_mini.rs"]
mod mini;

pub(super) fn draw(
    buffer: &mut Buffer,
    area: Rect,
    settings: &ClientSettingsOverlay,
    palette: &Palette,
    hits: &mut Vec<(Rect, usize)>,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }

    let base_mode = base_mode(settings);
    let transparent = effective_transparent(settings);
    let active_slot = active_slot_for_mode(settings, base_mode);
    let cursor = theme_cursor(settings);

    let gallery = theme_gallery::layout(
        area.width,
        area.height,
        matches!(base_mode, crate::config::ThemeMode::Auto),
        cursor,
        settings.gallery_scroll,
    );

    let controls_h = controls_height(
        gallery.cards.as_slice(),
        gallery.groups.as_slice(),
        area.height,
    );
    let controls_w = gallery.controls_width.min(area.width);
    let ctx = ControlCtx {
        settings,
        palette,
        base_mode,
        transparent,
        active_slot,
    };
    draw_controls(buffer, area, controls_h, controls_w, hits, &ctx);

    // Draw cards first, then group borders on top (borders must not cover color bars).
    let cards_ctx = CardsCtx {
        settings,
        palette,
        cursor,
        active_slot,
    };
    draw_cards(buffer, area, hits, &gallery.cards, &cards_ctx);
    draw_group_boxes(buffer, area, &gallery.groups, palette);
    theme_gallery::draw_scrollbar(buffer, area, &gallery, palette);

    let preview = offset(area, gallery.preview);
    let candidate = candidate_name(settings, cursor, active_slot);
    mini::draw(buffer, preview, settings, palette, candidate);
}

fn controls_height(
    cards: &[(Rect, usize)],
    groups: &[theme_gallery::GroupBoxInfo],
    height: u16,
) -> u16 {
    let first = cards
        .iter()
        .map(|(r, _)| r.y)
        .chain(groups.iter().map(|g| g.rect.y))
        .min()
        .unwrap_or(height);
    first.min(height)
}

struct ControlCtx<'a> {
    settings: &'a ClientSettingsOverlay,
    palette: &'a Palette,
    base_mode: crate::config::ThemeMode,
    transparent: bool,
    active_slot: ThemeSlot,
}

const LABEL_COL_W: u16 = 13;
const OPTION_LEFT_W: u16 = 7;
const OPTION_RIGHT_W: u16 = 13;

fn draw_controls(
    buffer: &mut Buffer,
    area: Rect,
    controls_h: u16,
    controls_w: u16,
    hits: &mut Vec<(Rect, usize)>,
    ctx: &ControlCtx<'_>,
) {
    if controls_h == 0 || controls_w == 0 {
        return;
    }
    let auto = matches!(ctx.base_mode, crate::config::ThemeMode::Auto);

    // Row 0: Appearance (Auto / Fixed)
    if controls_h >= 1 {
        let row = Rect::new(area.x, area.y, controls_w, 1);
        draw_labeled_pair(
            buffer,
            row,
            "Appearance",
            ("Auto", THEME_MODE_AUTO, auto),
            ("Fixed", THEME_MODE_FIXED, !auto),
            ctx,
            hits,
        );
    }

    // Row 1: Background (Solid / Transparent) - only unselected half is hit (index 2)
    if controls_h >= 2 {
        let row = Rect::new(area.x, area.y.saturating_add(1), controls_w, 1);
        draw_background_row(buffer, row, ctx, hits);
    }

    // Row 2: Editing (Dark / Light) only in auto mode
    if auto && controls_h >= 3 {
        let row = Rect::new(area.x, area.y.saturating_add(2), controls_w, 1);
        draw_labeled_pair(
            buffer,
            row,
            "Editing",
            (
                "Dark",
                THEME_SLOT_DARK,
                matches!(ctx.active_slot, ThemeSlot::Dark),
            ),
            (
                "Light",
                THEME_SLOT_LIGHT,
                matches!(ctx.active_slot, ThemeSlot::Light),
            ),
            ctx,
            hits,
        );
    }
}

fn draw_row_label(
    buffer: &mut Buffer,
    row: Rect,
    label: &str,
    focused: bool,
    palette: &Palette,
) -> u16 {
    let marker = if focused { "▸" } else { " " };
    let text = format!("{marker}{label}: ");
    let text_w = display_width(&text);
    let pad = LABEL_COL_W.saturating_sub(text_w);
    let padded = if pad == 0 {
        text
    } else {
        format!("{text}{}", " ".repeat(pad as usize))
    };
    let w = display_width(&padded).min(row.width);
    let style = Style::default()
        .fg(if focused {
            palette.text
        } else {
            palette.overlay1
        })
        .bg(palette.panel_bg)
        .add_modifier(Modifier::BOLD);
    put_text(buffer, row.x, row.y, w, &padded, style);
    w
}

fn draw_choice_cell(
    buffer: &mut Buffer,
    x: u16,
    row: Rect,
    name: &str,
    min_w: u16,
    style: Style,
) -> Option<Rect> {
    let text = choice_text(name);
    let natural_w = display_width(&text);
    let w = natural_w.max(min_w).min(row.right().saturating_sub(x));
    if w == 0 {
        return None;
    }
    let rect = Rect::new(x, row.y, w, 1);
    buffer.set_style(rect, style);
    put_text(buffer, rect.x, rect.y, rect.width, &text, style);
    Some(rect)
}

fn draw_labeled_pair(
    buffer: &mut Buffer,
    row: Rect,
    label: &str,
    left: (&str, usize, bool),
    right: (&str, usize, bool),
    ctx: &ControlCtx<'_>,
    hits: &mut Vec<(Rect, usize)>,
) {
    if row.width == 0 || row.height == 0 {
        return;
    }
    let palette = ctx.palette;
    buffer.set_style(row, Style::default().bg(palette.panel_bg).fg(palette.text));

    let row_focused = ctx.settings.selected == left.1 || ctx.settings.selected == right.1;
    let label_w = draw_row_label(buffer, row, label, row_focused, palette);

    let mut x = row.x.saturating_add(label_w);
    for (slot, (name, idx, current)) in [left, right].into_iter().enumerate() {
        let is_focused = ctx.settings.selected == idx;
        let is_hover = ctx.settings.hover_choice == Some(idx) && !is_focused;
        let min_w = if slot == 0 {
            OPTION_LEFT_W
        } else {
            OPTION_RIGHT_W
        };
        let style = choice_style(is_focused, is_hover, current, palette);
        let Some(rect) = draw_choice_cell(buffer, x, row, name, min_w, style) else {
            break;
        };
        hits.push((rect, idx));
        x = x.saturating_add(rect.width).saturating_add(1);
        if x >= row.right() {
            break;
        }
    }
}

fn draw_background_row(
    buffer: &mut Buffer,
    row: Rect,
    ctx: &ControlCtx<'_>,
    hits: &mut Vec<(Rect, usize)>,
) {
    if row.width == 0 || row.height == 0 {
        return;
    }
    let palette = ctx.palette;
    let transparent = ctx.transparent;
    buffer.set_style(row, Style::default().bg(palette.panel_bg).fg(palette.text));

    let row_focused = ctx.settings.selected == THEME_TRANSPARENT_TOGGLE;
    let label_w = draw_row_label(buffer, row, "Background", row_focused, palette);

    let mut x = row.x.saturating_add(label_w);
    // Current item is correct; only the unselected half is clickable.
    for (slot, (name, is_current, is_unselected_half)) in [
        ("Solid", !transparent, transparent),
        ("Transparent", transparent, !transparent),
    ]
    .into_iter()
    .enumerate()
    {
        let is_hover =
            ctx.settings.hover_choice == Some(THEME_TRANSPARENT_TOGGLE) && is_unselected_half;
        let min_w = if slot == 0 {
            OPTION_LEFT_W
        } else {
            OPTION_RIGHT_W
        };
        // Focus is shown on the row label; do not bold the next option.
        let style = choice_style(false, is_hover, is_current, palette);
        let Some(rect) = draw_choice_cell(buffer, x, row, name, min_w, style) else {
            break;
        };
        if is_unselected_half {
            hits.push((rect, THEME_TRANSPARENT_TOGGLE));
        }
        x = x.saturating_add(rect.width).saturating_add(1);
        if x >= row.right() {
            break;
        }
    }
}

fn choice_text(name: &str) -> String {
    format!(" {name} ")
}

fn choice_style(focused: bool, hovered: bool, current: bool, palette: &Palette) -> Style {
    // Current: emphasized background. Hover: weak background. Focus marker is on the row label.
    if current {
        return Style::default()
            .bg(palette.accent)
            .fg(palette.accent_foreground())
            .add_modifier(Modifier::BOLD);
    }
    if hovered {
        return Style::default().fg(palette.text).bg(palette.active_row_bg);
    }
    if focused {
        return Style::default()
            .fg(palette.text)
            .bg(palette.panel_bg)
            .add_modifier(Modifier::BOLD);
    }
    Style::default().fg(palette.overlay1).bg(palette.panel_bg)
}

fn draw_group_boxes(
    buffer: &mut Buffer,
    area: Rect,
    groups: &[theme_gallery::GroupBoxInfo],
    palette: &Palette,
) {
    for group in groups {
        let rect = offset(area, group.rect);
        if rect.width == 0 || rect.height == 0 {
            continue;
        }
        super::GroupBox::clipped(buffer, rect, &group.title, palette, group.top, group.bottom);
    }
}

struct CardsCtx<'a> {
    settings: &'a ClientSettingsOverlay,
    palette: &'a Palette,
    cursor: usize,
    active_slot: ThemeSlot,
}

fn draw_cards(
    buffer: &mut Buffer,
    area: Rect,
    hits: &mut Vec<(Rect, usize)>,
    cards: &[(Rect, usize)],
    ctx: &CardsCtx<'_>,
) {
    let selected = ctx.settings.selected;
    let hover = ctx.settings.hover_choice;
    let candidate = slot_name(ctx.settings, ctx.active_slot);
    let saved = original_for_slot(ctx.settings, ctx.active_slot);
    let cursor = ctx.cursor;
    let palette = ctx.palette;

    for (rect, index) in cards {
        let rect = offset(area, *rect);
        let Some(name) = ORDERED_THEMES.get(*index).copied() else {
            continue;
        };
        if rect.width == 0 || rect.height == 0 {
            continue;
        }
        let is_cursor = *index == cursor;
        let is_selected = selected == THEME_NAME_START + *index;
        let is_hover = hover == Some(THEME_NAME_START + *index) && !is_selected;
        let is_candidate = theme_eq(name, candidate);
        let is_saved = theme_eq(name, saved);
        let changed = !theme_eq(candidate, saved);
        let status = if is_candidate && changed {
            "Preview"
        } else if is_saved {
            "Saved"
        } else {
            ""
        };

        let sample = Palette::from_name(name);
        let reset_bg = sample
            .as_ref()
            .is_some_and(|s| matches!(s.panel_bg, Color::Reset));
        let (card_bg, card_fg) = sample
            .as_ref()
            .map(|s| {
                let bg = if reset_bg {
                    palette.panel_bg
                } else {
                    s.panel_bg
                };
                // Reset background falls back to panel_bg; foreground must also fall back
                // to palette.text so all text stays readable. Keep color bars (swatches).
                let fg = if reset_bg { palette.text } else { s.text };
                (bg, fg)
            })
            .unwrap_or((palette.panel_bg, palette.text));

        // Cards always use the sample theme's own colors. Hover/cursor/selected are
        // indicated by marker/edge/bold only (no palette accent/selection bg fill).
        let multi = rect.height >= 2;
        let (bg, fg) = if multi {
            (card_bg, card_fg)
        } else {
            (palette.panel_bg, palette.overlay1)
        };
        let status_fg = if is_candidate {
            if reset_bg {
                palette.accent
            } else {
                sample.as_ref().map(|s| s.accent).unwrap_or(palette.accent)
            }
        } else if reset_bg {
            palette.green
        } else {
            sample.as_ref().map(|s| s.green).unwrap_or(palette.green)
        };
        let marker_fg = if is_selected || is_cursor {
            if reset_bg {
                palette.accent
            } else {
                sample.as_ref().map(|s| s.accent).unwrap_or(palette.accent)
            }
        } else if reset_bg {
            palette.overlay1
        } else {
            sample
                .as_ref()
                .map(|s| s.overlay1)
                .unwrap_or(palette.overlay1)
        };

        // 4-row wide layout: [name] [mini terminal + right-aligned status] [swatches] [spacer].
        // Spacer row returns to panel background and is not hittable.
        let has_spacer = rect.height >= 4;
        let content_h = if has_spacer {
            rect.height.saturating_sub(1)
        } else {
            rect.height
        };
        let content_rect = Rect::new(rect.x, rect.y, rect.width, content_h);
        buffer.set_style(content_rect, Style::default().bg(bg).fg(fg));
        if has_spacer {
            let spacer = Rect::new(rect.x, rect.y.saturating_add(content_h), rect.width, 1);
            buffer.set_style(
                spacer,
                Style::default().bg(palette.panel_bg).fg(palette.panel_bg),
            );
            for x in spacer.x..spacer.right() {
                if let Some(cell) = buffer.cell_mut((x, spacer.y)) {
                    cell.set_symbol(" ");
                    cell.set_style(Style::default().bg(palette.panel_bg).fg(palette.panel_bg));
                }
            }
        }

        let marker = if is_selected {
            "▸"
        } else if is_cursor || is_hover {
            "›"
        } else {
            " "
        };
        let label = theme_gallery::label(name);
        let mut line = format!(" {marker} {label}");
        // Compact (1 row): keep name + short marker, avoid truncating a status word.
        if rect.height == 1 && !status.is_empty() {
            let short = if status == "Preview" { " ●" } else { " ✓" };
            let full_w = display_width(&line).saturating_add(display_width(short));
            if full_w <= rect.width {
                line.push_str(short);
            }
        }
        put_text(
            buffer,
            rect.x,
            rect.y,
            rect.width,
            &line,
            Style::default()
                .fg(fg)
                .bg(bg)
                .add_modifier(if is_selected || is_cursor {
                    Modifier::BOLD
                } else {
                    Modifier::empty()
                }),
        );
        // Draw marker with sample accent when active for a subtle cue.
        if marker != " " {
            let marker_x = rect.x.saturating_add(1);
            if marker_x < rect.right() {
                put_text(
                    buffer,
                    marker_x,
                    rect.y,
                    1,
                    marker,
                    Style::default().fg(marker_fg).bg(bg).add_modifier(
                        if is_selected || is_cursor {
                            Modifier::BOLD
                        } else {
                            Modifier::empty()
                        },
                    ),
                );
            }
        }

        // Row 1: wide (>=3 content rows) shows mini terminal example + right-aligned status.
        // Compact 2-row cards show swatches on row 1 (name keeps short marker only).
        if content_h >= 3 {
            let row_y = rect.y.saturating_add(1);
            let row_rect = Rect::new(rect.x, row_y, rect.width, 1);
            buffer.set_style(row_rect, Style::default().bg(bg).fg(fg));
            if let Some(s) = sample.as_ref() {
                let left_x = rect.x.saturating_add(2);
                let status_w = if status.is_empty() {
                    0u16
                } else {
                    display_width(status)
                };
                let status_x = rect.right().saturating_sub(status_w.saturating_add(1));
                let max_left = if status_w > 0 && status_x > left_x {
                    status_x.saturating_sub(left_x).saturating_sub(1)
                } else {
                    rect.right().saturating_sub(left_x)
                };

                let prompt = "$ ";
                let cmd = "git status";
                let prompt_w = display_width(prompt);
                let prompt_fg = if reset_bg { palette.green } else { s.green };
                let cmd_fg = if reset_bg { palette.text } else { s.text };
                put_text(
                    buffer,
                    left_x,
                    row_y,
                    max_left.min(prompt_w),
                    prompt,
                    Style::default().fg(prompt_fg).bg(bg),
                );
                let cmd_x = left_x.saturating_add(prompt_w);
                if cmd_x < left_x.saturating_add(max_left) {
                    put_text(
                        buffer,
                        cmd_x,
                        row_y,
                        left_x.saturating_add(max_left).saturating_sub(cmd_x),
                        cmd,
                        Style::default().fg(cmd_fg).bg(bg),
                    );
                }

                if !status.is_empty() && status_x > left_x && status_x < rect.right() {
                    put_text(
                        buffer,
                        status_x,
                        row_y,
                        rect.right().saturating_sub(status_x),
                        status,
                        Style::default()
                            .fg(status_fg)
                            .bg(bg)
                            .add_modifier(if is_candidate {
                                Modifier::BOLD
                            } else {
                                Modifier::empty()
                            }),
                    );
                }
            } else if !status.is_empty() {
                // Fallback (unknown theme): show status only, right-aligned.
                let status_w = display_width(status);
                let status_x = rect.right().saturating_sub(status_w.saturating_add(1));
                if status_x > rect.x {
                    put_text(
                        buffer,
                        status_x,
                        row_y,
                        rect.right().saturating_sub(status_x),
                        status,
                        Style::default().fg(status_fg).bg(bg),
                    );
                }
            }

            // Row 2: color swatches.
            let y = rect.y.saturating_add(2);
            let swatch_rect = Rect::new(rect.x, y, rect.width, 1);
            buffer.set_style(swatch_rect, Style::default().bg(bg).fg(fg));
            if let Some(s) = sample.as_ref() {
                let colors = [s.accent, s.text, s.green, s.yellow, s.red, s.blue];
                let mut x = rect.x.saturating_add(2);
                for color in colors {
                    if x.saturating_add(2) > rect.right() {
                        break;
                    }
                    for i in 0..2 {
                        if let Some(cell) = buffer.cell_mut((x + i, y)) {
                            cell.set_symbol("█");
                            cell.set_style(Style::default().fg(color).bg(bg));
                        }
                    }
                    x = x.saturating_add(3);
                }
                while x < rect.right() {
                    if let Some(cell) = buffer.cell_mut((x, y)) {
                        cell.set_symbol(" ");
                        cell.set_style(Style::default().fg(fg).bg(bg));
                    }
                    x = x.saturating_add(1);
                }
            }
        } else if rect.height == 2 {
            // 2-row compact grid: keep swatches on row 1, no long status word.
            if let Some(s) = sample.as_ref() {
                let y = rect.y.saturating_add(1);
                let row_rect = Rect::new(rect.x, y, rect.width, 1);
                buffer.set_style(row_rect, Style::default().bg(bg).fg(fg));
                let colors = [s.accent, s.text, s.green, s.yellow, s.red, s.blue];
                let mut x = rect.x.saturating_add(2);
                for color in colors {
                    if x.saturating_add(2) > rect.right() {
                        break;
                    }
                    for i in 0..2 {
                        if let Some(cell) = buffer.cell_mut((x + i, y)) {
                            cell.set_symbol("█");
                            cell.set_style(Style::default().fg(color).bg(bg));
                        }
                    }
                    x = x.saturating_add(3);
                }
                while x < rect.right() {
                    if let Some(cell) = buffer.cell_mut((x, y)) {
                        cell.set_symbol(" ");
                        cell.set_style(Style::default().fg(fg).bg(bg));
                    }
                    x = x.saturating_add(1);
                }
            }
        }

        // Edge marker for cursor/hover/selected only.
        if rect.width > 2 && (is_cursor || is_selected || is_hover) {
            let edge_x = rect.right().saturating_sub(1);
            let edge_fg = if let Some(s) = sample.as_ref() {
                if is_selected || is_cursor {
                    s.accent
                } else {
                    s.overlay1
                }
            } else {
                palette.overlay0
            };
            for row in 0..content_h {
                if let Some(cell) = buffer.cell_mut((edge_x, rect.y.saturating_add(row))) {
                    cell.set_symbol("│");
                    cell.set_style(Style::default().fg(edge_fg).bg(bg));
                }
            }
        }

        // Spacer row is not hittable.
        hits.push((content_rect, THEME_NAME_START + *index));
    }
}

fn offset(area: Rect, rect: Rect) -> Rect {
    Rect::new(
        area.x.saturating_add(rect.x),
        area.y.saturating_add(rect.y),
        rect.width.min(area.width.saturating_sub(rect.x)),
        rect.height.min(area.height.saturating_sub(rect.y)),
    )
}

fn candidate_name(settings: &ClientSettingsOverlay, cursor: usize, active_slot: ThemeSlot) -> &str {
    if let Some(hover) = settings.hover_choice {
        if hover >= THEME_NAME_START {
            let idx = hover - THEME_NAME_START;
            if let Some(name) = ORDERED_THEMES.get(idx).copied() {
                return name;
            }
        }
    }
    if let Some(name) = ORDERED_THEMES.get(cursor).copied() {
        return name;
    }
    slot_name(settings, active_slot)
}

fn theme_cursor(settings: &ClientSettingsOverlay) -> usize {
    let cursor = settings.theme_cursor;
    if cursor < ORDERED_THEMES.len() {
        cursor
    } else {
        ORDERED_THEMES.len().saturating_sub(1)
    }
}

fn base_mode(settings: &ClientSettingsOverlay) -> crate::config::ThemeMode {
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

fn effective_transparent(settings: &ClientSettingsOverlay) -> bool {
    settings
        .transparent_preview
        .unwrap_or(settings.original_transparent)
}

fn slot_name(settings: &ClientSettingsOverlay, slot: ThemeSlot) -> &str {
    match slot {
        ThemeSlot::Dark => settings
            .dark_preview
            .as_deref()
            .unwrap_or(&settings.original_dark_name),
        ThemeSlot::Light => settings
            .light_preview
            .as_deref()
            .unwrap_or(&settings.original_light_name),
        ThemeSlot::Manual => settings
            .theme_preview
            .as_deref()
            .unwrap_or(&settings.original_theme_name),
    }
}

fn original_for_slot(settings: &ClientSettingsOverlay, slot: ThemeSlot) -> &str {
    match slot {
        ThemeSlot::Dark => &settings.original_dark_name,
        ThemeSlot::Light => &settings.original_light_name,
        ThemeSlot::Manual => &settings.original_theme_name,
    }
}

fn active_slot_for_mode(
    settings: &ClientSettingsOverlay,
    base_mode: crate::config::ThemeMode,
) -> ThemeSlot {
    if base_mode == crate::config::ThemeMode::Auto {
        match settings.active_slot {
            ThemeSlot::Light => ThemeSlot::Light,
            _ => ThemeSlot::Dark,
        }
    } else {
        ThemeSlot::Manual
    }
}

fn theme_eq(a: &str, b: &str) -> bool {
    let mut ai = a.bytes();
    let mut bi = b.bytes();
    loop {
        let ca = next_norm(&mut ai);
        let cb = next_norm(&mut bi);
        match (ca, cb) {
            (None, None) => return true,
            (Some(x), Some(y)) if x == y => {}
            _ => return false,
        }
    }
}

fn next_norm(it: &mut std::str::Bytes<'_>) -> Option<u8> {
    it.next().map(|b| match b {
        b' ' | b'_' => b'-',
        b'A'..=b'Z' => b + 32,
        other => other,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ThemeMode;

    fn settings(cursor: usize) -> ClientSettingsOverlay {
        ClientSettingsOverlay {
            section: super::super::super::state::ClientSettingsSection::Theme,
            selected: THEME_NAME_START + cursor,
            original_theme_name: "catppuccin".to_owned(),
            original_dark_name: "catppuccin".to_owned(),
            original_light_name: "catppuccin-latte".to_owned(),
            original_theme_mode: ThemeMode::Fixed,
            original_transparent: false,
            theme_preview: None,
            dark_preview: None,
            light_preview: None,
            mode_preview: None,
            transparent_preview: None,
            active_slot: ThemeSlot::Manual,
            integrations: Vec::new(),
            integration_messages: Vec::new(),
            loading_integrations: false,
            installing_integrations: false,
            theme_cursor: cursor,
            indicator_choice: 0,
            sound_choice: 0,
            toast_choice: 1,
            duration_seconds: 0,
            dirty: false,
            hover_choice: None,
            hover_section: None,
            integration_scroll: 0,
            save_error: None,
            gallery_scroll: None,
            gallery_click: None,
            host_light: None,
        }
    }

    #[test]
    fn draw_keeps_last_theme_hit_visible_and_clickable() {
        let last = ORDERED_THEMES.len() - 1;
        let mut s = settings(last);
        s.hover_choice = Some(THEME_NAME_START + last);
        let mut buffer = Buffer::empty(Rect::new(0, 0, 80, 24));
        let area = Rect::new(2, 12, 40, 8);
        let mut hits = Vec::new();
        draw(&mut buffer, area, &s, &Palette::catppuccin(), &mut hits);

        let hit = hits
            .iter()
            .find(|(_, idx)| *idx == THEME_NAME_START + last)
            .expect("last theme hit");
        assert!(hit.0.y >= area.y);
        assert!(hit.0.bottom() <= area.bottom());
        assert!(hit.0.width > 0);
        assert!(hit.0.height > 0);
    }

    #[test]
    fn selected_and_hover_cards_keep_sample_background() {
        let palette = Palette::catppuccin();
        let cursor = 2usize; // tokyo-night
        let name = ORDERED_THEMES[cursor];
        let sample = Palette::from_name(name).expect("sample theme");
        let expected_bg = if matches!(sample.panel_bg, Color::Reset) {
            palette.panel_bg
        } else {
            sample.panel_bg
        };

        for (selected, hover_choice) in [
            (THEME_NAME_START + cursor, None),
            (THEME_NAME_START, Some(THEME_NAME_START + cursor)),
        ] {
            let mut s = settings(cursor);
            s.selected = selected;
            s.hover_choice = hover_choice;
            let mut buffer = Buffer::empty(Rect::new(0, 0, 100, 30));
            let area = Rect::new(0, 0, 100, 24);
            let mut hits = Vec::new();
            draw(&mut buffer, area, &s, &palette, &mut hits);

            let (rect, _) = hits
                .iter()
                .find(|(_, idx)| *idx == THEME_NAME_START + cursor)
                .expect("theme hit");
            let cell = buffer.cell((rect.x + 2, rect.y)).expect("cell");
            assert_eq!(cell.bg, expected_bg);
            assert_ne!(cell.bg, palette.accent);
            assert_ne!(cell.bg, palette.selection_bg);
        }
    }
}
