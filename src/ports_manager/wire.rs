use std::io::{self, Read, Write};
use std::path::PathBuf;

use serde::{de::DeserializeOwned, Deserialize, Serialize};

use super::{Action, Rule, Spec};

const MAGIC: &[u8; 12] = b"HERDR_PORTS\0";
const VERSION: u32 = 1;
const MAX_FRAME: usize = 1024 * 1024;

#[derive(Debug, Deserialize, Serialize)]
pub(super) enum Request {
    List,
    Apply {
        action: Action,
        agent: Option<PathBuf>,
    },
    LeaseAdd {
        spec: Spec,
        agent: Option<PathBuf>,
    },
    LeaseList,
    LeaseStop {
        id: u64,
        revision: u64,
    },
}

#[derive(Deserialize, Serialize)]
pub(super) enum Response {
    Rules(Vec<Rule>),
    Rule(Rule),
    Done,
    Error { code: ErrorCode, message: String },
}

#[derive(Deserialize, Serialize)]
pub(super) enum ErrorCode {
    InvalidInput,
    InvalidData,
    NotFound,
    PermissionDenied,
    AddrInUse,
    WouldBlock,
    Unsupported,
    Other,
}

impl Response {
    pub(super) fn error(error: io::Error) -> Self {
        let code = match error.kind() {
            io::ErrorKind::InvalidInput => ErrorCode::InvalidInput,
            io::ErrorKind::InvalidData => ErrorCode::InvalidData,
            io::ErrorKind::NotFound => ErrorCode::NotFound,
            io::ErrorKind::PermissionDenied => ErrorCode::PermissionDenied,
            io::ErrorKind::AddrInUse => ErrorCode::AddrInUse,
            io::ErrorKind::WouldBlock => ErrorCode::WouldBlock,
            io::ErrorKind::Unsupported => ErrorCode::Unsupported,
            _ => ErrorCode::Other,
        };
        // Error producers in this module use fixed, sanitized descriptions.
        let message = error.to_string().chars().take(512).collect();
        Self::Error { code, message }
    }

    pub(super) fn result(self) -> io::Result<Self> {
        match self {
            Self::Error { code, message } => {
                let kind = match code {
                    ErrorCode::InvalidInput => io::ErrorKind::InvalidInput,
                    ErrorCode::InvalidData => io::ErrorKind::InvalidData,
                    ErrorCode::NotFound => io::ErrorKind::NotFound,
                    ErrorCode::PermissionDenied => io::ErrorKind::PermissionDenied,
                    ErrorCode::AddrInUse => io::ErrorKind::AddrInUse,
                    ErrorCode::WouldBlock => io::ErrorKind::WouldBlock,
                    ErrorCode::Unsupported => io::ErrorKind::Unsupported,
                    ErrorCode::Other => io::ErrorKind::Other,
                };
                Err(io::Error::new(kind, message))
            }
            response => Ok(response),
        }
    }
}

pub(super) fn client_handshake(stream: &mut impl ReadWrite) -> io::Result<u64> {
    stream.write_all(MAGIC)?;
    stream.write_all(&VERSION.to_be_bytes())?;
    let mut hello = [0u8; 24];
    stream.read_exact(&mut hello)?;
    if &hello[..12] != MAGIC || hello[12..16] != VERSION.to_be_bytes() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "incompatible ports manager version",
        ));
    }
    let mut id = [0u8; 8];
    id.copy_from_slice(&hello[16..]);
    Ok(u64::from_be_bytes(id))
}

pub(super) fn server_handshake(stream: &mut impl ReadWrite, instance: u64) -> io::Result<()> {
    let mut hello = [0u8; 16];
    stream.read_exact(&mut hello)?;
    if &hello[..12] != MAGIC {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid ports manager handshake",
        ));
    }
    stream.write_all(MAGIC)?;
    stream.write_all(&VERSION.to_be_bytes())?;
    stream.write_all(&instance.to_be_bytes())?;
    if hello[12..] != VERSION.to_be_bytes() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "incompatible ports manager version",
        ));
    }
    Ok(())
}

pub(super) trait ReadWrite: Read + Write {}
impl<T: Read + Write> ReadWrite for T {}

pub(super) fn write_frame(stream: &mut impl Write, value: &impl Serialize) -> io::Result<()> {
    let bytes = serde_json::to_vec(value)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid ports message"))?;
    if bytes.len() > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "ports message too large",
        ));
    }
    stream.write_all(&(bytes.len() as u32).to_be_bytes())?;
    stream.write_all(&bytes)
}

pub(super) fn read_frame<T: DeserializeOwned>(stream: &mut impl Read) -> io::Result<T> {
    let mut length = [0u8; 4];
    stream.read_exact(&mut length)?;
    let length = u32::from_be_bytes(length) as usize;
    if length == 0 || length > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid ports message size",
        ));
    }
    let mut bytes = vec![0; length];
    stream.read_exact(&mut bytes)?;
    serde_json::from_slice(&bytes)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid ports message"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn handshake_exposes_instance_and_rejects_old_version() {
        use std::os::unix::net::UnixStream;
        let (mut client, mut server) = UnixStream::pair().unwrap();
        let task = std::thread::spawn(move || server_handshake(&mut server, 42).unwrap());
        assert_eq!(client_handshake(&mut client).unwrap(), 42);
        task.join().unwrap();

        let (mut client, mut server) = UnixStream::pair().unwrap();
        let task = std::thread::spawn(move || server_handshake(&mut server, 42));
        client.write_all(MAGIC).unwrap();
        client.write_all(&0u32.to_be_bytes()).unwrap();
        let mut response = [0; 24];
        client.read_exact(&mut response).unwrap();
        assert_eq!(
            task.join().unwrap().unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn rejects_oversized_frames_before_reading_payload() {
        let mut data = std::io::Cursor::new(((MAX_FRAME + 1) as u32).to_be_bytes());
        assert_eq!(
            read_frame::<Request>(&mut data).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
}
