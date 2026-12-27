//! Private cross-session routing. Keep the host at its original address.
//! Only an authenticated host can confirm a recorded controller generation.
use super::{Controller, Instance, Link, Reply, Status, Ticket};
use crate::platform::workspace_files::upload;
use crate::platform::{private_draft, replace_file, sync_parent_directory};
use crate::session;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Route {
    origin: PathBuf,
    owner: PathBuf,
    pinned_at: u64,
    #[cfg(windows)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) boot: Option<String>,
}

fn check_api(api: &Path) -> io::Result<()> {
    let name = api
        .parent()
        .and_then(Path::file_name)
        .and_then(|s| s.to_str());
    let default = session::api_socket_path_for(None);
    if !api.is_absolute()
        || (api.as_os_str() != default.as_os_str()
            && !name.is_some_and(|name| {
                name != session::DEFAULT_SESSION_NAME
                    && session::validate_name(name).is_ok()
                    && api.as_os_str() == session::api_socket_path_for(Some(name)).as_os_str()
            }))
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

impl Ticket {
    pub(crate) fn pin_origin(&mut self, source_api: &Path) -> io::Result<()> {
        check_api(source_api)?;
        if let Some(route) = &mut self.route {
            check_api(&route.origin)?;
            route.pinned_at = self.generation;
            route.owner = source_api.to_owned();
        } else {
            self.route = Some(Route {
                origin: source_api.to_owned(),
                owner: source_api.to_owned(),
                pinned_at: self.generation,
                #[cfg(windows)]
                boot: None,
            });
        }
        Ok(())
    }

    pub(super) fn origin(&self) -> io::Result<Option<&Path>> {
        let Some(route) = &self.route else {
            return Ok(None);
        };
        check_api(&route.origin)?;
        check_api(&route.owner)?;
        Ok(Some(&route.origin))
    }

    pub(super) fn origin_dir(&self) -> io::Result<Option<PathBuf>> {
        let Some(api) = self.origin()? else {
            return Ok(None);
        };
        let dir = super::records_dir(api)?.ok_or(io::ErrorKind::NotFound)?;
        // Walk every component, including sessions/<name>, without following links.
        upload::directory(&dir)?;
        Ok(Some(dir))
    }

    pub(super) fn local_host(&mut self, api: &Path) -> io::Result<bool> {
        let local = self.origin()?.is_none_or(|origin| origin == api);
        // The coordinator has verified the checkpoint scope. A write-ahead
        // checkpoint may still contain the previous session's route.
        if let Some(route) = &mut self.route {
            check_api(api)?;
            route.owner = api.to_owned();
        }
        Ok(local)
    }

    // Use the *post-transfer* ticket. Never upgrade an old ticket from a
    // probe, even if its PID still matches. The peer number is host-local.
    pub(crate) fn publish_owner(&self, owner_api: &Path) -> io::Result<()> {
        check_api(owner_api)?;
        let origin = self.origin()?.ok_or(io::ErrorKind::InvalidInput)?;
        let dir = self.origin_dir()?.ok_or(io::ErrorKind::NotFound)?;
        let status = self.inspect()?;
        if status.generation != self.generation
            || self
                .route
                .as_ref()
                .is_none_or(|r| self.generation <= r.pinned_at)
            || self.generation < 2
            || status.exit.is_some()
        {
            return Err(io::Error::other("stale supervisor ownership"));
        }
        let peer = status.owner;
        let name = format!("{}.owner", self.host_key());
        if owner_api == origin {
            remove(&dir.join(name))?;
            return sync_parent_directory(&dir);
        }
        let mut saved = self.clone();
        if let Some(route) = &mut saved.route {
            route.owner = owner_api.to_owned();
            #[cfg(windows)]
            {
                route.boot = Some(super::windows::handoff::boot_id()?);
            }
        }
        let data = serde_json::to_vec(&(saved, peer))?;
        if data.len() > LIMIT as usize {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let tmp = format!("{name}.{:032x}.tmp", super::nonce()?);
        private_draft::create(&dir, &tmp, &data)?;
        let path = dir.join(tmp);
        replace_file(&path, &dir.join(name)).inspect_err(|_| {
            let _ = fs::remove_file(&path);
        })?;
        sync_parent_directory(&dir)?;
        // If a transfer beat the first checkpoint, the old registration
        // would otherwise try to rediscover this host at generation 0/1.
        let launch = format!("{}.launch", self.host_key());
        if let Some(bytes) = read_record(&dir, &launch)? {
            let (_, initial): (serde::de::IgnoredAny, Ticket) = serde_json::from_slice(&bytes)
                .map_err(|_| io::Error::other("invalid supervisor launch record"))?;
            if !self.same_host(&initial) || initial.generation != 0 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            remove(&dir.join(launch))?;
            sync_parent_directory(&dir)?;
        }
        Ok(())
    }

    // A successful recovery or same-session live handoff also increments
    // generation. Don't lose a confirmed claim if disk publication fails.
    pub(super) fn refresh_owner(&self) {
        if let Some(route) = &self.route {
            if let Err(error) = self.publish_owner(&route.owner) {
                tracing::warn!(%error, "could not refresh supervisor ownership");
            }
        }
    }

    fn transferred(&self, status: &Status, target: u64) -> bool {
        self.pid == status.pid
            && status.owner == Some(target)
            && self.generation.checked_add(1) == Some(status.generation)
            && status.exit.is_none()
    }
}

const LIMIT: u64 = 64 * 1024;

// The host outlives either server. Only reap a record for this instance.
pub(crate) struct OwnerRecord(pub(crate) PathBuf, pub(crate) Instance);

impl Drop for OwnerRecord {
    fn drop(&mut self) {
        #[cfg(unix)]
        let file = {
            use std::os::unix::fs::OpenOptionsExt;
            // This path is already anchored to the host's private directory FD.
            fs::File::options()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(&self.0)
        };
        #[cfg(windows)]
        let file = {
            let Some(dir) = self.0.parent() else { return };
            let Some(name) = self.0.file_name().and_then(|s| s.to_str()) else {
                return;
            };
            private_draft::read(dir, name)
        };
        let Ok(file) = file else { return };
        if !file
            .metadata()
            .is_ok_and(|m| m.is_file() && m.len() <= LIMIT)
        {
            return;
        }
        let saved: Result<(Ticket, Option<u64>), _> = serde_json::from_reader(file.take(LIMIT + 1));
        if saved.is_ok_and(|(t, _)| t.instance == self.1) {
            let _ = fs::remove_file(&self.0);
        }
    }
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn read_record(dir: &Path, name: &str) -> io::Result<Option<Vec<u8>>> {
    let file = match private_draft::read(dir, name) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() > LIMIT as usize {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Some(bytes))
}

pub(super) fn export_record(
    dir: &Path,
    api: &Path,
    name: &str,
) -> io::Result<Option<(Ticket, Option<u64>)>> {
    if name.len() != 32 || !name.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Ok(None);
    }
    let Some(bytes) = read_record(dir, &format!("{name}.owner"))? else {
        return Ok(None);
    };
    let (ticket, peer): (Ticket, Option<u64>) = serde_json::from_slice(&bytes)
        .map_err(|_| io::Error::other("invalid supervisor ownership record"))?;
    let Some(route) = &ticket.route else {
        return Ok(None);
    };
    if ticket.name != name
        || ticket.origin()? != Some(api)
        || route.owner == api
        || ticket.generation < 2
        || ticket.generation <= route.pinned_at
    {
        return Ok(None);
    }
    Ok(Some((ticket, peer)))
}

pub(super) fn exported(dir: &Path, api: &Path, name: &str) -> io::Result<bool> {
    let Some((ticket, peer)) = export_record(dir, api, name)? else {
        return Ok(false);
    };
    Ok(matches_record(&ticket, peer, &ticket.inspect()?))
}

// A disconnected owner keeps the same generation until the next claim.
fn matches_record(ticket: &Ticket, peer: Option<u64>, status: &Status) -> bool {
    status.pid == ticket.pid
        && status.generation == ticket.generation
        && (status.owner.is_none() || status.owner == peer)
}

impl Link {
    pub(crate) fn standby(&self) -> io::Result<(u32, u64)> {
        let mut slot = self.standby.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_some() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let mut conn = self.ticket.connect()?;
        let s = self.ticket.status(&mut conn)?;
        if s.generation != self.ticket.generation || s.owner.is_none() || s.exit.is_some() {
            return Err(io::Error::other("supervisor source changed during prepare"));
        }
        *slot = Some(conn);
        Ok((s.pid, s.connection))
    }

    pub(super) fn claim_controller(&self) -> io::Result<Controller> {
        let mut conn = self
            .standby
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .ok_or(io::ErrorKind::NotConnected)?;
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut ticket = self.ticket.clone();
        loop {
            let s = ticket.status(&mut conn)?;
            if ticket.transferred(&s, s.connection) {
                ticket.generation = s.generation;
                if let Some(route) = &mut ticket.route {
                    route.owner = crate::api::socket_path();
                }
                return Ok(Controller {
                    conn,
                    connection: s.connection,
                    #[cfg(unix)]
                    ack: ticket.cursor,
                    written: s.written,
                    provisional: false,
                    ticket,
                });
            }
            if s.generation != ticket.generation || s.exit.is_some() || Instant::now() >= deadline {
                return Err(io::Error::other("supervisor did not grant ownership"));
            }
            if s.owner.is_none() {
                // Only the existing same-session committed handoff may
                // recover when its source died before promoting this peer.
                if ticket
                    .route
                    .as_ref()
                    .is_some_and(|r| r.owner != crate::api::socket_path())
                {
                    return Err(io::Error::other("cross-session transfer not committed"));
                }
                return Controller::acquire(ticket, conn, s);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Controller {
    pub(super) fn confirm_transfer(&self, reply: io::Result<Reply>, target: u64) -> io::Result<()> {
        if matches!(reply, Ok(Reply::State(ref s)) if self.ticket.transferred(s, target))
            || self.ticket.transferred(&self.ticket.inspect()?, target)
        {
            return Ok(());
        }
        Err(io::Error::other("supervisor did not confirm transfer"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn legacy_ticket() -> Ticket {
        let instance = [11u8; 16];
        let digest = [1u8; 32];
        serde_json::from_value(serde_json::json!({
            "name": "0123456789abcdef0123456789abcdef",
            "instance": instance,
            "pid": 42, "generation": 3, "cursor": 5,
            "host": 17, "start": 9, "digest": digest
        }))
        .unwrap()
    }

    fn status() -> Status {
        Status {
            connection: 13,
            owner: Some(12),
            generation: 4,
            pid: 42,
            rows: 24,
            cols: 80,
            retained: 3,
            end: 8,
            written: 10,
            exit: None,
        }
    }

    #[test]
    fn handoff_origin_survives_checkpoint_and_second_transfer() {
        let a = session::api_socket_path_for(Some("source"));
        let b = session::api_socket_path_for(None);
        let c = session::api_socket_path_for(Some("third"));
        let mut ticket = legacy_ticket();
        assert!(ticket.origin().unwrap().is_none());
        assert!(serde_json::to_value(&ticket)
            .unwrap()
            .get("route")
            .is_none());
        ticket.pin_origin(&a).unwrap();
        ticket.generation += 1;
        let mut restored: Ticket =
            serde_json::from_slice(&serde_json::to_vec(&ticket).unwrap()).unwrap();
        assert!(!restored.local_host(&b).unwrap());
        restored.pin_origin(&b).unwrap();
        assert!(!restored.local_host(&c).unwrap());
        assert_eq!(restored.origin().unwrap(), Some(a.as_path()));
        assert!(restored.local_host(&a).unwrap());
    }

    #[test]
    fn handoff_rejects_foreign_or_substituted_session_path() {
        let mut ticket = legacy_ticket();
        let api = session::api_socket_path_for(None);
        let foreign = api.with_file_name("other").join("herdr.sock");
        assert!(ticket.pin_origin(&foreign).is_err());
        assert!(ticket
            .pin_origin(&api.with_file_name("../herdr.sock"))
            .is_err());
        assert!(ticket
            .pin_origin(&session::api_socket_path_for(Some("default")))
            .is_err());
        ticket.pin_origin(&api).unwrap();
        let mut saved = serde_json::to_value(ticket).unwrap();
        saved["route"]["origin"] = serde_json::to_value(foreign).unwrap();
        let restored: Ticket = serde_json::from_value(saved).unwrap();
        assert!(restored.origin_dir().is_err());
    }

    #[test]
    fn handoff_owner_cleanup_preserves_another_instance() {
        let dir =
            std::env::temp_dir().join(format!("owner-{:032x}", super::super::nonce().unwrap()));
        crate::platform::create_remote_private_dir(&dir).unwrap();
        let ticket = legacy_ticket();
        let name = format!("{}.owner", ticket.host_key());
        let bytes = serde_json::to_vec(&(&ticket, Some(12u64))).unwrap();
        private_draft::create(&dir, &name, &bytes).unwrap();
        let path = dir.join(name);
        drop(OwnerRecord(path.clone(), [22; 16]));
        assert_eq!(fs::read(&path).unwrap(), bytes);
        drop(OwnerRecord(path.clone(), ticket.instance));
        assert!(!path.try_exists().unwrap());
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    #[cfg(windows)]
    fn handoff_exported_conpty_marker_is_scoped_to_origin_and_boot() {
        let dir =
            std::env::temp_dir().join(format!("owner-{:032x}", super::super::nonce().unwrap()));
        crate::platform::create_remote_private_dir(&dir).unwrap();
        let mut ticket = legacy_ticket();
        let a = session::api_socket_path_for(Some("source"));
        let b = session::api_socket_path_for(Some("target"));
        ticket.pin_origin(&a).unwrap();
        ticket.generation += 1;
        let route = ticket.route.as_mut().unwrap();
        route.owner = b.clone();
        let boot = "00000004-0000-8d01-8000-000000000001";
        route.boot = Some(boot.to_owned());
        let name = format!("{}.owner", ticket.host_key());
        let bytes = serde_json::to_vec(&(&ticket, None::<u64>)).unwrap();
        private_draft::create(&dir, &name, &bytes).unwrap();
        assert!(export_record(&dir, &b, ticket.host_key())
            .unwrap()
            .is_none());
        let (saved, _) = export_record(&dir, &a, ticket.host_key()).unwrap().unwrap();
        assert_eq!(saved.route.unwrap().boot.as_deref(), Some(boot));
        drop(OwnerRecord(dir.join(name), ticket.instance));
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn handoff_lost_receipt_and_export_require_exact_generation_and_peer() {
        let mut ticket = legacy_ticket();
        let mut current = status();
        assert!(ticket.transferred(&current, 12));
        assert!(!ticket.transferred(&current, 13));
        assert!(!matches_record(&ticket, Some(12), &current));
        ticket.generation += 1;
        assert!(matches_record(&ticket, Some(12), &current));
        assert!(!matches_record(&ticket, Some(13), &current));
        current.owner = None;
        assert!(matches_record(&ticket, Some(12), &current));
        current.generation += 1;
        assert!(!matches_record(&ticket, Some(12), &current));
        assert!(!ticket.transferred(&current, 12));
        current.owner = Some(12);
        current.pid += 1;
        assert!(!ticket.transferred(&current, 12));
        ticket.generation = u64::MAX;
        assert!(!ticket.transferred(&current, 12));
    }

    #[cfg(unix)]
    #[test]
    fn pty_supervisor_pump_drains_output_after_input_closes() {
        drain_pump_tail(false);
        drain_pump_tail(true);
    }

    #[cfg(unix)]
    fn drain_pump_tail(disconnect: bool) {
        use crate::platform::pty_supervisor::control::{packet, receive, Action, Request, FRAME};
        use std::io::Write;
        use std::os::fd::FromRawFd;
        use std::os::unix::net::{UnixListener, UnixStream};

        let dir = std::env::temp_dir().join(format!("pty-{:032x}", super::super::nonce().unwrap()));
        crate::platform::create_remote_private_dir(&dir).unwrap();
        let mut ticket = legacy_ticket();
        ticket.use_directory(&dir);
        let path = ticket.path().unwrap();
        let listener = UnixListener::bind(&path).unwrap();
        let controller = Controller {
            conn: ticket.connect().unwrap(),
            connection: 11,
            written: 0,
            ack: ticket.cursor,
            provisional: false,
            ticket: ticket.clone(),
        };
        let (mut socket, _) = listener.accept().unwrap();
        let (mut link, fd) = Link::prepare(ticket, Some(controller)).unwrap();
        // SAFETY: prepare returned the unique actor descriptor to this test.
        let mut actor = unsafe { UnixStream::from_raw_fd(fd) };
        let timeout = Some(Duration::from_secs(2));
        socket.set_read_timeout(timeout).unwrap();
        actor.set_read_timeout(timeout).unwrap();
        let mut peer = {
            let mut pump = link.pump.lock().unwrap();
            pump.delivery = super::super::Delivery::Streaming;
            pump.peer.try_clone().unwrap()
        };
        let block = [42; 8192];
        let mut sent = 0;
        loop {
            match peer.write(&block) {
                Ok(0) => panic!("unexpected write zero"),
                Ok(n) => sent += n,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => panic!("{e}"),
            }
        }
        actor.write_all(b"reply").unwrap();
        link.resume();
        let (_, request): (Instance, Request) = receive::<FRAME, _>(&socket).unwrap();
        assert!(matches!(
            request,
            Request::Control {
                action: Action::Write { offset: 0, bytes },
                ..
            } if bytes == b"reply"
        ));
        // The worker holds the pump lock waiting for this receipt. Queries
        // and recovery checkpoints must not acquire that lock or issue RPCs.
        assert_eq!(link.ticket().unwrap().generation, 3);
        socket
            .write_all(&packet::<FRAME>(Reply::Closed).unwrap())
            .unwrap();
        assert!(link.pump.lock().unwrap().input_closed);
        let mut received = vec![0; sent];
        actor.read_exact(&mut received).unwrap();
        assert!(received.iter().all(|byte| *byte == 42));
        peer.write_all(b"last").unwrap();
        if disconnect {
            drop(socket);
        } else {
            peer.shutdown(std::net::Shutdown::Write).unwrap();
        }
        // Mirror the actor's write-before-read ordering with unread output.
        actor.write_all(b"late reply").unwrap();
        let mut tail = Vec::new();
        actor.read_to_end(&mut tail).unwrap();
        assert_eq!(tail, b"last");
        if disconnect {
            assert!(!link.pump.lock().unwrap().host_eof);
        }
        link.release();
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn agent_pool_stop_rejection_keeps_the_same_controller_for_retry() {
        use crate::platform::pty_supervisor::control::{packet, receive, Action, Request, FRAME};
        use std::io::Write;
        use std::os::fd::FromRawFd;
        use std::os::unix::net::{UnixListener, UnixStream};

        let mut ticket = legacy_ticket();
        let mut child = std::process::Command::new("/bin/true").spawn().unwrap();
        ticket.pid = child.id();
        child.wait().unwrap();
        let dir = std::env::temp_dir().join(format!("pty-{:032x}", super::super::nonce().unwrap()));
        crate::platform::create_remote_private_dir(&dir).unwrap();
        ticket.use_directory(&dir);
        let path = ticket.path().unwrap();
        let listener = UnixListener::bind(&path).unwrap();
        let controller = Controller {
            conn: ticket.connect().unwrap(),
            connection: 11,
            written: 0,
            ack: ticket.cursor,
            provisional: false,
            ticket: ticket.clone(),
        };
        let (mut link, fd) = Link::prepare(ticket, Some(controller)).unwrap();
        // SAFETY: prepare returned the unique actor descriptor to this test.
        let _actor = unsafe { UnixStream::from_raw_fd(fd) };
        link.owned = true;
        let host = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            for reply in [Reply::Stale, Reply::Ok] {
                let (key, request): (Instance, Request) = receive::<FRAME, _>(&socket).unwrap();
                assert_eq!(key, [11; 16]);
                assert!(matches!(
                    request,
                    Request::Control {
                        generation: 3,
                        action: Action::Stop,
                    }
                ));
                socket.write_all(&packet::<FRAME>(reply).unwrap()).unwrap();
            }
            fs::remove_file(path).unwrap();
        });
        assert!(link.stop().is_err());
        assert_eq!(link.ticket().unwrap().generation, 3);
        link.stop().unwrap();
        assert!(link.ticket().is_err());
        host.join().unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn handoff_lost_transfer_reply_probes_without_replaying_control() {
        use crate::platform::pty_supervisor::control::{packet, receive, Action, Request, FRAME};
        use std::io::Write;
        use std::os::fd::FromRawFd;
        use std::os::unix::net::{UnixListener, UnixStream};

        let mut ticket = legacy_ticket();
        let dir = std::env::temp_dir().join(format!("pty-{:032x}", super::super::nonce().unwrap()));
        crate::platform::create_remote_private_dir(&dir).unwrap();
        ticket.use_directory(&dir);
        let path = ticket.path().unwrap();
        let listener = UnixListener::bind(&path).unwrap();
        let controller = Controller {
            conn: ticket.connect().unwrap(),
            connection: 11,
            written: 10,
            ack: ticket.cursor,
            provisional: false,
            ticket: ticket.clone(),
        };
        let (link, fd) = Link::prepare(ticket, Some(controller)).unwrap();
        // SAFETY: prepare returned the unique actor descriptor to this test.
        let _actor = unsafe { UnixStream::from_raw_fd(fd) };
        let host = std::thread::spawn(move || {
            let (first, _) = listener.accept().unwrap();
            let (key, request): (Instance, Request) = receive::<FRAME, _>(&first).unwrap();
            assert_eq!(key, [11; 16]);
            assert!(matches!(
                request,
                Request::Control {
                    generation: 3,
                    action: Action::Transfer {
                        target: 12,
                        cursor: 5
                    }
                }
            ));
            drop(first);
            let (mut probe, _) = listener.accept().unwrap();
            let (key, request): (Instance, Request) = receive::<FRAME, _>(&probe).unwrap();
            assert_eq!(key, [11; 16]);
            assert!(matches!(request, Request::Status));
            probe
                .write_all(&packet::<FRAME>(Reply::State(status())).unwrap())
                .unwrap();
        });
        link.transfer(12).unwrap();
        assert_eq!(link.ticket().unwrap().generation, 3);
        drop(link);
        host.join().unwrap();
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
