//! Per-connection approvals and origin-specific projections. A browser revision
//! is never a transfer generation, and a path alone never identifies a pane.
use super::{next_id, RemoteBrowser};
use crate::client::remote_browser::TransferAction;
use crate::protocol::files::{BatchItem, BatchRequest, Commitment};
use std::{collections::VecDeque, path::Path};

#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct Origin {
    workspace: String,
    pane: String,
    pub(super) root: String,
    pub(super) pinned: bool,
}

#[derive(Default)]
pub(super) struct Ownership {
    pub(super) supported: bool,
    pub(super) tree: bool,
    pub(super) visible: Option<Origin>,
    parked: VecDeque<(Origin, Box<RemoteBrowser>)>,
    pub(super) batch: Option<Batch>,
}

pub(super) struct Batch {
    pub(super) origin: Origin,
    pub(super) id: u64,
    pub(super) token: u64,
    pub(super) revoked: bool,
    pub(super) upload: bool,
    pub(super) tree: bool,
    pub(super) proofs: Vec<Proof>,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct Proof {
    pub(super) operation: u64,
    pub(super) action: TransferAction,
    pub(super) item: BatchItem,
    pub(super) source: Option<super::Source>,
    pub(super) remaining: Commitment,
}

pub(super) struct Claim {
    pub(super) batch: u64,
    pub(super) operation: u64,
    pub(super) request: BatchRequest,
    pub(super) source: Option<super::Source>,
}

pub(super) fn destination(directory: &str, local: &str) -> Option<String> {
    let name = Path::new(local).file_name()?.to_str()?;
    Some(if directory.is_empty() {
        name.to_owned()
    } else {
        format!("{directory}/{name}")
    })
}

fn item(action: &TransferAction, size: Option<u64>) -> Option<BatchItem> {
    Some(match action {
        TransferAction::Upload { directory, local } => {
            BatchItem::Upload(destination(directory, local)?)
        }
        TransferAction::BatchDownload {
            remote, dir: true, ..
        } => BatchItem::Directory(remote.clone()),
        TransferAction::Download { remote, .. } | TransferAction::BatchDownload { remote, .. } => {
            match size {
                Some(size) => BatchItem::File(remote.clone(), size),
                None => BatchItem::Download(remote.clone()),
            }
        }
        _ => return None,
    })
}

impl Ownership {
    pub(super) fn needs_context(&self) -> bool {
        self.supported && self.visible.is_none()
    }

    pub(super) fn park(&mut self, browser: &mut RemoteBrowser) {
        let Some(origin) = self.visible.take() else {
            return;
        };
        if let Some(mut view) = browser.detach_transfers() {
            view.set_root(origin.root.clone());
            self.parked.push_front((origin, view));
            // Bound finished histories without ever evicting the live queue.
            if self.parked.len() > 16 {
                let last = self.parked.len() - 1;
                let live = self
                    .batch
                    .as_ref()
                    .is_some_and(|b| b.origin == self.parked[last].0);
                self.parked.remove(last - usize::from(live));
            }
        }
    }

    pub(super) fn context(
        &mut self,
        browser: &mut RemoteBrowser,
        workspace: Option<&str>,
        pane: Option<&str>,
        root: String,
        pinned: bool,
    ) {
        self.park(browser);
        browser.resume_root(pinned, root.clone(), true);
        let (Some(workspace), Some(pane)) = (workspace, pane) else {
            return;
        };
        let origin = Origin {
            workspace: workspace.into(),
            pane: pane.into(),
            root,
            pinned,
        };
        if let Some(batch) = &mut self.batch {
            if batch.origin.workspace == workspace
                && batch.origin.pane == pane
                && batch.origin != origin
            {
                batch.revoked = true;
                browser.path_notice("Transfer stopped · folder changed");
            }
        }
        if let Some(index) = self.parked.iter().position(|(key, _)| key == &origin) {
            if let Some((_, view)) = self.parked.remove(index) {
                browser.attach_transfers(*view);
            }
        }
        self.visible = Some(origin);
    }

    pub(super) fn background(&mut self) -> Option<&mut RemoteBrowser> {
        let batch = self.batch.as_ref()?;
        self.parked
            .iter_mut()
            .find(|(key, _)| key == &batch.origin)
            .map(|(_, view)| view.as_mut())
    }

    pub(super) fn approve(
        &mut self,
        token: Option<u64>,
        first: &TransferAction,
        browser: &RemoteBrowser,
    ) -> Option<()> {
        let origin = self.visible.clone()?;
        let id = next_id();
        let mut remaining = [0; 32];
        let queue = browser.queued_transfers();
        let mut proofs = Vec::with_capacity(queue.len() + 1);
        for action in std::iter::once(first).chain(queue).rev() {
            let index = queue.len() - proofs.len();
            let size = browser.reviewed_size(index);
            let source = browser.reviewed_upload(index);
            let item = match source {
                Some(source) if self.tree && &source.action == action => source.item(),
                Some(_) => return None,
                None if self.tree && matches!(action, TransferAction::Upload { .. }) => {
                    return None
                }
                None => item(action, size)?,
            };
            // Reserve a contiguous, increasing sequence within this batch.
            let operation = (index + 1) as u64;
            let head = item.commit(operation, remaining);
            proofs.push(Proof {
                operation,
                action: action.clone(),
                item,
                source: source.cloned(),
                remaining,
            });
            remaining = head;
        }
        self.batch = Some(Batch {
            origin,
            token: token?,
            id,
            revoked: false,
            upload: matches!(first, TransferAction::Upload { .. }),
            tree: browser.reviewed_upload(0).is_some(),
            proofs,
        });
        Some(())
    }
}

impl Batch {
    pub(super) fn claim(&mut self, action: &TransferAction) -> Option<Claim> {
        // Check the local source/destination too, without sending it to the server.
        let proof = self.proofs.pop().filter(|p| &p.action == action)?;
        Some(Claim {
            batch: self.id,
            operation: proof.operation,
            source: proof.source,
            request: BatchRequest::Select {
                token: (proof.operation == 1).then_some(self.token),
                item: proof.item,
                remaining: proof.remaining,
            },
        })
    }
}
