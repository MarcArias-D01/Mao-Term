//! OS-specific window tweaks (kept out of the rest of the app).

#[cfg(windows)]
mod windows;

/// The app icon for the window (title bar / Alt+Tab / taskbar).
/// Windows: the `.ico` embedded in the exe by build.rs (every size, crisp).
/// Elsewhere: a 64 px copy (Wayland ignores window icons; X11 uses it).
pub fn app_icon() -> Option<winit::window::Icon> {
    #[cfg(windows)]
    let icon = {
        use winit::platform::windows::IconExtWindows;
        winit::window::Icon::from_resource(1, None)
    };
    #[cfg(not(windows))]
    let icon = winit::window::Icon::from_rgba(
        include_bytes!("../../assets/icon/mao-64.rgba").to_vec(),
        64,
        64,
    );
    icon.map_err(|e| tracing::debug!("app icon unavailable: {e}"))
        .ok()
}

/// Our own title bar on a translucent window: keeps the OS from painting its
/// caption (title, icon, buttons) behind ours, where it would show through.
/// No-op elsewhere.
pub fn hide_native_caption(window: &winit::window::Window) {
    #[cfg(windows)]
    windows::hide_native_caption(window);
    #[cfg(not(windows))]
    let _ = window;
}

/// Applies the Windows 11 backdrop material of a translucent window (at
/// creation or at runtime). No-op elsewhere.
///
/// With a material (Acrylic/Mica) the DWM frame is extended over the whole
/// client area so the material covers it; with `None` the frame is retracted,
/// because an extended frame without a material is painted black and the
/// desktop would not show through.
pub fn set_backdrop(window: &winit::window::Window, backdrop: mao_config::Backdrop) {
    #[cfg(windows)]
    {
        use winit::platform::windows::{BackdropType, WindowExtWindows};
        window.set_system_backdrop(match backdrop {
            mao_config::Backdrop::Acrylic => BackdropType::TransientWindow,
            mao_config::Backdrop::Mica => BackdropType::MainWindow,
            mao_config::Backdrop::None => BackdropType::None,
        });
        windows::extend_frame_into_client_area(window, backdrop != mao_config::Backdrop::None);
    }
    #[cfg(not(windows))]
    let _ = (window, backdrop);
}
