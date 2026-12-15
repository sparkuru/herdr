//! Per-connection, read-only workspace access. No paths supplied by the
//! frontend are used as roots. Workers never hold a lock while doing I/O.
use super::{HeadlessServer, ServerMessage};
use crate::protocol::files::{self, Action, Payload, Reply, Request};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};

static READERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(8);

#[derive(Default)]
pub(crate) struct Session {
    running: Option<Arc<AtomicBool>>,
    roots: Arc<Mutex<Roots>>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.cancel();
    }
}
impl Session {
    fn cancel(&mut self) {
        if let Some(previous) = self.running.take() {
            previous.store(true, Ordering::Release);
        }
    }
}

#[derive(Default)]
struct Roots {
    pins: HashMap<String, PathBuf>,
    current: Option<(String, PathBuf)>,
    token: u64,
}

impl Roots {
    fn select(
        &mut self,
        space: String,
        cwd: Option<PathBuf>,
        action: &Action,
    ) -> Result<(PathBuf, Payload), String> {
        if let Action::Pin { token, pinned } = action {
            let Some((owner, path)) = &self.current else {
                return Err("Folder changed".into());
            };
            if owner != &space || *token != self.token {
                return Err("Folder changed".into());
            }
            if *pinned {
                self.pins.insert(space.clone(), path.clone());
            } else {
                self.pins.remove(&space);
            }
        }
        let pin = self.pins.get(&space);
        let path = pin
            .cloned()
            .or(cwd)
            .filter(|p| p.is_absolute())
            .ok_or("No working directory")?;
        let next = (space.clone(), path.clone());
        if self.current.as_ref() != Some(&next) {
            self.current = Some(next);
            self.token = self.token.wrapping_add(1);
        }
        if matches!(action,Action::Fetch{token,..} if *token!=self.token) {
            return Err("Folder changed".into());
        }
        Ok((
            path.clone(),
            Payload::Context {
                token: self.token,
                root: path.display().to_string(),
                pinned: pin.is_some(),
            },
        ))
    }
}

impl HeadlessServer {
    pub(super) fn file_request(&mut self, client_id: u64, data: String) {
        let Ok(Request { boot, id, action }) = serde_json::from_str(&data) else {
            return;
        };
        if boot != self.client_shell_boot_id {
            return;
        }
        let Some(client) = self.clients.get_mut(&client_id) else {
            return;
        };
        client.files.cancel();
        if matches!(action, Action::Cancel) || !client.is_active_shell_client() {
            return;
        }
        let Some(writer) = client.writer.as_ref().map(|w| w.control.clone()) else {
            return;
        };
        let cancelled = Arc::new(AtomicBool::new(false));
        client.files.running = Some(cancelled.clone());
        let roots = client.files.roots.clone();
        let target = self.shell_focus_target(client_id).and_then(|focus| {
            let workspace = self.app.state.workspaces.get(focus.workspace_index)?;
            let runtime = self.app.state.runtime_for_pane_in_workspace(
                &self.app.terminal_runtimes,
                focus.workspace_index,
                focus.pane_id,
            )?;
            Some((
                workspace.state_identity.key.clone(),
                runtime.reported_cwd(),
                runtime.child_pid(),
            ))
        });
        let send = move |result| {
            let Ok(mut data) = serde_json::to_string(&Reply { id, result }) else {
                return;
            };
            if data.len() > files::LIMIT {
                data = serde_json::to_string(&Reply {
                    id,
                    result: Err("Result too large".into()),
                })
                .unwrap_or_default();
            }
            let message = ServerMessage::EndpointControl {
                kind: files::RESPONSE.into(),
                data,
            };
            if let Ok(frame) = Self::frame_server_message(&message) {
                let _ = writer.send(frame);
            }
        };
        let Ok(permit) = READERS.try_acquire() else {
            send(Err("File reader busy".into()));
            return;
        };
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let result = (|| {
                let (space, reported, pid) = target.ok_or("No active pane")?;
                let probe_pid = pid.filter(|_| reported.is_none());
                let cwd =
                    reported.or_else(|| probe_pid.and_then(crate::platform::pane_process_cwd));
                let (root, context) = {
                    let mut state = roots.lock().map_err(|_| "Folder unavailable")?;
                    if cancelled.load(Ordering::Acquire) {
                        return Err("Cancelled".into());
                    }
                    state.select(space, cwd, &action)?
                };
                match action {
                    Action::Fetch { query, .. } => {
                        let data = crate::remote_files::execute(&root, query, &cancelled)?;
                        if matches!(context, Payload::Context { pinned: false, .. })
                            && probe_pid.is_some_and(|pid| {
                                crate::platform::pane_process_cwd(pid).as_ref() != Some(&root)
                            })
                        {
                            return Err("Folder changed".into());
                        }
                        Ok(Payload::Data(data))
                    }
                    _ => Ok(context),
                }
            })();
            if !cancelled.load(Ordering::Acquire) {
                send(result);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn workspace_files_pins_and_tokens_are_scoped_to_the_space() {
        let mut roots = Roots::default();
        let base = std::env::temp_dir();
        let a = base.join("a");
        let b = base.join("b");
        roots
            .select("one".into(), Some(a.clone()), &Action::Context)
            .unwrap();
        let pin = Action::Pin {
            token: roots.token,
            pinned: true,
        };
        assert_eq!(
            roots.select("one".into(), Some(b.clone()), &pin).unwrap().0,
            a
        );
        assert!(roots.select("two".into(), Some(b.clone()), &pin).is_err());
        assert_eq!(
            roots
                .select("two".into(), Some(b.clone()), &Action::Context)
                .unwrap()
                .0,
            b
        );
        assert_eq!(
            roots
                .select("one".into(), None, &Action::Context)
                .unwrap()
                .0,
            a
        );
        assert!(roots.select("one".into(), Some(b), &pin).is_err());
    }
}
