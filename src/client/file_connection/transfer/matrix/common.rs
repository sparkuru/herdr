// Shared by the two ignored tests only. Run one process per role and pair.
// Feed each process the same fresh 32 random bytes as 64 hex characters on
// stdin. HERDR_MATRIX_PORT is the port on *that* side of the SSH tunnel.
use crate::protocol::files::CHUNK;
use sha2::Digest;
use std::fs;
use std::hash::{BuildHasher, RandomState};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const BOOT: &str = "matrix-1";
pub const DOC: &str = "编辑 ' 🦀.txt";
pub const TREE: &str = "目录 1";
pub const EMPTY: &str = "目录 1/深/空";
pub const ZERO: &str = "目录 1/零";
pub const EDGE: &str = "目录 1/边界 #.bin";
pub const LARGE: &str = "目录 1/深/多块.bin";
pub const STAGE: &str = "暂存 🦀.bin";
pub const CANCEL_UPLOAD: u64 = 6;
pub const ORIGINAL: &[u8] = "初稿\r\n".as_bytes();
pub const WAIT: Duration = Duration::from_secs(15);

pub fn edited() -> Vec<u8> {
    format!("\u{feff}保存 🦀\r\n{}", "行\t123\r\n".repeat(2400)).into_bytes()
}

pub fn binary() -> Vec<u8> {
    (0..32 * CHUNK + 17).map(|i| (i ^ (i >> 8)) as u8).collect()
}

pub fn verify(path: &Path, expected: &[u8]) {
    let meta = path.symlink_metadata().unwrap();
    assert!(meta.is_file());
    assert_eq!(meta.len(), expected.len() as u64);
    let hash = sha2::Sha256::digest(fs::read(path).unwrap());
    assert_eq!(hash, sha2::Sha256::digest(expected), "{path:?}");
    println!(
        "{:?} {} bytes sha256={hash:x}",
        path.file_name(),
        meta.len()
    );
}

pub fn verify_tree(root: &Path) {
    assert_eq!(fs::read_dir(root.join(TREE)).unwrap().count(), 3);
    assert_eq!(fs::read_dir(root.join("目录 1/深")).unwrap().count(), 2);
    assert_eq!(fs::read_dir(root.join(EMPTY)).unwrap().count(), 0);
    verify(&root.join(ZERO), &[]);
    verify(&root.join(EDGE), &binary()[..CHUNK]);
    verify(&root.join(LARGE), &binary());
}

pub struct Scratch(pub PathBuf);

impl Scratch {
    pub fn new() -> Self {
        let random = RandomState::new();
        let name = format!(
            "herdr-matrix-{:016x}{:016x}",
            random.hash_one(0),
            random.hash_one(1)
        );
        let temp = std::env::temp_dir();
        #[cfg(unix)]
        let temp = temp.canonicalize().unwrap();
        assert!(temp.is_absolute());
        let path = temp.join(name);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        }
        #[cfg(not(unix))]
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Err(e) = fs::remove_dir_all(&self.0) {
            eprintln!("matrix cleanup failed {:?}: {e}", self.0);
            assert!(std::thread::panicking());
        }
    }
}

pub fn connect(server: bool) -> TcpStream {
    let port: u16 = std::env::var("HERDR_MATRIX_PORT").unwrap().parse().unwrap();
    assert!(port >= 1024);
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut key = [0; 64];
        let result = std::io::stdin().read_exact(&mut key).map(|()| key);
        let _ = tx.send(result);
    });
    let key = rx
        .recv_timeout(WAIT)
        .expect("key input timeout")
        .expect("missing key");
    assert!(key.iter().all(u8::is_ascii_hexdigit));
    let (client_key, server_key) = key.split_at(32);
    assert!(client_key != server_key);
    let mut stream = if server {
        let listener = TcpListener::bind(addr).unwrap();
        listener.set_nonblocking(true).unwrap();
        println!("matrix listening {addr} {}", std::env::consts::OS);
        let deadline = Instant::now() + Duration::from_secs(90);
        loop {
            match listener.accept() {
                Ok((socket, peer)) => {
                    assert!(peer.ip().is_loopback());
                    break socket;
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(Instant::now() < deadline, "accept timeout");
                    std::thread::sleep(Duration::from_millis(25));
                }
                Err(e) => panic!("{e}"),
            }
        }
    } else {
        TcpStream::connect_timeout(&addr, WAIT).unwrap()
    };
    stream.set_nonblocking(false).unwrap();
    stream.set_nodelay(true).unwrap();
    stream.set_read_timeout(Some(WAIT)).unwrap();
    stream.set_write_timeout(Some(WAIT)).unwrap();
    let guard = stream.try_clone().unwrap();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(180));
        let _ = guard.shutdown(Shutdown::Both);
    });

    // One connection, independent single-use secrets in each direction.
    // Never print the key or include it in an assertion's diagnostic.
    let mut proof = [0; 32];
    if server {
        stream.read_exact(&mut proof).unwrap();
        assert!(
            proof.as_slice() == client_key,
            "client authentication failed"
        );
        stream.write_all(server_key).unwrap();
    } else {
        stream.write_all(client_key).unwrap();
        stream.read_exact(&mut proof).unwrap();
        assert!(
            proof.as_slice() == server_key,
            "server authentication failed"
        );
    }
    println!(
        "matrix authenticated {} {}",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    stream
}
