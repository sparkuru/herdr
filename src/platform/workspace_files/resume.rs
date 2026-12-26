//! A sender journals the high-water mark before offering a chunk. Only the
//! receiver's verified prefix is authoritative (one chunk may be in flight).
mod store;
pub(crate) use store::{key, Store};

use super::{
    upload::{directory, identity, with_parent, Identity},
    PendingFile,
};
use crate::protocol::files::{
    resume::{Content, Point, Proof},
    Commitment, CHUNK,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::SystemTime,
};

pub(crate) const SUPPORTED: bool = cfg!(target_os = "linux");

pub(crate) fn changed() -> io::Error {
    io::Error::other("Transfer identity, content or offset changed")
}

pub(crate) fn unknown() -> io::Error {
    io::Error::other("Transfer result unknown · check destination")
}

pub(crate) fn fingerprint(value: &impl Serialize) -> io::Result<Commitment> {
    Ok(Sha256::digest(serde_json::to_vec(value).map_err(io::Error::other)?).into())
}

fn hash(file: &mut File, length: u64) -> io::Result<Sha256> {
    file.rewind()?;
    let mut digest = Sha256::new();
    let mut left = length;
    let mut buffer = [0; 32768];
    while left > 0 {
        let n = left.min(buffer.len() as u64) as usize;
        file.read_exact(&mut buffer[..n])?;
        digest.update(&buffer[..n]);
        left -= n as u64;
    }
    Ok(digest)
}

fn open_source(path: &Path, parent: Identity) -> io::Result<File> {
    let root = path.ancestors().last().ok_or_else(changed)?;
    let relative = path.strip_prefix(root).map_err(|_| changed())?;
    if !path.is_absolute()
        || !relative
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
    {
        return Err(changed());
    }
    let file = super::read(root, relative)?;
    parent.verify(&directory(path.parent().ok_or_else(changed)?)?)?;
    Ok(file)
}

fn content(file: &mut File) -> io::Result<Content> {
    let size = file.metadata()?.len();
    Ok(Content {
        size,
        digest: hash(file, size)?.finalize().into(),
    })
}

#[derive(Serialize, Deserialize)]
struct Record {
    operation: u64,
    path: PathBuf,
    parent: Identity,
    object: Identity,
    modified: Option<SystemTime>,
    proof: Proof,
    writing: Option<Point>,
    publishing: Option<Identity>,
    finished: bool,
}

pub(crate) struct Stream {
    file: File,
    hash: Sha256,
    record: Record,
}

impl Stream {
    pub(crate) fn open(
        store: &Store,
        operation: u64,
        path: PathBuf,
        sender: bool,
        recover: bool,
    ) -> io::Result<Self> {
        let parent = identity(&directory(path.parent().ok_or_else(changed)?)?)?;
        let saved = store.get::<Record>("stream")?;
        let saved = match saved {
            Some(r) if r.operation == operation && recover => Some(r),
            Some(r) if r.operation >= operation => return Err(changed()),
            _ => {
                if recover {
                    return Err(changed());
                }
                store.remove("bytes")?;
                None
            }
        };
        let mut file = if sender {
            open_source(&path, parent)?
        } else {
            store.spool(saved.is_none())?
        };
        let object = identity(&file)?;
        let modified = sender.then(|| file.metadata()?.modified()).transpose()?;
        let source = sender.then(|| content(&mut file)).transpose()?;
        let stamp = fingerprint(&(&path, parent, object, modified))?;
        let mut record = if let Some(r) = saved {
            if r.path != path
                || r.parent != parent
                || r.object != object
                || r.modified != modified
                || r.proof.object != stamp
                || (sender && source != r.proof.content)
            {
                return Err(changed());
            }
            r
        } else {
            Record {
                operation,
                path,
                parent,
                object,
                modified,
                proof: Proof {
                    object: stamp,
                    point: Point {
                        offset: 0,
                        digest: Sha256::digest([]).into(),
                    },
                    content: source,
                },
                writing: None,
                publishing: None,
                finished: false,
            }
        };
        // A process may die between writing a chunk and recording its receipt.
        // Promote only the exact write-ahead digest. Never trust a longer spool.
        if let Some(next) = record.writing.take() {
            if !sender && file.metadata()?.len() == next.offset {
                record.proof.point = next;
            }
        }
        let point = record.proof.point;
        let digest = hash(&mut file, point.offset)?;
        if Commitment::from(digest.clone().finalize()) != point.digest
            || (!sender && file.metadata()?.len() != point.offset)
        {
            return Err(changed());
        }
        let mut stream = Self {
            file,
            record,
            hash: digest,
        };
        if stream.record.publishing.is_some() {
            stream.verify_publication().map_err(|_| unknown())?;
            stream.record.finished = true;
        } else if !sender {
            match stream.record.path.symlink_metadata() {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Ok(_) => return Err(io::ErrorKind::AlreadyExists.into()),
                Err(e) => return Err(e),
            }
        }
        store.put("stream", &stream.record)?;
        Ok(stream)
    }

    pub(crate) fn proof(&self) -> Proof {
        self.record.proof
    }

    pub(crate) fn finished(&self) -> bool {
        self.record.finished
    }

    pub(crate) fn align(&mut self, store: &Store, peer: Proof) -> io::Result<Point> {
        let sender = self.record.modified.is_some();
        let ours = self.proof();
        let (source, sink) = if sender { (ours, peer) } else { (peer, ours) };
        let data = source.content.ok_or_else(changed)?;
        let point = sink.point;
        if sink.content.is_some_and(|v| v != data)
            || source.point.offset > data.size
            || point.offset > source.point.offset
            || (point.offset != data.size && !point.offset.is_multiple_of(CHUNK as u64))
            || (source.point.offset != point.offset
                && source.point.offset != point.offset.saturating_add(CHUNK as u64).min(data.size))
            || (source.point.offset == point.offset && source.point.digest != point.digest)
        {
            return Err(changed());
        }
        if sender && ours.point != point {
            self.hash = hash(&mut self.file, point.offset)?;
            if Commitment::from(self.hash.clone().finalize()) != point.digest {
                return Err(changed());
            }
        }
        self.record.proof.content = Some(data);
        self.record.proof.point = point;
        store.put("stream", &self.record)?;
        Ok(point)
    }

    fn count(&self, offset: u64, sender: bool) -> io::Result<usize> {
        let size = self.proof().content.ok_or_else(changed)?.size;
        if self.finished()
            || sender != self.record.modified.is_some()
            || self.proof().point.offset != offset
            || offset >= size
        {
            return Err(changed());
        }
        Ok((size - offset).min(CHUNK as u64) as usize)
    }

    fn advance(&mut self, store: &Store, bytes: &[u8]) -> io::Result<Point> {
        self.hash.update(bytes);
        let point = Point {
            offset: self.proof().point.offset + bytes.len() as u64,
            digest: self.hash.clone().finalize().into(),
        };
        self.record.proof.point = point;
        store.put("stream", &self.record)?;
        Ok(point)
    }

    pub(crate) fn read(&mut self, store: &Store, offset: u64) -> io::Result<Vec<u8>> {
        let mut bytes = vec![0; self.count(offset, true)?];
        self.file.read_exact(&mut bytes)?;
        self.advance(store, &bytes)?;
        Ok(bytes)
    }

    pub(crate) fn write(&mut self, store: &Store, offset: u64, data: &[u8]) -> io::Result<Point> {
        if self.count(offset, false)? != data.len() {
            return Err(changed());
        }
        self.record.writing = Some(Point {
            offset: offset + data.len() as u64,
            digest: self.hash.clone().chain_update(data).finalize().into(),
        });
        store.put("stream", &self.record)?;
        self.file.write_all(data)?;
        self.record.writing = None;
        self.advance(store, data)
    }

    fn parent(&self) -> io::Result<&Path> {
        let parent = self.record.path.parent().ok_or_else(changed)?;
        self.record.parent.verify(&directory(parent)?)?;
        Ok(parent)
    }

    fn current(&self) -> io::Result<File> {
        open_source(&self.record.path, self.record.parent)
    }

    fn verify_publication(&self) -> io::Result<()> {
        let mut file = self.current()?;
        if Some(identity(&file)?) != self.record.publishing
            || Some(content(&mut file)?) != self.proof().content
        {
            return Err(unknown());
        }
        Ok(())
    }

    pub(crate) fn verify(&mut self, store: &Store) -> io::Result<Content> {
        let data = self.proof().content.ok_or_else(changed)?;
        if self.proof().point
            != (Point {
                offset: data.size,
                digest: data.digest,
            })
        {
            return Err(changed());
        }
        let mut current = if let Some(modified) = self.record.modified {
            let file = self.current()?;
            if file.metadata()?.modified()? != modified {
                return Err(changed());
            }
            file
        } else {
            self.parent()?;
            store.spool(false)?
        };
        self.record.object.verify(&current)?;
        if content(&mut current)? != data {
            return Err(changed());
        }
        Ok(data)
    }

    pub(crate) fn receipt(&mut self, store: &Store) -> io::Result<Content> {
        if !self.finished() {
            return Err(unknown());
        }
        if self.record.modified.is_none() {
            self.verify_publication()?;
        }
        self.verify(store)
    }

    pub(crate) fn finish(
        &mut self,
        store: &Store,
        expected: Content,
        authorized: impl Fn() -> bool,
    ) -> io::Result<()> {
        if self.finished() || self.record.publishing.is_some() || self.verify(store)? != expected {
            return Err(changed());
        }
        if self.record.modified.is_none() {
            let name = Path::new(self.record.path.file_name().ok_or_else(changed)?);
            let mut dest = with_parent(self.record.parent, || {
                PendingFile::create(self.parent()?, name)
            })?;
            self.file.seek(SeekFrom::Start(0))?;
            let mut copied = Sha256::new();
            let mut buf = [0; 32768];
            let mut left = expected.size;
            while left > 0 {
                let n = left.min(buf.len() as u64) as usize;
                self.file.read_exact(&mut buf[..n])?;
                copied.update(&buf[..n]);
                dest.file.write_all(&buf[..n])?;
                left -= n as u64;
            }
            if Commitment::from(copied.finalize()) != expected.digest {
                return Err(changed());
            }
            self.parent()?;
            self.record.publishing = Some(identity(&dest.file)?);
            store.put("stream", &self.record)?;
            if !authorized() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            dest.commit()?;
            self.verify_publication().map_err(|_| unknown())?;
        }
        self.record.finished = true;
        store.put("stream", &self.record).map_err(|_| unknown())
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn workspace_files_transfer_resume_prefix_source_temporary_and_expiry() {
        let root = std::env::temp_dir().join(format!("herdr-prefix-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let source = root.join("source");
        let dest = root.join("dest");
        std::fs::write(&source, vec![7; CHUNK * 2]).unwrap();
        let a = root.join("sender");
        let b = root.join("receiver");
        let sender = Store::test_open(&a, true).unwrap();
        let receiver = Store::test_open(&b, true).unwrap();
        assert!(Store::test_open(&a, false).is_err());
        let mut tx = Stream::open(&sender, 1, source.clone(), true, false).unwrap();
        let mut rx = Stream::open(&receiver, 1, dest.clone(), false, false).unwrap();
        rx.align(&receiver, tx.proof()).unwrap();
        let bytes = tx.read(&sender, 0).unwrap();
        rx.write(&receiver, 0, &bytes).unwrap();
        // Lose the next chunk before receipt. Rewind exactly one unacknowledged chunk.
        tx.read(&sender, CHUNK as u64).unwrap();
        drop(tx);
        let mut tx = Stream::open(&sender, 1, source.clone(), true, true).unwrap();
        let mut wrong = rx.proof();
        wrong.point.digest[0] ^= 1;
        assert!(tx.align(&sender, wrong).is_err());
        let point = tx.align(&sender, rx.proof()).unwrap();
        assert_eq!(point.offset, CHUNK as u64);
        assert!(tx.read(&sender, 0).is_err());
        drop(tx);
        std::fs::write(&source, vec![8; CHUNK * 2]).unwrap();
        assert!(Stream::open(&sender, 1, source, true, true).is_err());
        drop(rx);
        receiver.spool(false).unwrap().write_all(&[0]).unwrap();
        assert!(Stream::open(&receiver, 1, dest.clone(), false, true).is_err());
        receiver.remove("bytes").unwrap();
        receiver.spool(true).unwrap().write_all(&bytes).unwrap();
        assert!(Stream::open(&receiver, 1, dest.clone(), false, true).is_err());
        assert!(!dest.exists());
        sender.clear().unwrap();
        drop(sender);
        drop(receiver);
        let record = std::fs::read_dir(&b)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let old = SystemTime::now() - std::time::Duration::from_secs(7200);
        File::open(&record).unwrap().set_modified(old).unwrap();
        assert!(Store::test_open(&b, false).is_err());
        assert!(!record.join("bytes").exists());
        std::fs::remove_dir_all(root).unwrap();
    }
}
