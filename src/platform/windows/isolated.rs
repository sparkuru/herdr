//! Shared primitives for independent, per-user background processes.
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use windows_sys::Win32::System::{
    JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    },
    Threading::GetCurrentProcess,
};

pub(in crate::platform) fn random() -> io::Result<[u8; 16]> {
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

// Assign the isolated manager itself, so even a crash during child spawn
// cannot leave a descendant outside the job.
pub(in crate::platform) fn own_children() -> io::Result<()> {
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
