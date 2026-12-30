//! One bounded, unpublished buffer per client. Only Commit calls the writer.
//! A receipt survives a connection drop, but never authorizes a path.
use super::{Mutex, PathBuf, Roots, Target};
use crate::protocol::files::edit::{digest, Response, Step, BLOCK, LIMIT};
use crate::remote_files::edit::{open, save, Snapshot, Version};
use base64::{engine::general_purpose::STANDARD, Engine};
use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(1);
static RECENT: Mutex<VecDeque<Receipt>> = Mutex::new(VecDeque::new());

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Binding {
    owner: Target,
    pub(super) root: PathBuf,
    local: bool,
    boot: String,
}

impl Binding {
    /// Keep the filesystem root in the no-follow walk, including ancestors
    /// of the linked file. A link never borrows the browser's root grant.
    pub(super) fn for_link(
        owner: Target,
        absolute: &str,
        boot: String,
    ) -> Result<(Self, String), String> {
        let path = Path::new(absolute);
        let root = path
            .ancestors()
            .last()
            .filter(|root| root.is_absolute())
            .ok_or("Invalid document path")?;
        let relative = path
            .strip_prefix(root)
            .map_err(|_| "Invalid document path")?
            .to_str()
            .ok_or("Invalid document path")?
            .replace(std::path::MAIN_SEPARATOR, "/");
        if !crate::remote_files::valid(&relative) {
            return Err("Invalid document path".into());
        }
        Ok((
            Self {
                owner,
                root: root.to_path_buf(),
                local: false,
                boot,
            },
            relative,
        ))
    }

    pub(super) fn owned_by(&self, owner: &Target) -> bool {
        &self.owner == owner
    }

    // An edit may only consume an already-issued Context. It cannot move
    // the browsing root or establish a provider by guessing its next token.
    pub(super) fn resolve(
        roots: &Mutex<Roots>,
        owner: Target,
        token: u64,
        local: bool,
        saved_pin: Option<PathBuf>,
        cwd: Option<PathBuf>,
        boot: String,
    ) -> Result<(Self, bool), String> {
        let state = roots.lock().map_err(|_| "Folder unavailable")?;
        let (target, root) = state.current.as_ref().ok_or("Folder changed")?;
        let pin = state.pins.get(&owner.space);
        if target != &owner
            || token != state.token
            || (local && saved_pin.as_ref() != pin)
            || pin.or(cwd.as_ref()) != Some(root)
        {
            return Err("Folder changed".into());
        }
        Ok((
            Self {
                owner,
                root: root.clone(),
                local,
                boot,
            },
            pin.is_some(),
        ))
    }
}

struct Receipt {
    operation: u64,
    binding: Binding,
    path: String,
    version: Version,
}

struct Draft {
    operation: u64,
    token: u64,
    binding: Binding,
    path: String,
    expected: Version,
    size: usize,
    hash: [u8; 32],
    bytes: Vec<u8>,
}

#[derive(Default)]
pub(super) struct Slot(Option<Draft>);

fn read(binding: &Binding, path: &str) -> Result<Snapshot, String> {
    if !crate::remote_files::valid(path) {
        return Err("Invalid document path".into());
    }
    open(&binding.root, Path::new(path)).map_err(|e| e.to_string())
}

fn version(value: &Version) -> Result<String, String> {
    serde_json::to_string(value).map_err(|e| e.to_string())
}

fn saved(operation: u64, snapshot: Snapshot) -> Result<Response, String> {
    Ok(Response::Saved {
        operation,
        version: version(&snapshot.version)?,
        digest: digest(&snapshot.bytes),
    })
}

impl Slot {
    pub(super) fn run(
        &mut self,
        binding: Binding,
        token: u64,
        step: Step,
        current: impl Fn() -> bool,
    ) -> Result<Response, String> {
        if !current() {
            return Err("Folder changed".into());
        }
        match step {
            Step::Open { path } => {
                let snapshot = read(&binding, &path)?;
                if !current() {
                    return Err("Folder changed".into());
                }
                Ok(Response::Document {
                    path,
                    version: version(&snapshot.version)?,
                    size: snapshot.bytes.len(),
                    digest: digest(&snapshot.bytes),
                    base64: STANDARD.encode(snapshot.bytes),
                })
            }
            Step::Begin {
                path,
                version,
                size,
                digest,
            } => {
                if size > LIMIT {
                    return Err("Edit exceeds 64 KiB".into());
                }
                let expected: Version =
                    serde_json::from_str(&version).map_err(|_| "Invalid file version")?;
                if read(&binding, &path)?.version != expected {
                    return Err("Edit conflict: file changed. Reopen and compare".into());
                }
                if !current() {
                    return Err("Folder changed".into());
                }
                let operation = NEXT.fetch_add(1, Ordering::Relaxed);
                self.0 = Some(Draft {
                    operation,
                    binding,
                    token,
                    path,
                    expected,
                    size,
                    hash: digest,
                    bytes: Vec::with_capacity(size),
                });
                Ok(Response::Accepted {
                    operation,
                    offset: 0,
                })
            }
            Step::Append {
                operation,
                offset,
                base64,
            } => {
                let draft = self.draft(&binding, token, operation)?;
                let bytes = STANDARD.decode(base64).map_err(|_| "Invalid edit block")?;
                if offset != draft.bytes.len()
                    || bytes.is_empty()
                    || bytes.len() > BLOCK
                    || bytes.len() > draft.size - draft.bytes.len()
                {
                    return Err("Invalid edit offset or size".into());
                }
                draft.bytes.extend(bytes);
                Ok(Response::Accepted {
                    operation,
                    offset: draft.bytes.len(),
                })
            }
            Step::Commit { operation } => {
                self.draft(&binding, token, operation)?;
                let draft = self.0.take().ok_or("Expired save")?;
                if draft.bytes.len() != draft.size || digest(&draft.bytes) != draft.hash {
                    return Err("Incomplete or corrupt save".into());
                }
                if !current() {
                    return Err("Folder changed".into());
                }
                let snapshot = save(
                    &binding.root,
                    Path::new(&draft.path),
                    &draft.expected,
                    &draft.bytes,
                )
                .map_err(|e| e.to_string())?;
                if snapshot.bytes != draft.bytes {
                    return Err("Save result unknown. Compare before retrying".into());
                }
                let mut recent = RECENT.lock().map_err(|_| "Save result unknown")?;
                if recent.len() >= 128 {
                    recent.pop_front();
                }
                recent.push_back(Receipt {
                    operation,
                    binding,
                    path: draft.path,
                    version: snapshot.version.clone(),
                });
                saved(operation, snapshot)
            }
            Step::Result { operation, path } => {
                let expected = RECENT
                    .lock()
                    .map_err(|_| "Save result unavailable")?
                    .iter()
                    .find(|r| r.operation == operation && r.binding == binding && r.path == path)
                    .map(|r| r.version.clone())
                    .ok_or("No verified save receipt")?;
                let snapshot = read(&binding, &path)?;
                if !current() || snapshot.version != expected {
                    return Err("Edit conflict: saved file changed. Reopen and compare".into());
                }
                saved(operation, snapshot)
            }
        }
    }

    fn draft(
        &mut self,
        binding: &Binding,
        token: u64,
        operation: u64,
    ) -> Result<&mut Draft, String> {
        self.0
            .as_mut()
            .filter(|d| d.operation == operation && d.token == token && &d.binding == binding)
            .ok_or_else(|| "Save expired or folder changed".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::files::Action;
    use std::fs;

    #[tokio::test]
    async fn linked_document_uses_root_walk_and_rejects_external_changes() {
        if !crate::protocol::files::edit::SUPPORTED {
            return;
        }
        let (runtime, _rx) = crate::terminal::TerminalRuntime::test_with_channel(80, 24);
        let owner = Target {
            space: "link-space".into(),
            pane: crate::layout::PaneId::from_raw(9),
            runtime: runtime.runtime_identity(),
        };
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "herdr-link-edit-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        let path = root.join("doc");
        fs::write(&path, b"\xef\xbb\xbfsource\r\n").unwrap();
        let (binding, relative) =
            Binding::for_link(owner, path.to_str().unwrap(), "boot".into()).unwrap();
        let mut slot = Slot::default();
        let Response::Document {
            version, base64, ..
        } = slot
            .run(
                binding.clone(),
                1,
                Step::Open {
                    path: relative.clone(),
                },
                || true,
            )
            .unwrap()
        else {
            panic!("expected original bytes")
        };
        assert_eq!(STANDARD.decode(base64).unwrap(), b"\xef\xbb\xbfsource\r\n");
        fs::write(&path, b"external").unwrap();
        assert!(slot
            .run(
                binding,
                1,
                Step::Begin {
                    path: relative,
                    version,
                    size: 5,
                    digest: digest(b"draft"),
                },
                || true
            )
            .is_err());
        assert_eq!(fs::read(&path).unwrap(), b"external");
        #[cfg(unix)]
        {
            let link = root.join("link");
            std::os::unix::fs::symlink(&root, &link).unwrap();
            let (linked, linked_path) = Binding::for_link(
                Target {
                    space: "link-space".into(),
                    pane: crate::layout::PaneId::from_raw(9),
                    runtime: runtime.runtime_identity(),
                },
                link.join("doc").to_str().unwrap(),
                "boot".into(),
            )
            .unwrap();
            assert!(slot
                .run(linked, 2, Step::Open { path: linked_path }, || true)
                .is_err());
            fs::remove_file(link).unwrap();
        }
        fs::remove_file(path).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[tokio::test]
    async fn workspace_files_edit_requires_issued_root_provider_and_runtime() {
        let (runtime, _rx) = crate::terminal::TerminalRuntime::test_with_channel(80, 24);
        let (other, _rx2) = crate::terminal::TerminalRuntime::test_with_channel(80, 24);
        let owner = Target {
            space: "one".into(),
            pane: crate::layout::PaneId::from_raw(7),
            runtime: runtime.runtime_identity(),
        };
        let root = std::env::temp_dir();
        let mut roots = Roots::default();
        roots
            .select(owner.clone(), Some(root.clone()), &Action::Context)
            .unwrap();
        let token = roots.token;
        let roots = Mutex::new(roots);
        let resolve = |target, id, pin, cwd| {
            Binding::resolve(&roots, target, id, true, pin, Some(cwd), "boot".into())
        };
        assert!(resolve(owner.clone(), token, None, root.clone()).is_ok());
        assert!(resolve(owner.clone(), token + 1, None, root.clone()).is_err());
        assert!(resolve(owner.clone(), token, None, root.join("other")).is_err());
        assert!(resolve(owner.clone(), token, Some(root.clone()), root.clone()).is_err());
        let replacement = Target {
            runtime: other.runtime_identity(),
            ..owner
        };
        assert!(resolve(replacement, token, None, root).is_err());

        let mut session = super::super::Session::default();
        let edit = Action::Edit {
            token,
            step: Step::Open { path: "doc".into() },
        };
        assert!(!session.accept_provider(&edit, true));
        assert!(session.accept_provider(&Action::LocalContext, true));
        assert!(!session.accept_provider(&edit, false));
    }

    #[tokio::test]
    async fn workspace_files_edit_complete_commit_lost_reply_and_external_conflict() {
        if !crate::protocol::files::edit::SUPPORTED {
            return;
        }
        let (runtime, _rx) = crate::terminal::TerminalRuntime::test_with_channel(80, 24);
        for local in [true, false] {
            let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
                "herdr-save-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&root).unwrap();
            let path = root.join("doc");
            let original = b"\xef\xbb\xbfhello\r\n";
            fs::write(&path, original).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
                fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
            }
            let binding = || Binding {
                owner: Target {
                    space: "one".into(),
                    pane: crate::layout::PaneId::from_raw(7),
                    runtime: runtime.runtime_identity(),
                },
                root: root.clone(),
                local,
                boot: "boot".into(),
            };
            let mut slot = Slot::default();
            let open = Step::Open { path: "doc".into() };
            let Response::Document {
                version, base64, ..
            } = slot.run(binding(), 1, open, || true).unwrap()
            else {
                panic!("expected a document");
            };
            assert_eq!(STANDARD.decode(base64).unwrap(), original);
            let bytes = vec![b'a'; LIMIT];
            let begin = |version: String| Step::Begin {
                path: "doc".into(),
                version,
                size: bytes.len(),
                digest: digest(&bytes),
            };
            let prepare = |slot: &mut Slot, token, version| {
                let Response::Accepted { operation, .. } =
                    slot.run(binding(), token, begin(version), || true).unwrap()
                else {
                    panic!("expected acceptance");
                };
                operation
            };
            let partial = prepare(&mut slot, 1, version.clone());
            assert!(slot
                .run(binding(), 1, Step::Commit { operation: partial }, || true)
                .is_err());
            assert_eq!(fs::read(&path).unwrap(), original);
            // Revoke the grant during the version read. No draft may survive.
            let current = std::cell::Cell::new(true);
            assert!(slot
                .run(binding(), 2, begin(version.clone()), || current
                    .replace(false))
                .is_err());
            assert!(slot.0.is_none());
            // A new grant on return may use the original, unchanged baseline.
            let operation = prepare(&mut slot, 3, version.clone());
            let append = |offset| Step::Append {
                operation,
                offset,
                base64: STANDARD.encode(&bytes[..BLOCK]),
            };
            assert!(slot.run(binding(), 2, append(0), || true).is_err());
            assert!(slot.run(binding(), 3, append(1), || true).is_err());
            for offset in (0..LIMIT).step_by(BLOCK) {
                slot.run(binding(), 3, append(offset), || true).unwrap();
            }
            let commit = || Step::Commit { operation };
            assert!(slot.run(binding(), 1, commit(), || true).is_err());
            assert_eq!(fs::read(&path).unwrap(), original);
            slot.run(binding(), 3, commit(), || true).unwrap();
            assert!(slot.run(binding(), 3, commit(), || true).is_err());
            assert_eq!(fs::read(&path).unwrap(), bytes);
            let mut reconnect = Slot::default();
            let result = || Step::Result {
                operation,
                path: "doc".into(),
            };
            let Response::Saved { version: next, .. } =
                reconnect.run(binding(), 9, result(), || true).unwrap()
            else {
                panic!("receipt not recovered");
            };
            assert_ne!(next, version);
            assert!(reconnect
                .run(binding(), 9, begin(version), || true)
                .is_err());
            fs::write(&path, b"external").unwrap();
            assert!(reconnect.run(binding(), 9, result(), || true).is_err());
            assert!(reconnect.run(binding(), 9, begin(next), || true).is_err());
            assert_eq!(fs::read(&path).unwrap(), b"external");
            fs::remove_file(path).unwrap();
            fs::remove_dir(root).unwrap();
        }
    }
}
