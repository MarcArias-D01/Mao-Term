//! OS-specific window tweaks (kept out of the rest of the app).

#[cfg(windows)]
mod windows;

/// The app identifier, shared with the installers (`identifier` in
/// `[package.metadata.packager]`, ADR 0007). On Windows it is the process
/// AppUserModelID, the same one the installer gives the Start-menu shortcut,
/// so a pinned shortcut and the open window are one taskbar button.
#[cfg_attr(not(windows), allow(dead_code))] // only Windows uses it at runtime
pub const APP_ID: &str = "io.github.marcarias-d01.mao-term";

/// Linux: the Wayland `app_id` / X11 `WM_CLASS`. Desktops match it to
/// `mao-term.desktop` (installed by the packages) for the name and icon.
#[cfg(target_os = "linux")]
const LINUX_APP_NAME: &str = "mao-term";

/// Process-wide setup that must run before any window exists.
pub fn init_process() {
    #[cfg(windows)]
    windows::set_app_user_model_id(APP_ID);
}

/// OS-specific attributes for the main window.
pub fn window_attributes(
    attributes: winit::window::WindowAttributes,
) -> winit::window::WindowAttributes {
    #[cfg(target_os = "linux")]
    let attributes = {
        use winit::platform::wayland::WindowAttributesExtWayland;
        attributes.with_name(LINUX_APP_NAME, LINUX_APP_NAME)
    };
    attributes
}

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

#[cfg(test)]
mod tests {
    #[test]
    fn app_id_matches_the_installer_identifier() {
        let manifest = include_str!("../../Cargo.toml");
        let line = format!("identifier = \"{}\"", super::APP_ID);
        assert!(manifest.contains(&line), "Cargo.toml must have `{line}`");
    }
}
