use super::*;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

fn truncate_host(name: &str, max_width: usize) -> String {
    if UnicodeWidthStr::width(name) <= max_width {
        return name.to_owned();
    }
    if max_width == 0 {
        return String::new();
    }
    let mut result = String::new();
    let mut used = 0;
    for grapheme in name.graphemes(true) {
        let width = UnicodeWidthStr::width(grapheme);
        if used + width > max_width - 1 {
            break;
        }
        result.push_str(grapheme);
        used += width;
    }
    result.push('…');
    result
}

pub(in crate::client::shell) struct Rendered {
    pub(in crate::client::shell) hits: Hits,
    pub(in crate::client::shell) cursor: Option<crate::protocol::CursorState>,
}

/// Paint a snapshot only. The returned rectangles are the actual visible targets.
pub(in crate::client::shell) fn render_sidebar(
    buffer: &mut Buffer,
    area: Rect,
    ports: &Ports,
    palette: &Palette,
) -> Hits {
    let mut hits = Hits {
        area,
        ..Hits::default()
    };
    if area.is_empty() {
        return hits;
    }
    ratatui::widgets::Widget::render(ratatui::widgets::Clear, area, buffer);
    buffer.set_style(area, Style::default().bg(palette.sidebar_bg));
    let normal = Style::default().fg(palette.text).bg(palette.sidebar_bg);
    let muted = Style::default().fg(palette.overlay1).bg(palette.sidebar_bg);
    let selected = Style::default().fg(palette.text).bg(palette.active_row_bg);
    let hovered = Style::default().fg(palette.text).bg(palette.surface0);
    let title_width = area
        .width
        .saturating_sub(if area.width >= 7 { 7 } else { 5 });
    super::super::render::put_text(
        buffer,
        area.x,
        area.y,
        title_width,
        &format!(" Ports {}", ports.rules.len()),
        normal.add_modifier(Modifier::BOLD),
    );
    if area.width >= 5 {
        let end = area.right() - if area.width >= 7 { 2 } else { 0 };
        let add = Rect::new(end - 4, area.y, 1, 1);
        let menu = Rect::new(end - 3, area.y, 3, 1);
        let control_style = |rect| {
            if ports.pointer.is_some_and(|point| contains(rect, point)) {
                Style::default()
                    .fg(palette.accent_foreground())
                    .bg(palette.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                normal
            }
        };
        super::super::render::put_text(buffer, add.x, add.y, add.width, "+", control_style(add));
        super::super::render::put_text(
            buffer,
            menu.x,
            menu.y,
            menu.width,
            "...",
            control_style(menu),
        );
        hits.entries.push((add, SidebarHit::Add));
        hits.entries.push((menu, SidebarHit::Menu));
        if area.width >= 7 {
            let close = Rect::new(area.right() - 1, area.y, 1, 1);
            super::super::render::put_text(
                buffer,
                close.x,
                close.y,
                close.width,
                "x",
                control_style(close),
            );
            hits.entries.push((close, SidebarHit::Close));
        }
    }
    let footer_rows = if ports.selected.is_none() && ports.message.is_none() {
        0
    } else if area.height >= 6 {
        2
    } else {
        u16::from(area.height >= 3)
    };
    let list_top = area.y.saturating_add(1);
    let list_bottom = area.bottom().saturating_sub(footer_rows).max(list_top);
    let visible = usize::from(list_bottom.saturating_sub(list_top));
    let mut groups = BTreeMap::<&str, Vec<&Rule>>::new();
    for rule in &ports.rules {
        groups.entry(&rule.target).or_default().push(rule);
    }
    enum Line<'a> {
        Group(&'a str, usize),
        Rule(&'a Rule),
        Empty(u8),
        LoadError(u8),
    }
    let mut lines = Vec::new();
    if ports.load_error.is_some() {
        lines.push(Line::LoadError(0));
        if (11..24).contains(&area.width) {
            lines.push(Line::LoadError(1));
        }
    } else if groups.is_empty() {
        lines.push(Line::Empty(0));
        if visible >= 2 && (11..17).contains(&area.width) {
            lines.push(Line::Empty(1));
        }
    }
    for (name, rules) in groups {
        lines.push(Line::Group(name, rules.len()));
        if !ports.collapsed.contains(name) {
            for rule in rules {
                lines.push(Line::Rule(rule));
            }
        }
    }
    let first = ports.scroll.min(lines.len().saturating_sub(visible));
    for (offset, line) in lines.into_iter().skip(first).take(visible).enumerate() {
        let row = Rect::new(area.x, list_top + offset as u16, area.width, 1);
        let over = ports.pointer.is_some_and(|point| contains(row, point));
        match line {
            Line::Empty(part) | Line::LoadError(part) => {
                let style = if over { hovered } else { normal };
                buffer.set_style(row, style);
                let (label, hit) = if matches!(line, Line::Empty(_)) {
                    let label = match (row.width, part) {
                        (17.., _) => " + Forward a Port",
                        (11.., _) if visible < 2 => "+ Add",
                        (11.., 0) => " + Forward",
                        (11.., _) => "   a Port",
                        (5.., _) => "+ Add",
                        _ => "+",
                    };
                    (label, SidebarHit::Add)
                } else {
                    let label = match (row.width, part) {
                        (24.., _) => " ! Load failed · Details",
                        (11.., 0) => "Load failed",
                        (11.., _) => " Details ▸",
                        (5.., _) => "Error",
                        _ => "!",
                    };
                    (label, SidebarHit::LoadError)
                };
                super::super::render::put_text(buffer, row.x, row.y, row.width, label, style);
                hits.entries.push((row, hit));
            }
            Line::Group(name, count) => {
                let style = if ports.selected_group.as_deref() == Some(name) {
                    selected
                } else if over {
                    hovered
                } else {
                    normal
                };
                buffer.set_style(row, style);
                let count_text = format!(" ({count})");
                let count_width = count_text.len() as u16;
                let controls = if over && row.width.saturating_sub(count_width) >= 4 {
                    4
                } else {
                    0
                };
                let label_width = row.width.saturating_sub(controls);
                let marker = if ports.collapsed.contains(name) {
                    '▸'
                } else {
                    '▾'
                };
                let prefix = if label_width >= count_width.saturating_add(2) {
                    format!("{marker} ")
                } else {
                    String::new()
                };
                let prefix_width = UnicodeWidthStr::width(prefix.as_str()) as u16;
                let name_width = label_width.saturating_sub(count_width + prefix_width);
                let visible_name = truncate_host(name, usize::from(name_width));
                super::super::render::put_text(
                    buffer,
                    row.x,
                    row.y,
                    label_width,
                    &format!("{prefix}{visible_name}{count_text}"),
                    style.add_modifier(Modifier::BOLD),
                );
                if controls > 0 {
                    let add = Rect::new(row.right() - controls, row.y, 1, 1);
                    let menu = Rect::new(add.right(), row.y, 3, 1);
                    super::super::render::put_text(buffer, add.x, add.y, add.width, "+", style);
                    super::super::render::put_text(
                        buffer, menu.x, menu.y, menu.width, "...", style,
                    );
                    hits.entries
                        .push((add, SidebarHit::GroupAdd(name.to_owned())));
                    hits.entries
                        .push((menu, SidebarHit::GroupMenu(name.to_owned())));
                }
                hits.entries.push((
                    Rect::new(row.x, row.y, label_width, 1),
                    SidebarHit::Group(name.to_owned()),
                ));
            }
            Line::Rule(rule) => {
                let style = if ports.selected == Some(rule.id) {
                    selected
                } else if over {
                    hovered
                } else {
                    normal
                };
                buffer.set_style(row, style);
                let count_text = if rule.connections > 0 {
                    format!(" {}", rule.connections)
                } else {
                    String::new()
                };
                let count_width = (count_text.len() as u16).min(row.width);
                let menu_width = if over && row.width.saturating_sub(count_width) >= 8 {
                    3
                } else {
                    0
                };
                let content_width = row.width.saturating_sub(menu_width + count_width);
                let updating = ports
                    .pending
                    .as_ref()
                    .is_some_and(|pending| pending.affected.contains(&rule.id));
                let (symbol, color) = if updating {
                    ('◌', palette.yellow)
                } else if rule.error.is_some() {
                    ('!', palette.red)
                } else if rule.listening {
                    ('●', palette.green)
                } else {
                    ('○', palette.overlay1)
                };
                let cli = if rule.temporary { " CLI" } else { "" };
                let detail = rule
                    .error
                    .as_deref()
                    .map(|error| format!(" {error}"))
                    .unwrap_or_default();
                super::super::render::put_text(
                    buffer,
                    row.x,
                    row.y,
                    content_width,
                    &format!(" {symbol} {} → {}{cli}{detail}", rule.local, rule.remote),
                    style,
                );
                if content_width >= 2 {
                    super::super::render::put_text(
                        buffer,
                        row.x + 1,
                        row.y,
                        1,
                        &symbol.to_string(),
                        style.fg(color),
                    );
                }
                if count_width > 0 {
                    super::super::render::put_text(
                        buffer,
                        row.right() - count_width,
                        row.y,
                        count_width,
                        &count_text,
                        style,
                    );
                }
                if menu_width > 0 {
                    let menu =
                        Rect::new(row.right() - count_width - menu_width, row.y, menu_width, 1);
                    super::super::render::put_text(
                        buffer, menu.x, menu.y, menu.width, "...", style,
                    );
                    hits.entries
                        .push((menu, SidebarHit::RuleMenu(rule.id, rule.revision)));
                }
                hits.entries
                    .push((row, SidebarHit::Rule(rule.id, rule.revision)));
            }
        }
    }
    if footer_rows > 0 {
        let first_footer = area.bottom() - footer_rows;
        if let Some(rule) = ports.selected_rule() {
            super::super::render::put_text(
                buffer,
                area.x,
                first_footer,
                area.width,
                &format!(" 127.0.0.1:{}", rule.local),
                normal,
            );
            if footer_rows > 1 {
                let state = if let Some(error) = rule.error.as_deref() {
                    error.to_owned()
                } else if rule.listening {
                    format!(
                        "Listening · {} {}",
                        rule.connections,
                        if rule.connections == 1 {
                            "connection"
                        } else {
                            "connections"
                        }
                    )
                } else if rule.needs_identity {
                    "Stopped · identity required".to_owned()
                } else {
                    "Stopped".to_owned()
                };
                super::super::render::put_text(
                    buffer,
                    area.x,
                    first_footer + 1,
                    area.width,
                    ports.message.as_deref().unwrap_or(&state),
                    muted,
                );
            }
        } else {
            super::super::render::put_text(
                buffer,
                area.x,
                first_footer,
                area.width,
                ports
                    .message
                    .as_deref()
                    .unwrap_or(if ports.selected_group.is_some() {
                        "←/→ fold · Enter actions"
                    } else {
                        "Local SSH forwards"
                    }),
                muted,
            );
            if footer_rows > 1 && ports.pending.as_ref().is_some_and(|pending| pending.action) {
                super::super::render::put_text(
                    buffer,
                    area.x,
                    first_footer + 1,
                    area.width,
                    " Updating…",
                    muted,
                );
            }
        }
    }
    hits
}

pub(super) fn modal_button(
    buffer: &mut Buffer,
    rect: Rect,
    label: &str,
    selected: bool,
    palette: &Palette,
) {
    let style = if selected {
        Style::default()
            .fg(palette.accent_foreground())
            .bg(palette.accent)
    } else {
        Style::default().fg(palette.text).bg(palette.surface0)
    };
    buffer.set_style(rect, style);
    super::super::render::put_text(
        buffer,
        rect.x,
        rect.y,
        rect.width,
        label,
        style.add_modifier(Modifier::BOLD),
    );
}

pub(super) fn message_lines(message: &str, width: u16) -> Option<Vec<String>> {
    use unicode_width::UnicodeWidthChar;
    if width == 0 {
        return None;
    }
    let mut lines = Vec::new();
    let mut line = String::new();
    let mut used = 0u16;
    for ch in message.chars() {
        if ch == '\n' {
            lines.push(std::mem::take(&mut line));
            used = 0;
            continue;
        }
        let cells = UnicodeWidthChar::width(ch).unwrap_or(0) as u16;
        if cells > width {
            return None;
        }
        if used.saturating_add(cells) > width {
            lines.push(std::mem::take(&mut line));
            used = 0;
        }
        line.push(ch);
        used += cells;
    }
    lines.push(line);
    Some(lines)
}

fn menu_lines(ports: &Ports, target: &MenuTarget) -> Vec<Option<(usize, MenuAction)>> {
    let mut lines = Vec::new();
    let mut previous = None;
    for (index, action) in ports.menu_items(target).into_iter().enumerate() {
        if previous.is_some_and(|group| group != action.group()) {
            lines.push(None);
        }
        previous = Some(action.group());
        lines.push(Some((index, action)));
    }
    lines
}

pub(in crate::client::shell) fn render(
    buffer: &mut Buffer,
    ports: &Ports,
    palette: &Palette,
    _sidebar: Rect,
) -> Option<Rendered> {
    let popup = ports.popup.as_ref()?;
    let screen = buffer.area;
    if screen.is_empty() {
        return None;
    }
    if screen.width < 4 || screen.height < 4 {
        super::super::render::put_text(
            buffer,
            screen.x,
            screen.y,
            screen.width,
            "Ports: Esc closes",
            Style::default().fg(palette.text).bg(palette.panel_bg),
        );
        return Some(Rendered {
            hits: Hits {
                area: screen,
                ..Hits::default()
            },
            cursor: None,
        });
    }
    let width = screen.width.saturating_sub(2).clamp(
        4,
        if matches!(popup, Popup::Form(_)) {
            72
        } else {
            66
        },
    );
    let wanted_height = match popup {
        Popup::Form(_) => super::form::height(ports, width),
        Popup::Menu { target, .. } => (menu_lines(ports, target).len() as u16).saturating_add(4),
        Popup::Confirm { .. } => 8,
        Popup::Details { .. } => 15,
    };
    let height = screen
        .height
        .saturating_sub(2)
        .clamp(4, wanted_height.max(4));
    let area = Rect::new(
        screen.x + (screen.width - width) / 2,
        screen.y + (screen.height - height) / 2,
        width,
        height,
    );
    let inner = super::super::draw_menu_panel(buffer, area, palette.accent, palette.panel_bg)?;
    let mut hits = Hits {
        area,
        form_screen: screen,
        ..Hits::default()
    };
    let normal = Style::default().fg(palette.text).bg(palette.panel_bg);
    let muted = Style::default().fg(palette.overlay1).bg(palette.panel_bg);
    let active = Style::default()
        .fg(palette.accent_foreground())
        .bg(palette.accent);
    let mut cursor = None;
    match popup {
        Popup::Form(_) => cursor = super::form::render(buffer, inner, ports, palette, &mut hits),
        Popup::Menu { target, selected } => {
            let items = ports.menu_items(target);
            let lines = menu_lines(ports, target);
            let failed = match target {
                MenuTarget::Rule(id, revision) => ports
                    .rule(*id, *revision)
                    .is_some_and(|rule| rule.error.is_some()),
                _ => false,
            };
            if inner.height > 0 {
                super::super::render::put_text(
                    buffer,
                    inner.x,
                    inner.y,
                    inner.width,
                    ports.message.as_deref().unwrap_or(" Ports actions"),
                    normal.add_modifier(Modifier::BOLD),
                );
            }
            let available = usize::from(inner.height.saturating_sub(1));
            let selected_line = lines
                .iter()
                .position(|line| line.is_some_and(|(index, _)| index == *selected))
                .unwrap_or(0);
            let first = selected_line.saturating_add(1).saturating_sub(available);
            for (offset, line) in lines.iter().skip(first).take(available).enumerate() {
                let rect = Rect::new(inner.x, inner.y + 1 + offset as u16, inner.width, 1);
                let Some((index, action)) = line else {
                    super::super::render::put_text(
                        buffer,
                        rect.x,
                        rect.y,
                        rect.width,
                        &"─".repeat(usize::from(rect.width)),
                        muted,
                    );
                    continue;
                };
                let hover = ports.pointer.is_some_and(|point| contains(rect, point));
                let style = if selected == index {
                    active
                } else if hover {
                    Style::default().fg(palette.text).bg(palette.surface0)
                } else {
                    normal
                };
                buffer.set_style(rect, style);
                super::super::render::put_text(
                    buffer,
                    rect.x,
                    rect.y,
                    rect.width,
                    action.label(failed),
                    style,
                );
                hits.choices.push((rect, *index));
            }
            if items.is_empty() && inner.height > 1 {
                super::super::render::put_text(
                    buffer,
                    inner.x,
                    inner.y + 1,
                    inner.width,
                    "Rule changed; Esc closes.",
                    muted,
                );
            }
        }
        Popup::Details {
            title,
            text,
            scroll,
        } => {
            if inner.height > 2 {
                super::super::render::put_text(
                    buffer,
                    inner.x,
                    inner.y,
                    inner.width,
                    title,
                    normal.add_modifier(Modifier::BOLD),
                );
            }
            if inner.height > 1 {
                let top = inner.y + u16::from(inner.height > 2);
                let available = inner.bottom().saturating_sub(1).saturating_sub(top);
                if let Some(lines) = message_lines(text, inner.width) {
                    let first = (*scroll).min(lines.len().saturating_sub(usize::from(available)));
                    for (offset, line) in lines
                        .iter()
                        .skip(first)
                        .take(usize::from(available))
                        .enumerate()
                    {
                        super::super::render::put_text(
                            buffer,
                            inner.x,
                            top + offset as u16,
                            inner.width,
                            line,
                            normal,
                        );
                    }
                } else if available > 0 {
                    super::super::render::put_text(
                        buffer,
                        inner.x,
                        top,
                        inner.width,
                        "Widen window",
                        muted,
                    );
                }
                let close = Rect::new(inner.x, inner.bottom() - 1, inner.width.min(7), 1);
                hits.close = close;
                modal_button(buffer, close, " Close ", true, palette);
                if inner.width > close.width {
                    super::super::render::put_text(
                        buffer,
                        close.right(),
                        close.y,
                        inner.width - close.width,
                        " ↑↓ scroll",
                        muted,
                    );
                }
            }
        }
        Popup::Confirm {
            title,
            selected,
            scroll,
            token,
            ..
        } => {
            if inner.height > 2 {
                super::super::render::put_text(
                    buffer,
                    inner.x,
                    inner.y,
                    inner.width,
                    ports.message.as_deref().unwrap_or(" Confirm"),
                    normal.add_modifier(Modifier::BOLD),
                );
            }
            let mut ready = false;
            if inner.height > 1 {
                let top = inner.y + u16::from(inner.height > 2);
                let available = inner.bottom().saturating_sub(1).saturating_sub(top);
                if let Some(lines) = message_lines(title, inner.width) {
                    let max_scroll = lines.len().saturating_sub(usize::from(available));
                    let first = (*scroll).min(max_scroll);
                    for (offset, line) in lines
                        .iter()
                        .skip(first)
                        .take(usize::from(available))
                        .enumerate()
                    {
                        super::super::render::put_text(
                            buffer,
                            inner.x,
                            top + offset as u16,
                            inner.width,
                            line,
                            normal,
                        );
                    }
                    ready = available > 0 && first == max_scroll;
                } else if available > 0 {
                    super::super::render::put_text(
                        buffer,
                        inner.x,
                        top,
                        inner.width,
                        "Widen window",
                        muted,
                    );
                }
            }
            if ready {
                hits.confirm_review = Some((*token, *scroll));
            }
            if inner.height > 1 && inner.width > 1 {
                let y = inner.bottom() - 1;
                let cancel_width = (inner.width / 2).min(8);
                let confirm_width = inner.width.saturating_sub(cancel_width).min(9);
                let cancel = Rect::new(inner.x, y, cancel_width, 1);
                let confirm = Rect::new(inner.right() - confirm_width, y, confirm_width, 1);
                modal_button(buffer, cancel, " Cancel ", *selected == 0, palette);
                hits.choices.push((cancel, 0));
                if confirm_width > 0 {
                    modal_button(
                        buffer,
                        confirm,
                        if ready { " Confirm " } else { " More ↓" },
                        *selected == 1,
                        palette,
                    );
                    hits.choices.push((confirm, if ready { 1 } else { 2 }));
                }
            }
        }
    }
    Some(Rendered { hits, cursor })
}
