//! Opt-in Windows acceptance against a disposable SSH echo service. The
//! listener must echo input, then send PORTS-END after the caller's FIN.
use super::*;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::process::Command;
use std::time::{Duration, Instant};

fn free() -> u16 {
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn exchange(port: u16) {
    let mut socket = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
    let timeout = Some(Duration::from_secs(20));
    socket.set_read_timeout(timeout).unwrap();
    socket.set_write_timeout(timeout).unwrap();
    let payload: Vec<u8> = (0..=255).cycle().take(128 * 1024).collect();
    let mut sender = socket.try_clone().unwrap();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            sender.write_all(&payload).unwrap();
            sender.shutdown(Shutdown::Write).unwrap();
        });
        let mut reply = vec![0; payload.len()];
        socket.read_exact(&mut reply).unwrap();
        assert!(reply == payload);
        let mut tail = [0; 9];
        socket.read_exact(&mut tail).unwrap();
        assert_eq!(&tail, b"PORTS-END");
    });
}

fn until(mut predicate: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while !predicate() {
        assert!(Instant::now() < deadline, "manager did not converge");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
#[ignore = "requires HERDR_PORT_TEST_BINARY and a dedicated remote TCP echo service"]
fn real_manager() {
    // Give the worker a fresh explicit runtime without changing any other
    // tests' process environment or allowing a fallback to the user's home.
    let nonce = server::random_id().unwrap();
    let home = std::env::temp_dir().join(format!("herdr-ports-smoke-{nonce:016x}"));
    assert!(!home.exists());
    let result = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "--nocapture",
            "ports_manager::windows_tests::isolated_client",
        ])
        .env("HERDR_HOME", &home)
        .env("HERDR_PORT_TEST_NONCE", format!("{nonce:016x}"))
        .env_remove("SSH_AUTH_SOCK")
        .status()
        .unwrap();
    assert!(result.success());
    assert!(home.join("run/ports-manager-data/rules.json").is_file());
    std::fs::remove_dir_all(home).unwrap();
}

#[test]
#[ignore = "isolated child of real_manager"]
fn isolated_client() {
    let Ok(nonce) = std::env::var("HERDR_PORT_TEST_NONCE") else {
        return;
    };
    assert_eq!(nonce.len(), 16);
    assert!(nonce.bytes().all(|b| b.is_ascii_hexdigit()));
    let home = std::env::temp_dir().join(format!("herdr-ports-smoke-{nonce}"));
    assert_eq!(crate::config::run_dir(), home.join("run"));
    std::fs::create_dir(&home).unwrap();
    let binary = PathBuf::from(std::env::var_os("HERDR_PORT_TEST_BINARY").unwrap());
    assert!(binary.is_absolute() && binary.is_file());
    let mut spec = Spec {
        target: std::env::var("HERDR_PORT_SMOKE_TARGET").unwrap(),
        identity: std::env::var_os("HERDR_PORT_SMOKE_IDENTITY").map(PathBuf::from),
        local: free(),
        remote: std::env::var("HERDR_PORT_SMOKE_REMOTE_PORT")
            .unwrap()
            .parse()
            .unwrap(),
    };
    assert!(list().unwrap().is_empty());
    assert!(!crate::config::run_dir().exists());
    crate::platform::ports_manager::launch(&binary).unwrap();
    until(|| transport::connect().is_ok());
    let mut lease = Lease::connect().unwrap();
    let temporary = lease.add(spec.clone()).unwrap();
    assert_eq!(list().unwrap(), vec![temporary.clone()]);
    assert_eq!(
        lease.add(spec.clone()).unwrap_err().kind(),
        io::ErrorKind::AddrInUse
    );
    exchange(spec.local);
    drop(lease);
    until(|| list().unwrap().is_empty());
    let mut lease = Lease::connect().unwrap();
    let temporary = lease.add(spec.clone()).unwrap();
    let kept = apply(Action::Keep(temporary.id, temporary.revision))
        .unwrap()
        .remove(0);
    assert!(lease.list().unwrap().is_empty());
    drop(lease);
    assert!(!kept.temporary && kept.listening);
    exchange(kept.local);
    spec.local = free();
    let edited = apply(Action::Edit(kept.id, kept.revision, spec.clone()))
        .unwrap()
        .remove(0);
    exchange(edited.local);
    let stopped = apply(Action::Stop(edited.id, edited.revision))
        .unwrap()
        .remove(0);
    assert!(!stopped.listening);
    let started = apply(Action::Start(
        stopped.id,
        stopped.revision,
        spec.identity.clone(),
    ))
    .unwrap()
    .remove(0);
    exchange(started.local);
    assert!(apply(Action::Remove(started.id, started.revision))
        .unwrap()
        .is_empty());
    let added = apply(Action::Add(spec)).unwrap().remove(0);
    assert!(added.listening);
    assert!(apply(Action::Remove(added.id, added.revision))
        .unwrap()
        .is_empty());
    // A successful pipe connection would reset the idle timer.
    std::thread::sleep(Duration::from_secs(5));
    assert!(matches!(transport::connect(), Err(err) if err.kind() == io::ErrorKind::NotFound));
    assert!(list().unwrap().is_empty());
}
