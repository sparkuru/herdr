//! A private image per host. Never execute an old cache entry. The ticket
//! names the exact copy and its content digest for cleanup after host exit.
use super::windows;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io;
use std::os::windows::fs::MetadataExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT,
    System::{
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
            SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        },
        LibraryLoader::{GetModuleFileNameW, GetModuleHandleW},
        Threading::GetCurrentProcess,
    },
};

const FILES: [&str; 5] = [
    "herdr.exe",
    "conpty/conpty.dll",
    "conpty/herdr-conpty.json",
    "conpty/x64/OpenConsole.exe",
    "conpty/arm64/OpenConsole.exe",
];
const DIRS: [&str; 3] = ["conpty", "conpty/x64", "conpty/arm64"];

pub(super) fn random() -> io::Result<[u8; 16]> {
    #[link(name = "bcrypt")]
    unsafe extern "system" {
        fn BCryptGenRandom(
            algorithm: *mut std::ffi::c_void,
            buf: *mut u8,
            len: u32,
            flags: u32,
        ) -> i32;
    }
    let mut bytes = [0; 16];
    // BCRYPT_USE_SYSTEM_PREFERRED_RNG with a null provider and writable buffer.
    if unsafe { BCryptGenRandom(null_mut(), bytes.as_mut_ptr(), 16, 2) } < 0 {
        return Err(io::Error::other("Windows random source unavailable"));
    }
    Ok(bytes)
}

pub(super) fn checked(path: &Path, dir: bool) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || (dir && !meta.is_dir())
        || (!dir && !meta.is_file())
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

fn root(name: &str) -> io::Result<PathBuf> {
    if name.len() != 32 || !name.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let base = PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or(io::ErrorKind::NotFound)?);
    if !base.is_absolute() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    checked(&base, true)?;
    Ok(base.join(format!("Herdr-ConPTY-{name}")))
}

fn digest(dir: &Path, exe: &Path) -> io::Result<[u8; 32]> {
    checked(dir, true)?;
    for sub in DIRS {
        checked(&dir.join(sub), true)?;
    }
    let mut hash = Sha256::new();
    for filename in FILES {
        let path = if filename == FILES[0] {
            exe.to_owned()
        } else {
            dir.join(filename)
        };
        checked(&path, false)?;
        let mut input = File::open(path)?;
        hash.update(input.metadata()?.len().to_le_bytes());
        io::copy(&mut input, &mut hash)?;
    }
    Ok(hash.finalize().into())
}

fn remove_known(dir: &Path) {
    for filename in FILES {
        let _ = fs::remove_file(dir.join(filename));
    }
    for sub in DIRS.into_iter().rev() {
        let _ = fs::remove_dir(dir.join(sub));
    }
    let _ = fs::remove_dir(dir);
}

pub(super) fn cleanup(name: &str, expected: [u8; 32]) -> io::Result<()> {
    let dir = root(name)?;
    if digest(&dir, &dir.join(FILES[0]))? != expected {
        return Err(io::ErrorKind::InvalidData.into());
    }
    // OpenConsole may still be exiting after the host signalled. Never
    // remove any file until every image can be opened exclusively.
    use std::os::windows::fs::OpenOptionsExt;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while FILES.iter().any(|file| {
        File::options()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(dir.join(file))
            .is_err()
    }) {
        if std::time::Instant::now() >= deadline {
            return Err(io::Error::other("ConPTY image still referenced"));
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    remove_known(&dir);
    if dir.try_exists()? {
        return Err(io::Error::other("ConPTY image still in use"));
    }
    Ok(())
}

// Keep the backend stable for the server lifetime. Only a genuinely absent
// package selects direct PTYs. Inaccessible or partial packages must fail.
pub(super) fn bundle_present() -> bool {
    static PRESENT: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *PRESENT.get_or_init(|| {
        !std::env::current_exe()
            .and_then(|exe| fs::symlink_metadata(exe.with_file_name("conpty")))
            .is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
    })
}

pub(crate) fn require_bundle() -> io::Result<()> {
    let dir = std::env::current_exe()?.with_file_name("conpty");
    if !bundle_present() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Windows handoff requires the bundled ConPTY package",
        ));
    }
    validate_bundle(&dir).map_err(|error| {
        io::Error::other(format!(
            "invalid ConPTY package at {}: {error}",
            dir.display()
        ))
    })
}

fn validate_bundle(dir: &Path) -> io::Result<()> {
    use serde_json::{json, Value};
    let metadata: Value =
        serde_json::from_str(include_str!("../../../packaging/windows/conpty.json"))?;
    let mut hashes = serde_json::Map::new();
    checked(dir, true)?;
    for sub in ["x64", "arm64"] {
        checked(&dir.join(sub), true)?;
    }
    if fs::read_dir(dir)?.count() != 4
        || fs::read_dir(dir.join("x64"))?.count() != 1
        || fs::read_dir(dir.join("arm64"))?.count() != 1
    {
        return Err(io::Error::other("unexpected ConPTY bundle layout"));
    }
    let files = metadata["bundles"]["x86_64"]["files"]
        .as_array()
        .ok_or(io::ErrorKind::InvalidData)?;
    for item in files {
        let name = item["destination"]
            .as_str()
            .ok_or(io::ErrorKind::InvalidData)?;
        let path = dir.join(
            name.strip_prefix("conpty/")
                .ok_or(io::ErrorKind::InvalidData)?,
        );
        checked(&path, false)?;
        let mut hash = Sha256::new();
        io::copy(&mut File::open(path)?, &mut hash)?;
        if item["sha256"] != format!("{:x}", hash.finalize()) {
            return Err(io::Error::other(format!("checksum mismatch for {name}")));
        }
        hashes.insert(name.to_owned(), item["sha256"].clone());
    }
    let marker = dir.join("herdr-conpty.json");
    checked(&marker, false)?;
    let manifest: Value = serde_json::from_reader(File::open(marker)?)?;
    if manifest
        != json!({
            "schema_version": 1,
            "architecture": "x86_64",
            "package": metadata["package"]["id"],
            "version": metadata["package"]["version"],
            "files": hashes,
        })
    {
        return Err(io::Error::other("invalid herdr-conpty.json"));
    }
    Ok(())
}

pub(super) fn launch(name: &str, records: &Path) -> io::Result<(u32, [u8; 32])> {
    let exe = std::env::current_exe()?;
    let source = exe.parent().ok_or(io::ErrorKind::InvalidInput)?;
    require_bundle()?;
    let expected = digest(source, &exe)?;
    let dir = root(name)?;
    if dir
        .parent()
        .ok_or(io::ErrorKind::InvalidInput)?
        .canonicalize()?
        .starts_with(source.canonicalize()?)
    {
        return Err(io::Error::other(
            "ConPTY image would reside inside installation",
        ));
    }
    let stage = dir.with_extension("staging");
    windows::create_supervisor_dir(&stage)?;
    let publish = || -> io::Result<()> {
        for sub in DIRS {
            fs::create_dir(stage.join(sub))?;
        }
        for filename in FILES {
            let input = if filename == FILES[0] {
                exe.clone()
            } else {
                source.join(filename)
            };
            // Copy bytes only so the private destination ACL is inherited.
            let mut out = File::options()
                .write(true)
                .create_new(true)
                .open(stage.join(filename))?;
            io::copy(&mut File::open(input)?, &mut out)?;
            out.sync_all()?;
        }
        if digest(&stage, &stage.join(FILES[0]))? != expected {
            return Err(io::Error::other("ConPTY package changed during copy"));
        }
        fs::rename(&stage, &dir)
    };
    publish().inspect_err(|_| remove_known(&stage))?;
    let mut cmd = Command::new(dir.join(FILES[0]));
    cmd.arg(super::control::ENTRY)
        .arg(format!("{name}-{}", std::process::id()))
        .arg(records)
        .current_dir(&dir);
    let pid = windows::launch_server_daemon_command(&mut cmd)?;
    Ok((pid, expected))
}

// The only handle to this job belongs to the isolated host. When the host
// exits, even descendants that no longer have the console must be reaped.
pub(super) fn isolate(name: &str) -> io::Result<()> {
    let dir = root(name)?.canonicalize()?;
    if windows::current_process_is_in_job()?
        || std::env::current_exe()?.canonicalize()? != dir.join(FILES[0])
        || std::env::current_dir()?.canonicalize()? != dir
    {
        return Err(io::Error::other("ConPTY host is not isolated"));
    }
    let job = unsafe { CreateJobObjectW(null(), null()) };
    if job.is_null() {
        return Err(io::Error::last_os_error());
    }
    let job = unsafe { OwnedHandle::from_raw_handle(job) };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    if unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            std::ptr::from_ref(&limits).cast(),
            std::mem::size_of_val(&limits) as u32,
        ) == 0
            || AssignProcessToJobObject(job.as_raw_handle(), GetCurrentProcess()) == 0
    } {
        return Err(io::Error::last_os_error());
    }
    // Closing this handle kills the host itself. Let Windows close it on exit.
    std::mem::forget(job);
    Ok(())
}

pub(super) fn verify() -> io::Result<()> {
    let dir = std::env::current_dir()?.canonicalize()?;
    let mut buf = vec![0; 32768];
    let dll = widestring::U16CString::from_str("conpty.dll").map_err(io::Error::other)?;
    let module = unsafe { GetModuleHandleW(dll.as_ptr()) };
    if module.is_null() {
        return Err(io::Error::other("bundled ConPTY required"));
    }
    let n = unsafe { GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n == 0
        || n >= buf.len()
        || fs::canonicalize(String::from_utf16(&buf[..n]).map_err(io::Error::other)?)?
            != dir.join(FILES[1])
    {
        return Err(io::Error::other("unexpected ConPTY module"));
    }
    windows::verify_console_host(&dir.join(FILES[3]))
}

pub(super) fn pin(pid: u32, start: u64) -> io::Result<OwnedHandle> {
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    const SYNCHRONIZE: u32 = 0x00100000;
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE, 0, pid) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
    if windows::process_start_token(pid) != Some(start) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(handle)
}

pub(super) fn wait(process: &OwnedHandle) -> io::Result<()> {
    use windows_sys::Win32::{Foundation::WAIT_OBJECT_0, System::Threading::WaitForSingleObject};
    if unsafe { WaitForSingleObject(process.as_raw_handle(), 5000) } != WAIT_OBJECT_0 {
        return Err(io::Error::other("ConPTY host exit unconfirmed"));
    }
    Ok(())
}
