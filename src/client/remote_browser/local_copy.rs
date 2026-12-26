//! Native Files only. Copy captures a private list, Paste/drop prepares a
//! read-only review, and only consuming that review can start publication.
use super::{ClientShellState, Mode, RemoteBrowser};
use crate::platform::workspace_files::{self as fs, upload};
use std::{
    collections::HashSet,
    fs::File,
    io::{self, Read, Write},
    path::{Component, Path, PathBuf, Prefix},
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc, Arc,
    },
    time::SystemTime,
};

mod panel;
pub(super) use panel::Panel;

#[cfg(test)]
mod tests;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Scope {
    generation: u64,
    boot: String,
    workspace: String,
    pane: String,
    token: u64,
    pinned: bool,
    root: PathBuf,
}

impl Scope {
    pub(super) fn capture(
        browser: &RemoteBrowser,
        shell: &ClientShellState,
        token: Option<u64>,
    ) -> Option<Self> {
        // Direct SSH can occupy the Local registry slot too.
        if !browser.local || !browser.visible() || browser.mode != Mode::Files || !fs::CAN_RECEIVE {
            return None;
        }
        let snapshot = shell.remote_dock_snapshot()?;
        let root = PathBuf::from(&browser.root);
        local_path(&root).ok()?;
        Some(Self {
            generation: shell.files_generation()?,
            boot: snapshot.boot_id.clone(),
            workspace: snapshot.focused_workspace_id.clone()?,
            pane: snapshot.focused_pane_id.clone()?,
            token: token?,
            pinned: browser.pinned,
            root,
        })
    }

    fn resolve(&self, relative: &str) -> io::Result<PathBuf> {
        if relative.is_empty() {
            return Ok(self.root.clone());
        }
        if !crate::remote_files::valid(relative) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(self.root.join(relative))
    }
}

fn local_path(path: &Path) -> io::Result<()> {
    // Check the original spelling before any join or native path conversion.
    // Verbatim Windows paths can treat '/' as part of a normal component.
    let text = path.to_str().ok_or(io::ErrorKind::InvalidInput)?;
    if text.split(std::path::is_separator).any(|part| part == "..") {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    if !path.is_absolute()
        || text.chars().any(char::is_control)
        || path.components().any(|part| match part {
            Component::Prefix(prefix) => {
                !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
            }
            Component::RootDir | Component::Normal(_) => false,
            _ => true,
        })
    {
        return Err(io::Error::other("Choose an absolute local path"));
    }
    Ok(())
}

#[derive(Default)]
struct Progress {
    cancelled: AtomicBool,
    bytes: AtomicU64,
    completed: AtomicUsize,
}

impl Progress {
    fn check(&self) -> io::Result<()> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(io::Error::other("Copy cancelled"));
        }
        Ok(())
    }
}

// One owner polls one result. Dropping the UI never waits on filesystem I/O.
// For explicit cancellation keep polling until the final report arrives.
pub(super) struct Job<T> {
    progress: Arc<Progress>,
    result: mpsc::Receiver<io::Result<T>>,
}

impl<T: Send + 'static> Job<T> {
    fn start(work: impl FnOnce(&Progress) -> io::Result<T> + Send + 'static) -> io::Result<Self> {
        let progress = Arc::new(Progress::default());
        let worker = progress.clone();
        let (send, result) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("files-local-copy".into())
            .spawn(move || {
                let _ = send.send(work(&worker));
                crate::client::file_connection::wake_files();
            })?;
        Ok(Self { progress, result })
    }

    pub(super) fn cancel(&self) {
        self.progress.cancelled.store(true, Ordering::Release);
    }

    pub(super) fn progress(&self) -> (usize, u64) {
        (
            self.progress.completed.load(Ordering::Acquire),
            self.progress.bytes.load(Ordering::Relaxed),
        )
    }

    pub(super) fn poll(&self) -> Option<io::Result<T>> {
        match self.result.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(_) => Some(Err(io::Error::other("Copy worker stopped"))),
        }
    }
}

impl<T> Drop for Job<T> {
    fn drop(&mut self) {
        self.progress.cancelled.store(true, Ordering::Release);
    }
}

struct Source {
    path: PathBuf,
    name: String,
    id: upload::Identity,
    size: u64,
    modified: SystemTime,
    // Pin the reviewed object against file ID reuse. Never read its contents
    // before confirmation, and reopen by name for the authorized read.
    _pin: File,
}

fn open(path: &Path) -> io::Result<File> {
    local_path(path)?;
    let root = path.ancestors().last().ok_or(io::ErrorKind::InvalidInput)?;
    let tail = path
        .strip_prefix(root)
        .map_err(|_| io::ErrorKind::InvalidInput)?;
    fs::read(root, tail)
}

impl Source {
    fn inspect(path: PathBuf) -> io::Result<Self> {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| crate::remote_files::valid(n))
            .ok_or(io::ErrorKind::InvalidInput)?
            .to_owned();
        if !path
            .as_os_str()
            .as_encoded_bytes()
            .ends_with(name.as_bytes())
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let file = open(&path)?;
        let meta = file.metadata()?;
        Ok(Self {
            path,
            name,
            id: upload::identity(&file)?,
            size: meta.len(),
            modified: meta.modified()?,
            _pin: file,
        })
    }

    fn verify(&self) -> io::Result<File> {
        let file = open(&self.path)?;
        let meta = file.metadata()?;
        if self.id != upload::identity(&file)?
            || self.size != meta.len()
            || self.modified != meta.modified()?
        {
            return Err(io::Error::other("Copy source changed"));
        }
        Ok(file)
    }
}

pub(super) struct Sources {
    scope: Scope,
    root: File,
    items: Vec<Source>,
    total: u64,
}

impl Sources {
    pub(super) fn copy(scope: Scope, paths: Vec<String>) -> io::Result<Job<Arc<Self>>> {
        Job::start(move |progress| {
            let paths = paths
                .iter()
                .map(|path| scope.resolve(path))
                .collect::<io::Result<_>>()?;
            Self::inspect(scope, paths, progress)
        })
    }

    fn inspect(scope: Scope, paths: Vec<PathBuf>, progress: &Progress) -> io::Result<Arc<Self>> {
        if !(1..=128).contains(&paths.len()) {
            return Err(io::Error::other("Choose 1 to 128 regular files"));
        }
        let root = upload::directory(&scope.root)?;
        let mut items = Vec::new();
        let mut names = HashSet::new();
        let mut total = 0u64;
        for path in paths {
            progress.check()?;
            let item = Source::inspect(path)?;
            if !names.insert(item.name.clone()) {
                return Err(io::Error::other(format!("Duplicate name: {}", item.name)));
            }
            total = total
                .checked_add(item.size)
                .ok_or(io::ErrorKind::InvalidData)?;
            items.push(item);
        }
        Ok(Arc::new(Self {
            scope,
            root,
            items,
            total,
        }))
    }

    pub(super) fn matches(&self, scope: &Scope) -> bool {
        self.scope == *scope
    }

    fn verify_root(&self) -> io::Result<()> {
        let current = upload::directory(&self.scope.root)?;
        if upload::identity(&current)? != upload::identity(&self.root)? {
            return Err(io::Error::other("Workspace folder changed"));
        }
        Ok(())
    }

    pub(super) fn paste(
        self: &Arc<Self>,
        scope: &Scope,
        directory: String,
    ) -> io::Result<Job<Review>> {
        if !self.matches(scope) {
            return Err(io::Error::other("Copy context changed"));
        }
        let sources = self.clone();
        Job::start(move |progress| {
            for item in &sources.items {
                progress.check()?;
                item.verify()?;
            }
            Review::prepare(sources, directory)
        })
    }
}

pub(super) struct Review {
    sources: Arc<Sources>,
    directory: String,
    destination: PathBuf,
    parent: upload::Identity,
    _pin: File,
}

pub(super) struct Report {
    pub(super) scope: Scope,
    pub(super) directory: String,
    pub(super) completed: Vec<String>,
    pub(super) stopped: Option<(String, io::Error)>,
}

impl Review {
    pub(super) fn dropped(
        scope: Scope,
        paths: Vec<PathBuf>,
        directory: String,
    ) -> io::Result<Job<Self>> {
        Job::start(move |progress| {
            Self::prepare(Sources::inspect(scope, paths, progress)?, directory)
        })
    }

    fn prepare(sources: Arc<Sources>, directory: String) -> io::Result<Self> {
        let destination = sources.scope.resolve(&directory)?;
        let pin = upload::directory(&destination)?;
        sources.verify_root()?;
        Ok(Self {
            sources,
            directory,
            destination,
            parent: upload::identity(&pin)?,
            _pin: pin,
        })
    }

    pub(super) fn destination(&self) -> &Path {
        &self.destination
    }

    pub(super) fn items(&self) -> impl ExactSizeIterator<Item = (&Path, u64)> {
        self.sources
            .items
            .iter()
            .map(|s| (s.path.as_path(), s.size))
    }

    pub(super) fn total(&self) -> u64 {
        self.sources.total
    }

    pub(super) fn confirm(self, current: &Scope, directory: &str) -> io::Result<Job<Report>> {
        if !self.sources.matches(current) || directory != self.directory {
            return Err(io::Error::other("Copy destination changed"));
        }
        Job::start(move |progress| {
            Ok(self.run(progress, |count| {
                progress.completed.store(count, Ordering::Release);
            }))
        })
    }

    fn run(self, progress: &Progress, mut published: impl FnMut(usize)) -> Report {
        let mut report = Report {
            scope: self.sources.scope.clone(),
            directory: self.directory.clone(),
            completed: Vec::new(),
            stopped: None,
        };
        for item in &self.sources.items {
            if let Err(error) = self.publish(item, progress) {
                report.stopped = Some((item.name.clone(), error));
                break;
            }
            report.completed.push(item.name.clone());
            published(report.completed.len());
        }
        report
    }

    fn publish(&self, item: &Source, progress: &Progress) -> io::Result<()> {
        progress.check()?;
        self.sources.verify_root()?;
        let mut input = item.verify()?;
        let mut pending = upload::with_parent(self.parent, || {
            fs::PendingFile::create(&self.destination, Path::new(&item.name))
        })?;
        let mut buffer = [0; 64 * 1024];
        let mut left = item.size;
        while left > 0 {
            progress.check()?;
            let count = left.min(buffer.len() as u64) as usize;
            input.read_exact(&mut buffer[..count])?;
            pending.file.write_all(&buffer[..count])?;
            progress.bytes.fetch_add(count as u64, Ordering::Relaxed);
            left -= count as u64;
        }
        item.verify()?;
        self.sources.verify_root()?;
        if upload::identity(&upload::directory(&self.destination)?)? != self.parent {
            return Err(io::Error::other("Copy directory changed"));
        }
        progress.check()?;
        pending.commit()
    }
}
