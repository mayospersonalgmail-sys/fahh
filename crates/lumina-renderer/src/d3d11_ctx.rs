use lumina_common::ipc::FitMode;
use std::mem::size_of;
use windows::core::{Interface, PCSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::{
    ID3DBlob, D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
    D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP, D3D_SRV_DIMENSION_TEXTURE2DARRAY,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Multithread, ID3D11Buffer, ID3D11Device, ID3D11DeviceContext,
    ID3D11PixelShader, ID3D11RenderTargetView, ID3D11SamplerState, ID3D11ShaderResourceView,
    ID3D11Texture2D, ID3D11VertexShader, D3D11_BIND_CONSTANT_BUFFER, D3D11_BIND_SHADER_RESOURCE,
    D3D11_BUFFER_DESC, D3D11_CPU_ACCESS_WRITE, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_FILTER_MIN_MAG_MIP_LINEAR, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_WRITE_DISCARD,
    D3D11_SAMPLER_DESC, D3D11_SDK_VERSION, D3D11_SHADER_RESOURCE_VIEW_DESC,
    D3D11_SHADER_RESOURCE_VIEW_DESC_0, D3D11_TEX2D_ARRAY_SRV, D3D11_TEXTURE_ADDRESS_CLAMP,
    D3D11_USAGE_DYNAMIC, D3D11_VIEWPORT,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R8G8_UNORM, DXGI_FORMAT_R8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    IDXGIAdapter, IDXGIAdapter3, IDXGIDevice, IDXGIDevice3, IDXGIFactory2, IDXGISwapChain1,
    DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_QUERY_VIDEO_MEMORY_INFO, DXGI_SCALING_STRETCH,
    DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT,
};

#[repr(C)]
struct FitParamsCB {
    scale_x: f32,
    scale_y: f32,
    pad0: f32,
    pad1: f32,
}

const VS_QUAD_HLSL: &str = r#"
struct VSOut { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };
cbuffer FitParams : register(b0) { float2 scale; float2 pad; };
VSOut main(uint vid : SV_VertexID) {
    float2 q[4] = { float2(-1,1), float2(1,1), float2(-1,-1), float2(1,-1) };
    float2 u[4] = { float2(0,0),  float2(1,0), float2(0,1),   float2(1,1)  };
    VSOut o;
    o.pos = float4(q[vid] * scale, 0.0f, 1.0f);
    o.uv  = u[vid];
    return o;
}
"#;

const PS_RGBA_HLSL: &str = r#"
Texture2D texRgba : register(t0);
SamplerState samp : register(s0);
float4 main(float4 pos : SV_POSITION, float2 uv : TEXCOORD0) : SV_TARGET {
    return texRgba.Sample(samp, uv);
}
"#;

const PS_NV12_HLSL: &str = r#"
Texture2D<float>  texY  : register(t0);
Texture2D<float2> texUV : register(t1);
SamplerState samp : register(s0);
float4 main(float4 pos : SV_POSITION, float2 uv : TEXCOORD0) : SV_TARGET {
    float y = (texY.Sample(samp, uv) - 16.0f / 255.0f) * (255.0f / 219.0f);
    float2 cbcr = texUV.Sample(samp, uv) - 0.5f;
    float r = y + 1.5748f * cbcr.y;
    float g = y - 0.1873f * cbcr.x - 0.4681f * cbcr.y;
    float b = y + 1.8556f * cbcr.x;
    return float4(saturate(float3(r, g, b)), 1.0f);
}
"#;

pub struct MonitorRenderTarget {
    pub swap_chain: IDXGISwapChain1,
    pub rtv: ID3D11RenderTargetView,
    pub width: u32,
    pub height: u32,
}

pub struct D3D11Context {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    factory: IDXGIFactory2,
    adapter3: Option<IDXGIAdapter3>,
    vs_quad: ID3D11VertexShader,
    ps_rgba: ID3D11PixelShader,
    ps_nv12: ID3D11PixelShader,
    sampler: ID3D11SamplerState,
    fit_cb: ID3D11Buffer,
}

impl D3D11Context {
    pub fn new() -> windows::core::Result<Self> {
        unsafe {
            let levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
            let mut device = None;
            let mut context = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                None,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            let device = device.unwrap();
            let context = context.unwrap();

            if let Ok(mt) = device.cast::<ID3D11Multithread>() {
                let _ = mt.SetMultithreadProtected(true);
            }

            let dxgi_dev: IDXGIDevice = device.cast()?;
            let adapter: IDXGIAdapter = dxgi_dev.GetAdapter()?;
            let adapter3 = adapter.cast::<IDXGIAdapter3>().ok();
            let factory: IDXGIFactory2 = adapter.GetParent()?;

            let vs_blob = compile_shader(VS_QUAD_HLSL, "vs_5_0")?;
            let ps_rgba_blob = compile_shader(PS_RGBA_HLSL, "ps_5_0")?;
            let ps_nv12_blob = compile_shader(PS_NV12_HLSL, "ps_5_0")?;

            let mut vs_quad = None;
            device.CreateVertexShader(
                std::slice::from_raw_parts(vs_blob.GetBufferPointer() as *const u8, vs_blob.GetBufferSize()),
                None,
                Some(&mut vs_quad),
            )?;
            let mut ps_rgba = None;
            device.CreatePixelShader(
                std::slice::from_raw_parts(ps_rgba_blob.GetBufferPointer() as *const u8, ps_rgba_blob.GetBufferSize()),
                None,
                Some(&mut ps_rgba),
            )?;
            let mut ps_nv12 = None;
            device.CreatePixelShader(
                std::slice::from_raw_parts(ps_nv12_blob.GetBufferPointer() as *const u8, ps_nv12_blob.GetBufferSize()),
                None,
                Some(&mut ps_nv12),
            )?;

            let samp_desc = D3D11_SAMPLER_DESC {
                Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                MaxLOD: f32::MAX,
                ..Default::default()
            };
            let mut sampler = None;
            device.CreateSamplerState(&samp_desc, Some(&mut sampler))?;

            let cb_desc = D3D11_BUFFER_DESC {
                ByteWidth: size_of::<FitParamsCB>() as u32,
                Usage: D3D11_USAGE_DYNAMIC,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                ..Default::default()
            };
            let mut fit_cb = None;
            device.CreateBuffer(&cb_desc, None, Some(&mut fit_cb))?;

            Ok(Self {
                device,
                context,
                factory,
                adapter3,
                vs_quad: vs_quad.unwrap(),
                ps_rgba: ps_rgba.unwrap(),
                ps_nv12: ps_nv12.unwrap(),
                sampler: sampler.unwrap(),
                fit_cb: fit_cb.unwrap(),
            })
        }
    }

    pub fn create_swap_chain(
        &self,
        hwnd: HWND,
        width: u32,
        height: u32,
    ) -> windows::core::Result<MonitorRenderTarget> {
        unsafe {
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: width.max(1),
                Height: height.max(1),
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                ..Default::default()
            };
            let swap_chain = self.factory.CreateSwapChainForHwnd(&self.device, hwnd, &desc, None, None)?;
            let backbuffer: ID3D11Texture2D = swap_chain.GetBuffer(0)?;
            let mut rtv = None;
            self.device.CreateRenderTargetView(&backbuffer, None, Some(&mut rtv))?;
            Ok(MonitorRenderTarget {
                swap_chain,
                rtv: rtv.unwrap(),
                width: width.max(1),
                height: height.max(1),
            })
        }
    }

    pub fn render_nv12_frame(
        &self,
        target: &MonitorRenderTarget,
        nv12_tex: &ID3D11Texture2D,
        array_slice: u32,
        src_w: u32,
        src_h: u32,
        fit: FitMode,
    ) {
        unsafe {
            let y_desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_R8_UNORM,
                ViewDimension: D3D_SRV_DIMENSION_TEXTURE2DARRAY,
                Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2DArray: D3D11_TEX2D_ARRAY_SRV {
                        MostDetailedMip: 0,
                        MipLevels: 1,
                        FirstArraySlice: array_slice,
                        ArraySize: 1,
                    },
                },
            };
            let uv_desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_R8G8_UNORM,
                ..y_desc
            };

            let mut srv_y = None;
            let mut srv_uv = None;
            if self.device.CreateShaderResourceView(nv12_tex, Some(&y_desc), Some(&mut srv_y)).is_err() {
                return;
            }
            if self.device.CreateShaderResourceView(nv12_tex, Some(&uv_desc), Some(&mut srv_uv)).is_err() {
                return;
            }

            self.bind_and_draw(target, src_w, src_h, fit, &self.ps_nv12, &[srv_y, srv_uv]);
        }
    }

    pub fn render_rgba_frame(
        &self,
        target: &MonitorRenderTarget,
        srv: &ID3D11ShaderResourceView,
        src_w: u32,
        src_h: u32,
        fit: FitMode,
    ) {
        unsafe {
            self.bind_and_draw(target, src_w, src_h, fit, &self.ps_rgba, &[Some(srv.clone())]);
        }
    }

    unsafe fn bind_and_draw(
        &self,
        target: &MonitorRenderTarget,
        src_w: u32,
        src_h: u32,
        fit: FitMode,
        ps: &ID3D11PixelShader,
        srvs: &[Option<ID3D11ShaderResourceView>],
    ) {
        let clear = [0.0f32, 0.0, 0.0, 1.0];
        self.context.OMSetRenderTargets(Some(&[Some(target.rtv.clone())]), None);
        self.context.ClearRenderTargetView(&target.rtv, &clear);

        let vp = D3D11_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: target.width as f32,
            Height: target.height as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        self.context.RSSetViewports(Some(&[vp]));
        self.update_fit_cb(src_w, src_h, target.width, target.height, fit);

        self.context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
        self.context.VSSetShader(&self.vs_quad, None);
        self.context.VSSetConstantBuffers(0, Some(&[Some(self.fit_cb.clone())]));
        self.context.PSSetShader(ps, None);
        self.context.PSSetShaderResources(0, Some(srvs));
        self.context.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
        self.context.Draw(4, 0);

        let nulls: [Option<ID3D11ShaderResourceView>; 2] = [None, None];
        self.context.PSSetShaderResources(0, Some(&nulls[..srvs.len()]));
        let _ = target.swap_chain.Present(1, windows::Win32::Graphics::Dxgi::DXGI_PRESENT(0));
    }

    unsafe fn update_fit_cb(&self, src_w: u32, src_h: u32, dst_w: u32, dst_h: u32, fit: FitMode) {
        let (mut sx, mut sy) = (1.0f32, 1.0f32);
        if src_w > 0 && src_h > 0 && dst_w > 0 && dst_h > 0 {
            let sa = src_w as f32 / src_h as f32;
            let da = dst_w as f32 / dst_h as f32;
            match fit {
                FitMode::Fill => {
                    if sa > da { sx = sa / da; } else { sy = da / sa; }
                }
                FitMode::Fit => {
                    if sa > da { sy = da / sa; } else { sx = sa / da; }
                }
                FitMode::Center => {
                    sx = src_w as f32 / dst_w as f32;
                    sy = src_h as f32 / dst_h as f32;
                }
                FitMode::Stretch => {}
            }
        }
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        if self.context.Map(&self.fit_cb, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped)).is_ok() {
            let ptr = mapped.pData as *mut FitParamsCB;
            *ptr = FitParamsCB { scale_x: sx, scale_y: sy, pad0: 0.0, pad1: 0.0 };
            self.context.Unmap(&self.fit_cb, 0);
        }
    }

    pub fn trim_gpu_memory(&self) {
        unsafe {
            self.context.ClearState();
            self.context.Flush();
            if let Ok(dxgi3) = self.device.cast::<IDXGIDevice3>() {
                dxgi3.Trim();
            }
        }
    }

    pub fn query_vram_mb(&self) -> f64 {
        unsafe {
            if let Some(a3) = &self.adapter3 {
                let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
                if a3.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info).is_ok() {
                    return info.CurrentUsage as f64 / (1024.0 * 1024.0);
                }
            }
            0.0
        }
    }
}

unsafe fn compile_shader(src: &str, target: &str) -> windows::core::Result<ID3DBlob> {
    let mut target_z = target.as_bytes().to_vec();
    target_z.push(0);
    let mut blob = None;
    D3DCompile(
        src.as_ptr() as *const _,
        src.len(),
        None,
        None,
        None,
        PCSTR(b"main\0".as_ptr()),
        PCSTR(target_z.as_ptr()),
        0,
        0,
        &mut blob,
        None,
    )?;
    Ok(blob.unwrap())
}
