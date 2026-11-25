//! Windows: DWM calls winit doesn't expose.

use windows_sys::Win32::Graphics::Dwm::DwmExtendFrameIntoClientArea;
use windows_sys::Win32::UI::Controls::MARGINS;
use windows_sys::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

/// Taskbar identity of the process (must run before the first window).
pub fn set_app_user_model_id(id: &str) {
    let wide: Vec<u16> = id.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `wide` is a NUL-terminated UTF-16 string that outlives the call;
    // the function copies it.
    #[allow(unsafe_code)]
    let hr = unsafe { SetCurrentProcessExplicitAppUserModelID(wide.as_ptr()) };
    if hr != 0 {
        tracing::debug!(hr, "SetCurrentProcessExplicitAppUserModelID failed");
    }
}

/// `extend`: frame over the whole client area ("sheet of glass"), or back to none.
pub fn extend_frame_into_client_area(window: &winit::window::Window, extend: bool) {
    let Ok(handle) = window.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(h) = handle.as_raw() else {
        return;
    };
    // -1 on every side: "sheet of glass" over the whole client area.
    let m = if extend { -1 } else { 0 };
    let margins = MARGINS {
        cxLeftWidth: m,
        cxRightWidth: m,
        cyTopHeight: m,
        cyBottomHeight: m,
    };
    // SAFETY: `h.hwnd` is the live window handle owned by `window` (borrowed for
    // this call), and `margins` is a valid, initialized struct on the stack.
    #[allow(unsafe_code)]
    let hr = unsafe { DwmExtendFrameIntoClientArea(h.hwnd.get() as _, &margins) };
    if hr != 0 {
        tracing::debug!(hr, "DwmExtendFrameIntoClientArea failed");
    }
}

/// Stops DWM from painting the native caption (title, icon, min/max/close)
/// of our custom-frame window. The window keeps `WS_CAPTION` (shadow, snap)
/// and DWM still draws that caption behind the client area: invisible while
/// opaque, but a translucent window shows it as a ghost of our own title bar.
pub fn hide_native_caption(window: &winit::window::Window) {
    use windows_sys::Win32::UI::Controls::{
        SetWindowThemeAttribute, WTA_NONCLIENT, WTA_OPTIONS, WTNCA_NODRAWCAPTION, WTNCA_NODRAWICON,
        WTNCA_NOSYSMENU,
    };
    let Ok(handle) = window.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(h) = handle.as_raw() else {
        return;
    };
    let flags = WTNCA_NODRAWCAPTION | WTNCA_NODRAWICON | WTNCA_NOSYSMENU;
    let options = WTA_OPTIONS {
        dwFlags: flags,
        dwMask: flags,
    };
    // SAFETY: `h.hwnd` is the live window handle owned by `window` (borrowed for
    // this call); `options` is a valid WTA_OPTIONS on the stack and the size
    // passed matches it.
    #[allow(unsafe_code)]
    let hr = unsafe {
        SetWindowThemeAttribute(
            h.hwnd.get() as _,
            WTA_NONCLIENT,
            std::ptr::from_ref(&options).cast(),
            std::mem::size_of::<WTA_OPTIONS>() as u32,
        )
    };
    if hr != 0 {
        tracing::debug!(hr, "SetWindowThemeAttribute failed");
    }
}
