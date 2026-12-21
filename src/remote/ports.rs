//! Foreground loopback forwarding. The listener belongs to this invocation;
//! no SSH multiplex master or remote Herdr server owns its lifetime.
use std::io;
use std::path::Path;

const USAGE: &str = "usage: herdr --remote TARGET ports [LOCAL:REMOTE ...]";
#[cfg(unix)]
const COMMANDS: &str = "Commands: add LOCAL:REMOTE | list | open LOCAL | close LOCAL | quit";

pub(crate) fn run_remote_ports(
    target: &str,
    args: &[String],
    identity: Option<&Path>,
) -> io::Result<i32> {
    if matches!(args, [arg] if matches!(arg.as_str(), "--help" | "-h" | "help")) {
        println!("{USAGE}");
        #[cfg(unix)]
        println!("{COMMANDS}");
        return Ok(0);
    }
    #[cfg(unix)]
    {
        manager::run(target, args, identity)
    }
    #[cfg(not(unix))]
    {
        let _ = (target, identity);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Ports requires a Unix client",
        ))
    }
}

#[cfg(unix)]
mod manager {
    use super::{io, COMMANDS, USAGE};
    use crate::remote::process::OwnedSshChild;
    use std::collections::BTreeMap;
    use std::io::BufRead;
    use std::net::{Ipv4Addr, TcpListener};
    use std::path::Path;
    use std::process::{Child, Command};
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    };
    use std::time::Duration;

    const MAX_FORWARDS: usize = 16;
    const MAX_CONNECTIONS: usize = 8;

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

    fn ssh(target: &str, remote: u16, identity: Option<&Path>) -> Command {
        let mut command = Command::new("ssh");
        if let Some(identity) = identity {
            command.arg("-i").arg(identity);
        }
        command.args([
            "-T",
            "-oBatchMode=yes",
            "-oStrictHostKeyChecking=yes",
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
            "-W",
        ]);
        command.arg(format!("127.0.0.1:{remote}")).arg(target);
        command
    }

    struct Forward {
        listener: TcpListener,
        remote: u16,
        children: Vec<OwnedSshChild>,
    }

    impl Forward {
        fn tick(&mut self, target: &str, identity: Option<&Path>) -> io::Result<()> {
            let mut i = 0;
            while i < self.children.len() {
                if let Some(status) = self.children[i].0.try_wait()? {
                    self.children.swap_remove(i);
                    if !status.success() {
                        return Err(io::Error::other(format!(
                            "SSH forwarding failed ({status})"
                        )));
                    }
                } else {
                    i += 1;
                }
            }
            while self.children.len() < MAX_CONNECTIONS {
                let stream = match self.listener.accept() {
                    Ok((stream, _)) => stream,
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e),
                };
                let mut command = ssh(target, self.remote, identity);
                crate::platform::ssh_forward_stdio(&mut command, stream)?;
                self.children.push(OwnedSshChild(command.spawn()?));
            }
            Ok(())
        }
    }

    #[derive(Default)]
    struct Ports {
        forwards: BTreeMap<u16, Forward>,
        browsers: Vec<Child>,
    }

    impl Ports {
        fn add(&mut self, local: u16, remote: u16) -> io::Result<()> {
            if self.forwards.contains_key(&local) {
                return Err(io::Error::new(
                    io::ErrorKind::AddrInUse,
                    format!("port {local} already managed"),
                ));
            }
            if self.forwards.len() >= MAX_FORWARDS {
                return Err(io::Error::other("too many forwards"));
            }
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, local)).map_err(|e| {
                io::Error::new(e.kind(), format!("cannot listen on 127.0.0.1:{local}: {e}"))
            })?;
            listener.set_nonblocking(true)?;
            self.forwards.insert(
                local,
                Forward {
                    listener,
                    remote,
                    children: vec![],
                },
            );
            Ok(())
        }

        fn list(&self) {
            if self.forwards.is_empty() {
                println!("No managed forwards");
            }
            for (local, forward) in &self.forwards {
                println!(
                    "Listening 127.0.0.1:{local} -> remote 127.0.0.1:{} ({} SSH connections)",
                    forward.remote,
                    forward.children.len()
                );
            }
        }

        fn command(&mut self, line: &str) -> io::Result<bool> {
            let words = line.split_whitespace().collect::<Vec<_>>();
            match words.as_slice() {
                ["quit"] | ["exit"] => return Ok(false),
                ["help"] => println!("{COMMANDS}"),
                [] => {}
                ["list"] => self.list(),
                ["add", value] => {
                    let (local, remote) = pair(value)?;
                    self.add(local, remote)?;
                    self.list();
                }
                [action @ ("open" | "close"), value] => {
                    let local = port(value)?;
                    if !self.forwards.contains_key(&local) {
                        return Err(io::Error::other(format!(
                            "port {local} is not managed here"
                        )));
                    }
                    if *action == "close" {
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

        fn tick(&mut self, target: &str, identity: Option<&Path>) {
            self.browsers.retain_mut(|child| match child.try_wait() {
                Ok(None) => true,
                Ok(Some(status)) if status.success() => false,
                _ => {
                    eprintln!("Could not open the local browser");
                    false
                }
            });
            self.forwards.retain(|local, forward| {
                if let Err(err) = forward.tick(target, identity) {
                    eprintln!("Closed 127.0.0.1:{local}: {err}");
                    false
                } else {
                    true
                }
            });
        }
    }

    pub(super) fn run(target: &str, args: &[String], identity: Option<&Path>) -> io::Result<i32> {
        let mut ports = Ports::default();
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
        let session = crate::session::active_name()
            .unwrap_or_else(|| crate::session::DEFAULT_SESSION_NAME.to_owned());
        if !crate::remote::remote_status(target, &session, identity)?.compatible {
            return Err(io::Error::other("incompatible remote Herdr binary"));
        }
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
            ports.tick(target, identity);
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
            let mut ports = Ports::default();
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
            let command = ssh("demo", 4000, None);
            let args = command
                .get_args()
                .map(|s| s.to_str().unwrap())
                .collect::<Vec<_>>();
            assert!(args.ends_with(&["-W", "127.0.0.1:4000", "demo"]));
            for option in [
                "-oClearAllForwardings=yes",
                "-oControlPath=none",
                "-oForkAfterAuthentication=no",
                "-oStrictHostKeyChecking=yes",
            ] {
                assert!(args.contains(&option));
            }

            let identified = ssh("demo", 4000, Some(Path::new("/keys/id ed25519 密钥")));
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
        }

        #[test]
        fn remote_ports_release_owned_listeners_only() {
            let reserve = || TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let original = reserve();
            let busy = original.local_addr().unwrap();
            let local = reserve().local_addr().unwrap();
            let mut ports = Ports::default();
            assert_eq!(
                ports.add(busy.port(), 3000).unwrap_err().kind(),
                io::ErrorKind::AddrInUse
            );
            ports.add(local.port(), 3000).unwrap();
            assert!(ports.add(local.port(), 4000).is_err());
            assert_eq!(ports.forwards[&local.port()].remote, 3000);
            assert_eq!(
                ports.forwards[&local.port()].listener.local_addr().unwrap(),
                local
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
        fn remote_ports_failed_child_releases_the_forward() {
            let local = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
                .unwrap()
                .local_addr()
                .unwrap();
            let mut ports = Ports::default();
            ports.add(local.port(), 3000).unwrap();
            let mut child = OwnedSshChild(Command::new("false").spawn().unwrap());
            assert!(!child.0.wait().unwrap().success());
            ports
                .forwards
                .get_mut(&local.port())
                .unwrap()
                .children
                .push(child);
            ports.tick("unused", None);
            assert!(ports.forwards.is_empty());
            let _reclaimed = TcpListener::bind(local).unwrap();
        }
    }
}
