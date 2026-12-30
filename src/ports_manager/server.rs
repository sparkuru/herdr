use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, SyncSender, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use super::store::{SavedRule, Store};
use super::wire::{self, Request, Response};
use super::{transport, Action, Rule, Spec};
use crate::remote::PortForward;

// Each listener permits at most eight SSH children. This bounds the aggregate
// number of children as well as listeners, independently of client count.
const MAX_LISTENERS: usize = 32;
const MAX_RULES: usize = 256;
const MAX_CLIENTS: usize = 64;
const IDLE_EXIT: Duration = Duration::from_secs(3);

pub(super) fn random_id() -> io::Result<u64> {
    let mut bytes = [0u8; 8];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(u64::from_ne_bytes(bytes).max(1))
}

fn next_revision(revision: u64) -> io::Result<u64> {
    revision
        .checked_add(1)
        .ok_or_else(|| io::Error::other("ports rule revision exhausted"))
}

fn failure(error: &io::Error) -> io::Error {
    let message = match error.kind() {
        io::ErrorKind::AddrInUse => "local port is already in use",
        io::ErrorKind::PermissionDenied | io::ErrorKind::NotFound => {
            "SSH identity or local resource is not accessible"
        }
        io::ErrorKind::InvalidInput => "invalid SSH target, identity or port",
        _ => "could not start SSH forwarding",
    };
    io::Error::new(error.kind(), message)
}

fn forward_error(message: &str) -> String {
    let text = message.to_ascii_lowercase();
    let safe = if text.contains("host key verification failed") {
        "SSH host key verification failed"
    } else if text.contains("authentication failed") {
        "SSH authentication failed"
    } else if text.contains("could not be resolved") {
        "SSH host name could not be resolved"
    } else if text.contains("timed out") {
        "SSH connection timed out"
    } else if text.contains("refused") {
        "SSH connection or remote port was refused"
    } else {
        "SSH forwarding failed"
    };
    safe.to_owned()
}

fn validate_identity(identity: Option<&Path>) -> io::Result<()> {
    if let Some(path) = identity {
        if !path.is_absolute()
            || path.as_os_str().len() > 4096
            || path
                .to_str()
                .is_none_or(|s| s.chars().any(char::is_control))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid SSH identity",
            ));
        }
        crate::remote::validate_remote_identity_file(path)
            .map_err(|error| io::Error::new(error.kind(), "SSH identity file is not accessible"))?;
    }
    Ok(())
}

fn validate_agent(agent: Option<&Path>) -> io::Result<()> {
    if agent.is_some_and(|path| {
        !path.is_absolute()
            || path.as_os_str().len() > 4096
            || path
                .to_str()
                .is_none_or(|s| s.chars().any(char::is_control))
    }) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid SSH agent context",
        ));
    }
    Ok(())
}

pub(super) fn valid_target(target: &str) -> bool {
    !(crate::remote::validate_remote_target(target).is_err()
        || target.len() > 1024
        || (target.starts_with("ssh://") && target.contains('%'))
        || !target.chars().all(|ch| {
            ch.is_alphanumeric()
                || matches!(
                    ch,
                    '-' | '_' | '.' | '@' | ':' | '/' | '%' | '+' | '[' | ']'
                )
        })
        || target
            .strip_prefix("ssh://")
            .unwrap_or(target)
            .rsplit_once('@')
            .is_some_and(|(user, _)| user.contains(':')))
}

fn validate_spec(spec: &Spec) -> io::Result<()> {
    if !valid_target(&spec.target) || spec.local == 0 || spec.remote == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid SSH target or port",
        ));
    }
    validate_identity(spec.identity.as_deref())
}

fn start(rule: &Rule, identity: Option<&Path>, agent: Option<&Path>) -> io::Result<PortForward> {
    validate_identity(identity)?;
    validate_agent(agent)?;
    if rule.needs_identity && identity.is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "SSH identity must be supplied again",
        ));
    }
    PortForward::start_managed(&rule.target, rule.local, rule.remote, identity, agent)
        .map_err(|error| failure(&error))
}

struct Entry {
    rule: Rule,
    offline_revision: Option<u64>,
    owner: Option<u64>,
    forward: Option<PortForward>,
    // Paths are never persisted. A reloaded rule has no in-memory context.
    context_known: bool,
    // A supplied context is not evidence of which credential SSH selected.
    had_agent_context: bool,
    identity: Option<PathBuf>,
    agent: Option<PathBuf>,
}

struct Manager {
    store: Store,
    entries: BTreeMap<u64, Entry>,
}

impl Manager {
    fn new(store: Store, saved: Vec<SavedRule>, instance: u64) -> Self {
        let entries = saved
            .into_iter()
            .map(|saved| {
                let offline_revision = super::revision_token(saved.id, saved.revision, None);
                let live_revision = super::revision_token(saved.id, saved.revision, Some(instance));
                let had_agent_context = saved.had_agent_context;
                let mut rule = saved.stopped();
                rule.revision = live_revision;
                (
                    rule.id,
                    Entry {
                        rule,
                        offline_revision: Some(offline_revision),
                        owner: None,
                        forward: None,
                        context_known: false,
                        had_agent_context,
                        identity: None,
                        agent: None,
                    },
                )
            })
            .collect();
        Self { store, entries }
    }

    fn save_override(
        &mut self,
        replacement: Option<(&Rule, bool)>,
        removed: Option<u64>,
    ) -> io::Result<()> {
        let mut rules: Vec<SavedRule> = self
            .entries
            .values()
            .filter(|entry| {
                !entry.rule.temporary
                    && Some(entry.rule.id) != removed
                    && replacement.is_none_or(|(rule, _)| rule.id != entry.rule.id)
            })
            .map(|entry| SavedRule::from_rule(&entry.rule, entry.had_agent_context))
            .collect();
        if let Some((rule, had_agent_context)) = replacement.filter(|(rule, _)| !rule.temporary) {
            rules.push(SavedRule::from_rule(rule, had_agent_context));
        }
        self.store.save(rules).map_err(|error| {
            io::Error::new(
                error.kind(),
                "could not save ports rules; refresh before retrying",
            )
        })
    }

    fn snapshot(&self, owner: Option<u64>) -> Vec<Rule> {
        self.entries
            .values()
            .filter(|entry| owner.is_none_or(|id| entry.owner == Some(id)))
            .map(|entry| {
                let mut rule = entry.rule.clone();
                rule.listening = entry.forward.is_some();
                rule.connections = entry.forward.as_ref().map_or(0, PortForward::connections);
                rule
            })
            .collect()
    }

    fn refresh(&mut self) {
        let mut changed = false;
        for entry in self.entries.values_mut() {
            if let Some(message) = entry.forward.as_ref().and_then(PortForward::error) {
                entry.forward = None;
                entry.rule.listening = false;
                entry.rule.connections = 0;
                entry.rule.error = Some(forward_error(&message));
                entry.offline_revision = None;
                if let Ok(revision) = next_revision(entry.rule.revision) {
                    entry.rule.revision = revision;
                }
                changed |= !entry.rule.temporary;
            }
        }
        if changed && self.save_override(None, None).is_err() {
            tracing::warn!("could not persist failed ports rule revisions");
        }
    }

    fn find(&self, id: u64, revision: u64) -> io::Result<&Entry> {
        let entry = self.entries.get(&id).ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "ports rule no longer exists")
        })?;
        if entry.rule.revision != revision
            && !(entry.forward.is_none() && entry.offline_revision == Some(revision))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "ports rule changed; refresh the list",
            ));
        }
        Ok(entry)
    }

    fn capacity(&self) -> io::Result<()> {
        if self
            .entries
            .values()
            .filter(|entry| entry.forward.is_some())
            .count()
            >= MAX_LISTENERS
        {
            return Err(io::Error::other("too many active port forwards"));
        }
        Ok(())
    }

    fn add(&mut self, spec: Spec, agent: Option<PathBuf>, owner: Option<u64>) -> io::Result<Rule> {
        validate_spec(&spec)?;
        validate_agent(agent.as_deref())?;
        if self.entries.len() >= MAX_RULES {
            return Err(io::Error::other("too many ports rules"));
        }
        self.capacity()?;
        let mut id = None;
        for _ in 0..16 {
            let candidate = random_id()?;
            if !self.entries.contains_key(&candidate) {
                id = Some(candidate);
                break;
            }
        }
        let id = id.ok_or_else(|| io::Error::other("could not allocate ports rule identity"))?;
        let mut rule = Rule {
            id,
            revision: random_id()? & 0x3fff_ffff_ffff_ffff | 0x8000_0000_0000_0000,
            target: spec.target,
            local: spec.local,
            remote: spec.remote,
            temporary: owner.is_some(),
            needs_identity: spec.identity.is_some(),
            listening: false,
            connections: 0,
            error: None,
        };
        let had_agent_context = !rule.needs_identity && agent.is_some();
        let forward = match start(&rule, spec.identity.as_deref(), agent.as_deref()) {
            Ok(forward) => {
                rule.listening = true;
                Some(forward)
            }
            Err(error) if owner.is_none() && error.kind() == io::ErrorKind::AddrInUse => {
                rule.error = Some(error.to_string());
                None
            }
            Err(error) => return Err(error),
        };
        if owner.is_none() {
            self.save_override(Some((&rule, had_agent_context)), None)?;
        }
        self.entries.insert(
            id,
            Entry {
                rule: rule.clone(),
                offline_revision: None,
                owner,
                forward,
                context_known: true,
                had_agent_context,
                identity: spec.identity,
                agent,
            },
        );
        Ok(rule)
    }

    fn replace(
        &mut self,
        id: u64,
        revision: u64,
        spec: Spec,
        agent: Option<PathBuf>,
    ) -> io::Result<()> {
        validate_spec(&spec)?;
        let old = self.find(id, revision)?;
        let was_running = old.forward.is_some();
        let same_target = old.rule.target == spec.target;
        let same_port = old.rule.local == spec.local;
        let old_rule = old.rule.clone();
        let old_identity = old.identity.clone();
        let old_agent = old.agent.clone();
        let preserve_context = same_target && spec.identity.is_none();
        let context_known = if preserve_context {
            old.context_known
        } else {
            true
        };
        let agent = if preserve_context {
            old_agent.clone()
        } else {
            agent
        };
        let had_agent_context = if preserve_context {
            old.had_agent_context
        } else {
            spec.identity.is_none() && agent.is_some()
        };
        validate_agent(agent.as_deref())?;
        let identity = match (spec.identity, same_target) {
            (Some(path), _) => Some(path),
            (None, true) => old_identity.clone(),
            (None, false) => None,
        };
        let mut new_rule = old_rule.clone();
        new_rule.revision = next_revision(old_rule.revision)?;
        new_rule.target = spec.target;
        new_rule.local = spec.local;
        new_rule.remote = spec.remote;
        new_rule.needs_identity = identity.is_some() || (same_target && old_rule.needs_identity);
        new_rule.error = None;
        if !was_running {
            if !new_rule.temporary {
                self.save_override(Some((&new_rule, had_agent_context)), None)?;
            }
            let entry = self
                .entries
                .get_mut(&id)
                .ok_or_else(|| io::Error::other("ports rule disappeared"))?;
            entry.rule = new_rule;
            entry.offline_revision = None;
            entry.context_known = context_known;
            entry.had_agent_context = had_agent_context;
            entry.identity = identity;
            entry.agent = agent;
            return Ok(());
        }
        if !same_port {
            self.capacity()?;
        }
        if same_port {
            // This necessarily interrupts existing connections. The old rule
            // is restored on failure whenever its port remains available.
            drop(
                self.entries
                    .get_mut(&id)
                    .and_then(|entry| entry.forward.take()),
            );
        }
        let new_forward = match start(&new_rule, identity.as_deref(), agent.as_deref()) {
            Ok(forward) => forward,
            Err(error) => {
                if same_port {
                    self.restore(id, old_rule, old_identity, old_agent);
                }
                return Err(error);
            }
        };
        if !new_rule.temporary {
            if let Err(error) = self.save_override(Some((&new_rule, had_agent_context)), None) {
                drop(new_forward);
                if same_port {
                    self.restore(id, old_rule, old_identity, old_agent);
                }
                return Err(error);
            }
        }
        let entry = self
            .entries
            .get_mut(&id)
            .ok_or_else(|| io::Error::other("ports rule disappeared"))?;
        entry.forward = Some(new_forward);
        entry.rule = new_rule;
        entry.offline_revision = None;
        entry.context_known = context_known;
        entry.had_agent_context = had_agent_context;
        entry.identity = identity;
        entry.agent = agent;
        Ok(())
    }

    fn restore(
        &mut self,
        id: u64,
        mut rule: Rule,
        identity: Option<PathBuf>,
        agent: Option<PathBuf>,
    ) {
        let result = start(&rule, identity.as_deref(), agent.as_deref());
        let mut failed = false;
        if let Some(entry) = self.entries.get_mut(&id) {
            match result {
                Ok(forward) => entry.forward = Some(forward),
                Err(_) => {
                    failed = true;
                    rule.listening = false;
                    rule.error = Some("original listener could not be restored".to_owned());
                    if let Ok(revision) = next_revision(rule.revision) {
                        rule.revision = revision;
                    }
                    entry.rule = rule;
                    entry.offline_revision = None;
                }
            }
        }
        if failed && self.save_override(None, None).is_err() {
            tracing::warn!("could not persist restored ports rule revision");
        }
    }

    fn start_rule(
        &mut self,
        id: u64,
        revision: u64,
        supplied: Option<PathBuf>,
        agent: Option<PathBuf>,
        restart: bool,
    ) -> io::Result<()> {
        let entry = self.find(id, revision)?;
        if entry.forward.is_some() {
            if !restart {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "port is already listening",
                ));
            }
            let spec = Spec {
                target: entry.rule.target.clone(),
                local: entry.rule.local,
                remote: entry.rule.remote,
                identity: supplied,
            };
            return self.replace(id, revision, spec, agent);
        }
        self.capacity()?;
        let entry = self.find(id, revision)?;
        let old_had_agent_context = entry.had_agent_context;
        let old_needs_identity = entry.rule.needs_identity;
        let context_known = entry.context_known;
        let agent = if context_known && supplied.is_none() {
            entry.agent.clone()
        } else {
            agent
        };
        let identity = supplied.or_else(|| entry.identity.clone());
        let new_had_agent_context = if identity.is_some() {
            false
        } else if context_known {
            old_had_agent_context
        } else {
            old_had_agent_context || agent.is_some()
        };
        let mut rule = entry.rule.clone();
        rule.revision = next_revision(rule.revision)?;
        rule.needs_identity |= identity.is_some();
        validate_agent(agent.as_deref())?;
        let result = if old_had_agent_context && identity.is_none() && agent.is_none() {
            Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "SSH agent context missing; provide an agent or edit the identity",
            ))
        } else {
            start(&rule, identity.as_deref(), agent.as_deref())
        };
        match result {
            Ok(forward) => {
                rule.listening = true;
                rule.error = None;
                if !rule.temporary {
                    self.save_override(Some((&rule, new_had_agent_context)), None)?;
                }
                let entry = self
                    .entries
                    .get_mut(&id)
                    .ok_or_else(|| io::Error::other("ports rule disappeared"))?;
                entry.rule = rule;
                entry.offline_revision = None;
                entry.forward = Some(forward);
                entry.context_known = true;
                entry.had_agent_context = new_had_agent_context;
                entry.identity = identity;
                entry.agent = agent;
                Ok(())
            }
            Err(error) => {
                rule.listening = false;
                rule.needs_identity = old_needs_identity;
                rule.error = Some(error.to_string());
                if !rule.temporary {
                    self.save_override(Some((&rule, old_had_agent_context)), None)?;
                }
                if let Some(entry) = self.entries.get_mut(&id) {
                    entry.rule = rule;
                    entry.offline_revision = None;
                }
                Err(error)
            }
        }
    }

    fn remove(&mut self, id: u64, revision: u64) -> io::Result<()> {
        let temporary = self.find(id, revision)?.rule.temporary;
        if !temporary {
            self.save_override(None, Some(id))?;
        }
        self.entries.remove(&id);
        Ok(())
    }

    fn stop(&mut self, id: u64, revision: u64) -> io::Result<()> {
        let entry = self.find(id, revision)?;
        if entry.rule.temporary {
            return self.remove(id, revision);
        }
        let had_agent_context = entry.had_agent_context;
        let mut rule = entry.rule.clone();
        rule.revision = next_revision(rule.revision)?;
        rule.listening = false;
        rule.connections = 0;
        rule.error = None;
        self.save_override(Some((&rule, had_agent_context)), None)?;
        if let Some(entry) = self.entries.get_mut(&id) {
            entry.rule = rule;
            entry.offline_revision = None;
            entry.forward = None;
        }
        Ok(())
    }

    fn keep(&mut self, id: u64, revision: u64) -> io::Result<()> {
        let entry = self.find(id, revision)?;
        if !entry.rule.temporary {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "ports rule is already permanent",
            ));
        }
        let had_agent_context = entry.had_agent_context;
        let mut rule = entry.rule.clone();
        rule.revision = next_revision(rule.revision)?;
        rule.temporary = false;
        // Persist before releasing the lease; disconnect cleanup then cannot
        // remove a successfully converted rule.
        self.save_override(Some((&rule, had_agent_context)), None)?;
        if let Some(entry) = self.entries.get_mut(&id) {
            entry.rule = rule;
            entry.offline_revision = None;
            entry.owner = None;
        }
        Ok(())
    }

    fn apply(&mut self, action: Action, agent: Option<PathBuf>) -> io::Result<Vec<Rule>> {
        match action {
            Action::Add(spec) => {
                self.add(spec, agent, None)?;
            }
            Action::Edit(id, revision, spec) => {
                if self.find(id, revision)?.rule.temporary {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "keep the temporary CLI rule before editing it",
                    ));
                }
                self.replace(id, revision, spec, agent)?;
            }
            Action::Start(id, revision, identity) => {
                self.start_rule(id, revision, identity, agent, false)?
            }
            Action::Restart(id, revision, identity) => {
                self.start_rule(id, revision, identity, agent, true)?
            }
            Action::Stop(id, revision) => self.stop(id, revision)?,
            Action::Remove(id, revision) => self.remove(id, revision)?,
            Action::Keep(id, revision) => self.keep(id, revision)?,
        }
        Ok(self.snapshot(None))
    }

    fn request(&mut self, owner: u64, request: Request) -> Response {
        self.refresh();
        let result = match request {
            Request::List => Ok(Response::Rules(self.snapshot(None))),
            Request::Apply { action, agent } => self.apply(action, agent).map(Response::Rules),
            Request::LeaseAdd { spec, agent } => {
                self.add(spec, agent, Some(owner)).map(Response::Rule)
            }
            Request::LeaseList => Ok(Response::Rules(self.snapshot(Some(owner)))),
            Request::LeaseStop { id, revision } => match self.find(id, revision) {
                Ok(entry) if entry.owner == Some(owner) => {
                    self.remove(id, revision).map(|()| Response::Done)
                }
                Ok(_) => Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "ports rule belongs to another lease",
                )),
                Err(error) => Err(error),
            },
        };
        result.unwrap_or_else(Response::error)
    }

    fn disconnected(&mut self, owner: u64) {
        self.entries.retain(|_, entry| entry.owner != Some(owner));
    }
}

enum Event {
    Request {
        owner: u64,
        request: Request,
        reply: SyncSender<Response>,
    },
    Closed(u64),
}

fn client(mut stream: UnixStream, owner: u64, instance: u64, events: SyncSender<Event>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
    if wire::server_handshake(&mut stream, instance).is_ok() {
        let _ = stream.set_read_timeout(None);
        while let Ok(request) = wire::read_frame::<Request>(&mut stream) {
            let (reply, received) = mpsc::sync_channel(1);
            if events
                .send(Event::Request {
                    owner,
                    request,
                    reply,
                })
                .is_err()
            {
                break;
            }
            let Ok(response) = received.recv() else {
                break;
            };
            if wire::write_frame(&mut stream, &response).is_err() {
                break;
            }
        }
    }
    let _ = events.send(Event::Closed(owner));
}

fn startup_error_client(mut stream: UnixStream, instance: u64, kind: io::ErrorKind) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
    if wire::server_handshake(&mut stream, instance).is_ok()
        && wire::read_frame::<Request>(&mut stream).is_ok()
    {
        let error = io::Error::new(kind, "ports manager could not open its rules storage");
        let _ = wire::write_frame(&mut stream, &Response::error(error));
    }
}

fn report_startup_error(
    listener: transport::Server,
    instance: u64,
    error: io::Error,
) -> io::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(6);
    let mut accepted = 0;
    while Instant::now() < deadline && accepted < MAX_CLIENTS {
        match listener.accept() {
            Ok(stream) => {
                accepted += 1;
                let kind = error.kind();
                let _ = thread::Builder::new()
                    .name("herdr-ports-startup-error".to_owned())
                    .spawn(move || startup_error_client(stream, instance, kind));
            }
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(25))
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    Err(error)
}

pub(super) fn run() -> io::Result<()> {
    let listener = transport::bind()?;
    let instance = random_id()?;
    let (store, saved) = match Store::open() {
        Ok(result) => result,
        Err(error) => return report_startup_error(listener, instance, error),
    };
    let mut manager = Manager::new(store, saved, instance);
    let (events, received) = mpsc::sync_channel(128);
    let mut clients = 0usize;
    let mut next_owner = 1u64;
    let mut idle_since = Instant::now();
    loop {
        for _ in 0..16 {
            match listener.accept() {
                Ok(stream) if clients < MAX_CLIENTS => {
                    let owner = next_owner;
                    next_owner = next_owner
                        .checked_add(1)
                        .ok_or_else(|| io::Error::other("ports client identity exhausted"))?;
                    let sender = events.clone();
                    if thread::Builder::new()
                        .name("herdr-ports-client".to_owned())
                        .spawn(move || client(stream, owner, instance, sender))
                        .is_ok()
                    {
                        clients += 1;
                    }
                }
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::Interrupted
                            | io::ErrorKind::ConnectionAborted
                            | io::ErrorKind::ConnectionReset
                    ) =>
                {
                    continue
                }
                Err(error) => return Err(error),
            }
        }
        for _ in 0..128 {
            match received.try_recv() {
                Ok(Event::Request {
                    owner,
                    request,
                    reply,
                }) => {
                    let _ = reply.send(manager.request(owner, request));
                }
                Ok(Event::Closed(owner)) => {
                    manager.disconnected(owner);
                    clients = clients.saturating_sub(1);
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return Ok(()),
            }
        }
        manager.refresh();
        if clients != 0
            || manager
                .entries
                .values()
                .any(|entry| entry.forward.is_some())
        {
            idle_since = Instant::now();
        } else if idle_since.elapsed() >= IDLE_EXIT {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(25));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, TcpListener};
    use std::os::unix::fs::DirBuilderExt;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "herdr-ports-test-{}-{:x}",
                std::process::id(),
                random_id().unwrap()
            ));
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(&path)
                .unwrap();
            Self(path)
        }

        fn manager(&self) -> Manager {
            let dir = File::open(&self.0).unwrap();
            let (store, rules) = Store::from_test_dir(dir).unwrap();
            Manager::new(store, rules, random_id().unwrap())
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn free_port() -> u16 {
        TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    }

    fn spec(local: u16, remote: u16) -> Spec {
        Spec {
            target: "example.invalid".into(),
            local,
            remote,
            identity: None,
        }
    }

    #[test]
    fn lease_disconnect_does_not_stop_kept_or_other_lease_rules() {
        let scratch = Scratch::new();
        let mut manager = scratch.manager();
        let identity = scratch.0.join("private-key-name");
        let agent = scratch.0.join("private-agent-name");
        std::fs::write(&identity, b"not read by the manager").unwrap();
        let mut first_spec = spec(free_port(), 3000);
        first_spec.identity = Some(identity.clone());
        let first = manager
            .add(first_spec, Some(agent.clone()), Some(11))
            .unwrap();
        let second = manager
            .add(spec(free_port(), 4000), None, Some(22))
            .unwrap();
        manager.keep(first.id, first.revision).unwrap();

        assert!(matches!(
            manager.request(
                11,
                Request::LeaseStop {
                    id: first.id,
                    revision: first.revision
                }
            ),
            Response::Error { .. }
        ));
        manager.disconnected(11);
        let current = manager.snapshot(None);
        assert_eq!(current.len(), 2);
        assert!(current
            .iter()
            .any(|rule| rule.id == first.id && !rule.temporary && rule.listening));
        assert!(current
            .iter()
            .any(|rule| rule.id == second.id && rule.temporary && rule.listening));

        let bytes = std::fs::read(scratch.0.join("rules.json")).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        assert!(!text.contains(identity.to_str().unwrap()));
        assert!(!text.contains(agent.to_str().unwrap()));
        let (_, saved) = Store::from_test_dir(File::open(&scratch.0).unwrap()).unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].id, first.id);
        assert!(!saved[0].had_agent_context);
        let recovered = saved[0].clone().stopped();
        assert!(recovered.needs_identity);
        assert!(!recovered.listening);
        assert_eq!(recovered.connections, 0);
        manager.disconnected(22);
        assert_eq!(manager.snapshot(None).len(), 1);
    }

    #[test]
    fn separate_clients_can_use_more_than_cli_limit() {
        let scratch = Scratch::new();
        let mut manager = scratch.manager();
        for owner in 1..=17 {
            manager
                .add(spec(free_port(), 3000), None, Some(owner))
                .unwrap();
        }
        assert_eq!(
            manager
                .snapshot(None)
                .iter()
                .filter(|rule| rule.listening)
                .count(),
            17
        );
        manager.disconnected(1);
        assert_eq!(manager.snapshot(None).len(), 16);
    }

    #[test]
    fn changing_target_discards_original_rule_identity() {
        let scratch = Scratch::new();
        let mut manager = scratch.manager();
        let identity = scratch.0.join("key");
        std::fs::write(&identity, b"test identity").unwrap();
        let mut original = spec(free_port(), 3000);
        original.identity = Some(identity);
        let rule = manager.add(original, None, None).unwrap();
        let mut changed = spec(rule.local, 3001);
        changed.target = "another-host".into();
        manager
            .replace(rule.id, rule.revision, changed, None)
            .unwrap();
        let entry = manager.entries.get(&rule.id).unwrap();
        assert!(!entry.rule.needs_identity);
        assert!(entry.identity.is_none());
        assert!(entry.forward.is_some());
    }

    #[test]
    fn temporary_cli_rule_must_be_kept_before_edit_but_can_restart() {
        let scratch = Scratch::new();
        let mut manager = scratch.manager();
        let rule = manager
            .add(spec(free_port(), 3000), None, Some(11))
            .unwrap();
        let mut changed = spec(rule.local, 4000);
        changed.target = "another-host".into();
        let error = manager
            .apply(Action::Edit(rule.id, rule.revision, changed.clone()), None)
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert!(error.to_string().contains("keep"));
        assert_eq!(manager.snapshot(Some(11))[0].target, rule.target);
        assert!(manager.snapshot(Some(11))[0].listening);

        manager
            .start_rule(rule.id, rule.revision, None, None, true)
            .unwrap();
        let restarted = manager.snapshot(Some(11))[0].clone();
        manager.keep(rule.id, restarted.revision).unwrap();
        let kept = manager.snapshot(None)[0].clone();
        manager
            .apply(Action::Edit(rule.id, kept.revision, changed), None)
            .unwrap();
        assert_eq!(manager.snapshot(None)[0].target, "another-host");
    }

    #[test]
    fn same_target_without_new_identity_retains_original_ssh_context() {
        let scratch = Scratch::new();
        let mut manager = scratch.manager();
        let key_a = scratch.0.join("key-a");
        let key_b = scratch.0.join("key-b");
        let agent_a = scratch.0.join("agent-a");
        let agent_b = scratch.0.join("agent-b");
        std::fs::write(&key_a, b"identity a").unwrap();
        std::fs::write(&key_b, b"identity b").unwrap();
        let mut original = spec(free_port(), 3000);
        original.identity = Some(key_a.clone());
        let rule = manager.add(original, Some(agent_a.clone()), None).unwrap();

        manager
            .replace(
                rule.id,
                rule.revision,
                spec(rule.local, 3001),
                Some(agent_b.clone()),
            )
            .unwrap();
        let entry = &manager.entries[&rule.id];
        assert_eq!(entry.identity.as_ref(), Some(&key_a));
        assert_eq!(entry.agent.as_ref(), Some(&agent_a));
        let revision = entry.rule.revision;
        manager
            .start_rule(rule.id, revision, None, Some(agent_b.clone()), true)
            .unwrap();
        let entry = &manager.entries[&rule.id];
        assert_eq!(entry.identity.as_ref(), Some(&key_a));
        assert_eq!(entry.agent.as_ref(), Some(&agent_a));
        let revision = entry.rule.revision;
        manager.stop(rule.id, revision).unwrap();
        let revision = manager.entries[&rule.id].rule.revision;
        manager
            .start_rule(rule.id, revision, None, Some(agent_b.clone()), false)
            .unwrap();
        let entry = &manager.entries[&rule.id];
        assert_eq!(entry.identity.as_ref(), Some(&key_a));
        assert_eq!(entry.agent.as_ref(), Some(&agent_a));

        let revision = entry.rule.revision;
        manager
            .start_rule(
                rule.id,
                revision,
                Some(key_b.clone()),
                Some(agent_b.clone()),
                true,
            )
            .unwrap();
        let entry = &manager.entries[&rule.id];
        assert_eq!(entry.identity.as_ref(), Some(&key_b));
        assert_eq!(entry.agent.as_ref(), Some(&agent_b));
        let revision = entry.rule.revision;
        let mut moved = spec(rule.local, 3002);
        moved.target = "another-host".into();
        manager.replace(rule.id, revision, moved, None).unwrap();
        let entry = &manager.entries[&rule.id];
        assert!(entry.identity.is_none());
        assert!(entry.agent.is_none());
        let revision = entry.rule.revision;
        manager
            .start_rule(rule.id, revision, None, Some(agent_b), true)
            .unwrap();
        assert!(manager.entries[&rule.id].agent.is_none());
    }

    #[test]
    fn agent_only_context_survives_same_target_edit_and_restart() {
        let scratch = Scratch::new();
        let mut manager = scratch.manager();
        let agent_a = scratch.0.join("agent-a");
        let agent_b = scratch.0.join("agent-b");
        let rule = manager
            .add(spec(free_port(), 3000), Some(agent_a.clone()), None)
            .unwrap();
        assert!(manager.entries[&rule.id].had_agent_context);
        manager
            .replace(
                rule.id,
                rule.revision,
                spec(rule.local, 3001),
                Some(agent_b.clone()),
            )
            .unwrap();
        let entry = &manager.entries[&rule.id];
        assert!(entry.had_agent_context);
        assert_eq!(entry.agent.as_ref(), Some(&agent_a));
        let revision = entry.rule.revision;
        manager
            .start_rule(rule.id, revision, None, Some(agent_b), true)
            .unwrap();
        let entry = &manager.entries[&rule.id];
        assert!(entry.had_agent_context);
        assert_eq!(entry.agent.as_ref(), Some(&agent_a));
        let text = std::fs::read_to_string(scratch.0.join("rules.json")).unwrap();
        assert!(text.contains("\"had_agent_context\":true"));
        assert!(!text.contains(agent_a.to_str().unwrap()));
    }

    #[test]
    fn successful_offline_edit_invalidates_the_original_offline_revision() {
        let scratch = Scratch::new();
        let mut first = scratch.manager();
        let old = first.add(spec(free_port(), 3000), None, None).unwrap();
        drop(first);
        let (_, saved) = Store::from_test_dir(File::open(&scratch.0).unwrap()).unwrap();
        let offline = super::super::revision_token(saved[0].id, saved[0].revision, None);
        let mut restarted = scratch.manager();
        restarted
            .replace(old.id, offline, spec(old.local, 3001), None)
            .unwrap();
        assert!(restarted.stop(old.id, offline).is_err());
        assert!(restarted.remove(old.id, offline).is_err());
        let current = restarted.snapshot(None)[0].clone();
        assert_eq!(current.remote, 3001);
        restarted
            .start_rule(old.id, current.revision, None, None, false)
            .unwrap();
    }

    #[test]
    fn failed_offline_start_invalidates_the_original_offline_revision() {
        let scratch = Scratch::new();
        let mut first = scratch.manager();
        let old = first.add(spec(free_port(), 3000), None, None).unwrap();
        drop(first);
        let (_, saved) = Store::from_test_dir(File::open(&scratch.0).unwrap()).unwrap();
        let offline = super::super::revision_token(saved[0].id, saved[0].revision, None);
        let busy = TcpListener::bind((Ipv4Addr::LOCALHOST, old.local)).unwrap();
        let mut restarted = scratch.manager();
        let error = restarted
            .start_rule(old.id, offline, None, None, false)
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AddrInUse);
        assert!(restarted.remove(old.id, offline).is_err());
        assert!(restarted.snapshot(None)[0].error.is_some());
        drop(busy);
    }

    #[test]
    fn provided_agent_context_requires_context_after_cold_recovery() {
        let scratch = Scratch::new();
        let agent_a = scratch.0.join("agent-a");
        let agent_b = scratch.0.join("agent-b");
        let mut first = scratch.manager();
        let rule = first
            .add(spec(free_port(), 3000), Some(agent_a.clone()), None)
            .unwrap();
        drop(first);

        let text = std::fs::read_to_string(scratch.0.join("rules.json")).unwrap();
        assert!(text.contains("\"had_agent_context\":true"));
        assert!(!text.contains(agent_a.to_str().unwrap()));
        let (_, saved) = Store::from_test_dir(File::open(&scratch.0).unwrap()).unwrap();
        let offline = super::super::revision_token(saved[0].id, saved[0].revision, None);
        let mut recovered = scratch.manager();
        let error = recovered
            .start_rule(rule.id, offline, None, None, false)
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(
            error.to_string(),
            "SSH agent context missing; provide an agent or edit the identity"
        );
        assert!(!recovered.snapshot(None)[0].listening);
        assert_eq!(
            recovered.snapshot(None)[0].error.as_deref(),
            Some("SSH agent context missing; provide an agent or edit the identity")
        );
        assert!(recovered
            .start_rule(rule.id, offline, None, Some(agent_b.clone()), false)
            .is_err());
        let revision = recovered.snapshot(None)[0].revision;
        recovered
            .start_rule(rule.id, revision, None, Some(agent_b.clone()), false)
            .unwrap();
        assert_eq!(recovered.entries[&rule.id].agent.as_ref(), Some(&agent_b));
        assert!(!std::fs::read_to_string(scratch.0.join("rules.json"))
            .unwrap()
            .contains(agent_b.to_str().unwrap()));
        drop(recovered);

        let identity = scratch.0.join("explicit-key");
        std::fs::write(&identity, b"identity").unwrap();
        let mut recovered = scratch.manager();
        let revision = recovered.snapshot(None)[0].revision;
        recovered
            .start_rule(rule.id, revision, Some(identity.clone()), None, false)
            .unwrap();
        assert!(!recovered.entries[&rule.id].had_agent_context);
        assert!(recovered.entries[&rule.id].rule.needs_identity);
        assert!(!std::fs::read_to_string(scratch.0.join("rules.json"))
            .unwrap()
            .contains(identity.to_str().unwrap()));
    }

    #[test]
    fn rule_without_agent_context_can_cold_recover_without_agent() {
        let scratch = Scratch::new();
        let mut first = scratch.manager();
        let rule = first.add(spec(free_port(), 3000), None, None).unwrap();
        drop(first);
        let mut recovered = scratch.manager();
        let revision = recovered.snapshot(None)[0].revision;
        recovered
            .start_rule(rule.id, revision, None, None, false)
            .unwrap();
        assert!(recovered.snapshot(None)[0].listening);
    }

    #[test]
    fn missing_agent_can_be_repaired_by_editing_identity() {
        let scratch = Scratch::new();
        let mut first = scratch.manager();
        let rule = first
            .add(spec(free_port(), 3000), Some(scratch.0.join("agent")), None)
            .unwrap();
        drop(first);

        let mut recovered = scratch.manager();
        let revision = recovered.snapshot(None)[0].revision;
        assert!(recovered
            .start_rule(rule.id, revision, None, None, false)
            .is_err());
        let identity = scratch.0.join("new-identity");
        std::fs::write(&identity, b"identity").unwrap();
        let mut edited = spec(rule.local, rule.remote);
        edited.identity = Some(identity.clone());
        let revision = recovered.snapshot(None)[0].revision;
        recovered
            .apply(Action::Edit(rule.id, revision, edited), None)
            .unwrap();
        let entry = &recovered.entries[&rule.id];
        assert!(!entry.had_agent_context);
        assert!(entry.rule.needs_identity);
        let revision = entry.rule.revision;
        recovered
            .start_rule(rule.id, revision, None, None, false)
            .unwrap();
        assert!(recovered.snapshot(None)[0].listening);
        assert!(!std::fs::read_to_string(scratch.0.join("rules.json"))
            .unwrap()
            .contains(identity.to_str().unwrap()));
    }

    #[test]
    fn keeping_temporary_rule_persists_its_agent_context_without_path() {
        let scratch = Scratch::new();
        let mut manager = scratch.manager();
        let agent = scratch.0.join("cli-agent");
        let rule = manager
            .add(spec(free_port(), 3000), Some(agent.clone()), Some(11))
            .unwrap();
        assert!(!scratch.0.join("rules.json").exists());
        manager.keep(rule.id, rule.revision).unwrap();
        let text = std::fs::read_to_string(scratch.0.join("rules.json")).unwrap();
        assert!(text.contains("\"had_agent_context\":true"));
        assert!(!text.contains(agent.to_str().unwrap()));
        manager.disconnected(11);
        assert!(manager.snapshot(None)[0].listening);
    }

    #[test]
    fn new_target_and_cold_restart_record_new_agent_context() {
        let scratch = Scratch::new();
        let mut manager = scratch.manager();
        let rule = manager.add(spec(free_port(), 3000), None, None).unwrap();
        let agent = scratch.0.join("new-target-agent");
        let mut moved = spec(rule.local, 3001);
        moved.target = "another-host".into();
        manager
            .replace(rule.id, rule.revision, moved, Some(agent.clone()))
            .unwrap();
        assert!(manager.entries[&rule.id].had_agent_context);
        let text = std::fs::read_to_string(scratch.0.join("rules.json")).unwrap();
        assert!(text.contains("\"had_agent_context\":true"));
        assert!(!text.contains(agent.to_str().unwrap()));
        drop(manager);

        let mut cold = scratch.manager();
        let revision = cold.snapshot(None)[0].revision;
        let error = cold
            .start_rule(rule.id, revision, None, None, true)
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "SSH agent context missing; provide an agent or edit the identity"
        );
        let revision = cold.snapshot(None)[0].revision;
        cold.start_rule(rule.id, revision, None, Some(agent), true)
            .unwrap();
        assert!(cold.entries[&rule.id].had_agent_context);
    }

    #[test]
    fn cold_restart_with_new_agent_records_its_context() {
        let scratch = Scratch::new();
        let mut first = scratch.manager();
        let rule = first.add(spec(free_port(), 3000), None, None).unwrap();
        drop(first);
        let agent = scratch.0.join("restart-agent");
        let mut cold = scratch.manager();
        let revision = cold.snapshot(None)[0].revision;
        cold.start_rule(rule.id, revision, None, Some(agent.clone()), true)
            .unwrap();
        assert!(cold.entries[&rule.id].had_agent_context);
        let text = std::fs::read_to_string(scratch.0.join("rules.json")).unwrap();
        assert!(text.contains("\"had_agent_context\":true"));
        assert!(!text.contains(agent.to_str().unwrap()));
    }

    #[test]
    fn restarted_manager_rejects_old_live_revision_but_accepts_offline_rule() {
        let scratch = Scratch::new();
        let mut first = scratch.manager();
        let old = first.add(spec(free_port(), 3000), None, None).unwrap();
        drop(first);

        let (_, saved) = Store::from_test_dir(File::open(&scratch.0).unwrap()).unwrap();
        let offline = super::super::revision_token(saved[0].id, saved[0].revision, None);
        let mut restarted = scratch.manager();
        let fresh = restarted.snapshot(None);
        assert_ne!(fresh[0].revision, old.revision);
        assert!(restarted.stop(old.id, old.revision).is_err());
        restarted
            .start_rule(old.id, offline, None, None, false)
            .unwrap();
        assert!(restarted.snapshot(None)[0].listening);
        assert!(restarted.stop(old.id, offline).is_err());
    }

    #[test]
    fn startup_storage_failure_reaches_the_connecting_client() {
        let (mut client, server) = UnixStream::pair().unwrap();
        let worker = std::thread::spawn(move || {
            startup_error_client(server, 42, io::ErrorKind::PermissionDenied)
        });
        assert_eq!(wire::client_handshake(&mut client).unwrap(), 42);
        wire::write_frame(&mut client, &Request::LeaseList).unwrap();
        let response = wire::read_frame::<Response>(&mut client).unwrap();
        assert_eq!(
            response.result().err().unwrap().kind(),
            io::ErrorKind::PermissionDenied
        );
        worker.join().unwrap();
    }

    #[test]
    fn failed_edit_preserves_live_rule_and_unrelated_listener() {
        let scratch = Scratch::new();
        let mut manager = scratch.manager();
        let old = manager.add(spec(free_port(), 3000), None, None).unwrap();
        let occupied = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let occupied_port = occupied.local_addr().unwrap().port();
        let error = manager
            .replace(old.id, old.revision, spec(occupied_port, 5000), None)
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AddrInUse);
        let current = manager.snapshot(None);
        assert_eq!(current[0].revision, old.revision);
        assert_eq!(current[0].remote, old.remote);
        assert!(current[0].listening);
        assert_eq!(
            TcpListener::bind((Ipv4Addr::LOCALHOST, old.local))
                .unwrap_err()
                .kind(),
            io::ErrorKind::AddrInUse
        );
        assert_eq!(occupied.local_addr().unwrap().port(), occupied_port);
    }

    #[test]
    fn damaged_storage_cannot_stop_or_replace_running_rule() {
        let scratch = Scratch::new();
        let mut manager = scratch.manager();
        let rule = manager.add(spec(free_port(), 3000), None, None).unwrap();
        std::fs::write(scratch.0.join("rules.json"), b"not valid json").unwrap();
        assert!(manager.stop(rule.id, rule.revision).is_err());
        assert!(manager
            .replace(rule.id, rule.revision, spec(rule.local, 5000), None)
            .is_err());
        let current = manager.snapshot(None);
        assert!(current[0].listening);
        assert_eq!(current[0].remote, 3000);
        assert_eq!(current[0].revision, rule.revision);
        assert_eq!(
            std::fs::read(scratch.0.join("rules.json")).unwrap(),
            b"not valid json"
        );
        assert_eq!(
            TcpListener::bind((Ipv4Addr::LOCALHOST, rule.local))
                .unwrap_err()
                .kind(),
            io::ErrorKind::AddrInUse
        );
    }

    #[test]
    fn rule_file_symlink_is_rejected_without_touching_its_target() {
        let scratch = Scratch::new();
        let victim = scratch.0.join("unrelated");
        std::fs::write(&victim, b"preserve me").unwrap();
        std::os::unix::fs::symlink(&victim, scratch.0.join("rules.json")).unwrap();
        assert!(Store::from_test_dir(File::open(&scratch.0).unwrap()).is_err());
        assert_eq!(std::fs::read(victim).unwrap(), b"preserve me");
    }
}
