//! Start outside the launcher's console and Job, before any child code runs.
use super::{current_process_is_in_job, effective_command_environment, windows_command_line};
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::process::Command;
use std::ptr::{null, null_mut};
use widestring::U16CString;
use windows_sys::Win32::{
    Foundation::HANDLE,
    System::{
        JobObjects::IsProcessInJob,
        Threading::{
            CreateProcessW, ResumeThread, TerminateProcess, CREATE_BREAKAWAY_FROM_JOB,
            CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, DETACHED_PROCESS, PROCESS_INFORMATION,
            PROCESS_TERMINATE, STARTUPINFOW,
        },
    },
};

fn independent(process: HANDLE) -> io::Result<bool> {
    let mut member = 0;
    // The caller holds a process handle with query access.
    if unsafe { IsProcessInJob(process, null_mut(), &mut member) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(member == 0)
}

pub(super) fn resume_wmi(pid: u32) -> io::Result<u32> {
    let access = super::PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE;
    let process = super::ProcessHandle::open(pid, access).ok_or_else(io::Error::last_os_error)?;
    let result = independent(process.0).and_then(|detached| {
        if !detached {
            return Err(io::Error::other("WMI child still belongs to a Job"));
        }
        super::resume_suspended_process(Some(pid))
    });
    // The provider created this child suspended. Do not leave a failed
    // launch running or holding an installation image open.
    if let Err(error) = result {
        unsafe { TerminateProcess(process.0, 1) };
        return Err(error);
    }
    Ok(pid)
}

pub(super) fn launch(command: &Command) -> io::Result<u32> {
    let in_job = current_process_is_in_job()?;
    let mut flags = DETACHED_PROCESS | CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT;
    if in_job {
        flags |= CREATE_BREAKAWAY_FROM_JOB;
    }
    let exe = U16CString::from_os_str(command.get_program()).map_err(io::Error::other)?;
    let mut line = U16CString::from_str(windows_command_line(command)?)
        .map_err(io::Error::other)?
        .into_vec_with_nul();
    let cwd = command
        .get_current_dir()
        .map(U16CString::from_os_str)
        .transpose()
        .map_err(io::Error::other)?;
    let mut env = Vec::new();
    for entry in effective_command_environment(command)? {
        let entry = U16CString::from_str(entry).map_err(io::Error::other)?;
        env.extend_from_slice(entry.as_slice_with_nul());
    }
    env.push(0);
    if env.len() == 1 {
        env.push(0);
    }

    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut child = PROCESS_INFORMATION::default();
    // All buffers outlive the call. No inherited handles, including stdio.
    if unsafe {
        CreateProcessW(
            exe.as_ptr(),
            line.as_mut_ptr(),
            null(),
            null(),
            0,
            flags,
            env.as_ptr().cast(),
            cwd.as_ref().map_or(null(), |p| p.as_ptr()),
            &startup,
            &mut child,
        )
    } == 0
    {
        let error = io::Error::last_os_error();
        if in_job && error.kind() == io::ErrorKind::PermissionDenied {
            return super::launch_server_daemon_with_wmi(command);
        }
        return Err(error);
    }
    // CreateProcessW returned two uniquely owned handles. A nested Job may
    // allow a partial breakaway. Never run an unverified child.
    let process = unsafe { OwnedHandle::from_raw_handle(child.hProcess) };
    let thread = unsafe { OwnedHandle::from_raw_handle(child.hThread) };
    let result = independent(process.as_raw_handle());
    if matches!(result, Ok(true)) {
        if unsafe { ResumeThread(thread.as_raw_handle()) } == 1 {
            return Ok(child.dwProcessId);
        }
        let error = io::Error::last_os_error();
        unsafe { TerminateProcess(process.as_raw_handle(), 1) };
        return Err(error);
    }
    if unsafe { TerminateProcess(process.as_raw_handle(), 1) } == 0 {
        return Err(io::Error::last_os_error());
    }
    result?;
    if in_job {
        return super::launch_server_daemon_with_wmi(command);
    }
    Err(io::Error::other("child unexpectedly belongs to a Job"))
}
