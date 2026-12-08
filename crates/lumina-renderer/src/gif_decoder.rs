use lumina_common::ring_buffer::FrameRingBuffer;
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Device, ID3D11ShaderResourceView, ID3D11Texture2D, D3D11_BIND_SHADER_RESOURCE,
    D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC, D3D11_USAGE_IMMUTABLE,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};

pub struct DecodedGifFrame {
    pub srv: ID3D11ShaderResourceView,
    pub width: u32,
    pub height: u32,
    pub duration_ms: f64,
}

unsafe impl Send for DecodedGifFrame {}
unsafe impl Sync for DecodedGifFrame {}

/// Pure-Rust streaming GIF and Manim PNG-sequence decoder.
/// Caches only 2-3 active GPU textures in a bounded ring buffer.
pub struct GifDecoder {
    device: ID3D11Device,
    path: String,
    is_png_sequence: bool,
    loop_playback: bool,
    ring: Arc<FrameRingBuffer<DecodedGifFrame>>,
    running: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

unsafe impl Send for GifDecoder {}

impl GifDecoder {
    pub fn new(
        device: ID3D11Device,
        path: String,
        is_png_sequence: bool,
        loop_playback: bool,
        ring_cap: usize,
    ) -> Self {
        Self {
            device,
            path,
            is_png_sequence,
            loop_playback,
            ring: Arc::new(FrameRingBuffer::new(ring_cap.min(3).max(1))),
            running: Arc::new(AtomicBool::new(false)),
            worker: None,
        }
    }

    pub fn start(&mut self) {
        if self.running.load(Ordering::SeqCst) {
            return;
        }
        self.running.store(true, Ordering::SeqCst);
        let device = self.device.clone();
        let path = self.path.clone();
        let is_png = self.is_png_sequence;
        let loop_playback = self.loop_playback;
        let ring = Arc::clone(&self.ring);
        let running = Arc::clone(&self.running);

        self.worker = Some(thread::spawn(move || {
            if is_png {
                decode_png_sequence(&device, Path::new(&path), loop_playback, &ring, &running);
            } else {
                decode_gif_stream(&device, Path::new(&path), loop_playback, &ring, &running);
            }
        }));
    }

    pub fn stop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
    }

    pub fn flush(&self) {
        self.ring.clear();
    }

    pub fn set_ring_capacity(&self, cap: usize) {
        self.ring.resize_capacity(cap.min(3).max(1));
    }

    pub fn pop_frame(&self) -> Option<DecodedGifFrame> {
        self.ring.try_pop()
    }
}

impl Drop for GifDecoder {
    fn drop(&mut self) {
        self.stop();
        self.flush();
    }
}

fn upload_rgba_texture(
    device: &ID3D11Device,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Option<ID3D11ShaderResourceView> {
    unsafe {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_IMMUTABLE,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            ..Default::default()
        };
        let init = D3D11_SUBRESOURCE_DATA {
            pSysMem: rgba.as_ptr() as *const _,
            SysMemPitch: width * 4,
            SysMemSlicePitch: 0,
        };
        let mut tex: Option<ID3D11Texture2D> = None;
        device.CreateTexture2D(&desc, Some(&init), Some(&mut tex)).ok()?;
        let tex = tex?;
        let mut srv = None;
        device.CreateShaderResourceView(&tex, None, Some(&mut srv)).ok()?;
        srv
    }
}

fn push_frame_blocking(
    ring: &FrameRingBuffer<DecodedGifFrame>,
    running: &AtomicBool,
    mut frame: DecodedGifFrame,
) {
    while running.load(Ordering::SeqCst) {
        match ring.try_push(frame) {
            Ok(()) => break,
            Err(returned) => {
                frame = returned;
                thread::sleep(Duration::from_millis(3));
            }
        }
    }
}

fn decode_gif_stream(
    device: &ID3D11Device,
    path: &Path,
    loop_playback: bool,
    ring: &FrameRingBuffer<DecodedGifFrame>,
    running: &AtomicBool,
) {
    while running.load(Ordering::SeqCst) {
        let Ok(file) = File::open(path) else { return; };
        let mut opts = gif::DecodeOptions::new();
        opts.set_color_output(gif::ColorOutput::RGBA);
        let Ok(mut decoder) = opts.read_info(BufReader::new(file)) else { return; };

        let canvas_w = decoder.width() as u32;
        let canvas_h = decoder.height() as u32;
        let mut canvas = vec![0u8; (canvas_w * canvas_h * 4) as usize];

        while running.load(Ordering::SeqCst) {
            while running.load(Ordering::SeqCst) && ring.len() >= ring.capacity() {
                thread::sleep(Duration::from_millis(5));
            }
            if !running.load(Ordering::SeqCst) {
                return;
            }
            match decoder.read_next_frame() {
                Ok(Some(frame)) => {
                    // Composite sub-frame onto reusable canvas
                    let fw = frame.width as u32;
                    let fh = frame.height as u32;
                    let fx = frame.left as u32;
                    let fy = frame.top as u32;
                    for y in 0..fh {
                        let dy = fy + y;
                        if dy >= canvas_h { continue; }
                        for x in 0..fw {
                            let dx = fx + x;
                            if dx >= canvas_w { continue; }
                            let si = ((y * fw + x) * 4) as usize;
                            let di = ((dy * canvas_w + dx) * 4) as usize;
                            if frame.buffer[si + 3] > 0 {
                                canvas[di..di + 4].copy_from_slice(&frame.buffer[si..si + 4]);
                            }
                        }
                    }

                    let delay_ms = (frame.delay as f64 * 10.0).max(20.0);
                    if let Some(srv) = upload_rgba_texture(device, canvas_w, canvas_h, &canvas) {
                        push_frame_blocking(
                            ring,
                            running,
                            DecodedGifFrame {
                                srv,
                                width: canvas_w,
                                height: canvas_h,
                                duration_ms: delay_ms,
                            },
                        );
                    }
                }
                Ok(None) => break,
                Err(_) => return,
            }
        }

        if !loop_playback {
            break;
        }
    }
}

fn decode_png_sequence(
    device: &ID3D11Device,
    dir: &Path,
    loop_playback: bool,
    ring: &FrameRingBuffer<DecodedGifFrame>,
    running: &AtomicBool,
) {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok().map(|x| x.path()))
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("png"))
        .collect();
    files.sort();
    if files.is_empty() {
        return;
    }

    while running.load(Ordering::SeqCst) {
        for p in &files {
            if !running.load(Ordering::SeqCst) {
                return;
            }
            while running.load(Ordering::SeqCst) && ring.len() >= ring.capacity() {
                thread::sleep(Duration::from_millis(5));
            }
            if let Ok(file) = File::open(p) {
                let mut dec = png::Decoder::new(BufReader::new(file));
                dec.set_transformations(png::Transformations::EXPAND | png::Transformations::ALPHA);
                if let Ok(mut reader) = dec.read_info() {
                    let mut buf = vec![0u8; reader.output_buffer_size()];
                    if let Ok(info) = reader.next_frame(&mut buf) {
                        if let Some(srv) = upload_rgba_texture(device, info.width, info.height, &buf) {
                            push_frame_blocking(
                                ring,
                                running,
                                DecodedGifFrame {
                                    srv,
                                    width: info.width,
                                    height: info.height,
                                    duration_ms: 33.3,
                                },
                            );
                        }
                    }
                }
            }
        }
        if !loop_playback {
            break;
        }
    }
}
