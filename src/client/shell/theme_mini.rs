use super::*;

pub(super) fn draw(
    buffer: &mut Buffer,
    area: Rect,
    settings: &ClientSettingsOverlay,
    palette: &Palette,
    candidate_name: &str,
) {
    if area.width < 10 || area.height < 4 {
        return;
    }

    let preview = Palette::from_name(candidate_name).unwrap_or_else(|| palette.clone());
    let transparent = settings
        .transparent_preview
        .unwrap_or(settings.original_transparent);
    let panel_bg = if transparent {
        Color::Reset
    } else {
        preview.panel_bg
    };
    let sidebar_bg = if transparent {
        Color::Reset
    } else {
        preview.sidebar_bg
    };
    let theme_light = theme_is_light(&preview);

    clear_area(buffer, area, panel_bg);
    let area = super::super::GroupBox::draw(buffer, area, "Preview", palette);
    if area.width < 8 || area.height < 2 {
        return;
    }

    let mode = settings
        .mode_preview
        .unwrap_or(settings.original_theme_mode);
    let candidate = crate::client::shell::theme_gallery::label(candidate_name);
    let dark_name = settings
        .dark_preview
        .as_deref()
        .unwrap_or(&settings.original_dark_name);
    let light_name = settings
        .light_preview
        .as_deref()
        .unwrap_or(&settings.original_light_name);
    let manual_name = settings
        .theme_preview
        .as_deref()
        .unwrap_or(&settings.original_theme_name);

    let mut lines: Vec<(String, Style)> = Vec::new();
    let head_style = Style::default()
        .fg(fg_for_bg(
            preview.accent,
            panel_bg,
            settings.host_light,
            theme_light,
        ))
        .bg(panel_bg)
        .add_modifier(Modifier::BOLD);
    let meta_style = Style::default()
        .fg(fg_for_bg(
            preview.overlay1,
            panel_bg,
            settings.host_light,
            theme_light,
        ))
        .bg(panel_bg);
    let actual_style = Style::default()
        .fg(fg_for_bg(
            preview.subtext0,
            panel_bg,
            settings.host_light,
            theme_light,
        ))
        .bg(panel_bg);

    // Title is in the group box border; avoid repeating "Preview ·".
    lines.push((candidate.to_string(), head_style));

    match mode {
        crate::config::ThemeMode::Auto => {
            let editing = match settings.active_slot {
                ThemeSlot::Dark => "Editing Dark",
                ThemeSlot::Light => "Editing Light",
                ThemeSlot::Manual => "Editing Fixed",
            };
            lines.push((format!("Auto · {editing}"), meta_style));
            let (slot, name) = match settings.host_light {
                Some(true) => ("Light", light_name),
                Some(false) => ("Dark", dark_name),
                None => ("Host ?", "unknown"),
            };
            let actual = if name == "unknown" {
                "Actual · host unknown".to_string()
            } else {
                let actual_name = crate::client::shell::theme_gallery::label(name);
                format!("{slot} · {actual_name}")
            };
            lines.push((actual, actual_style));
        }
        crate::config::ThemeMode::Fixed | crate::config::ThemeMode::Transparent => {
            let actual_name = crate::client::shell::theme_gallery::label(manual_name);
            lines.push((format!("Fixed · {actual_name}"), meta_style));
        }
    }

    let mut y = area.y;
    let max_y = area.bottom();
    for (text, style) in lines {
        if y >= max_y {
            break;
        }
        put_text(
            buffer,
            area.x,
            y,
            area.width,
            &fit(&text, area.width),
            style,
        );
        y += 1;
    }

    // Tab bar.
    let tab_y = y;
    fill_line(buffer, area.x, tab_y, area.width, panel_bg);
    let tabs: [(&str, bool); 3] = [(" 1 main ", true), (" 2 dev ", false), (" + ", false)];
    let mut tx = area.x;
    for (label, active) in tabs {
        let w = display_width(label).min(area.right().saturating_sub(tx) as usize) as u16;
        if w == 0 {
            break;
        }
        let style = if active {
            Style::default()
                .fg(preview.accent_foreground())
                .bg(preview.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .fg(fg_for_bg(
                    preview.subtext0,
                    panel_bg,
                    settings.host_light,
                    theme_light,
                ))
                .bg(panel_bg)
        };
        put_text(buffer, tx, tab_y, w, label, style);
        tx = tx.saturating_add(w);
    }
    y += 1;
    if y >= max_y {
        return;
    }

    // Separator.
    fill_line(buffer, area.x, y, area.width, panel_bg);
    for x in area.x..area.right() {
        if let Some(cell) = buffer.cell_mut((x, y)) {
            cell.set_symbol("─");
            cell.set_style(
                Style::default()
                    .fg(fg_for_bg(
                        preview.surface_dim,
                        panel_bg,
                        settings.host_light,
                        theme_light,
                    ))
                    .bg(panel_bg),
            );
        }
    }
    y += 1;
    if y >= max_y {
        return;
    }

    let body_h = max_y.saturating_sub(y);
    if body_h == 0 {
        return;
    }

    let sidebar_w = if area.width >= 34 {
        12u16.min(area.width / 3)
    } else if area.width >= 24 {
        9u16
    } else {
        0u16
    };
    let main_x = area
        .x
        .saturating_add(sidebar_w)
        .saturating_add(u16::from(sidebar_w > 0));
    let main_w = area.right().saturating_sub(main_x);

    if sidebar_w > 0 {
        draw_sidebar(
            buffer,
            Rect::new(area.x, y, sidebar_w, body_h),
            &preview,
            sidebar_bg,
            preview.active_row_bg,
            settings.host_light,
            theme_light,
        );
        // vertical separator
        let sep_x = area.x + sidebar_w;
        for row in y..max_y {
            if let Some(cell) = buffer.cell_mut((sep_x, row)) {
                cell.set_symbol("│");
                cell.set_style(
                    Style::default()
                        .fg(fg_for_bg(
                            preview.surface_dim,
                            panel_bg,
                            settings.host_light,
                            theme_light,
                        ))
                        .bg(panel_bg),
                );
            }
        }
    }

    if main_w > 3 {
        draw_main(
            buffer,
            Rect::new(main_x, y, main_w, body_h),
            &preview,
            panel_bg,
            settings.host_light,
            theme_light,
        );
    }
}

fn draw_sidebar(
    buffer: &mut Buffer,
    area: Rect,
    palette: &Palette,
    sidebar_bg: Color,
    active_row_bg: Color,
    host_light: Option<bool>,
    theme_light: Option<bool>,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    clear_area(buffer, area, sidebar_bg);
    let mut y = area.y;
    let max_y = area.bottom();

    let section = Style::default()
        .fg(fg_for_bg(
            palette.overlay1,
            sidebar_bg,
            host_light,
            theme_light,
        ))
        .bg(sidebar_bg)
        .add_modifier(Modifier::BOLD);
    let row = Style::default()
        .fg(fg_for_bg(palette.text, sidebar_bg, host_light, theme_light))
        .bg(sidebar_bg);
    let dim = Style::default()
        .fg(fg_for_bg(
            palette.subtext0,
            sidebar_bg,
            host_light,
            theme_light,
        ))
        .bg(sidebar_bg);

    put_text(
        buffer,
        area.x,
        y,
        area.width,
        &fit("Spaces", area.width),
        section,
    );
    y += 1;
    if y >= max_y {
        return;
    }

    // active workspace
    let ws_style = Style::default()
        .fg(fg_for_bg(
            palette.text,
            active_row_bg,
            host_light,
            theme_light,
        ))
        .bg(active_row_bg)
        .add_modifier(Modifier::BOLD);
    fill_line(buffer, area.x, y, area.width, active_row_bg);
    put_text(
        buffer,
        area.x,
        y,
        area.width,
        &fit("▸ herdr", area.width),
        ws_style,
    );
    y += 1;
    if y >= max_y {
        return;
    }

    let git_style = Style::default()
        .fg(fg_for_bg(
            palette.mauve,
            sidebar_bg,
            host_light,
            theme_light,
        ))
        .bg(sidebar_bg);
    put_text(
        buffer,
        area.x,
        y,
        area.width,
        &fit("  main*", area.width),
        git_style,
    );
    y += 1;
    if y >= max_y {
        return;
    }

    put_text(
        buffer,
        area.x,
        y,
        area.width,
        &fit("  api", area.width),
        dim,
    );
    y += 1;
    if y >= max_y {
        return;
    }

    put_text(
        buffer,
        area.x,
        y,
        area.width,
        &fit("Agents", area.width),
        section,
    );
    y += 1;
    if y >= max_y {
        return;
    }

    let agents: [(crate::api::schema::AgentStatus, &str); 3] = [
        (crate::api::schema::AgentStatus::Working, "codex"),
        (crate::api::schema::AgentStatus::Blocked, "ask"),
        (crate::api::schema::AgentStatus::Done, "review"),
    ];
    for (status, name) in agents {
        if y >= max_y {
            break;
        }
        let icon =
            crate::client::shell::status_icon(status, crate::config::StatusIndicatorStyle::Dots);
        let color = crate::client::shell::status_color(status, palette);
        let icon_style = Style::default()
            .fg(fg_for_bg(color, sidebar_bg, host_light, theme_light))
            .bg(sidebar_bg);
        let label_style = if status == crate::api::schema::AgentStatus::Done {
            Style::default()
                .fg(fg_for_bg(
                    palette.overlay0,
                    sidebar_bg,
                    host_light,
                    theme_light,
                ))
                .bg(sidebar_bg)
        } else {
            row
        };
        put_text(buffer, area.x, y, 2, icon, icon_style);
        let name_x = area.x.saturating_add(2);
        let name_w = area.right().saturating_sub(name_x);
        put_text(buffer, name_x, y, name_w, &fit(name, name_w), label_style);
        y += 1;
    }
}

fn draw_main(
    buffer: &mut Buffer,
    area: Rect,
    palette: &Palette,
    panel_bg: Color,
    host_light: Option<bool>,
    theme_light: Option<bool>,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    clear_area(buffer, area, panel_bg);
    let mut y = area.y;
    let max_y = area.bottom();

    let lines: [(&str, Color); 5] = [
        ("fn main() {", palette.mauve),
        ("  let n = 3;", palette.text),
        ("  // agents", palette.overlay0),
        ("  run(n);", palette.green),
        ("}", palette.mauve),
    ];

    for (text, fg) in lines {
        if y >= max_y {
            break;
        }
        let style = Style::default()
            .fg(fg_for_bg(fg, panel_bg, host_light, theme_light))
            .bg(panel_bg);
        put_text(buffer, area.x, y, area.width, &fit(text, area.width), style);
        y += 1;
    }

    if y < max_y {
        let hint_style = Style::default()
            .fg(fg_for_bg(
                palette.overlay1,
                panel_bg,
                host_light,
                theme_light,
            ))
            .bg(panel_bg);
        put_text(
            buffer,
            area.x,
            y,
            area.width,
            &fit("git +2 ~1 -1", area.width),
            hint_style,
        );
        y += 1;
    }

    // Fill remaining with a subtle prompt line if space allows.
    if y < max_y {
        let prompt_style = Style::default()
            .fg(fg_for_bg(palette.teal, panel_bg, host_light, theme_light))
            .bg(panel_bg);
        put_text(
            buffer,
            area.x,
            y,
            area.width,
            &fit("❯ _", area.width),
            prompt_style,
        );
    }
}

fn theme_is_light(preview: &Palette) -> Option<bool> {
    match preview.panel_bg {
        Color::Rgb(r, g, b) => {
            let luma = 0.299 * f32::from(r) + 0.587 * f32::from(g) + 0.114 * f32::from(b);
            Some(luma >= 140.0)
        }
        _ => None,
    }
}

fn fg_for_bg(
    desired: Color,
    bg: Color,
    host_light: Option<bool>,
    theme_light: Option<bool>,
) -> Color {
    if bg != Color::Reset {
        return desired;
    }
    match host_light {
        None => Color::Reset,
        Some(host_light) => match theme_light {
            Some(theme_light) if theme_light == host_light => desired,
            _ => Color::Reset,
        },
    }
}

fn clear_area(buffer: &mut Buffer, area: Rect, bg: Color) {
    let style = Style::default().bg(bg);
    for y in area.y..area.bottom() {
        for x in area.x..area.right() {
            if let Some(cell) = buffer.cell_mut((x, y)) {
                cell.set_symbol(" ");
                cell.set_style(style);
            }
        }
    }
}

fn fill_line(buffer: &mut Buffer, x: u16, y: u16, width: u16, bg: Color) {
    let style = Style::default().bg(bg);
    for col in x..x.saturating_add(width) {
        if let Some(cell) = buffer.cell_mut((col, y)) {
            cell.set_symbol(" ");
            cell.set_style(style);
        }
    }
}

fn fit(text: &str, width: u16) -> String {
    if width == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut used = 0usize;
    let max = width as usize;
    for ch in text.chars() {
        let w = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + w > max {
            break;
        }
        out.push(ch);
        used += w;
    }
    out
}

fn display_width(text: &str) -> usize {
    unicode_width::UnicodeWidthStr::width(text)
}
