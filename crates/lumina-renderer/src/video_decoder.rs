use lumina_common::ring_buffer::FrameRingBuffer;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;
use windows::core::{Interface, HSTRING, PROPVARIANT};
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::Media::MediaFoundation::{
    MFCreateAttributes, MFCreateDXGIDeviceManager, MFCreateSourceReaderFromURL, MFShutdown,
    MFStartup, MFVideoFormat_NV12, IMFAttributes, IMFDXGIBuffer, IMFDXGIDeviceManager,
    IMFMediaBuffer, IMFSample, IMFSourceReader, MFMediaType_Video, MF_API_VERSION,
    MF_MT_FRAME_SIZE, MF_MT_SUBTYPE, MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS,
    MF_SOURCE_READER_D3D_MANAGER, MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING,
    MF_SOURCE_READER_FIRST_VIDEO_STREAM, MFSTARTUP_NOSOCKET,
};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

pub struct DecodedVideoFrame {
    pub nv12_texture: ID3D11Texture2D,
    pub array_slice: u32,
    pub width: u32,
    pub height: u32,
    pub pts_seconds: f64,
}

unsafe impl Send for DecodedVideoFrame {}
unsafe impl Sync for DecodedVideoFrame {}

pub struct VideoDecoder {
    device: ID3D11Device,
    path: String,
    loop_playback: bool,
    ring: Arc<FrameRingBuffer<DecodedVideoFrame>>,
    running: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

unsafe impl Send for VideoDecoder {}

impl VideoDecoder {
    pub fn new(device: ID3D11Device, path: String, loop_playback: bool, ring_cap: usize) -> Self {
        Self {
            device,
            path,
            loop_playback,
            ring: Arc::new(FrameRingBuffer::new(ring_cap)),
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
        let loop_playback = self.loop_playback;
        let ring = Arc::clone(&self.ring);
        let running = Arc::clone(&self.running);

        self.worker = Some(thread::spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                let _ = MFStartup(MF_API_VERSION, MFSTARTUP_NOSOCKET);
                decode_loop(&device, &path, loop_playback, &ring, &running);
                let _ = MFShutdown();
                CoUninitialize();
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
        self.ring.resize_capacity(cap);
    }

    pub fn pop_frame(&self) -> Option<DecodedVideoFrame> {
        self.ring.try_pop()
    }

    pub fn peek_next_pts(&self) -> Option<f64> {
        self.ring.peek_front(|f| f.pts_seconds)
    }
}

impl Drop for VideoDecoder {
    fn drop(&mut self) {
        self.stop();
        self.flush();
    }
}

unsafe fn decode_loop(
    device: &ID3D11Device,
    path: &str,
    loop_playback: bool,
    ring: &FrameRingBuffer<DecodedVideoFrame>,
    running: &AtomicBool,
) {
    let mut reset_token = 0u32;
    let mut dxgi_mgr: Option<IMFDXGIDeviceManager> = None;
    if MFCreateDXGIDeviceManager(&mut reset_token, &mut dxgi_mgr).is_err() {
        return;
    }
    let dxgi_mgr = dxgi_mgr.unwrap();
    if dxgi_mgr.ResetDevice(device, reset_token).is_err() {
        return;
    }

    let mut attrs: Option<IMFAttributes> = None;
    if MFCreateAttributes(&mut attrs, 3).is_err() {
        return;
    }
    let attrs = attrs.unwrap();
    let _ = attrs.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, &dxgi_mgr);
    let _ = attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1);
    let _ = attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1);

    let url = HSTRING::from(path);
    let Ok(reader) = MFCreateSourceReaderFromURL(&url, &attrs) else {
        return;
    };

    // Request NV12 output so D3D11VA decodes directly to GPU NV12 surfaces
    if let Ok(media_type) = windows::Win32::Media::MediaFoundation::MFCreateMediaType() {
        let _ = media_type.SetGUID(&windows::Win32::Media::MediaFoundation::MF_MT_MAJOR_TYPE, &MFMediaType_Video);
        let _ = media_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12);
        let _ = reader.SetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, None, &media_type);
    }

    let (mut width, mut height) = (1920u32, 1080u32);
    if let Ok(cur_type) = reader.GetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32) {
        if let Ok(packed) = cur_type.GetUINT64(&MF_MT_FRAME_SIZE) {
            width = (packed >> 32) as u32;
            height = (packed & 0xFFFF_FFFF) as u32;
        }
    }

    while running.load(Ordering::SeqCst) {
        if ring.len() >= ring.capacity() {
            thread::sleep(Duration::from_millis(4));
            continue;
        }

        let mut flags = 0u32;
        let mut timestamp = 0i64;
        let mut sample: Option<IMFSample> = None;
        let hr = reader.ReadSample(
            MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
            0,
            None,
            Some(&mut flags),
            Some(&mut timestamp),
            Some(&mut sample),
        );
        if hr.is_err() {
            break;
        }

        const MF_SOURCE_READERF_ENDOFSTREAM: u32 = 0x0000_0002;
        if (flags & MF_SOURCE_READERF_ENDOFSTREAM) != 0 {
            if loop_playback {
                let zero = PROPVARIANT::from(0i64);
                let _ = reader.SetCurrentPosition(&windows::core::GUID::zeroed(), &zero);
                continue;
            } else {
                break;
            }
        }

        let Some(sample) = sample else {
            continue;
        };

        let Ok(buf): Result<IMFMediaBuffer, _> = sample.GetBufferByIndex(0) else {
            continue;
        };
        let Ok(dxgi_buf) = buf.cast::<IMFDXGIBuffer>() else {
            continue;
        };
        let mut tex: Option<ID3D11Texture2D> = None;
        if dxgi_buf.GetResource(&ID3D11Texture2D::IID, &mut tex as *mut _ as *mut _).is_err() {
            continue;
        }
        let slice = dxgi_buf.GetSubresourceIndex().unwrap_or(0);

        if let Some(nv12_texture) = tex {
            let mut df = DecodedVideoFrame {
                nv12_texture,
                array_slice: slice,
                width,
                height,
                pts_seconds: timestamp as f64 / 10_000_000.0,
            };
            while running.load(Ordering::SeqCst) {
                match ring.try_push(df) {
                    Ok(()) => break,
                    Err(returned) => {
                        df = returned;
                        thread::sleep(Duration::from_millis(2));
                    }
                }
            }
        }
    }
}
