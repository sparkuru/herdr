//! Transactional NTFS keeps the existing file (security descriptor, owner,
//! named streams and other metadata). Never fall back to a nontransactional
//! truncate or path-based replace on unsupported volumes.
use super::*;
use std::io::Write;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{PathBuf, Prefix};
use std::ptr;
use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::Storage::FileSystem::{
    CommitTransaction, CreateFileTransactedW, CreateTransaction, FileBasicInfo,
    GetFileInformationByHandle, GetFileInformationByHandleEx, BY_HANDLE_FILE_INFORMATION,
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_BASIC_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ,
    FILE_GENERIC_WRITE, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, OPEN_EXISTING,
};

fn identity(file: &File, directory: bool) -> io::Result<Hash> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: output has the required type and file remains open.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let attrs = info.dwFileAttributes;
    if attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || (attrs & FILE_ATTRIBUTE_DIRECTORY != 0) != directory
        || (info.nFileIndexHigh == 0 && info.nFileIndexLow == 0)
        || (!directory && (info.nNumberOfLinks != 1 || attrs & FILE_ATTRIBUTE_READONLY != 0))
    {
        return Err(denied(
            "Unsafe edit target: link, read-only or missing file identity",
        ));
    }
    let mut hash = Sha256::new();
    hash.update(info.dwVolumeSerialNumber.to_le_bytes());
    hash.update(info.nFileIndexHigh.to_le_bytes());
    hash.update(info.nFileIndexLow.to_le_bytes());
    hash.update(info.ftCreationTime.dwHighDateTime.to_le_bytes());
    hash.update(info.ftCreationTime.dwLowDateTime.to_le_bytes());
    Ok(hash.finalize().into())
}

fn stamp(file: &File) -> io::Result<Stamp> {
    let mut info = FILE_BASIC_INFO::default();
    // SAFETY: the class, output structure and its byte size agree.
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileBasicInfo,
            (&raw mut info).cast(),
            size_of::<FILE_BASIC_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(Stamp {
        identity: identity(file, false)?,
        change: [info.ChangeTime, info.LastWriteTime],
        len: file.metadata()?.len(),
    })
}

struct Target {
    _pins: Vec<File>,
    path: Vec<u16>,
    location: Hash,
    original: File,
}

impl Target {
    fn walk(root: &Path, relative: &Path) -> io::Result<Self> {
        // Reuse the receive module's component validation (including DOS
        // aliases and streams) and NT-relative, no-reparse identity anchor.
        let original = super::super::read(root, relative)?;
        identity(&original, false)?;
        let mut parts = root.components();
        let Some(Component::Prefix(prefix)) = parts.next() else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        let drive = match prefix.kind() {
            Prefix::Disk(d) | Prefix::VerbatimDisk(d) => char::from(d),
            _ => return Err(denied("Transactional editing requires a local drive")),
        };
        if parts.next() != Some(Component::RootDir) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut path = PathBuf::from(format!(r"\\?\{drive}:\"));
        let mut hash = location(root, relative);
        let mut pins = Vec::new();
        let mut pin = |path: &Path| -> io::Result<()> {
            let dir = File::options()
                .access_mode(FILE_READ_ATTRIBUTES | FILE_LIST_DIRECTORY)
                .share_mode(FILE_SHARE_READ)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
                .open(path)?;
            hash.update(identity(&dir, true)?);
            pins.push(dir);
            Ok(())
        };
        pin(&path)?;
        let parent = relative.parent().ok_or(io::ErrorKind::InvalidInput)?;
        for part in parts.chain(parent.components()) {
            let Component::Normal(name) = part else {
                return Err(io::ErrorKind::InvalidInput.into());
            };
            path.push(name);
            pin(&path)?;
        }
        path.push(relative.file_name().ok_or(io::ErrorKind::InvalidInput)?);
        Ok(Self {
            _pins: pins,
            path: path.as_os_str().encode_wide().chain([0]).collect(),
            location: hash.finalize().into(),
            original,
        })
    }

    fn transaction(&self) -> io::Result<(OwnedHandle, File)> {
        // SAFETY: all optional arguments are null. The returned transaction
        // is owned here and rolls back on last close unless committed.
        let handle =
            unsafe { CreateTransaction(ptr::null_mut(), ptr::null_mut(), 0, 0, 0, 0, ptr::null()) };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: successful KTM handle is closed by CloseHandle.
        let transaction = unsafe { OwnedHandle::from_raw_handle(handle) };
        // SAFETY: NUL-terminated path, pinned ancestors, live transaction.
        let raw = unsafe {
            CreateFileTransactedW(
                self.path.as_ptr(),
                FILE_GENERIC_READ | FILE_GENERIC_WRITE,
                FILE_SHARE_READ,
                ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_OPEN_REPARSE_POINT,
                ptr::null_mut(),
                transaction.as_raw_handle(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        if raw == INVALID_HANDLE_VALUE {
            let error = io::Error::last_os_error();
            return Err(io::Error::new(
                error.kind(),
                format!("Transactional edit unavailable: {error}"),
            ));
        }
        // SAFETY: fresh synchronous handle owned by this File.
        let file = unsafe { File::from_raw_handle(raw) };
        if identity(&file, false)? != identity(&self.original, false)? {
            return Err(conflict());
        }
        Ok((transaction, file))
    }
}

pub(super) fn open(root: &Path, relative: &Path) -> io::Result<Snapshot> {
    let target = Target::walk(root, relative)?;
    let (_transaction, file) = target.transaction()?;
    snapshot(&file, target.location, stamp)
}

pub(super) fn save(
    root: &Path,
    relative: &Path,
    expected: &Version,
    bytes: &[u8],
) -> io::Result<Snapshot> {
    let target = Target::walk(root, relative)?;
    let (transaction, mut file) = target.transaction()?;
    if snapshot(&file, target.location, stamp)?.version != *expected {
        return Err(conflict());
    }
    file.rewind()?;
    file.write_all(bytes)?;
    file.set_len(bytes.len() as u64)?;
    file.sync_all()?;
    if snapshot(&file, target.location, stamp)?.bytes != bytes {
        return Err(conflict());
    }
    drop(file);
    // SAFETY: synchronous commit on the live transaction handle.
    if unsafe { CommitTransaction(transaction.as_raw_handle()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let confirmed = open(root, relative).and_then(|result| {
        if result.version.location == expected.location
            && result.version.identity == expected.identity
            && result.bytes == bytes
        {
            Ok(result)
        } else {
            Err(conflict())
        }
    });
    confirmed.map_err(|error| {
        io::Error::other(format!(
            "Save committed but verification failed ({error}). Reopen before retrying"
        ))
    })
}
