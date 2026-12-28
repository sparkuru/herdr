use ratatui::layout::Rect;

pub(super) struct Gallery {
    pub(super) cards: Vec<(Rect, usize)>,
    pub(super) groups: Vec<GroupBoxInfo>,
    pub(super) preview: Rect,
    pub(super) controls_width: u16,
    pub(super) scroll: usize,
    pub(super) max_scroll: usize,
    pub(super) grid: Vec<Vec<usize>>,
}

#[derive(Clone)]
pub(super) struct GroupBoxInfo {
    pub(super) rect: Rect,
    pub(super) title: String,
    pub(super) top: bool,
    pub(super) bottom: bool,
}

#[derive(Clone, Copy)]
struct RowSpec {
    kind: RowKind,
}

#[derive(Clone, Copy)]
enum RowKind {
    Header {
        label: &'static str,
        count: usize,
    },
    Cards {
        start: usize,
        count: usize,
        cols: usize,
    },
}

struct GridLayout {
    order: Vec<usize>,
    rows: Vec<RowSpec>,
    card_h: u16,
}

const DARK_THEMES: &[usize] = &[0, 2, 3, 4, 5, 6, 7, 8, 9, 10];
const LIGHT_THEMES: &[usize] = &[11, 12, 13, 14, 15, 16, 17];
const SYSTEM_THEMES: &[usize] = &[1];

pub(super) fn layout(
    width: u16,
    height: u16,
    auto_mode: bool,
    cursor: usize,
    scroll: Option<usize>,
) -> Gallery {
    if width == 0 || height == 0 {
        return Gallery {
            cards: Vec::new(),
            groups: Vec::new(),
            preview: Rect::default(),
            controls_width: width,
            scroll: 0,
            max_scroll: 0,
            grid: Vec::new(),
        };
    }
    let control_rows = if auto_mode { 3u16 } else { 2u16 };
    let (preview, controls_width) = preview_layout(width, height);
    let mut list_area = list_area_rect(width, height, control_rows, controls_width);

    let grid = build_grid(controls_width, list_area.height);
    let total_h = total_height(&grid.rows, grid.card_h);
    let visible = list_area.height;
    let positions = card_row_positions(&grid);
    let max_scroll = max_scroll_rows(&positions, visible, total_h);
    let scroll = match scroll {
        Some(requested) => requested.min(max_scroll),
        None => {
            let target = grid_row_for_theme(&grid, cursor).unwrap_or(0);
            follow_scroll(&positions, target, visible, max_scroll)
        }
    };
    let scroll_lines = positions
        .get(scroll)
        .map(|pos| start_for(pos, visible))
        .unwrap_or(0);

    if max_scroll > 0 && preview.width == 0 && list_area.width > 1 {
        list_area.width -= 1;
    }

    let mut cards = Vec::new();
    let mut groups = Vec::new();
    let nav_grid = build_nav_grid(&grid);

    // Group border takes 1 col on each side for wide cards.
    let compact_cards = grid.card_h == 1;
    let group_inset: u16 = if !compact_cards && list_area.width >= 6 {
        1
    } else {
        0
    };

    let mut content_y: u16 = 0;
    let mut group: Option<(u16, String)> = None; // (start_content_y, title)

    let flush_group = |group: &mut Option<(u16, String)>,
                       group_end: u16,
                       groups: &mut Vec<GroupBoxInfo>,
                       list_area: Rect,
                       scroll_lines: u16| {
        let Some((group_start, title)) = group.take() else {
            return;
        };
        if group_end <= group_start || list_area.width == 0 || list_area.height == 0 {
            return;
        }
        let screen_top = list_area.y as i32 + group_start as i32 - scroll_lines as i32;
        let screen_bottom = list_area.y as i32 + group_end as i32 - scroll_lines as i32;
        let vis_top = screen_top.max(list_area.y as i32);
        let vis_bottom = screen_bottom.min(list_area.bottom() as i32);
        if vis_bottom <= vis_top {
            return;
        }
        let top = screen_top >= list_area.y as i32;
        let bottom = screen_bottom <= list_area.bottom() as i32;
        groups.push(GroupBoxInfo {
            rect: Rect::new(
                list_area.x,
                vis_top as u16,
                list_area.width,
                (vis_bottom - vis_top) as u16,
            ),
            title,
            top,
            bottom,
        });
    };

    for row in &grid.rows {
        let h = row_height(row.kind, grid.card_h);
        let screen_top = list_area.y as i32 + content_y as i32 - scroll_lines as i32;
        let screen_bottom = screen_top + h as i32;

        match row.kind {
            RowKind::Header { label, count } => {
                flush_group(&mut group, content_y, &mut groups, list_area, scroll_lines);
                let title = if label == "System" {
                    "System".to_string()
                } else {
                    format!("{label} · {count}")
                };
                group = Some((content_y, title));
                content_y = content_y.saturating_add(h);
                if compact_cards {
                    // Compact single-line cards: only the title line is used.
                    if let Some((group_start, title)) = group.take() {
                        let screen_top =
                            list_area.y as i32 + group_start as i32 - scroll_lines as i32;
                        let screen_bottom =
                            list_area.y as i32 + content_y as i32 - scroll_lines as i32;
                        let vis_top = screen_top.max(list_area.y as i32);
                        let vis_bottom = screen_bottom.min(list_area.bottom() as i32);
                        if vis_bottom > vis_top && screen_top >= list_area.y as i32 {
                            groups.push(GroupBoxInfo {
                                rect: Rect::new(
                                    list_area.x,
                                    vis_top as u16,
                                    list_area.width,
                                    (vis_bottom - vis_top) as u16,
                                ),
                                title,
                                top: true,
                                bottom: false,
                            });
                        }
                    }
                }
                continue;
            }
            RowKind::Cards { start, count, cols } => {
                let fully_above = screen_bottom <= list_area.y as i32;
                let fully_below = screen_top >= list_area.bottom() as i32;
                if fully_above || fully_below {
                    // Keep content_y advancing so group bounds remain correct.
                    content_y = content_y.saturating_add(h);
                    continue;
                }
                let draw_y = screen_top.max(list_area.y as i32) as u16;
                let visible_h =
                    (screen_bottom.min(list_area.bottom() as i32) - draw_y as i32).max(0) as u16;
                if visible_h == 0 {
                    content_y = content_y.saturating_add(h);
                    continue;
                }

                let inner_x = list_area.x.saturating_add(group_inset);
                let inner_right = list_area.right().saturating_sub(group_inset);
                let inner_w = inner_right.saturating_sub(inner_x);
                let gap = if cols > 1 { 1u16 } else { 0u16 };
                let total_gap = gap.saturating_mul(cols.saturating_sub(1) as u16);
                let usable = inner_w.saturating_sub(total_gap);
                let card_w = if cols == 0 { 0 } else { usable / cols as u16 };
                for i in 0..count {
                    let pos = start + i;
                    let Some(&theme_index) = grid.order.get(pos) else {
                        continue;
                    };
                    let x = inner_x
                        .saturating_add((i as u16).saturating_mul(card_w.saturating_add(gap)));
                    let w = if i + 1 == count {
                        let natural_end = x.saturating_add(card_w);
                        if count < cols {
                            natural_end.min(inner_right).saturating_sub(x)
                        } else {
                            inner_right.saturating_sub(x)
                        }
                    } else {
                        card_w
                    };
                    if w == 0 {
                        continue;
                    }
                    cards.push((Rect::new(x, draw_y, w, visible_h), theme_index));
                }
            }
        }
        content_y = content_y.saturating_add(h);
    }
    let group_end = content_y.min(total_h);
    flush_group(&mut group, group_end, &mut groups, list_area, scroll_lines);

    Gallery {
        cards,
        groups,
        preview,
        controls_width,
        scroll,
        max_scroll,
        grid: nav_grid,
    }
}

pub(super) fn content_size(popup: Rect) -> (u16, u16) {
    let inner = inner_rect(popup);
    if inner.width < 40 || inner.height < 12 {
        return (0, 0);
    }
    let compact = inner.width < 90 || inner.height < 24;
    let content = if compact {
        Rect::new(
            inner.x.saturating_add(1),
            inner.y + 4,
            inner.width.saturating_sub(2),
            inner.height.saturating_sub(7),
        )
    } else {
        let nav_w = 18u16.min(inner.width.saturating_sub(34));
        let nav_x = inner.x.saturating_add(1);
        Rect::new(
            nav_x.saturating_add(nav_w).saturating_add(2),
            inner.y + 3,
            inner.width.saturating_sub(nav_w.saturating_add(4)),
            inner.height.saturating_sub(6),
        )
    };
    (content.width, content.height)
}

pub(super) fn label(name: &str) -> &'static str {
    match name {
        "catppuccin" => "Catppuccin",
        "terminal" => "Terminal",
        "tokyo-night" => "Tokyo Night",
        "dracula" => "Dracula",
        "nord" => "Nord",
        "gruvbox" => "Gruvbox",
        "one-dark" => "One Dark",
        "solarized" => "Solarized",
        "kanagawa" => "Kanagawa",
        "rose-pine" => "Rose Pine",
        "vesper" => "Vesper",
        "catppuccin-latte" => "Catppuccin Latte",
        "tokyo-night-day" => "Tokyo Night Day",
        "gruvbox-light" => "Gruvbox Light",
        "one-light" => "One Light",
        "solarized-light" => "Solarized Light",
        "kanagawa-lotus" => "Kanagawa Lotus",
        "rose-pine-dawn" => "Rose Pine Dawn",
        _ => "Theme",
    }
}

pub(super) fn draw_scrollbar(
    buffer: &mut ratatui::buffer::Buffer,
    area: Rect,
    gallery: &Gallery,
    palette: &crate::app::state::Palette,
) {
    if gallery.max_scroll == 0 || area.width == 0 || area.height == 0 {
        return;
    }
    let list_top = gallery
        .cards
        .iter()
        .map(|(r, _)| r.y)
        .chain(gallery.groups.iter().map(|g| g.rect.y))
        .min()
        .unwrap_or(area.height);
    let list_h = area.height.saturating_sub(list_top);
    if list_h == 0 {
        return;
    }
    let x = if gallery.preview.width > 0 {
        area.x.saturating_add(gallery.controls_width)
    } else {
        area.x
            .saturating_add(gallery.controls_width.saturating_sub(1))
    };
    let y0 = area.y.saturating_add(list_top);
    let area_right = area.x.saturating_add(area.width);
    let area_bottom = area.y.saturating_add(area.height);
    if x >= area_right || y0 >= area_bottom {
        return;
    }

    let track = list_h;
    let total_rows = gallery.grid.len().max(1);
    let visible_rows = total_rows.saturating_sub(gallery.max_scroll).max(1);
    let thumb_h = ((track as usize * visible_rows) / total_rows)
        .max(1)
        .min(track as usize) as u16;
    let travel = track.saturating_sub(thumb_h);
    let thumb_top =
        (travel as usize * gallery.scroll.min(gallery.max_scroll) / gallery.max_scroll) as u16;

    let track_style = ratatui::style::Style::default().fg(palette.surface_dim);
    let thumb_style = ratatui::style::Style::default().fg(palette.overlay1);
    for i in 0..track {
        let y = y0.saturating_add(i);
        if y >= area_bottom {
            break;
        }
        let (symbol, style) = if i >= thumb_top && i < thumb_top.saturating_add(thumb_h) {
            ("┃", thumb_style)
        } else {
            ("│", track_style)
        };
        if let Some(cell) = buffer.cell_mut((x, y)) {
            cell.set_symbol(symbol);
            cell.set_style(style);
        }
    }
}
fn inner_rect(popup: Rect) -> Rect {
    if popup.width < 2 || popup.height < 2 {
        return Rect::default();
    }
    Rect::new(
        popup.x + 1,
        popup.y + 1,
        popup.width.saturating_sub(2),
        popup.height.saturating_sub(2),
    )
}

fn preview_layout(width: u16, height: u16) -> (Rect, u16) {
    let show_preview = width >= 68 && height >= 8;
    if !show_preview {
        return (Rect::default(), width);
    }
    let preview_w = if width >= 90 {
        30u16
    } else if width >= 78 {
        28u16
    } else {
        24u16
    };
    let preview_w = preview_w.min(width.saturating_sub(30));
    let gap = 1u16;
    let left_w = width.saturating_sub(preview_w.saturating_add(gap));
    if left_w < 26 {
        return (Rect::default(), width);
    }
    (Rect::new(left_w + gap, 0, preview_w, height), left_w)
}

fn list_area_rect(width: u16, height: u16, control_rows: u16, controls_width: u16) -> Rect {
    let y = control_rows.min(height);
    let h = height.saturating_sub(y);
    let w = controls_width.min(width);
    Rect::new(0, y, w, h)
}
fn build_grid(controls_width: u16, list_height: u16) -> GridLayout {
    let wide_cards = list_height >= 10 && controls_width >= 44;
    let card_h: u16 = if wide_cards { 4 } else { 1 };
    let cols = if controls_width >= 72 {
        3usize
    } else if controls_width >= 44 {
        2usize
    } else {
        1usize
    };

    let mut order: Vec<usize> = Vec::new();
    let mut rows: Vec<RowSpec> = Vec::new();

    push_group(&mut order, &mut rows, "Dark", DARK_THEMES, cols);
    push_group(&mut order, &mut rows, "Light", LIGHT_THEMES, cols);
    // System 单列独占一行，但宽度按正常列数计算，不拉伸。
    push_group(&mut order, &mut rows, "System", SYSTEM_THEMES, cols);

    GridLayout {
        order,
        rows,
        card_h,
    }
}

fn push_group(
    order: &mut Vec<usize>,
    rows: &mut Vec<RowSpec>,
    label: &'static str,
    themes: &[usize],
    cols: usize,
) {
    if themes.is_empty() {
        return;
    }
    rows.push(RowSpec {
        kind: RowKind::Header {
            label,
            count: themes.len(),
        },
    });
    let start = order.len();
    order.extend_from_slice(themes);
    let cols = cols.max(1);
    let mut i = 0usize;
    while i < themes.len() {
        let count = (themes.len() - i).min(cols);
        rows.push(RowSpec {
            kind: RowKind::Cards {
                start: start + i,
                count,
                cols,
            },
        });
        i += count;
    }
}

fn build_nav_grid(grid: &GridLayout) -> Vec<Vec<usize>> {
    let mut nav = Vec::new();
    for row in &grid.rows {
        if let RowKind::Cards { start, count, .. } = row.kind {
            let row_indices: Vec<usize> =
                grid.order.iter().skip(start).take(count).copied().collect();
            if !row_indices.is_empty() {
                nav.push(row_indices);
            }
        }
    }
    nav
}

fn row_height(kind: RowKind, card_h: u16) -> u16 {
    match kind {
        RowKind::Header { .. } => 1,
        RowKind::Cards { .. } => card_h,
    }
}

fn total_height(rows: &[RowSpec], card_h: u16) -> u16 {
    rows.iter().fold(0u16, |acc, row| {
        acc.saturating_add(row_height(row.kind, card_h))
    })
}
#[derive(Clone, Copy)]
struct CardRowPos {
    row_start: u16,
    row_end: u16,
    header_start: Option<u16>,
}

fn card_row_positions(grid: &GridLayout) -> Vec<CardRowPos> {
    let mut positions = Vec::new();
    let mut y: u16 = 0;
    let mut pending_header: Option<u16> = None;
    for row in &grid.rows {
        let h = row_height(row.kind, grid.card_h);
        match row.kind {
            RowKind::Header { .. } => {
                pending_header = Some(y);
                y = y.saturating_add(h);
            }
            RowKind::Cards { .. } => {
                let row_start = y;
                let row_end = y.saturating_add(h);
                positions.push(CardRowPos {
                    row_start,
                    row_end,
                    header_start: pending_header.take(),
                });
                y = row_end;
            }
        }
    }
    positions
}

fn start_for(pos: &CardRowPos, visible: u16) -> u16 {
    let Some(header_start) = pos.header_start else {
        return pos.row_start;
    };
    let card_h = pos.row_end.saturating_sub(pos.row_start);
    if visible <= card_h {
        // 极小高度只够卡片时直接从卡片开始，避免标题吞掉唯一可见行。
        return pos.row_start;
    }
    header_start
}

fn max_scroll_rows(positions: &[CardRowPos], visible: u16, total_h: u16) -> usize {
    if positions.is_empty() || visible == 0 || total_h <= visible {
        return 0;
    }
    let last = positions.len() - 1;
    for (i, pos) in positions.iter().enumerate() {
        let top = start_for(pos, visible);
        if top.saturating_add(visible) >= total_h {
            return i;
        }
    }
    last
}

fn follow_scroll(
    positions: &[CardRowPos],
    target: usize,
    visible: u16,
    max_scroll: usize,
) -> usize {
    if positions.is_empty() || visible == 0 {
        return 0;
    }
    let target = target.min(positions.len() - 1);
    let target_pos = positions[target];
    let limit = max_scroll.min(positions.len() - 1);
    for (s, pos) in positions.iter().enumerate().take(limit + 1) {
        let top = start_for(pos, visible);
        let bottom = top.saturating_add(visible);
        if target_pos.row_start >= top && target_pos.row_end <= bottom {
            return s;
        }
    }
    let mut best = 0usize;
    for (s, pos) in positions.iter().enumerate().take(limit + 1) {
        let top = start_for(pos, visible);
        if target_pos.row_start >= top {
            best = s;
        } else {
            break;
        }
    }
    best
}

fn grid_row_for_theme(grid: &GridLayout, cursor: usize) -> Option<usize> {
    let mut card_row = 0usize;
    for row in &grid.rows {
        if let RowKind::Cards { start, count, .. } = row.kind {
            if grid
                .order
                .iter()
                .skip(start)
                .take(count)
                .any(|&theme_index| theme_index == cursor)
            {
                return Some(card_row);
            }
            card_row += 1;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: u16, y: u16, w: u16, h: u16) -> Rect {
        Rect::new(x, y, w, h)
    }

    #[test]
    fn tiny_height_starts_at_card_not_header() {
        // 64x4, auto => 3 control rows, 1 list row; only card fits.
        let g = layout(64, 4, true, 0, Some(0));
        assert!(
            g.groups.is_empty(),
            "header should be skipped when only card fits: {}",
            g.groups.len()
        );
        assert!(g.cards.iter().any(|(_, idx)| *idx == 0));
    }

    #[test]
    fn scroll_zero_keeps_first_dark_header() {
        let g = layout(64, 8, true, 0, Some(0));
        assert!(
            g.groups
                .iter()
                .any(|group| { group.title == "Dark · 10" && group.top && group.rect.y == 3 }),
            "Dark title line must be visible below controls when scroll=0: {:?}",
            g.groups
                .iter()
                .map(|g| (g.title.as_str(), g.top, g.bottom, g.rect))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn content_size_matches_settings_overlay_geometry() {
        // wide inner 108x30 => compact false (width>=90), nav_w 18, content 86x24
        let popup = rect(0, 0, 110, 32);
        assert_eq!(content_size(popup), (86, 24));
        // compact inner 66x15 => content 64x8
        let popup = rect(0, 0, 68, 17);
        assert_eq!(content_size(popup), (64, 8));
    }

    #[test]
    fn wide_layout_has_preview_and_four_row_cards() {
        let g = layout(86, 24, true, 0, Some(0));
        assert!(
            g.preview.width >= 28,
            "preview should be ~30 cols: {:?}",
            g.preview
        );
        assert!(g.controls_width >= 50);
        let max_h = g.cards.iter().map(|(r, _)| r.height).max().unwrap_or(0);
        assert!(max_h >= 4, "wide cards should be >=4 rows high: {}", max_h);
        // no stretched orphan: Light has 7 items / 2 cols => last row 1 card
        let g = layout(86, 24, true, 17, None);
        let light_orphan = g
            .cards
            .iter()
            .find(|(_, idx)| *idx == 17)
            .expect("light orphan visible");
        let full_row = g
            .cards
            .iter()
            .find(|(_, idx)| *idx == 11)
            .expect("light full row visible");
        assert_eq!(light_orphan.0.width, full_row.0.width);
    }

    #[test]
    fn compact_64x8_shows_controls_and_cursor() {
        let (w, h) = (64u16, 8u16);
        // auto => 3 control rows + 5 list rows
        for cursor in 0..18usize {
            let g = layout(w, h, true, cursor, None);
            let card = g
                .cards
                .iter()
                .find(|(_, idx)| *idx == cursor)
                .unwrap_or_else(|| {
                    panic!("cursor {cursor} missing from visible cards: {:?}", g.cards)
                });
            assert!(card.0.y >= 3, "cards must be below controls");
            assert!(
                card.0.bottom() <= h,
                "cursor {cursor} not visible: {:?}",
                card.0
            );
        }
    }

    #[test]
    fn last_card_is_scrollable_and_visible() {
        let g = layout(64, 8, true, 1, None); // terminal is last (System group)
        assert!(
            g.cards.iter().any(|(_, idx)| *idx == 1),
            "terminal card should be visible: {:?}",
            g.cards
        );
        assert!(g.scroll > 0, "scroll should move to last group");
        let g_last = layout(64, 8, true, 1, Some(g.max_scroll));
        assert!(g_last.cards.iter().any(|(_, idx)| *idx == 1));
    }

    #[test]
    fn system_card_is_single_not_stretched() {
        // System (Terminal) is last group; scroll to it.
        let g = layout(86, 24, false, 1, None);
        let terminal = g
            .cards
            .iter()
            .find(|(_, idx)| *idx == 1)
            .expect("terminal card visible");
        let dark = g.cards.iter().find(|(_, idx)| *idx == 0);
        assert!(
            terminal.0.width < g.controls_width,
            "system card must not stretch: {:?}",
            terminal.0
        );
        if let Some(dark) = dark {
            assert_eq!(terminal.0.width, dark.0.width);
        }
    }

    #[test]
    fn grid_contains_all_theme_rows() {
        let g = layout(86, 24, true, 0, Some(0));
        let flat: Vec<usize> = g.grid.iter().flatten().copied().collect();
        let mut expected = DARK_THEMES.to_vec();
        expected.extend_from_slice(LIGHT_THEMES);
        expected.extend_from_slice(SYSTEM_THEMES);
        assert_eq!(flat, expected);
    }

    #[test]
    fn cursor_visible_at_common_sizes() {
        for (w, h, auto_mode) in [
            (86u16, 24u16, true),
            (64u16, 8u16, true),
            (64u16, 8u16, false),
            (72u16, 18u16, true),
        ] {
            for cursor in 0..18usize {
                let g = layout(w, h, auto_mode, cursor, None);
                assert!(
                    g.cards.iter().any(|(_, idx)| *idx == cursor),
                    "cursor {cursor} missing at {w}x{h} auto={auto_mode}"
                );
            }
        }
    }
}
