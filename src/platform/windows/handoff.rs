//! Windows fences for the local deferred-handoff coordinator.
use std::fs::File;
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::time::{Duration, Instant};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
};

// The original session manager is a critical process created by System
// once per kernel lifetime. Its creation timestamp stays fixed across clock
// corrections, sleep and logoff. Session-specific smss children have a
// different parent. Never substitute wall-clock BootTime, a user hive key,
// or a different source when the process snapshot is unavailable.
pub(crate) fn boot_id() -> io::Result<String> {
    use windows_sys::Wdk::System::SystemInformation::{
        NtQuerySystemInformation, SystemProcessInformation,
    };
    use windows_sys::Win32::Foundation::{STATUS_BUFFER_TOO_SMALL, STATUS_INFO_LENGTH_MISMATCH};

    static ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    if let Some(id) = ID.get() {
        return Ok(id.clone());
    }
    let mut size = 512 * 1024usize;
    while size <= 64 * 1024 * 1024 {
        let mut data = vec![0u64; size.div_ceil(8)];
        let mut returned = 0;
        // The system call writes at most size bytes into aligned storage.
        let status = unsafe {
            NtQuerySystemInformation(
                SystemProcessInformation,
                data.as_mut_ptr().cast(),
                size as u32,
                &mut returned,
            )
        };
        let used = returned as usize;
        if matches!(
            status,
            STATUS_INFO_LENGTH_MISMATCH | STATUS_BUFFER_TOO_SMALL
        ) {
            size = (size * 2).max(used);
            continue;
        }
        if status != 0 || used == 0 || used > size {
            return Err(io::Error::other(format!(
                "cannot establish Windows boot identity (SystemProcessInformation {status:#x})"
            )));
        }
        // Keep the buffer at its original address: ImageName is an absolute
        // pointer into this snapshot. Only examine the initialized prefix.
        let bytes = unsafe { std::slice::from_raw_parts(data.as_ptr().cast::<u8>(), used) };
        let (pid, created) = initial_session_manager(bytes)?;
        // Private UUIDv8 format. Preserve the complete PID and FILETIME.
        let id = format!(
            "{pid:08x}-{:04x}-8d01-8000-{:012x}",
            created >> 48,
            created & 0xffff_ffff_ffff
        );
        return Ok(ID.get_or_init(|| id).clone());
    }
    Err(io::Error::other("Windows boot identity snapshot too large"))
}

fn initial_session_manager(mut bytes: &[u8]) -> io::Result<(u32, u64)> {
    // x64 SYSTEM_PROCESS_INFORMATION prefix through SessionId. Keep the
    // kernel pointer as an integer and only use checked slices for names.
    #[repr(C)]
    struct Process {
        next: u32,
        _threads: u32,
        _accounting: [u64; 3],
        created: u64,
        _times: [u64; 2],
        name_bytes: u16,
        _name_capacity: u16,
        _padding: u32,
        name: usize,
        _priority: i32,
        _reserved: u32,
        pid: usize,
        parent: usize,
        _handles: u32,
        session: u32,
    }
    let invalid = || io::Error::other("ambiguous Windows session manager identity");
    let mut found = None;
    loop {
        if bytes.len() < size_of::<Process>() {
            return Err(invalid());
        }
        // The prefix contains only integers, and the length was checked.
        let p = unsafe { bytes.as_ptr().cast::<Process>().read_unaligned() };
        let end = if p.next == 0 {
            bytes.len()
        } else {
            p.next as usize
        };
        if end < size_of::<Process>() || end > bytes.len() {
            return Err(invalid());
        }
        if p.parent == 4 && p.session == 0 && p.name_bytes == 16 {
            let offset = p
                .name
                .checked_sub(bytes.as_ptr() as usize)
                .ok_or_else(invalid)?;
            let name = bytes[..end]
                .get(offset..)
                .and_then(|s| s.get(..16))
                .ok_or_else(invalid)?;
            if name.eq_ignore_ascii_case(b"s\0m\0s\0s\0.\0e\0x\0e\0") {
                let pid = u32::try_from(p.pid).map_err(|_| invalid())?;
                if pid <= 4 || p.created == 0 || found.is_some() {
                    return Err(invalid());
                }
                found = Some((pid, p.created));
            }
        }
        if p.next == 0 {
            return found.ok_or_else(invalid);
        }
        bytes = &bytes[end..];
    }
}

// Old records used SystemBootEnvironmentInformation. Some VMs repeat it
// across restarts. A match cannot prove a restart, so retain same-boot
// ownership checks instead of invalidating old tickets on an upgrade.
pub(crate) fn read_boot<'de, D: serde::Deserializer<'de>>(input: D) -> Result<String, D::Error> {
    use serde::{de::Error, Deserialize};
    let mut id = String::deserialize(input)?;
    id.make_ascii_lowercase();
    if id.get(14..23) == Some("8d01-8000") {
        return Ok(id);
    }
    if id == legacy_guid().map_err(D::Error::custom)? {
        return boot_id().map_err(D::Error::custom);
    }
    Ok(id)
}

fn legacy_guid() -> io::Result<String> {
    use windows_sys::Wdk::System::SystemInformation::NtQuerySystemInformation;
    let mut data = [0u64; 4];
    let mut returned = 0;
    let status = unsafe {
        NtQuerySystemInformation(
            90,
            data.as_mut_ptr().cast(),
            std::mem::size_of_val(&data) as u32,
            &mut returned,
        )
    };
    if status < 0 || returned < 16 || data[..2] == [0, 0] {
        return Err(io::Error::other("Windows boot identity unavailable"));
    }
    let guid = format!("{:016x}{:016x}", data[0], data[1]);
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &guid[..8],
        &guid[8..12],
        &guid[12..16],
        &guid[16..20],
        &guid[20..]
    ))
}

pub(crate) fn lock_file(dir: &Path) -> io::Result<File> {
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ADD_FILE, FILE_FLAG_BACKUP_SEMANTICS, FILE_LIST_DIRECTORY, FILE_SHARE_DELETE,
    };
    // Check effective access under the current user, without modifying the
    // ACL or assuming that another logon session has the same permissions.
    File::options()
        .access_mode(FILE_LIST_DIRECTORY | FILE_ADD_FILE)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(dir)
        .map_err(|e| {
            io::Error::new(
                e.kind(),
                format!(
                    "handoff state directory {} (list/create): {e}",
                    dir.display()
                ),
            )
        })?;
    let file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(dir.join("coordinator.lock"))
        .map_err(|e| {
            io::Error::new(
                e.kind(),
                format!("open coordinator.lock in {}: {e}", dir.display()),
            )
        })?;
    if !file.metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(file)
}

// Live upgrades can come from a different installation. Pin the observed
// image for this transaction only. Never launch this process-supplied path.
pub(crate) fn pin_live_source(pid: u32) -> io::Result<File> {
    let process = super::ProcessHandle::open(pid, super::PROCESS_QUERY_LIMITED_INFORMATION)
        .ok_or_else(io::Error::last_os_error)?;
    if super::process_user_sid(process.0)? != super::current_user_sid()? {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let image = super::process_executable_path(process.0)
        .ok_or_else(|| io::Error::other("cannot verify live server image"))?;
    File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(image)
}

// Only the coordinator's own executable is trusted for rollback. Its live
// image mapping also keeps this file in place until the command returns.
pub(crate) fn reserve_source(pid: u32) -> io::Result<File> {
    crate::platform::pty_supervisor::require_bundle()?;
    let process = super::ProcessHandle::open(pid, super::PROCESS_QUERY_LIMITED_INFORMATION)
        .ok_or_else(io::Error::last_os_error)?;
    let image = super::process_executable_path(process.0)
        .ok_or_else(|| io::Error::other("cannot verify handoff server image"))?;
    let exe = std::env::current_exe()?;
    if std::fs::canonicalize(image)? != exe.canonicalize()? {
        return Err(io::Error::other(
            "run handoff from the running server installation",
        ));
    }
    File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(exe)
}

// The handoff CLI itself maps the executable and holds rollback handles.
// Check file users across logon sessions, without filtering by user or name.
fn check_exe_users(exe: &File) -> io::Result<()> {
    use windows_sys::Wdk::Storage::FileSystem::{
        FileProcessIdsUsingFileInformation, NtQueryInformationFile,
    };
    use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;

    // FILE_PROCESS_IDS_USING_FILE_INFORMATION has a ULONG count followed
    // by a pointer-aligned array of ULONG_PTR process IDs.
    #[repr(C)]
    struct Users {
        count: u32,
        pids: [usize; 512],
    }
    let mut result = Users {
        count: 0,
        pids: [0; 512],
    };
    let mut iosb = IO_STATUS_BLOCK::default();
    let capacity = std::mem::size_of_val(&result);
    // Synchronous file handle. Both aligned outputs remain live for the call.
    let status = unsafe {
        NtQueryInformationFile(
            exe.as_raw_handle(),
            &mut iosb,
            std::ptr::from_mut(&mut result).cast(),
            capacity as u32,
            FileProcessIdsUsingFileInformation,
        )
    };
    if status != 0 {
        return Err(io::Error::other(format!(
            "NtQueryInformationFile(FileProcessIdsUsingFileInformation) NTSTATUS {status:#x}"
        )));
    }
    let count = result.count as usize;
    if count == 0
        || count > result.pids.len()
        || iosb.Information > capacity
        || iosb.Information < std::mem::offset_of!(Users, pids) + count * size_of::<usize>()
    {
        return Err(io::Error::other(format!(
            "incomplete executable user list (count {count}, bytes {})",
            iosb.Information
        )));
    }
    for &pid in &result.pids[..count] {
        if pid != std::process::id() as usize {
            return Err(io::Error::other(format!("executable held by PID {pid}")));
        }
    }
    Ok(())
}

// An image section can outlive its original file handle. Cross-check the
// system process snapshot as well, including other logons of this account.
// Private hosts share the filename but run from a different installation.
fn check_running_images(exe: &Path, file: &File) -> io::Result<()> {
    use crate::platform::workspace_files::upload::identity;
    use windows_sys::Win32::{
        Foundation::{ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE},
        System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
            TH32CS_SNAPPROCESS,
        },
    };

    let installed = identity(file)?;
    let name = exe
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or(io::ErrorKind::InvalidData)?;
    // A second link can have a different process basename.
    if super::config_file_link_count(exe)? != 1 {
        return Err(io::Error::other(
            "cannot rule out executable hard-link aliases",
        ));
    }
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let snapshot = super::ProcessHandle(snapshot);
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // The snapshot stays open through the final ERROR_NO_MORE_FILES.
    let mut found_self = false;
    let mut valid = unsafe { Process32FirstW(snapshot.0, &mut entry) };
    while valid != 0 {
        let pid = entry.th32ProcessID;
        if super::nul_terminated_utf16_to_string(&entry.szExeFile).eq_ignore_ascii_case(name) {
            let process = super::ProcessHandle::open(pid, super::PROCESS_QUERY_LIMITED_INFORMATION)
                .ok_or_else(|| {
                    io::Error::other(format!(
                        "cannot inspect {name} PID {pid}: {}",
                        io::Error::last_os_error()
                    ))
                })?;
            let image = super::process_executable_path(process.0)
                .ok_or_else(|| io::Error::other(format!("unknown image for PID {pid}")))?;
            let candidate = File::open(&image)
                .map_err(|e| io::Error::other(format!("open image {image} for PID {pid}: {e}")))?;
            if identity(&candidate)? == installed {
                if pid != std::process::id() {
                    return Err(io::Error::other(format!(
                        "installed executable running as PID {pid}"
                    )));
                }
                found_self = true;
            }
        }
        valid = unsafe { Process32NextW(snapshot.0, &mut entry) };
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() != Some(ERROR_NO_MORE_FILES as i32) {
        return Err(error);
    }
    if !found_self {
        return Err(io::Error::other(
            "coordinator missing from process snapshot",
        ));
    }
    Ok(())
}

fn restart_manager(paths: &[std::path::PathBuf]) -> io::Result<()> {
    use windows_sys::Win32::System::RestartManager::*;
    struct Session(u32);
    impl Drop for Session {
        fn drop(&mut self) {
            unsafe { RmEndSession(self.0) };
        }
    }
    fn check(step: &str, code: u32) -> io::Result<()> {
        if code == 0 {
            return Ok(());
        }
        let error = io::Error::from_raw_os_error(code as i32);
        Err(io::Error::new(error.kind(), format!("{step}: {error}")))
    }

    let names = paths
        .iter()
        .map(|path| widestring::U16CString::from_os_str(path).map_err(io::Error::other))
        .collect::<io::Result<Vec<_>>>()?;
    let pointers = names.iter().map(|s| s.as_ptr()).collect::<Vec<_>>();
    let mut session = 0;
    let mut key = [0; CCH_RM_SESSION_KEY as usize + 1];
    // Only query resources. No shutdown, restart, or privilege changes.
    check("RmStartSession", unsafe {
        RmStartSession(&mut session, 0, key.as_mut_ptr())
    })?;
    let session = Session(session);
    check("RmRegisterResources", unsafe {
        RmRegisterResources(
            session.0,
            pointers.len() as u32,
            pointers.as_ptr(),
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
        )
    })?;
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut apps = vec![RM_PROCESS_INFO::default(); 256];
    let mut saw_blocker = false;
    loop {
        let mut needed = 0;
        let mut count = apps.len() as u32;
        let mut reasons = 0;
        check("RmGetList", unsafe {
            RmGetList(
                session.0,
                &mut needed,
                &mut count,
                apps.as_mut_ptr(),
                &mut reasons,
            )
        })
        .map_err(|error| {
            if saw_blocker {
                io::Error::other(format!("could not recheck reported blockers: {error}"))
            } else {
                error
            }
        })?;
        let users = apps
            .get(..count as usize)
            .ok_or_else(|| io::Error::other("RmGetList returned an invalid count"))?;
        if needed > count {
            return Err(io::Error::other(
                "RmGetList returned a partial process list",
            ));
        }
        let blockers = users
            .iter()
            .filter(|app| app.Process.dwProcessId != std::process::id())
            .map(|app| (app.Process.dwProcessId, app.TSSessionId))
            .collect::<Vec<_>>();
        if reasons & !(RmRebootReasonDetectedSelf as u32) == 0 && blockers.is_empty() {
            return Ok(());
        }
        saw_blocker = true;
        if Instant::now() >= deadline {
            return Err(io::Error::other(format!(
                "RmGetList reports blockers (PID, session) {blockers:?}, reboot reasons {reasons:#x}"
            )));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

pub(crate) fn verify_installation_released() -> io::Result<()> {
    crate::platform::pty_supervisor::require_bundle()
        .map_err(|e| io::Error::other(format!("verify installed ConPTY package: {e}")))?;
    let exe = std::env::current_exe()?;
    let root = exe.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let paths = [
        exe.clone(),
        root.join(r"conpty\conpty.dll"),
        root.join(r"conpty\herdr-conpty.json"),
        root.join(r"conpty\x64\OpenConsole.exe"),
        root.join(r"conpty\arm64\OpenConsole.exe"),
    ];
    let denied = match restart_manager(&paths) {
        Ok(()) => None,
        Err(err) if err.kind() == io::ErrorKind::PermissionDenied => Some(err),
        Err(err) => return Err(err),
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let result = (|| -> io::Result<()> {
            // Require simultaneous exclusive overwrite access to all four
            // payload files. OPEN_EXISTING never truncates or changes them.
            let mut guards = Vec::new();
            for path in &paths[1..] {
                let file = File::options()
                    .read(true)
                    .write(true)
                    .share_mode(0)
                    .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                    .open(path)
                    .map_err(|e| {
                        io::Error::other(format!(
                            "exclusive read/write open {}: {e}",
                            path.display()
                        ))
                    })?;
                if !file.metadata()?.is_file() {
                    return Err(io::Error::other(format!(
                        "invalid payload {}",
                        path.display()
                    )));
                }
                guards.push(file);
            }
            if denied.is_some() {
                let file = File::open(&exe).map_err(|e| {
                    io::Error::other(format!("open executable {}: {e}", exe.display()))
                })?;
                check_exe_users(&file)?;
                check_running_images(&exe, &file)
                    .map_err(|e| io::Error::other(format!("process image snapshot: {e}")))?;
            }
            Ok(())
        })();
        match result {
            Ok(()) => {
                if let Some(err) = denied {
                    eprintln!(
                        "{err}. Verified {} using file users and exclusive ConPTY opens.",
                        exe.display()
                    );
                }
                return Ok(());
            }
            Err(err) if Instant::now() >= deadline => {
                return Err(match denied {
                    Some(reason) => io::Error::other(format!(
                        "{reason}. Independent installation check for {} failed: {err}",
                        exe.display()
                    )),
                    None => err,
                });
            }
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
}

pub(crate) fn check_directory(path: &Path) -> io::Result<()> {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    let metadata = std::fs::symlink_metadata(path).map_err(|e| {
        io::Error::new(
            e.kind(),
            format!("inspect state directory {}: {e}", path.display()),
        )
    })?;
    if !path.is_absolute()
        || !metadata.is_dir()
        || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}
