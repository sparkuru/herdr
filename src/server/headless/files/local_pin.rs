//! Share the local Files plugin's Space-keyed JSON pins, including its
//! ASCII-only reader. Only the bounded file worker accesses these paths.
use super::{Action, AtomicBool, Mutex, Ordering, Roots, Target};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;

const MAX_PIN_BYTES: u64 = 65536;

pub(super) fn resolve(
    roots: &Mutex<Roots>,
    owner: &Target,
    action: &Action,
    cancelled: &AtomicBool,
) -> Result<Option<PathBuf>, String> {
    let dir = crate::plugin_paths::plugin_state_dir("fork.files");
    resolve_in(&dir, roots, owner, action, cancelled)
}

fn resolve_in(
    dir: &Path,
    roots: &Mutex<Roots>,
    owner: &Target,
    action: &Action,
    cancelled: &AtomicBool,
) -> Result<Option<PathBuf>, String> {
    if owner.space.len() != 64
        || !owner
            .space
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    {
        return Err("Space identity unavailable".into());
    }
    let file = dir.join(format!("pin-{}.json", owner.space));
    let saved = load(&file).map_err(|err| format!("Pin unavailable: {err}"))?;
    let Action::LocalPin {
        token,
        pinned,
        path,
    } = action
    else {
        return Ok(saved);
    };
    let base = {
        let state = roots.lock().map_err(|_| "Folder unavailable")?;
        let (target, root) = state.current.as_ref().ok_or("Folder changed")?;
        if owner != target
            || state.token != *token
            || state.pins.get(&owner.space) != saved.as_ref()
        {
            return Err("Folder changed".into());
        }
        root.clone()
    };
    let next = if *pinned {
        match path {
            Some(input) => {
                if input.is_empty() || input.len() > 4096 || input.chars().any(char::is_control) {
                    return Err("Invalid folder path".into());
                }
                let folder = if input == "~" || input.starts_with("~/") {
                    std::env::home_dir()
                        .ok_or("Home folder unavailable")?
                        .join(input.get(2..).unwrap_or_default())
                } else {
                    base.join(input)
                };
                let folder = folder
                    .canonicalize()
                    .map_err(|err| format!("Pin unavailable: {err}"))?;
                if !folder.is_dir() {
                    return Err("Expected a directory".into());
                }
                Some(folder)
            }
            None => Some(base),
        }
    } else {
        None
    };
    if cancelled.load(Ordering::Acquire) {
        return Err("Cancelled".into());
    }
    if saved != next {
        store(&file, next.as_deref()).map_err(|err| format!("Pin failed: {err}"))?;
    }
    Ok(next)
}

fn load(path: &Path) -> io::Result<Option<PathBuf>> {
    let input = match crate::platform::open_preview_file(path) {
        Ok(input) => input,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };
    let metadata = input.metadata()?;
    if !metadata.is_file() || metadata.len() > MAX_PIN_BYTES {
        return Err(io::Error::other("Invalid pin file"));
    }
    let text: String =
        serde_json::from_reader(input.take(MAX_PIN_BYTES)).map_err(io::Error::other)?;
    if !Path::new(&text).is_absolute() || text.chars().any(char::is_control) {
        return Err(io::Error::other("Invalid pinned folder"));
    }
    Ok(Some(text.into()))
}

fn store(file: &Path, pin: Option<&Path>) -> io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let Some(pin) = pin else {
        return fs::remove_file(file);
    };
    let path = pin
        .to_str()
        .ok_or_else(|| io::Error::other("Folder is not UTF-8"))?;
    if !pin.is_absolute() || path.chars().any(char::is_control) {
        return Err(io::Error::other("Invalid pinned folder"));
    }
    let mut ascii = Vec::new();
    for unit in serde_json::to_string(path)
        .map_err(io::Error::other)?
        .encode_utf16()
    {
        if unit <= 127 {
            ascii.push(unit as u8);
        } else {
            write!(ascii, "\\u{unit:04x}")?;
        }
    }
    if ascii.len() > MAX_PIN_BYTES as usize {
        return Err(io::Error::other("Pin path too long"));
    }
    let dir = file
        .parent()
        .ok_or_else(|| io::Error::other("Pin folder unavailable"))?;
    fs::create_dir_all(dir)?;
    let temp = file.with_extension(format!(
        "{}.{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let mut out = crate::platform::create_private_state_file(&temp)?;
    let written = out.write_all(&ascii);
    drop(out);
    if let Err(err) = written.and_then(|()| crate::platform::replace_file(&temp, file)) {
        let _ = fs::remove_file(&temp);
        return Err(err);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn workspace_files_local_provider_cannot_mix_ssh_and_persistent_pins() {
        let mut session = super::super::Session::default();
        assert!(!session.accept_provider(&Action::LocalContext, false));
        assert!(session.accept_provider(&Action::Context, false));
        assert!(!session.accept_provider(&Action::LocalContext, true));
        let mut local = super::super::Session::default();
        assert!(local.accept_provider(&Action::LocalContext, true));
        assert!(!local.accept_provider(&Action::Context, true));
        assert!(!local.accept_provider(&Action::LocalContext, false));
    }

    #[tokio::test]
    async fn workspace_files_local_pin_restores_unicode_and_rejects_stale_tokens() {
        let folder = std::env::temp_dir().join(format!(
            "herdr-local-pin-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&folder).unwrap();
        let nested = folder.join("测试 🦀");
        fs::create_dir(&nested).unwrap();
        let (runtime, _rx) = crate::terminal::TerminalRuntime::test_with_channel(80, 24);
        let owner = Target {
            space: "a".repeat(64),
            pane: crate::layout::PaneId::from_raw(7),
            runtime: runtime.runtime_identity(),
        };
        let roots = Mutex::new(Roots::default());
        let cancelled = AtomicBool::new(false);
        let apply = |action: Action| resolve_in(&folder, &roots, &owner, &action, &cancelled);
        assert_eq!(apply(Action::LocalContext).unwrap(), None);
        let token = {
            let mut state = roots.lock().unwrap();
            state
                .select(owner.clone(), Some(folder.clone()), &Action::LocalContext)
                .unwrap();
            state.token
        };
        let pin = Action::LocalPin {
            token,
            pinned: true,
            path: Some("测试 🦀".into()),
        };
        let path = apply(pin).unwrap().unwrap();
        assert_eq!(path, nested.canonicalize().unwrap());
        let saved = folder.join(format!("pin-{}.json", owner.space));
        assert!(fs::read(&saved).unwrap().is_ascii());
        let fresh = Mutex::new(Roots::default());
        assert_eq!(
            resolve_in(&folder, &fresh, &owner, &Action::LocalContext, &cancelled).unwrap(),
            Some(path.clone())
        );
        let current = {
            let mut state = roots.lock().unwrap();
            state.pins.insert(owner.space.clone(), path);
            state
                .select(owner.clone(), Some(folder.clone()), &Action::LocalContext)
                .unwrap();
            state.token
        };
        let unpin = |token| Action::LocalPin {
            token,
            pinned: false,
            path: None,
        };
        assert!(apply(unpin(token)).is_err());
        assert!(saved.exists());
        assert_eq!(apply(unpin(current)).unwrap(), None);
        assert!(!saved.exists());
        fs::remove_dir(nested).unwrap();
        fs::remove_dir(folder).unwrap();
    }
}
