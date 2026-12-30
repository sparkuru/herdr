//! One independently replaceable record per standard session. Writers never
//! need the coordinator lock (a launcher may be waiting for this server).
//! Neither the directory listing nor a saved layout alone grants eligibility.
use super::*;
use sha2::{Digest, Sha256};

#[derive(Deserialize, Serialize)]
struct Active {
    name: Option<String>,
    #[cfg_attr(
        windows,
        serde(deserialize_with = "crate::platform::handoff::read_boot")
    )]
    boot: String,
}

fn path(dir: &Path, api: &Path) -> PathBuf {
    dir.join(format!(
        "active-{:x}",
        Sha256::digest(api.as_os_str().as_encoded_bytes())
    ))
}

fn read(dir: &Path, api: &Path) -> io::Result<Option<Active>> {
    let file = path(dir, api);
    match fs::symlink_metadata(&file) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Ok(meta) if meta.is_file() && meta.len() <= 4096 => {}
        _ => return Err(io::Error::other("invalid active session record")),
    }
    let record: Active = serde_json::from_slice(&fs::read(file)?)?;
    if let Some(name) = &record.name {
        session::validate_name(name).map_err(io::Error::other)?;
    }
    if !valid_boot(&record.boot) || api != session::api_socket_path_for(record.name.as_deref()) {
        return Err(io::Error::other("invalid active session identity"));
    }
    Ok(Some(record))
}

fn publish(dir: &Path, api: &Path, record: &Active) -> io::Result<()> {
    let tmp = dir.join(nonce()?);
    let mut file = platform::create_private_state_file(&tmp)?;
    let result = (|| {
        file.write_all(&serde_json::to_vec(record)?)?;
        file.sync_all()?;
        drop(file);
        platform::replace_file(&tmp, &path(dir, api))?;
        platform::sync_parent_directory(dir)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

pub(super) fn forget(dir: &Path, api: &Path) -> io::Result<()> {
    match fs::remove_file(path(dir, api)) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Ok(()) => platform::sync_parent_directory(dir),
        Err(err) => Err(err),
    }
}

pub(in crate::server) fn register() -> io::Result<()> {
    let target = Target::active();
    if target.standard() {
        publish(
            &directory()?,
            &target.api,
            &Active {
                name: target.name,
                boot: boot_id()?,
            },
        )?;
    }
    Ok(())
}

pub(in crate::server) fn stopped() -> io::Result<()> {
    let target = Target::active();
    if target.standard() {
        forget(&directory()?, &target.api)?;
    }
    Ok(())
}

pub(super) fn previous(dir: &Path, api: &Path, boot: &str) -> io::Result<Option<String>> {
    Ok(read(dir, api)?.filter(|r| r.boot != boot).map(|r| r.boot))
}

// A cold takeover may rewrite both layouts, even on a single-session launch.
// Neither endpoint may have been restarted since that journal was written.
pub(in crate::server) fn verify_previous(api: &Path, expected: &str) -> io::Result<()> {
    let record = read(&directory()?, api)?
        .filter(|r| r.boot == expected)
        .ok_or_else(|| io::Error::other("takeover active session identity changed"))?;
    let target = Target {
        api: api.to_owned(),
        client: session::client_socket_path_for(record.name.as_deref()),
        name: record.name,
    };
    if target.running()? {
        return Err(io::Error::other("takeover participant already running"));
    }
    Ok(())
}

// A stopped server from an earlier boot has no surviving owner. A missing
// socket on this boot, however, might only mean the service crashed.
pub(super) fn cancel_previous(api: &Path) -> io::Result<bool> {
    let dir = directory()?;
    let Some(record) = read(&dir, api)? else {
        return Ok(false);
    };
    if record.boot == boot_id()? {
        return Ok(false);
    }
    let (api, client) =
        stop_all::raw_session_paths(record.name.as_deref()).map_err(io::Error::other)?;
    if (Target {
        name: record.name,
        api: api.clone(),
        client,
    })
    .running()?
    {
        return Ok(false);
    }
    forget(&dir, &api)?;
    Ok(true)
}

// The default session follows normal foreground startup. Reserve background
// launches in the same durable index as waiting sessions, under the same lock.
// A failed launch remains retryable even if its coordinator disappears.
pub(super) fn enqueue(index: &mut Index, boot: &str, errors: &mut Vec<String>) -> io::Result<()> {
    let dir = directory()?;
    let before = index.entries.len();
    for name in stop_all::session_names(errors).into_iter().flatten() {
        let api = session::api_socket_path_for(Some(&name));
        if index.get(&api).is_some() {
            continue;
        }
        let prior = previous(&dir, &api, boot);
        if matches!(prior, Ok(None)) {
            continue;
        }
        // Do not reserve a launch for a conflicted participant. In particular
        // a damaged marker for this pair must not prevent foreground startup.
        if let Err(error) = reconcile_takeover(&api) {
            eprintln!("{name}: takeover recovery pending: {error}");
            continue;
        }
        let Some(previous) = prior? else { continue };
        let (api, client) = stop_all::raw_session_paths(Some(&name)).map_err(io::Error::other)?;
        let target = Target {
            name: Some(name),
            api,
            client,
        };
        if target.running()? {
            continue;
        }
        index.entries.push(Entry {
            target,
            source: nonce()?,
            batch: nonce()?,
            boot: previous,
            all: true,
            progress: Progress::Cold,
            #[cfg(windows)]
            live_pid: None,
        });
    }
    if index.entries.len() != before {
        index.save()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_reboot_rejects_ambiguous_boot_and_skips_old_ticket_formats() {
        let boot = "00000000-0000-0000-0000-000000000001";
        let old = "00000000-0000-0000-0000-000000000002";
        let record = serde_json::json!({
            "recovery": {"boot": boot}, "supervisors": "obsolete format"
        });
        let bytes = serde_json::to_vec(&record).unwrap();
        assert!(!runtime_from_this_boot(&bytes, old).unwrap());
        assert!(runtime_from_this_boot(&bytes, boot).unwrap());
        for invalid in [r#"{}"#, r#"{"recovery":{"boot":"unknown"}}"#] {
            assert!(runtime_from_this_boot(invalid.as_bytes(), boot).is_err());
        }
    }
}
