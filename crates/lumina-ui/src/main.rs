#![windows_subsystem = "windows"]

use lumina_common::config::{
    default_config_path, detect_media_kind, load_config, save_config, AppConfig, WallpaperEntry,
};
use lumina_common::ipc::{IpcCommand, IPC_PIPE_NAME};
use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Write};
use std::mem::size_of;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use windows::core::{w, HSTRING, PWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetStockObject, DEFAULT_GUI_FONT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::Dialogs::{GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_PATHMUSTEXIST, OPENFILENAMEW};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    GetCursorPos, GetMessageW, LoadCursorW, LoadIconW, PostQuitMessage, RegisterClassExW,
    SendMessageW, SetForegroundWindow, SetTimer, SetWindowTextW, ShowWindow, TrackPopupMenu,
    TranslateMessage, DispatchMessageW, CBS_DROPDOWNLIST, CB_ADDSTRING, CB_GETCURSEL, CB_SETCURSEL,
    CW_USEDEFAULT, IDC_ARROW, IDI_APPLICATION, LBS_NOTIFY, LB_ADDSTRING, LB_GETCURSEL,
    LB_RESETCONTENT, MF_SEPARATOR, MF_STRING, MSG, SW_HIDE, SW_SHOW, TPM_RIGHTBUTTON, WM_APP,
    WM_CLOSE, WM_COMMAND, WM_DESTROY, WM_LBUTTONDBLCLK, WM_RBUTTONUP, WM_SETFONT, WM_TIMER,
    WNDCLASSEXW, WS_BORDER, WS_CHILD, WS_MAXIMIZEBOX, WS_OVERLAPPEDWINDOW, WS_VISIBLE, WS_VSCROLL,
};

const WM_TRAYICON: u32 = WM_APP + 1;
const TIMER_TELEMETRY: usize = 101;

const ID_TRAY_OPEN: usize = 1001;
const ID_TRAY_PAUSE: usize = 1002;
const ID_TRAY_NEXT: usize = 1003;
const ID_TRAY_EXIT: usize = 1004;

const ID_LIST_LIB: usize = 2001;
const ID_BTN_IMPORT_FILE: usize = 2002;
const ID_BTN_APPLY: usize = 2003;
const ID_BTN_PAUSE: usize = 2004;
const ID_COMBO_PRESET: usize = 2005;
const ID_COMBO_FIT: usize = 2006;
const ID_STATIC_TELEMETRY: usize = 2007;

struct UiState {
    hwnd: HWND,
    list_lib: HWND,
    combo_preset: HWND,
    combo_fit: HWND,
    static_telemetry: HWND,
    cfg_path: PathBuf,
    config: AppConfig,
    next_idx: usize,
}

unsafe impl Send for UiState {}
unsafe impl Sync for UiState {}

static STATE: OnceLock<Mutex<UiState>> = OnceLock::new();

fn send_ipc(cmd: &IpcCommand) -> Option<String> {
    let mut file = OpenOptions::new().read(true).write(true).open(IPC_PIPE_NAME).ok()?;
    let payload = format!("{}\n", serde_json::to_string(cmd).ok()?);
    file.write_all(payload.as_bytes()).ok()?;
    file.flush().ok()?;
    let mut reader = BufReader::new(file);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    Some(line)
}

fn ensure_renderer_running() {
    if OpenOptions::new().read(true).write(true).open(IPC_PIPE_NAME).is_ok() {
        return;
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let _ = Command::new(dir.join("lumina-renderer.exe")).spawn();
        }
    }
}

fn main() {
    ensure_renderer_running();

    let cfg_path = default_config_path();
    let config = load_config(&cfg_path);

    unsafe {
        let hinst = GetModuleHandleW(None).unwrap();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap(),
            hIcon: LoadIconW(None, IDI_APPLICATION).unwrap(),
            lpszClassName: w!("LuminaWallpaperUIRs"),
            ..Default::default()
        };
        RegisterClassExW(&wc);

        let hwnd = CreateWindowExW(
            Default::default(),
            w!("LuminaWallpaperUIRs"),
            w!("LuminaWallpaper Settings (Rust)"),
            WS_OVERLAPPEDWINDOW & !WS_MAXIMIZEBOX,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            560,
            420,
            None,
            None,
            hinst,
            None,
        )
        .unwrap();

        let font = GetStockObject(DEFAULT_GUI_FONT);
        let mk = |cls, text, style, x, y, w, h, id: usize| -> HWND {
            let c = CreateWindowExW(
                Default::default(),
                cls,
                text,
                WS_CHILD | WS_VISIBLE | style,
                x,
                y,
                w,
                h,
                hwnd,
                windows::Win32::UI::WindowsAndMessaging::HMENU(id as *mut _),
                hinst,
                None,
            )
            .unwrap();
            SendMessageW(c, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));
            c
        };

        mk(w!("STATIC"), w!("Wallpaper Library:"), Default::default(), 16, 14, 200, 20, 0);
        let list_lib = mk(w!("LISTBOX"), w!(""), WS_BORDER | WS_VSCROLL | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(LBS_NOTIFY as u32), 16, 36, 330, 220, ID_LIST_LIB);
        mk(w!("BUTTON"), w!("Import File..."), Default::default(), 360, 36, 165, 28, ID_BTN_IMPORT_FILE);
        mk(w!("BUTTON"), w!("Apply Wallpaper"), Default::default(), 360, 72, 165, 28, ID_BTN_APPLY);
        mk(w!("BUTTON"), w!("Play / Pause"), Default::default(), 360, 108, 165, 28, ID_BTN_PAUSE);

        mk(w!("STATIC"), w!("Fit Mode:"), Default::default(), 16, 268, 70, 18, 0);
        let combo_fit = mk(w!("COMBOBOX"), w!(""), windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(CBS_DROPDOWNLIST as u32), 16, 288, 120, 120, ID_COMBO_FIT);
        for item in [w!("fill"), w!("fit"), w!("stretch"), w!("center")] {
            SendMessageW(combo_fit, CB_ADDSTRING, WPARAM(0), LPARAM(item.as_ptr() as isize));
        }
        SendMessageW(combo_fit, CB_SETCURSEL, WPARAM(0), LPARAM(0));

        mk(w!("STATIC"), w!("Preset:"), Default::default(), 150, 268, 70, 18, 0);
        let combo_preset = mk(w!("COMBOBOX"), w!(""), windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(CBS_DROPDOWNLIST as u32), 150, 288, 130, 120, ID_COMBO_PRESET);
        for item in [w!("quality"), w!("balanced"), w!("low_memory")] {
            SendMessageW(combo_preset, CB_ADDSTRING, WPARAM(0), LPARAM(item.as_ptr() as isize));
        }
        SendMessageW(combo_preset, CB_SETCURSEL, WPARAM(1), LPARAM(0));

        let static_telemetry = mk(
            w!("STATIC"),
            w!("Memory Budget Monitor: connecting..."),
            WS_BORDER,
            16,
            324,
            509,
            48,
            ID_STATIC_TELEMETRY,
        );

        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAYICON,
            hIcon: LoadIconW(None, IDI_APPLICATION).unwrap(),
            ..Default::default()
        };
        let tip: Vec<u16> = "LuminaWallpaper (Rust)".encode_utf16().collect();
        nid.szTip[..tip.len()].copy_from_slice(&tip);
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);

        let _ = STATE.set(Mutex::new(UiState {
            hwnd,
            list_lib,
            combo_preset,
            combo_fit,
            static_telemetry,
            cfg_path,
            config,
            next_idx: 0,
        }));
        refresh_library();

        SetTimer(hwnd, TIMER_TELEMETRY, 1000, None);
        let _ = ShowWindow(hwnd, SW_SHOW);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

fn refresh_library() {
    if let Some(lock) = STATE.get() {
        let st = lock.lock().unwrap();
        unsafe {
            SendMessageW(st.list_lib, LB_RESETCONTENT, WPARAM(0), LPARAM(0));
            for e in &st.config.library {
                let label = HSTRING::from(format!("{} [{:?}]", e.title, e.kind));
                SendMessageW(st.list_lib, LB_ADDSTRING, WPARAM(0), LPARAM(label.as_ptr() as isize));
            }
        }
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_TRAYICON => {
            if lp.0 as u32 == WM_RBUTTONUP {
                let mut pt = POINT::default();
                let _ = GetCursorPos(&mut pt);
                if let Ok(menu) = CreatePopupMenu() {
                    let _ = AppendMenuW(menu, MF_STRING, ID_TRAY_OPEN, w!("Open Settings"));
                    let _ = AppendMenuW(menu, MF_STRING, ID_TRAY_PAUSE, w!("Play / Pause"));
                    let _ = AppendMenuW(menu, MF_STRING, ID_TRAY_NEXT, w!("Next Wallpaper"));
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
                    let _ = AppendMenuW(menu, MF_STRING, ID_TRAY_EXIT, w!("Exit"));
                    let _ = SetForegroundWindow(hwnd);
                    let _ = TrackPopupMenu(menu, TPM_RIGHTBUTTON, pt.x, pt.y, 0, hwnd, None);
                    let _ = DestroyMenu(menu);
                }
            } else if lp.0 as u32 == WM_LBUTTONDBLCLK {
                let _ = ShowWindow(hwnd, SW_SHOW);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wp.0 == TIMER_TELEMETRY {
                if let Some(resp) = send_ipc(&IpcCommand {
                    action: "get_telemetry".into(),
                    ..Default::default()
                }) {
                    if let Some(lock) = STATE.get() {
                        let st = lock.lock().unwrap();
                        let txt = HSTRING::from(format!("Live Budget Monitor: {}", resp.trim()));
                        let _ = SetWindowTextW(st.static_telemetry, &txt);
                    }
                }
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = ShowWindow(hwnd, SW_HIDE);
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = wp.0 & 0xFFFF;
            match id {
                ID_TRAY_OPEN => {
                    let _ = ShowWindow(hwnd, SW_SHOW);
                    let _ = SetForegroundWindow(hwnd);
                }
                ID_TRAY_PAUSE | ID_BTN_PAUSE => {
                    let _ = send_ipc(&IpcCommand {
                        action: "toggle_pause".into(),
                        ..Default::default()
                    });
                }
                ID_TRAY_NEXT => {
                    if let Some(lock) = STATE.get() {
                        let mut st = lock.lock().unwrap();
                        if !st.config.library.is_empty() {
                            st.next_idx = (st.next_idx + 1) % st.config.library.len();
                            let path = st.config.library[st.next_idx].path.clone();
                            let _ = send_ipc(&IpcCommand {
                                action: "set_wallpaper".into(),
                                monitor_id: "all".into(),
                                path,
                                ..Default::default()
                            });
                        }
                    }
                }
                ID_TRAY_EXIT => {
                    let _ = send_ipc(&IpcCommand {
                        action: "shutdown".into(),
                        ..Default::default()
                    });
                    let _ = DestroyWindow(hwnd);
                    PostQuitMessage(0);
                }
                ID_BTN_IMPORT_FILE => {
                    let mut buf = [0u16; 260];
                    let mut ofn = OPENFILENAMEW {
                        lStructSize: size_of::<OPENFILENAMEW>() as u32,
                        hwndOwner: hwnd,
                        lpstrFilter: w!("Media\0*.mp4;*.mkv;*.webm;*.gif\0All\0*.*\0"),
                        lpstrFile: PWSTR(buf.as_mut_ptr()),
                        nMaxFile: buf.len() as u32,
                        Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST,
                        ..Default::default()
                    };
                    if GetOpenFileNameW(&mut ofn).as_bool() {
                        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                        let path = String::from_utf16_lossy(&buf[..len]);
                        if let Some(lock) = STATE.get() {
                            let mut st = lock.lock().unwrap();
                            let title = PathBuf::from(&path)
                                .file_name()
                                .map(|s| s.to_string_lossy().to_string())
                                .unwrap_or_else(|| "Wallpaper".into());
                            let entry = WallpaperEntry {
                                id: (st.config.library.len() + 1).to_string(),
                                title,
                                kind: detect_media_kind(&path),
                                path,
                                source_url: String::new(),
                            };
                            st.config.library.push(entry);
                            let _ = save_config(&st.cfg_path, &st.config);
                        }
                        refresh_library();
                    }
                }
                ID_BTN_APPLY => {
                    if let Some(lock) = STATE.get() {
                        let st = lock.lock().unwrap();
                        let sel = SendMessageW(st.list_lib, LB_GETCURSEL, WPARAM(0), LPARAM(0)).0;
                        if sel >= 0 && (sel as usize) < st.config.library.len() {
                            let fit_idx = SendMessageW(st.combo_fit, CB_GETCURSEL, WPARAM(0), LPARAM(0)).0;
                            let fit_mode = ["fill", "fit", "stretch", "center"]
                                .get(fit_idx as usize)
                                .unwrap_or(&"fill")
                                .to_string();
                            let _ = send_ipc(&IpcCommand {
                                action: "set_wallpaper".into(),
                                monitor_id: "all".into(),
                                path: st.config.library[sel as usize].path.clone(),
                                fit_mode,
                                ..Default::default()
                            });
                        }
                    }
                }
                ID_COMBO_PRESET => {
                    let hi = (wp.0 >> 16) & 0xFFFF;
                    if hi == 1 {
                        if let Some(lock) = STATE.get() {
                            let st = lock.lock().unwrap();
                            let idx = SendMessageW(st.combo_preset, CB_GETCURSEL, WPARAM(0), LPARAM(0)).0;
                            let preset = ["quality", "balanced", "low_memory"]
                                .get(idx as usize)
                                .unwrap_or(&"balanced")
                                .to_string();
                            let _ = send_ipc(&IpcCommand {
                                action: "set_preset".into(),
                                preset,
                                ..Default::default()
                            });
                        }
                    }
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
