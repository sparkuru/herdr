//! Anchor the walk at a drive or UNC share. No NT lookup below that anchor
//! receives more than one component, even for verbatim paths.
use std::ffi::OsStr;
use std::fs::{self, File, ReadDir};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::{Component, Path, PathBuf, Prefix};
use std::ptr;

use ::windows::Win32::System::Com::CoCreateGuid;
use interprocess::os::windows::security_descriptor::{
    AsSecurityDescriptor as _, SecurityDescriptor,
};
use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Wdk::Storage::FileSystem::{
    FileDispositionInformation, FileRenameInformation, NtCreateFile, NtSetInformationFile,
    FILE_CREATE, FILE_DIRECTORY_FILE, FILE_DISPOSITION_INFORMATION, FILE_NON_DIRECTORY_FILE,
    FILE_OPEN, FILE_OPEN_IF, FILE_OPEN_REPARSE_POINT, FILE_RENAME_INFORMATION,
    FILE_SYNCHRONOUS_IO_NONALERT,
};
use windows_sys::Win32::Foundation::{RtlNtStatusToDosError, OBJ_CASE_INSENSITIVE, UNICODE_STRING};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_READ_ATTRIBUTES,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE, SYNCHRONIZE,
};
use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;

const DIRECTORY: u32 = FILE_TRAVERSE | FILE_READ_ATTRIBUTES | SYNCHRONIZE;
const SHARED: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;

fn invalid() -> io::Error {
    io::ErrorKind::InvalidInput.into()
}

fn validate(name: &OsStr) -> io::Result<()> {
    let text = name.to_str().ok_or_else(invalid)?;
    let stem = text
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    let numbered = stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"));
    if text.is_empty()
        || text.ends_with(['.', ' '])
        || text
            .chars()
            .any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c))
        || matches!(
            stem.as_str(),
            "NUL" | "CON" | "PRN" | "AUX" | "CONIN$" | "CONOUT$" | "CLOCK$"
        )
        || numbered.is_some_and(|n| n.chars().count() == 1 && "0123456789¹²³".contains(n))
        || name.encode_wide().count() > 255
    {
        return Err(invalid());
    }
    Ok(())
}

fn normal(part: Component<'_>) -> io::Result<&OsStr> {
    let Component::Normal(name) = part else {
        return Err(invalid());
    };
    validate(name)?;
    Ok(name)
}

fn split(path: &Path) -> io::Result<(&Path, &OsStr)> {
    let name = path.file_name().ok_or_else(invalid)?;
    validate(name)?;
    Ok((path.parent().ok_or_else(invalid)?, name))
}

fn status(code: i32) -> io::Result<()> {
    if code < 0 {
        // SAFETY: pure translation from NTSTATUS to Win32 error code.
        return Err(io::Error::from_raw_os_error(
            unsafe { RtlNtStatusToDosError(code) } as i32,
        ));
    }
    Ok(())
}

fn child(
    parent: &File,
    name: &OsStr,
    access: u32,
    share: u32,
    disposition: u32,
    kind: u32,
) -> io::Result<File> {
    validate(name)?;
    let mut wide: Vec<u16> = name.encode_wide().collect();
    let length = (wide.len() * 2) as u16;
    let component = UNICODE_STRING {
        Length: length,
        MaximumLength: length,
        Buffer: wide.as_mut_ptr(),
    };
    // Match Herdr's private directory ACL at creation, including when TEMP
    // or the selected download folder inherits broader permissions.
    let security = if disposition == FILE_OPEN {
        None
    } else {
        let acl = if kind == FILE_DIRECTORY_FILE {
            "D:P(A;OICI;GA;;;SY)(A;OICI;GA;;;OW)"
        } else {
            "D:P(A;;GA;;;SY)(A;;GA;;;OW)"
        };
        let sddl = widestring::U16CString::from_str(acl).map_err(|_| invalid())?;
        Some(SecurityDescriptor::deserialize(&sddl)?)
    };
    let attributes = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: parent.as_raw_handle(),
        ObjectName: &component,
        Attributes: OBJ_CASE_INSENSITIVE,
        SecurityDescriptor: security
            .as_ref()
            .map_or(ptr::null(), |sd| sd.as_sd().cast()),
        ..Default::default()
    };
    let mut handle = ptr::null_mut();
    // SAFETY: the counted UTF-16 name, directory and output storage live
    // through the synchronous call. No intermediate component can reparse.
    unsafe {
        status(NtCreateFile(
            &mut handle,
            access | SYNCHRONIZE,
            &attributes,
            &mut IO_STATUS_BLOCK::default(),
            ptr::null(),
            FILE_ATTRIBUTE_NORMAL,
            share,
            disposition,
            kind | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
            ptr::null(),
            0,
        ))?;
        Ok(File::from_raw_handle(handle))
    }
}

fn check_type(file: &File, directory: bool) -> io::Result<()> {
    let meta = file.metadata()?;
    let correct_type = if directory {
        meta.is_dir()
    } else {
        meta.is_file()
    };
    if !correct_type || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(invalid());
    }
    Ok(())
}

fn volume_path(prefix: Prefix<'_>) -> io::Result<PathBuf> {
    Ok(match prefix {
        Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) if drive.is_ascii_alphabetic() => {
            PathBuf::from(format!(r"\\?\{}:\", char::from(drive)))
        }
        Prefix::UNC(host, share) | Prefix::VerbatimUNC(host, share) => {
            validate(host)?;
            validate(share)?;
            let host = host.to_str().ok_or_else(invalid)?;
            let share = share.to_str().ok_or_else(invalid)?;
            if share.eq_ignore_ascii_case("IPC$") || share.eq_ignore_ascii_case("pipe") {
                return Err(invalid());
            }
            PathBuf::from(format!(r"\\?\UNC\{host}\{share}\"))
        }
        _ => return Err(invalid()),
    })
}

struct Directory {
    path: PathBuf,
    // Deny write/delete sharing through the entire walk and publication.
    // This also pins ancestors while std opens its path-only ReadDir.
    handles: Vec<File>,
}

impl Directory {
    fn current(&self) -> &File {
        self.handles
            .last()
            .expect("walk always opens a volume root")
    }

    fn walk(root: &Path, relative: &Path, create: bool) -> io::Result<Self> {
        let mut parts = root.components();
        let Some(Component::Prefix(prefix)) = parts.next() else {
            return Err(invalid());
        };
        if !root.is_absolute() || parts.next() != Some(Component::RootDir) {
            return Err(invalid());
        }
        let path = volume_path(prefix.kind())?;
        let base = parts.map(normal).collect::<io::Result<Vec<_>>>()?;
        let tail = relative
            .components()
            .map(normal)
            .collect::<io::Result<Vec<_>>>()?;
        let volume = File::options()
            .access_mode(DIRECTORY)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&path)?;
        check_type(&volume, true)?;
        let mut dir = Self {
            path,
            handles: vec![volume],
        };
        for (index, name) in base.iter().chain(&tail).enumerate() {
            let make = create && index >= base.len();
            let next = child(
                dir.current(),
                name,
                DIRECTORY,
                FILE_SHARE_READ,
                if make { FILE_OPEN_IF } else { FILE_OPEN },
                FILE_DIRECTORY_FILE,
            )
            .map_err(|e| {
                if make && e.kind() == io::ErrorKind::NotADirectory {
                    io::ErrorKind::AlreadyExists.into()
                } else {
                    e
                }
            })?;
            check_type(&next, true)?;
            dir.handles.push(next);
            dir.path.push(name);
        }
        Ok(dir)
    }
}

pub(crate) fn list(root: &Path, relative: &Path) -> io::Result<ReadDir> {
    let dir = Directory::walk(root, relative, false)?;
    fs::read_dir(&dir.path)
}

pub(crate) fn download_directory(root: &Path, relative: &Path) -> io::Result<()> {
    Directory::walk(root, relative, true)?;
    Ok(())
}

pub(super) fn create_stage_dir(path: &Path) -> io::Result<File> {
    let (parent, name) = split(path)?;
    let dir = Directory::walk(parent, Path::new(""), false)?;
    let created = child(
        dir.current(),
        name,
        DIRECTORY,
        SHARED,
        FILE_CREATE,
        FILE_DIRECTORY_FILE,
    )?;
    check_type(&created, true)?;
    Ok(created)
}

pub(crate) fn read(root: &Path, relative: &Path) -> io::Result<File> {
    let (parent, name) = split(relative)?;
    let dir = Directory::walk(root, parent, false)?;
    let file = child(
        dir.current(),
        name,
        FILE_GENERIC_READ,
        SHARED,
        FILE_OPEN,
        FILE_NON_DIRECTORY_FILE,
    )?;
    check_type(&file, false)?;
    Ok(file)
}

pub(crate) struct PendingFile {
    pub(crate) file: File,
    parent: Directory,
    name: Vec<u16>,
    published: bool,
}

impl PendingFile {
    pub(crate) fn create(root: &Path, relative: &Path) -> io::Result<Self> {
        let (path, name) = split(relative)?;
        let parent = Directory::walk(root, path, false)?;
        if let Some(expected) = super::upload::expected_parent() {
            expected.verify(parent.current())?;
        }
        match child(
            parent.current(),
            name,
            FILE_READ_ATTRIBUTES,
            SHARED,
            FILE_OPEN,
            0,
        ) {
            Ok(_) => return Err(io::ErrorKind::AlreadyExists.into()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        // SAFETY: CoCreateGuid needs no COM apartment or caller-owned data.
        let id = unsafe { CoCreateGuid() }
            .map_err(io::Error::other)?
            .to_u128();
        let temp = format!(".herdr-{id:032x}");
        // A same-directory rename relies on the source staying in this parent.
        // Deny competing moves as well as writes. Stage cleanup closes its
        // duplicate before requesting DELETE on the verified file.
        let file = child(
            parent.current(),
            OsStr::new(&temp),
            FILE_GENERIC_WRITE | FILE_READ_ATTRIBUTES | DELETE,
            FILE_SHARE_READ,
            FILE_CREATE,
            FILE_NON_DIRECTORY_FILE,
        )?;
        let pending = Self {
            file,
            parent,
            name: name.encode_wide().collect(),
            published: false,
        };
        check_type(&pending.file, false)?;
        Ok(pending)
    }

    pub(crate) fn commit(mut self) -> io::Result<()> {
        self.file.sync_all()?;
        check_type(&self.file, false)?;
        check_type(self.parent.current(), true)?;
        // Allocate aligned, zeroed storage including the variable-length tail.
        // The zero ReplaceIfExists field makes the rename exclusive.
        let bytes = self.name.len() * 2;
        let length = size_of::<FILE_RENAME_INFORMATION>() + bytes;
        let mut buffer = vec![0usize; length.div_ceil(size_of::<usize>())];
        let info = buffer.as_mut_ptr().cast::<FILE_RENAME_INFORMATION>();
        // SAFETY: the allocation fits the header and every UTF-16 unit.
        // Handles and the full buffer live through synchronous completion.
        unsafe {
            // A null root and a validated single name rename the open file in
            // place. Passing the parent handle would make NT reopen that
            // directory for FILE_WRITE_DATA, conflicting with our shared-read
            // pins (including those held by concurrent pending transfers).
            (*info).RootDirectory = ptr::null_mut();
            (*info).FileNameLength = bytes as u32;
            ptr::copy_nonoverlapping(
                self.name.as_ptr(),
                info.byte_add(std::mem::offset_of!(FILE_RENAME_INFORMATION, FileName))
                    .cast::<u16>(),
                self.name.len(),
            );
            status(NtSetInformationFile(
                self.file.as_raw_handle(),
                &mut IO_STATUS_BLOCK::default(),
                info.cast(),
                length as u32,
                FileRenameInformation,
            ))?;
        }
        self.published = true;
        Ok(())
    }
}

impl Drop for PendingFile {
    fn drop(&mut self) {
        if self.published {
            return;
        }
        if let Err(error) = mark_delete(&self.file) {
            tracing::warn!(%error, "Could not remove pending transfer");
        }
    }
}

fn mark_delete(file: &File) -> io::Result<()> {
    let delete = FILE_DISPOSITION_INFORMATION { DeleteFile: true };
    // SAFETY: delete by the original synchronous handle, never by path.
    let result = unsafe {
        NtSetInformationFile(
            file.as_raw_handle(),
            &mut IO_STATUS_BLOCK::default(),
            (&raw const delete).cast(),
            size_of::<FILE_DISPOSITION_INFORMATION>() as u32,
            FileDispositionInformation,
        )
    };
    status(result)
}

pub(super) fn same_file(original: &File, current: &File) -> bool {
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT,
    };
    fn identity(file: &File) -> Option<(u32, u32, u32)> {
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: the borrowed file keeps the handle valid and info is writable.
        let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) };
        (ok != 0 && info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0).then_some((
            info.dwVolumeSerialNumber,
            info.nFileIndexHigh,
            info.nFileIndexLow,
        ))
    }
    identity(original).is_some_and(|id| Some(id) == identity(current))
}

pub(super) fn cleanup(path: &Path, original: Option<File>, pin: File) -> io::Result<()> {
    let dir = path.parent().ok_or_else(invalid)?;
    let (base, folder) = split(dir)?;
    let parent = Directory::walk(base, Path::new(""), false)?;
    let locked = child(
        parent.current(),
        folder,
        DIRECTORY | DELETE,
        FILE_SHARE_READ,
        FILE_OPEN,
        FILE_DIRECTORY_FILE,
    )?;
    check_type(&locked, true)?;
    if !same_file(&pin, &locked) {
        return Ok(());
    }
    drop(pin);
    if let Some(original) = original {
        let (_, name) = split(path)?;
        // A cloned PendingFile still has DELETE access. Retain a read-only
        // witness while closing it, then deny rename/delete on the final open.
        let probe = child(
            &locked,
            name,
            FILE_READ_ATTRIBUTES,
            SHARED,
            FILE_OPEN,
            FILE_NON_DIRECTORY_FILE,
        );
        match probe {
            Ok(witness) => {
                check_type(&witness, false)?;
                if !same_file(&original, &witness) {
                    return Ok(());
                }
                drop(original);
                let target = child(
                    &locked,
                    name,
                    FILE_READ_ATTRIBUTES | DELETE,
                    FILE_SHARE_READ,
                    FILE_OPEN,
                    FILE_NON_DIRECTORY_FILE,
                )?;
                check_type(&target, false)?;
                if !same_file(&witness, &target) {
                    return Ok(());
                }
                mark_delete(&target)?;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => drop(original),
            Err(e) => return Err(e),
        }
    }
    mark_delete(&locked)
}

pub(super) fn upload_directory(path: &Path) -> io::Result<File> {
    Directory::walk(path, Path::new(""), false)?
        .current()
        .try_clone()
}

pub(super) fn upload_list(path: &Path) -> io::Result<(File, ReadDir)> {
    let dir = Directory::walk(path, Path::new(""), false)?;
    let entries = fs::read_dir(&dir.path)?;
    Ok((dir.current().try_clone()?, entries))
}

pub(super) fn create_upload_leaf(
    parent: &Path,
    name: &OsStr,
    expected: super::upload::Identity,
) -> io::Result<File> {
    let dir = Directory::walk(parent, Path::new(""), false)?;
    expected.verify(dir.current())?;
    let created = child(
        dir.current(),
        name,
        DIRECTORY,
        FILE_SHARE_READ,
        FILE_CREATE,
        FILE_DIRECTORY_FILE,
    )?;
    check_type(&created, true)?;
    Ok(created)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_receive_unc_anchor_preserves_share_and_rejects_devices() {
        // Parse only. Do not trigger SMB authentication in a unit test.
        let anchor = |path: &str| {
            let Some(Component::Prefix(prefix)) = Path::new(path).components().next() else {
                return Err(invalid());
            };
            volume_path(prefix.kind())
        };
        for root in [r"\\server\共享\dir", r"\\?\UNC\server\共享\dir"] {
            assert_eq!(anchor(root).unwrap(), Path::new(r"\\?\UNC\server\共享\"));
        }
        for root in [
            r"\\server\IPC$\dir",
            r"\\.\pipe\name",
            r"\\?\GLOBALROOT\Device",
        ] {
            assert!(anchor(root).is_err());
        }
    }
}
