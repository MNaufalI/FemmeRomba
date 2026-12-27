#![windows_subsystem = "windows"]

mod motion;
mod physics;
mod renderer;
mod win32_app;

use windows::core::{w, PCWSTR};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    DPI_AWARENESS_CONTEXT_SYSTEM_AWARE,
};
use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};

const EMBEDDED_SPRITE: &[u8] = include_bytes!("../assets/femme.gif");

fn main() {
    unsafe {
        if SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).is_err() {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_SYSTEM_AWARE);
        }
    }

    if let Err(err) = run_app() {
        show_error_dialog(&err);
    }
}

fn run_app() -> Result<(), String> {
    let sprite = renderer::decode_sprite_bgra(EMBEDDED_SPRITE)?;
    win32_app::run(sprite)
}

fn show_error_dialog(message: &str) {
    let wide: Vec<u16> = message.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(wide.as_ptr()),
            w!("Desktop Pet Error"),
            MB_OK | MB_ICONERROR,
        );
    }
}