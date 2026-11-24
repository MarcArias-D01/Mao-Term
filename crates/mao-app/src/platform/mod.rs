//! OS-specific window tweaks (kept out of the rest of the app).

#[cfg(windows)]
mod windows;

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
