//! Stop-and-wait transfers. Files stay open across chunks and are never
//! reopened by name after approval. Only blocking workers touch the disk.
use crate::platform::workspace_files::{self, PendingFile};
use crate::protocol::files::{Receipt, Transfer, CHUNK};
use base64::{engine::general_purpose::STANDARD, Engine};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use std::{
    fs::File,
    io::{self, Read, Write},
    path::Path,
};
use tokio::sync::{Mutex, OwnedMutexGuard};

// Reserve work in event order, before spawning. Cancellation detaches the
// anonymous file immediately even when a write is still completing. Finish
// consumes the reservation and cannot subsequently be reported as cancelled.
#[derive(Default)]
pub(super) struct Channel {
    pub(super) staging: super::staging::Staging,
    last: u64,
    current: Option<(u64, u64, Arc<Mutex<Slot>>)>,
}

impl Channel {
    pub(super) fn busy(&self) -> bool {
        self.current
            .as_ref()
            .is_some_and(|(_, _, slot)| !slot.try_lock().is_ok_and(|s| s.active.is_none()))
    }

    pub(super) fn admit(
        &mut self,
        token: u64,
        operation: u64,
        step: &Transfer,
    ) -> Result<Option<OwnedMutexGuard<Slot>>, &'static str> {
        if matches!(
            step,
            Transfer::Download { .. } | Transfer::Upload { .. } | Transfer::Stage { .. }
        ) {
            if operation <= self.last {
                return Err("Stale transfer");
            }
            if self.busy() {
                return Err("Transfer busy");
            }
            self.last = operation;
            self.current = Some((
                token,
                operation,
                Arc::new(Mutex::new(Slot {
                    staging: self.staging.clone(),
                    ..Slot::default()
                })),
            ));
        }
        let Some((root, id, slot)) = &self.current else {
            return Err("Transfer result unknown");
        };
        if (*root, *id) != (token, operation) {
            return Err("Stale transfer");
        }
        if matches!(step, Transfer::Cancel) {
            self.current = None;
            return Ok(None);
        }
        let guard = slot.clone().try_lock_owned().map_err(|_| "Transfer busy")?;
        if matches!(step, Transfer::Finish { .. }) {
            self.current = None;
        }
        Ok(Some(guard))
    }
}

#[derive(Default)]
pub(super) struct Slot {
    active: Option<Stream>,
    verified: Option<(crate::protocol::files::Commitment, Sha256)>,
    staging: super::staging::Staging,
}

struct Stream {
    operation: u64,
    token: u64,
    offset: u64,
    size: u64,
    file: Direction,
}

enum Direction {
    Download(File),
    Upload(PendingFile, Option<super::staging::Entry>),
}

impl Slot {
    pub(super) fn expect_upload(&mut self, digest: crate::protocol::files::Commitment) {
        self.verified = Some((digest, Sha256::new()));
    }

    pub(super) fn step(
        &mut self,
        root: &Path,
        token: u64,
        operation: u64,
        step: Transfer,
    ) -> io::Result<Receipt> {
        let invalid = || io::Error::other("Transfer changed or out of order");
        if let Transfer::Stage { name, size } = step {
            let mut entry = self.staging.reserve(token, operation, &name, size)?;
            let file =
                PendingFile::create(entry.path.parent().ok_or_else(invalid)?, Path::new(&name))?;
            entry.original = Some(file.file.try_clone()?);
            self.active = Some(Stream {
                operation,
                token,
                offset: 0,
                size,
                file: Direction::Upload(file, Some(entry)),
            });
            return Ok(Receipt::Ready { size });
        }
        if let Transfer::Download { ref path } | Transfer::Upload { ref path, .. } = step {
            if !crate::remote_files::valid(path)
                || self
                    .active
                    .as_ref()
                    .is_some_and(|s| s.operation == operation)
            {
                return Err(invalid());
            }
            self.active = None;
            let (file, size) = if let Transfer::Upload { size, .. } = step {
                (
                    Direction::Upload(PendingFile::create(root, Path::new(path))?, None),
                    size,
                )
            } else {
                let file = workspace_files::read(root, Path::new(path))?;
                let size = file.metadata()?.len();
                (Direction::Download(file), size)
            };
            self.active = Some(Stream {
                operation,
                token,
                offset: 0,
                size,
                file,
            });
            return Ok(Receipt::Ready { size });
        }
        let stream = self.active.as_ref().ok_or_else(invalid)?;
        if stream.operation != operation || stream.token != token {
            return Err(invalid());
        }
        let mut stream = self.active.take().ok_or_else(invalid)?;
        let remaining = stream.size - stream.offset;
        let receipt = match (step, &mut stream.file) {
            (Transfer::Read { offset }, Direction::Download(file))
                if offset == stream.offset && remaining > 0 =>
            {
                let mut bytes = vec![0; remaining.min(CHUNK as u64) as usize];
                file.read_exact(&mut bytes)?;
                stream.offset += bytes.len() as u64;
                Receipt::Chunk {
                    offset,
                    bytes: STANDARD.encode(bytes),
                }
            }
            (Transfer::Write { offset, bytes }, Direction::Upload(file, _))
                if offset == stream.offset =>
            {
                let bytes = STANDARD.decode(bytes).map_err(|_| invalid())?;
                if bytes.is_empty() || bytes.len() > CHUNK || bytes.len() as u64 > remaining {
                    return Err(invalid());
                }
                file.file.write_all(&bytes)?;
                if let Some((_, hash)) = &mut self.verified {
                    hash.update(&bytes);
                }
                stream.offset += bytes.len() as u64;
                Receipt::Written {
                    offset: stream.offset,
                }
            }
            (Transfer::Finish { offset }, _) if remaining == 0 && offset == stream.size => {
                match stream.file {
                    Direction::Upload(file, entry) => {
                        if let Some((expected, hash)) = self.verified.take() {
                            let actual: [u8; 32] = hash.finalize().into();
                            if actual != expected {
                                return Err(io::Error::other("Upload content differs from review"));
                            }
                        }
                        file.commit()?;
                        if let Some(entry) = entry {
                            return Ok(Receipt::Staged {
                                path: self.staging.retain(operation, entry)?,
                            });
                        }
                    }
                    Direction::Download(file) if file.metadata()?.len() != offset => {
                        return Err(invalid())
                    }
                    _ => {}
                }
                return Ok(Receipt::Finished);
            }
            _ => return Err(invalid()),
        };
        self.active = Some(stream);
        Ok(receipt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_files_transfer_cancel_detaches_only_the_matching_worker() {
        let mut channel = Channel::default();
        let start = Transfer::Download {
            path: "README.md".into(),
        };
        let worker = channel.admit(1, 12, &start).unwrap().unwrap();
        assert!(channel.admit(1, 11, &Transfer::Cancel).is_err());
        assert!(channel.admit(1, 12, &Transfer::Read { offset: 0 }).is_err());
        assert!(channel.admit(1, 12, &Transfer::Cancel).unwrap().is_none());
        assert!(channel.admit(1, 12, &start).is_err());
        drop(worker);
        drop(channel.admit(1, 13, &start).unwrap());
        assert!(channel.admit(1, 12, &Transfer::Cancel).is_err());
        drop(
            channel
                .admit(1, 13, &Transfer::Finish { offset: 0 })
                .unwrap(),
        );
        assert!(channel.admit(1, 13, &Transfer::Cancel).is_err());
    }

    #[test]
    fn workspace_files_transfer_round_trip_and_competing_destination() {
        if !workspace_files::CAN_RECEIVE {
            return;
        }
        let root = std::env::temp_dir().join(format!("herdr-roundtrip-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let mut slot = Slot::default();
        let mut run = |step| slot.step(&root, 7, 1, step);
        for size in [0, 65537] {
            let path = format!("中文 test {size}");
            let source = (0..size).map(|n| n as u8).collect::<Vec<_>>();
            run(Transfer::Upload {
                path: path.clone(),
                size,
            })
            .unwrap();
            for (i, chunk) in source.chunks(CHUNK).enumerate() {
                run(Transfer::Write {
                    offset: (i * CHUNK) as u64,
                    bytes: STANDARD.encode(chunk),
                })
                .unwrap();
            }
            assert!(!root.join(&path).exists());
            run(Transfer::Finish { offset: size }).unwrap();
            run(Transfer::Download { path: path.clone() }).unwrap();
            let mut out = Vec::new();
            while out.len() < source.len() {
                let Receipt::Chunk { offset, bytes } = run(Transfer::Read {
                    offset: out.len() as u64,
                })
                .unwrap() else {
                    panic!()
                };
                assert_eq!(offset, out.len() as u64);
                out.extend(STANDARD.decode(bytes).unwrap());
            }
            run(Transfer::Finish { offset: size }).unwrap();
            assert_eq!(out, source);
            std::fs::remove_file(root.join(path)).unwrap();
        }
        assert!(run(Transfer::Upload {
            path: "../escape".into(),
            size: 0
        })
        .is_err());
        run(Transfer::Upload {
            path: "race".into(),
            size: 0,
        })
        .unwrap();
        std::fs::write(root.join("race"), b"keep").unwrap();
        assert!(run(Transfer::Finish { offset: 0 }).is_err());
        assert_eq!(std::fs::read(root.join("race")).unwrap(), b"keep");
        std::fs::remove_file(root.join("race")).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
}
