use super::{display_width, put_text, Palette};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;

pub(super) struct GroupBox;

impl GroupBox {
    pub(super) fn draw(buffer: &mut Buffer, area: Rect, title: &str, palette: &Palette) -> Rect {
        if area.width < 3 || area.height < 3 {
            return area;
        }
        Self::clipped(buffer, area, title, palette, true, true);
        Rect::new(
            area.x.saturating_add(1),
            area.y.saturating_add(1),
            area.width.saturating_sub(2),
            area.height.saturating_sub(2),
        )
    }

    pub(super) fn clipped(
        buffer: &mut Buffer,
        area: Rect,
        title: &str,
        palette: &Palette,
        top: bool,
        bottom: bool,
    ) {
        if area.width == 0 || area.height == 0 {
            return;
        }

        let border = Style::default().fg(palette.overlay0).bg(palette.panel_bg);
        let title_style = Style::default().fg(palette.accent).bg(palette.panel_bg);

        let right = area.right().saturating_sub(1);
        let bottom_y = area.bottom().saturating_sub(1);

        for y in area.y..area.bottom() {
            let is_top = top && y == area.y;
            let is_bottom = bottom && y == bottom_y;
            if is_top {
                draw_horizontal(buffer, area, y, true, title, border, title_style);
                continue;
            }
            if is_bottom {
                draw_horizontal(buffer, area, y, false, "", border, title_style);
                continue;
            }
            // Vertical edges extend on rows without a drawn horizontal edge.
            set_cell(buffer, area.x, y, "│", border);
            if area.width > 1 {
                set_cell(buffer, right, y, "│", border);
            }
        }
    }
}

fn draw_horizontal(
    buffer: &mut Buffer,
    area: Rect,
    y: u16,
    is_top: bool,
    title: &str,
    border: Style,
    title_style: Style,
) {
    let right = area.right().saturating_sub(1);
    let (left_corner, right_corner) = if is_top {
        ("╭", "╮")
    } else {
        ("╰", "╯")
    };
    for x in area.x..area.right() {
        let sym = if x == area.x {
            left_corner
        } else if area.width > 1 && x == right {
            right_corner
        } else {
            "─"
        };
        set_cell(buffer, x, y, sym, border);
    }

    if !is_top {
        return;
    }

    let label = format!("[ {title} ]");
    let label_w = display_width(&label);
    if area.width <= 2 {
        return;
    }
    // Keep corners intact.
    let inner_left = area.x.saturating_add(1);
    let inner_w = area.width.saturating_sub(2);
    let (text_x, avail) = if label_w >= inner_w {
        (inner_left, inner_w)
    } else {
        let offset = inner_w.saturating_sub(label_w) / 2;
        (
            inner_left.saturating_add(offset),
            inner_w.saturating_sub(offset),
        )
    };
    if avail == 0 {
        return;
    }
    put_text(buffer, text_x, y, avail, &label, title_style);
}

fn set_cell(buffer: &mut Buffer, x: u16, y: u16, symbol: &str, style: Style) {
    if let Some(cell) = buffer.cell_mut((x, y)) {
        cell.set_symbol(symbol);
        cell.set_style(style);
    }
}
