//! Connection-owned receipt and explicit recovery for the latest pasted image.
use super::*;
use crate::protocol::image_receipt::{Action, Outcome, Reply, Request, RESPONSE};
use crate::protocol::ClientClipboardImageTarget as Target;
use crate::server::clipboard_image::{self, PendingImage, StagedClipboardImage};
use crate::terminal::TerminalRuntime;

static WORKERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);

#[derive(Default)]
pub(crate) struct Session {
    last_id: u64,
    // Preserve a rejected arm until its blob is consumed. It must never
    // fall through to the legacy, unacknowledged paste handler.
    arm: Option<(u64, Option<Owner>)>,
    staging: Option<(u64, Owner)>,
    latest: Option<(u64, Owner, StagedClipboardImage)>,
    checking: Option<(u64, bool)>,
}

struct Owner {
    target: Target,
    runtime: crate::pane::RuntimeIdentity,
}

impl Session {
    pub(super) fn armed(&self) -> bool {
        self.arm.is_some()
    }

    fn admit(&mut self, id: u64) -> bool {
        if id <= self.last_id {
            return false;
        }
        self.last_id = id;
        self.staging.is_none() && self.checking.is_none() && self.arm.is_none()
    }
}

impl HeadlessServer {
    fn image_runtime(&self, client_id: u64, target: &Target) -> Option<&TerminalRuntime> {
        if !self.client_clipboard_image_target_is_valid(client_id, target) {
            return None;
        }
        match target {
            Target::Pane(id) => {
                let (workspace, pane) = self.app.parse_pane_id(id)?;
                let focus = self.shell_focus_target(client_id)?;
                if (focus.workspace_index, focus.pane_id) != (workspace, pane) {
                    return None;
                }
                self.app.state.runtime_for_pane_in_workspace(
                    &self.app.terminal_runtimes,
                    workspace,
                    pane,
                )
            }
            Target::Popup(_)
                if self.popup_owner_tab_id == self.shell_tab_id_for_client(client_id) =>
            {
                let popup = self.app.state.popup_pane.as_ref()?;
                self.app.terminal_runtimes.get(&popup.terminal_id)
            }
            _ => None,
        }
    }

    fn image_reply(&mut self, client_id: u64, id: u64, result: Outcome) {
        let reply = Reply {
            boot: self.client_shell_boot_id.clone(),
            id,
            result,
        };
        if let Ok(data) = serde_json::to_string(&reply) {
            self.send_to_client(
                client_id,
                ServerMessage::EndpointControl {
                    kind: RESPONSE.into(),
                    data,
                },
            );
        }
    }

    pub(super) fn image_request(&mut self, client_id: u64, request: Request) {
        let Request { boot, id, action } = request;
        let Some(client) = self.clients.get_mut(&client_id) else {
            return;
        };
        let admitted = boot == self.client_shell_boot_id && client.image_receipts.admit(id);
        if let Action::Begin { target } = action {
            let owner = if admitted {
                self.image_runtime(client_id, &target).map(|runtime| Owner {
                    target,
                    runtime: runtime.runtime_identity(),
                })
            } else {
                None
            };
            if let Some(client) = self.clients.get_mut(&client_id) {
                client.image_receipts.arm = Some((id, owner));
            }
            return;
        }
        let (image, copy) = match action {
            Action::Copy { image } => (image, true),
            Action::Reinsert { image } => (image, false),
            Action::Begin { .. } => return,
        };
        let session = &mut client.image_receipts;
        if !admitted {
            self.image_reply(client_id, id, Outcome::Rejected);
            return;
        }
        let Some((_, _, staged)) = session.latest.as_ref().filter(|(n, _, _)| *n == image) else {
            self.image_reply(client_id, id, Outcome::Expired);
            return;
        };
        let Ok(permit) = WORKERS.try_acquire() else {
            self.image_reply(client_id, id, Outcome::Rejected);
            return;
        };
        session.checking = Some((id, copy));
        let file = staged.file.clone();
        let tx = self.server_event_tx.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let exists = file.still_staged();
            let _ = tx.blocking_send(ServerEvent::ImageChecked {
                client_id,
                id,
                exists,
            });
        });
    }

    pub(super) fn stage_tracked_image(
        &mut self,
        client_id: u64,
        target: Target,
        extension: String,
        data: Vec<u8>,
    ) {
        let Some(client) = self.clients.get_mut(&client_id) else {
            return;
        };
        let session = &mut client.image_receipts;
        let Some((id, owner)) = session.arm.take() else {
            return;
        };
        if client.staged_clipboard_files.len() >= clipboard_image::MAX_STAGED_IMAGES {
            self.image_reply(client_id, id, Outcome::Rejected);
            return;
        }
        let Some(owner) = owner.filter(|o| o.target == target) else {
            self.image_reply(client_id, id, Outcome::Rejected);
            return;
        };
        let Ok(permit) = WORKERS.try_acquire() else {
            self.image_reply(client_id, id, Outcome::Rejected);
            return;
        };
        session.staging = Some((id, owner));
        let tx = self.server_event_tx.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let image = clipboard_image::stage(client_id, &extension, &data)
                .inspect_err(|err| warn!(client_id, %err, "image staging failed"))
                .ok();
            let _ = tx.blocking_send(ServerEvent::ImageStaged {
                client_id,
                id,
                image: PendingImage(image),
            });
        });
    }

    pub(super) fn image_staged(
        &mut self,
        client_id: u64,
        id: u64,
        mut image: PendingImage,
    ) -> bool {
        let Some(client) = self.clients.get_mut(&client_id) else {
            return false;
        };
        let session = &mut client.image_receipts;
        let Some((_, owner)) = session.staging.take_if(|(n, _)| *n == id) else {
            return false;
        };
        let Some(staged) = image.0.take() else {
            self.image_reply(client_id, id, Outcome::StageFailed);
            return false;
        };
        client.staged_clipboard_files.push(staged.file.clone());
        session.latest = Some((id, owner, staged));
        self.finish_image(client_id, id, false)
    }

    pub(super) fn image_checked(&mut self, client_id: u64, id: u64, exists: bool) -> bool {
        let Some(session) = self
            .clients
            .get_mut(&client_id)
            .map(|c| &mut c.image_receipts)
        else {
            return false;
        };
        let Some((_, copy)) = session.checking.take_if(|(n, _)| *n == id) else {
            return false;
        };
        if !exists {
            session.latest = None;
            self.image_reply(client_id, id, Outcome::Expired);
            return false;
        }
        self.finish_image(client_id, id, copy)
    }

    fn finish_image(&mut self, client_id: u64, id: u64, copy: bool) -> bool {
        let Some((_, owner, staged)) = self
            .clients
            .get(&client_id)
            .and_then(|c| c.image_receipts.latest.as_ref())
        else {
            return false;
        };
        let path = &staged.paste_text;
        let runtime = self.image_runtime(client_id, &owner.target);
        let outcome = if copy {
            if runtime.is_some_and(|r| r.runtime_identity() == owner.runtime) {
                Outcome::CopyPath(path.clone())
            } else {
                Outcome::Rejected
            }
        } else {
            let queued = owner.queue(runtime, path);
            Outcome::Staged { queued }
        };
        let changed = matches!(outcome, Outcome::Staged { queued: true });
        self.image_reply(client_id, id, outcome);
        changed
    }
}

impl Owner {
    fn queue(&self, runtime: Option<&TerminalRuntime>, path: &str) -> bool {
        runtime
            .filter(|r| r.runtime_identity() == self.runtime)
            .is_some_and(|runtime| {
                if runtime.try_send_paste(path.to_owned()).is_err() {
                    return false;
                }
                runtime.scroll_reset();
                true
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn only_original_live_runtime_can_accept_a_staged_path() {
        let (original, mut input) = TerminalRuntime::test_with_channel(80, 24);
        let (replacement, mut other_input) = TerminalRuntime::test_with_channel(80, 24);
        let owner = Owner {
            target: Target::Pane("1".into()),
            runtime: original.runtime_identity(),
        };
        assert!(!owner.queue(None, "/tmp/image.png"));
        assert!(!owner.queue(Some(&replacement), "/tmp/image.png"));
        assert!(other_input.try_recv().is_err());
        assert!(owner.queue(Some(&original), "/tmp/image.png"));
        assert_eq!(&input.try_recv().unwrap()[..], b"/tmp/image.png");
        assert!(input.try_recv().is_err());
        drop(input);
        assert!(!owner.queue(Some(&original), "/tmp/image.png"));
    }
}
