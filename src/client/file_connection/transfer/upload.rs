//! Only an explicit scan reads client paths. Keep the local snapshot out of JSON.
use super::{destination, local_path, READY};
use crate::client::remote_browser::TransferAction;
use crate::platform::workspace_files as fs;
use crate::protocol::files::{BatchItem, Commitment, CHUNK, UPLOAD_ITEMS, UPLOAD_LIMIT};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    io::{self, Read},
    path::Path,
    sync::{mpsc, Arc, Weak},
    time::SystemTime,
};

static SCANNER: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(in crate::client) struct Source {
    pub(in crate::client) action: TransferAction,
    pub(in crate::client) path: String,
    pub(in crate::client) size: u64,
    pub(in crate::client) directory: bool,
    stamp: Stamp,
    digest: Commitment,
    #[serde(with = "chunk_digests")]
    chunks: Arc<[Commitment]>,
}

#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Stamp {
    modified: SystemTime,
    identity: fs::upload::Identity,
}

impl Stamp {
    fn read(file: &std::fs::File) -> io::Result<Self> {
        let meta = file.metadata()?;
        Ok(Self {
            modified: meta.modified()?,
            identity: fs::upload::identity(file)?,
        })
    }
}

pub(super) fn changed() -> io::Error {
    io::Error::other("Upload source changed since review")
}

impl Source {
    pub(in crate::client) fn item(&self) -> BatchItem {
        if self.directory {
            BatchItem::UploadDirectory(self.path.clone())
        } else {
            BatchItem::UploadFile(self.path.clone(), self.size, self.digest)
        }
    }

    pub(in crate::client::file_connection) fn check(&self, local: &str) -> io::Result<()> {
        let (root, relative) = local_path(local)?;
        let current = if self.directory {
            fs::upload::directory(Path::new(local))?
        } else {
            fs::read(root, relative)?
        };
        let meta = current.metadata()?;
        if meta.is_dir() != self.directory
            || (!self.directory && meta.len() != self.size)
            || Stamp::read(&current)? != self.stamp
        {
            return Err(changed());
        }
        Ok(())
    }

    pub(in crate::client::file_connection) fn check_chunk(
        &self,
        offset: u64,
        bytes: &[u8],
    ) -> io::Result<()> {
        let digest: Commitment = Sha256::digest(bytes).into();
        if self.chunks.get(offset as usize / CHUNK) != Some(&digest) {
            return Err(changed());
        }
        Ok(())
    }
}

pub(in crate::client) struct Scan {
    _alive: Arc<()>,
    results: mpsc::Receiver<io::Result<Vec<Source>>>,
}

impl Scan {
    pub(in crate::client) fn start(directory: String, roots: Vec<String>) -> io::Result<Self> {
        let permit = SCANNER
            .try_acquire()
            .map_err(|_| io::Error::other("Scan busy"))?;
        let (send, results) = mpsc::sync_channel(1);
        let alive = Arc::new(());
        let ticket = Arc::downgrade(&alive);
        std::thread::Builder::new()
            .name("files-upload-review".into())
            .spawn(move || {
                let result = enumerate(&directory, roots, ticket);
                drop(permit);
                let _ = send.send(result);
                READY.notify_one();
            })?;
        Ok(Self {
            _alive: alive,
            results,
        })
    }

    pub(in crate::client) fn poll(&self) -> Option<io::Result<Vec<Source>>> {
        match self.results.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(_) => Some(Err(io::Error::other("Upload scan stopped"))),
        }
    }
}

fn enumerate(directory: &str, roots: Vec<String>, ticket: Weak<()>) -> io::Result<Vec<Source>> {
    let check = || {
        ticket
            .upgrade()
            .map(|_| ())
            .ok_or_else(|| io::Error::other("Scan cancelled"))
    };
    let limit = || io::Error::other("Upload limit: 4096 items, 64 levels, 256 MiB");
    if roots.is_empty() || roots.len() > 16 {
        return Err(limit());
    }
    let mut pending: Vec<_> = roots
        .into_iter()
        .rev()
        .map(|path| (path, directory.to_owned(), 0usize))
        .collect();
    let mut targets = HashSet::new();
    let mut entries = Vec::new();
    let mut budget = UPLOAD_LIMIT;
    let mut buffer = [0; CHUNK];
    while let Some((local, parent, depth)) = pending.pop() {
        check()?;
        if depth >= 64 || local.len() > 4096 {
            return Err(limit());
        }
        let (root, relative) = local_path(&local)?;
        let path = destination(&parent, &local).ok_or(io::ErrorKind::InvalidInput)?;
        if !crate::remote_files::valid(&path) || !targets.insert(path.clone()) {
            return Err(io::Error::other(format!(
                "Invalid or duplicate destination: {path}"
            )));
        }
        let absolute = Path::new(&local);
        // Obtain metadata and bytes (or listing) from the same native object.
        let (mut handle, listing) = match fs::upload::list(absolute) {
            Ok((dir, entries)) => (dir, Some(entries)),
            Err(_) => (fs::read(root, relative)?, None),
        };
        let stamp = Stamp::read(&handle)?;
        let directory = listing.is_some();
        let mut hash = Sha256::new();
        let mut chunks = Vec::new();
        let size = if let Some(listing) = listing {
            let start = pending.len();
            for child in listing {
                check()?;
                if entries.len() + pending.len() + 1 >= UPLOAD_ITEMS {
                    return Err(limit());
                }
                let child = absolute
                    .join(child?.file_name())
                    .into_os_string()
                    .into_string()
                    .map_err(|_| io::ErrorKind::InvalidData)?;
                pending.push((child, path.clone(), depth + 1));
            }
            pending[start..].sort_by(|a, b| b.0.cmp(&a.0));
            0
        } else {
            let size = handle.metadata()?.len();
            budget = budget.checked_sub(size).ok_or_else(limit)?;
            let mut left = size;
            while left > 0 {
                check()?;
                let count = left.min(CHUNK as u64) as usize;
                handle.read_exact(&mut buffer[..count])?;
                hash.update(&buffer[..count]);
                chunks.push(Sha256::digest(&buffer[..count]).into());
                left -= count as u64;
            }
            size
        };
        if Stamp::read(&handle)? != stamp {
            return Err(changed());
        }
        let entry = Source {
            path,
            directory,
            size,
            stamp,
            digest: hash.finalize().into(),
            chunks: chunks.into(),
            action: TransferAction::Upload {
                directory: parent,
                local: local.clone(),
            },
        };
        entry.check(&local)?;
        entries.push(entry);
    }
    Ok(entries)
}

mod chunk_digests {
    use super::*;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub(super) fn serialize<S: Serializer>(value: &[Commitment], s: S) -> Result<S::Ok, S::Error> {
        value.serialize(s)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Arc<[Commitment]>, D::Error> {
        Vec::<Commitment>::deserialize(d).map(Into::into)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_workspace_transfer_upload_tree_freezes_order_content_and_scope() {
        if !fs::CAN_RECEIVE {
            return;
        }
        let base = std::env::temp_dir().join(format!("herdr-tree-{}", std::process::id()));
        let folder = base.join("目录 a");
        let empty = folder.join("empty");
        let file = folder.join("two ' bytes");
        std::fs::create_dir(&base).unwrap();
        std::fs::create_dir(&folder).unwrap();
        std::fs::create_dir(&empty).unwrap();
        std::fs::write(&file, b"ab").unwrap();
        let ticket = Arc::new(());
        let root = folder.to_str().unwrap().to_owned();
        let scan = || enumerate("target", vec![root.clone()], Arc::downgrade(&ticket));
        let entries = scan().unwrap();
        assert_eq!(entries.len(), 3);
        assert!(entries[0].directory && entries[1].directory);
        assert_eq!(entries[1].path, "target/目录 a/empty");
        assert_eq!(entries[2].path, "target/目录 a/two ' bytes");
        assert_eq!(entries[2].size, 2);
        entries[2].check_chunk(0, b"ab").unwrap();
        std::fs::write(&file, b"ba").unwrap();
        assert!(entries[2].check_chunk(0, b"ba").is_err());
        assert_ne!(
            entries[2].item().commit(3, [0; 32]),
            scan().unwrap()[2].item().commit(3, [0; 32])
        );
        assert!(enumerate(
            "",
            vec![root.clone(), root.clone()],
            Arc::downgrade(&ticket)
        )
        .is_err());
        assert!(enumerate("", vec![root.clone()], Weak::new()).is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&folder, folder.join("loop")).unwrap();
            assert!(scan().is_err());
        }
        std::fs::remove_dir_all(base).unwrap();
    }
}
