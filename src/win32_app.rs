use std::cell::RefCell;
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::time::Instant;

use tiny_skia::Pixmap;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, HMONITOR, MONITORINFO,
    MONITOR_DEFAULTTONULL, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::Shell::{
    SHQueryUserNotificationState, Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD,
    NIM_DELETE, NOTIFYICONDATAW, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetClassNameW, GetCursorPos, GetForegroundWindow, GetMessageW,
    GetSystemMetrics, GetTopWindow, GetWindow, GetWindowLongPtrW, GetWindowRect, IsIconic,
    IsWindowVisible, KillTimer, LoadCursorW, LoadIconW, LoadImageW, PostMessageW, PostQuitMessage,
    RegisterClassExW, RegisterWindowMessageW, SetForegroundWindow, SetTimer, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, TrackPopupMenu, TranslateMessage, EVENT_SYSTEM_FOREGROUND,
    EVENT_SYSTEM_MOVESIZEEND, GWLP_USERDATA, GWL_EXSTYLE, GW_HWNDNEXT, HICON, HWND_BOTTOM,
    HWND_NOTOPMOST, HWND_TOPMOST, IDC_HAND, IDI_APPLICATION, IMAGE_ICON, LR_SHARED, MA_NOACTIVATE,
    MF_CHECKED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MSG, SM_CXICON, SM_CXSMICON, SM_CYICON,
    SM_CYSMICON, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER,
    SW_SHOWNOACTIVATE, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RIGHTBUTTON, WINDOWPOS,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_CAPTURECHANGED, WM_COMMAND, WM_CONTEXTMENU,
    WM_DESTROY, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE,
    WM_MOUSEMOVE, WM_NULL, WM_RBUTTONUP, WM_TIMER, WM_USER, WM_WINDOWPOSCHANGING, WNDCLASSEXW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};

use crate::motion::{PetMotionController, ScreenMetrics, WorkArea};
use crate::renderer::LayeredPetRenderer;

const WM_TRAYICON: u32 = WM_USER + 1;
const WM_ZORDER_ACTIVITY: u32 = WM_USER + 2;

const TIMER_FRAME_ID: usize = 1;
const TIMER_ZORDER_ID: usize = 2;
const TIMER_FULLSCREEN_ID: usize = 3;

// 15 ms selaras dengan resolusi tick default Windows (15.625 ms) agar tetap ~60-64 FPS
// tanpa meleset ke 2 tick (~32 FPS) dan tanpa menaikkan timeBeginPeriod.
const FRAME_INTERVAL_MS: u32 = 15;
const FULLSCREEN_POLL_MS: u32 = 300;
const ZORDER_DEBOUNCE_MS: u32 = 50;

const IDM_ALWAYS_ON_TOP: usize = 1001;
const IDM_PAUSE: usize = 1002;
const IDM_EXIT: usize = 1003;

const SHELL_CLASS_PROGMAN: &[u16] = &[b'P' as u16, b'r' as u16, b'o' as u16, b'g' as u16, b'm' as u16, b'a' as u16, b'n' as u16];
const SHELL_CLASS_WORKERW: &[u16] = &[b'W' as u16, b'o' as u16, b'r' as u16, b'k' as u16, b'e' as u16, b'r' as u16, b'W' as u16];
const SHELL_CLASS_TRAY: &[u16] = &[
    b'S' as u16, b'h' as u16, b'e' as u16, b'l' as u16, b'l' as u16, b'_' as u16, b'T' as u16,
    b'r' as u16, b'a' as u16, b'y' as u16, b'W' as u16, b'n' as u16, b'd' as u16,
];
const SHELL_CLASS_SECONDARY_TRAY: &[u16] = &[
    b'S' as u16, b'h' as u16, b'e' as u16, b'l' as u16, b'l' as u16, b'_' as u16, b'S' as u16,
    b'e' as u16, b'c' as u16, b'o' as u16, b'n' as u16, b'd' as u16, b'a' as u16, b'r' as u16,
    b'y' as u16, b'T' as u16, b'r' as u16, b'a' as u16, b'y' as u16, b'W' as u16, b'n' as u16,
    b'd' as u16,
];

static MAIN_HWND: AtomicIsize = AtomicIsize::new(0);
static TASKBAR_CREATED_MSG: AtomicU32 = AtomicU32::new(0);

struct WindowZOrderWatcher {
    foreground_hook: HWINEVENTHOOK,
    move_size_hook: HWINEVENTHOOK,
}

impl WindowZOrderWatcher {
    fn new() -> Self {
        Self {
            foreground_hook: HWINEVENTHOOK::default(),
            move_size_hook: HWINEVENTHOOK::default(),
        }
    }

    fn start(&mut self) {
        if !self.foreground_hook.is_invalid() || !self.move_size_hook.is_invalid() {
            return;
        }
        let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
        unsafe {
            self.foreground_hook = SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                None,
                Some(win_event_proc),
                0,
                0,
                flags,
            );
            self.move_size_hook = SetWinEventHook(
                EVENT_SYSTEM_MOVESIZEEND,
                EVENT_SYSTEM_MOVESIZEEND,
                None,
                Some(win_event_proc),
                0,
                0,
                flags,
            );
        }
    }

    fn stop(&mut self) {
        unsafe {
            if !self.foreground_hook.is_invalid() {
                let _ = UnhookWinEvent(self.foreground_hook);
                self.foreground_hook = HWINEVENTHOOK::default();
            }
            if !self.move_size_hook.is_invalid() {
                let _ = UnhookWinEvent(self.move_size_hook);
                self.move_size_hook = HWINEVENTHOOK::default();
            }
        }
    }
}

impl Drop for WindowZOrderWatcher {
    fn drop(&mut self) {
        self.stop();
    }
}

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    _event: u32,
    _hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _id_event_thread: u32,
    _dwms_event_time: u32,
) {
    let raw = MAIN_HWND.load(Ordering::Relaxed);
    if raw != 0 {
        let _ = PostMessageW(
            HWND(raw as *mut c_void),
            WM_ZORDER_ACTIVITY,
            WPARAM(0),
            LPARAM(0),
        );
    }
}

struct PetApp {
    motion: PetMotionController,
    renderer: LayeredPetRenderer,
    z_order_watcher: WindowZOrderWatcher,
    last_metrics: ScreenMetrics,
    last_tick: Instant,
    is_paused: bool,
    is_always_on_top: bool,
    is_forcing_reset: bool,
    is_fullscreen_covered: bool,
    frame_timer_active: bool,
}

impl PetApp {
    fn sync_frame_timer(&mut self, hwnd: HWND) {
        let hidden_behind_fullscreen = self.is_fullscreen_covered && !self.is_always_on_top;
        let should_run =
            (!self.is_paused || self.motion.is_interacting()) && !hidden_behind_fullscreen;

        if should_run && !self.frame_timer_active {
            self.last_tick = Instant::now();
            unsafe {
                SetTimer(hwnd, TIMER_FRAME_ID, FRAME_INTERVAL_MS, None);
            }
            self.frame_timer_active = true;
        } else if !should_run && self.frame_timer_active {
            unsafe {
                let _ = KillTimer(hwnd, TIMER_FRAME_ID);
            }
            self.frame_timer_active = false;
        }
    }

    fn sync_screen_metrics(&mut self, hwnd: HWND, use_pet_center: bool) {
        let anchor = if use_pet_center {
            let (cx, cy) = self.motion.center_point();
            POINT { x: cx, y: cy }
        } else {
            POINT { x: 0, y: 0 }
        };

        let (metrics, is_fullscreen) = get_effective_screen_metrics(hwnd, anchor);
        let fullscreen_changed = self.is_fullscreen_covered != is_fullscreen;
        self.is_fullscreen_covered = is_fullscreen;

        if metrics != self.last_metrics {
            self.last_metrics = metrics;
            self.motion.apply_screen_metrics(metrics, false);
            if !(self.is_fullscreen_covered && !self.is_always_on_top) {
                let _ = self.renderer.render(hwnd, &self.motion);
            }
        }

        if fullscreen_changed || self.motion.is_interacting() {
            self.sync_frame_timer(hwnd);
        }
    }
}

/// Menjalankan `SetWindowPos` tanpa menahan borrow `RefCell<PetApp>` agar re-entrancy
/// `WM_WINDOWPOSCHANGING` selalu aman dari aliasing `&mut`.
unsafe fn apply_z_order_safe(hwnd: HWND, cell_ptr: *const RefCell<PetApp>, force_reset: bool) {
    let is_always_on_top = {
        let mut app = (*cell_ptr).borrow_mut();
        let top = app.is_always_on_top;
        if !top || force_reset {
            app.is_forcing_reset = true;
        }
        top
    };

    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER;

    if is_always_on_top {
        if force_reset {
            let _ = SetWindowPos(hwnd, HWND_NOTOPMOST, 0, 0, 0, 0, flags);
            let _ = SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, flags);
        } else {
            let _ = SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, flags);
        }
    } else {
        let _ = SetWindowPos(hwnd, HWND_NOTOPMOST, 0, 0, 0, 0, flags);
        let _ = SetWindowPos(hwnd, HWND_BOTTOM, 0, 0, 0, 0, flags);
    }

    let current_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<PetApp>;
    if !current_ptr.is_null() {
        (*current_ptr).borrow_mut().is_forcing_reset = false;
    }
}

unsafe fn set_always_on_top_safe(hwnd: HWND, cell_ptr: *const RefCell<PetApp>, enabled: bool) {
    {
        let mut app = (*cell_ptr).borrow_mut();
        app.is_always_on_top = enabled;
        let _ = KillTimer(hwnd, TIMER_ZORDER_ID);
        if enabled {
            app.z_order_watcher.start();
        } else {
            app.z_order_watcher.stop();
        }
        app.sync_frame_timer(hwnd);
    }
    apply_z_order_safe(hwnd, cell_ptr, enabled);
}

unsafe fn show_context_menu(hwnd: HWND, cell_ptr: *const RefCell<PetApp>) {
    let (is_always_on_top, is_paused) = {
        let mut app = (*cell_ptr).borrow_mut();
        app.is_forcing_reset = true;
        (app.is_always_on_top, app.is_paused)
    };

    let Ok(menu) = CreatePopupMenu() else {
        (*cell_ptr).borrow_mut().is_forcing_reset = false;
        return;
    };

    let on_top_flags = MF_STRING
        | if is_always_on_top {
            MF_CHECKED
        } else {
            MF_UNCHECKED
        };
    let _ = AppendMenuW(menu, on_top_flags, IDM_ALWAYS_ON_TOP, w!("Always on Top"));

    let pause_text = if is_paused {
        w!("Resume")
    } else {
        w!("Pause")
    };
    let _ = AppendMenuW(menu, MF_STRING, IDM_PAUSE, pause_text);
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(menu, MF_STRING, IDM_EXIT, w!("Keluar"));

    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);

    let prev_fg = GetForegroundWindow();
    let _ = SetForegroundWindow(hwnd);
    let _ = TrackPopupMenu(
        menu,
        TPM_RIGHTBUTTON | TPM_BOTTOMALIGN | TPM_LEFTALIGN,
        pt.x,
        pt.y,
        0,
        hwnd,
        None,
    );
    let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
    let _ = DestroyMenu(menu);

    // Kembalikan fokus ke window sebelumnya (mis. aplikasi fullscreen) jika menu ditutup tanpa
    // mengklik window lain, agar pet tidak tertinggal sebagai foreground window.
    if !prev_fg.is_invalid() && prev_fg != hwnd && GetForegroundWindow() == hwnd {
        let _ = SetForegroundWindow(prev_fg);
    }

    let current_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<PetApp>;
    if !current_ptr.is_null() {
        let should_send_bottom = {
            let mut app = (*current_ptr).borrow_mut();
            app.is_forcing_reset = false;
            !app.is_always_on_top
        };
        if should_send_bottom {
            apply_z_order_safe(hwnd, current_ptr, false);
        }
    }
}

pub fn run(sprite: Pixmap) -> Result<(), String> {
    let orig_w = sprite.width();
    let orig_h = sprite.height();
    let (initial_metrics, initial_fullscreen) =
        get_effective_screen_metrics(HWND::default(), POINT { x: 0, y: 0 });

    let motion = PetMotionController::new(orig_w, orig_h, initial_metrics, 0.085);
    let renderer = LayeredPetRenderer::new(sprite)?;

    let app = Box::new(RefCell::new(PetApp {
        motion,
        renderer,
        z_order_watcher: WindowZOrderWatcher::new(),
        last_metrics: initial_metrics,
        last_tick: Instant::now(),
        is_paused: false,
        is_always_on_top: false,
        is_forcing_reset: false,
        is_fullscreen_covered: initial_fullscreen,
        frame_timer_active: false,
    }));

    unsafe {
        let taskbar_msg = RegisterWindowMessageW(w!("TaskbarCreated"));
        TASKBAR_CREATED_MSG.store(taskbar_msg, Ordering::Relaxed);

        let hmodule =
            GetModuleHandleW(None).map_err(|e| format!("GetModuleHandleW gagal: {e}"))?;
        let hinstance = HINSTANCE(hmodule.0);
        let class_name = w!("DesktopPetOverlayClass");

        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance,
            hIcon: load_app_icon(hinstance, false),
            hIconSm: load_app_icon(hinstance, true),
            hCursor: LoadCursorW(None, IDC_HAND).unwrap_or_default(),
            lpszClassName: class_name,
            ..Default::default()
        };

        if RegisterClassExW(&wc) == 0 {
            return Err("RegisterClassExW gagal".to_string());
        }

        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name,
            w!("FemmeRomba"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            hinstance,
            None,
        )
        .map_err(|e| format!("CreateWindowExW gagal: {e}"))?;

        MAIN_HWND.store(hwnd.0 as isize, Ordering::SeqCst);

        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER;
        let _ = SetWindowPos(hwnd, HWND_NOTOPMOST, 0, 0, 0, 0, flags);
        let _ = SetWindowPos(hwnd, HWND_BOTTOM, 0, 0, 0, 0, flags);

        let init_render = {
            let mut app_ref = app.borrow_mut();
            let PetApp {
                ref motion,
                ref mut renderer,
                ..
            } = *app_ref;
            let res = renderer.render(hwnd, motion);
            app_ref.last_tick = Instant::now();
            res
        };
        if let Err(err) = init_render {
            MAIN_HWND.store(0, Ordering::SeqCst);
            let _ = DestroyWindow(hwnd);
            return Err(err);
        }

        let app_ptr = Box::into_raw(app);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, app_ptr as isize);

        add_tray_icon(hwnd);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        (*app_ptr).borrow_mut().sync_frame_timer(hwnd);
        SetTimer(hwnd, TIMER_FULLSCREEN_ID, FULLSCREEN_POLL_MS, None);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    Ok(())
}

fn is_shell_class(buf: &[u16]) -> bool {
    buf == SHELL_CLASS_PROGMAN
        || buf == SHELL_CLASS_WORKERW
        || buf == SHELL_CLASS_TRAY
        || buf == SHELL_CLASS_SECONDARY_TRAY
}

unsafe fn is_window_cloaked(hwnd: HWND) -> bool {
    let mut cloaked: u32 = 0;
    DwmGetWindowAttribute(
        hwnd,
        DWMWA_CLOAKED,
        (&mut cloaked as *mut u32).cast::<c_void>(),
        size_of::<u32>() as u32,
    )
    .is_ok()
        && cloaked != 0
}

unsafe fn find_topmost_app_window_on_monitor(
    self_hwnd: HWND,
    target_hmon: HMONITOR,
) -> Option<HWND> {
    let mut cur = GetTopWindow(None).ok()?;
    while !cur.is_invalid() {
        if cur != self_hwnd
            && IsWindowVisible(cur).as_bool()
            && !IsIconic(cur).as_bool()
            && !is_window_cloaked(cur)
        {
            let ex_style = GetWindowLongPtrW(cur, GWL_EXSTYLE) as u32;
            let is_tool = (ex_style & WS_EX_TOOLWINDOW.0) != 0;
            if !is_tool && MonitorFromWindow(cur, MONITOR_DEFAULTTONULL) == target_hmon {
                let mut class_buf = [0u16; 64];
                let len = GetClassNameW(cur, &mut class_buf);
                if len > 0 {
                    let slice = &class_buf[..len as usize];
                    if slice == SHELL_CLASS_PROGMAN || slice == SHELL_CLASS_WORKERW {
                        return None;
                    }
                    if slice == SHELL_CLASS_TRAY || slice == SHELL_CLASS_SECONDARY_TRAY {
                        cur = GetWindow(cur, GW_HWNDNEXT).unwrap_or_default();
                        continue;
                    }
                }
                let mut rect = RECT::default();
                if GetWindowRect(cur, &mut rect).is_ok()
                    && (rect.right - rect.left) > 1
                    && (rect.bottom - rect.top) > 1
                {
                    return Some(cur);
                }
            }
        }
        cur = GetWindow(cur, GW_HWNDNEXT).unwrap_or_default();
    }
    None
}

fn is_fullscreen_active(self_hwnd: HWND, target_hmon: HMONITOR, mon: &RECT) -> bool {
    unsafe {
        let fg = GetForegroundWindow();
        let fg_is_self = !fg.is_invalid() && fg == self_hwnd;

        // Jika fokus sedang berada pada pet sendiri (mis. sesaat setelah menu konteks / drag),
        // periksa window aplikasi teratas yang berada tepat di belakang pet pada monitor yang sama.
        let target_win = if fg.is_invalid() || fg_is_self {
            find_topmost_app_window_on_monitor(self_hwnd, target_hmon)
        } else {
            Some(fg)
        };

        let target_on_mon = target_win
            .is_some_and(|w| MonitorFromWindow(w, MONITOR_DEFAULTTONULL) == target_hmon);

        if let Ok(state) = SHQueryUserNotificationState() {
            if (state == QUNS_RUNNING_D3D_FULL_SCREEN || state == QUNS_PRESENTATION_MODE)
                && (target_win.is_none() || target_on_mon)
            {
                return true;
            }
        }

        let Some(win) = target_win else {
            return false;
        };

        if !target_on_mon
            || !IsWindowVisible(win).as_bool()
            || IsIconic(win).as_bool()
            || is_window_cloaked(win)
        {
            return false;
        }

        let mut class_buf = [0u16; 64];
        let len = GetClassNameW(win, &mut class_buf);
        if len > 0 && is_shell_class(&class_buf[..len as usize]) {
            return false;
        }

        let mut rect = RECT::default();
        if GetWindowRect(win, &mut rect).is_ok() {
            return rect.left <= mon.left + 2
                && rect.top <= mon.top + 2
                && rect.right >= mon.right - 2
                && rect.bottom >= mon.bottom - 2;
        }
    }
    false
}

fn get_effective_screen_metrics(self_hwnd: HWND, anchor: POINT) -> (ScreenMetrics, bool) {
    unsafe {
        let hmon = MonitorFromPoint(anchor, MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };

        if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            let mon = mi.rcMonitor;
            let fullscreen = is_fullscreen_active(self_hwnd, hmon, &mon);
            let active_rect = if fullscreen { mon } else { mi.rcWork };

            return (
                ScreenMetrics {
                    work_area: WorkArea {
                        left: active_rect.left,
                        top: active_rect.top,
                        right: active_rect.right,
                        bottom: active_rect.bottom,
                    },
                    monitor_height: (mon.bottom - mon.top).max(1),
                },
                fullscreen,
            );
        }
    }

    (
        ScreenMetrics {
            work_area: WorkArea {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            },
            monitor_height: 1080,
        },
        false,
    )
}

fn load_app_icon(hinstance: HINSTANCE, small: bool) -> HICON {
    unsafe {
        let (cx, cy) = if small {
            (
                GetSystemMetrics(SM_CXSMICON).max(16),
                GetSystemMetrics(SM_CYSMICON).max(16),
            )
        } else {
            (
                GetSystemMetrics(SM_CXICON).max(32),
                GetSystemMetrics(SM_CYICON).max(32),
            )
        };

        if let Ok(handle) = LoadImageW(
            hinstance,
            PCWSTR(std::ptr::without_provenance(1)),
            IMAGE_ICON,
            cx,
            cy,
            LR_SHARED,
        ) {
            if !handle.is_invalid() {
                return HICON(handle.0);
            }
        }

        LoadIconW(None, IDI_APPLICATION).unwrap_or_default()
    }
}

fn build_tray_data(hwnd: HWND) -> NOTIFYICONDATAW {
    let hinstance = unsafe {
        GetModuleHandleW(None)
            .map(|m| HINSTANCE(m.0))
            .unwrap_or_default()
    };

    let mut nid = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_TRAYICON,
        hIcon: load_app_icon(hinstance, true),
        ..Default::default()
    };

    for (dst, src) in nid.szTip.iter_mut().zip("FemmeRomba".encode_utf16()) {
        *dst = src;
    }
    nid
}

fn add_tray_icon(hwnd: HWND) {
    let nid = build_tray_data(hwnd);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);
    }
}

fn remove_tray_icon(hwnd: HWND) {
    let nid = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        ..Default::default()
    };
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut RefCell<PetApp>;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    let taskbar_msg = TASKBAR_CREATED_MSG.load(Ordering::Relaxed);
    if taskbar_msg != 0 && msg == taskbar_msg {
        add_tray_icon(hwnd);
        return LRESULT(0);
    }

    match msg {
        WM_RBUTTONUP => {
            show_context_menu(hwnd, ptr);
            LRESULT(0)
        }

        WM_TRAYICON => {
            let event = (lparam.0 & 0xFFFF) as u32;
            if event == WM_RBUTTONUP || event == WM_CONTEXTMENU || event == WM_LBUTTONUP {
                show_context_menu(hwnd, ptr);
            }
            LRESULT(0)
        }

        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),

        WM_LBUTTONDOWN => {
            SetCapture(hwnd);
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let mut app = (*ptr).borrow_mut();
            app.last_tick = Instant::now();
            app.motion.start_drag(pt.x, pt.y);
            app.sync_frame_timer(hwnd);
            LRESULT(0)
        }

        WM_MOUSEMOVE => {
            let mut app = (*ptr).borrow_mut();
            if app.motion.is_dragging() {
                let mut pt = POINT::default();
                let _ = GetCursorPos(&mut pt);
                app.motion.update_drag(pt.x, pt.y);
            }
            LRESULT(0)
        }

        WM_LBUTTONUP => {
            let was_dragging = (*ptr).borrow().motion.is_dragging();
            if was_dragging {
                let _ = ReleaseCapture();
                let mut app = (*ptr).borrow_mut();
                if app.motion.is_dragging() {
                    app.sync_screen_metrics(hwnd, true);
                    app.motion.end_drag();
                    app.sync_frame_timer(hwnd);
                }
            }
            LRESULT(0)
        }

        WM_CAPTURECHANGED => {
            let mut app = (*ptr).borrow_mut();
            if app.motion.is_dragging() {
                app.sync_screen_metrics(hwnd, true);
                app.motion.end_drag();
                app.sync_frame_timer(hwnd);
            }
            LRESULT(0)
        }

        WM_WINDOWPOSCHANGING => {
            if lparam.0 != 0 {
                if let Ok(app) = (*ptr).try_borrow() {
                    if !app.is_forcing_reset {
                        let pos = &mut *(lparam.0 as *mut WINDOWPOS);
                        if (pos.flags & SWP_NOZORDER).0 == 0 {
                            pos.hwndInsertAfter = if app.is_always_on_top {
                                HWND_TOPMOST
                            } else {
                                HWND_BOTTOM
                            };
                        }
                    }
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }

        WM_ZORDER_ACTIVITY => {
            // Debounce sinkronisasi layar & z-order agar rentetan event foreground tidak spam API
            SetTimer(hwnd, TIMER_ZORDER_ID, ZORDER_DEBOUNCE_MS, None);
            LRESULT(0)
        }

        WM_TIMER => {
            match wparam.0 {
                TIMER_FRAME_ID => {
                    let mut app = (*ptr).borrow_mut();
                    let now = Instant::now();
                    let dt = now.duration_since(app.last_tick).as_secs_f32();
                    app.last_tick = now;

                    let paused = app.is_paused;
                    if !paused || app.motion.is_interacting() {
                        app.motion.update(dt, paused);
                        let PetApp {
                            ref motion,
                            ref mut renderer,
                            ..
                        } = *app;
                        let _ = renderer.render(hwnd, motion);
                    }
                    app.sync_frame_timer(hwnd);
                }
                TIMER_ZORDER_ID => {
                    let _ = KillTimer(hwnd, TIMER_ZORDER_ID);
                    let need_zorder = {
                        let mut app = (*ptr).borrow_mut();
                        let use_center = !app.motion.is_dragging();
                        app.sync_screen_metrics(hwnd, use_center);
                        app.is_always_on_top
                    };
                    if need_zorder {
                        apply_z_order_safe(hwnd, ptr, true);
                    }
                }
                TIMER_FULLSCREEN_ID => {
                    let mut app = (*ptr).borrow_mut();
                    if !app.motion.is_dragging() {
                        app.sync_screen_metrics(hwnd, true);
                    }
                }
                _ => {}
            }
            LRESULT(0)
        }

        WM_DISPLAYCHANGE | WM_DPICHANGED => {
            let is_top = {
                let mut app = (*ptr).borrow_mut();
                app.sync_screen_metrics(hwnd, true);
                app.is_always_on_top
            };
            apply_z_order_safe(hwnd, ptr, is_top);
            LRESULT(0)
        }

        WM_COMMAND => {
            match wparam.0 & 0xFFFF {
                IDM_ALWAYS_ON_TOP => {
                    let next_state = !(*ptr).borrow().is_always_on_top;
                    set_always_on_top_safe(hwnd, ptr, next_state);
                }
                IDM_PAUSE => {
                    let mut app = (*ptr).borrow_mut();
                    app.is_paused = !app.is_paused;
                    app.last_tick = Instant::now();
                    app.sync_frame_timer(hwnd);
                }
                IDM_EXIT => {
                    // Tidak ada borrow aktif saat DestroyWindow memicu WM_DESTROY secara sinkron
                    let _ = DestroyWindow(hwnd);
                }
                _ => {}
            }
            LRESULT(0)
        }

        WM_DESTROY => {
            let _ = KillTimer(hwnd, TIMER_FRAME_ID);
            let _ = KillTimer(hwnd, TIMER_ZORDER_ID);
            let _ = KillTimer(hwnd, TIMER_FULLSCREEN_ID);
            remove_tray_icon(hwnd);
            MAIN_HWND.store(0, Ordering::SeqCst);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Box::from_raw(ptr));
            PostQuitMessage(0);
            LRESULT(0)
        }

        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}