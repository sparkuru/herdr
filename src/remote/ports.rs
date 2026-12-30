//! Local loopback forwarding and the foreground CLI's temporary lease.
use std::io;
use std::path::Path;

const USAGE: &str = "usage: herdr --remote TARGET ports [LOCAL:REMOTE ...]";
#[cfg(any(unix, windows))]
const COMMANDS: &str = "Commands: add LOCAL:REMOTE | list | open LOCAL | close LOCAL | quit";

#[cfg(any(unix, windows))]
pub(crate) use manager::PortForward;

#[cfg(not(any(unix, windows)))]
// The cross-platform manager API keeps this type available on other clients.
#[allow(dead_code)]
#[derive(Clone, Debug)]
pub(crate) struct PortForward;

#[cfg(not(any(unix, windows)))]
// Retain the same forwarding contract on unsupported platforms.
#[allow(dead_code)]
impl PortForward {
    #[cfg(test)]
    pub(crate) fn start(
        target: &str,
        local: u16,
        remote: u16,
        identity: Option<&Path>,
    ) -> io::Result<Self> {
        Self::start_managed(target, local, remote, identity, None)
    }

    pub(crate) fn start_managed(
        _target: &str,
        _local: u16,
        _remote: u16,
        _identity: Option<&Path>,
        _agent: Option<&Path>,
    ) -> io::Result<Self> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Ports is unavailable on this platform",
        ))
    }

    pub(crate) fn error(&self) -> Option<String> {
        None
    }

    pub(crate) fn connections(&self) -> usize {
        0
    }
}

pub(crate) fn run_remote_ports(
    target: &str,
    args: &[String],
    identity: Option<&Path>,
) -> io::Result<i32> {
    if matches!(args, [arg] if matches!(arg.as_str(), "--help" | "-h" | "help")) {
        println!("{USAGE}");
        #[cfg(any(unix, windows))]
        println!("{COMMANDS}");
        return Ok(0);
    }
    #[cfg(any(unix, windows))]
    {
        manager::run(target, args, identity)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (target, identity);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Ports is unavailable on this platform",
        ))
    }
}

#[cfg(any(unix, windows))]
mod manager {
    use super::{io, COMMANDS, USAGE};
    use crate::remote::process::OwnedSshChild;
    use std::collections::BTreeMap;
    use std::io::{BufRead, Read};
    use std::net::{Ipv4Addr, TcpListener};
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc, Arc, Mutex,
    };
    use std::thread::{self, JoinHandle};
    use std::time::{Duration, Instant};

    const MAX_FORWARDS: usize = 16;
    const MAX_CONNECTIONS: usize = 8;
    const MAX_TOTAL_CONNECTIONS: usize = 128;
    const MAX_DIAGNOSTIC_BYTES: usize = 8192;
    static ACTIVE_SSH_CHILDREN: AtomicUsize = AtomicUsize::new(0);

    struct ChildPermit;

    impl ChildPermit {
        fn acquire() -> Option<Self> {
            ACTIVE_SSH_CHILDREN
                .fetch_update(Ordering::AcqRel, Ordering::Acquire, |count| {
                    (count < MAX_TOTAL_CONNECTIONS).then_some(count + 1)
                })
                .ok()
                .map(|_| Self)
        }
    }

    impl Drop for ChildPermit {
        fn drop(&mut self) {
            ACTIVE_SSH_CHILDREN.fetch_sub(1, Ordering::AcqRel);
        }
    }

    fn port(value: &str) -> io::Result<u16> {
        value
            .parse::<u16>()
            .ok()
            .filter(|&p| p != 0 && value.bytes().all(|b| b.is_ascii_digit()))
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "expected a port from 1 to 65535",
                )
            })
    }

    fn pair(value: &str) -> io::Result<(u16, u16)> {
        let (local, remote) = value
            .split_once(':')
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "expected LOCAL:REMOTE"))?;
        Ok((port(local)?, port(remote)?))
    }

    fn ssh_base(identity: Option<&Path>) -> Command {
        let mut command = Command::new("ssh");
        command.env_remove("HERDR_PORTS_SSH_IDENTITY");
        if let Some(identity) = identity {
            command.arg("-i").arg(identity);
        }
        command.args([
            "-T",
            "-oBatchMode=yes",
            "-oStrictHostKeyChecking=yes",
            "-oUpdateHostKeys=no",
            "-oConnectTimeout=10",
            "-oConnectionAttempts=1",
            "-oServerAliveInterval=15",
            "-oServerAliveCountMax=3",
            "-oControlMaster=no",
            "-oControlPath=none",
            "-oControlPersist=no",
            "-oForkAfterAuthentication=no",
            "-oStdinNull=no",
            "-oClearAllForwardings=yes",
            "-oPermitLocalCommand=no",
        ]);
        command
    }

    fn ssh(target: &str, remote: u16, identity: Option<&Path>, agent: Option<&Path>) -> Command {
        let mut command = ssh_base(identity);
        match agent {
            Some(agent) => {
                command.env("SSH_AUTH_SOCK", agent);
            }
            None => {
                command.env_remove("SSH_AUTH_SOCK");
            }
        }
        command.arg("-W");
        command.arg(format!("127.0.0.1:{remote}")).arg(target);
        command
    }

    struct Forward {
        listener: TcpListener,
        remote: u16,
        children: Vec<ForwardChild>,
        quiet: bool,
    }

    struct ForwardChild {
        process: OwnedSshChild,
        stderr: Option<crate::platform::ChildPipe>,
        diagnostic: Vec<u8>,
        _permit: ChildPermit,
        #[cfg(windows)]
        bridge: Option<crate::platform::ports_forward::Bridge>,
    }

    impl ForwardChild {
        fn new(mut process: OwnedSshChild, permit: ChildPermit) -> io::Result<Self> {
            let stderr = process
                .0
                .stderr
                .take()
                .map(crate::platform::ChildPipe::new_reader)
                .transpose()?;
            Ok(Self {
                process,
                stderr,
                diagnostic: Vec::new(),
                _permit: permit,
                #[cfg(windows)]
                bridge: None,
            })
        }

        fn drain_stderr(&mut self) {
            // Keep draining after the retained prefix fills, without allowing a
            // noisy child to monopolize the worker or retain unbounded output.
            for _ in 0..8 {
                let Some(stderr) = &mut self.stderr else {
                    break;
                };
                let mut buffer = [0; 1024];
                match stderr.read(&mut buffer) {
                    Ok(0) => {
                        self.stderr = None;
                        break;
                    }
                    Ok(count) => {
                        let available = MAX_DIAGNOSTIC_BYTES - self.diagnostic.len();
                        self.diagnostic
                            .extend_from_slice(&buffer[..count.min(available)]);
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => {
                        self.stderr = None;
                        break;
                    }
                }
            }
        }

        fn failure(&self, status: std::process::ExitStatus) -> io::Error {
            let diagnostic = String::from_utf8_lossy(&self.diagnostic).to_ascii_lowercase();
            let reason = if diagnostic.contains("host key verification failed")
                || diagnostic.contains("remote host identification has changed")
            {
                "host key verification failed"
            } else if diagnostic.contains("permission denied (publickey")
                || diagnostic.contains("permission denied (keyboard-interactive")
                || diagnostic.contains("permission denied (password")
                || diagnostic.contains("too many authentication failures")
            {
                "SSH authentication failed"
            } else if diagnostic.contains("could not resolve hostname") {
                "SSH host name could not be resolved"
            } else if diagnostic.contains("connection timed out") {
                "SSH connection timed out"
            } else if diagnostic.contains("connection refused") {
                "SSH connection or remote loopback port was refused"
            } else {
                "SSH forwarding failed"
            };
            // Never expose the original SSH output, which can include target,
            // identity, configuration or remote-provided text.
            io::Error::other(format!("{reason} ({status})"))
        }
    }

    impl Forward {
        fn bind(local: u16, remote: u16, quiet: bool) -> io::Result<Self> {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, local)).map_err(|e| {
                io::Error::new(e.kind(), format!("cannot listen on 127.0.0.1:{local}: {e}"))
            })?;
            listener.set_nonblocking(true)?;
            Ok(Self {
                listener,
                remote,
                children: vec![],
                quiet,
            })
        }

        fn tick(
            &mut self,
            target: &str,
            identity: Option<&Path>,
            agent: Option<&Path>,
        ) -> io::Result<()> {
            let mut i = 0;
            while i < self.children.len() {
                self.children[i].drain_stderr();
                if let Some(status) = self.children[i].process.0.try_wait()? {
                    #[cfg(windows)]
                    if self.children[i]
                        .bridge
                        .as_ref()
                        .is_some_and(|bridge| bridge.draining())
                    {
                        i += 1;
                        continue;
                    }
                    let mut child = self.children.swap_remove(i);
                    child.drain_stderr();
                    if !status.success() {
                        return Err(child.failure(status));
                    }
                } else {
                    #[cfg(windows)]
                    if self.children[i]
                        .bridge
                        .as_mut()
                        .is_some_and(|bridge| bridge.stalled())
                    {
                        self.children.swap_remove(i);
                        continue;
                    }
                    i += 1;
                }
            }
            while self.children.len() < MAX_CONNECTIONS {
                let Some(permit) = ChildPermit::acquire() else {
                    break;
                };
                let stream = match self.listener.accept() {
                    Ok((stream, _)) => stream,
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e),
                };
                let mut command = ssh(target, self.remote, identity, agent);
                if self.quiet {
                    // Keep bounded, private diagnostics for failure classification.
                    command.stderr(Stdio::piped());
                }
                #[cfg(unix)]
                {
                    crate::platform::ssh_forward_stdio(&mut command, stream)?;
                    self.children
                        .push(ForwardChild::new(OwnedSshChild(command.spawn()?), permit)?);
                }
                #[cfg(windows)]
                {
                    crate::platform::configure_background_command(&mut command);
                    command.stdin(Stdio::piped()).stdout(Stdio::piped());
                    let mut child = ForwardChild::new(OwnedSshChild(command.spawn()?), permit)?;
                    child.bridge = Some(crate::platform::ports_forward::Bridge::start(
                        &mut child.process.0,
                        stream,
                    )?);
                    self.children.push(child);
                }
            }
            Ok(())
        }
    }

    fn validate_target(target: &str) -> io::Result<()> {
        crate::remote::validate_remote_target(target)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid SSH target"))?;
        // The target is one argument, but SSH configurations can interpolate it
        // into a ProxyCommand. Reject shell metacharacters as well as controls.
        if target.len() > 1024
            // URI percent escapes may be decoded before a configured proxy
            // interpolates the host. Plain IPv6 zone identifiers remain valid.
            || (target.starts_with("ssh://") && target.contains('%'))
            || !target.chars().all(|ch| {
                ch.is_alphanumeric()
                    || matches!(ch, '-' | '_' | '.' | '@' | ':' | '/' | '%' | '+' | '[' | ']')
            })
            || target
                .strip_prefix("ssh://")
                .unwrap_or(target)
                .rsplit_once('@')
                .is_some_and(|(userinfo, _)| userinfo.contains(':'))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid SSH target",
            ));
        }
        Ok(())
    }

    /// Owns one loopback listener and the independent SSH children it creates.
    /// Starting a listener does not establish or verify the remote connection.
    #[derive(Clone, Debug)]
    pub(crate) struct PortForward {
        inner: Arc<PortForwardInner>,
    }

    #[derive(Debug)]
    struct PortForwardInner {
        stop: mpsc::Sender<()>,
        worker: Option<JoinHandle<()>>,
        error: Arc<Mutex<Option<String>>>,
        connections: Arc<AtomicUsize>,
    }

    impl PortForward {
        #[cfg(test)]
        pub(crate) fn start(
            target: &str,
            local: u16,
            remote: u16,
            identity: Option<&Path>,
        ) -> io::Result<Self> {
            let agent = std::env::var_os("SSH_AUTH_SOCK")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from);
            Self::start_managed(target, local, remote, identity, agent.as_deref())
        }

        pub(crate) fn start_managed(
            target: &str,
            local: u16,
            remote: u16,
            identity: Option<&Path>,
            agent: Option<&Path>,
        ) -> io::Result<Self> {
            validate_target(target)?;
            if local == 0 || remote == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "expected ports from 1 to 65535",
                ));
            }
            if let Some(identity) = identity {
                crate::remote::validate_remote_identity(&identity.to_string_lossy()).map_err(
                    |_| io::Error::new(io::ErrorKind::InvalidInput, "invalid SSH identity path"),
                )?;
                crate::remote::validate_remote_identity_file(identity).map_err(|error| {
                    io::Error::new(error.kind(), "SSH identity file is not accessible")
                })?;
            }
            let forward = Forward::bind(local, remote, true)?;
            Self::spawn(
                forward,
                target.to_owned(),
                identity.map(Path::to_path_buf),
                agent.map(Path::to_path_buf),
            )
        }

        fn spawn(
            forward: Forward,
            target: String,
            identity: Option<PathBuf>,
            agent: Option<PathBuf>,
        ) -> io::Result<Self> {
            let (stop, stopped) = mpsc::channel();
            let error = Arc::new(Mutex::new(None));
            let worker_error = Arc::clone(&error);
            let connections = Arc::new(AtomicUsize::new(0));
            let worker_connections = Arc::clone(&connections);
            let worker = thread::Builder::new()
                .name("herdr-port-forward".to_owned())
                .spawn(move || {
                    // Moving the forward into this closure guarantees its listener and
                    // children are dropped before a terminal error becomes visible.
                    let tick_connections = Arc::clone(&worker_connections);
                    let result =
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                            let mut forward = forward;
                            loop {
                                match stopped.try_recv() {
                                    Ok(()) | Err(mpsc::TryRecvError::Disconnected) => {
                                        return Ok::<(), io::Error>(());
                                    }
                                    Err(mpsc::TryRecvError::Empty) => {}
                                }
                                let result =
                                    forward.tick(&target, identity.as_deref(), agent.as_deref());
                                tick_connections.store(forward.children.len(), Ordering::Release);
                                result?;
                                match stopped.recv_timeout(Duration::from_millis(50)) {
                                    Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                                        return Ok(());
                                    }
                                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                                }
                            }
                        }));
                    worker_connections.store(0, Ordering::Release);
                    let message = match result {
                        Ok(Ok(())) => None,
                        Ok(Err(error)) => Some(error.to_string()),
                        Err(_) => Some("SSH forwarding worker failed".to_owned()),
                    };
                    if let Some(message) = message {
                        *worker_error
                            .lock()
                            .unwrap_or_else(|error| error.into_inner()) = Some(message);
                    }
                })?;
            Ok(Self {
                inner: Arc::new(PortForwardInner {
                    stop,
                    worker: Some(worker),
                    error,
                    connections,
                }),
            })
        }

        /// A reported terminal error means the listener has already been released.
        pub(crate) fn error(&self) -> Option<String> {
            self.inner
                .error
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .clone()
        }

        /// Counts the currently owned SSH connections, not queued TCP accepts.
        pub(crate) fn connections(&self) -> usize {
            self.inner.connections.load(Ordering::Acquire)
        }
    }

    impl Drop for PortForwardInner {
        fn drop(&mut self) {
            let _ = self.stop.send(());
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
        }
    }

    trait LeaseClient: Sized {
        fn connect() -> io::Result<Self>;
        fn add(
            &mut self,
            spec: crate::ports_manager::Spec,
        ) -> io::Result<crate::ports_manager::Rule>;
        fn list(&mut self) -> io::Result<Vec<crate::ports_manager::Rule>>;
        fn stop(&mut self, id: u64, revision: u64) -> io::Result<()>;
    }

    impl LeaseClient for crate::ports_manager::Lease {
        fn connect() -> io::Result<Self> {
            crate::ports_manager::Lease::connect()
        }

        fn add(
            &mut self,
            spec: crate::ports_manager::Spec,
        ) -> io::Result<crate::ports_manager::Rule> {
            crate::ports_manager::Lease::add(self, spec)
        }

        fn list(&mut self) -> io::Result<Vec<crate::ports_manager::Rule>> {
            crate::ports_manager::Lease::list(self)
        }

        fn stop(&mut self, id: u64, revision: u64) -> io::Result<()> {
            crate::ports_manager::Lease::stop(self, id, revision)
        }
    }

    struct Ports<L: LeaseClient> {
        target: String,
        identity: Option<PathBuf>,
        lease: Option<L>,
        forwards: BTreeMap<u16, crate::ports_manager::Rule>,
        browsers: Vec<Child>,
        last_poll: Instant,
    }

    impl<L: LeaseClient> Ports<L> {
        fn new(target: &str, identity: Option<PathBuf>) -> Self {
            Self {
                target: target.to_owned(),
                identity,
                lease: None,
                forwards: BTreeMap::new(),
                browsers: Vec::new(),
                last_poll: Instant::now(),
            }
        }

        fn refresh(&mut self) -> io::Result<()> {
            let Some(lease) = &mut self.lease else {
                self.last_poll = Instant::now();
                return Ok(());
            };
            let rules = lease.list()?;
            for previous in self.forwards.values() {
                match rules.iter().find(|rule| rule.id == previous.id) {
                    Some(rule) if rule.listening => {}
                    Some(rule) => {
                        if let Some(error) = &rule.error {
                            eprintln!("Closed 127.0.0.1:{}: {error}", previous.local);
                        } else {
                            eprintln!("Closed 127.0.0.1:{}", previous.local);
                        }
                    }
                    None => eprintln!(
                        "Port 127.0.0.1:{} is no longer managed by this CLI",
                        previous.local
                    ),
                }
            }
            self.forwards = rules
                .into_iter()
                .filter(|rule| rule.listening)
                .map(|rule| (rule.local, rule))
                .collect();
            self.last_poll = Instant::now();
            Ok(())
        }

        fn add(&mut self, local: u16, remote: u16) -> io::Result<()> {
            self.refresh()?;
            if self.forwards.contains_key(&local) {
                return Err(io::Error::new(
                    io::ErrorKind::AddrInUse,
                    format!("port {local} already managed"),
                ));
            }
            if self.forwards.len() >= MAX_FORWARDS {
                return Err(io::Error::other("too many forwards"));
            }
            if self.lease.is_none() {
                self.lease = Some(L::connect()?);
            }
            let lease = self
                .lease
                .as_mut()
                .ok_or_else(|| io::Error::other("could not establish a port forwarding lease"))?;
            let rule = lease.add(crate::ports_manager::Spec {
                target: self.target.clone(),
                local,
                remote,
                identity: self.identity.clone(),
            })?;
            if !rule.listening {
                return Err(io::Error::other(
                    rule.error
                        .unwrap_or_else(|| "could not start forwarding".to_owned()),
                ));
            }
            self.forwards.insert(local, rule);
            Ok(())
        }

        fn list(&self) {
            if self.forwards.is_empty() {
                println!("No managed forwards");
            }
            for (local, rule) in &self.forwards {
                println!(
                    "Listening 127.0.0.1:{local} -> remote 127.0.0.1:{} ({} SSH connections)",
                    rule.remote, rule.connections
                );
            }
        }

        fn command(&mut self, line: &str) -> io::Result<bool> {
            let words = line.split_whitespace().collect::<Vec<_>>();
            match words.as_slice() {
                ["quit"] | ["exit"] => return Ok(false),
                ["help"] => println!("{COMMANDS}"),
                [] => {}
                ["list"] => {
                    self.refresh()?;
                    self.list();
                }
                ["add", value] => {
                    let (local, remote) = pair(value)?;
                    self.add(local, remote)?;
                    self.list();
                }
                [action @ ("open" | "close"), value] => {
                    let local = port(value)?;
                    self.refresh()?;
                    let rule = self.forwards.get(&local).ok_or_else(|| {
                        io::Error::other(format!("port {local} is not managed here"))
                    })?;
                    if *action == "close" {
                        let lease = self.lease.as_mut().ok_or_else(|| {
                            io::Error::other("port forwarding lease is unavailable")
                        })?;
                        lease.stop(rule.id, rule.revision)?;
                        self.forwards.remove(&local);
                        println!("Closed 127.0.0.1:{local}");
                    } else {
                        let url = format!("http://127.0.0.1:{local}/");
                        if let Some(url) = crate::app::actions::safe_web_url(&url) {
                            if let Some(child) = crate::platform::open_url(url)? {
                                self.browsers.push(child);
                            }
                        }
                    }
                }
                _ => return Err(io::Error::new(io::ErrorKind::InvalidInput, COMMANDS)),
            }
            Ok(true)
        }

        fn tick(&mut self) -> io::Result<()> {
            self.browsers.retain_mut(|child| match child.try_wait() {
                Ok(None) => true,
                Ok(Some(status)) if status.success() => false,
                _ => {
                    eprintln!("Could not open the local browser");
                    false
                }
            });
            if self.last_poll.elapsed() >= Duration::from_millis(250) {
                self.refresh()?;
            }
            Ok(())
        }
    }

    pub(super) fn run(target: &str, args: &[String], identity: Option<&Path>) -> io::Result<i32> {
        let mut requested = BTreeMap::new();
        for arg in args {
            let Ok((local, remote)) = pair(arg) else {
                eprintln!("{USAGE}");
                return Ok(2);
            };
            if requested.insert(local, remote).is_some() || requested.len() > MAX_FORWARDS {
                eprintln!("Expected at most {MAX_FORWARDS} distinct local ports");
                return Ok(2);
            }
        }
        validate_target(target)?;
        let session = crate::session::active_name()
            .unwrap_or_else(|| crate::session::DEFAULT_SESSION_NAME.to_owned());
        if !crate::remote::remote_status(target, &session, identity)?.compatible {
            return Err(io::Error::other("incompatible remote Herdr binary"));
        }
        let identity = identity
            .map(|path| -> io::Result<PathBuf> {
                if path.is_absolute() {
                    Ok(path.to_path_buf())
                } else {
                    Ok(std::env::current_dir()?.join(path))
                }
            })
            .transpose()?;
        let mut ports = Ports::<crate::ports_manager::Lease>::new(target, identity);
        let stop = Arc::new(AtomicBool::new(false));
        let signal = stop.clone();
        ctrlc::set_handler(move || signal.store(true, Ordering::Release))
            .map_err(io::Error::other)?;
        for (local, remote) in requested {
            ports.add(local, remote)?;
        }
        println!("Ports for {target:?} (session {session:?})");
        ports.list();
        println!("{COMMANDS}");
        let (input, lines) = mpsc::sync_channel(16);
        std::thread::spawn(move || {
            for line in io::stdin().lock().lines() {
                if input.send(line).is_err() {
                    break;
                }
            }
        });
        while !stop.load(Ordering::Acquire) {
            ports.tick()?;
            match lines.recv_timeout(Duration::from_millis(50)) {
                Ok(line) => match ports.command(&line?) {
                    Ok(true) => {}
                    Ok(false) => break,
                    Err(error) => eprintln!("{error}"),
                },
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
        Ok(0)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::io::{Read, Write};
        use std::net::TcpStream;
        use std::time::Instant;

        #[derive(Default)]
        struct TestLease {
            next_id: u64,
            forwards: BTreeMap<u64, (crate::ports_manager::Rule, PortForward)>,
        }

        impl LeaseClient for TestLease {
            fn connect() -> io::Result<Self> {
                Ok(Self::default())
            }

            fn add(
                &mut self,
                spec: crate::ports_manager::Spec,
            ) -> io::Result<crate::ports_manager::Rule> {
                let forward = PortForward::start_managed(
                    &spec.target,
                    spec.local,
                    spec.remote,
                    spec.identity.as_deref(),
                    None,
                )?;
                self.next_id += 1;
                let rule = crate::ports_manager::Rule {
                    id: self.next_id,
                    revision: 1,
                    target: spec.target,
                    local: spec.local,
                    remote: spec.remote,
                    temporary: true,
                    needs_identity: spec.identity.is_some(),
                    listening: true,
                    connections: 0,
                    error: None,
                };
                self.forwards.insert(rule.id, (rule.clone(), forward));
                Ok(rule)
            }

            fn list(&mut self) -> io::Result<Vec<crate::ports_manager::Rule>> {
                Ok(self
                    .forwards
                    .values_mut()
                    .map(|(rule, forward)| {
                        rule.error = forward.error();
                        rule.listening = rule.error.is_none();
                        rule.connections = forward.connections();
                        rule.clone()
                    })
                    .collect())
            }

            fn stop(&mut self, id: u64, revision: u64) -> io::Result<()> {
                if self
                    .forwards
                    .get(&id)
                    .is_none_or(|(rule, _)| rule.revision != revision)
                {
                    return Err(io::Error::other("stale port forwarding rule"));
                }
                self.forwards.remove(&id);
                Ok(())
            }
        }

        fn unused_local_port() -> u16 {
            TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
                .unwrap()
                .local_addr()
                .unwrap()
                .port()
        }

        #[cfg(unix)]
        fn test_child(process: OwnedSshChild) -> ForwardChild {
            ForwardChild::new(process, ChildPermit::acquire().expect("child capacity")).unwrap()
        }

        #[test]
        fn port_forward_validates_input_before_binding() {
            fn assert_send_sync<T: Send + Sync>() {}
            assert_send_sync::<PortForward>();

            for target in [
                "",
                "-oProxyCommand=bad",
                "host\nInjected",
                "host name",
                "host;command",
                "$(command)",
                "ssh://user:secret@host",
                "ssh://host%3Bcommand",
            ] {
                assert_eq!(
                    PortForward::start(target, 1, 80, None).unwrap_err().kind(),
                    io::ErrorKind::InvalidInput,
                    "target {target:?}"
                );
            }
            for target in ["lab-aio", "user@host", "ssh://user@[::1]:2222", "主机"] {
                assert!(validate_target(target).is_ok(), "target {target:?}");
            }
            for (local, remote) in [(0, 80), (80, 0)] {
                assert_eq!(
                    PortForward::start("demo", local, remote, None)
                        .unwrap_err()
                        .kind(),
                    io::ErrorKind::InvalidInput
                );
            }
            let invalid_identity = Path::new("-option");
            assert_eq!(
                PortForward::start("demo", 1, 80, Some(invalid_identity))
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidInput
            );
            let missing_identity = std::env::temp_dir().join(format!(
                "herdr-missing-port-identity-{}",
                std::process::id()
            ));
            let error = PortForward::start("demo", 1, 80, Some(&missing_identity)).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::NotFound);
            assert!(!error.to_string().contains("herdr-missing-port-identity"));
        }

        #[test]
        fn port_forward_binds_loopback_and_drop_releases_only_its_listener() {
            let inspected = Forward::bind(0, 80, true).unwrap();
            assert_eq!(
                inspected.listener.local_addr().unwrap().ip(),
                std::net::IpAddr::V4(Ipv4Addr::LOCALHOST)
            );
            drop(inspected);

            let external = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let external_addr = external.local_addr().unwrap();
            assert_eq!(
                PortForward::start("demo", external_addr.port(), 80, None)
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::AddrInUse
            );
            let local = unused_local_port();
            let forward = PortForward::start("demo", local, 80, None).unwrap();
            let retained = forward.clone();
            assert_eq!(forward.error(), None);
            assert_eq!(forward.connections(), 0);
            assert_eq!(
                TcpListener::bind((Ipv4Addr::LOCALHOST, local))
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::AddrInUse
            );
            drop(forward);
            assert_eq!(
                TcpListener::bind((Ipv4Addr::LOCALHOST, local))
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::AddrInUse
            );
            drop(retained);
            let _reclaimed = TcpListener::bind((Ipv4Addr::LOCALHOST, local)).unwrap();
            assert_eq!(
                TcpListener::bind(external_addr).unwrap_err().kind(),
                io::ErrorKind::AddrInUse
            );
        }

        #[test]
        #[cfg(unix)]
        fn port_forward_drop_reaps_owned_child_and_preserves_unrelated_child() {
            let mut forward = Forward::bind(0, 80, true).unwrap();
            let local = forward.listener.local_addr().unwrap();
            let child = OwnedSshChild(Command::new("sleep").arg("30").spawn().unwrap());
            let child_pid = child.0.id();
            let mut unrelated = OwnedSshChild(Command::new("sleep").arg("30").spawn().unwrap());
            forward.children.push(test_child(child));
            let handle = PortForward::spawn(forward, "demo".to_owned(), None, None).unwrap();
            drop(handle);
            assert!(!crate::platform::process_exists(child_pid));
            assert!(unrelated.0.try_wait().unwrap().is_none());
            let _reclaimed = TcpListener::bind(local).unwrap();
        }

        #[test]
        #[cfg(unix)]
        fn port_forward_tracks_connections_until_child_exit() {
            let mut forward = Forward::bind(0, 80, true).unwrap();
            let mut child = OwnedSshChild(
                Command::new("sh")
                    .args(["-c", "read line || exit 0"])
                    .stdin(Stdio::piped())
                    .spawn()
                    .unwrap(),
            );
            let input = child.0.stdin.take().unwrap();
            forward.children.push(test_child(child));
            let handle = PortForward::spawn(forward, "demo".to_owned(), None, None).unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            while handle.connections() != 1 {
                assert!(Instant::now() < deadline, "connection was not counted");
                thread::sleep(Duration::from_millis(10));
            }
            drop(input);
            while handle.connections() != 0 {
                assert!(
                    Instant::now() < deadline,
                    "finished connection was retained"
                );
                thread::sleep(Duration::from_millis(10));
            }
            assert_eq!(handle.error(), None);
        }

        #[test]
        #[cfg(unix)]
        fn port_forward_publishes_error_only_after_releasing_resources() {
            let mut forward = Forward::bind(0, 80, true).unwrap();
            let local = forward.listener.local_addr().unwrap();
            let mut failed = OwnedSshChild(
                Command::new("sh")
                    .args([
                        "-c",
                        "printf '%s\\n' 'private-identity: Permission denied (publickey)' >&2; exit 255",
                    ])
                    .stderr(Stdio::piped())
                    .spawn()
                    .unwrap(),
            );
            assert!(!failed.0.wait().unwrap().success());
            let live = OwnedSshChild(Command::new("sleep").arg("30").spawn().unwrap());
            let live_pid = live.0.id();
            forward
                .children
                .extend([test_child(failed), test_child(live)]);
            let handle = PortForward::spawn(forward, "demo".to_owned(), None, None).unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            let error = loop {
                if let Some(error) = handle.error() {
                    break error;
                }
                assert!(Instant::now() < deadline, "worker did not report failure");
                thread::sleep(Duration::from_millis(10));
            };
            assert!(error.contains("SSH authentication failed"));
            assert!(!error.contains("private-identity"));
            assert_eq!(handle.error().as_deref(), Some(error.as_str()));
            assert!(!crate::platform::process_exists(live_pid));
            let _reclaimed = TcpListener::bind(local).unwrap();
        }

        #[test]
        #[cfg(unix)]
        fn port_forward_drains_noisy_child_without_exposing_diagnostics() {
            let mut forward = Forward::bind(0, 80, true).unwrap();
            let local = forward.listener.local_addr().unwrap();
            let child = OwnedSshChild(
                Command::new("sh")
                    .args([
                        "-c",
                        "i=0; while [ \"$i\" -lt 8192 ]; do printf 'private-identity'; i=$((i+1)); done >&2; exit 255",
                    ])
                    .stderr(Stdio::piped())
                    .spawn()
                    .unwrap(),
            );
            forward.children.push(test_child(child));
            let handle = PortForward::spawn(forward, "demo".to_owned(), None, None).unwrap();
            let deadline = Instant::now() + Duration::from_secs(15);
            let error = loop {
                if let Some(error) = handle.error() {
                    break error;
                }
                assert!(Instant::now() < deadline, "noisy child stalled the worker");
                thread::sleep(Duration::from_millis(10));
            };
            assert!(error.contains("SSH forwarding failed"));
            assert!(!error.contains("private-identity"));
            let _reclaimed = TcpListener::bind(local).unwrap();
        }

        #[test]
        #[ignore = "requires an explicitly selected SSH target and unused remote loopback port"]
        fn port_forward_real_ssh_smoke() {
            let target = std::env::var("HERDR_PORT_SMOKE_TARGET")
                .expect("set HERDR_PORT_SMOKE_TARGET to the test SSH alias");
            let remote: u16 = std::env::var("HERDR_PORT_SMOKE_REMOTE_PORT")
                .expect("set HERDR_PORT_SMOKE_REMOTE_PORT to an unused remote loopback port")
                .parse()
                .expect("remote test port must be a number from 1 to 65535");
            assert_ne!(remote, 0);
            validate_target(&target).unwrap();

            // Bind our own temporary remote listener before connecting the forward.
            // A busy port fails here, so the test never intentionally contacts an
            // existing service. The fixture has a deadline even if SSH is killed.
            let script = "import socket,sys; s=socket.socket(); s.bind(('127.0.0.1',int(sys.argv[1]))); s.listen(1); s.settimeout(30); print('HERDR_PORT_SMOKE_READY',flush=True); c,_=s.accept(); c.settimeout(10); data=c.makefile('rb').read(len(b'HERDR_PORT_SMOKE_PING')); c.sendall(b'HERDR_PORT_SMOKE_OK' if data == b'HERDR_PORT_SMOKE_PING' else b'BAD'); c.recv(1); c.close(); s.close()";
            let remote_command = format!(
                "python3 -u -c {} {remote}",
                crate::remote::shell_quote(script)
            );
            let mut command = ssh_base(None);
            command
                .arg(&target)
                .arg(remote_command)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            let mut server = OwnedSshChild(command.spawn().unwrap());
            let stdout = server.0.stdout.take().unwrap();
            let mut stdout = crate::platform::ChildPipe::new_reader(stdout).unwrap();
            let deadline = Instant::now() + Duration::from_secs(20);
            let mut received = Vec::new();
            loop {
                let mut bytes = [0; 256];
                match stdout.read(&mut bytes) {
                    Ok(0) => panic!("remote test listener exited before readiness"),
                    Ok(count) => received.extend_from_slice(&bytes[..count]),
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(error) => panic!("remote test listener output failed: {error}"),
                }
                assert!(received.len() <= 4096, "unexpected remote fixture output");
                if received
                    .split(|byte| *byte == b'\n')
                    .any(|line| line == b"HERDR_PORT_SMOKE_READY")
                {
                    break;
                }
                assert!(
                    server.0.try_wait().unwrap().is_none(),
                    "remote fixture failed"
                );
                assert!(
                    Instant::now() < deadline,
                    "remote fixture readiness timed out"
                );
                stdout.wait(false).unwrap();
            }

            let local = unused_local_port();
            let forward = PortForward::start(&target, local, remote, None).unwrap();
            let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, local)).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(20)))
                .unwrap();
            stream.write_all(b"HERDR_PORT_SMOKE_PING").unwrap();
            let mut reply = [0; b"HERDR_PORT_SMOKE_OK".len()];
            stream.read_exact(&mut reply).unwrap();
            assert_eq!(&reply, b"HERDR_PORT_SMOKE_OK");
            let deadline = Instant::now() + Duration::from_secs(5);
            while forward.connections() != 1 {
                assert!(Instant::now() < deadline, "SSH connection was not counted");
                thread::sleep(Duration::from_millis(10));
            }
            drop(stream);
            let deadline = Instant::now() + Duration::from_secs(10);
            while forward.connections() != 0 {
                assert!(Instant::now() < deadline, "SSH connection was not released");
                thread::sleep(Duration::from_millis(10));
            }
            assert_eq!(forward.error(), None);
        }

        #[test]
        fn remote_ports_reject_invalid_and_unmanaged_inputs() {
            assert_eq!(pair("1:65535").unwrap(), (1, 65535));
            for invalid in [
                "0:80",
                "1:0",
                "65536:80",
                "1:65536",
                "80",
                ":80",
                "80:host:90",
                "+1:2",
                "1:2\n",
            ] {
                assert!(pair(invalid).is_err(), "{invalid:?}");
            }
            let mut ports = Ports::<TestLease>::new("demo", None);
            assert!(ports.command("open 8080").is_err());
            assert!(ports.command("close 8080").is_err());
            assert!(ports.command("open http://example.org").is_err());
            assert!(ports.browsers.is_empty());
            let args = ["herdr", "--remote", "machine", "ports", "--handoff"].map(String::from);
            assert!(crate::remote::extract_remote_args(&args).is_err());
            let args = [
                "herdr",
                "--remote",
                "machine",
                "ports",
                "--remote-keybindings",
                "local",
            ]
            .map(String::from);
            assert!(crate::remote::extract_remote_args(&args).is_err());
        }

        #[test]
        fn remote_ports_isolate_ssh_child_and_preserve_alias() {
            let command = ssh("demo", 4000, None, None);
            let args = command
                .get_args()
                .map(|s| s.to_str().unwrap())
                .collect::<Vec<_>>();
            assert!(args.ends_with(&["-W", "127.0.0.1:4000", "demo"]));
            assert!(!args.contains(&"-i"));
            for option in [
                "-oClearAllForwardings=yes",
                "-oControlPath=none",
                "-oForkAfterAuthentication=no",
                "-oStrictHostKeyChecking=yes",
                "-oUpdateHostKeys=no",
            ] {
                assert!(args.contains(&option));
            }

            let identified = ssh(
                "demo",
                4000,
                Some(Path::new("/keys/id ed25519 密钥")),
                Some(Path::new("/agent/socket")),
            );
            let identified_args = identified
                .get_args()
                .map(|s| s.to_str().unwrap())
                .collect::<Vec<_>>();
            let identity_at = identified_args
                .iter()
                .position(|arg| *arg == "-i")
                .expect("identity option");
            assert_eq!(identified_args[identity_at + 1], "/keys/id ed25519 密钥");
            assert!(identified_args.ends_with(&["-W", "127.0.0.1:4000", "demo"]));
            for command in [&command, &identified] {
                assert!(command
                    .get_envs()
                    .any(|(key, value)| key == "HERDR_PORTS_SSH_IDENTITY" && value.is_none()));
            }
            assert!(command
                .get_envs()
                .any(|(key, value)| key == "SSH_AUTH_SOCK" && value.is_none()));
            assert!(identified.get_envs().any(|(key, value)| {
                key == "SSH_AUTH_SOCK" && value == Some(std::ffi::OsStr::new("/agent/socket"))
            }));
        }

        #[test]
        fn remote_ports_release_owned_listeners_only() {
            let reserve = || TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let original = reserve();
            let busy = original.local_addr().unwrap();
            let local = reserve().local_addr().unwrap();
            let mut ports = Ports::<TestLease>::new("demo", None);
            assert_eq!(
                ports.add(busy.port(), 3000).unwrap_err().kind(),
                io::ErrorKind::AddrInUse
            );
            ports.add(local.port(), 3000).unwrap();
            assert!(ports.add(local.port(), 4000).is_err());
            assert_eq!(ports.forwards[&local.port()].remote, 3000);
            assert_eq!(
                TcpListener::bind(local).unwrap_err().kind(),
                io::ErrorKind::AddrInUse
            );
            assert!(ports.command(&format!("close {}", local.port())).unwrap());
            ports.add(local.port(), 5000).unwrap();
            drop(ports);
            let _reclaimed = TcpListener::bind(local).unwrap();
            assert_eq!(
                TcpListener::bind(busy).unwrap_err().kind(),
                io::ErrorKind::AddrInUse
            );
        }

        #[test]
        #[cfg(unix)]
        fn remote_ports_failed_child_releases_the_forward() {
            let mut forward = Forward::bind(0, 3000, true).unwrap();
            let local = forward.listener.local_addr().unwrap();
            let mut child = OwnedSshChild(Command::new("false").spawn().unwrap());
            assert!(!child.0.wait().unwrap().success());
            forward.children.push(test_child(child));
            let handle = PortForward::spawn(forward, "unused".to_owned(), None, None).unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            while handle.error().is_none() {
                assert!(Instant::now() < deadline, "failed child was not reported");
                thread::sleep(Duration::from_millis(10));
            }
            let _reclaimed = TcpListener::bind(local).unwrap();
        }

        #[test]
        fn remote_ports_do_not_close_a_rule_after_its_lease_is_kept() {
            let local = unused_local_port();
            let mut ports = Ports::<TestLease>::new("demo", None);
            assert!(ports.lease.is_none());
            ports.add(local, 3000).unwrap();
            let id = ports.forwards[&local].id;

            // Simulate the manager transferring this rule out of the lease.
            let (_, retained) = ports.lease.as_mut().unwrap().forwards.remove(&id).unwrap();
            assert!(ports.command(&format!("close {local}")).is_err());
            drop(ports);
            assert_eq!(
                TcpListener::bind((Ipv4Addr::LOCALHOST, local))
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::AddrInUse
            );
            drop(retained);
            let _reclaimed = TcpListener::bind((Ipv4Addr::LOCALHOST, local)).unwrap();
        }
    }
}

#[cfg(all(test, not(any(unix, windows))))]
mod unsupported_tests {
    use super::*;

    #[test]
    fn port_forward_is_explicitly_unsupported() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<PortForward>();
        assert_eq!(
            PortForward::start("demo", 1234, 80, None)
                .unwrap_err()
                .kind(),
            io::ErrorKind::Unsupported
        );
        assert_eq!(
            PortForward::start_managed("demo", 1234, 80, None, None)
                .unwrap_err()
                .kind(),
            io::ErrorKind::Unsupported
        );
    }
}
