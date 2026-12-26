//! Keep lookups relative to open directories, including the source of the rename.
use std::ffi::{CStr, CString, OsStr};
use std::fs::{self, File, ReadDir};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::{ffi::OsStrExt, fs::MetadataExt};
use std::path::{Component, Path, PathBuf};

fn validate(path: &Path) -> io::Result<()> {
    if path.components().all(|c| matches!(c, Component::Normal(_)))
        && !path.as_os_str().as_bytes().contains(&0)
    {
        Ok(())
    } else {
        Err(io::ErrorKind::InvalidInput.into())
    }
}

fn split(path: &Path) -> io::Result<(&Path, CString)> {
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    Ok((parent, CString::new(name.as_bytes())?))
}

fn check(rc: libc::c_int) -> io::Result<()> {
    if rc < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn open(parent: &File, name: &CStr, flags: libc::c_int) -> io::Result<File> {
    // SAFETY: single component, live descriptor and NUL-terminated name.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY,
            0o600 as libc::c_int,
        )
    };
    check(fd)?;
    // SAFETY: openat returned a new owned descriptor.
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn mkdir(parent: &File, name: &CStr) -> io::Result<()> {
    // SAFETY: the descriptor and component remain valid through mkdirat.
    check(unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700) })
}

fn lookup(parent: &File, name: &CStr) -> io::Result<libc::stat> {
    let mut info = std::mem::MaybeUninit::uninit();
    // SAFETY: fstatat initializes info on success and never follows the leaf.
    unsafe {
        check(libc::fstatat(
            parent.as_raw_fd(),
            name.as_ptr(),
            info.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        ))?;
        Ok(info.assume_init())
    }
}

fn matches_entry(parent: &File, name: &CStr, file: &File) -> io::Result<bool> {
    let entry = lookup(parent, name)?;
    let meta = file.metadata()?;
    Ok(entry.st_dev as u64 == meta.dev() && entry.st_ino == meta.ino())
}

fn descend(parent: &File, part: &OsStr, create: bool) -> io::Result<File> {
    let name = CString::new(part.as_bytes())?;
    let directory = || open(parent, &name, libc::O_DIRECTORY | libc::O_RDONLY);
    match directory() {
        Err(e) if create && e.kind() == io::ErrorKind::NotFound => {
            if let Err(e) = mkdir(parent, &name) {
                if e.kind() != io::ErrorKind::AlreadyExists {
                    return Err(e);
                }
            }
            directory()
        }
        Err(e) if create && e.kind() == io::ErrorKind::NotADirectory => {
            Err(io::ErrorKind::AlreadyExists.into())
        }
        result => result,
    }
}

pub(super) fn walk(root: &Path, relative: &Path, create: bool) -> io::Result<File> {
    let base = root
        .strip_prefix("/")
        .map_err(|_| io::ErrorKind::InvalidInput)?;
    validate(base)?;
    validate(relative)?;
    let base_len = base.components().count();
    let mut dir = File::open("/")?;
    // macOS gives callers /var/folders/... and /tmp/... for temporary files.
    // Resolve only these fixed system aliases, never a workspace symlink.
    for (i, part) in base.iter().chain(relative.iter()).enumerate() {
        if i == 0 && (part == "tmp" || part == "var" || part == "etc") {
            dir = descend(&dir, OsStr::new("private"), false)?;
        }
        dir = descend(&dir, part, create && i >= base_len)?;
    }
    Ok(dir)
}

pub(crate) fn download_directory(root: &Path, relative: &Path) -> io::Result<()> {
    walk(root, relative, true)?;
    Ok(())
}

pub(super) fn create_stage_dir(path: &Path) -> io::Result<File> {
    let (parent, name) = super::stage_parent(path)?;
    mkdir(&parent, &name)?;
    open(&parent, &name, libc::O_DIRECTORY | libc::O_RDONLY)
}

pub(crate) fn list(root: &Path, relative: &Path) -> io::Result<ReadDir> {
    entries(&walk(root, relative, false)?)
}

pub(super) fn upload_list(path: &Path) -> io::Result<(File, ReadDir)> {
    let dir = walk(path, Path::new(""), false)?;
    let listing = entries(&dir)?;
    Ok((dir, listing))
}

fn entries(dir: &File) -> io::Result<ReadDir> {
    let meta = dir.metadata()?;
    // std ReadDir accepts only a path. Darwin's volfs addresses the directory
    // by volume and file ID while the open descriptor prevents inode reuse.
    let path = format!("/.vol/{}/{}", meta.dev(), meta.ino());
    let resolved = fs::metadata(&path)?;
    if resolved.dev() != meta.dev() || resolved.ino() != meta.ino() {
        return Err(io::Error::other("Workspace directory changed"));
    }
    fs::read_dir(path)
}

pub(crate) fn read(root: &Path, relative: &Path) -> io::Result<File> {
    validate(relative)?;
    let (parent, name) = split(relative)?;
    let dir = walk(root, parent, false)?;
    let entry = lookup(&dir, &name)?;
    if entry.st_mode & libc::S_IFMT != libc::S_IFREG {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let file = open(&dir, &name, libc::O_RDONLY)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.dev() != entry.st_dev as u64 || meta.ino() != entry.st_ino {
        return Err(io::Error::other("Workspace file changed"));
    }
    Ok(file)
}

// Protect the rename source from other writers in a shared destination.
// Keep the directory descriptor even if its visible name is replaced.
struct PrivateDir {
    parent: File,
    name: CString,
    dir: File,
}

impl Drop for PrivateDir {
    fn drop(&mut self) {
        if matches_entry(&self.parent, &self.name, &self.dir).unwrap_or(false) {
            // SAFETY: remove only the empty directory under its pinned parent.
            let result = unsafe {
                libc::unlinkat(
                    self.parent.as_raw_fd(),
                    self.name.as_ptr(),
                    libc::AT_REMOVEDIR,
                )
            };
            if let Err(error) = check(result) {
                tracing::warn!(%error, "Could not remove pending transfer directory");
            }
        }
    }
}

pub(crate) struct PendingFile {
    pub(crate) file: File,
    temp: PrivateDir,
    destination: PathBuf,
    name: CString,
    published: bool,
}

impl PendingFile {
    pub(crate) fn create(root: &Path, relative: &Path) -> io::Result<Self> {
        validate(relative)?;
        let (path, name) = split(relative)?;
        let parent = walk(root, path, false)?;
        if let Some(expected) = super::upload::expected_parent() {
            expected.verify(&parent)?;
        }
        match lookup(&parent, &name) {
            Ok(_) => return Err(io::ErrorKind::AlreadyExists.into()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let mut nonce = [0u8; 16];
        // SAFETY: nonce provides exactly the requested writable bytes.
        unsafe { libc::arc4random_buf(nonce.as_mut_ptr().cast(), nonce.len()) };
        let slot = CString::new(format!(".herdr-{:032x}", u128::from_ne_bytes(nonce)))?;
        mkdir(&parent, &slot)?;
        let dir = open(&parent, &slot, libc::O_DIRECTORY | libc::O_RDONLY)?;
        let meta = dir.metadata()?;
        // SAFETY: geteuid takes no arguments.
        if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let temp = PrivateDir {
            parent,
            name: slot,
            dir,
        };
        let file = open(
            &temp.dir,
            c"data",
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
        )?;
        Ok(Self {
            file,
            temp,
            destination: root.join(path),
            name,
            published: false,
        })
    }

    pub(crate) fn commit(mut self) -> io::Result<()> {
        self.file.sync_all()?;
        let current = walk(&self.destination, Path::new(""), false)?.metadata()?;
        let pinned = self.temp.parent.metadata()?;
        if current.dev() != pinned.dev() || current.ino() != pinned.ino() {
            return Err(io::Error::other("Destination directory changed"));
        }
        if !matches_entry(&self.temp.dir, c"data", &self.file)?
            || self.file.metadata()?.nlink() != 1
        {
            return Err(io::Error::other("Temporary file changed"));
        }
        // SAFETY: both descriptors stay live and both names are single components.
        // RENAME_EXCL performs the destination check in the rename operation.
        check(unsafe {
            libc::renameatx_np(
                self.temp.dir.as_raw_fd(),
                c"data".as_ptr(),
                self.temp.parent.as_raw_fd(),
                self.name.as_ptr(),
                libc::RENAME_EXCL,
            )
        })?;
        self.published = true;
        Ok(())
    }
}

impl Drop for PendingFile {
    fn drop(&mut self) {
        if !self.published && matches_entry(&self.temp.dir, c"data", &self.file).unwrap_or(false) {
            // SAFETY: descriptor and name live through unlinkat.
            let result = unsafe { libc::unlinkat(self.temp.dir.as_raw_fd(), c"data".as_ptr(), 0) };
            if let Err(error) = check(result) {
                tracing::warn!(%error, "Could not remove pending transfer");
            }
        }
    }
}
