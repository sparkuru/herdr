//! Centered Ports editor. Painting and input targets share the same rows.
use super::*;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

enum Row {
    Intro,
    Gap,
    Field(usize),
    Help(&'static str),
    Host(String, bool),
    NoHosts,
    IdentityTarget(String),
    Hint(&'static str),
    RouteCaption(u16),
    RoutePair(String, String, u16),
    RouteLabel(&'static str, bool),
    RouteText(String, bool),
    Advanced,
    Error(String),
}

fn wrapped(text: &str, width: u16, limit: usize) -> Option<Vec<String>> {
    if width == 0 {
        return None;
    }
    let mut lines = Vec::new();
    let mut line = String::new();
    let mut used = 0;
    for grapheme in text.graphemes(true) {
        let cells = UnicodeWidthStr::width(grapheme);
        if cells > usize::from(width) {
            return None;
        }
        if used + cells > usize::from(width) {
            if lines.len() >= limit {
                return None;
            }
            lines.push(std::mem::take(&mut line));
            used = 0;
        }
        line.push_str(grapheme);
        used += cells;
    }
    if !line.is_empty() {
        lines.push(line);
    }
    (lines.len() <= limit).then_some(lines)
}

// Never put credentials, paths or ambiguous authorities into the route preview.
fn safe_ssh_uri(target: &str) -> bool {
    let Some(authority) = target.strip_prefix("ssh://") else {
        return false;
    };
    if !authority.chars().all(|ch| {
        ch.is_alphanumeric() || matches!(ch, '-' | '_' | '.' | '@' | ':' | '+' | '[' | ']')
    }) {
        return false;
    }
    let host = match authority.split_once('@') {
        Some((user, host)) if !user.is_empty() && !user.contains(':') && !host.contains('@') => {
            host
        }
        Some(_) => return false,
        None => authority,
    };
    if let Some(bracketed) = host.strip_prefix('[') {
        let Some((address, suffix)) = bracketed.split_once(']') else {
            return false;
        };
        return address.parse::<std::net::Ipv6Addr>().is_ok()
            && (suffix.is_empty()
                || suffix
                    .strip_prefix(':')
                    .is_some_and(|port| Ports::port(port).is_some()));
    }
    if host.contains(['[', ']']) {
        return false;
    }
    match host.split_once(':') {
        Some((name, port)) => !name.is_empty() && Ports::port(port).is_some(),
        None => !host.is_empty(),
    }
}

pub(super) fn safe_target(target: &str) -> bool {
    if target.starts_with('-')
        || target
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return false;
    }
    if target.starts_with("ssh://") {
        safe_ssh_uri(target)
    } else {
        !target.contains("://")
            && !target
                .rsplit_once('@')
                .is_some_and(|(user, _)| user.contains(':') || user.contains('%'))
    }
}

// The boolean says whether the complete route can be reviewed. Missing or
// invalid ports can still be submitted to show their normal field validation.
fn route_hint(message: &'static str) -> Vec<Row> {
    vec![Row::Hint(message)]
}

fn route_rows(ports: &Ports, width: u16) -> (Vec<Row>, bool) {
    let target = ports.target.as_str().trim();
    if target.is_empty() || ports.remote.is_empty() {
        return (Vec::new(), true);
    }
    let Some(remote) = Ports::port(ports.remote.as_str()) else {
        return (route_hint("Check remote port."), true);
    };
    let local = if ports.local.is_empty() {
        Some(remote)
    } else {
        Ports::port(ports.local.as_str())
    };
    let Some(local) = local else {
        return (route_hint("Check local port."), true);
    };
    let uri = target.starts_with("ssh://");
    if !safe_target(target) {
        return (route_hint("Check SSH host."), true);
    }
    if width < 8 {
        return (route_hint("Widen to review."), false);
    }
    let local_label = if width >= 13 {
        "This computer"
    } else {
        "Local"
    };
    let remote_label = if width >= 15 {
        "→ Remote server"
    } else {
        "→ Remote"
    };
    let local = format!("127.0.0.1:{local}");
    if uri {
        // Keep the SSH connection port in the URI and the forwarded service
        // port on its own line, so neither can be mistaken for the other.
        let service = format!("service port {remote}");
        let Some(left) = wrapped(&local, width, 5) else {
            return (route_hint("Widen to review."), false);
        };
        let Some(destination) = wrapped(target, width, 5) else {
            return (route_hint("Widen to review."), false);
        };
        let service_lines = if UnicodeWidthStr::width(service.as_str()) <= usize::from(width) {
            vec![service]
        } else {
            let port = format!("port {remote}");
            if UnicodeWidthStr::width(port.as_str()) <= usize::from(width) {
                vec!["service".to_owned(), port]
            } else {
                vec!["service".to_owned(), "port".to_owned(), remote.to_string()]
            }
        };
        let mut rows = vec![Row::RouteLabel(local_label, true)];
        rows.extend(left.into_iter().map(|text| Row::RouteText(text, true)));
        rows.push(Row::RouteLabel(remote_label, false));
        rows.extend(
            destination
                .into_iter()
                .map(|text| Row::RouteText(text, false)),
        );
        rows.extend(
            service_lines
                .into_iter()
                .map(|text| Row::RouteText(text, false)),
        );
        return (rows, true);
    }
    let remote = if target.contains(':') && !(target.starts_with('[') && target.ends_with(']')) {
        format!("[{target}]:{remote}")
    } else {
        format!("{target}:{remote}")
    };
    let split = width / 2;
    if split >= 15
        && UnicodeWidthStr::width(local.as_str()) <= usize::from(split.saturating_sub(3))
        && UnicodeWidthStr::width(remote.as_str()) <= usize::from(width - split)
    {
        return (
            vec![
                Row::RouteCaption(split),
                Row::RoutePair(local, remote, split),
            ],
            true,
        );
    }
    let Some(left) = wrapped(&local, width, 5) else {
        return (route_hint("Widen to review."), false);
    };
    let Some(right) = wrapped(&remote, width, 5) else {
        return (route_hint("Widen to review."), false);
    };
    let mut rows = vec![Row::RouteLabel(local_label, true)];
    rows.extend(left.into_iter().map(|text| Row::RouteText(text, true)));
    rows.push(Row::RouteLabel(remote_label, false));
    rows.extend(right.into_iter().map(|text| Row::RouteText(text, false)));
    (rows, true)
}

fn push_error(rows: &mut Vec<Row>, ports: &Ports, field: Option<usize>, width: u16) {
    if ports.form_error_field != field {
        return;
    }
    if let Some(message) = ports.form_message.as_deref() {
        if let Some(lines) = super::view::message_lines(message, width) {
            rows.extend(lines.into_iter().take(4).map(Row::Error));
        }
    }
}

fn body_rows(ports: &Ports, width: u16) -> (Vec<Row>, bool) {
    let Some(Popup::Form(mode)) = ports.popup.as_ref() else {
        return (Vec::new(), false);
    };
    let identity_only = matches!(mode, FormMode::Start(_, _) | FormMode::BatchIdentity(_));
    let mut rows = vec![Row::Intro, Row::Gap];
    if identity_only {
        let rule = match mode {
            FormMode::Start(rule, _) | FormMode::BatchIdentity(rule) => rule,
            _ => unreachable!(),
        };
        let target = if safe_target(&rule.target) {
            format!(
                "{} · remote {} · local {}",
                rule.target, rule.remote, rule.local
            )
        } else {
            "Invalid SSH target".to_owned()
        };
        let Some(lines) = wrapped(&target, width, 5) else {
            rows.push(Row::Hint("Widen the window to review the target."));
            rows.push(Row::Field(3));
            return (rows, false);
        };
        rows.extend(lines.into_iter().map(Row::IdentityTarget));
        rows.push(Row::Field(3));
        push_error(&mut rows, ports, Some(3), width);
        rows.push(Row::Help("Path to the SSH identity file for this forward."));
        push_error(&mut rows, ports, None, width);
        return (rows, true);
    }
    for index in 0..3 {
        rows.push(Row::Field(index));
        push_error(&mut rows, ports, Some(index), width);
        if index == 0 && ports.host_picker {
            let hosts = ports.host_candidates();
            if hosts.is_empty() {
                rows.push(Row::NoHosts);
            } else {
                let selected = ports.host_choice.min(hosts.len() - 1);
                for (choice, host) in hosts
                    .into_iter()
                    .enumerate()
                    .skip(selected.saturating_sub(2))
                    .take(3)
                {
                    rows.push(Row::Host(host, choice == selected));
                }
            }
        }
        if index < 2 {
            rows.push(Row::Gap);
        }
    }
    push_error(&mut rows, ports, None, width);
    let (route, reviewable) = route_rows(ports, width);
    rows.push(Row::Gap);
    if !route.is_empty() {
        rows.extend(route);
        rows.push(Row::Gap);
    }
    rows.push(Row::Advanced);
    if ports.advanced {
        rows.push(Row::Field(3));
        push_error(&mut rows, ports, Some(3), width);
        rows.push(Row::Help("Optional SSH identity file for this host."));
    }
    (rows, reviewable)
}

pub(super) fn height(ports: &Ports, outer_width: u16) -> u16 {
    let inner_width = outer_width.saturating_sub(2);
    let inset = u16::from(inner_width >= 8);
    let width = inner_width.saturating_sub(inset * 2);
    let (rows, _) = body_rows(ports, width);
    // Border, title, footer and one breathing row above the buttons.
    u16::try_from(rows.len())
        .unwrap_or(u16::MAX)
        .saturating_add(5)
}

struct BodyLayout {
    rows: Vec<Row>,
    first: usize,
    last: usize,
    ready: bool,
}

fn body_layout(ports: &Ports, width: u16, height: u16) -> BodyLayout {
    let (mut rows, reviewable) = body_rows(ports, width);
    while rows.len() > usize::from(height) {
        let removable = rows
            .iter()
            .position(|row| matches!(row, Row::Gap))
            .or_else(|| rows.iter().position(|row| matches!(row, Row::Intro)))
            .or_else(|| rows.iter().position(|row| matches!(row, Row::Help(_))));
        let Some(index) = removable else {
            break;
        };
        rows.remove(index);
    }
    let focus = rows
        .iter()
        .position(|row| match row {
            Row::Field(index) => !ports.host_picker && *index == ports.focus,
            Row::Host(_, selected) => ports.host_picker && *selected,
            Row::NoHosts => ports.host_picker,
            Row::Advanced => ports.focus == 5,
            _ => false,
        })
        .unwrap_or(0);
    // Keep a field's error on screen with that field in a short terminal.
    let focus_end = if ports.form_error_field == Some(ports.focus)
        && matches!(rows.get(focus + 1), Some(Row::Error(_)))
    {
        focus + 2
    } else {
        focus + 1
    };
    let count = usize::from(height);
    let first = focus_end
        .saturating_sub(count)
        .min(rows.len().saturating_sub(count));
    let last = (first + count).min(rows.len());
    let visible = &rows[first..last];
    let route = |row: &&Row| {
        matches!(
            row,
            Row::Hint(_)
                | Row::RouteCaption(_)
                | Row::RoutePair(_, _, _)
                | Row::RouteLabel(_, _)
                | Row::RouteText(_, _)
        )
    };
    let field_visible = |field| {
        visible
            .iter()
            .any(|row| matches!(row, Row::Field(index) if *index == field))
    };
    let identity_only = matches!(
        ports.popup,
        Some(Popup::Form(
            FormMode::Start(_, _) | FormMode::BatchIdentity(_)
        ))
    );
    let ready = if identity_only {
        reviewable
            && field_visible(3)
            && rows
                .iter()
                .filter(|row| matches!(row, Row::IdentityTarget(_)))
                .count()
                == visible
                    .iter()
                    .filter(|row| matches!(row, Row::IdentityTarget(_)))
                    .count()
    } else {
        reviewable
            && (0..3).all(field_visible)
            && rows.iter().filter(route).count() == visible.iter().filter(route).count()
            && (!ports.advanced || field_visible(3))
    };
    BodyLayout {
        rows,
        first,
        last,
        ready,
    }
}

pub(super) fn reviewable(ports: &Ports, area: Rect) -> bool {
    if area.width < 4 || area.height < 4 {
        return false;
    }
    let inner_width = area.width - 2;
    let inset = u16::from(inner_width >= 8);
    let width = inner_width.saturating_sub(inset * 2);
    width > 0 && body_layout(ports, width, area.height - 4).ready
}

pub(super) fn render(
    buffer: &mut Buffer,
    area: Rect,
    ports: &Ports,
    palette: &Palette,
    hits: &mut Hits,
) -> Option<crate::protocol::CursorState> {
    if area.is_empty() {
        return None;
    }
    let Some(Popup::Form(mode)) = ports.popup.as_ref() else {
        return None;
    };
    hits.form_serial = Some(ports.form_serial);
    hits.form_snapshot = Some(ports.form_snapshot());
    let identity_only = matches!(mode, FormMode::Start(_, _) | FormMode::BatchIdentity(_));
    let normal = Style::default().fg(palette.text).bg(palette.panel_bg);
    let muted = Style::default().fg(palette.subtext0).bg(palette.panel_bg);
    let accent = Style::default().fg(palette.accent).bg(palette.panel_bg);
    let local_style = Style::default().fg(palette.teal).bg(palette.panel_bg);
    let remote_style = Style::default().fg(palette.blue).bg(palette.panel_bg);
    let title = match mode {
        FormMode::Add => "Forward a Port",
        FormMode::Edit(_) => "Edit Forward",
        FormMode::Start(_, _) | FormMode::BatchIdentity(_) => "SSH Identity",
    };
    let inset = u16::from(area.width >= 8);
    let left = area.x + inset;
    let width = area.width.saturating_sub(inset * 2);
    let close = Rect::new(area.right().saturating_sub(1 + inset), area.y, 1, 1);
    hits.dismiss = close;
    super::super::render::put_text(
        buffer,
        left,
        area.y,
        width.saturating_sub(2),
        title,
        accent.add_modifier(Modifier::BOLD),
    );
    let close_style = if ports.pointer.is_some_and(|point| contains(close, point)) {
        accent.bg(palette.active_row_bg)
    } else {
        accent
    };
    super::super::render::put_text(buffer, close.x, close.y, close.width, "x", close_style);
    if area.height < 2 || width == 0 {
        return None;
    }

    let footer_y = area.bottom() - 1;
    let body = Rect::new(left, area.y + 1, width, area.height.saturating_sub(2));
    let layout = body_layout(ports, body.width, body.height);
    hits.form_ready = layout.ready;
    let visible = &layout.rows[layout.first..layout.last];
    let mut cursor = None;
    for (offset, row) in visible.iter().enumerate() {
        let rect = Rect::new(body.x, body.y + offset as u16, body.width, 1);
        match row {
            Row::Intro => super::super::render::put_text(
                buffer,
                rect.x,
                rect.y,
                rect.width,
                if identity_only {
                    "Choose the SSH key for this forward."
                } else {
                    "Make a remote service available on this computer."
                },
                muted,
            ),
            Row::Gap => {}
            Row::Field(index) => {
                let (label, short, editor) = match *index {
                    0 => ("SSH host", "Host", &ports.target),
                    1 => ("Remote port", "Remote", &ports.remote),
                    2 => ("Local port", "Local", &ports.local),
                    _ => ("Identity", "Key", &ports.identity),
                };
                let label_width = if rect.width >= 26 {
                    15
                } else if rect.width >= 16 {
                    9
                } else {
                    2
                }
                .min(rect.width);
                let selected = ports.focus == *index && !ports.host_picker;
                let style = if selected {
                    Style::default()
                        .fg(palette.accent_foreground())
                        .bg(palette.accent)
                } else {
                    Style::default().fg(palette.text).bg(palette.surface0)
                };
                let label = if label_width >= 15 {
                    label
                } else if label_width >= 9 {
                    short
                } else {
                    &label[..1]
                };
                super::super::render::put_text(
                    buffer,
                    rect.x,
                    rect.y,
                    label_width,
                    label,
                    normal.add_modifier(Modifier::BOLD),
                );
                let picker_width = u16::from(*index == 0 && rect.width > label_width + 1);
                let field = Rect::new(
                    rect.x + label_width,
                    rect.y,
                    rect.width.saturating_sub(label_width + picker_width),
                    1,
                );
                buffer.set_style(field, style);
                hits.field_rows[*index] = rect;
                hits.fields[*index] = field;
                let field_cursor = super::super::text_editor::render(buffer, field, editor, style);
                if selected {
                    cursor = field_cursor;
                }
                if editor.is_empty() && *index < 3 {
                    let placeholder = match *index {
                        0 => "SSH alias or hostname",
                        1 => "e.g. 3000",
                        _ => "Same as remote",
                    };
                    super::super::render::put_text(
                        buffer,
                        field.x,
                        field.y,
                        field.width,
                        placeholder,
                        style.add_modifier(Modifier::ITALIC),
                    );
                }
                if picker_width > 0 {
                    let picker = Rect::new(rect.right() - 1, rect.y, 1, 1);
                    hits.host_picker = picker;
                    super::super::render::put_text(buffer, picker.x, picker.y, 1, "▾", style);
                }
            }
            Row::Help(text) => {
                let inset = rect.width.min(2);
                super::super::render::put_text(
                    buffer,
                    rect.x.saturating_add(inset),
                    rect.y,
                    rect.width.saturating_sub(inset),
                    text,
                    muted,
                )
            }
            Row::Host(host, selected) => {
                let style = if *selected {
                    Style::default()
                        .fg(palette.accent_foreground())
                        .bg(palette.accent)
                } else {
                    normal.bg(palette.surface0)
                };
                buffer.set_style(rect, style);
                super::super::render::put_text(buffer, rect.x, rect.y, rect.width, host, style);
                hits.host_choices.push((rect, host.clone()));
            }
            Row::NoHosts => super::super::render::put_text(
                buffer,
                rect.x,
                rect.y,
                rect.width,
                "No saved hosts",
                muted,
            ),
            Row::IdentityTarget(text) => super::super::render::put_text(
                buffer,
                rect.x,
                rect.y,
                rect.width,
                text,
                remote_style,
            ),
            Row::Hint(text) => {
                super::super::render::put_text(buffer, rect.x, rect.y, rect.width, text, muted)
            }
            Row::RouteCaption(split) => {
                super::super::render::put_text(
                    buffer,
                    rect.x,
                    rect.y,
                    *split,
                    "This computer",
                    local_style.add_modifier(Modifier::BOLD),
                );
                super::super::render::put_text(
                    buffer,
                    rect.x + *split,
                    rect.y,
                    rect.width - *split,
                    "Remote server",
                    remote_style.add_modifier(Modifier::BOLD),
                );
            }
            Row::RoutePair(local, remote, split) => {
                super::super::render::put_text(
                    buffer,
                    rect.x,
                    rect.y,
                    split.saturating_sub(3),
                    local,
                    local_style,
                );
                super::super::render::put_text(buffer, rect.x + *split - 2, rect.y, 1, "→", accent);
                super::super::render::put_text(
                    buffer,
                    rect.x + *split,
                    rect.y,
                    rect.width - *split,
                    remote,
                    remote_style,
                );
            }
            Row::RouteLabel(text, local) => super::super::render::put_text(
                buffer,
                rect.x,
                rect.y,
                rect.width,
                text,
                (if *local { local_style } else { remote_style }).add_modifier(Modifier::BOLD),
            ),
            Row::RouteText(text, local) => super::super::render::put_text(
                buffer,
                rect.x,
                rect.y,
                rect.width,
                text,
                if *local { local_style } else { remote_style },
            ),
            Row::Advanced => {
                hits.advanced = rect;
                let style = if ports.focus == 5 {
                    normal.bg(palette.active_row_bg)
                } else {
                    normal
                };
                buffer.set_style(rect, style);
                super::super::render::put_text(
                    buffer,
                    rect.x,
                    rect.y,
                    rect.width,
                    if ports.advanced {
                        "▾ Advanced"
                    } else {
                        "▸ Advanced"
                    },
                    style.add_modifier(Modifier::BOLD),
                );
            }
            Row::Error(text) => super::super::render::put_text(
                buffer,
                rect.x,
                rect.y,
                rect.width,
                text,
                normal.fg(palette.red),
            ),
        }
    }
    if width >= 4 {
        let (label, action_width) = if matches!(mode, FormMode::Edit(_)) {
            (" Save ", 6)
        } else if identity_only {
            (" Continue ", 10)
        } else {
            (" Forward ", 9)
        };
        let action_width = action_width.min(width.saturating_sub(1));
        let cancel_width = width.saturating_sub(action_width + 1).min(8);
        let action = Rect::new(left + width - action_width, footer_y, action_width, 1);
        let cancel = Rect::new(
            action
                .x
                .saturating_sub(cancel_width + u16::from(cancel_width > 0)),
            footer_y,
            cancel_width,
            1,
        );
        if !hits.form_ready {
            super::super::render::put_text(
                buffer,
                left,
                footer_y,
                cancel.x.saturating_sub(left),
                "Resize to review",
                muted,
            );
        }
        if cancel_width > 0 {
            hits.close = cancel;
            super::view::modal_button(buffer, cancel, " Cancel ", ports.focus == 4, palette);
        }
        if hits.form_ready {
            hits.start = action;
            super::view::modal_button(buffer, action, label, true, palette);
            if ports.focus == 6 {
                buffer.set_style(action, Style::default().add_modifier(Modifier::UNDERLINED));
            }
        } else {
            super::super::render::put_text(buffer, action.x, action.y, action.width, label, muted);
        }
    }
    cursor
}
