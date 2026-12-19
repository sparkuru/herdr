//! Two vertical samples per terminal cell. Render only on a reader cache miss.
use super::{Buffer, HostCellSize, PreviewImage, Rect};
use ratatui::style::Color;

pub(super) fn draw(
    buffer: &mut Buffer,
    area: Rect,
    image: &PreviewImage,
    cell: HostCellSize,
    background: Color,
) {
    let (width, height, pixels) = image.rgba();
    let ratio = (f64::from(width) * f64::from(cell.height_px))
        / (f64::from(height) * f64::from(cell.width_px));
    let cols = ((f64::from(area.height) * ratio).round() as u16).clamp(1, area.width);
    let rows = ((f64::from(area.width) / ratio).round() as u16).clamp(1, area.height);
    let left = area.x + (area.width - cols) / 2;
    let top = area.y + (area.height - rows) / 2;
    let dx = f64::from(width) / f64::from(cols);
    let dy = f64::from(height) / (2.0 * f64::from(rows));
    // A fixed sampling budget keeps window resizing independent of source size.
    let nx = (dx.ceil() as u32).min(4);
    let ny = (dy.ceil() as u32).min(4);
    let sample = |x: u16, y: u32| {
        let mut rgb = [0u32; 3];
        let mut alpha = 0;
        for j in 0..ny {
            let sy = ((f64::from(y) + (f64::from(j) + 0.5) / f64::from(ny)) * dy) as usize;
            for i in 0..nx {
                let sx = ((f64::from(x) + (f64::from(i) + 0.5) / f64::from(nx)) * dx) as usize;
                let start = (sy * width as usize + sx) * 4;
                let a = u32::from(pixels[start + 3]);
                alpha += a;
                for k in 0..3 {
                    rgb[k] += u32::from(pixels[start + k]) * a;
                }
            }
        }
        if alpha == 0 {
            return None;
        }
        let total = nx * ny * 255;
        let channels = match background {
            Color::Rgb(r, g, b) => [r, g, b],
            _ => [0; 3],
        };
        let [r, g, b] = std::array::from_fn(|k| {
            ((rgb[k] + u32::from(channels[k]) * (total - alpha) + total / 2) / total) as u8
        });
        Some(Color::Rgb(r, g, b))
    };
    for y in 0..rows {
        for x in 0..cols {
            let upper = sample(x, 2 * u32::from(y));
            let lower = sample(x, 2 * u32::from(y) + 1);
            // Keep an unknown terminal background intact for transparent halves.
            let (symbol, fg, bg) = match (upper, lower) {
                (Some(fg), bottom) => ("▀", fg, bottom.unwrap_or(background)),
                (None, Some(fg)) => ("▄", fg, background),
                (None, None) => continue,
            };
            buffer[(left + x, top + y)]
                .set_symbol(symbol)
                .set_fg(fg)
                .set_bg(bg);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_preview_thumbnail_centers_and_composites_both_halves() {
        let area = Rect::new(2, 1, 4, 1);
        let image = PreviewImage::new(
            2,
            2,
            vec![
                255, 0, 0, 255, 255, 255, 255, 0, 0, 0, 255, 128, 0, 255, 0, 255,
            ],
        );
        let mut buffer = Buffer::empty(area);
        let cell = HostCellSize {
            width_px: 8,
            height_px: 16,
        };
        let bg = Color::Rgb(10, 20, 25);
        draw(&mut buffer, area, &image, cell, bg);
        assert_eq!(buffer[(2, 1)].symbol(), " ");
        assert_eq!(buffer[(3, 1)].symbol(), "▀");
        assert_eq!(buffer[(3, 1)].fg, Color::Rgb(255, 0, 0));
        assert_eq!(buffer[(3, 1)].bg, Color::Rgb(5, 10, 140));
        assert_eq!(buffer[(4, 1)].symbol(), "▄");
        assert_eq!(buffer[(4, 1)].fg, Color::Rgb(0, 255, 0));
        assert_eq!(buffer[(4, 1)].bg, bg);
        assert_eq!(buffer[(5, 1)].symbol(), " ");
    }
}
