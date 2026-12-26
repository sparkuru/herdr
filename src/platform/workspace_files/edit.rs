//! Complete, byte-preserving editor snapshots. Never accept preview data as
//! the baseline, and never route a failed edit through the transfer writer.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{self, Read, Seek};
use std::path::{Component, Path};

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod unix;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use self::unix as native;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use self::windows as native;

#[cfg(test)]
mod tests;

const LIMIT: usize = 64 * 1024;
type Hash = [u8; 32];

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct Version {
    location: Hash,
    identity: Hash,
    change: [i64; 2],
    digest: Hash,
}

#[derive(Debug)]
pub(crate) struct Snapshot {
    pub(crate) bytes: Vec<u8>,
    pub(crate) version: Version,
}

fn conflict() -> io::Error {
    io::Error::new(
        io::ErrorKind::AlreadyExists,
        "Edit conflict: file or directory changed. Reopen and compare before saving",
    )
}

fn denied(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, reason)
}

fn validate(root: &Path, relative: &Path) -> io::Result<()> {
    let name = relative.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    if !root.is_absolute()
        || !relative
            .components()
            .all(|p| matches!(p, Component::Normal(_)))
        || !relative
            .as_os_str()
            .as_encoded_bytes()
            .ends_with(name.as_encoded_bytes())
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(())
}

fn location(root: &Path, relative: &Path) -> Sha256 {
    let mut hash = Sha256::new();
    for path in [root, relative] {
        let raw = path.as_os_str().as_encoded_bytes();
        hash.update((raw.len() as u64).to_le_bytes());
        hash.update(raw);
    }
    hash
}

// Only unambiguous Unicode. The document layer chooses the output encoding
// and line endings. Neither the digest nor the write uses decoded text.
fn text(bytes: &[u8]) -> io::Result<()> {
    if bytes.len() > LIMIT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Edit exceeds 64 KiB",
        ));
    }
    let safe = |c: char| !c.is_control() || matches!(c, '\t' | '\r' | '\n');
    let valid = match bytes {
        [0xff, 0xfe, rest @ ..] | [0xfe, 0xff, rest @ ..] => {
            let (pairs, tail) = rest.as_chunks::<2>();
            let units = pairs.iter().map(|&pair| {
                if bytes[0] == 0xff {
                    u16::from_le_bytes(pair)
                } else {
                    u16::from_be_bytes(pair)
                }
            });
            tail.is_empty() && char::decode_utf16(units).all(|c| c.is_ok_and(safe))
        }
        _ => std::str::from_utf8(bytes).is_ok_and(|s| s.chars().all(safe)),
    };
    if !valid {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Binary or incomplete text. Editing requires UTF-8 or BOM-marked UTF-16",
        ));
    }
    Ok(())
}

#[derive(PartialEq, Eq)]
struct Stamp {
    identity: Hash,
    change: [i64; 2],
    len: u64,
}

fn snapshot(
    mut file: &File,
    location: Hash,
    stamp: fn(&File) -> io::Result<Stamp>,
) -> io::Result<Snapshot> {
    let before = stamp(file)?;
    if before.len > LIMIT as u64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Edit exceeds 64 KiB",
        ));
    }
    file.rewind()?;
    let mut bytes = Vec::with_capacity(before.len as usize);
    file.take(LIMIT as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != before.len || before != stamp(file)? {
        return Err(conflict());
    }
    text(&bytes)?;
    Ok(Snapshot {
        version: Version {
            location,
            identity: before.identity,
            change: before.change,
            digest: Sha256::digest(&bytes).into(),
        },
        bytes,
    })
}

pub(crate) fn open(root: &Path, relative: &Path) -> io::Result<Snapshot> {
    validate(root, relative)?;
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    return native::open(root, relative);
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    Err(io::ErrorKind::Unsupported.into())
}

pub(crate) fn save(
    root: &Path,
    relative: &Path,
    expected: &Version,
    bytes: &[u8],
) -> io::Result<Snapshot> {
    validate(root, relative)?;
    text(bytes)?;
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    return native::save(root, relative, expected, bytes);
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    Err(io::ErrorKind::Unsupported.into())
}
