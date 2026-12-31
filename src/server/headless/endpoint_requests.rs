use super::*;

impl HeadlessServer {
    pub(super) fn handle_client_shell_endpoint_request(
        &mut self,
        client_id: u64,
        boot_id: String,
        mut request: Box<api::schema::Request>,
    ) -> bool {
        let Some(client) = self.clients.get(&client_id) else {
            return false;
        };
        if !matches!(client.mode, ClientConnectionMode::ClientShell) {
            self.remove_client_and_resize_if_needed(client_id);
            return true;
        }
        let request_id = request.id.clone();
        if !crate::server::client_commands::supports_client_shell_method(&request.method) {
            let message = crate::server::client_commands::error_message(
                boot_id,
                request_id,
                "unsupported_endpoint_command",
                "this method is not available through the client shell command lane",
            );
            self.send_to_client(client_id, message);
            return false;
        }
        if boot_id != self.client_shell_boot_id {
            let message = crate::server::client_commands::error_message(
                boot_id,
                request_id,
                "stale_boot",
                "endpoint command targeted an earlier server boot",
            );
            self.send_to_client(client_id, message);
            return false;
        }
        let surface_active = client.shell_surface_active;
        if let api::schema::Method::ClientShellSurfaceSet(params) = &request.method {
            let Some((changed, projection_revision)) =
                self.set_client_shell_surface_active(client_id, params.active)
            else {
                return false;
            };
            self.send_to_client(
                client_id,
                crate::server::client_commands::success_message_with_result(
                    boot_id,
                    request_id,
                    api::schema::ResponseResult::ClientShellSurfaceSet {
                        active: params.active,
                        projection_revision,
                    },
                ),
            );
            return changed;
        }
        if client.shell_endpoint_command_in_flight {
            let message = crate::server::client_commands::error_message(
                boot_id,
                request_id,
                "endpoint_busy",
                "this endpoint is still processing another command",
            );
            self.send_to_client(client_id, message);
            return false;
        }
        if !surface_active {
            let message = crate::server::client_commands::error_message(
                boot_id,
                request_id,
                "surface_inactive",
                "this method requires an active client shell surface",
            );
            self.send_to_client(client_id, message);
            return false;
        }

        if let api::schema::Method::SurfaceLayoutV1(params) = &request.method {
            let result = self.apply_surface_layout(client_id, params);
            let message = match result {
                Ok(()) => crate::server::client_commands::success_message_with_result(
                    boot_id,
                    request_id,
                    api::schema::ResponseResult::Ok {},
                ),
                Err(reason) => crate::server::client_commands::error_message(
                    boot_id,
                    request_id,
                    "invalid_surface_layout",
                    reason,
                ),
            };
            self.send_to_client(client_id, message);
            return result.is_ok();
        }

        // Run only after the connection, boot, surface and in-flight checks above.
        // Reply directly before the normal shutdown loop drains the client.
        if matches!(&request.method, api::schema::Method::ServerStopV1(_)) {
            let message = if self.server_stop.request(ShutdownReason::ApiStop {
                caller: Some(format!("client shell connection {client_id}")),
            }) {
                crate::server::client_commands::success_message_with_result(
                    boot_id,
                    request_id,
                    api::schema::ResponseResult::Ok {},
                )
            } else {
                crate::server::client_commands::error_message(
                    boot_id,
                    request_id,
                    "handoff_reserved",
                    "session reserved for handoff",
                )
            };
            self.send_to_client(client_id, message);
            return false;
        }

        let api_request_id = format!(
            "endpoint:{}:{client_id}:{request_id}",
            self.client_shell_boot_id
        );
        request.id = api_request_id.clone();
        let (respond_to, response_rx) = std::sync::mpsc::channel();
        if let Err(err) = crate::server::client_commands::spawn_response_waiter(
            client_id,
            boot_id.clone(),
            request_id.clone(),
            response_rx,
            self.server_event_tx.clone(),
        ) {
            let message = crate::server::client_commands::error_message(
                boot_id,
                request_id,
                "server_unavailable",
                format!("failed to start endpoint response bridge: {err}"),
            );
            self.send_to_client(client_id, message);
            return false;
        }
        if let Some(client) = self.clients.get_mut(&client_id) {
            client.shell_endpoint_command_in_flight = true;
            // A later source restore has a new projection revision. Keep this request's lease
            // so a delayed worktree response cannot focus a pane after endpoint switching.
            client.shell_endpoint_command_surface_revision = Some(client.shell_projection_revision);
            let deferred_worktree = matches!(
                &request.method,
                api::schema::Method::WorktreeCreate(_)
                    | api::schema::Method::WorktreeRemove(_)
                    | api::schema::Method::WorktreeList(_)
                    | api::schema::Method::WorktreeOpen(_)
            );
            let deferred_navigation = match &request.method {
                api::schema::Method::WorktreeCreate(params) => params.focus,
                api::schema::Method::WorktreeOpen(params) => params.focus,
                _ => false,
            };
            client.shell_deferred_navigation_request_id =
                deferred_worktree.then(|| api_request_id.clone());
            client.shell_deferred_navigation_response = deferred_navigation.then(Vec::new);
        }
        let foreground_changed = self.promote_client_to_foreground(client_id);
        foreground_changed
            | self.handle_client_shell_api_request(
                client_id,
                api::ApiRequestMessage {
                    request: *request,
                    respond_to,
                    response_write_complete: None,
                },
            )
    }
}

impl HeadlessServer {
    fn apply_surface_layout(
        &mut self,
        client_id: u64,
        params: &api::schema::SurfaceLayoutParams,
    ) -> Result<(), &'static str> {
        let stale = "The terminal layout changed. Retry with the current Tab.";
        let client = self.clients.get(&client_id).ok_or(stale)?;
        let target = self.shell_target_for_client(client_id).ok_or(stale)?;
        if client.shell_projection_revision != params.revision
            || self.shell_tab_id_for_client(client_id).as_ref() != Some(&params.tab_id)
            || client.terminal_size != (params.cols, params.rows)
        {
            return Err(stale);
        }
        let projection = if params.panes.is_empty() {
            None
        } else {
            let bounds = Rect::new(0, 0, params.cols, params.rows);
            let layout = crate::ui::compute_tab_surface_for(
                &self.app.state,
                &self.app.terminal_runtimes,
                Some(target),
                bounds,
                false,
                client.cell_size,
            );
            if layout.pane_infos.len() != params.panes.len() {
                return Err(stale);
            }
            let mut targets = HashMap::new();
            for pane in &params.panes {
                let rect = Rect::new(pane.x, pane.y, pane.width, pane.height);
                if !valid_target(bounds, rect, targets.values().copied())
                    || targets.insert(pane.pane_id.as_str(), rect).is_some()
                {
                    return Err("Invalid or overlapping terminal bounds");
                }
            }
            let mut panes = Vec::with_capacity(targets.len());
            for info in layout.pane_infos {
                let id = self
                    .app
                    .public_pane_id(target.workspace_index, info.id)
                    .ok_or(stale)?;
                let rect = targets.remove(id.as_str()).ok_or(stale)?;
                // Editors carve space out of a terminal's own leaf. A request
                // based on a superseded split must not cross its new divider.
                if rect.intersection(info.rect) != rect {
                    return Err(stale);
                }
                panes.push((info.id, info.rect, rect));
            }
            Some(crate::ui::SurfaceProjection {
                tab_id: params.tab_id.clone(),
                panes,
            })
        };
        let client = self.clients.get_mut(&client_id).ok_or(stale)?;
        client.surface_projection = projection;
        client.shell_snapshot = None;
        client.request_repaint();
        // A passive viewer must never seize the shared PTY's resize lease.
        self.resize_shell_tab_if_controller(client_id, false);
        Ok(())
    }
}

fn valid_target(bounds: Rect, rect: Rect, mut others: impl Iterator<Item = Rect>) -> bool {
    rect.width >= 4
        && rect.height >= 3
        && rect
            .x
            .checked_add(rect.width)
            .is_some_and(|right| right <= bounds.width)
        && rect
            .y
            .checked_add(rect.height)
            .is_some_and(|bottom| bottom <= bounds.height)
        && !others.any(|other| other.intersects(rect))
}

#[cfg(test)]
#[test]
fn surface_layout_reserves_only_the_top_terminal_half() {
    let bounds = Rect::new(0, 0, 120, 40);
    let top = Rect::new(0, 0, 60, 20);
    let valid = |rect| valid_target(bounds, rect, [top].into_iter());
    assert!(valid(Rect::new(0, 20, 120, 20)));
    assert!(!valid(Rect::new(0, 19, 120, 20)));
    assert!(!valid(Rect::new(61, 0, 60, 20)));
    assert!(!valid(Rect::new(60, 0, 2, 20)));
}
