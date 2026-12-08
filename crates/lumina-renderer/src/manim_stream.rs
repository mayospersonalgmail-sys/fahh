use lumina_common::ipc::MANIM_STREAM_PIPE;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use windows::core::HSTRING;
use windows::Win32::Foundation::{CloseHandle, ERROR_PIPE_CONNECTED, HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Device, ID3D11DeviceContext, ID3D11ShaderResourceView, ID3D11Texture2D,
    D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_WRITE, D3D11_MAPPED_SUBRESOURCE,
    D3D11_MAP_WRITE_DISCARD, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DYNAMIC,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, FILE_GENERIC_WRITE, FILE_SHARE_NONE, OPEN_EXISTING,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE,
    PIPE_WAIT,
};

// PIPE_ACCESS_INBOUND = 0x00000001
const PIPE_ACCESS_INBOUND_FLAGS: windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES =
    windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES(1);

struct SharedFrame {
    bgra: Vec<u8>,
    w: u32,
    h: u32,
    dirty: bool,
}

pub struct ManimStreamReceiver {
    device: ID3D11Device,
    running: Arc<AtomicBool>,
    frame: Arc<Mutex<SharedFrame>>,
    worker: Option<JoinHandle<()>>,
    dynamic_tex: Option<ID3D11Texture2D>,
    dynamic_srv: Option<ID3D11ShaderResourceView>,
    tex_w: u32,
    tex_h: u32,
}

unsafe impl Send for ManimStreamReceiver {}

impl ManimStreamReceiver {
    pub fn new(device: ID3D11Device) -> Self {
        Self {
            device,
            running: Arc::new(AtomicBool::new(false)),
            frame: Arc::new(Mutex::new(SharedFrame {
                bgra: Vec::new(),
                w: 0,
                h: 0,
                dirty: false,
            })),
            worker: None,
            dynamic_tex: None,
            dynamic_srv: None,
            tex_w: 0,
            tex_h: 0,
        }
    }

    pub fn start(&mut self) {
        if self.running.load(Ordering::SeqCst) {
            return;
        }
        self.running.store(true, Ordering::SeqCst);
        let running = Arc::clone(&self.running);
        let frame = Arc::clone(&self.frame);
        self.worker = Some(thread::spawn(move || pipe_loop(&running, &frame)));
    }

    pub fn stop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
        unsafe {
            let name = HSTRING::from(MANIM_STREAM_PIPE);
            if let Ok(h) = CreateFileW(
                &name,
                FILE_GENERIC_WRITE.0,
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

    pub fn release_gpu(&mut self) {
        self.dynamic_srv = None;
        self.dynamic_tex = None;
        self.tex_w = 0;
        self.tex_h = 0;
        let mut g = self.frame.lock().unwrap();
        g.bgra = Vec::new();
        g.dirty = false;
    }

    pub fn acquire_latest_srv(
        &mut self,
        ctx: &ID3D11DeviceContext,
    ) -> Option<(ID3D11ShaderResourceView, u32, u32)> {
        let mut g = self.frame.lock().unwrap();
        if g.w == 0 || g.h == 0 {
            return None;
        }
        if g.dirty {
            unsafe {
                if self.dynamic_tex.is_none() || self.tex_w != g.w || self.tex_h != g.h {
                    self.dynamic_srv = None;
                    self.dynamic_tex = None;
                    let desc = D3D11_TEXTURE2D_DESC {
                        Width: g.w,
                        Height: g.h,
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                        Usage: D3D11_USAGE_DYNAMIC,
                        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                        CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                        ..Default::default()
                    };
                    let mut tex = None;
                    if self.device.CreateTexture2D(&desc, None, Some(&mut tex)).is_ok() {
                        if let Some(t) = tex {
                            let mut srv = None;
                            if self.device.CreateShaderResourceView(&t, None, Some(&mut srv)).is_ok() {
                                self.dynamic_tex = Some(t);
                                self.dynamic_srv = srv;
                                self.tex_w = g.w;
                                self.tex_h = g.h;
                            }
                        }
                    }
                }
                if let Some(tex) = &self.dynamic_tex {
                    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                    if ctx.Map(tex, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped)).is_ok() {
                        let row_bytes = (g.w * 4) as usize;
                        let dst = mapped.pData as *mut u8;
                        for y in 0..g.h as usize {
                            std::ptr::copy_nonoverlapping(
                                g.bgra.as_ptr().add(y * row_bytes),
                                dst.add(y * mapped.RowPitch as usize),
                                row_bytes,
                            );
                        }
                        ctx.Unmap(tex, 0);
                    }
                }
            }
            g.dirty = false;
        }
        self.dynamic_srv
            .as_ref()
            .map(|s| (s.clone(), self.tex_w, self.tex_h))
    }
}

impl Drop for ManimStreamReceiver {
    fn drop(&mut self) {
        self.stop();
        self.release_gpu();
    }
}

fn pipe_loop(running: &AtomicBool, frame: &Mutex<SharedFrame>) {
    let pipe_name = HSTRING::from(MANIM_STREAM_PIPE);
    while running.load(Ordering::SeqCst) {
        unsafe {
            let pipe = CreateNamedPipeW(
                &pipe_name,
                PIPE_ACCESS_INBOUND_FLAGS,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                1,
                0,
                4 * 1024 * 1024,
                0,
                None,
            );
            if pipe == INVALID_HANDLE_VALUE {
                thread::sleep(Duration::from_millis(100));
                continue;
            }
            let ok = ConnectNamedPipe(pipe, None).is_ok()
                || windows::Win32::Foundation::GetLastError() == ERROR_PIPE_CONNECTED;
            if ok && running.load(Ordering::SeqCst) {
                let mut local_buf = Vec::new();
                while running.load(Ordering::SeqCst) {
                    let mut hdr = [0u8; 8];
                    if !read_exact(pipe, &mut hdr) {
                        break;
                    }
                    let w = u32::from_le_bytes(hdr[0..4].try_into().unwrap());
                    let h = u32::from_le_bytes(hdr[4..8].try_into().unwrap());
                    if w == 0 || h == 0 || w > 7680 || h > 4320 {
                        break;
                    }
                    let bytes = (w as usize) * (h as usize) * 4;
                    local_buf.resize(bytes, 0);
                    if !read_exact(pipe, &mut local_buf) {
                        break;
                    }
                    let mut g = frame.lock().unwrap();
                    std::mem::swap(&mut g.bgra, &mut local_buf);
                    g.w = w;
                    g.h = h;
                    g.dirty = true;
                }
            }
            let _ = DisconnectNamedPipe(pipe);
            let _ = CloseHandle(pipe);
        }
    }
}

unsafe fn read_exact(pipe: HANDLE, mut dst: &mut [u8]) -> bool {
    while !dst.is_empty() {
        let mut chunk = 0u32;
        let len = dst.len().min(1 << 20);
        if ReadFile(pipe, Some(&mut dst[..len]), Some(&mut chunk), None).is_err() || chunk == 0 {
            return false;
        }
        dst = &mut dst[chunk as usize..];
    }
    true
}
