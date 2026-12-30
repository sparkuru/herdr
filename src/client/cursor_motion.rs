//! Client-only presentation of the focused terminal's native cursor.

use std::time::{Duration, Instant};

use ratatui::layout::Rect;

use super::endpoint::ClientEndpointId;
use crate::protocol::CursorState;

const DURATION: Duration = Duration::from_millis(40);
const HALF_DURATION: Duration = Duration::from_millis(20);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Owner {
    pub(super) endpoint: ClientEndpointId,
    pub(super) boot_id: String,
    pub(super) generation: Option<u64>,
    pub(super) pane_id: String,
    pub(super) pane_index: usize,
    pub(super) bounds: Rect,
}

struct Transition {
    origin: (u16, u16),
    started: Instant,
    deadline: Instant,
}

struct TrackedCursor {
    owner: Owner,
    displayed: (u16, u16),
    target: (u16, u16),
    shape: u8,
    transition: Option<Transition>,
}

#[derive(Default)]
pub(super) struct CursorMotion {
    cursor: Option<TrackedCursor>,
}

impl CursorMotion {
    pub(super) fn reset(&mut self) {
        self.cursor = None;
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        self.cursor
            .as_ref()?
            .transition
            .as_ref()
            .map(|t| t.deadline)
    }

    pub(super) fn owner(&self) -> Option<&Owner> {
        self.cursor.as_ref().map(|cursor| &cursor.owner)
    }

    pub(super) fn owns(&self, owner: Option<&Owner>) -> bool {
        self.cursor
            .as_ref()
            .is_some_and(|cursor| Some(&cursor.owner) == owner)
    }

    /// Stop an interrupted motion on the target of the still-presented frame.
    pub(super) fn finish(&mut self) -> Option<(u16, u16)> {
        let cursor = self.cursor.take()?;
        (cursor.transition.is_some() && cursor.displayed != cursor.target).then_some(cursor.target)
    }

    /// Return the host position for a logical frame, leaving that frame unchanged.
    pub(super) fn present(
        &mut self,
        owner: Option<Owner>,
        logical: Option<&CursorState>,
        reset: bool,
        now: Instant,
    ) -> Option<CursorState> {
        let Some((owner, logical)) = owner.zip(logical.filter(|cursor| cursor.visible)) else {
            self.reset();
            return logical.cloned();
        };
        let target = (logical.x, logical.y);
        let same_owner = !reset
            && self
                .cursor
                .as_ref()
                .is_some_and(|cursor| cursor.owner == owner && cursor.shape == logical.shape);
        if !same_owner {
            self.cursor = Some(TrackedCursor {
                owner,
                displayed: target,
                target,
                shape: logical.shape,
                transition: None,
            });
            return Some(logical.clone());
        }

        let Some(cursor) = self.cursor.as_mut() else {
            return Some(logical.clone());
        };
        if cursor.target != target {
            let single_logical_step = distance(cursor.target, target) <= 1;
            cursor.target = target;
            if single_logical_step || distance(cursor.displayed, target) <= 1 {
                cursor.displayed = target;
                cursor.transition = None;
            } else {
                let origin = cursor.displayed;
                // Emit a real intermediate position with the frame itself, even if
                // the event loop is delayed beyond the final deadline.
                cursor.displayed = interpolate(origin, target, 1, 3);
                cursor.transition = Some(Transition {
                    origin,
                    started: now,
                    deadline: now + HALF_DURATION,
                });
            }
        }
        let mut displayed = logical.clone();
        (displayed.x, displayed.y) = cursor.displayed;
        Some(displayed)
    }

    /// Advance at most once; no timer is scheduled while the cursor is idle.
    pub(super) fn advance(&mut self, now: Instant) -> Option<(u16, u16)> {
        let cursor = self.cursor.as_mut()?;
        let transition = cursor.transition.as_mut()?;
        if now < transition.deadline {
            return None;
        }
        let next = if now.saturating_duration_since(transition.started) >= DURATION {
            cursor.transition = None;
            cursor.target
        } else {
            transition.deadline = transition.started + DURATION;
            interpolate(transition.origin, cursor.target, 2, 3)
        };
        if cursor.displayed == next {
            return None;
        }
        cursor.displayed = next;
        Some(next)
    }
}

fn distance(a: (u16, u16), b: (u16, u16)) -> u16 {
    a.0.abs_diff(b.0).max(a.1.abs_diff(b.1))
}

fn interpolate(a: (u16, u16), b: (u16, u16), numerator: i32, denominator: i32) -> (u16, u16) {
    fn axis(a: u16, b: u16, n: i32, d: i32) -> u16 {
        let delta = i32::from(b) - i32::from(a);
        let magnitude = (delta.abs() * n + d / 2) / d;
        (i32::from(a) + delta.signum() * magnitude) as u16
    }
    (
        axis(a.0, b.0, numerator, denominator),
        axis(a.1, b.1, numerator, denominator),
    )
}
