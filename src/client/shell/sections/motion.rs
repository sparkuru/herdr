use super::*;
use std::time::{Duration, Instant};

const STEP: Duration = Duration::from_millis(20);
const STEPS: u32 = 6;

#[derive(Clone, Copy)]
pub(super) struct Slide {
    start: Instant,
    from: u16,
    step: u32,
}

impl Sections {
    pub(in crate::client::shell) fn slide_deadline(&self) -> Option<Instant> {
        self.slides
            .iter()
            .flatten()
            .map(|s| s.start + STEP * (s.step + 1))
            .min()
    }

    pub(in crate::client::shell) fn stop_slides(&mut self) {
        self.slides = [None; 3];
    }

    // Recompute the destination from the current viewport on every frame.
    pub(super) fn drawer_height(&self, index: usize, target: u16) -> u16 {
        let Some(slide) = self.slides[index] else {
            return target;
        };
        let rows = u32::from(slide.from) * (STEPS - slide.step) + u32::from(target) * slide.step;
        ((rows + STEPS / 2) / STEPS) as u16
    }
}

impl ClientShellState {
    pub(super) fn start_sidebar_slide(&mut self, index: usize) {
        self.sections.slides[index] = (!self.config.reduced_motion).then(|| Slide {
            start: Instant::now(),
            from: self.hits.sections.drawers[index].height,
            step: 0,
        });
    }

    pub(crate) fn tick_sidebar_slides(&mut self, now: Instant) -> bool {
        let mut changed = false;
        for slot in &mut self.sections.slides {
            let Some(slide) = slot else { continue };
            let elapsed = now.saturating_duration_since(slide.start);
            if self.config.reduced_motion || self.sidebar_collapsed || elapsed >= STEP * STEPS {
                *slot = None;
                changed = true;
            } else {
                let step = (elapsed.as_millis() / STEP.as_millis()) as u32;
                changed |= step != slide.step;
                slide.step = step;
            }
        }
        changed
    }
}
