use lumina_common::ipc::{IpcCommand, RuntimeTelemetry, IPC_PIPE_NAME};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use windows::core::HSTRING;
use windows::Win32::Foundation::{CloseHandle, ERROR_PIPE_CONNECTED, INVALID_HANDLE_VALUE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FlushFileBuffers, ReadFile, WriteFile, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
    FILE_SHARE_NONE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_MESSAGE,
    PIPE_TYPE_MESSAGE, PIPE_WAIT,
};

pub struct IpcServer {
    running: Arc<AtomicBool>,
    commands: Arc<Mutex<VecDeque<IpcCommand>>>,
    worker: Option<JoinHandle<()>>,
}

impl IpcServer {
    pub fn start(telemetry: Arc<Mutex<RuntimeTelemetry>>) -> Self {
        let running = Arc::new(AtomicBool::new(true));
        let commands = Arc::new(Mutex::new(VecDeque::new()));

        let r = Arc::clone(&running);
        let q = Arc::clone(&commands);
        let worker = thread::spawn(move || {
            let pipe_name = HSTRING::from(IPC_PIPE_NAME);
            while r.load(Ordering::SeqCst) {
                unsafe {
                    let pipe = CreateNamedPipeW(
                        &pipe_name,
                        PIPE_ACCESS_DUPLEX,
                        PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT,
                        4,
                        4096,
                        4096,
                        0,
                        None,
                    );
                    if pipe == INVALID_HANDLE_VALUE {
                        thread::sleep(Duration::from_millis(50));
                        continue;
                    }
                    let connected = ConnectNamedPipe(pipe, None).is_ok()
                        || windows::Win32::Foundation::GetLastError() == ERROR_PIPE_CONNECTED;
                    if connected && r.load(Ordering::SeqCst) {
                        let mut buf = [0u8; 4096];
                        let mut read_bytes = 0u32;
                        if ReadFile(pipe, Some(&mut buf), Some(&mut read_bytes), None).is_ok()
                            && read_bytes > 0
                        {
                            let req = String::from_utf8_lossy(&buf[..read_bytes as usize]);
                            let reply = match serde_json::from_str::<IpcCommand>(req.trim()) {
                                Ok(cmd) if cmd.action == "get_telemetry" => {
                                    let t = telemetry.lock().unwrap().clone();
                                    format!("{}\n", serde_json::to_string(&t).unwrap_or_default())
                                }
                                Ok(cmd) => {
                                    q.lock().unwrap().push_back(cmd);
                                    "{\"status\":\"ok\"}\n".to_string()
                                }
                                Err(_) => "{\"status\":\"error\"}\n".to_string(),
                            };
                            let mut written = 0u32;
                            let _ = WriteFile(pipe, Some(reply.as_bytes()), Some(&mut written), None);
                            let _ = FlushFileBuffers(pipe);
                        }
                    }
                    let _ = DisconnectNamedPipe(pipe);
                    let _ = CloseHandle(pipe);
                }
            }
        });

        Self {
            running,
            commands,
            worker: Some(worker),
        }
    }

    pub fn pop_command(&self) -> Option<IpcCommand> {
        self.commands.lock().unwrap().pop_front()
    }

    pub fn stop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
        unsafe {
            let pipe_name = HSTRING::from(IPC_PIPE_NAME);
            if let Ok(h) = CreateFileW(
                &pipe_name,
                FILE_GENERIC_READ.0 | FILE_GENERIC_WRITE.0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                Default::default(),
                None,
            ) {
                let _ = CloseHandle(h);
            }
        }
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
    }
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        self.stop();
    }
}
