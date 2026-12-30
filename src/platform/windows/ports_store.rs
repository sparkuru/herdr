//! Pin each directory without delete sharing. Only an account-owned, private
//! rules file may replace the document originally observed by the manager.
use super::{create_directory_with_descriptor, current_user_sid, extended_length_path};
use interprocess::os::windows::security_descriptor::{AsSecurityDescriptorExt, SecurityDescriptor};
use sha2::{Digest, Sha256};
use std::cell::Cell;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, Write};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::{Component, Path, PathBuf, Prefix};
use std::ptr::null_mut;
use widestring::U16CString;
use windows_sys::Win32::{
    Foundation::{LocalFree, GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE},
    Security::{
        Authorization::{ConvertStringSidToSidW, GetSecurityInfo, SE_FILE_OBJECT},
        EqualSid, GetAce, ACCESS_ALLOWED_ACE, DACL_SECURITY_INFORMATION,
        OWNER_SECURITY_INFORMATION, SECURITY_ATTRIBUTES,
    },
    Storage::FileSystem::{
        CreateFileW, GetFileInformationByHandle, MoveFileExW, BY_HANDLE_FILE_INFORMATION,
        CREATE_NEW, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, MOVEFILE_REPLACE_EXISTING,
        MOVEFILE_WRITE_THROUGH,
    },
};

fn denied() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "unsafe ports rules storage",
    )
}

fn descriptor(directory: bool) -> io::Result<SecurityDescriptor> {
    let user = current_user_sid()?;
    let flags = if directory { "OICI" } else { "" };
    let text = U16CString::from_str(format!("O:{user}D:P(A;{flags};FA;;;{user})"))
        .map_err(io::Error::other)?;
    SecurityDescriptor::deserialize(&text)
}

fn verify_private(file: &File) -> io::Result<()> {
    let user = U16CString::from_str(current_user_sid()?).map_err(io::Error::other)?;
    let mut owner = null_mut();
    let mut acl = null_mut();
    let mut sd = null_mut();
    // The security descriptor owns both pointers until LocalFree below.
    let status = unsafe {
        GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            &mut acl,
            null_mut(),
            &mut sd,
        )
    };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    let mut sid = null_mut();
    let mut ace = null_mut();
    // Accept only the single ACCESS_ALLOWED_ACE (type 0) created above.
    // Reject null DACLs, additional trustees and foreign ownership.
    let ok = unsafe {
        ConvertStringSidToSidW(user.as_ptr(), &mut sid) != 0
            && !owner.is_null()
            && EqualSid(owner, sid) != 0
            && !acl.is_null()
            && (*acl).AceCount == 1
            && GetAce(acl, 0, &mut ace) != 0
            && (*ace.cast::<ACCESS_ALLOWED_ACE>()).Header.AceType == 0
            && EqualSid(
                std::ptr::addr_of_mut!((*ace.cast::<ACCESS_ALLOWED_ACE>()).SidStart).cast(),
                sid,
            ) != 0
    };
    unsafe {
        LocalFree(sd);
        LocalFree(sid);
    }
    if ok {
        Ok(())
    } else {
        Err(denied())
    }
}

fn pin(path: &Path, private: bool) -> io::Result<File> {
    let mut options = OpenOptions::new();
    if private {
        options.read(true);
    } else {
        options.access_mode(FILE_READ_ATTRIBUTES);
    }
    let file = options
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(denied());
    }
    Ok(file)
}

type Identity = (u32, u32, u32);

fn identity(file: &File) -> io::Result<Identity> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if !file.metadata()?.is_file()
        || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || info.nNumberOfLinks != 1
    {
        return Err(denied());
    }
    verify_private(file)?;
    Ok((
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
    ))
}

fn create_file(path: &Path, share: u32) -> io::Result<File> {
    let descriptor = descriptor(false)?;
    let mut attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: null_mut(),
        bInheritHandle: 0,
    };
    descriptor.write_to_security_attributes(&mut attributes);
    let path = extended_length_path(path)?;
    let handle = unsafe {
        CreateFileW(
            path.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            share,
            &attributes,
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL,
            null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_handle(handle) })
}

pub(crate) struct Directory {
    path: PathBuf,
    _ancestors: Vec<File>,
    dir: File,
    _lock: Option<File>,
    original: Cell<Option<Identity>>,
}

impl Directory {
    pub(crate) fn open(base: &Path, create: bool) -> io::Result<Self> {
        Self::prepare(base, create, create)
    }

    fn prepare(base: &Path, create: bool, writer: bool) -> io::Result<Self> {
        if !base.is_absolute() {
            return Err(denied());
        }
        let mut ancestors = Vec::new();
        let mut path = PathBuf::new();
        for component in base.components() {
            path.push(component.as_os_str());
            match component {
                Component::Prefix(prefix)
                    if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)) =>
                {
                    continue
                }
                Component::RootDir => continue,
                Component::Normal(_) => {}
                _ => return Err(denied()),
            }
            let file = match pin(&path, false) {
                Err(err) if create && err.kind() == io::ErrorKind::NotFound => {
                    match std::fs::create_dir(&path) {
                        Ok(()) => {}
                        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
                        Err(err) => return Err(err),
                    }
                    pin(&path, false)?
                }
                result => result?,
            };
            ancestors.push(file);
        }
        path.push("ports-manager-data");
        if create {
            match create_directory_with_descriptor(&path, descriptor(true)?) {
                Ok(()) => {}
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
                Err(err) => return Err(err),
            }
        }
        let dir = pin(&path, true)?;
        verify_private(&dir)?;
        // Also lock the physical directory's store: alternate drive or short
        // path spellings must not allow two managers to update one document.
        let lock = if writer {
            let lock = path.join("manager.lock");
            let file = match create_file(&lock, 0) {
                Ok(file) => file,
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => OpenOptions::new()
                    .read(true)
                    .share_mode(0)
                    .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                    .open(lock)?,
                Err(err) => return Err(err),
            };
            identity(&file)?;
            Some(file)
        } else {
            None
        };
        Ok(Self {
            path,
            _ancestors: ancestors,
            dir,
            _lock: lock,
            original: Cell::new(None),
        })
    }

    fn snapshot(&self, limit: u64) -> io::Result<Option<(Identity, Vec<u8>)>> {
        verify_private(&self.dir)?;
        let file = match OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(self.path.join("rules.json"))
        {
            Ok(file) => file,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err),
        };
        let id = identity(&file)?;
        let mut bytes = Vec::new();
        file.take(limit + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > limit {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(Some((id, bytes)))
    }

    pub(crate) fn read(&self, limit: u64) -> io::Result<Option<Vec<u8>>> {
        let snapshot = self.snapshot(limit)?;
        self.original.set(snapshot.as_ref().map(|(id, _)| *id));
        Ok(snapshot.map(|(_, bytes)| bytes))
    }

    pub(crate) fn replace(
        &self,
        baseline: Option<&[u8]>,
        bytes: &[u8],
        limit: u64,
        nonce: u64,
    ) -> io::Result<()> {
        verify_private(&self.dir)?;
        let temp = self.path.join(format!("rules-{nonce:016x}.tmp"));
        let mut file = create_file(&temp, FILE_SHARE_DELETE)?;
        let publish = || {
            let id = identity(&file)?;
            file.write_all(bytes)?;
            file.sync_all()?;
            drop(file);
            let source = extended_length_path(&temp)?;
            let dest = extended_length_path(&self.path.join("rules.json"))?;
            let snapshot = self.snapshot(limit)?;
            if snapshot.as_ref().map(|(id, _)| *id) != self.original.get()
                || snapshot.as_ref().map(|(_, data)| data.as_slice()) != baseline
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "ports rules changed",
                ));
            }
            let mut flags = MOVEFILE_WRITE_THROUGH;
            if baseline.is_some() {
                flags |= MOVEFILE_REPLACE_EXISTING;
            }
            if unsafe { MoveFileExW(source.as_ptr(), dest.as_ptr(), flags) } == 0 {
                return Err(io::Error::last_os_error());
            }
            self.original.set(Some(id));
            Ok(())
        };
        publish().inspect_err(|_| {
            let _ = std::fs::remove_file(temp);
        })
    }
}

// A persistent manager must not pin the installed exe. Cache only the
// executable (no PTY host or ConPTY DLLs are used by this entry point).
// Keep the path and a non-write/non-delete-shared image handle pinned from
// verification through CreateProcess, including when reusing a cached copy.
pub(super) struct Image {
    pub(super) path: PathBuf,
    _directory: Directory,
    _pin: File,
}

fn pin_image(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(denied());
    }
    Ok(file)
}

fn digest(file: &mut File) -> io::Result<String> {
    let mut hash = Sha256::new();
    io::copy(file, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

impl Image {
    pub(super) fn prepare(base: &Path, source: &Path) -> io::Result<Self> {
        let directory = Directory::prepare(base, true, false)?;
        let mut input = pin_image(source)?;
        let expected = digest(&mut input)?;
        let path = directory.path.join(format!("manager-{expected}.exe"));
        let mut file = match pin_image(&path) {
            Ok(existing) => existing,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                let id = u128::from_ne_bytes(super::isolated::random()?);
                let tmp = directory.path.join(format!("manager-{id:032x}.tmp"));
                let mut output = create_file(&tmp, 0)?;
                let publish = || {
                    input.rewind()?;
                    io::copy(&mut input, &mut output)?;
                    output.sync_all()?;
                    drop(output);
                    let src = extended_length_path(&tmp)?;
                    let dst = extended_length_path(&path)?;
                    // Only one concurrent publisher can win. Never replace
                    // an unknown file, even when the name looks valid.
                    if unsafe { MoveFileExW(src.as_ptr(), dst.as_ptr(), MOVEFILE_WRITE_THROUGH) }
                        == 0
                    {
                        return Err(io::Error::last_os_error());
                    }
                    Ok(())
                };
                if let Err(error) = publish() {
                    let _ = std::fs::remove_file(&tmp);
                    if error.kind() != io::ErrorKind::AlreadyExists {
                        return Err(error);
                    }
                }
                pin_image(&path)?
            }
            Err(err) => return Err(err),
        };
        identity(&file)?;
        if digest(&mut file)? != expected {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "ports manager image changed",
            ));
        }
        Ok(Self {
            path,
            _directory: directory,
            _pin: file,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manager_image_pins_the_verified_copy_and_refuses_corruption() {
        let nonce = u128::from_ne_bytes(super::super::isolated::random().unwrap());
        let root = std::env::temp_dir().join(format!("herdr-ports-image-{nonce:032x}"));
        std::fs::create_dir(&root).unwrap();
        let source = root.join("original");
        std::fs::write(&source, b"fixture").unwrap();
        let image = Image::prepare(&root, &source).unwrap();
        let path = image.path.clone();
        assert!(std::fs::write(&path, b"other").is_err());
        assert!(std::fs::rename(&path, root.join("swap")).is_err());
        assert_eq!(Image::prepare(&root, &source).unwrap().path, path);
        drop(image);
        std::fs::write(&path, b"corrupt").unwrap();
        assert!(Image::prepare(&root, &source).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"corrupt");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn private_store_serializes_writers_and_rejects_external_changes() {
        let nonce = u128::from_ne_bytes(super::super::isolated::random().unwrap());
        let root = std::env::temp_dir().join(format!("herdr-ports-store-{nonce:032x}"));
        std::fs::create_dir(&root).unwrap();
        assert!(
            matches!(Directory::open(&root, false), Err(e) if e.kind() == io::ErrorKind::NotFound)
        );
        let writer = Directory::open(&root, true).unwrap();
        assert!(Directory::open(&root, true).is_err());
        assert!(writer.read(10).unwrap().is_none());
        writer.replace(None, b"one", 10, 1).unwrap();
        let reader = Directory::open(&root, false).unwrap();
        assert_eq!(reader.read(10).unwrap().unwrap(), b"one");
        writer.replace(Some(b"one"), b"two", 10, 2).unwrap();
        assert_eq!(reader.read(10).unwrap().unwrap(), b"two");
        let path = writer.path.join("rules.json");
        let other = writer.path.join("foreign");
        std::fs::hard_link(&path, &other).unwrap();
        assert!(reader.read(10).is_err());
        std::fs::remove_file(&other).unwrap();
        std::fs::rename(&path, &other).unwrap();
        create_file(&path, 0).unwrap().write_all(b"two").unwrap();
        assert!(writer.replace(Some(b"two"), b"three", 10, 3).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"two");
        drop(reader);
        drop(writer);
        std::fs::remove_dir_all(root).unwrap();
    }
}
