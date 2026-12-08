use std::mem::size_of;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, EnumWindows, FindWindowExW, FindWindowW,
    GetWindowRect, LoadCursorW, RegisterClassExW, SendMessageTimeoutW, SetWindowPos,
    UnregisterClassW, CS_HREDRAW, CS_OWNDC, CS_VREDRAW, HTTRANSPARENT, HWND_BOTTOM, IDC_ARROW,
    SMTO_NORMAL, SWP_NOACTIVATE, SWP_SHOWWINDOW, WM_ERASEBKGND, WM_NCHITTEST, WNDCLASSEXW,
    WS_CHILD, WS_CLIPSIBLINGS, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_VISIBLE,
};

const CHILD_CLASS: PCWSTR = w!("LuminaWallpaperSurfaceRs");

#[derive(Debug, Clone)]
pub struct MonitorInfo {
    pub id: String,
    pub screen_rect: RECT,
    pub host_hwnd: HWND,
}

unsafe impl Send for MonitorInfo {}
unsafe impl Sync for MonitorInfo {}

pub struct DesktopHost {
    workerw: HWND,
    monitors: Vec<MonitorInfo>,
    class_registered: bool,
}

impl DesktopHost {
    pub fn new() -> windows::core::Result<Self> {
        unsafe {
            let hinst = GetModuleHandleW(None)?;
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW | CS_OWNDC,
                lpfnWndProc: Some(child_wnd_proc),
                hInstance: hinst.into(),
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                lpszClassName: CHILD_CLASS,
                ..Default::default()
            };
            let atom = RegisterClassExW(&wc);
            let mut host = Self {
                workerw: find_or_spawn_workerw(),
                monitors: Vec::new(),
                class_registered: atom != 0,
            };
            host.refresh_monitors()?;
            Ok(host)
        }
    }

    pub fn monitors(&self) -> &[MonitorInfo] {
        &self.monitors
    }

    pub fn workerw_hwnd(&self) -> HWND {
        self.workerw
    }

    pub fn refresh_monitors(&mut self) -> windows::core::Result<()> {
        unsafe {
            for m in &self.monitors {
                if !m.host_hwnd.0.is_null() {
                    let _ = DestroyWindow(m.host_hwnd);
                }
            }
            self.monitors.clear();

            if self.workerw.0.is_null() {
                self.workerw = find_or_spawn_workerw();
            }

            let mut list: Vec<(String, RECT)> = Vec::new();
            let _ = EnumDisplayMonitors(
                HDC::default(),
                None,
                Some(monitor_enum_proc),
                LPARAM(&mut list as *mut _ as isize),
            );

            let mut worker_rect = RECT::default();
            let _ = GetWindowRect(self.workerw, &mut worker_rect);
            let hinst = GetModuleHandleW(None)?;

            for (id, rect) in list {
                let w = rect.right - rect.left;
                let h = rect.bottom - rect.top;
                let rel_x = rect.left - worker_rect.left;
                let rel_y = rect.top - worker_rect.top;

                let hwnd = CreateWindowExW(
                    WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                    CHILD_CLASS,
                    w!("LuminaSurface"),
                    WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS,
                    rel_x,
                    rel_y,
                    w,
                    h,
                    self.workerw,
                    None,
                    hinst,
                    None,
                )?;

                let _ = SetWindowPos(
                    hwnd,
                    HWND_BOTTOM,
                    rel_x,
                    rel_y,
                    w,
                    h,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );

                self.monitors.push(MonitorInfo {
                    id,
                    screen_rect: rect,
                    host_hwnd: hwnd,
                });
            }
            Ok(())
        }
    }
}

impl Drop for DesktopHost {
    fn drop(&mut self) {
        unsafe {
            for m in &self.monitors {
                if !m.host_hwnd.0.is_null() {
                    let _ = DestroyWindow(m.host_hwnd);
                }
            }
            if self.class_registered {
                if let Ok(hinst) = GetModuleHandleW(None) {
                    let _ = UnregisterClassW(CHILD_CLASS, hinst);
                }
            }
        }
    }
}

unsafe fn find_or_spawn_workerw() -> HWND {
    let progman = FindWindowW(w!("Progman"), None).unwrap_or_default();
    if progman.0.is_null() {
        return HWND::default();
    }

    let mut result = 0usize;
    let _ = SendMessageTimeoutW(
        progman,
        0x052C,
        WPARAM(0x0000_000D),
        LPARAM(0x0000_0001),
        SMTO_NORMAL,
        1000,
        Some(&mut result),
    );

    let mut workerw = HWND::default();
    let _ = EnumWindows(
        Some(enum_windows_for_workerw),
        LPARAM(&mut workerw as *mut _ as isize),
    );
    if !workerw.0.is_null() {
        return workerw;
    }

    // Windows 11 24H2 fallback: WorkerW may be child of Progman, or Progman hosts directly
    if let Ok(child_w) = FindWindowExW(progman, None, w!("WorkerW"), None) {
        if !child_w.0.is_null() {
            return child_w;
        }
    }
    progman
}

unsafe extern "system" fn enum_windows_for_workerw(hwnd: HWND, lparam: LPARAM) -> BOOL {
    if let Ok(def_view) = FindWindowExW(hwnd, None, w!("SHELLDLL_DefView"), None) {
        if !def_view.0.is_null() {
            let out = &mut *(lparam.0 as *mut HWND);
            *out = FindWindowExW(HWND::default(), hwnd, w!("WorkerW"), None).unwrap_or_default();
            return BOOL(0);
        }
    }
    BOOL(1)
}

unsafe extern "system" fn monitor_enum_proc(
    hmon: HMONITOR,
    _: HDC,
    _: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    let mut mi = MONITORINFOEXW::default();
    mi.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    if GetMonitorInfoW(hmon, &mut mi.monitorInfo as *mut _ as *mut _).as_bool() {
        let len = mi
            .szDevice
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(mi.szDevice.len());
        let id = String::from_utf16_lossy(&mi.szDevice[..len]);
        let list = &mut *(lparam.0 as *mut Vec<(String, RECT)>);
        list.push((id, mi.monitorInfo.rcMonitor));
    }
    BOOL(1)
}

unsafe extern "system" fn child_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
