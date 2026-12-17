use std::ffi::c_void;
use std::io;
use std::path::Path;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, POINT, RECT};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, SetActiveWindow};
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::System::Threading::{
    AttachThreadInput, GetCurrentThreadId, OpenProcess, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, CopyImage, DestroyCursor, EnumWindows, GA_ROOT, GetAncestor, GetCursorPos,
    GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, HCURSOR, IDC_ARROW, IDC_CROSS, IMAGE_CURSOR, LoadCursorW,
    LR_COPYRETURNORG, OCR_NORMAL, SetSystemCursor, SW_SHOW, WindowFromPoint,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, HWND_NOTOPMOST, HWND_TOP, HWND_TOPMOST, IsWindowVisible, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetForegroundWindow, SetWindowPos, ShowWindow,
    WS_EX_TOPMOST,
};
use windows_sys::core::PWSTR;

#[derive(Clone, Debug)]
pub struct WindowInfo {
    pub hwnd: usize,
    pub pid: u32,
    pub title: String,
    pub process: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub topmost: bool,
    pub foreground: bool,
}

pub fn list_windows() -> Vec<WindowInfo> {
    let mut windows: Vec<WindowInfo> = Vec::new();
    let current_pid = unsafe { GetCurrentProcessId() };
    let foreground = unsafe { GetForegroundWindow() } as usize;

    unsafe {
        EnumWindows(
            Some(collect_window),
            &mut windows as *mut Vec<WindowInfo> as LPARAM,
        );
    }

    windows.retain(|window| window.pid != current_pid);
    for window in &mut windows {
        window.foreground = window.hwnd == foreground;
    }
    windows.sort_by(|a, b| {
        b.topmost
            .cmp(&a.topmost)
            .then_with(|| b.foreground.cmp(&a.foreground))
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
    });

    windows
}

pub fn set_topmost(hwnd: usize, topmost: bool) -> Result<(), String> {
    let insert_after = if topmost {
        HWND_TOPMOST
    } else {
        HWND_NOTOPMOST
    };
    let ok = unsafe {
        SetWindowPos(
            hwnd as HWND,
            insert_after,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )
    };

    if ok == 0 {
        Err(operation_error("设置窗口置顶状态"))
    } else {
        Ok(())
    }
}

pub fn set_bounds(hwnd: usize, x: i32, y: i32, width: i32, height: i32) -> Result<(), String> {
    if width <= 0 || height <= 0 {
        return Err("宽度和高度必须大于 0".to_string());
    }

    let ok = unsafe {
        SetWindowPos(
            hwnd as HWND,
            HWND_TOP,
            x,
            y,
            width,
            height,
            SWP_NOZORDER | SWP_NOACTIVATE,
        )
    };

    if ok == 0 {
        Err(operation_error("设置窗口位置和尺寸"))
    } else {
        Ok(())
    }
}

unsafe extern "system" fn collect_window(hwnd: HWND, lparam: LPARAM) -> i32 {
    let windows = unsafe { &mut *(lparam as *mut Vec<WindowInfo>) };

    if unsafe { IsWindowVisible(hwnd) == 0 } {
        return 1;
    }

    let Some(title) = (unsafe { window_title(hwnd) }) else {
        return 1;
    };

    let Some(rect) = (unsafe { window_rect(hwnd) }) else {
        return 1;
    };

    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    if width <= 0 || height <= 0 {
        return 1;
    }

    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    if pid == 0 {
        return 1;
    }

    let style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };

    windows.push(WindowInfo {
        hwnd: hwnd as usize,
        pid,
        title,
        process: process_name(pid),
        x: rect.left,
        y: rect.top,
        width,
        height,
        topmost: style & WS_EX_TOPMOST as isize != 0,
        foreground: false,
    });

    1
}

unsafe fn window_title(hwnd: HWND) -> Option<String> {
    let length = unsafe { GetWindowTextLengthW(hwnd) };
    if length <= 0 {
        return None;
    }

    let mut buffer = vec![0u16; length as usize + 1];
    let read = unsafe { GetWindowTextW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32) };
    if read <= 0 {
        return None;
    }

    Some(String::from_utf16_lossy(&buffer[..read as usize]))
}

unsafe fn window_rect(hwnd: HWND) -> Option<RECT> {
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    if unsafe { GetWindowRect(hwnd, &mut rect) } == 0 {
        return None;
    }

    Some(rect)
}

fn process_name(pid: u32) -> String {
    unsafe {
        let handle: HANDLE = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() || handle == usize::MAX as *mut c_void {
            return format!("PID {pid}");
        }

        let mut buffer = [0u16; 260];
        let mut length = buffer.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            buffer.as_mut_ptr() as PWSTR,
            &mut length,
        );
        CloseHandle(handle);

        if ok == 0 || length == 0 || length > buffer.len() as u32 {
            return format!("PID {pid}");
        }

        let path = String::from_utf16_lossy(&buffer[..length as usize]);
        Path::new(&path)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| format!("PID {pid}"))
    }
}

fn window_from_point(point: POINT) -> Option<usize> {
    let hwnd = unsafe { WindowFromPoint(point) };
    if hwnd.is_null() {
        return None;
    }
    let root = unsafe { GetAncestor(hwnd, GA_ROOT) };
    let root = if root.is_null() { hwnd } else { root };
    if unsafe { IsWindowVisible(root) } == 0 || unsafe { GetWindowTextLengthW(root) } <= 0 {
        return None;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(root, &mut pid) };
    if pid == unsafe { GetCurrentProcessId() } {
        return None;
    }
    Some(root as usize)
}

pub fn pick_window_at_cursor() -> Option<usize> {
    let mut point = POINT { x: 0, y: 0 };
    if unsafe { GetCursorPos(&mut point) } == 0 {
        return None;
    }
    window_from_point(point)
}

pub fn is_key_down(key: u16) -> bool {
    unsafe { (GetAsyncKeyState(key as i32) as u16) & 0x8000 != 0 }
}

pub fn enable_global_crosshair() -> Option<usize> {
    unsafe {
        let cross = CopyImage(
            LoadCursorW(std::ptr::null_mut(), IDC_CROSS) as HANDLE,
            IMAGE_CURSOR,
            0,
            0,
            LR_COPYRETURNORG,
        ) as HCURSOR;
        if cross.is_null() {
            return None;
        }
        let original = CopyImage(
            LoadCursorW(std::ptr::null_mut(), IDC_ARROW) as HANDLE,
            IMAGE_CURSOR,
            0,
            0,
            LR_COPYRETURNORG,
        ) as HCURSOR;
        if original.is_null() {
            DestroyCursor(cross);
            return None;
        }
        if SetSystemCursor(cross, OCR_NORMAL) == 0 {
            DestroyCursor(cross);
            DestroyCursor(original);
            return None;
        }
        Some(original as usize)
    }
}

pub fn restore_global_crosshair(original: usize) {
    let original = original as HCURSOR;
    unsafe {
        if SetSystemCursor(original, OCR_NORMAL) == 0 {
            DestroyCursor(original);
        }
    }
}

pub fn current_process_foreground_window() -> Option<usize> {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_null() {
        return None;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    (pid == unsafe { GetCurrentProcessId() }).then_some(hwnd as usize)
}

pub fn focus_window(hwnd: usize) {
    unsafe {
        let foreground = GetForegroundWindow();
        let foreground_thread = if foreground.is_null() {
            0
        } else {
            GetWindowThreadProcessId(foreground, std::ptr::null_mut())
        };
        let current_thread = GetCurrentThreadId();
        let attached = foreground_thread != 0
            && foreground_thread != current_thread
            && AttachThreadInput(current_thread, foreground_thread, 1) != 0;

        ShowWindow(hwnd as HWND, SW_SHOW);
        BringWindowToTop(hwnd as HWND);
        SetForegroundWindow(hwnd as HWND);
        SetActiveWindow(hwnd as HWND);

        if attached {
            AttachThreadInput(current_thread, foreground_thread, 0);
        }
    }
}

fn operation_error(action: &str) -> String {
    let error = io::Error::last_os_error();
    format!("{action}失败：{}", error)
}
