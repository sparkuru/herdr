//! Client-local decorations. Only unused cells can carry a glyph. Occupied
//! cells keep their graphemes and foreground, including wide continuations.
mod watermark;

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::Instant;

use ratatui::{buffer::Buffer, layout::Rect, style::Color};

use super::{
    space_colors::tint, status_color, ClientEndpointId, ClientShellConfig, ClientShellState,
    ShellHitMap,
};
use crate::api::schema::AgentStatus;
use crate::protocol::{color_to_u32, FrameData, PaneSurfacePatchRow};

pub(super) struct Effect {
    key: u64,
    status: AgentStatus,
    rect: Rect,
    used: [u16; 2],
}

pub(super) fn record(
    hits: &mut ShellHitMap,
    endpoint: &ClientEndpointId,
    row: &super::agent_sidebar::AgentRow,
    rect: Rect,
    used: [u16; 2],
) {
    if rect.height < 2 || rect.width < 8 {
        return;
    }
    let mut hash = DefaultHasher::new();
    (endpoint, &row.pane_id).hash(&mut hash);
    hits.agent_effects.push(Effect {
        key: hash.finish(),
        status: row.indicator_status,
        rect,
        used,
    });
}

const DONE_TICKS: u64 = 20;

#[derive(Clone, Copy)]
struct Transition {
    status: AgentStatus,
    fade_end: u64,
    done_end: u64,
    wave_at: Option<u64>,
}

impl Transition {
    fn new(status: AgentStatus, previous: Option<Self>, frame: u64) -> Self {
        let mut next = Self {
            status,
            fade_end: 0,
            done_end: 0,
            wave_at: None,
        };
        if let Some(old) = previous {
            if old.status == status {
                return old;
            }
            if old.status == AgentStatus::Blocked {
                next.fade_end = frame + 5;
            }
            if status == AgentStatus::Done {
                next.done_end = frame.max(next.fade_end) + DONE_TICKS;
                next.wave_at = (old.status == AgentStatus::Working).then_some(frame);
            }
        }
        next
    }
}

// Keep one reusable, flat array of original colors. Repeated blending into
// the last frame would gradually erase the space tint and hover feedback.
#[derive(Clone, Copy, PartialEq)]
struct Pixel {
    bg: Color,
    fg: Color,
    glyph: Option<char>,
    blend_base: Color,
    muted: Color,
}

#[derive(Default)]
pub(super) struct Motion {
    frame: u64,
    last_tick: Option<Instant>,
    scratch: HashMap<u64, (Transition, usize)>,
    visible: HashMap<u64, (Transition, usize)>,
    bases: Vec<Pixel>,
    active: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Art {
    Rest,
    Running(usize),
    Ask { phase: u64, opacity: u16 },
    Done { tick: usize, wave: Option<usize> },
}

impl Transition {
    fn art(self, frame: u64, key: u64) -> Art {
        if self.status == AgentStatus::Blocked || self.fade_end > frame {
            // Sample a cosine ease once per row, freezing its shape during fade-out.
            let left = self.fade_end.saturating_sub(frame);
            let sample = if left == 0 { frame } else { self.fade_end - 5 };
            let phase = sample.wrapping_add(key) % 36;
            let wave = (phase as f32 * std::f32::consts::TAU / 36.0).cos();
            let opacity = (35.0 - 12.0 * wave).round() as u16;
            return Art::Ask {
                phase,
                opacity: if left == 0 {
                    opacity
                } else {
                    opacity * left as u16 / 5
                },
            };
        }
        match self.status {
            AgentStatus::Working => Art::Running(frame.div_ceil(4).wrapping_add(key) as usize),
            AgentStatus::Done => Art::Done {
                tick: (DONE_TICKS - self.done_end.saturating_sub(frame)) as usize,
                wave: self
                    .wave_at
                    .map(|start| start.div_ceil(4).wrapping_add(key) as usize),
            },
            _ => Art::Rest,
        }
    }
}

impl Art {
    fn moving(self) -> bool {
        match self {
            Self::Rest => false,
            Self::Done { tick, .. } => tick < DONE_TICKS as usize,
            _ => true,
        }
    }

    fn pixel(
        self,
        mut base: Pixel,
        row: usize,
        remaining: usize,
        width: usize,
        ink: Color,
    ) -> Pixel {
        const HEIGHT: [u16; 16] = [1, 2, 3, 4, 5, 4, 3, 2, 1, 1, 2, 3, 4, 3, 2, 1];
        const BARS: [char; 5] = ['▁', '▂', '▃', '▄', '▅'];
        let (glyph, strength, wash) = match self {
            Self::Running(step) if row == 1 => {
                let level = HEIGHT[step.wrapping_add(remaining) % HEIGHT.len()];
                (BARS[usize::from(level - 1)], 12 + level * 5, level)
            }
            Self::Ask { phase, opacity } => {
                let mark = if (2..=6).contains(&remaining) {
                    watermark::glyph(phase, row, 6 - remaining)
                } else {
                    ' '
                };
                (
                    mark,
                    opacity,
                    if mark == ' ' {
                        opacity / 10
                    } else {
                        opacity / 4
                    },
                )
            }
            Self::Done { tick, wave } if tick < 8 => {
                // Move a soft leading edge across both lines, retiring the old wave behind it.
                let edge = tick * (width + 3) / 8;
                let x = width - remaining;
                let light = 8usize.saturating_sub(2 * x.abs_diff(edge)) as u16;
                if let Some(step) = wave.filter(|_| row == 1 && x >= edge) {
                    let height = HEIGHT[step.wrapping_add(remaining) % HEIGHT.len()];
                    let level = (height * (8 - tick as u16)).div_ceil(8);
                    (BARS[usize::from(level - 1)], 12 + level * 5, light + level)
                } else {
                    (' ', 0, light)
                }
            }
            Self::Done { tick, .. } if (2..=6).contains(&remaining) => {
                let mark = watermark::check(tick - 7, row, 6 - remaining);
                let strength = 28 + 4 * (20 - tick.min(20)) as u16;
                // Keep the Space background continuous across both halves of the stroke.
                (mark, strength, 0)
            }
            _ => return base,
        };
        if base.glyph.is_some() && glyph != ' ' {
            base.glyph = Some(glyph);
            base.fg = tint(base.blend_base, ink, strength).unwrap_or(base.muted);
        }
        if wash > 0 {
            base.bg = tint(base.blend_base, ink, wash).unwrap_or(base.bg);
        }
        base
    }
}

impl Effect {
    fn ink(&self, art: Art, config: &ClientShellConfig) -> Color {
        status_color(
            if matches!(art, Art::Ask { .. }) {
                AgentStatus::Blocked
            } else {
                self.status
            },
            &config.palette,
        )
    }
}

impl Motion {
    pub(super) fn paint(
        &mut self,
        buffer: &mut Buffer,
        effects: &[Effect],
        config: &ClientShellConfig,
        focused: bool,
    ) {
        self.active = false;
        self.bases.clear();
        self.scratch.clear();
        let animate = focused && !config.reduced_motion;
        for effect in effects {
            let previous = self
                .visible
                .get(&effect.key)
                .map(|entry| entry.0)
                .filter(|_| animate);
            let state = Transition::new(effect.status, previous, self.frame);
            self.scratch.insert(effect.key, (state, self.bases.len()));
            let art = if animate {
                state.art(self.frame, effect.key)
            } else {
                state.art(0, 0)
            };
            self.active |= animate && art.moving();
            if art == Art::Rest {
                continue;
            }
            let ink = effect.ink(art, config);
            for row in 0..2 {
                let y = effect.rect.y + row as u16;
                for dx in 1..effect.rect.width {
                    let cell = &mut buffer[(effect.rect.x + dx, y)];
                    let base = Pixel {
                        blend_base: match (cell.bg, config.space_color_host.background) {
                            (Color::Reset, Some(rgb)) => Color::Rgb(rgb.r, rgb.g, rgb.b),
                            _ => cell.bg,
                        },
                        muted: config.palette.overlay0,
                        fg: cell.fg,
                        bg: cell.bg,
                        glyph: (dx > effect.used[row] && cell.symbol() == " ").then_some(' '),
                    };
                    self.bases.push(base);
                    let pixel = art.pixel(
                        base,
                        row,
                        usize::from(effect.rect.width - dx),
                        usize::from(effect.rect.width - 1),
                        ink,
                    );
                    cell.bg = pixel.bg;
                    cell.fg = pixel.fg;
                    if let Some(glyph) = pixel.glyph {
                        cell.set_char(glyph);
                    }
                }
            }
        }
        std::mem::swap(&mut self.visible, &mut self.scratch);
    }
}

impl ClientShellState {
    pub(crate) fn tick_agent_motion(
        &mut self,
        now: Instant,
        retained: Option<&FrameData>,
    ) -> Option<super::ClientComposedSurfacePatch> {
        let motion = &mut self.agent_motion;
        if !motion.active
            || self.hits.agent_effects.is_empty()
            || self.outer_focused == Some(false)
            || self.overlay.is_some()
            || self.config.reduced_motion
            || motion
                .last_tick
                .is_some_and(|t| now.saturating_duration_since(t).as_millis() < 95)
        {
            return None;
        }
        let retained = retained?;
        if self.last_composed_size != Some((retained.width, retained.height)) {
            return None;
        }
        motion.last_tick = Some(now);
        motion.frame += 1;
        motion.active = false;
        let mut rows = Vec::new();
        for effect in &self.hits.agent_effects {
            let &(state, offset) = motion.visible.get(&effect.key)?;
            let next = state.art(motion.frame, effect.key);
            let old = state.art(motion.frame - 1, effect.key);
            motion.active |= next.moving();
            if old == next {
                continue;
            }
            let width = usize::from(effect.rect.width - 1);
            let base = motion.bases.get(offset..offset + width * 2)?;
            let x = effect.rect.x + 1;
            for row in 0..2 {
                if row == 0 && matches!((old, next), (Art::Running(_), Art::Running(_))) {
                    continue;
                }
                let y = effect.rect.y + row as u16;
                let start = usize::from(y) * usize::from(retained.width) + usize::from(x);
                let cells = retained.cells.get(start..start + width)?;
                let base = &base[row * width..(row + 1) * width];
                let old_ink = effect.ink(old, &self.config);
                let ink = effect.ink(next, &self.config);
                // Protect menus and toasts that were drawn over the sidebar.
                if !base.iter().zip(cells).enumerate().all(|(i, (&b, c))| {
                    let p = old.pixel(b, row, width - i, width, old_ink);
                    c.bg == color_to_u32(p.bg)
                        && c.fg == color_to_u32(p.fg)
                        && p.glyph.is_none_or(|g| c.symbol.starts_with(g))
                }) {
                    continue;
                }
                // The pulse is quantized to terminal colors. Identical steps need no output.
                if base.iter().enumerate().all(|(i, &b)| {
                    old.pixel(b, row, width - i, width, old_ink)
                        == next.pixel(b, row, width - i, width, ink)
                }) {
                    continue;
                }
                let mut cells = cells.to_vec();
                for (i, (&b, c)) in base.iter().zip(&mut cells).enumerate() {
                    let p = next.pixel(b, row, width - i, width, ink);
                    c.bg = color_to_u32(p.bg);
                    c.fg = color_to_u32(p.fg);
                    if let Some(g) = p.glyph {
                        c.symbol.clear();
                        c.symbol.push(g);
                    }
                }
                rows.push(PaneSurfacePatchRow { x, y, cells });
            }
        }
        (!rows.is_empty()).then(|| super::ClientComposedSurfacePatch {
            rows,
            cursor: retained.cursor.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_motion_holds_wave_and_fades_question_before_restoring_work() {
        let working = Transition::new(AgentStatus::Working, None, 0);
        assert!(working.art(1, 2) == working.art(4, 2));
        assert!(working.art(4, 2) != working.art(5, 2));
        let ask = Transition::new(AgentStatus::Blocked, Some(working), 10);
        assert!(ask.art(10, 2) == ask.art(46, 2));
        let reply = Transition::new(AgentStatus::Working, Some(ask), 48);
        assert!(reply.art(48, 2) == ask.art(48, 2));
        assert!(matches!(reply.art(53, 2), Art::Running(_)));
        let done = Transition::new(AgentStatus::Done, Some(reply), 54);
        assert!(done.art(54, 2).moving());
        assert!(!done.art(74, 2).moving());
        assert!(!Transition::new(AgentStatus::Done, None, 0)
            .art(0, 0)
            .moving());
    }
}
