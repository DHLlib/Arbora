//! One local, message-mode endpoint per live Project. The single allowed
//! message is a relative directory (empty for root), never an IPC command.
use crate::disk::safe;
use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::Arc,
    thread,
};
use windows_sys::Win32::{
    Foundation::*,
    Security::*,
    Storage::FileSystem::*,
    System::{Pipes::*, Threading::*, IO::*},
    UI::WindowsAndMessaging::AllowSetForegroundWindow,
};

const MAX: usize = 3 * 32768;
const TIMEOUT: u32 = 1500;

fn address(identity: &str) -> Vec<u16> {
    format!(r"\\.\pipe\FileMind.Focus.v1.{identity}")
        .encode_utf16()
        .chain(Some(0))
        .collect()
}

fn decode(data: &[u8]) -> Option<PathBuf> {
    let text = std::str::from_utf8(data.strip_prefix(b"L")?).ok()?;
    if !text.is_empty() {
        for component in text.split(['\\', '/']) {
            safe(component).ok()?;
        }
    }
    Some(PathBuf::from(text))
}

// Check the OS-reported peer on both ends. A different logon cannot spoof
// a server to collect folder names. Do not bridge elevation/sandbox levels.
fn context(process: HANDLE) -> Option<(i32, u32, u32)> {
    #[repr(C)]
    struct Label {
        value: TOKEN_MANDATORY_LABEL,
        sid: [u8; SECURITY_MAX_SID_SIZE as usize],
    }
    unsafe {
        let mut token = null_mut();
        if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let token = OwnedHandle::from_raw_handle(token);
        let mut stats = TOKEN_STATISTICS::default();
        let mut label = std::mem::MaybeUninit::<Label>::uninit();
        let mut len = 0;
        if GetTokenInformation(
            token.as_raw_handle(),
            TokenStatistics,
            (&mut stats as *mut TOKEN_STATISTICS).cast(),
            size_of::<TOKEN_STATISTICS>() as u32,
            &mut len,
        ) == 0
            || GetTokenInformation(
                token.as_raw_handle(),
                TokenIntegrityLevel,
                label.as_mut_ptr().cast(),
                size_of::<Label>() as u32,
                &mut len,
            ) == 0
        {
            return None;
        }
        let sid = (*label.as_ptr()).value.Label.Sid;
        if sid.is_null() || *GetSidSubAuthorityCount(sid) != 1 {
            return None;
        }
        let id = stats.AuthenticationId;
        Some((id.HighPart, id.LowPart, *GetSidSubAuthority(sid, 0)))
    }
}

fn peer(handle: HANDLE, server: bool) -> Option<u32> {
    unsafe {
        let mut pid = 0;
        let ok = if server {
            GetNamedPipeClientProcessId(handle, &mut pid)
        } else {
            GetNamedPipeServerProcessId(handle, &mut pid)
        };
        if ok == 0 {
            return None;
        }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let process = OwnedHandle::from_raw_handle(process);
        (context(process.as_raw_handle())? == context(GetCurrentProcess())?).then_some(pid)
    }
}

fn event() -> io::Result<OwnedHandle> {
    let raw = unsafe { CreateEventW(null(), 1, 0, null()) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
}

struct Channel {
    file: OwnedHandle,
    stop: Option<Arc<OwnedHandle>>,
}

impl Channel {
    fn handle(&self) -> HANDLE {
        self.file.as_raw_handle()
    }

    // Idle servers sleep on ConnectNamedPipe and the stop event. Once connected,
    // each operation has a deadline, including against a stalled peer.
    fn perform(
        &self,
        connect: bool,
        start: impl FnOnce(HANDLE, *mut OVERLAPPED) -> i32,
    ) -> Option<usize> {
        let done = event().ok()?;
        let mut op = OVERLAPPED {
            hEvent: done.as_raw_handle(),
            ..Default::default()
        };
        let file = self.handle();
        let mut count = 0;
        unsafe {
            if start(file, &mut op) == 0 {
                match GetLastError() {
                    ERROR_PIPE_CONNECTED if connect => return Some(0),
                    ERROR_IO_PENDING => {}
                    _ => return None,
                }
                let mut events = [done.as_raw_handle(), null_mut()];
                let n = if let Some(stop) = &self.stop {
                    events[1] = stop.as_raw_handle();
                    2
                } else {
                    1
                };
                let timeout = if connect { INFINITE } else { TIMEOUT };
                if WaitForMultipleObjects(n, events.as_ptr(), 0, timeout) != WAIT_OBJECT_0 {
                    // Cancellation is asynchronous. Drain it before dropping
                    // the borrowed buffer, event, or stack OVERLAPPED.
                    CancelIoEx(file, &op);
                    GetOverlappedResult(file, &op, &mut count, 1);
                    return None;
                }
            }
            (GetOverlappedResult(file, &op, &mut count, 1) != 0).then_some(count as usize)
        }
    }

    fn read(&self, buf: &mut [u8]) -> Option<usize> {
        self.perform(false, |h, op| unsafe {
            ReadFile(h, buf.as_mut_ptr(), buf.len() as u32, null_mut(), op)
        })
    }

    fn write(&self, bytes: &[u8]) -> bool {
        self.perform(false, |h, op| unsafe {
            WriteFile(h, bytes.as_ptr(), bytes.len() as u32, null_mut(), op)
        }) == Some(bytes.len())
    }
}

pub(super) fn send(identity: &str, relative: &Path) -> bool {
    let Some(text) = relative.to_str() else {
        return false;
    };
    let message = format!("L{text}");
    if message.len() > MAX || decode(message.as_bytes()).is_none() {
        return false;
    }
    let name = address(identity);
    let raw = unsafe {
        CreateFileW(
            name.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            0,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
            null_mut(),
        )
    };
    if raw == INVALID_HANDLE_VALUE {
        return false;
    }
    let pipe = Channel {
        file: unsafe { OwnedHandle::from_raw_handle(raw) },
        stop: None,
    };
    let Some(pid) = peer(raw, false) else {
        return false;
    };
    unsafe {
        AllowSetForegroundWindow(pid);
    }
    let mut reply = [0];
    pipe.write(message.as_bytes()) && pipe.read(&mut reply) == Some(1) && reply == [1]
}

pub(super) struct Listener {
    stop: Arc<OwnedHandle>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Listener {
    pub(super) fn new(
        identity: &str,
        receive: impl Fn(PathBuf) -> bool + Send + 'static,
    ) -> io::Result<Self> {
        let stop = Arc::new(event()?);
        let raw = unsafe {
            CreateNamedPipeW(
                address(identity).as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                1,
                MAX as u32,
                TIMEOUT,
                null(),
            )
        };
        if raw == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let pipe = Channel {
            file: unsafe { OwnedHandle::from_raw_handle(raw) },
            stop: Some(stop.clone()),
        };
        let worker = thread::Builder::new()
            .name("folder-focus".into())
            .spawn(move || {
                let mut data = vec![0; MAX];
                while unsafe { WaitForSingleObject(pipe.stop.as_ref().unwrap().as_raw_handle(), 0) }
                    == WAIT_TIMEOUT
                {
                    let connected = pipe.perform(true, |h, op| unsafe { ConnectNamedPipe(h, op) });
                    if connected.is_some() && peer(pipe.handle(), true).is_some() {
                        if let Some(path) = pipe.read(&mut data).and_then(|n| decode(&data[..n])) {
                            if pipe.write(&[u8::from(receive(path))]) {
                                // Disconnect discards unread bytes. Wait for the
                                // client's close before reusing this instance.
                                pipe.read(&mut [0]);
                            }
                        }
                    }
                    unsafe {
                        DisconnectNamedPipe(pipe.handle());
                    }
                }
            })?;
        Ok(Self {
            stop,
            worker: Some(worker),
        })
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        unsafe {
            SetEvent(self.stop.as_raw_handle());
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_relative_directory_components_are_allowed() {
        assert_eq!(decode(b"L"), Some(PathBuf::new()));
        for bad in [
            "",
            "open",
            "L..",
            "L.\\x",
            "L\\x",
            "LC:drive",
            "L//server",
            "Lchild/../escape",
            "Lchild\\.filemind-recycle",
            "Labc\0def",
            "Lfoo:bar",
        ] {
            assert!(decode(bad.as_bytes()).is_none(), "{bad:?}");
        }
        assert!(decode(&[b'L', 0xff]).is_none());
    }

    #[test]
    fn scoped_listener_acknowledges_delivery_and_releases_endpoint() {
        let identity = crate::disk::id();
        let (tx, rx) = std::sync::mpsc::channel();
        let listener = Listener::new(&identity, move |p| tx.send(p).is_ok()).unwrap();
        assert!(Listener::new(&identity, |_| true).is_err());
        let child = Path::new(r"目录\A B");
        assert!(!send(&crate::disk::id(), child));
        assert!(send(&identity, child));
        assert_eq!(rx.try_recv().unwrap(), child);
        drop(listener);
        assert!(!send(&identity, child));
        let _next = Listener::new(&identity, |_| true).unwrap();
        assert!(send(&identity, Path::new("")));
    }

    #[test]
    fn separate_process_can_request_project_focus() {
        const TEST_ADDRESS: &str = "FILEMIND_TEST_FOCUS_ENDPOINT";
        let child = Path::new(r"资料\子目录");
        if let Ok(identity) = std::env::var(TEST_ADDRESS) {
            assert!(send(&identity, child));
            return;
        }
        let identity = crate::disk::id();
        let (tx, rx) = std::sync::mpsc::channel();
        let _listener = Listener::new(&identity, move |p| tx.send(p).is_ok()).unwrap();
        let (_, module) = module_path!().split_once("::").unwrap();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("--exact")
            .arg(format!(
                "{module}::separate_process_can_request_project_focus"
            ))
            .env(TEST_ADDRESS, identity)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        assert_eq!(rx.try_recv().unwrap(), child);
    }

    #[test]
    fn shutdown_interrupts_idle_connect_and_stalled_read() {
        let identity = crate::disk::id();
        let listener = Listener::new(&identity, |_| false).unwrap();
        drop(listener);
        let listener = Listener::new(&identity, |_| false).unwrap();
        let raw = unsafe {
            CreateFileW(
                address(&identity).as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                0,
                null(),
                OPEN_EXISTING,
                SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                null_mut(),
            )
        };
        assert_ne!(raw, INVALID_HANDLE_VALUE);
        let client = unsafe { OwnedHandle::from_raw_handle(raw) };
        thread::sleep(std::time::Duration::from_millis(30));
        let start = std::time::Instant::now();
        drop(listener);
        assert!(start.elapsed().as_millis() < TIMEOUT as u128);
        drop(client);
        let _reopened = Listener::new(&identity, |_| true).unwrap();
    }
}
