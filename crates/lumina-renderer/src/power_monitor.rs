use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::UI::Shell::{
    SHQueryUserNotificationState, QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetDesktopWindow, GetForegroundWindow, GetShellWindow, GetWindowRect, IsIconic,
    IsWindowVisible,
};

#[derive(Debug, Clone, Copy, Default)]
pub struct PowerAndOcclusionState {
    pub fullscreen_app_active: bool,
    pub on_battery: bool,
    pub battery_saver_flag: bool,
}

pub fn poll_power_and_occlusion(workerw_hwnd: HWND) -> PowerAndOcclusionState {
    let mut state = PowerAndOcclusionState::default();

    unsafe {
        if let Ok(quns) = SHQueryUserNotificationState() {
            if quns == QUNS_BUSY || quns == QUNS_RUNNING_D3D_FULL_SCREEN || quns == QUNS_PRESENTATION_MODE {
                state.fullscreen_app_active = true;
            }
        }

        if !state.fullscreen_app_active {
            let fg = GetForegroundWindow();
            if !fg.0.is_null()
                && !is_shell_window(fg, workerw_hwnd)
                && IsWindowVisible(fg).as_bool()
                && !IsIconic(fg).as_bool()
            {
                let mut win_rect = RECT::default();
                if GetWindowRect(fg, &mut win_rect).is_ok() {
                    let mon = MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST);
                    let mut mi = MONITORINFO {
                        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                        ..Default::default()
                    };
                    if GetMonitorInfoW(mon, &mut mi).as_bool()
                        && win_rect.left <= mi.rcMonitor.left
                        && win_rect.top <= mi.rcMonitor.top
                        && win_rect.right >= mi.rcMonitor.right
                        && win_rect.bottom >= mi.rcMonitor.bottom
                    {
                        state.fullscreen_app_active = true;
                    }
                }
            }
        }

        let mut sps = SYSTEM_POWER_STATUS::default();
        if GetSystemPowerStatus(&mut sps).is_ok() {
            state.on_battery = sps.ACLineStatus == 0;
            state.battery_saver_flag = sps.SystemStatusFlag == 1;
        }
    }

    state
}

unsafe fn is_shell_window(hwnd: HWND, workerw: HWND) -> bool {
    if hwnd == workerw || hwnd == GetDesktopWindow() || hwnd == GetShellWindow() {
        return true;
    }
    let mut buf = [0u16; 64];
    let len = GetClassNameW(hwnd, &mut buf) as usize;
    if len > 0 {
        let cls = String::from_utf16_lossy(&buf[..len]);
        return matches!(
            cls.as_str(),
            "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
        );
    }
    false
}
