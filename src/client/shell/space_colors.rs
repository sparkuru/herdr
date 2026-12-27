use ratatui::{buffer::Buffer, layout::Rect, style::Color};

use super::{ClientEndpointId, Palette};
use crate::terminal_theme::{HostAppearance, RgbColor};

const HUE_COUNT: usize = 360;
const HUE_STEP: usize = 30;

// Hues progress around the color wheel. Each set keeps a similar perceived
// brightness so a hue change does not make the theme's foregrounds disappear.
const LIGHT_BACKGROUNDS: [(u8, u8, u8); 12] = [
    (255, 221, 239),
    (255, 222, 215),
    (255, 228, 197),
    (255, 236, 190),
    (230, 244, 196),
    (203, 249, 213),
    (180, 252, 237),
    (172, 251, 255),
    (183, 247, 255),
    (210, 240, 255),
    (242, 232, 255),
    (255, 224, 255),
];

// Saturated versions of the same hue stops. Interpolate these directly:
// recovering hue from the pastel colors compresses blue/cyan into one tint.
const ACCENTS: [(u8, u8, u8); 12] = [
    (220, 50, 140),
    (220, 80, 50),
    (220, 140, 50),
    (220, 180, 50),
    (170, 220, 50),
    (50, 220, 85),
    (50, 220, 180),
    (50, 210, 220),
    (50, 155, 220),
    (50, 120, 220),
    (125, 50, 220),
    (220, 50, 220),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct ColorHost {
    pub appearance: Option<HostAppearance>,
    pub background: Option<RgbColor>,
}

fn stable_hash(value: &str) -> u64 {
    value.bytes().fold(0xcbf29ce484222325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
    })
}

pub(super) fn accent_index(endpoint: &ClientEndpointId, workspace_id: &str) -> usize {
    let workspace = crate::workspace::public_workspace_number(workspace_id)
        .map(|number| number.saturating_sub(1) as u64)
        .unwrap_or_else(|| stable_hash(workspace_id));
    let offset = match endpoint {
        ClientEndpointId::Local => 0,
        ClientEndpointId::Ssh(profile) => (1 + stable_hash(profile.as_str()) % 11) * 30,
    };
    // The golden-angle spacing separates nearby sequential IDs and avoids
    // repeating a hue after only sixteen workspace creations.
    (workspace.wrapping_mul(137).wrapping_add(offset + 120) % HUE_COUNT as u64) as usize
}

fn rgb(color: Color) -> Option<RgbColor> {
    match color {
        Color::Rgb(r, g, b) => Some(RgbColor { r, g, b }),
        _ => None,
    }
}

fn background_base(palette: &Palette, host: ColorHost) -> Option<RgbColor> {
    if let Some(sidebar) = rgb(palette.sidebar_bg) {
        return Some(sidebar);
    }
    if palette.sidebar_bg != Color::Reset {
        // Named and indexed terminal colors depend on the host palette;
        // guessing from the panel would risk coloring against the wrong base.
        return None;
    }
    // A transparent sidebar follows the terminal, not the theme's panel.
    // Appearance alone does not reveal its actual RGB value; wait for the
    // corresponding host background rather than guessing a visibly wrong base.
    host.background
}

// A transparent sidebar can sit on a terminal of the opposite appearance
// to the chosen panel theme. Adjust only the native browser's local copy.
pub(super) fn workspace_palette(source: &Palette, host: ColorHost) -> Palette {
    let mut palette = source.clone();
    palette.accent_fg = Some(source.accent_foreground());
    palette.panel_bg = source.sidebar_bg;
    let Some(bg) = background_base(source, host) else {
        return palette;
    };
    let Some(text) = rgb(source.text) else {
        return palette;
    };
    let white = RgbColor {
        r: 255,
        g: 255,
        b: 255,
    };
    let black = RgbColor::default();
    let contrast = |base: RgbColor| {
        if white.contrast_ratio(base) > black.contrast_ratio(base) {
            white
        } else {
            black
        }
    };
    let target = contrast(bg);
    if text.contrast_ratio(bg) < 4.5 {
        palette.active_row_bg = color(mix_rgb(bg, target, 14));
    }
    let active = rgb(palette.active_row_bg).unwrap_or(bg);
    let readable = |ink: Color, floor: f64| {
        let Some(original) = rgb(ink) else {
            return ink;
        };
        for weight in [0, 25, 45, 65, 85, 100] {
            let candidate = mix_rgb(original, target, weight);
            if candidate.contrast_ratio(bg) >= floor && candidate.contrast_ratio(active) >= floor {
                return color(candidate);
            }
        }
        color(target)
    };
    palette.text = readable(source.text, 4.5);
    palette.blue = readable(source.blue, 3.0);
    palette.yellow = readable(source.yellow, 3.0);
    palette.overlay0 = readable(source.overlay0, 3.0);
    palette.overlay1 = readable(source.overlay1, 3.0);
    palette.accent = readable(source.accent, 3.0);
    if palette.accent != source.accent {
        palette.accent_fg = rgb(palette.accent).map(|accent| color(contrast(accent)));
    }
    palette
}

pub(super) fn background_available(palette: &Palette, host: ColorHost) -> bool {
    background_base(palette, host).is_some()
}

impl super::ClientShellConfig {
    pub(super) fn space_accent(&self, endpoint: &ClientEndpointId, id: &str) -> usize {
        if endpoint.is_local() {
            if let Some(index) = self.preferences.local_accents.get(id) {
                return *index;
            }
        }
        accent_index(endpoint, id)
    }
}

#[cfg(test)]
pub(super) fn background(
    endpoint: &ClientEndpointId,
    workspace_id: &str,
    palette: &Palette,
    host: ColorHost,
    selected: bool,
) -> Option<Color> {
    background_for_index(
        accent_index(endpoint, workspace_id),
        palette,
        host,
        selected,
    )
}

pub(super) fn background_for_index(
    index: usize,
    palette: &Palette,
    host: ColorHost,
    selected: bool,
) -> Option<Color> {
    let base = background_base(palette, host)?;
    let accent = accent_rgb(index);
    if base.inferred_appearance() == HostAppearance::Dark {
        return Some(color(mix_rgb(base, accent, if selected { 20 } else { 10 })));
    }
    // Keep the existing readable light-theme treatment on light sidebars.
    let light = light_rgb(index);
    let color = if selected {
        mix_rgb(
            light,
            RgbColor {
                r: 255,
                g: 255,
                b: 255,
            },
            60,
        )
    } else {
        light
    };
    Some(self::color(color))
}

fn light_rgb(index: usize) -> RgbColor {
    interpolate(&LIGHT_BACKGROUNDS, index)
}

fn accent_rgb(index: usize) -> RgbColor {
    interpolate(&ACCENTS, index)
}

fn interpolate(stops: &[(u8, u8, u8); 12], index: usize) -> RgbColor {
    let hue = index % HUE_COUNT;
    let segment = hue / HUE_STEP;
    let fraction = (hue % HUE_STEP) as u16;
    let left = stops[segment];
    let right = stops[(segment + 1) % stops.len()];
    let mix = |left: u8, right: u8| {
        ((u16::from(left) * (30 - fraction) + u16::from(right) * fraction + 15) / 30) as u8
    };
    RgbColor {
        r: mix(left.0, right.0),
        g: mix(left.1, right.1),
        b: mix(left.2, right.2),
    }
}

fn color(rgb: RgbColor) -> Color {
    Color::Rgb(rgb.r, rgb.g, rgb.b)
}

fn mix_rgb(base: RgbColor, tint: RgbColor, weight: u16) -> RgbColor {
    let mix = |base: u8, tint: u8| {
        ((u16::from(base) * (100 - weight) + u16::from(tint) * weight + 50) / 100) as u8
    };
    RgbColor {
        r: mix(base.r, tint.r),
        g: mix(base.g, tint.g),
        b: mix(base.b, tint.b),
    }
}

pub(super) fn tint(base: Color, ink: Color, percent: u16) -> Option<Color> {
    Some(color(mix_rgb(rgb(base)?, rgb(ink)?, percent)))
}

pub(super) fn hover_background(background: Color) -> Color {
    rgb(background).map_or(background, |background| {
        color(mix_rgb(
            background,
            RgbColor {
                r: 255,
                g: 255,
                b: 255,
            },
            6,
        ))
    })
}

pub(super) fn selected_foreground(foreground: Color, background: Option<Color>) -> Color {
    let (Some(foreground_rgb), Some(background_rgb)) = (rgb(foreground), background.and_then(rgb))
    else {
        return foreground;
    };
    if background_rgb.inferred_appearance() != HostAppearance::Dark
        || foreground_rgb.contrast_ratio(background_rgb) >= 3.0
    {
        return foreground;
    }
    color(mix_rgb(
        foreground_rgb,
        RgbColor {
            r: 255,
            g: 255,
            b: 255,
        },
        65,
    ))
}

pub(super) fn draw_marker(buffer: &mut Buffer, area: Rect, index: usize) {
    if area.is_empty() {
        return;
    }
    let accent = color(accent_rgb(index));
    for y in area.y..area.bottom() {
        if let Some(cell) = buffer.cell_mut((area.x, y)) {
            if cell.symbol() == " " {
                cell.set_symbol("▏").set_fg(accent);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::endpoint::ProfileId;

    #[test]
    fn workspace_ink_remains_readable_on_opposite_terminal_backgrounds() {
        for (source, bg) in [
            (
                Palette::rose_pine_dawn(),
                RgbColor {
                    r: 35,
                    g: 38,
                    b: 39,
                },
            ),
            (
                Palette::catppuccin(),
                RgbColor {
                    r: 245,
                    g: 245,
                    b: 240,
                },
            ),
        ] {
            let p = workspace_palette(
                &source,
                ColorHost {
                    background: Some(bg),
                    ..Default::default()
                },
            );
            assert_eq!(p.panel_bg, source.sidebar_bg);
            for background in [bg, rgb(p.active_row_bg).unwrap()] {
                assert!(rgb(p.text).unwrap().contrast_ratio(background) >= 4.5);
                assert!(rgb(p.blue).unwrap().contrast_ratio(background) >= 3.0);
            }
        }
    }

    fn reported_host(palette: &Palette) -> ColorHost {
        let background = rgb(palette.panel_bg).expect("built-in RGB panel");
        ColorHost {
            appearance: Some(background.inferred_appearance()),
            background: Some(background),
        }
    }

    fn background(
        endpoint: &ClientEndpointId,
        id: &str,
        palette: &Palette,
        selected: bool,
    ) -> Color {
        super::background(endpoint, id, palette, reported_host(palette), selected)
            .expect("built-in palette")
    }

    fn background_for_index(index: usize, palette: &Palette, selected: bool) -> Color {
        super::background_for_index(index, palette, reported_host(palette), selected)
            .expect("built-in palette")
    }

    fn background_base(palette: &Palette) -> RgbColor {
        super::background_base(palette, reported_host(palette)).expect("built-in palette")
    }

    #[test]
    fn transparent_sidebar_waits_for_host_but_explicit_sidebar_does_not() {
        let mut palette = Palette::rose_pine_dawn();
        assert_eq!(palette.sidebar_bg, Color::Reset);
        assert_eq!(
            super::background(
                &ClientEndpointId::Local,
                "w1",
                &palette,
                ColorHost::default(),
                false
            ),
            None
        );
        let appearance_without_rgb = ColorHost {
            appearance: Some(HostAppearance::Dark),
            background: None,
        };
        assert_eq!(
            super::background(
                &ClientEndpointId::Local,
                "w1",
                &palette,
                appearance_without_rgb,
                false
            ),
            None,
            "brightness without RGB must not guess a sidebar background"
        );
        let explicit_light_with_dark_background = ColorHost {
            appearance: Some(HostAppearance::Light),
            background: Some(RgbColor {
                r: 35,
                g: 38,
                b: 39,
            }),
        };
        assert_eq!(
            super::background_base(&palette, explicit_light_with_dark_background),
            explicit_light_with_dark_background.background,
            "actual terminal background wins over an opposite appearance report"
        );
        palette.sidebar_bg = Color::Rgb(35, 38, 39);
        assert!(super::background(
            &ClientEndpointId::Local,
            "w1",
            &palette,
            ColorHost::default(),
            false
        )
        .is_some());
    }

    #[test]
    fn unresolved_terminal_sidebar_colors_keep_the_original_background() {
        let mut palette = Palette::rose_pine_dawn();
        let host = reported_host(&palette);
        for sidebar in [Color::Black, Color::Blue, Color::Indexed(8)] {
            palette.sidebar_bg = sidebar;
            assert_eq!(
                super::background(&ClientEndpointId::Local, "w1", &palette, host, false),
                None,
                "unresolved sidebar color {sidebar:?}"
            );
        }
    }

    // CIE76 helps catch perceptually similar rows; distinct RGB triples alone
    // can still leave neighboring rows visually identical.
    fn color_distance(left: Color, right: Color) -> f64 {
        fn lab(color: Color) -> [f64; 3] {
            let color = rgb(color).unwrap();
            let linear = |value: u8| {
                let value = f64::from(value) / 255.0;
                if value <= 0.04045 {
                    value / 12.92
                } else {
                    ((value + 0.055) / 1.055).powf(2.4)
                }
            };
            let [r, g, b] = [color.r, color.g, color.b].map(linear);
            let convert = |value: f64| {
                if value > 0.008856 {
                    value.cbrt()
                } else {
                    7.787 * value + 16.0 / 116.0
                }
            };
            let x = convert((0.4124564 * r + 0.3575761 * g + 0.1804375 * b) / 0.95047);
            let y = convert(0.2126729 * r + 0.7151522 * g + 0.0721750 * b);
            let z = convert((0.0193339 * r + 0.1191920 * g + 0.9503041 * b) / 1.08883);
            [116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z)]
        }

        let left = lab(left);
        let right = lab(right);
        left.into_iter()
            .zip(right)
            .map(|(a, b)| (a - b).powi(2))
            .sum::<f64>()
            .sqrt()
    }

    #[test]
    fn public_workspace_ids_have_distinct_stable_colors_for_the_first_palette() {
        let palette = Palette::catppuccin();
        let colors = (1..=16)
            .map(|number| {
                let id = format!("w{}", crate::workspace::encode_public_number(number));
                let normal = background(&ClientEndpointId::Local, &id, &palette, false);
                assert_eq!(
                    normal,
                    background(&ClientEndpointId::Local, &id, &palette, false)
                );
                assert_ne!(
                    normal,
                    background(&ClientEndpointId::Local, &id, &palette, true)
                );
                normal
            })
            .collect::<std::collections::HashSet<_>>();
        assert_eq!(colors.len(), 16);
    }

    #[test]
    fn remote_and_opaque_workspace_ids_are_stable() {
        let remote = ClientEndpointId::Ssh(
            ProfileId::parse("0123456789abcdef0123456789abcdef").expect("valid profile"),
        );
        let palette = Palette::catppuccin();
        for id in ["w1", "legacy-workspace"] {
            let local = background(&ClientEndpointId::Local, id, &palette, false);
            let ssh = background(&remote, id, &palette, false);
            assert_ne!(local, ssh);
            assert_eq!(ssh, background(&remote, id, &palette, false));
        }
    }

    #[test]
    fn reported_workspaces_keep_distinct_accents_and_subtle_dark_tints() {
        // Two pairs differ by sixteen in their decoded public IDs; the former
        // sixteen-color modulo assigned them exactly the same background.
        let ids = ["w8F", "w8D", "w5C", "w8Z", "w93", "w9K", "w9P"];
        let accents = ids.map(|id| color(accent_rgb(accent_index(&ClientEndpointId::Local, id))));
        for (index, left) in accents.iter().enumerate() {
            for right in &accents[index + 1..] {
                let distance = color_distance(*left, *right);
                assert!(distance >= 10.0, "accent distance={distance}");
            }
        }
        let palette = Palette::rose_pine_dawn();
        let base = RgbColor {
            r: 35,
            g: 38,
            b: 39,
        };
        let host = ColorHost {
            appearance: Some(HostAppearance::Dark),
            background: Some(base),
        };
        for id in ids {
            let index = accent_index(&ClientEndpointId::Local, id);
            let normal =
                super::background(&ClientEndpointId::Local, id, &palette, host, false).unwrap();
            let selected =
                super::background(&ClientEndpointId::Local, id, &palette, host, true).unwrap();
            assert_eq!(rgb(normal), Some(mix_rgb(base, accent_rgb(index), 10)));
            assert_eq!(rgb(selected), Some(mix_rgb(base, accent_rgb(index), 20)));
            assert_ne!(normal, selected);
        }
    }

    #[test]
    fn reported_light_theme_keeps_labels_and_blue_status_readable() {
        let palette = Palette::rose_pine_dawn();
        for id in ["w8F", "w8D", "w5C", "w8Z", "w93", "w9K", "w9P"] {
            for selected in [false, true] {
                let background =
                    rgb(background(&ClientEndpointId::Local, id, &palette, selected)).unwrap();
                for (foreground, minimum) in [
                    (palette.text, 7.0),
                    (palette.subtext0, 3.3),
                    (palette.overlay0, 2.2),
                    (palette.green, 4.5),
                ] {
                    let ratio = rgb(foreground).unwrap().contrast_ratio(background);
                    assert!(ratio >= minimum, "{id}, selected={selected}: ratio={ratio}");
                }
            }
        }
    }

    #[test]
    fn light_theme_colors_are_based_on_the_light_background() {
        let dark = background(
            &ClientEndpointId::Local,
            "w1",
            &Palette::catppuccin(),
            false,
        );
        let light = background(
            &ClientEndpointId::Local,
            "w1",
            &Palette::catppuccin_latte(),
            false,
        );
        let Color::Rgb(dr, dg, db) = dark else {
            panic!("dark background")
        };
        let Color::Rgb(lr, lg, lb) = light else {
            panic!("light background")
        };
        assert!(u16::from(dr) + u16::from(dg) + u16::from(db) < 3 * 128);
        assert!(u16::from(lr) + u16::from(lg) + u16::from(lb) > 3 * 128);
    }

    #[test]
    fn dark_theme_text_and_status_colors_remain_readable() {
        let palette = Palette::catppuccin();
        for index in 0..HUE_COUNT {
            for selected in [false, true] {
                let background = rgb(background_for_index(index, &palette, selected)).unwrap();
                for foreground in [
                    palette.text,
                    palette.subtext0,
                    palette.red,
                    palette.green,
                    palette.yellow,
                ] {
                    assert!(
                        rgb(foreground).unwrap().contrast_ratio(background) >= 3.0,
                        "palette index {index}, selected={selected}, foreground={foreground:?}"
                    );
                }
                assert!(rgb(palette.overlay0).unwrap().contrast_ratio(background) >= 2.0);
            }
        }
    }

    #[test]
    fn light_theme_preserves_most_of_the_existing_text_and_status_contrast() {
        for palette in [Palette::catppuccin_latte(), Palette::rose_pine_dawn()] {
            let base = background_base(&palette);
            for index in 0..HUE_COUNT {
                for selected in [false, true] {
                    let background = rgb(background_for_index(index, &palette, selected)).unwrap();
                    for foreground in [
                        palette.text,
                        palette.subtext0,
                        palette.overlay0,
                        palette.red,
                        palette.green,
                        palette.yellow,
                    ] {
                        let foreground = rgb(foreground).unwrap();
                        assert!(
                            foreground.contrast_ratio(background)
                                >= foreground.contrast_ratio(base) * 0.85,
                            "palette index {index}, selected={selected}, foreground={foreground:?}"
                        );
                    }
                }
            }
        }
    }
}
