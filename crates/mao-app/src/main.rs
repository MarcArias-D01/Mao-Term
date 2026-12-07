// No console window for release builds on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod actions;
mod app;
mod chrome;
mod docpane;
mod editor;
mod input;
mod mascot;
mod overlay;
mod palette;
mod pane;
mod panels;
mod platform;
mod remote;
mod settings;
mod sidebar;
mod tabslide;
mod workspace;

use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Instant;

use anyhow::Context;
use tracing_subscriber::EnvFilter;
use winit::event_loop::{ControlFlow, EventLoop};

fn main() -> anyhow::Result<()> {
    let started = Instant::now();
    init_logging();
    platform::init_process();
    if let Some(dir) = start_dir_arg(std::env::args_os().skip(1)) {
        match std::path::absolute(&dir) {
            Ok(dir) => app::set_start_dir(dir),
            Err(e) => tracing::warn!("--cwd {}: {e}", dir.display()),
        }
    }

    // Font discovery is slow; overlap it with config, window and GPU setup.
    let fonts = mao_render::FontLoader::start();
    let config = mao_config::Config::load_or_default();
    // History (ours + the shells') loads while the window and GPU start.
    let history = std::thread::Builder::new()
        .name("history-loader".into())
        .spawn(|| {
            let path = mao_config::data_dir().map(|d| d.join("history.tsv"));
            if let Some(dir) = path.as_ref().and_then(|p| p.parent()) {
                let _ = std::fs::create_dir_all(dir);
            }
            let mut history = path
                .as_deref()
                .map(mao_complete::History::load)
                .unwrap_or_default();
            history.import_shell_histories();
            history
        })
        .context("failed to start the history loader")?;

    let event_loop = EventLoop::<app::UserEvent>::with_user_event()
        .build()
        .context("failed to create the event loop")?;
    // Render on demand: sleep until an event arrives.
    event_loop.set_control_flow(ControlFlow::Wait);

    let mut app = app::App::new(config, fonts, history, event_loop.create_proxy(), started);
    event_loop.run_app(&mut app).context("event loop error")?;
    app.exit_result()
}

/// The folder in `--cwd DIR` / `--cwd=DIR` (Explorer's "Open in Mao-Term"),
/// or `None`. Other arguments are ignored.
fn start_dir_arg(args: impl Iterator<Item = OsString>) -> Option<PathBuf> {
    let mut args = args.peekable();
    let mut found = None;
    while let Some(arg) = args.next() {
        let value = if arg == "--cwd" {
            args.next()
        } else {
            arg.to_str()
                .and_then(|a| a.strip_prefix("--cwd="))
                .map(OsString::from)
        };
        if let Some(v) = value {
            found = Some(v);
        } else {
            tracing::warn!("ignoring argument {}", arg.to_string_lossy());
        }
    }
    // Explorer passes a drive root as `"C:\"`: Windows' argument rules read
    // the `\"` as a quote, so the value arrives as `C:"`.
    let mut s = found?;
    if let Some(t) = s.to_str().and_then(|t| t.strip_suffix('"')) {
        s = OsString::from(format!("{t}{}", std::path::MAIN_SEPARATOR));
    }
    (!s.is_empty()).then(|| PathBuf::from(s))
}

/// Logs to stderr, or to the file in `MAO_LOG_FILE`. Level controlled with
/// `MAO_LOG` (e.g. `MAO_LOG=debug`).
fn init_logging() {
    let filter = EnvFilter::try_from_env("MAO_LOG")
        .unwrap_or_else(|_| EnvFilter::new("info,wgpu=warn,naga=warn"));
    let builder = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false);
    match std::env::var_os("MAO_LOG_FILE").map(std::fs::File::create) {
        Some(Ok(file)) => builder
            .with_ansi(false)
            .with_writer(std::sync::Mutex::new(file))
            .init(),
        _ => builder.init(),
    }
    // Release builds have no console: a panic would vanish without a trace, so
    // it also goes to `<data dir>/crash.log` (last panic only).
    let crash_log = mao_config::data_dir().map(|d| d.join("crash.log"));
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let report = format!(
            "{} panic in thread '{}': {info}\n{}\n",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs()),
            thread.name().unwrap_or("?"),
            std::backtrace::Backtrace::force_capture()
        );
        tracing::error!("{report}");
        if let Some(path) = &crash_log {
            let _ = std::fs::write(path, &report);
        }
        default_hook(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::start_dir_arg;
    use std::ffi::OsString;
    use std::path::PathBuf;

    fn parse(args: &[&str]) -> Option<PathBuf> {
        start_dir_arg(args.iter().map(OsString::from))
    }

    #[test]
    fn cwd_argument() {
        assert_eq!(parse(&[]), None);
        assert_eq!(parse(&["--cwd", "/tmp/a b"]), Some("/tmp/a b".into()));
        assert_eq!(parse(&["--cwd=/srv"]), Some("/srv".into()));
        assert_eq!(parse(&["--other", "--cwd", "x"]), Some("x".into()));
        assert_eq!(parse(&["--cwd"]), None);
        assert_eq!(parse(&["--cwd", ""]), None);
        let sep = std::path::MAIN_SEPARATOR;
        assert_eq!(parse(&["--cwd", "C:\""]), Some(format!("C:{sep}").into()));
    }
}
