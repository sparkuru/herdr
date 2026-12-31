//! One connection-local geometry request at a time. The matching pane surface
//! (not the command receipt) authorizes painting in the holes it reserved.
use super::*;
use crate::api::schema::{Method, SurfaceLayoutPane, SurfaceLayoutParams};

const METHOD: &str = "surface.layout.v1";
type Bounds = Vec<(String, Rect)>;

#[derive(Default)]
pub(super) struct Projection {
    size: (u16, u16),
    natural: Bounds,
    requested: Bounds,
    sent_revision: Option<u64>,
}

fn matches_bounds(surface: &PaneSurfaceFrame, bounds: &[(String, Rect)]) -> bool {
    bounds.len() == surface.panes.len()
        && bounds
            .iter()
            .zip(&surface.panes)
            .all(|((id, rect), pane)| id == &pane.pane_id && pane.rect == (*rect).into())
}

fn bounds(surface: &PaneSurfaceFrame) -> Bounds {
    surface
        .panes
        .iter()
        .map(|pane| {
            let r = pane.rect;
            (pane.pane_id.clone(), Rect::new(r.x, r.y, r.width, r.height))
        })
        .collect()
}

impl ClientShellState {
    pub(crate) fn projection_supported(&self) -> bool {
        self.endpoints.iter().any(|endpoint| {
            endpoint.endpoint_id == self.active_endpoint_id
                && endpoint
                    .methods
                    .as_ref()
                    .is_some_and(|methods| methods.contains(METHOD))
        })
    }

    pub(crate) fn editor_baseline(&self) -> Bounds {
        if self.projection.natural.is_empty() {
            self.pane_surface.as_ref().map(bounds).unwrap_or_default()
        } else {
            self.projection.natural.clone()
        }
    }

    pub(crate) fn projection_ready(&self) -> bool {
        let desired = self.editor_projection();
        if desired.is_empty() {
            return self.projection.natural.is_empty();
        }
        self.pane_surface.as_ref().is_some_and(|surface| {
            self.snapshot.as_ref().is_some_and(|s| {
                s.boot_id == surface.boot_id && s.revision == surface.projection_revision
            }) && matches_bounds(surface, &desired)
        })
    }

    pub(super) fn observe_projection(&mut self, surface: &PaneSurfaceFrame) {
        let state = &self.projection;
        if state.natural.is_empty() {
            return;
        }
        if state.size != (surface.frame.width, surface.frame.height) {
            self.projection = Projection::default();
            return;
        }
        if state
            .sent_revision
            .is_some_and(|rev| surface.projection_revision <= rev)
            || matches_bounds(surface, &state.requested)
        {
            return;
        }
        // An unrelated snapshot can advance while a divider gesture is in
        // flight. Never reinterpret the previous projected bounds as natural.
        if self.pane_surface.as_ref().is_some_and(|previous| {
            previous.panes.len() == surface.panes.len()
                && previous
                    .panes
                    .iter()
                    .zip(&surface.panes)
                    .all(|(a, b)| a.pane_id == b.pane_id && a.rect == b.rect)
        }) {
            return;
        }
        self.projection = Projection::default();
    }

    pub(crate) fn pump_projection(&mut self, outcome: &mut ClientShellInput) {
        if (!self.editor_active() && self.projection.natural.is_empty())
            || !self.projection_supported()
            // The endpoint lane rejects a second request while a shell command is
            // in flight. A busy rejection would strand this layout at its revision.
            || !self.pending_requests.is_empty()
        {
            return;
        }
        let (Some(surface), Some(snapshot)) = (self.pane_surface.as_ref(), self.snapshot.as_ref())
        else {
            return;
        };
        if snapshot.boot_id != surface.boot_id
            || snapshot.revision != surface.projection_revision
            || self.pane_surface_generation != self.active_snapshot_generation
            || self.projection.sent_revision == Some(snapshot.revision)
        {
            return;
        }
        let Some(tab_id) = snapshot.focused_tab_id.clone() else {
            return;
        };
        let desired = self.editor_projection();
        if (desired.is_empty() && self.projection.natural.is_empty())
            || matches_bounds(surface, &desired)
        {
            return;
        }
        let revision = snapshot.revision;
        let params = SurfaceLayoutParams {
            tab_id,
            revision,
            cols: surface.frame.width,
            rows: surface.frame.height,
            panes: desired
                .iter()
                .map(|(pane_id, r)| SurfaceLayoutPane {
                    pane_id: pane_id.clone(),
                    x: r.x,
                    y: r.y,
                    width: r.width,
                    height: r.height,
                })
                .collect(),
        };
        let size = (params.cols, params.rows);
        let natural = self.editor_baseline();
        if self.push_endpoint_method_with_kind(
            Method::SurfaceLayoutV1(params),
            PendingEndpointKind::Generic,
            outcome,
        ) {
            self.projection = Projection {
                size,
                natural,
                requested: desired,
                sent_revision: Some(revision),
            };
        }
    }
}
