use super::super::*;
use super::{choice_style, draw_action_row, draw_option_row, muted_style, push_hit, RowMark};

fn indicator_style(choice: usize) -> crate::config::StatusIndicatorStyle {
    if choice == 1 {
        crate::config::StatusIndicatorStyle::Symbols
    } else {
        crate::config::StatusIndicatorStyle::Dots
    }
}

fn columns(area: Rect) -> (Rect, Option<Rect>) {
    if area.height <= 12 || area.width < 56 {
        return (area, None);
    }
    let left_w = 28u16.min(area.width.saturating_sub(24));
    let gap = 2u16;
    let right_x = area.x + left_w + gap;
    if right_x + 18 > area.right() {
        return (area, None);
    }
    (
        Rect::new(area.x, area.y, left_w, area.height),
        Some(Rect::new(
            right_x,
            area.y,
            area.right().saturating_sub(right_x),
            area.height,
        )),
    )
}

fn compact(area: Rect) -> bool {
    area.height <= 12 || area.width < 56
}

fn draw_style_options(
    buffer: &mut Buffer,
    inner: Rect,
    settings: &ClientSettingsOverlay,
    palette: &Palette,
    hits: &mut Vec<(Rect, usize)>,
) {
    let options = ["Color dots", "Distinct symbols"];
    let current = settings.indicator_choice;
    let hovered = settings.hover_choice;
    for (y, (idx, label)) in (inner.y..inner.bottom()).zip(options.iter().enumerate()) {
        let rect = Rect::new(inner.x, y, inner.width.min(36), 1);
        draw_option_row(
            buffer,
            rect,
            label,
            RowMark {
                index: idx,
                selected: settings.selected == idx,
                current: current == idx,
                hovered: hovered == Some(idx),
            },
            palette,
            hits,
        );
    }
}

fn draw_preview(buffer: &mut Buffer, inner: Rect, current: usize, palette: &Palette) {
    let style = indicator_style(current);
    let statuses = [
        crate::api::schema::AgentStatus::Working,
        crate::api::schema::AgentStatus::Blocked,
        crate::api::schema::AgentStatus::Done,
        crate::api::schema::AgentStatus::Idle,
        crate::api::schema::AgentStatus::Unknown,
    ];
    for (i, status) in statuses.iter().copied().enumerate() {
        let y = inner.y + i as u16;
        if y >= inner.bottom() {
            break;
        }
        let glyph = super::super::status_icon(status, style);
        let color = super::super::status_color(status, palette);
        let g_style = Style::default()
            .fg(color)
            .bg(palette.panel_bg)
            .add_modifier(Modifier::BOLD);
        put_text(buffer, inner.x.saturating_add(1), y, 2, glyph, g_style);
        let name = match status {
            crate::api::schema::AgentStatus::Working => "working",
            crate::api::schema::AgentStatus::Blocked => "blocked",
            crate::api::schema::AgentStatus::Done => "done",
            crate::api::schema::AgentStatus::Idle => "idle",
            crate::api::schema::AgentStatus::Unknown => "unknown",
        };
        let max_w = inner.width.saturating_sub(4);
        put_text(
            buffer,
            inner.x.saturating_add(3),
            y,
            max_w,
            name,
            Style::default().fg(palette.text).bg(palette.panel_bg),
        );
    }
}

pub(super) fn render_indicators(
    buffer: &mut Buffer,
    area: Rect,
    settings: &ClientSettingsOverlay,
    palette: &Palette,
    hits: &mut Vec<(Rect, usize)>,
) {
    if compact(area) {
        let mut y = area.y;
        let options = ["Color dots", "Distinct symbols"];
        let current = settings.indicator_choice;
        let hovered = settings.hover_choice;
        for (idx, label) in options.iter().enumerate() {
            if y >= area.bottom() {
                break;
            }
            let rect = Rect::new(area.x, y, area.width.min(36), 1);
            draw_option_row(
                buffer,
                rect,
                label,
                RowMark {
                    index: idx,
                    selected: settings.selected == idx,
                    current: current == idx,
                    hovered: hovered == Some(idx),
                },
                palette,
                hits,
            );
            y += 1;
        }

        let style = indicator_style(current);
        let statuses = [
            crate::api::schema::AgentStatus::Working,
            crate::api::schema::AgentStatus::Blocked,
            crate::api::schema::AgentStatus::Done,
            crate::api::schema::AgentStatus::Idle,
            crate::api::schema::AgentStatus::Unknown,
        ];
        let yy = y;
        if yy >= area.bottom() {
            return;
        }
        let mut x = area.x.saturating_add(1);
        for status in statuses.iter().copied() {
            if x.saturating_add(2) >= area.right() {
                break;
            }
            let glyph = super::super::status_icon(status, style);
            let color = super::super::status_color(status, palette);
            put_text(
                buffer,
                x,
                yy,
                2,
                glyph,
                Style::default()
                    .fg(color)
                    .bg(palette.panel_bg)
                    .add_modifier(Modifier::BOLD),
            );
            x = x.saturating_add(2);
        }
        let yy2 = yy.saturating_add(1);
        if yy2 < area.bottom() {
            let names = [
                ("W", crate::api::schema::AgentStatus::Working),
                ("B", crate::api::schema::AgentStatus::Blocked),
                ("D", crate::api::schema::AgentStatus::Done),
                ("I", crate::api::schema::AgentStatus::Idle),
                ("?", crate::api::schema::AgentStatus::Unknown),
            ];
            let mut x = area.x.saturating_add(1);
            for (name, status) in names {
                if x.saturating_add(2) >= area.right() {
                    break;
                }
                let color = super::super::status_color(status, palette);
                put_text(
                    buffer,
                    x,
                    yy2,
                    1,
                    name,
                    Style::default().fg(color).bg(palette.panel_bg),
                );
                x = x.saturating_add(2);
            }
        }
        return;
    }

    let (left, right) = columns(area);
    let style_h = left.height.min(4);
    let style_area = Rect::new(left.x, left.y, left.width, style_h);
    let style_inner = super::GroupBox::draw(buffer, style_area, "Style", palette);
    draw_style_options(buffer, style_inner, settings, palette, hits);

    let preview_area = match right {
        Some(r) => r,
        None => {
            let py = style_area.bottom().saturating_add(1);
            Rect::new(
                area.x,
                py,
                area.width.min(44),
                area.bottom().saturating_sub(py),
            )
        }
    };
    if preview_area.height < 3 || preview_area.width < 12 || preview_area.y >= area.bottom() {
        return;
    }
    let preview_h = preview_area.height.min(7);
    let preview_rect = Rect::new(
        preview_area.x,
        preview_area.y,
        preview_area.width.min(44),
        preview_h,
    );
    let preview_inner = super::GroupBox::draw(buffer, preview_rect, "Preview", palette);
    draw_preview(buffer, preview_inner, settings.indicator_choice, palette);
}

pub(super) fn render_sound(
    buffer: &mut Buffer,
    area: Rect,
    settings: &ClientSettingsOverlay,
    palette: &Palette,
    hits: &mut Vec<(Rect, usize)>,
) {
    if compact(area) {
        let mut y = area.y;
        let hovered = settings.hover_choice;
        let current = settings.sound_choice;
        let options = [("On", 0usize), ("Off", 1usize)];
        for (label, idx) in options {
            if y >= area.bottom() {
                break;
            }
            let rect = Rect::new(area.x, y, area.width.min(20), 1);
            draw_option_row(
                buffer,
                rect,
                label,
                RowMark {
                    index: idx,
                    selected: settings.selected == idx,
                    current: current == idx,
                    hovered: hovered == Some(idx),
                },
                palette,
                hits,
            );
            y += 1;
        }
        let auditions = [("Play Done sound", 2usize), ("Play Request sound", 3usize)];
        for (label, idx) in auditions {
            if y >= area.bottom() {
                break;
            }
            let rect = Rect::new(area.x, y, area.width.min(30), 1);
            draw_action_row(
                buffer,
                rect,
                label,
                RowMark {
                    index: idx,
                    selected: settings.selected == idx,
                    current: false,
                    hovered: hovered == Some(idx),
                },
                palette,
                hits,
            );
            y += 1;
        }
        return;
    }

    let (left, right) = columns(area);
    let alerts_h = left.height.min(4);
    let alerts_area = Rect::new(left.x, left.y, left.width, alerts_h);
    let alerts_inner = super::GroupBox::draw(buffer, alerts_area, "Sound alerts", palette);
    let hovered = settings.hover_choice;
    let current = settings.sound_choice;
    for (y, (label, idx)) in
        (alerts_inner.y..alerts_inner.bottom()).zip([("On", 0usize), ("Off", 1usize)])
    {
        let rect = Rect::new(alerts_inner.x, y, alerts_inner.width.min(20), 1);
        draw_option_row(
            buffer,
            rect,
            label,
            RowMark {
                index: idx,
                selected: settings.selected == idx,
                current: current == idx,
                hovered: hovered == Some(idx),
            },
            palette,
            hits,
        );
    }

    let audition_area = match right {
        Some(r) => r,
        None => {
            let ay = alerts_area.bottom().saturating_add(1);
            Rect::new(area.x, ay, area.width, area.bottom().saturating_sub(ay))
        }
    };
    if audition_area.height < 3 || audition_area.width < 12 || audition_area.y >= area.bottom() {
        return;
    }
    let audition_h = audition_area.height.min(5);
    let audition_rect = Rect::new(
        audition_area.x,
        audition_area.y,
        audition_area.width.min(44),
        audition_h,
    );
    let audition_inner = super::GroupBox::draw(buffer, audition_rect, "Audition", palette);
    let mut ay = audition_inner.y;
    for (label, idx) in [("Play Done sound", 2usize), ("Play Request sound", 3usize)] {
        if ay >= audition_inner.bottom() {
            break;
        }
        let rect = Rect::new(audition_inner.x, ay, audition_inner.width.min(30), 1);
        draw_action_row(
            buffer,
            rect,
            label,
            RowMark {
                index: idx,
                selected: settings.selected == idx,
                current: false,
                hovered: hovered == Some(idx),
            },
            palette,
            hits,
        );
        ay += 1;
    }

    let status_y = ay;
    if status_y < audition_inner.bottom() {
        let state = if settings.sound_choice == 0 {
            "enabled"
        } else {
            "muted"
        };
        put_text(
            buffer,
            audition_inner.x,
            status_y,
            audition_inner.width,
            &format!("Draft: sounds {state}."),
            muted_style(palette),
        );
    }
}

pub(super) fn render_toast(
    buffer: &mut Buffer,
    area: Rect,
    settings: &ClientSettingsOverlay,
    palette: &Palette,
    hits: &mut Vec<(Rect, usize)>,
) {
    if compact(area) {
        let mut y = area.y;
        let hovered = settings.hover_choice;
        let delivery = settings.toast_choice;
        let labels = ["Off", "Inside Herdr", "Via terminal", "Via system"];
        for (idx, label) in labels.iter().enumerate() {
            if y >= area.bottom() {
                break;
            }
            let rect = Rect::new(area.x, y, area.width.min(28), 1);
            draw_option_row(
                buffer,
                rect,
                label,
                RowMark {
                    index: idx,
                    selected: settings.selected == idx,
                    current: delivery == idx,
                    hovered: hovered == Some(idx),
                },
                palette,
                hits,
            );
            y += 1;
        }
        let durations: [(usize, &str, u64); 4] = [
            (4, "Default", 0),
            (5, "3s", 3),
            (6, "5s", 5),
            (7, "10s", 10),
        ];
        let current_dur = settings.duration_seconds;
        let mut x = area.x;
        if y < area.bottom() {
            for (idx, label, value) in durations {
                let current_match = if value == 0 {
                    current_dur == 0
                } else {
                    current_dur == value
                };
                let text = format!(" {} ", label);
                let w = display_width(&text).max(4);
                if x.saturating_add(w) > area.right() {
                    break;
                }
                let rect = Rect::new(x, y, w.min(area.right().saturating_sub(x)), 1);
                let selected = settings.selected == idx;
                let hovered_btn = hovered == Some(idx);
                let style = if selected {
                    choice_style(true, palette)
                } else if current_match {
                    Style::default()
                        .fg(palette.accent)
                        .bg(palette.surface0)
                        .add_modifier(Modifier::BOLD)
                } else if hovered_btn {
                    Style::default().fg(palette.text).bg(palette.active_row_bg)
                } else {
                    Style::default().fg(palette.overlay1).bg(palette.panel_bg)
                };
                buffer.set_style(rect, style);
                put_text(buffer, rect.x, rect.y, rect.width, &text, style);
                push_hit(hits, rect, idx);
                x = x.saturating_add(w).saturating_add(1);
            }
            y = y.saturating_add(1);
        }
        if y < area.bottom() {
            let where_label = labels.get(delivery).copied().unwrap_or("Off");
            let dur_label = match current_dur {
                0 => "default (by event)",
                3 => "3s",
                5 => "5s",
                10 => "10s",
                _ => "custom",
            };
            put_text(
                buffer,
                area.x.saturating_add(1),
                y,
                area.width.saturating_sub(2),
                &format!("Agent finished · {where_label} · {dur_label}"),
                muted_style(palette),
            );
        }
        return;
    }

    let (left, right) = columns(area);
    let hovered = settings.hover_choice;
    let delivery = settings.toast_choice;
    let labels = ["Off", "Inside Herdr", "Via terminal", "Via system"];

    let delivery_h = left.height.min(6);
    let delivery_area = Rect::new(left.x, left.y, left.width, delivery_h);
    let delivery_inner = super::GroupBox::draw(buffer, delivery_area, "Delivery", palette);
    for (ly, (idx, label)) in
        (delivery_inner.y..delivery_inner.bottom()).zip(labels.iter().enumerate())
    {
        let rect = Rect::new(delivery_inner.x, ly, delivery_inner.width.min(28), 1);
        draw_option_row(
            buffer,
            rect,
            label,
            RowMark {
                index: idx,
                selected: settings.selected == idx,
                current: delivery == idx,
                hovered: hovered == Some(idx),
            },
            palette,
            hits,
        );
    }

    let right_col = right.unwrap_or_else(|| {
        let ry = delivery_area.bottom().saturating_add(1);
        Rect::new(area.x, ry, area.width, area.bottom().saturating_sub(ry))
    });
    let duration_min_w = 30u16;
    let can_use_right = right.is_some() && right_col.width >= duration_min_w;
    if !can_use_right {
        let dy = delivery_area.bottom().saturating_add(1);
        if dy >= area.bottom() {
            return;
        }
        let d_area = Rect::new(
            area.x,
            dy,
            area.width.min(44),
            area.bottom().saturating_sub(dy).min(3),
        );
        let d_inner = super::GroupBox::draw(buffer, d_area, "Duration", palette);
        draw_duration_row(buffer, d_inner, settings, palette, hits);
        let ey = d_area.bottom().saturating_add(1);
        if ey >= area.bottom() {
            return;
        }
        let e_area = Rect::new(
            area.x,
            ey,
            area.width.min(44),
            area.bottom().saturating_sub(ey).min(4),
        );
        if e_area.height >= 3 {
            let e_inner = super::GroupBox::draw(buffer, e_area, "Example", palette);
            draw_toast_example(buffer, e_inner, settings, palette);
        }
        return;
    }
    if right_col.y >= area.bottom() || right_col.height < 3 {
        return;
    }

    let duration_h = right_col.height.min(3);
    let duration_area = Rect::new(
        right_col.x,
        right_col.y,
        right_col.width.min(44),
        duration_h,
    );
    let duration_inner = super::GroupBox::draw(buffer, duration_area, "Duration", palette);
    draw_duration_row(buffer, duration_inner, settings, palette, hits);

    let ex_y = duration_area.bottom().saturating_add(1);
    if ex_y >= area.bottom() || ex_y >= right_col.bottom() {
        return;
    }
    let ex_h = right_col.bottom().saturating_sub(ex_y).min(4);
    let ex_area = Rect::new(right_col.x, ex_y, right_col.width.min(44), ex_h);
    if ex_area.height < 3 {
        return;
    }
    let ex_inner = super::GroupBox::draw(buffer, ex_area, "Example", palette);
    draw_toast_example(buffer, ex_inner, settings, palette);
}

fn draw_duration_row(
    buffer: &mut Buffer,
    inner: Rect,
    settings: &ClientSettingsOverlay,
    palette: &Palette,
    hits: &mut Vec<(Rect, usize)>,
) {
    let durations: [(usize, &str, u64); 4] = [
        (4, "Default", 0),
        (5, "3s", 3),
        (6, "5s", 5),
        (7, "10s", 10),
    ];
    let current_dur = settings.duration_seconds;
    let hovered = settings.hover_choice;
    let mut x = inner.x;
    let y = inner.y;
    if y >= inner.bottom() {
        return;
    }
    for (idx, label, value) in durations {
        let current_match = if value == 0 {
            current_dur == 0
        } else {
            current_dur == value
        };
        let text = format!(" {} ", label);
        let w = display_width(&text).max(4);
        if x.saturating_add(w) > inner.right() {
            break;
        }
        let rect = Rect::new(x, y, w.min(inner.right().saturating_sub(x)), 1);
        let selected = settings.selected == idx;
        let hovered_btn = hovered == Some(idx);
        let style = if selected {
            choice_style(true, palette)
        } else if current_match {
            Style::default()
                .fg(palette.accent)
                .bg(palette.surface0)
                .add_modifier(Modifier::BOLD)
        } else if hovered_btn {
            Style::default().fg(palette.text).bg(palette.active_row_bg)
        } else {
            Style::default().fg(palette.overlay1).bg(palette.panel_bg)
        };
        buffer.set_style(rect, style);
        put_text(buffer, rect.x, rect.y, rect.width, &text, style);
        push_hit(hits, rect, idx);
        x = x.saturating_add(w).saturating_add(1);
    }
}

fn draw_toast_example(
    buffer: &mut Buffer,
    inner: Rect,
    settings: &ClientSettingsOverlay,
    palette: &Palette,
) {
    if inner.height == 0 || inner.width < 8 {
        return;
    }
    let labels = ["Off", "Inside Herdr", "Via terminal", "Via system"];
    let where_label = labels.get(settings.toast_choice).copied().unwrap_or("Off");
    let dur_label = match settings.duration_seconds {
        0 => "default (by event)",
        3 => "3s",
        5 => "5s",
        10 => "10s",
        _ => "custom",
    };
    let title_style = Style::default()
        .fg(palette.text)
        .bg(palette.panel_bg)
        .add_modifier(Modifier::BOLD);
    put_text(
        buffer,
        inner.x,
        inner.y,
        inner.width,
        "Agent finished",
        title_style,
    );
    if inner.y + 1 < inner.bottom() {
        let line = format!("{where_label} · Herdr: {dur_label}");
        put_text(
            buffer,
            inner.x,
            inner.y + 1,
            inner.width,
            &line,
            muted_style(palette),
        );
    }
}
