use super::*;

const STOP_METHOD: &str = "server.stop.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ClientGlobalMenuAction {
    Binding(crate::input::KeybindAction),
    Separator,
    Shutdown,
}

pub(super) fn global_menu_attention(snapshot: &ClientShellSnapshot) -> bool {
    snapshot.update_available.is_some() || snapshot.integration_updates_available
}

pub(super) fn global_menu_item_has_badge(
    snapshot: &ClientShellSnapshot,
    action: ClientGlobalMenuAction,
) -> bool {
    action == ClientGlobalMenuAction::Binding(crate::input::KeybindAction::Settings)
        && snapshot.integration_updates_available
}

pub(super) fn global_menu_items(
    _snapshot: &ClientShellSnapshot,
) -> Vec<(&'static str, ClientGlobalMenuAction)> {
    vec![
        (
            "settings",
            ClientGlobalMenuAction::Binding(crate::input::KeybindAction::Settings),
        ),
        (
            "keybinds",
            ClientGlobalMenuAction::Binding(crate::input::KeybindAction::Help),
        ),
        (
            "reload-config",
            ClientGlobalMenuAction::Binding(crate::input::KeybindAction::ReloadConfig),
        ),
        ("", ClientGlobalMenuAction::Separator),
        ("shutdown", ClientGlobalMenuAction::Shutdown),
        (
            "detach",
            ClientGlobalMenuAction::Binding(crate::input::KeybindAction::Detach),
        ),
    ]
}

impl ClientShellState {
    pub(super) fn toggle_global_menu(&mut self) {
        if matches!(self.overlay, Some(ClientShellOverlay::GlobalMenu(_))) {
            self.overlay = None;
        } else {
            self.overlay = Some(ClientShellOverlay::GlobalMenu(ClientGlobalMenuOverlay {
                highlighted: 0,
                first_visible: 0,
            }));
        }
    }

    pub(super) fn move_global_menu_selection(&mut self, delta: isize) {
        let Some(snapshot) = self.snapshot.as_deref() else {
            return;
        };
        let items = global_menu_items(snapshot);
        let Some(ClientShellOverlay::GlobalMenu(menu)) = self.overlay.as_mut() else {
            return;
        };
        let mut next = menu.highlighted as isize;
        loop {
            let candidate =
                (next + delta.signum()).clamp(0, items.len().saturating_sub(1) as isize);
            if candidate == next {
                break;
            }
            next = candidate;
            if items[next as usize].1 != ClientGlobalMenuAction::Separator {
                break;
            }
        }
        menu.highlighted = next as usize;
    }

    pub(super) fn activate_global_menu_item(
        &mut self,
        index: usize,
        outcome: &mut ClientShellInput,
    ) {
        let Some(action) = self.snapshot.as_deref().and_then(|snapshot| {
            global_menu_items(snapshot)
                .get(index)
                .map(|(_, action)| *action)
        }) else {
            return;
        };
        if action == ClientGlobalMenuAction::Separator {
            return;
        }
        self.overlay = None;
        match action {
            ClientGlobalMenuAction::Binding(binding) => {
                self.record_binding(crate::input::KeybindMatch::Action(binding), outcome)
            }
            ClientGlobalMenuAction::Shutdown => self.open_shutdown_confirmation(outcome),
            ClientGlobalMenuAction::Separator => unreachable!(),
        }
        outcome.repaint = true;
    }

    fn advertises_shutdown(&self) -> bool {
        self.endpoints
            .iter()
            .find(|endpoint| endpoint.endpoint_id == self.active_endpoint_id)
            .and_then(|endpoint| endpoint.methods.as_ref())
            .is_some_and(|methods| methods.contains(STOP_METHOD))
    }

    fn open_shutdown_confirmation(&mut self, outcome: &mut ClientShellInput) {
        if !self.endpoint_is_online(&self.active_endpoint_id) || !self.advertises_shutdown() {
            outcome.repaint |= self.push_endpoint_notice(
                ClientEndpointNoticeKind::Rejected,
                STOP_METHOD,
                "Action unavailable",
                "This server does not advertise shutdown support.",
            );
            return;
        }
        let (Some(generation), Some(snapshot), Some(endpoint)) = (
            self.active_snapshot_generation,
            self.snapshot.as_deref(),
            self.endpoints
                .iter()
                .find(|endpoint| endpoint.endpoint_id == self.active_endpoint_id),
        ) else {
            outcome.repaint |=
                self.receive_endpoint_unavailable("The current connection is not ready.".into());
            return;
        };
        if endpoint.target.is_empty() || endpoint.session.is_empty() {
            outcome.repaint |= self.receive_endpoint_unavailable(
                "The current host and session could not be identified.".into(),
            );
            return;
        }
        self.hits.overlay_primary = Rect::default();
        self.hits.overlay_cancel = Rect::default();
        self.overlay = Some(ClientShellOverlay::ConfirmShutdown(
            ClientShutdownConfirmation {
                endpoint_id: self.active_endpoint_id.clone(),
                generation,
                boot_id: snapshot.boot_id.clone(),
                host: endpoint.target.clone(),
                session: endpoint.session.clone(),
                shutdown_selected: false,
            },
        ));
    }

    pub(super) fn cancel_shutdown_confirmation(&mut self) {
        if matches!(self.overlay, Some(ClientShellOverlay::ConfirmShutdown(_))) {
            self.overlay = None;
        }
    }

    pub(crate) fn shutdown_target_is_current(
        &self,
        endpoint_id: &ClientEndpointId,
        generation: u64,
        boot_id: &str,
    ) -> bool {
        self.active_endpoint_id == *endpoint_id
            && self.active_snapshot_generation == Some(generation)
            && self.endpoint_is_online(endpoint_id)
            && self
                .snapshot
                .as_deref()
                .is_some_and(|snapshot| snapshot.boot_id == boot_id)
            && self.advertises_shutdown()
    }

    pub(super) fn accept_shutdown_confirmation(&mut self, outcome: &mut ClientShellInput) {
        let Some(ClientShellOverlay::ConfirmShutdown(confirm)) = self.overlay.take() else {
            return;
        };
        outcome.repaint = true;
        if !self.shutdown_target_is_current(
            &confirm.endpoint_id,
            confirm.generation,
            &confirm.boot_id,
        ) || !self.endpoints.iter().any(|endpoint| {
            endpoint.endpoint_id == confirm.endpoint_id
                && endpoint.target == confirm.host
                && endpoint.session == confirm.session
        }) {
            outcome.repaint |= self.receive_endpoint_unavailable(
                "The server connection changed; shutdown was cancelled.".into(),
            );
            return;
        }
        let method =
            crate::api::schema::Method::ServerStopV1(crate::api::schema::EmptyParams::default());
        if !self.push_endpoint_method_with_kind(method, PendingEndpointKind::Generic, outcome) {
            return;
        }
        let Some(ClientShellAction::Endpoint {
            endpoint_id,
            boot_id,
            request,
        }) = outcome.actions.pop()
        else {
            return;
        };
        outcome.actions.push(ClientShellAction::Shutdown {
            endpoint_id,
            generation: confirm.generation,
            boot_id,
            request,
        });
    }
}
