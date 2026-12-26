use super::Pending;
use std::cell::UnsafeCell;
use std::fs::File;
use std::io;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Component, Path, PathBuf, Prefix};
use std::ptr;
use std::time::Instant;
use windows_sys::Win32::Foundation::{
    ERROR_IO_INCOMPLETE, ERROR_IO_PENDING, ERROR_NOTIFY_ENUM_DIR,
};
use windows_sys::Win32::Storage::FileSystem::{
    ReadDirectoryChangesW, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_FLAG_OVERLAPPED, FILE_LIST_DIRECTORY,
    FILE_NOTIFY_CHANGE_ATTRIBUTES, FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME,
    FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SECURITY, FILE_NOTIFY_CHANGE_SIZE,
    FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

const FILTER: u32 = FILE_NOTIFY_CHANGE_FILE_NAME
    | FILE_NOTIFY_CHANGE_DIR_NAME
    | FILE_NOTIFY_CHANGE_LAST_WRITE
    | FILE_NOTIFY_CHANGE_ATTRIBUTES
    | FILE_NOTIFY_CHANGE_SIZE
    | FILE_NOTIFY_CHANGE_SECURITY;

pub(super) struct Source(Vec<Request>);

impl Source {
    pub(super) fn new(root: &Path, paths: &[String]) -> io::Result<Self> {
        // Pin the entire walk against reparse changes and renames only during
        // registration. Long-lived notification handles allow rename/delete.
        let mut parts = root.components();
        let Some(Component::Prefix(prefix)) = parts.next() else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        let mut base = match prefix.kind() {
            Prefix::Disk(d) | Prefix::VerbatimDisk(d) if d.is_ascii_alphabetic() => {
                PathBuf::from(format!(r"\\?\{}:\", char::from(d)))
            }
            // Avoid resolving device namespaces or untrusted network shares.
            _ => return Err(io::ErrorKind::Unsupported.into()),
        };
        if parts.next() != Some(Component::RootDir) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut guards = vec![open(&base, false)?];
        pin(&mut base, parts, &mut guards)?;
        let depth = guards.len();
        let mut requests = Vec::with_capacity(paths.len());
        for path in paths {
            let mut target = base.clone();
            pin(&mut target, Path::new(path).components(), &mut guards)?;
            requests.push(Request::new(open(&target, true)?)?);
            guards.truncate(depth);
        }
        Ok(Self(requests))
    }

    pub(super) fn poll(&mut self, pending: &mut Pending) -> io::Result<()> {
        let now = Instant::now();
        for (index, request) in self.0.iter_mut().enumerate() {
            let mut bytes = 0;
            // SAFETY: this dedicated handle has one outstanding operation.
            // Its buffer and status remain allocated until completion.
            let ok = unsafe {
                GetOverlappedResult(
                    request.dir.as_raw_handle(),
                    request.status.get(),
                    &mut bytes,
                    0,
                )
            };
            if ok == 0 {
                let error = io::Error::last_os_error();
                if error.raw_os_error() == Some(ERROR_IO_INCOMPLETE as i32) {
                    continue;
                }
                request.active = false;
                if error.raw_os_error() != Some(ERROR_NOTIFY_ENUM_DIR as i32) {
                    return Err(error);
                }
                pending.lost = true;
                break;
            }
            request.active = false;
            if bytes == 0 {
                pending.lost = true;
                break;
            }
            pending.mark(index, now);
            request.arm()?;
        }
        Ok(())
    }
}

fn pin<'a>(
    path: &mut PathBuf,
    parts: impl Iterator<Item = Component<'a>>,
    guards: &mut Vec<File>,
) -> io::Result<()> {
    for part in parts {
        let Component::Normal(name) = part else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        let text = name.to_str().ok_or(io::ErrorKind::InvalidInput)?;
        if text.contains([':', '/', '\\', '\0']) || text.ends_with(['.', ' ']) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        path.push(name);
        guards.push(open(path, false)?);
    }
    Ok(())
}

fn open(path: &Path, notify: bool) -> io::Result<File> {
    let mut options = File::options();
    let mut flags = FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT;
    if notify {
        flags |= FILE_FLAG_OVERLAPPED;
        options
            .access_mode(FILE_READ_ATTRIBUTES | FILE_LIST_DIRECTORY)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE);
    } else {
        options
            .access_mode(FILE_READ_ATTRIBUTES | FILE_TRAVERSE)
            .share_mode(FILE_SHARE_READ);
    }
    let file = options.custom_flags(flags).open(path)?;
    let meta = file.metadata()?;
    if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(file)
}

struct Request {
    dir: File,
    status: Box<UnsafeCell<OVERLAPPED>>,
    buffer: Box<UnsafeCell<[u32; 1024]>>,
    active: bool,
}

// SAFETY: the only raw pointers belong to the OS operation. Both allocations
// stay at stable addresses across moves. No thread-affine completion callback.
unsafe impl Send for Request {}

impl Request {
    fn new(dir: File) -> io::Result<Self> {
        let mut request = Self {
            dir,
            status: Box::new(UnsafeCell::new(OVERLAPPED::default())),
            buffer: Box::new(UnsafeCell::new([0; 1024])),
            active: false,
        };
        request.arm()?;
        Ok(request)
    }

    fn arm(&mut self) -> io::Result<()> {
        // SAFETY: the preceding operation has completed. The DWORD-aligned
        // buffer is exclusively owned by Windows until completion or Drop.
        let ok = unsafe {
            self.status.get().write(OVERLAPPED::default());
            ReadDirectoryChangesW(
                self.dir.as_raw_handle(),
                self.buffer.get().cast(),
                size_of::<[u32; 1024]>() as u32,
                0,
                FILTER,
                ptr::null_mut(),
                self.status.get(),
                None,
            )
        };
        if ok == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
                return Err(error);
            }
        }
        self.active = true;
        Ok(())
    }
}

impl Drop for Request {
    fn drop(&mut self) {
        if self.active {
            // SAFETY: cancellation alone does not release the OS references.
            // Wait for completion before freeing either allocation.
            unsafe {
                let handle = self.dir.as_raw_handle();
                CancelIoEx(handle, self.status.get());
                let mut bytes = 0;
                GetOverlappedResult(handle, self.status.get(), &mut bytes, 1);
            }
        }
    }
}
