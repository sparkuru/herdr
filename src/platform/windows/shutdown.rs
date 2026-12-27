//! Windows sends session notifications to top-level windows, including
//! hidden ones. A message-only window would miss these broadcasts.
use crate::platform::{HostShutdownIntent, HostShutdownIntentCell};
use std::cell::OnceCell;
use std::io;
use std::ptr::{null, null_mut};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc, Mutex,
};
use std::time::Duration;
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    System::{
        Console::{
            SetConsoleCtrlHandler, CTRL_CLOSE_EVENT, CTRL_LOGOFF_EVENT, CTRL_SHUTDOWN_EVENT,
        },
        LibraryLoader::GetModuleHandleW,
        SystemInformation::GetTickCount64,
        Threading::GetCurrentThreadId,
    },
    UI::WindowsAndMessaging::*,
};

struct EndSession {
    requested: Arc<AtomicBool>,
    wake: Box<dyn Fn() + Send + Sync>,
    finished: AtomicBool,
}

impl EndSession {
    fn confirm(&self) {
        if !self.requested.swap(true, Ordering::AcqRel) {
            (self.wake)();
        }
        // Returning from either callback can terminate the process. Bound
        // the wait even if the server cannot complete its shutdown save.
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while !self.finished.load(Ordering::Acquire) && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

struct Listener {
    intent: HostShutdownIntentCell,
    end: Arc<EndSession>,
}

static CONSOLE: Mutex<Option<Arc<EndSession>>> = Mutex::new(None);

// Registered after ctrlc, so Windows calls us first. A closing console can
// accompany session teardown on SSH. It is not an explicit user stop.
// Ctrl+C and Break still reach the ordinary interrupt handler.
unsafe extern "system" fn console_control(event: u32) -> i32 {
    if !matches!(
        event,
        CTRL_LOGOFF_EVENT | CTRL_SHUTDOWN_EVENT | CTRL_CLOSE_EVENT
    ) {
        return 0;
    }
    let end = CONSOLE.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some(end) = end {
        end.confirm();
        return 1;
    }
    0
}

thread_local! {
    static LISTENER: OnceCell<Listener> = const { OnceCell::new() };
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // Restart Manager closing an application for servicing is not logoff.
    if matches!(message, WM_QUERYENDSESSION | WM_ENDSESSION)
        && lparam as u32 & ENDSESSION_CLOSEAPP == 0
    {
        return LISTENER.with(|slot| {
            let Some(listener) = slot.get() else { return 1 };
            if message == WM_QUERYENDSESSION {
                listener.intent.set(Some(HostShutdownIntent {
                    announced_at_ns: unsafe { GetTickCount64() }.saturating_mul(1_000_000),
                }));
                return 1;
            }
            listener.intent.set(None);
            if wparam != 0 {
                listener.end.confirm();
            }
            0
        });
    }
    // Forward all unrelated messages with the original callback parameters.
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

fn create_window() -> io::Result<HWND> {
    let class = windows_sys::w!("HerdrSessionEnd");
    // The class name is static and the callback lives for the process lifetime.
    let instance = unsafe { GetModuleHandleW(null()) };
    if instance.is_null() {
        return Err(io::Error::last_os_error());
    }
    let descriptor = WNDCLASSW {
        lpfnWndProc: Some(window_proc),
        hInstance: instance,
        lpszClassName: class,
        ..Default::default()
    };
    if unsafe { RegisterClassW(&descriptor) } == 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(1410) {
            return Err(error);
        }
    }
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class,
            class,
            0,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            instance,
            null(),
        )
    };
    if hwnd.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(hwnd)
}

struct Registration {
    thread: Option<u32>,
    console: bool,
    end: Arc<EndSession>,
}

impl Drop for Registration {
    fn drop(&mut self) {
        self.end.finished.store(true, Ordering::Release);
        if self.console {
            unsafe { SetConsoleCtrlHandler(Some(console_control), 0) };
            CONSOLE.lock().unwrap_or_else(|e| e.into_inner()).take();
        }
        if let Some(thread) = self.thread {
            // The listener owns its window and destroys it on its own thread.
            unsafe { PostThreadMessageW(thread, WM_QUIT, 0, 0) };
        }
    }
}

fn start(listener: Listener) -> io::Result<u32> {
    let (tx, rx) = mpsc::channel();
    crate::thread_spawn::spawn_named("herdr-session-end", move || {
        LISTENER.with(|slot| {
            let _ = slot.set(listener);
        });
        let hwnd = match create_window() {
            Ok(hwnd) => hwnd,
            Err(error) => {
                let _ = tx.send(Err(error));
                return;
            }
        };
        // The queue exists once CreateWindowExW returns. Dispatch only on
        // this thread, keeping the callback's thread-local state valid.
        if tx.send(Ok(unsafe { GetCurrentThreadId() })).is_ok() {
            let mut msg = MSG::default();
            while unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } > 0 {
                unsafe { DispatchMessageW(&msg) };
            }
        }
        unsafe { DestroyWindow(hwnd) };
    })?;
    rx.recv().map_err(io::Error::other)?
}

pub(crate) fn monitor_host_shutdown(
    requested: Arc<AtomicBool>,
    intent: HostShutdownIntentCell,
    wake: impl Fn() + Send + Sync + 'static,
) -> Option<tokio::task::JoinHandle<()>> {
    let end = Arc::new(EndSession {
        requested,
        wake: Box::new(wake),
        finished: AtomicBool::new(false),
    });
    *CONSOLE.lock().unwrap_or_else(|e| e.into_inner()) = Some(end.clone());
    // The static callback clones its registration before signaling shutdown.
    let console = unsafe { SetConsoleCtrlHandler(Some(console_control), 1) } != 0;
    if !console {
        let error = io::Error::last_os_error();
        CONSOLE.lock().unwrap_or_else(|e| e.into_inner()).take();
        tracing::warn!(%error, "Windows console shutdown notifications unavailable");
    }
    let thread = start(Listener {
        intent,
        end: end.clone(),
    })
    .inspect_err(|error| tracing::warn!(%error, "Windows session notifications unavailable"))
    .ok();
    let registration = Registration {
        thread,
        console,
        end,
    };
    Some(tokio::spawn(async move {
        let _registration = registration;
        std::future::pending::<()>().await;
    }))
}
