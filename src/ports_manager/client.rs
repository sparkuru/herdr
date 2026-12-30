use std::collections::HashMap;
use std::io;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use super::wire::{self, Request, Response};
use super::{store, transport, Action, Lease, Rule, Spec};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

type Observations = HashMap<u64, (u64, u64)>;
static OBSERVED: OnceLock<Mutex<Observations>> = OnceLock::new();

fn observe(rules: &[Rule], instance: u64) {
    if let Ok(mut observed) = OBSERVED.get_or_init(|| Mutex::new(HashMap::new())).lock() {
        observed.clear();
        for rule in rules {
            observed.insert(rule.id, (rule.revision, instance));
        }
    }
}

fn validate_instance(action: &Action, instance: u64) -> io::Result<()> {
    let key = match action {
        Action::Add(_) => return Ok(()),
        Action::Edit(id, rev, _)
        | Action::Start(id, rev, _)
        | Action::Restart(id, rev, _)
        | Action::Stop(id, rev)
        | Action::Remove(id, rev)
        | Action::Keep(id, rev) => (*id, *rev),
    };
    if let Ok(observed) = OBSERVED.get_or_init(|| Mutex::new(HashMap::new())).lock() {
        if observed.get(&key.0).is_some_and(|&(revision, previous)| {
            revision == key.1 && previous != 0 && previous != instance
        }) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "ports manager changed; refresh the list",
            ));
        }
    }
    Ok(())
}

pub(super) struct Connection {
    stream: UnixStream,
    instance: u64,
}

impl Connection {
    fn new(mut stream: UnixStream) -> io::Result<Self> {
        stream.set_read_timeout(Some(REQUEST_TIMEOUT))?;
        stream.set_write_timeout(Some(REQUEST_TIMEOUT))?;
        let instance = wire::client_handshake(&mut stream)?;
        Ok(Self { stream, instance })
    }

    fn request(&mut self, request: Request, modifying: bool) -> io::Result<Response> {
        let result = wire::write_frame(&mut self.stream, &request)
            .and_then(|()| wire::read_frame::<Response>(&mut self.stream));
        match result {
            Ok(response) => response.result(),
            Err(error) if modifying => Err(io::Error::new(
                error.kind(),
                "ports manager disconnected; outcome may be unknown, refresh the list",
            )),
            Err(error) => Err(error),
        }
    }
}

fn unavailable(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
    )
}

fn disconnected_during_handshake(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::UnexpectedEof
            | io::ErrorKind::BrokenPipe
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::NotConnected
    )
}

fn connect_or_spawn() -> io::Result<Connection> {
    let deadline = Instant::now() + CONNECT_TIMEOUT;
    let mut started = false;
    let mut spawn_error = None;
    loop {
        match transport::connect() {
            Ok(stream) => match Connection::new(stream) {
                Ok(connection) => return Ok(connection),
                // No request was sent. An idle manager can have exited between
                // connect and handshake; retrying here is not a mutation replay.
                Err(error)
                    if disconnected_during_handshake(&error) && Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(50));
                }
                Err(error) => return Err(error),
            },
            Err(error) if unavailable(&error) && !started => {
                // A manager that cannot read the rules would otherwise exit
                // before it can explain the damaged or newer document.
                store::offline()?;
                spawn_error = transport::spawn().err();
                started = true;
            }
            Err(error) if unavailable(&error) && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(50))
            }
            Err(error) if unavailable(&error) => {
                return Err(match spawn_error {
                    Some(error) => io::Error::new(error.kind(), "could not start ports manager"),
                    None => io::Error::new(
                        io::ErrorKind::TimedOut,
                        "ports manager did not start; no request was sent",
                    ),
                });
            }
            Err(error) => return Err(error),
        }
    }
}

fn absolute(path: PathBuf) -> io::Result<PathBuf> {
    let path = if path.is_absolute() {
        path
    } else {
        std::env::current_dir()?.join(path)
    };
    if path.as_os_str().len() > 4096
        || path
            .to_str()
            .is_none_or(|s| s.chars().any(char::is_control))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid local SSH context",
        ));
    }
    Ok(path)
}

fn agent() -> io::Result<Option<PathBuf>> {
    match std::env::var_os("SSH_AUTH_SOCK") {
        Some(value) if !value.is_empty() => absolute(PathBuf::from(value)).map(Some),
        _ => Ok(None),
    }
}

fn prepare_spec(mut spec: Spec) -> io::Result<Spec> {
    spec.identity = spec.identity.map(absolute).transpose()?;
    Ok(spec)
}

fn prepare_action(action: Action) -> io::Result<Action> {
    Ok(match action {
        Action::Add(spec) => Action::Add(prepare_spec(spec)?),
        Action::Edit(id, rev, spec) => Action::Edit(id, rev, prepare_spec(spec)?),
        Action::Start(id, rev, identity) => {
            Action::Start(id, rev, identity.map(absolute).transpose()?)
        }
        Action::Restart(id, rev, identity) => {
            Action::Restart(id, rev, identity.map(absolute).transpose()?)
        }
        other => other,
    })
}

fn unexpected() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid ports manager response")
}

pub(super) fn list() -> io::Result<Vec<Rule>> {
    for attempt in 0..2 {
        let stream = match transport::connect() {
            Ok(stream) => stream,
            Err(error) if unavailable(&error) => {
                let rules = store::offline()?;
                observe(&rules, 0);
                return Ok(rules);
            }
            Err(error) => return Err(error),
        };
        let mut connection = match Connection::new(stream) {
            Ok(connection) => connection,
            Err(error) if attempt == 0 && disconnected_during_handshake(&error) => continue,
            Err(error) => return Err(error),
        };
        return match connection.request(Request::List, false)? {
            Response::Rules(rules) => {
                observe(&rules, connection.instance);
                Ok(rules)
            }
            _ => Err(unexpected()),
        };
    }
    Err(io::Error::new(
        io::ErrorKind::ConnectionAborted,
        "ports manager disconnected",
    ))
}

pub(super) fn apply(action: Action) -> io::Result<Vec<Rule>> {
    let action = prepare_action(action)?;
    let mut connection = connect_or_spawn()?;
    validate_instance(&action, connection.instance)?;
    let ssh_agent = match &action {
        Action::Add(_)
        | Action::Edit(_, _, _)
        | Action::Start(_, _, _)
        | Action::Restart(_, _, _) => agent()?,
        Action::Stop(_, _) | Action::Remove(_, _) | Action::Keep(_, _) => None,
    };
    match connection.request(
        Request::Apply {
            action,
            agent: ssh_agent,
        },
        true,
    )? {
        Response::Rules(rules) => {
            observe(&rules, connection.instance);
            Ok(rules)
        }
        _ => Err(unexpected()),
    }
}

pub(super) fn lease() -> io::Result<Lease> {
    let mut connection = connect_or_spawn()?;
    if !matches!(
        connection.request(Request::LeaseList, false)?,
        Response::Rules(_)
    ) {
        return Err(unexpected());
    }
    Ok(Lease {
        connection: Arc::new(Mutex::new(connection)),
    })
}

pub(super) fn lease_add(lease: &mut Lease, spec: Spec) -> io::Result<Rule> {
    let mut connection = lease
        .connection
        .lock()
        .map_err(|_| io::Error::other("ports lease unavailable"))?;
    match connection.request(
        Request::LeaseAdd {
            spec: prepare_spec(spec)?,
            agent: agent()?,
        },
        true,
    )? {
        Response::Rule(rule) => Ok(rule),
        _ => Err(unexpected()),
    }
}

pub(super) fn lease_list(lease: &mut Lease) -> io::Result<Vec<Rule>> {
    let mut connection = lease
        .connection
        .lock()
        .map_err(|_| io::Error::other("ports lease unavailable"))?;
    match connection.request(Request::LeaseList, false)? {
        Response::Rules(rules) => Ok(rules),
        _ => Err(unexpected()),
    }
}

pub(super) fn lease_stop(lease: &mut Lease, id: u64, revision: u64) -> io::Result<()> {
    let mut connection = lease
        .connection
        .lock()
        .map_err(|_| io::Error::other("ports lease unavailable"))?;
    match connection.request(Request::LeaseStop { id, revision }, true)? {
        Response::Done => Ok(()),
        _ => Err(unexpected()),
    }
}
