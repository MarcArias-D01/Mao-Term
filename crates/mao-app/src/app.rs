use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Instant;

use anyhow::Context;
use mao_complete::{Engine, History};
use mao_config::Config;
use mao_render::{FontLoader, FontSpec, FrameOutcome, GridId, Renderer, RendererOptions, UiFrame};
use mao_terminal::{
    GridSize, Palette as TermPalette, RenderOptions, SpawnOptions, Terminal, TerminalEvent,
};
use mao_ui::{Divider, PaneId, Rect, SplitDir};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event::{ElementState, KeyEvent, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;
use winit::window::{CursorIcon, Window, WindowId};

use crate::actions::Action;
use crate::chrome::{
    self, Activity, Colors, ContextMenu, DrawState, FileAction, Hit, InputView, Layout, MenuView,
    Metrics,
};
use crate::docpane::{DocButton, DocColors, DocPane};
use crate::editor::{Ctx, Outcome};
use crate::input;
use crate::mascot;
use crate::overlay::{self, OverlayColors};
use crate::palette::Palette;
use crate::pane::{Pane, ShellState, grid_for};
use crate::sidebar::{Panel, RowAction, Sidebar};
use crate::workspace::{Closed, Workspace};

const MIN_FONT_SIZE: f32 = 6.0;
/// Grid ids of the input boxes: the pane id with this bit set.
const INPUT_GRID: u64 = 1 << 60;
/// Most rows the input box grows to.
const MAX_INPUT_ROWS: usize = 8;
const MAX_FONT_SIZE: f32 = 72.0;

/// Events sent to the UI thread from other threads.
#[derive(Debug)]
pub enum UserEvent {
    /// `session` identifies the terminal instance, so events from a shell that
    /// was replaced (pane restarted) or closed are ignored.
    Terminal {
        pane: PaneId,
        session: u64,
        event: TerminalEvent,
    },
    /// Executables found on `PATH` (scanned in the background).
    Executables(Vec<String>),
    /// File explorer listings.
    Fs(mao_fs::FsEvent),
    /// A document was loaded, reloaded or re-highlighted, or a save finished.
    Doc(mao_docs::DocEvent),
    /// A system sample (monitor and agents panels).
    Sys(Arc<mao_sysmon::Snapshot>),
    /// SSH hosts from `~/.ssh` (loaded at startup and on every change).
    Ssh(Vec<mao_ssh::Host>),
    /// From the data channel to a server (`host` as typed after `ssh`).
    Remote(String, mao_remote::Event),
    /// `config.toml` was reloaded after a change, and when it was read.
    Config(Result<Box<Config>, String>, Instant),
}

/// A tree entry being dragged (to drop its path on a terminal).
struct TreeDrag {
    path: PathBuf,
    is_dir: bool,
    start: PhysicalPosition<f64>,
    /// Moved far enough to count as a drag.
    active: bool,
}

/// A tab being dragged to a new place in the tab bar.
struct TabDrag {
    /// Where the dragged tab is now.
    index: usize,
    start: PhysicalPosition<f64>,
    /// Pointer distance from the tab's left edge when pressed.
    grab: f32,
    /// Moved far enough to count as a drag (a click only activates).
    active: bool,
}

/// Whether the app should keep running after handling something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Flow {
    Continue,
    Quit,
}

/// The window and everything in it, created once the event loop is running.
struct Win {
    window: Arc<Window>,
    renderer: Renderer,
    clipboard: Option<arboard::Clipboard>,
    proxy: EventLoopProxy<UserEvent>,
    ws: Workspace,
    /// Session id of each pane's current terminal.
    sessions: HashMap<PaneId, u64>,
    next_session: u64,
    palette: Option<Palette>,
    metrics: Metrics,
    layout: Layout,
    colors: Colors,
    ui: UiFrame,
    visible: Vec<GridId>,
    modifiers: ModifiersState,
    cursor: PhysicalPosition<f64>,
    hover: Hit,
    cursor_icon: CursorIcon,
    /// Divider being dragged.
    drag: Option<Divider>,
    /// Pane that owns the mouse during a drag/press.
    capture: Option<PaneId>,
    focused: bool,
    scale: f32,
    shown: bool,
    engine: Engine,
    editor_enabled: bool,
    /// Editor in a box at the bottom of panes (Warp-style) instead of inline.
    input_bottom: bool,
    overlay_colors: OverlayColors,
    /// Input boxes drawn this frame.
    inputs: Vec<InputView>,
    /// Scratch row for compositing the editor overlay.
    row_buf: Vec<mao_render::GridCell>,
    sidebar: Sidebar,
    context: Option<ContextMenu>,
    /// Dragging the sidebar's edge.
    sidebar_resize: bool,
    tree_drag: Option<TreeDrag>,
    tab_drag: Option<TabDrag>,
    /// Tabs sliding to their slots after a reorder.
    tab_slides: crate::tabslide::TabSlides,
    /// Per-slot horizontal offset of the tabs this frame (reused buffer).
    tab_dx: Vec<f32>,
    /// Loads documents; created when the first one is opened.
    docs: Option<mao_docs::DocService>,
    doc_theme: mao_docs::Theme,
    doc_colors: DocColors,
    /// Images drawn this frame.
    images: Vec<mao_render::ImageDraw>,
    /// A shell asked to show this file (`mao open`).
    pending_open: Option<PathBuf>,
    /// We draw the title bar (window has no OS decorations).
    custom_frame: bool,
    /// The sidebar opens on the right (`[sidebar] position`).
    sidebar_right: bool,
    /// The settings screen, when open, and what it shows.
    settings: Option<crate::settings::SettingsView>,
    settings_entries: Vec<crate::settings::Entry>,
    /// A change the user made (applied by `App`, which owns the config).
    settings_change: Option<crate::settings::Change>,
    /// Slider row being dragged.
    slider_drag: Option<usize>,
    /// Last click on the empty title bar (double click = maximize).
    title_click: Option<Instant>,
    /// Theme to apply (previewed, or kept when `true`), handled by `App`
    /// because the config changes.
    theme_request: Option<(String, bool)>,
    /// A new theme's name typed in the palette (created by the app).
    new_theme_request: Option<String>,
    /// System sampler; created when a panel first needs it.
    sampler: Option<mao_sysmon::Sampler>,
    /// Keeps the SSH hosts fresh (`~/.ssh` watcher); `None` without a home dir.
    ssh: Option<mao_ssh::HostService>,
    detectors: Arc<Vec<mao_agents::Detector>>,
    /// Agents found on this PC (merged with the servers' for the panel).
    local_agents: Vec<crate::sidebar::AgentEntry>,
    /// Data channels to the servers panes are connected to.
    remotes: crate::remote::Remotes,
    /// Clickable geometry of the sidebar panels (last frame).
    panel_hits: crate::panels::PanelHits,
    /// Maō, the mascot, and where he was drawn last frame.
    mascot: crate::mascot::Mascot,
    mascot_place: Option<crate::mascot::Placement>,
    /// The frame he asked for (a timer is set only while he is out).
    mascot_due: Option<Instant>,
    mascot_enabled: bool,
    mascot_min: std::time::Duration,
    /// Testing aid (`MAO_DEBUG_TYPE`): typed into the focused document once
    /// it has loaded (`\n` = Enter, `{save}` = Ctrl+S).
    debug_type: Option<String>,
}

pub struct App {
    config: Config,
    fonts: Option<FontLoader>,
    history: Option<JoinHandle<History>>,
    proxy: EventLoopProxy<UserEvent>,
    started: Instant,
    win: Option<Win>,
    fatal: Option<anyhow::Error>,
    /// Reloads `config.toml` when it changes (other windows, editors).
    _config_watch: Option<mao_config::watch::ConfigWatcher>,
    /// When this window last wrote `config.toml` (to drop stale reloads).
    config_saved_at: Option<Instant>,
}

impl App {
    pub fn new(
        config: Config,
        fonts: FontLoader,
        history: JoinHandle<History>,
        proxy: EventLoopProxy<UserEvent>,
        started: Instant,
    ) -> Self {
        let config_watch = start_config_watch(&proxy);
        Self {
            config,
            fonts: Some(fonts),
            history: Some(history),
            proxy,
            started,
            win: None,
            fatal: None,
            _config_watch: config_watch,
            config_saved_at: None,
        }
    }

    /// Result to return from `main` once the event loop exits.
    pub fn exit_result(self) -> anyhow::Result<()> {
        self.fatal.map_or(Ok(()), Err)
    }

    fn fail(&mut self, event_loop: &ActiveEventLoop, error: anyhow::Error) {
        tracing::error!("{error:#}");
        self.fatal = Some(error);
        event_loop.exit();
    }

    fn create_window(&mut self, event_loop: &ActiveEventLoop) -> anyhow::Result<Win> {
        let fonts = self.fonts.take().context("window already created")?;
        let background = std::env::var_os("MAO_DEBUG_BACKGROUND").is_some();
        let win_cfg = &self.config.window;
        let custom_frame = win_cfg.decorations == mao_config::Decorations::Custom;
        let translucent = win_cfg.opacity < 1.0;
        let attributes = Window::default_attributes()
            .with_title("Mao-Term")
            .with_inner_size(LogicalSize::new(win_cfg.width, win_cfg.height))
            .with_decorations(!custom_frame)
            // Linux: always, so opacity can change live (see the renderer).
            .with_transparent(translucent || !cfg!(windows))
            .with_window_icon(crate::platform::app_icon());
        let attributes = crate::platform::window_attributes(attributes);
        #[cfg(windows)]
        let attributes = {
            use winit::platform::windows::{
                BackdropType, CornerPreference, WindowAttributesExtWindows,
            };
            let mut attributes = attributes
                .with_taskbar_icon(crate::platform::app_icon())
                .with_undecorated_shadow(true)
                .with_corner_preference(CornerPreference::Round);
            if translucent {
                // The swapchain lives on a composition visual (see the renderer).
                attributes = attributes
                    .with_no_redirection_bitmap(true)
                    .with_system_backdrop(match win_cfg.backdrop {
                        mao_config::Backdrop::Acrylic => BackdropType::TransientWindow,
                        mao_config::Backdrop::Mica => BackdropType::MainWindow,
                        mao_config::Backdrop::None => BackdropType::None,
                    });
            }
            attributes
        };
        let attributes = attributes
            // Testing aid: open without taking keyboard focus, so automated checks
            // never capture what the user is typing elsewhere. Showing a hidden
            // window later would activate it, so in that mode it starts visible.
            .with_visible(background)
            .with_active(!background);
        let t = Instant::now();
        let window = Arc::new(event_loop.create_window(attributes)?);
        if translucent {
            crate::platform::set_backdrop(&window, win_cfg.backdrop);
            if custom_frame {
                crate::platform::hide_native_caption(&window);
            }
        }
        tracing::debug!(ms = t.elapsed().as_millis(), "startup: window created");
        let size = window.inner_size();
        let scale = window.scale_factor() as f32;
        let renderer = Renderer::new(
            Arc::clone(&window),
            event_loop.owned_display_handle(),
            (size.width, size.height),
            fonts,
            &FontSpec {
                family: self.config.font.family.clone(),
                size: self.config.font.size,
                scale,
            },
            RendererOptions {
                opacity: self.config.window.opacity,
                tint: self.config.window.tint,
                ..RendererOptions::default()
            },
        )?;
        tracing::debug!(ms = t.elapsed().as_millis(), "startup: renderer ready");

        let clipboard = arboard::Clipboard::new()
            .map_err(|e| tracing::warn!("clipboard unavailable: {e}"))
            .ok();
        let metrics = Metrics::new(scale, self.config.terminal.padding);
        let history = self
            .history
            .take()
            .and_then(|h| h.join().ok())
            .unwrap_or_default();
        tracing::debug!(entries = history.len(), "history loaded");
        // PATH scanning reads hundreds of directories: keep it off the UI thread.
        let proxy = self.proxy.clone();
        let _ = std::thread::Builder::new()
            .name("path-scan".into())
            .spawn(move || {
                let names = mao_complete::paths::scan_path_executables();
                let _ = proxy.send_event(UserEvent::Executables(names));
            });
        let mut win = Win {
            layout: Layout::new((size.width, size.height), &metrics, 1, None),
            metrics,
            colors: Colors::new(&self.config.palette),
            window,
            renderer,
            clipboard,
            proxy: self.proxy.clone(),
            ws: Workspace::default(),
            sessions: HashMap::new(),
            next_session: 0,
            palette: None,
            ui: UiFrame::default(),
            visible: Vec::new(),
            modifiers: ModifiersState::empty(),
            cursor: PhysicalPosition::new(0.0, 0.0),
            hover: Hit::None,
            cursor_icon: CursorIcon::Default,
            drag: None,
            capture: None,
            focused: true,
            scale,
            shown: background,
            engine: Engine::new(history),
            editor_enabled: self.config.input.editor,
            input_bottom: self.config.input.editor
                && self.config.input.position == mao_config::InputPosition::Bottom,
            inputs: Vec::new(),
            overlay_colors: OverlayColors::new(&self.config.palette),
            row_buf: Vec::new(),
            sidebar: Sidebar::default(),
            context: None,
            sidebar_resize: false,
            tree_drag: None,
            tab_drag: None,
            tab_slides: crate::tabslide::TabSlides::default(),
            tab_dx: Vec::new(),
            docs: None,
            doc_theme: doc_theme(&self.config.palette),
            doc_colors: doc_colors(&self.config.palette),
            images: Vec::new(),
            pending_open: None,
            custom_frame,
            sidebar_right: self.config.sidebar.position == mao_config::SidebarPosition::Right,
            settings: None,
            settings_entries: Vec::new(),
            settings_change: None,
            slider_drag: None,
            title_click: None,
            theme_request: None,
            new_theme_request: None,
            sampler: None,
            ssh: mao_ssh::ssh_dir().map(|dir| {
                let proxy = self.proxy.clone();
                mao_ssh::HostService::start(dir, move |hosts| {
                    let _ = proxy.send_event(UserEvent::Ssh(hosts));
                })
            }),
            detectors: Arc::new(detectors(&self.config)),
            local_agents: Vec::new(),
            remotes: {
                let proxy = self.proxy.clone();
                crate::remote::Remotes::new(
                    if self.config.ssh.reuse_login {
                        mao_ssh::shared_login_options()
                    } else {
                        Vec::new()
                    },
                    Arc::new(move |host, event| {
                        let _ = proxy.send_event(UserEvent::Remote(host, event));
                    }),
                )
            },
            panel_hits: crate::panels::PanelHits::default(),
            mascot: crate::mascot::Mascot::default(),
            mascot_place: None,
            mascot_due: None,
            mascot_enabled: self.config.mascot.enabled,
            mascot_min: std::time::Duration::from_secs_f32(self.config.mascot.min_seconds.max(0.0)),
            debug_type: std::env::var("MAO_DEBUG_TYPE").ok(),
        };
        win.new_tab(&self.config)?;
        tracing::debug!(ms = t.elapsed().as_millis(), "startup: shell spawned");

        // Testing aid: type this text into the first shell at startup, with `\n`
        // meaning Enter. Goes straight to our own PTY (never to other windows).
        if let Ok(script) = std::env::var("MAO_DEBUG_INPUT")
            && let Some(pane) = win.ws.focused_pane()
        {
            pane.terminal
                .write(script.replace("\\n", "\r").into_bytes());
        }
        Ok(win)
    }

    fn redraw(&mut self, event_loop: &ActiveEventLoop) {
        let background = self.config.palette.background.to_array();
        let Some(w) = self.win.as_mut() else {
            return;
        };
        match w.draw(background) {
            Ok(FrameOutcome::Presented) => {
                if !w.shown {
                    w.window.set_visible(true);
                    w.shown = true;
                    tracing::info!(
                        elapsed_ms = self.started.elapsed().as_millis(),
                        "first frame presented"
                    );
                }
            }
            Ok(FrameOutcome::Skipped) => {}
            Ok(FrameOutcome::Retry) => w.window.request_redraw(),
            Err(e) => self.fail(event_loop, e.into()),
        }
    }
}

impl Win {
    fn cell(&self) -> mao_render::CellMetrics {
        self.renderer.cell_metrics()
    }

    /// Sidebar width in physical pixels, if open.
    fn sidebar_px(&self) -> Option<f32> {
        self.sidebar
            .visible
            .then_some(self.sidebar.width * self.scale)
    }

    /// Keeps the file explorer pointed at the focused pane's folder, and its
    /// service running only while it is on screen.
    fn sync_sidebar(&mut self) {
        // The sampler runs only while the agents or monitor panel is shown.
        let interest = self.sidebar.interest();
        if interest.any() && self.sampler.is_none() {
            let proxy = self.proxy.clone();
            let sampler = mao_sysmon::Sampler::new(move |snap| {
                let _ = proxy.send_event(UserEvent::Sys(snap));
            });
            sampler.set_detail_filter(Some(mao_agents::detail_filter(Arc::clone(&self.detectors))));
            self.sampler = Some(sampler);
        }
        if let Some(sampler) = self.sampler.as_mut() {
            sampler.set_interest(interest);
        }
        if !self.sidebar.files_active() {
            self.sidebar.files.deactivate();
            return;
        }
        // The focused pane is on a server: show the server's files.
        let remote = self.ws.focused_pane().and_then(|p| p.remote.clone());
        self.sidebar
            .files
            .switch_machine(remote.as_ref().map(|r| r.host.clone()));
        if let Some(r) = remote {
            self.sidebar.files.remote_note =
                crate::remote::state_label(&r.host, self.remotes.state(&r.host));
            self.sidebar.files.install_offer = !r.reports
                && self
                    .remotes
                    .shell(&r.host)
                    .map(mao_terminal::ShellKind::detect)
                    .and_then(mao_terminal::integration::remote_setup)
                    .is_some();
            let root = r
                .cwd
                .or_else(|| self.remotes.home(&r.host).map(str::to_owned));
            if let Some(root) = root {
                self.sidebar
                    .files
                    .set_remote_root(std::path::Path::new(&root));
            }
            self.feed_remote_tree();
            return;
        }
        let root = self.current_cwd().or_else(|| {
            std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
        });
        if let Some(root) = root {
            // Cloned only when the service is created: dropping an unused
            // proxy clone on every frame would wake the event loop (calloop
            // pings on drop).
            let proxy = &self.proxy;
            self.sidebar.files.activate(&root, || {
                let proxy = proxy.clone();
                mao_fs::FsService::new(move |e| {
                    let _ = proxy.send_event(UserEvent::Fs(e));
                })
            });
        }
    }

    fn set_sidebar(&mut self, config: &Config, visible: bool, panel: Panel) {
        self.sidebar.visible = visible;
        self.sidebar.panel = panel;
        if !visible {
            self.sidebar.blur();
        }
        self.relayout(config.terminal.padding);
    }

    /// Writes `path` (quoted for the focused shell) where the user is typing.
    fn insert_path(&mut self, config: &Config, path: &std::path::Path) {
        let Some(id) = self.ws.focused_id() else {
            return;
        };
        let engine = &self.engine;
        let Some(pane) = self.ws.panes.get_mut(&id) else {
            return;
        };
        // Relative to the shell's folder when inside it: shorter and what you'd type.
        let remote_cwd = pane
            .remote
            .as_ref()
            .map(|r| r.cwd.as_deref().map(std::path::Path::new));
        let base = match remote_cwd {
            Some(cwd) => cwd,
            None => pane.cwd.as_deref(),
        };
        let shown = base
            .and_then(|cwd| path.strip_prefix(cwd).ok())
            .filter(|rel| !rel.as_os_str().is_empty())
            .unwrap_or(path);
        let text = pane.quoting().quote(&shown.display().to_string());
        if pane.editing(config.input.editor) {
            let ctx = Ctx {
                engine,
                cwd: pane.cwd.as_deref(),
                quoting: pane.quoting(),
                suggestions: config.input.suggestions,
                paths: pane.remote.is_none(),
            };
            pane.editor.insert(&format!("{text} "), ctx);
        } else {
            pane.terminal.paste(&format!("{text} "));
        }
        self.sidebar.blur();
        self.window.request_redraw();
    }

    /// Runs `cd <dir>` in the focused pane, if its shell is at the prompt.
    fn cd_into(&mut self, config: &Config, dir: &std::path::Path) {
        let Some(id) = self.ws.focused_id() else {
            return;
        };
        let Some(pane) = self.ws.panes.get(&id) else {
            return;
        };
        let dir = pane
            .quoting()
            .quote_arg(&dir.display().to_string(), Some("cd"));
        let line = format!("cd {dir}");
        if !pane.editor_active(config.input.editor) {
            // A server without prompt marks: its shell reads the keys itself.
            if pane.remote.is_some() {
                pane.terminal.write(format!("{line}\r").into_bytes());
                return;
            }
            tracing::info!("not at a prompt; not running cd");
            return;
        }
        self.submit(id, &line);
    }

    fn file_action(&mut self, config: &Config, action: FileAction, path: &std::path::Path) {
        let relative = || {
            self.sidebar
                .files
                .tree
                .root()
                .and_then(|r| path.strip_prefix(r).ok())
                .map_or_else(|| path.display().to_string(), |p| p.display().to_string())
        };
        match action {
            FileAction::Open if self.sidebar.files.machine.is_some() => self.open_remote_file(path),
            FileAction::Open => self.open_document(config, path, true),
            FileAction::OpenExternally => {
                if let Err(e) = mao_fs::open_with_default_app(path) {
                    tracing::warn!("cannot open {}: {e}", path.display());
                }
            }
            FileAction::Cd => self.cd_into(config, path),
            FileAction::OpenInNewTab => {
                let id = self.ws.next_id();
                let layout = Layout::new(
                    self.renderer.size(),
                    &self.metrics,
                    self.ws.tabs.len() + 1,
                    self.sidebar_px(),
                );
                let grid = grid_for(layout.content, self.metrics.pad, self.cell());
                match self.spawn(config, id, grid, Some(path.to_path_buf())) {
                    Ok(terminal) => {
                        self.ws.add_tab(Pane::new(id, terminal));
                        self.relayout(config.terminal.padding);
                        self.update_title();
                    }
                    Err(e) => tracing::error!("failed to open a tab: {e:#}"),
                }
            }
            FileAction::InsertPath => self.insert_path(config, path),
            FileAction::CopyPath | FileAction::CopyRelativePath => {
                let text = if action == FileAction::CopyPath {
                    path.display().to_string()
                } else {
                    relative()
                };
                if let Some(clipboard) = self.clipboard.as_mut() {
                    let _ = clipboard.set_text(text);
                }
            }
            FileAction::Reveal => {
                if let Err(e) = mao_fs::reveal_in_file_manager(path) {
                    tracing::warn!("cannot reveal {}: {e}", path.display());
                }
            }
            // Process actions are handled by the context menu itself.
            FileAction::GoToPane
            | FileAction::OpenSessions
            | FileAction::CopyPid
            | FileAction::KillProcess
            | FileAction::ConfirmKill
            | FileAction::Cancel
            | FileAction::Connect
            | FileAction::ConnectSplit
            | FileAction::CopySshCommand
            | FileAction::EditSshConfig
            | FileAction::SaveAndClose
            | FileAction::CloseWithoutSaving
            | FileAction::QuitWithoutSaving
            | FileAction::InstallIntegration
            | FileAction::UninstallIntegration => {}
        }
    }

    /// Opens a tab (or a split right) that runs `ssh <alias>`: through the
    /// input editor at the first prompt when it can (history, Maō, timing),
    /// else typed straight into the shell.
    fn connect_ssh(&mut self, config: &Config, alias: &str, split: bool) {
        let opened = if split {
            self.split(config, SplitDir::Right)
        } else {
            self.new_tab(config)
        };
        if let Err(e) = opened {
            tracing::error!("cannot open a pane for ssh {alias}: {e:#}");
            return;
        }
        // Linux: share the login with the panels' channel (no second password/2FA).
        let shared = if config.ssh.reuse_login {
            mao_ssh::shared_login_options()
        } else {
            Vec::new()
        };
        let mut command = "ssh".to_owned();
        // Testing hook: `MAO_SSH_DIR` stands in for ~/.ssh (as for the channel).
        if let Some(dir) = std::env::var_os("MAO_SSH_DIR") {
            let file = PathBuf::from(dir).join("config");
            command.push_str(" -F ");
            command.push_str(&mao_complete::Quoting::Posix.quote(&file.display().to_string()));
        }
        for opt in shared.iter().chain(&config.ssh.keepalive_options()) {
            command.push(' ');
            command.push_str(&mao_complete::Quoting::Posix.quote(opt));
        }
        command.push(' ');
        command.push_str(alias);
        let via_editor = config.shell.integration && self.editor_enabled;
        if let Some(pane) = self.ws.focused_pane_mut() {
            if via_editor {
                pane.pending_submit = Some(command);
            } else {
                pane.terminal.write(format!("{command}\r").into_bytes());
            }
        }
        self.sidebar.blur();
        self.window.request_redraw();
    }

    /// Opens `~/.ssh/config` in a document pane, creating it (and `~/.ssh`)
    /// when missing.
    fn edit_ssh_config(&mut self, config: &Config) {
        let Some(dir) = mao_ssh::ssh_dir() else {
            tracing::warn!("no home folder: cannot find ~/.ssh");
            return;
        };
        match mao_ssh::ensure_config(&dir) {
            Ok(path) => {
                // `~/.ssh` may be new: start watching it.
                if let Some(service) = self.ssh.as_mut() {
                    service.reload();
                }
                self.open_document(config, &path, true);
            }
            Err(e) => tracing::error!("cannot create {}: {e}", dir.join("config").display()),
        }
    }

    /// Keys while the SSH panel has focus: type to filter, arrows, Enter to
    /// connect (Ctrl+Enter: split right), Esc clears the filter, then leaves.
    /// Returns `false` to fall through.
    fn on_ssh_key(&mut self, config: &Config, event: &KeyEvent) -> bool {
        let visible = self.layout.visible_rows(&self.metrics);
        let ssh = &mut self.sidebar.ssh;
        match &event.logical_key {
            Key::Named(NamedKey::ArrowDown) => ssh.move_selection(1, visible),
            Key::Named(NamedKey::ArrowUp) => ssh.move_selection(-1, visible),
            Key::Named(NamedKey::PageDown) => ssh.move_selection(visible as isize, visible),
            Key::Named(NamedKey::PageUp) => ssh.move_selection(-(visible as isize), visible),
            Key::Named(NamedKey::Escape) => {
                if ssh.filter.is_empty() {
                    ssh.focused = false;
                } else {
                    ssh.set_filter(String::new());
                }
            }
            Key::Named(NamedKey::Backspace) => {
                let mut f = ssh.filter.clone();
                f.pop();
                ssh.set_filter(f);
            }
            Key::Named(NamedKey::Enter) => {
                if let Some(alias) = ssh.selected_host().map(|h| h.alias.clone()) {
                    let split = self.modifiers.control_key();
                    self.connect_ssh(config, &alias, split);
                }
            }
            _ => {
                let mods = input::modifiers(self.modifiers);
                match event.text.as_deref() {
                    Some(t) if !mods.ctrl && !mods.alt && !t.chars().any(char::is_control) => {
                        let f = format!("{}{t}", ssh.filter);
                        ssh.set_filter(f);
                    }
                    _ => return false,
                }
            }
        }
        self.window.request_redraw();
        true
    }

    /// Keys while the file tree has focus. Returns `false` to fall through.
    fn on_tree_key(&mut self, config: &Config, event: &KeyEvent) -> bool {
        let visible = self.layout.visible_rows(&self.metrics);
        let files = &mut self.sidebar.files;
        match &event.logical_key {
            Key::Named(NamedKey::ArrowDown) => {
                files.move_selection(1, visible);
            }
            Key::Named(NamedKey::ArrowUp) => {
                files.move_selection(-1, visible);
            }
            Key::Named(NamedKey::PageDown) => {
                files.move_selection(visible as isize, visible);
            }
            Key::Named(NamedKey::PageUp) => {
                files.move_selection(-(visible as isize), visible);
            }
            Key::Named(NamedKey::ArrowRight) => files.expand_selected(true, visible),
            Key::Named(NamedKey::ArrowLeft) => files.expand_selected(false, visible),
            Key::Named(NamedKey::Escape) => files.focused = false,
            Key::Named(NamedKey::Enter) => {
                let Some(sel) = files.selected.clone() else {
                    return true;
                };
                let is_dir = files
                    .row_paths()
                    .iter()
                    .find(|(p, _)| *p == sel)
                    .is_some_and(|(_, d)| *d);
                let ctrl = self.modifiers.control_key();
                match (is_dir, ctrl) {
                    (true, true) => self.cd_into(config, &sel),
                    (true, false) => self.sidebar.files.toggle(&sel),
                    (false, true) => self.insert_path(config, &sel),
                    // Preview it, keeping the tree focused for more browsing.
                    (false, false) => self.open_document(config, &sel, false),
                }
            }
            _ => {
                let mods = input::modifiers(self.modifiers);
                match event.text.as_deref() {
                    Some(t) if !mods.ctrl && !t.chars().any(char::is_control) => {
                        files.type_ahead(t, visible);
                    }
                    _ => return false,
                }
            }
        }
        self.window.request_redraw();
        true
    }

    /// Recomputes chrome and pane geometry for every tab and resizes the PTYs.
    fn relayout(&mut self, padding: f32) {
        self.metrics = self.make_metrics(padding);
        self.layout = Layout::new(
            self.renderer.size(),
            &self.metrics,
            self.ws.tabs.len(),
            self.sidebar_px(),
        );
        let cell = self.cell();
        let (content, gap, pad) = (self.layout.content, self.metrics.gap, self.metrics.pad);
        let header = chrome::doc_header(&self.metrics);
        let input_h = self.input_height();
        let bottom = self.input_bottom;
        for tab in &self.ws.tabs {
            for (id, rect) in tab.layout(content, gap) {
                if let Some(doc) = self.ws.docs.get_mut(&id) {
                    doc.set_rect(rect, header, pad, cell);
                    let b = doc.body;
                    self.renderer.set_grid_layout(
                        id,
                        doc.origin,
                        doc.cols,
                        doc.rows,
                        [b.x, b.y, b.w, b.h],
                    );
                }
                if let Some(pane) = self.ws.panes.get_mut(&id) {
                    let boxed = pane.wants_box(bottom).then_some(input_h);
                    let grid = pane.layout(rect, pad, cell, boxed);
                    let clip_h = pane.input_rect.map_or(rect.h, |r| r.y - rect.y);
                    self.renderer.set_grid_layout(
                        id,
                        pane.origin,
                        usize::from(grid.cols),
                        usize::from(grid.rows),
                        [rect.x, rect.y, rect.w, clip_h],
                    );
                }
            }
        }
        self.window.request_redraw();
    }

    /// Metrics, with the custom title bar's needs.
    fn make_metrics(&self, padding: f32) -> Metrics {
        let mut m = Metrics::new(self.scale, padding);
        m.window_buttons = self.custom_frame;
        m.sidebar_right = self.sidebar_right;
        m.resize_border = if self.custom_frame && !self.window.is_maximized() {
            m.px(5.0)
        } else {
            0.0
        };
        m
    }

    /// Height of the bottom input box with one line of text.
    fn input_height(&self) -> f32 {
        self.metrics.px(30.0) + self.cell().height + self.metrics.px(10.0)
    }

    /// Directory new shells start in: the focused pane's.
    fn current_cwd(&self) -> Option<PathBuf> {
        if let Some(doc) = self.ws.focused_doc() {
            return doc.path.parent().map(std::path::Path::to_path_buf);
        }
        self.ws.focused_pane().and_then(|p| p.cwd.clone())
    }

    /// Shows `path` in a document pane: the active tab's (reused), or a new
    /// one split to the right of the focused pane.
    fn open_document(&mut self, config: &Config, path: &std::path::Path, focus: bool) {
        let path = path.to_path_buf();
        if path.is_dir() {
            return;
        }
        let max_texture = self.renderer.max_texture_size();
        let proxy = self.proxy.clone();
        let theme = self.doc_theme;
        let service = self.docs.get_or_insert_with(|| {
            mao_docs::DocService::new(theme, max_texture, move |doc| {
                let _ = proxy.send_event(UserEvent::Doc(doc));
            })
        });
        let existing = self.ws.active_tab().and_then(|tab| {
            tab.tree
                .panes()
                .into_iter()
                .find(|id| self.ws.docs.contains_key(id))
        });
        let id = if let Some(id) = existing {
            if let Some(doc) = self.ws.docs.get_mut(&id) {
                if doc.path != path {
                    service.close(&doc.path);
                    service.open(&path);
                    doc.replace_path(path);
                    self.renderer.remove_image(id);
                } else {
                    service.reload(&path);
                }
            }
            id
        } else {
            let Some(target) = self.ws.focused_id() else {
                return;
            };
            let id = self.ws.next_id();
            let Some(tab) = self.ws.active_tab_mut() else {
                return;
            };
            tab.zoomed = None;
            tab.tree.split(target, SplitDir::Right, id);
            service.open(&path);
            self.ws.docs.insert(id, DocPane::new(id, path));
            id
        };
        if focus {
            self.ws.focus(id);
            self.sidebar.blur();
        }
        self.relayout(config.terminal.padding);
        self.update_title();
    }

    /// A document finished loading: show it in every pane that has it open.
    fn on_document(&mut self, doc: Arc<mao_docs::Document>) {
        for pane in self.ws.docs.values_mut() {
            if pane.path == doc.path {
                pane.set_document(Arc::clone(&doc));
                self.renderer.remove_image(pane.id);
            }
        }
        if let Some(id) = self
            .ws
            .docs
            .values()
            .find(|p| p.path == doc.path)
            .map(|p| p.id)
            && let Some(keys) = self.debug_type.take()
        {
            self.debug_type_into(id, &keys);
        }
        self.window.request_redraw();
    }

    /// `MAO_DEBUG_TYPE`: types into the document that loaded as if with the keyboard.
    fn debug_type_into(&mut self, id: PaneId, keys: &str) {
        use crate::docpane::EditCmd;
        let parts: Vec<&str> = keys.split("{save}").collect();
        for (i, part) in parts.iter().enumerate() {
            if let Some(doc) = self.ws.docs.get_mut(&id) {
                doc.editing = true;
                for (j, line) in part.split("\\n").enumerate() {
                    if j > 0 {
                        doc.edit(EditCmd::Newline);
                    }
                    for c in line.chars() {
                        doc.edit(EditCmd::Type(c.to_string()));
                    }
                }
            }
            if i + 1 < parts.len() {
                self.save_document(id);
            }
        }
        self.update_title();
    }

    /// Keys while a document pane has focus. Returns `true` if handled.
    fn on_doc_key(&mut self, config: &Config, event: &KeyEvent) -> bool {
        let mods = input::modifiers(self.modifiers);
        let Some(id) = self.ws.focused_id() else {
            return false;
        };
        let Some(doc) = self.ws.docs.get_mut(&id) else {
            return false;
        };
        let page = doc.rows.saturating_sub(1).max(1) as isize;
        let image = doc.image().is_some();
        let key = event.key_without_modifiers();

        // Typing into the search box (and the replace field).
        if let Some(in_replace) = doc.search.as_ref().map(|s| s.in_replace) {
            match &event.logical_key {
                Key::Named(NamedKey::Escape) => doc.close_search(),
                Key::Named(NamedKey::Tab) => doc.toggle_search_field(),
                Key::Named(NamedKey::Enter) if in_replace && mods.ctrl => {
                    doc.replace_all();
                    self.update_title();
                }
                Key::Named(NamedKey::Enter) if in_replace => {
                    doc.replace_current();
                    self.update_title();
                }
                Key::Named(NamedKey::Enter) => doc.search_step(!mods.shift),
                Key::Named(NamedKey::Backspace) => doc.search_type(|q| {
                    q.pop();
                }),
                _ => match event.text.as_deref() {
                    Some(t) if mods.ctrl == mods.alt && !t.chars().any(char::is_control) => {
                        doc.search_type(|q| q.push_str(t));
                    }
                    _ => return self.doc_shortcut(config, event, id),
                },
            }
            self.window.request_redraw();
            return true;
        }

        // Editing (once the caret is placed with a click).
        if doc.editing
            && doc.editable_view()
            && let Some(handled) = self.on_edit_key(config, event, id)
        {
            return handled;
        }
        let Some(doc) = self.ws.docs.get_mut(&id) else {
            return false;
        };

        match (&key, mods.ctrl, mods.shift, mods.alt) {
            (Key::Named(NamedKey::ArrowDown), false, _, false) if image => doc.pan.1 -= 40.0,
            (Key::Named(NamedKey::ArrowUp), false, _, false) if image => doc.pan.1 += 40.0,
            (Key::Named(NamedKey::ArrowLeft), false, _, false) if image => doc.pan.0 += 40.0,
            (Key::Named(NamedKey::ArrowRight), false, _, false) if image => doc.pan.0 -= 40.0,
            (Key::Named(NamedKey::ArrowDown), false, false, false) => doc.scroll_by(1),
            (Key::Named(NamedKey::ArrowUp), false, false, false) => doc.scroll_by(-1),
            (Key::Named(NamedKey::ArrowRight), false, false, false) => doc.scroll_columns(4),
            (Key::Named(NamedKey::ArrowLeft), false, false, false) => doc.scroll_columns(-4),
            (Key::Named(NamedKey::PageDown), _, false, false)
            | (Key::Named(NamedKey::Space), false, false, false) => {
                doc.scroll_by(page);
            }
            (Key::Named(NamedKey::PageUp), _, false, false)
            | (Key::Named(NamedKey::Space), false, true, false) => {
                doc.scroll_by(-page);
            }
            (Key::Named(NamedKey::Home), _, false, false) => {
                doc.scroll_by(isize::MIN / 2);
                doc.hscroll = 0;
            }
            (Key::Named(NamedKey::End), _, false, false) => doc.scroll_by(isize::MAX / 2),
            (Key::Named(NamedKey::Escape), false, false, false) => {
                if !doc.clear_selection() {
                    return false;
                }
            }
            (Key::Character(c), false, _, false) if image && (c == "+" || c == "=") => {
                doc.zoom_in()
            }
            (Key::Character(c), false, false, false) if image && c == "-" => doc.zoom_out(),
            (Key::Character(c), false, false, false) if image && c == "0" => doc.zoom_fit(),
            (Key::Character(c), false, false, false) if image && c == "1" => doc.zoom_actual(),
            (Key::Character(c), true, false, false) if c == "a" => doc.select_all(),
            _ => return self.doc_shortcut(config, event, id),
        }
        self.window.request_redraw();
        true
    }

    /// Keys while editing a document. `None` = not an editing key (the viewer
    /// and the global shortcuts get it).
    fn on_edit_key(&mut self, config: &Config, event: &KeyEvent, id: PaneId) -> Option<bool> {
        use crate::docpane::EditCmd as E;
        let mods = input::modifiers(self.modifiers);
        let (ctrl, shift, alt) = (mods.ctrl, mods.shift, mods.alt);
        let key = event.key_without_modifiers();
        let cmd = match (&key, ctrl, alt) {
            (Key::Named(NamedKey::ArrowLeft), c, false) => {
                if c {
                    E::WordLeft(shift)
                } else {
                    E::Left(shift)
                }
            }
            (Key::Named(NamedKey::ArrowRight), c, false) => {
                if c {
                    E::WordRight(shift)
                } else {
                    E::Right(shift)
                }
            }
            (Key::Named(NamedKey::ArrowUp), false, true) => E::MoveLinesUp,
            (Key::Named(NamedKey::ArrowDown), false, true) => E::MoveLinesDown,
            (Key::Named(NamedKey::ArrowUp), false, false) => E::Up(shift),
            (Key::Named(NamedKey::ArrowDown), false, false) => E::Down(shift),
            (Key::Named(NamedKey::Home), c, false) => {
                if c {
                    E::DocStart(shift)
                } else {
                    E::Home(shift)
                }
            }
            (Key::Named(NamedKey::End), c, false) => {
                if c {
                    E::DocEnd(shift)
                } else {
                    E::End(shift)
                }
            }
            (Key::Named(NamedKey::PageUp), false, false) => E::PageUp(shift),
            (Key::Named(NamedKey::PageDown), false, false) => E::PageDown(shift),
            (Key::Named(NamedKey::Enter), false, false) => E::Newline,
            (Key::Named(NamedKey::Backspace), c, false) => {
                if c {
                    E::DeleteWordBack
                } else {
                    E::Backspace
                }
            }
            (Key::Named(NamedKey::Delete), c, false) => {
                if c {
                    E::DeleteWordForward
                } else {
                    E::Delete
                }
            }
            (Key::Named(NamedKey::Tab), false, false) => {
                if shift {
                    E::Outdent
                } else {
                    E::Indent
                }
            }
            (Key::Named(NamedKey::Escape), false, false) => {
                let doc = self.ws.docs.get_mut(&id)?;
                if !doc.clear_selection() {
                    // Leave editing: keys scroll again.
                    doc.editing = false;
                    doc.dirty = true;
                }
                self.window.request_redraw();
                return Some(true);
            }
            (Key::Character(c), true, false) => match c.as_str() {
                "z" if shift => E::Redo,
                "z" => E::Undo,
                "y" => E::Redo,
                "a" => E::SelectAll,
                "d" => E::DuplicateLines,
                "x" => E::Cut,
                "v" => E::Paste(self.clipboard.as_mut()?.get_text().ok()?),
                "s" => {
                    self.save_document(id);
                    return Some(true);
                }
                _ => return None,
            },
            // Text: no modifier, or Ctrl+Alt (AltGr on Windows: `@`, `#`, `€`…).
            _ => match event.text.as_deref() {
                Some(t) if ctrl == alt && !t.chars().any(char::is_control) => E::Type(t.to_owned()),
                _ => return None,
            },
        };
        let doc = self.ws.docs.get_mut(&id)?;
        if let Some(text) = doc.edit(cmd)
            && let Some(clipboard) = self.clipboard.as_mut()
        {
            let _ = clipboard.set_text(text);
        }
        let _ = config;
        self.update_title();
        self.window.request_redraw();
        Some(true)
    }

    /// Ctrl+S: writes the document in the background (`DocEvent::Saved`).
    fn save_document(&mut self, id: PaneId) {
        let (Some(doc), Some(service)) = (self.ws.docs.get_mut(&id), self.docs.as_ref()) else {
            return;
        };
        // A server file goes to the server first; its local copy is written
        // once the server has it (`apply_remote_saves`).
        if let Some((host, path)) = doc
            .remote
            .clone()
            .as_deref()
            .and_then(|r| r.split_once(':'))
            .map(|(h, p)| (h.to_owned(), p.to_owned()))
        {
            if doc.remote_lock.is_some() || doc.is_saving() {
                return;
            }
            // Ctrl+S after a conflict: the user keeps theirs.
            let overwrite = doc.conflict;
            if let Some((_, bytes, version)) = doc.save_request() {
                self.remotes.save(&host, &path, bytes, version, overwrite);
            }
            self.window.request_redraw();
            return;
        }
        if let Some((path, bytes, version)) = doc.save_request() {
            service.save(&path, bytes, version);
        }
    }

    /// Asks for highlighting of edited documents whose typing paused, and
    /// returns when to check again (`None` = nothing pending).
    fn docs_tick(&mut self) -> Option<Instant> {
        let now = Instant::now();
        if let Some(service) = self.docs.as_ref() {
            for doc in self.ws.docs.values_mut() {
                if let Some((path, source, version)) = doc.highlight_request(now) {
                    service.highlight(&path, source, version);
                }
            }
        }
        self.ws
            .docs
            .values()
            .filter_map(|d| d.highlight_due())
            .min()
    }

    /// Quits, unless documents have unsaved edits: then asks first.
    fn request_quit(&mut self) -> Flow {
        let unsaved = self.ws.docs.values().filter(|d| d.is_modified()).count();
        if unsaved == 0 {
            return Flow::Quit;
        }
        let (w, h) = (self.layout.status.right(), self.layout.status.y);
        self.context = Some(ContextMenu::quit_unsaved(w / 2.0 - 115.0, h / 3.0, unsaved));
        self.window.request_redraw();
        Flow::Continue
    }

    /// Document shortcuts that map to actions (Ctrl+F, Alt+Z, F5, F3, Ctrl+C).
    fn doc_shortcut(&mut self, config: &Config, event: &KeyEvent, id: PaneId) -> bool {
        let mods = input::modifiers(self.modifiers);
        let action = match (
            event.key_without_modifiers(),
            mods.ctrl,
            mods.shift,
            mods.alt,
        ) {
            (Key::Character(c), true, false, false) if c == "f" => Action::FindInDocument,
            (Key::Character(c), true, false, false) if c == "h" => Action::ReplaceInDocument,
            (Key::Character(c), false, false, true) if c == "z" => Action::ToggleWordWrap,
            (Key::Named(NamedKey::F5), false, false, false) => Action::ReloadDocument,
            (Key::Named(NamedKey::F3), false, shift, false) => {
                if let Some(doc) = self.ws.docs.get_mut(&id) {
                    doc.search_step(!shift);
                    self.window.request_redraw();
                }
                return true;
            }
            (Key::Character(c), true, _, false) if c == "c" => Action::Copy,
            _ => return false,
        };
        let _ = self.run(config, action);
        true
    }

    /// Starts a shell for `pane` with the given grid size.
    fn spawn(
        &mut self,
        config: &Config,
        pane: PaneId,
        grid: GridSize,
        cwd: Option<PathBuf>,
    ) -> anyhow::Result<Terminal> {
        self.next_session += 1;
        let session = self.next_session;
        let terminal = spawn_terminal(config, grid, &self.proxy, pane, session, cwd)?;
        self.sessions.insert(pane, session);
        Ok(terminal)
    }

    fn new_tab(&mut self, config: &Config) -> anyhow::Result<()> {
        let id = self.ws.next_id();
        // Size the shell for the content area right away.
        let layout = Layout::new(
            self.renderer.size(),
            &self.metrics,
            self.ws.tabs.len() + 1,
            self.sidebar_px(),
        );
        let grid = grid_for(layout.content, self.metrics.pad, self.cell());
        let cwd = self.current_cwd();
        let terminal = self.spawn(config, id, grid, cwd)?;
        self.ws.add_tab(Pane::new(id, terminal));
        self.relayout(config.terminal.padding);
        self.update_title();
        Ok(())
    }

    fn split(&mut self, config: &Config, dir: SplitDir) -> anyhow::Result<()> {
        let Some(target) = self.ws.focused_id() else {
            return Ok(());
        };
        let id = self.ws.next_id();
        let (content, gap, pad, cell) = (
            self.layout.content,
            self.metrics.gap,
            self.metrics.pad,
            self.cell(),
        );
        let Some(tab) = self.ws.active_tab_mut() else {
            return Ok(());
        };
        tab.zoomed = None;
        tab.tree.split(target, dir, id);
        let rect = tab
            .tree
            .layout(content, gap)
            .into_iter()
            .find(|(p, _)| *p == id)
            .map_or(content, |(_, r)| r);
        let cwd = self.current_cwd();
        match self.spawn(config, id, grid_for(rect, pad, cell), cwd) {
            Ok(terminal) => {
                self.ws.panes.insert(id, Pane::new(id, terminal));
                self.ws.focus(id);
                self.relayout(config.terminal.padding);
                self.update_title();
                Ok(())
            }
            Err(e) => {
                if let Some(tab) = self.ws.active_tab_mut() {
                    tab.tree.remove(id);
                }
                Err(e)
            }
        }
    }

    /// Closes a pane, asking first if it is a document with unsaved edits.
    fn close_pane(&mut self, config: &Config, id: PaneId) -> Flow {
        if let Some(doc) = self.ws.docs.get(&id).filter(|d| d.is_modified()) {
            let r = doc.rect;
            self.context = Some(ContextMenu::unsaved(
                r.x + (r.w / 2.0 - 115.0).max(0.0),
                r.y + r.h / 3.0,
                id,
            ));
            self.ws.focus(id);
            self.window.request_redraw();
            return Flow::Continue;
        }
        self.close_pane_now(config, id)
    }

    fn close_pane_now(&mut self, config: &Config, id: PaneId) -> Flow {
        self.renderer.remove_grid(id);
        self.renderer.remove_grid(id | INPUT_GRID);
        if let Some(doc) = self.ws.docs.get(&id) {
            self.renderer.remove_image(id);
            if let Some(service) = self.docs.as_mut() {
                service.close(&doc.path);
                if service.is_idle() {
                    // Frees the loader thread, its watcher and the grammars.
                    self.docs = None;
                }
            }
        }
        self.sessions.remove(&id);
        if self.capture == Some(id) {
            self.capture = None;
        }
        if self.ws.close_pane(id) == Closed::Everything {
            return Flow::Quit;
        }
        self.relayout(config.terminal.padding);
        self.update_title();
        Flow::Continue
    }

    fn close_tab(&mut self, config: &Config, index: usize) -> Flow {
        let Some(tab) = self.ws.tabs.get(index) else {
            return Flow::Continue;
        };
        for id in tab.tree.panes() {
            if self.close_pane(config, id) == Flow::Quit {
                return Flow::Quit;
            }
        }
        Flow::Continue
    }

    fn set_font_size(&mut self, config: &Config, size: f32) {
        self.renderer
            .set_font_size(size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE), self.scale);
        self.relayout(config.terminal.padding);
    }

    fn update_title(&self) {
        if let Some(doc) = self.ws.focused_doc() {
            self.window.set_title(&format!("{} — Mao-Term", doc.name()));
            return;
        }
        let title = self
            .ws
            .focused_pane()
            .map(|p| p.title.as_str())
            .filter(|t| !t.is_empty())
            .unwrap_or("Mao-Term");
        self.window.set_title(title);
    }

    fn activate_tab(&mut self, index: usize) {
        if index < self.ws.tabs.len() {
            self.ws.set_active(index);
            self.update_title();
            self.window.request_redraw();
        }
    }

    fn run(&mut self, config: &Config, action: Action) -> Flow {
        match action {
            Action::CommandPalette => {
                self.palette = Some(Palette::new());
                self.window.request_redraw();
            }
            Action::NewTheme => {
                self.palette = Some(Palette::new_theme());
                self.window.request_redraw();
            }
            Action::SelectTheme => {
                let current = config
                    .theme_name()
                    .unwrap_or(mao_config::themes::DEFAULT_THEME);
                // The canonical name of the current theme (config may say "nord").
                let current = mao_config::themes::find(current)
                    .map_or_else(|| current.to_owned(), |t| t.name);
                self.palette = Some(Palette::themes(mao_config::themes::list(), &current));
                self.window.request_redraw();
            }
            Action::OpenThemesFolder => {
                if let Some(dir) = mao_config::themes::themes_dir() {
                    if let Err(e) = std::fs::create_dir_all(&dir) {
                        tracing::warn!("cannot create {}: {e}", dir.display());
                    }
                    if let Err(e) = mao_fs::open_with_default_app(&dir) {
                        tracing::warn!("cannot open {}: {e}", dir.display());
                    }
                }
            }
            Action::NewTab => {
                if let Err(e) = self.new_tab(config) {
                    tracing::error!("failed to open a tab: {e:#}");
                }
            }
            Action::SplitRight | Action::SplitDown => {
                let dir = if action == Action::SplitRight {
                    SplitDir::Right
                } else {
                    SplitDir::Down
                };
                if let Err(e) = self.split(config, dir) {
                    tracing::error!("failed to split: {e:#}");
                }
            }
            Action::ClosePane => {
                if let Some(id) = self.ws.focused_id() {
                    return self.close_pane(config, id);
                }
            }
            Action::CloseTab => return self.close_tab(config, self.ws.active),
            Action::NextTab | Action::PrevTab => {
                let n = self.ws.tabs.len();
                if n > 1 {
                    let next = if action == Action::NextTab {
                        (self.ws.active + 1) % n
                    } else {
                        (self.ws.active + n - 1) % n
                    };
                    self.activate_tab(next);
                }
            }
            Action::GoToTab(i) => self.activate_tab(i),
            Action::Focus(dir) => {
                let (content, gap) = (self.layout.content, self.metrics.gap);
                if let Some(tab) = self.ws.active_tab()
                    && tab.zoomed.is_none()
                    && let Some(next) = tab.tree.neighbor(content, gap, tab.focused, dir)
                {
                    self.ws.focus(next);
                    self.update_title();
                    self.window.request_redraw();
                }
            }
            Action::ToggleZoomPane => {
                if let Some(tab) = self.ws.active_tab_mut()
                    && tab.tree.len() > 1
                {
                    tab.zoomed = if tab.zoomed.is_some() {
                        None
                    } else {
                        Some(tab.focused)
                    };
                    for id in tab.tree.panes() {
                        if let Some(p) = self.ws.panes.get_mut(&id) {
                            p.full_redraw = true;
                        }
                    }
                    self.relayout(config.terminal.padding);
                }
            }
            Action::Copy => {
                if let Some(doc) = self.ws.focused_doc() {
                    if let (Some(text), Some(clipboard)) =
                        (doc.selected_text(), self.clipboard.as_mut())
                    {
                        let _ = clipboard.set_text(text);
                    }
                } else if let Some(pane) = self.ws.focused_pane() {
                    pane.copy_selection(self.clipboard.as_mut());
                }
            }
            Action::ToggleMarkdownSource
            | Action::ToggleWordWrap
            | Action::FindInDocument
            | Action::ReplaceInDocument
            | Action::ReloadDocument
            | Action::OpenDocumentExternally => self.doc_action(action),
            Action::CopyOrInterrupt => {
                if let Some(pane) = self.ws.focused_pane_mut() {
                    if pane.copy_selection(self.clipboard.as_mut()) {
                        pane.terminal.clear_selection();
                        self.window.request_redraw();
                    } else {
                        pane.queue.clear();
                        pane.terminal.scroll_to_bottom();
                        pane.terminal.write(&[0x03][..]);
                    }
                }
            }
            Action::Paste => {
                if let Some(doc) = self.ws.focused_doc_mut().filter(|d| d.editing) {
                    if let Some(text) = self.clipboard.as_mut().and_then(|c| c.get_text().ok()) {
                        doc.edit(crate::docpane::EditCmd::Paste(text));
                        self.update_title();
                    }
                } else if let Some(pane) = self.ws.focused_pane() {
                    pane.paste(self.clipboard.as_mut());
                }
            }
            Action::FontBigger => self.set_font_size(config, self.renderer.font_size() + 1.0),
            Action::FontSmaller => self.set_font_size(config, self.renderer.font_size() - 1.0),
            Action::FontReset => self.set_font_size(config, config.font.size),
            Action::ScrollPageUp
            | Action::ScrollPageDown
            | Action::ScrollToTop
            | Action::ScrollToBottom => {
                if let Some(pane) = self.ws.focused_pane() {
                    match action {
                        Action::ScrollPageUp => pane.terminal.scroll_page(true),
                        Action::ScrollPageDown => pane.terminal.scroll_page(false),
                        Action::ScrollToTop => pane.terminal.scroll_lines(i32::MAX / 2),
                        _ => pane.terminal.scroll_to_bottom(),
                    }
                    self.window.request_redraw();
                }
            }
            Action::ToggleSidebar => {
                let panel = self.sidebar.panel;
                self.set_sidebar(config, !self.sidebar.visible, panel);
            }
            Action::ShowPanel(panel) => {
                // Shown and focused → hide; otherwise show it and focus the tree.
                let showing = self.sidebar.visible && self.sidebar.panel == panel;
                let focused = match panel {
                    Panel::Files => self.sidebar.files.focused,
                    Panel::Ssh => self.sidebar.ssh.focused,
                    Panel::Agents | Panel::Monitor => true,
                };
                if showing && focused {
                    self.set_sidebar(config, false, panel);
                } else {
                    self.set_sidebar(config, true, panel);
                    self.sidebar.files.focused = panel == Panel::Files;
                    self.sidebar.ssh.focused = panel == Panel::Ssh;
                }
            }
            Action::ToggleIgnoredFiles => {
                self.sidebar.files.toggle_ignored();
                self.window.request_redraw();
            }
            Action::CollapseFolders => {
                self.sidebar.files.collapse_all();
                self.window.request_redraw();
            }
            Action::OpenSettings => {
                self.settings = Some(crate::settings::SettingsView::default());
                self.refresh_settings(config);
                self.window.request_redraw();
            }
            Action::OpenSettingsFile => match mao_config::ensure_config_file() {
                Ok(path) => {
                    if let Err(e) = mao_fs::open_with_default_app(&path) {
                        tracing::warn!("cannot open {}: {e}", path.display());
                    }
                }
                Err(e) => tracing::error!("cannot create the config file: {e}"),
            },
            Action::ConnectSshHost => {
                let hosts = self
                    .sidebar
                    .ssh
                    .hosts
                    .iter()
                    .map(|h| (h.alias.clone(), h.target()))
                    .collect();
                self.palette = Some(Palette::hosts(hosts));
                self.window.request_redraw();
            }
            Action::EditSshConfig => self.edit_ssh_config(config),
            Action::InstallServerIntegration => self.confirm_integration(true),
            Action::UninstallServerIntegration => self.confirm_integration(false),
            Action::ToggleInputTarget => {
                if let Some(pane) = self.ws.focused_pane_mut()
                    && pane.can_queue(config.input.editor)
                {
                    pane.to_program = !pane.to_program;
                    self.window.request_redraw();
                }
            }
            Action::SummonMascot => {
                if let Some(tab) = self.ws.active_tab() {
                    let seed = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0, |d| d.as_nanos() as u64 / 1000);
                    let line = crate::mascot::greeting(seed).to_owned();
                    self.mascot.show(
                        tab.focused,
                        crate::mascot::Mood::Idle,
                        vec![line],
                        crate::mascot::HOLD_SUMMON,
                        Instant::now(),
                    );
                    self.window.request_redraw();
                }
            }
            Action::Quit => return self.request_quit(),
        }
        Flow::Continue
    }

    /// Runs a document action on the focused document pane (or the active tab's).
    fn doc_action(&mut self, action: Action) {
        let id = self
            .ws
            .focused_id()
            .filter(|id| self.ws.docs.contains_key(id))
            .or_else(|| {
                self.ws
                    .active_tab()?
                    .tree
                    .panes()
                    .into_iter()
                    .find(|id| self.ws.docs.contains_key(id))
            });
        let Some(doc) = id.and_then(|id| self.ws.docs.get_mut(&id)) else {
            return;
        };
        match action {
            Action::ToggleMarkdownSource => doc.toggle_source(),
            Action::ToggleWordWrap => doc.toggle_wrap(),
            Action::FindInDocument => doc.start_search(),
            Action::ReplaceInDocument => doc.start_replace(),
            Action::ReloadDocument => {
                // Unsaved edits are only thrown away to resolve a conflict.
                if doc.conflict {
                    doc.discard_edits();
                } else if doc.is_modified() {
                    self.window.request_redraw();
                    return;
                }
                // A server file: read it again from the server.
                if let Some((host, path)) = doc.remote.as_deref().and_then(|r| r.split_once(':')) {
                    self.remotes.read(host, path, REMOTE_FILE_LIMIT);
                } else if let Some(service) = self.docs.as_ref() {
                    service.reload(&doc.path);
                }
            }
            Action::OpenDocumentExternally => {
                if let Err(e) = mao_fs::open_with_default_app(&doc.path) {
                    tracing::warn!("cannot open {}: {e}", doc.path.display());
                }
            }
            _ => {}
        }
        self.window.request_redraw();
    }

    fn on_key(&mut self, config: &Config, event: &KeyEvent) -> Flow {
        if event.state != ElementState::Pressed {
            return Flow::Continue;
        }
        if self.palette.is_some() {
            return self.on_palette_key(config, event);
        }
        if self.settings.is_some() {
            self.on_settings_key(event);
            return Flow::Continue;
        }
        if self.context.is_some() {
            if event.logical_key == Key::Named(NamedKey::Escape) {
                self.context = None;
                self.window.request_redraw();
            }
            return Flow::Continue;
        }
        if self.sidebar.files_active()
            && self.sidebar.files.focused
            && input::action_for(event, input::modifiers(self.modifiers)).is_none()
            && self.on_tree_key(config, event)
        {
            return Flow::Continue;
        }
        if self.sidebar.visible
            && self.sidebar.panel == Panel::Ssh
            && self.sidebar.ssh.focused
            && input::action_for(event, input::modifiers(self.modifiers)).is_none()
            && self.on_ssh_key(config, event)
        {
            return Flow::Continue;
        }
        if self.ws.focused_doc().is_some() && self.on_doc_key(config, event) {
            return Flow::Continue;
        }
        let mods = input::modifiers(self.modifiers);
        let editor_on = self
            .ws
            .focused_pane()
            .is_some_and(|p| p.editing(config.input.editor));
        if editor_on {
            return self.on_editor_key(config, event, mods);
        }
        if let Some(action) = input::action_for(event, mods) {
            return self.run(config, action);
        }
        let Some(id) = self.ws.focused_id() else {
            return Flow::Continue;
        };
        if self.ws.panes.get(&id).is_some_and(|p| p.exited) {
            return match event.logical_key {
                Key::Named(NamedKey::Enter) => {
                    self.restart(config, id);
                    Flow::Continue
                }
                Key::Named(NamedKey::Escape) => self.close_pane(config, id),
                _ => Flow::Continue,
            };
        }
        // Windows: Ctrl+V pastes (like Windows Terminal), except in full-screen
        // programs such as vim, where it has its own meaning.
        if cfg!(windows)
            && input::is_ctrl_v(event, mods)
            && let Some(pane) = self.ws.panes.get_mut(&id)
            && !pane.terminal.modes().alt_screen
        {
            pane.paste(self.clipboard.as_mut());
            return Flow::Continue;
        }
        if let Some(key) = input::terminal_key(event)
            && let Some(pane) = self.ws.panes.get_mut(&id)
        {
            pane.write_key(key, mods);
        }
        Flow::Continue
    }

    /// Keys while the focused pane's shell waits at its prompt.
    fn on_editor_key(
        &mut self,
        config: &Config,
        event: &KeyEvent,
        mods: mao_terminal::keys::Modifiers,
    ) -> Flow {
        let Some(id) = self.ws.focused_id() else {
            return Flow::Continue;
        };
        let queueing = self
            .ws
            .panes
            .get(&id)
            .is_some_and(|p| p.queueing(config.input.editor));
        // Job control reaches the running program.
        if queueing
            && mods.ctrl
            && !mods.shift
            && !mods.alt
            && let Key::Character(c) = event.key_without_modifiers()
            && let Some(pane) = self.ws.panes.get_mut(&id)
        {
            let byte: &'static [u8] = match c.as_str() {
                "\\" => b"\x1c",
                "z" if pane.editor.line.is_empty() => b"\x1a",
                "d" if pane.editor.line.is_empty() => b"\x04",
                _ => b"",
            };
            if !byte.is_empty() {
                pane.terminal.write(byte);
                return Flow::Continue;
            }
        }
        let action = input::action_for(event, mods)
            .or_else(|| input::is_ctrl_v(event, mods).then_some(Action::Paste));
        match action {
            // Ctrl+C: copy a selection, else clear the line (like shells do).
            Some(Action::CopyOrInterrupt) => {
                let Some(pane) = self.ws.panes.get_mut(&id) else {
                    return Flow::Continue;
                };
                if pane.copy_selection(self.clipboard.as_mut()) {
                    pane.terminal.clear_selection();
                } else if let Some(text) = pane.editor.line.selected_text() {
                    if let Some(clipboard) = self.clipboard.as_mut() {
                        let _ = clipboard.set_text(text.to_owned());
                    }
                } else if queueing {
                    pane.queue.clear();
                    pane.terminal.scroll_to_bottom();
                    pane.terminal.write(&[0x03][..]);
                } else {
                    pane.editor = crate::editor::PromptEditor::default();
                }
                self.window.request_redraw();
                return Flow::Continue;
            }
            Some(Action::Paste) => {
                let text = self.clipboard.as_mut().and_then(|c| c.get_text().ok());
                if let Some(text) = text {
                    self.paste_into_editor(config, id, &text);
                }
                return Flow::Continue;
            }
            // Shift+Home/End select in the editor instead of scrolling.
            Some(Action::ScrollToTop | Action::ScrollToBottom) => {}
            Some(action) => return self.run(config, action),
            None => {}
        }

        let engine = &self.engine;
        let Some(pane) = self.ws.panes.get_mut(&id) else {
            return Flow::Continue;
        };
        let ctx = Ctx {
            engine,
            cwd: pane.cwd.as_deref(),
            quoting: pane.quoting(),
            suggestions: config.input.suggestions,
            paths: pane.remote.is_none(),
        };
        let outcome = pane.editor.on_key(event, mods, ctx);
        tracing::trace!(key = ?event.logical_key, text = ?event.text, ?outcome, line = pane.editor.line.text(), "editor key");
        match outcome {
            Outcome::Ignored => {}
            Outcome::Changed => {
                pane.terminal.scroll_to_bottom();
                pane.terminal.clear_selection();
                self.window.request_redraw();
            }
            // Behind what is already waiting, if anything.
            Outcome::Submit(line)
                if queueing || !pane.queue.is_empty() || pane.pending_submit.is_some() =>
            {
                if !line.trim().is_empty() {
                    pane.queue.push_back(line);
                }
                self.window.request_redraw();
            }
            Outcome::Submit(line) => self.submit(id, &line),
            // Nothing for a running program to redraw or read here.
            Outcome::PassThrough if queueing => {}
            Outcome::PassThrough => {
                if let Some(key) = input::terminal_key(event) {
                    pane.write_key(key, mods);
                }
            }
        }
        Flow::Continue
    }

    /// Runs a command line from the editor in pane `id`.
    fn submit(&mut self, id: PaneId, line: &str) {
        let Some(pane) = self.ws.panes.get_mut(&id) else {
            return;
        };
        tracing::debug!(line, "submit");
        if !line.trim().is_empty() {
            self.engine.history.add(line, pane.cwd.as_deref());
        }
        pane.editor = crate::editor::PromptEditor::default();
        pane.shell = ShellState::Running;
        // Shown on one line.
        pane.running = line.trim().lines().next().map(str::to_owned);
        pane.on_submit(line);
        // Timed from here: PowerShell and bash don't send OSC 133;C.
        pane.command_started = pane.running.is_some().then(Instant::now);
        pane.terminal.scroll_to_bottom();
        pane.terminal.clear_selection();
        if line.contains('\n') {
            // As one paste: the shell must not run it line by line. Without
            // bracketed paste it does, as if each line were typed.
            pane.terminal.paste(line);
            pane.terminal.write(&b"\r"[..]);
        } else {
            pane.terminal.write(format!("{line}\r").into_bytes());
        }
        if self.mascot_enabled
            && let Some(quip) = mascot::quip(line)
        {
            self.mascot.show(
                id,
                mascot::Mood::Thinking,
                vec![quip.to_owned()],
                mascot::HOLD_QUIP,
                Instant::now(),
            );
        }
        self.window.request_redraw();
    }

    fn paste_into_editor(&mut self, config: &Config, id: PaneId, text: &str) {
        let engine = &self.engine;
        let Some(pane) = self.ws.panes.get_mut(&id) else {
            return;
        };
        let text = &text.replace("\r\n", "\n").replace('\r', "\n");
        // The break after the last line is not part of the command.
        let text = text.trim_end_matches('\n');
        let lines = pane.editor.line.text().matches('\n').count() + text.split('\n').count();
        let queueing = pane.queueing(config.input.editor);
        if queueing && lines > MAX_INPUT_ROWS {
            // The program running would get it, or the shell would run it.
            tracing::info!(
                lines,
                "paste ignored: too long for the box while a command runs"
            );
            return;
        }
        // Lines that fit stay in the box, even for a shell without bracketed
        // paste (Windows PowerShell 5.1): it runs them one by one on Enter
        // (`submit`), instead of running the first ones now and keeping the
        // last one hidden in its own line editor.
        if text.contains('\n') && !queueing && lines > MAX_INPUT_ROWS {
            // More than the input box shows: hand everything to the shell as
            // a regular paste.
            let typed = pane.editor.line.take();
            pane.editor = crate::editor::PromptEditor::default();
            pane.shell = ShellState::Running;
            pane.terminal.paste(&format!("{typed}{text}"));
        } else {
            let ctx = Ctx {
                engine,
                cwd: pane.cwd.as_deref(),
                quoting: pane.quoting(),
                suggestions: config.input.suggestions,
                paths: pane.remote.is_none(),
            };
            pane.editor.insert(text, ctx);
        }
        self.window.request_redraw();
    }

    fn on_palette_key(&mut self, config: &Config, event: &KeyEvent) -> Flow {
        let Some(palette) = self.palette.as_mut() else {
            return Flow::Continue;
        };
        tracing::trace!(key = ?event.logical_key, text = ?event.text, "palette key");
        match &event.logical_key {
            Key::Named(NamedKey::Escape) => {
                // Cancelling the theme picker restores the theme it started with.
                if let Some(original) = palette.original_theme() {
                    self.theme_request = Some((original.to_owned(), false));
                }
                self.palette = None;
            }
            Key::Named(NamedKey::Enter) => {
                if let Some(name) = palette.new_theme_name() {
                    self.new_theme_request = Some(name.to_owned());
                    self.palette = None;
                    self.window.request_redraw();
                    return Flow::Continue;
                }
                let item = palette.selected_item();
                let theme = item.and_then(|i| palette.theme(i)).map(|t| t.name.clone());
                if let Some(font) = item.and_then(|i| palette.font(i)) {
                    self.settings_change = Some(crate::settings::Change::SetFont(font.to_owned()));
                }
                let host = item.and_then(|i| palette.host(i)).map(str::to_owned);
                let action = palette.selected_action();
                self.palette = None;
                self.window.request_redraw();
                if let Some(alias) = host {
                    let split = self.modifiers.control_key();
                    self.connect_ssh(config, &alias, split);
                    return Flow::Continue;
                }
                if let Some(name) = theme {
                    self.theme_request = Some((name, true));
                } else if let Some(action) = action {
                    return self.run(config, action);
                }
            }
            Key::Named(NamedKey::ArrowUp) => palette.move_selection(-1),
            Key::Named(NamedKey::ArrowDown) => palette.move_selection(1),
            Key::Named(NamedKey::Backspace) => palette.backspace(),
            _ => {
                if let Some(text) = event.text.as_deref()
                    && !text.chars().any(char::is_control)
                {
                    palette.push(text);
                }
            }
        }
        // Live preview of the highlighted theme.
        if let Some(p) = self.palette.as_ref()
            && let Some(theme) = p.selected_item().and_then(|i| p.theme(i))
        {
            self.theme_request = Some((theme.name.clone(), false));
        }
        self.window.request_redraw();
        Flow::Continue
    }

    /// Rebuilds what the settings screen shows from the config.
    fn refresh_settings(&mut self, config: &Config) {
        if self.settings.is_some() {
            let font = self
                .renderer
                .font_family()
                .unwrap_or("monospace")
                .to_owned();
            let translucency = self.renderer.translucency_available();
            self.settings_entries = crate::settings::entries(config, &font, translucency);
        }
    }

    fn settings_geometry(&self) -> Option<crate::settings::Geometry> {
        let view = self.settings.as_ref()?;
        Some(crate::settings::geometry(
            self.layout.content,
            &self.metrics,
            &self.settings_entries,
            view,
        ))
    }

    /// The settings row `i`, if any.
    fn settings_row(&self, i: usize) -> Option<crate::settings::Row> {
        crate::settings::rows(&self.settings_entries)
            .get(i)
            .map(|r| (*r).clone())
    }

    fn on_settings_key(&mut self, event: &KeyEvent) {
        let n = crate::settings::rows(&self.settings_entries).len();
        let Some(view) = self.settings.as_mut() else {
            return;
        };
        let selected = view.selected;
        match &event.logical_key {
            Key::Named(NamedKey::Escape) => self.settings = None,
            Key::Named(NamedKey::ArrowDown) if n > 0 => view.selected = (selected + 1) % n,
            Key::Named(NamedKey::ArrowUp) if n > 0 => view.selected = (selected + n - 1) % n,
            Key::Named(NamedKey::ArrowLeft | NamedKey::ArrowRight) => {
                let dir = if event.logical_key == Key::Named(NamedKey::ArrowLeft) {
                    -1
                } else {
                    1
                };
                self.settings_change = self.settings_row(selected).and_then(|r| r.adjust(dir));
            }
            Key::Named(NamedKey::Enter | NamedKey::Space) => {
                self.settings_change = self.settings_row(selected).and_then(|r| r.activate());
            }
            _ => {}
        }
        // Keep the selected row visible.
        if let (Some(g), Some(view)) = (self.settings_geometry(), self.settings.as_ref())
            && !g.rows.iter().any(|(i, ..)| *i == view.selected)
        {
            let sel = view.selected;
            let max = (g.content_h - g.list.h).max(0.0);
            let row_h = self.metrics.px(56.0);
            if let Some(v) = self.settings.as_mut() {
                v.scroll = (sel as f32 * row_h * 1.1 - g.list.h / 2.0).clamp(0.0, max);
            }
        }
        self.window.request_redraw();
    }

    /// A slider drag/click at the pointer's x.
    fn settings_slide(&mut self, i: usize) {
        let Some(g) = self.settings_geometry() else {
            return;
        };
        let Some((_, _, control, _)) = g.rows.iter().find(|(r, ..)| *r == i) else {
            return;
        };
        let track = chrome::settings_track(*control, &self.metrics);
        let frac = (self.cursor.x as f32 - track.x) / track.w;
        self.settings_change = self.settings_row(i).and_then(|r| r.slide_to(frac));
    }

    /// Applies new colors everywhere (config already updated by the caller).
    fn apply_theme(&mut self, config: &Config) {
        let theme = &config.palette;
        self.colors = Colors::new(theme);
        self.overlay_colors = OverlayColors::new(theme);
        self.doc_theme = doc_theme(theme);
        self.doc_colors = doc_colors(theme);
        let term = term_palette(config);
        for pane in self.ws.panes.values_mut() {
            pane.terminal.set_palette(term.clone());
            pane.full_redraw = true;
        }
        // Rendered documents have their colors baked in: load them again.
        if let Some(service) = self.docs.take() {
            drop(service);
            let paths: Vec<PathBuf> = self.ws.docs.values().map(|d| d.path.clone()).collect();
            let proxy = self.proxy.clone();
            let max_texture = self.renderer.max_texture_size();
            let mut service = mao_docs::DocService::new(self.doc_theme, max_texture, move |doc| {
                let _ = proxy.send_event(UserEvent::Doc(doc));
            });
            for path in &paths {
                service.open(path);
            }
            self.docs = Some(service);
        }
        for doc in self.ws.docs.values_mut() {
            doc.dirty = true;
        }
        self.window.request_redraw();
    }

    /// Replaces an exited pane's shell with a fresh one.
    fn restart(&mut self, config: &Config, id: PaneId) {
        let Some((grid, cwd)) = self
            .ws
            .panes
            .get(&id)
            .map(|p| (p.terminal.size(), p.cwd.clone()))
        else {
            return;
        };
        match self.spawn(config, id, grid, cwd) {
            Ok(terminal) => {
                if let Some(pane) = self.ws.panes.get_mut(&id) {
                    pane.replace_terminal(terminal);
                }
                self.update_title();
                self.window.request_redraw();
            }
            Err(e) => {
                tracing::error!("failed to restart the shell: {e:#}");
                if let Some(pane) = self.ws.panes.get(&id) {
                    pane.terminal
                        .print_local(&format!("\r\n\x1b[31mfailed to restart: {e}\x1b[0m\r\n"));
                }
            }
        }
    }

    /// Whether a shell mark calls Maō: (pane to peek out of, mood, lines, how long).
    /// Also times commands (`CommandStart` → `CommandEnd`).
    fn mascot_call(
        &mut self,
        pane_id: PaneId,
        tab_index: Option<usize>,
        event: &mao_terminal::ShellEvent,
    ) -> Option<(PaneId, mascot::Mood, Vec<String>, std::time::Duration)> {
        use mao_terminal::ShellEvent;
        let now = Instant::now();
        let elsewhere = tab_index != Some(self.ws.active);
        let focused = self.ws.active_tab().map(|t| t.focused);
        let pane = self.ws.panes.get_mut(&pane_id)?;
        match event {
            ShellEvent::CommandStart => {
                // Commands typed straight to the shell (fish sends this mark);
                // the editor already stamped the ones it submitted.
                pane.command_started.get_or_insert(now);
                None
            }
            ShellEvent::CommandEnd(code) => {
                let took = now.saturating_duration_since(pane.command_started.take()?);
                if !self.mascot_enabled || took < self.mascot_min {
                    return None;
                }
                let tab = tab_index.filter(|_| elsewhere).map(|i| i + 1);
                let (mood, lines) = mascot::finished(pane.running.as_deref(), *code, took, tab);
                let anchor = if elsewhere { focused? } else { pane_id };
                Some((anchor, mood, lines, mascot::HOLD_FINISHED))
            }
            _ => None,
        }
    }

    /// The part of a pane Maō peeks out of: above its input box. Falls back to
    /// the focused pane when that one is not on screen.
    fn mascot_area(&self, pane: PaneId) -> Option<Rect> {
        let tab = self.ws.active_tab()?;
        let rects = tab.layout(self.layout.content, self.metrics.gap);
        let (id, r) = rects
            .iter()
            .find(|(id, _)| *id == pane)
            .or_else(|| rects.iter().find(|(id, _)| *id == tab.focused))?;
        let bottom = self
            .ws
            .panes
            .get(id)
            .and_then(|p| p.input_drawn)
            .map_or(r.bottom(), |i| i.y);
        Some(Rect::new(r.x, r.y, r.w, (bottom - r.y).max(0.0)))
    }

    /// Called before the event loop sleeps: submits queued lines whose prompt
    /// has settled, and returns when to check again (`None` = no timer).
    /// Tells the PTYs their new size once a resize has settled
    /// (`mao_terminal::RESIZE_DEBOUNCE`); returns when to check again.
    fn resize_tick(&mut self) -> Option<Instant> {
        let now = Instant::now();
        for pane in self.ws.panes.values_mut() {
            pane.terminal.flush_resize(now);
        }
        self.ws
            .panes
            .values()
            .filter_map(|p| p.terminal.resize_due())
            .min()
    }

    fn pending_tick(&mut self) -> Option<Instant> {
        let now = Instant::now();
        let due: Vec<PaneId> = self
            .ws
            .panes
            .values()
            .filter(|p| p.submit_due().is_some_and(|t| t <= now))
            .map(|p| p.id)
            .collect();
        for id in due {
            if let Some(line) = self
                .ws
                .panes
                .get_mut(&id)
                .and_then(|p| p.pending_submit.take())
            {
                // What is being written in the box stays there.
                let editor = self
                    .ws
                    .panes
                    .get_mut(&id)
                    .map(|p| std::mem::take(&mut p.editor));
                self.submit(id, &line);
                if let (Some(pane), Some(editor)) = (self.ws.panes.get_mut(&id), editor) {
                    pane.editor = editor;
                }
                self.window.request_redraw();
            }
        }
        self.ws.panes.values().filter_map(Pane::submit_due).min()
    }

    /// Called before the event loop sleeps: redraws Maō when his frame is due,
    /// and returns when to wake up for the next one (`None` = no timer).
    /// A dragged tab was released: it glides from under the pointer into
    /// its slot.
    fn drop_tab(&mut self, drag: &TabDrag) {
        if !drag.active {
            return;
        }
        let tabs = &self.layout.tabs;
        if let (Some(slot), Some(tab)) = (tabs.get(drag.index), self.ws.tabs.get(drag.index)) {
            let left = crate::workspace::lifted_left(tabs, slot.w, self.cursor.x as f32, drag.grab);
            self.tab_slides.place(tab.id, left - slot.x, Instant::now());
        }
        self.window.request_redraw();
    }

    /// Frames for sliding tabs; a wake-up only while one moves.
    fn tabs_tick(&mut self) -> Option<Instant> {
        let now = Instant::now();
        if self.tab_slides.tick(now) {
            self.window.request_redraw();
        }
        (!self.tab_slides.is_empty()).then(|| now + crate::tabslide::STEP)
    }

    /// Where each tab is drawn this frame: its slot's offset (`tab_dx`) and,
    /// while dragged, the lifted tab's slot and left edge.
    fn tab_motion(&mut self) -> Option<(usize, f32)> {
        let now = Instant::now();
        self.tab_dx.clear();
        if !self.tab_slides.is_empty() {
            let slides = &self.tab_slides;
            self.tab_dx
                .extend(self.ws.tabs.iter().map(|t| slides.offset(t.id, now)));
        }
        let drag = self.tab_drag.as_ref().filter(|d| d.active)?;
        let slot = self.layout.tabs.get(drag.index)?;
        let left = crate::workspace::lifted_left(
            &self.layout.tabs,
            slot.w,
            self.cursor.x as f32,
            drag.grab,
        );
        Some((drag.index, left))
    }

    fn mascot_tick(&mut self) -> Option<Instant> {
        let now = Instant::now();
        let gone = self.mascot.update(now);
        if gone {
            self.mascot_place = None;
        }
        if gone || self.mascot_due.is_some_and(|due| now >= due) {
            self.window.request_redraw();
        }
        self.mascot_due = self.mascot.next_wake(now);
        self.mascot_due
    }

    fn hit(&self) -> Hit {
        chrome::hit_test(
            self.cursor.x as f32,
            self.cursor.y as f32,
            &chrome::Scene {
                layout: &self.layout,
                metrics: &self.metrics,
                workspace: &self.ws,
                palette: self.palette.as_ref(),
                context: self.context.as_ref(),
                sidebar: &self.sidebar,
                panel_hits: &self.panel_hits,
                mascot: self.mascot_place.as_ref(),
                settings: self
                    .settings
                    .as_ref()
                    .map(|v| (v, self.settings_entries.as_slice())),
            },
        )
    }

    /// A system sample arrived: refresh the monitor and the agents list.
    fn on_sample(&mut self, snap: Arc<mao_sysmon::Snapshot>) {
        if let Some(procs) = snap.processes.as_ref() {
            // Shell pid → (pane, tab), to tell which agents run inside Mao-Term.
            let mut shells: HashMap<u32, (PaneId, usize)> = HashMap::new();
            for (t, tab) in self.ws.tabs.iter().enumerate() {
                for id in tab.tree.panes() {
                    if let Some(pid) = self.ws.panes.get(&id).and_then(|p| p.terminal.pid()) {
                        shells.insert(pid, (id, t));
                    }
                }
            }
            self.local_agents = mao_agents::detect(procs, &self.detectors)
                .into_iter()
                .map(|agent| {
                    let pane = agent.ancestors.iter().find_map(|a| shells.get(a).copied());
                    crate::sidebar::AgentEntry {
                        agent,
                        pane,
                        machine: None,
                    }
                })
                .collect();
            self.refresh_agents();
        }
        self.sidebar.monitor.snap = Some(snap);
        if self.sidebar.visible {
            self.window.request_redraw();
        }
    }

    /// Servers panes are connected to, in tab order, without repeats.
    fn connected_hosts(&self) -> Vec<String> {
        let mut hosts: Vec<String> = Vec::new();
        for tab in &self.ws.tabs {
            for id in tab.tree.panes() {
                if let Some(r) = self.ws.panes.get(&id).and_then(|p| p.remote.as_ref())
                    && !hosts.contains(&r.host)
                {
                    hosts.push(r.host.clone());
                }
            }
        }
        hosts
    }

    /// The first pane connected to `host`, with its tab.
    fn pane_on(&self, host: &str) -> Option<(PaneId, usize)> {
        self.ws.tabs.iter().enumerate().find_map(|(t, tab)| {
            tab.tree
                .panes()
                .into_iter()
                .find(|id| {
                    self.ws
                        .panes
                        .get(id)
                        .and_then(|p| p.remote.as_ref())
                        .is_some_and(|r| r.host == host)
                })
                .map(|id| (id, t))
        })
    }

    /// The agents panel: this PC's agents, then each connected server's.
    fn refresh_agents(&mut self) {
        let mut entries = self.local_agents.clone();
        for host in self.connected_hosts() {
            let Some(procs) = self.remotes.processes(&host) else {
                continue;
            };
            let pane = self.pane_on(&host);
            entries.extend(
                mao_agents::detect(&procs, &self.detectors)
                    .into_iter()
                    .map(|agent| crate::sidebar::AgentEntry {
                        agent,
                        pane,
                        machine: Some(host.clone()),
                    }),
            );
        }
        self.sidebar.agents.set(entries);
    }

    /// The monitor's machine chips and the chosen server's sample/state.
    fn refresh_monitor(&mut self) {
        let hosts = self.connected_hosts();
        let focused = self
            .ws
            .focused_pane()
            .and_then(|p| p.remote.as_ref())
            .map(|r| r.host.clone());
        let monitor = &mut self.sidebar.monitor;
        if monitor.followed != focused {
            monitor.followed.clone_from(&focused);
            monitor.machine = focused;
            monitor.selected = None;
            monitor.scroll = 0.0;
        }
        if monitor.machine.as_ref().is_some_and(|m| !hosts.contains(m)) {
            monitor.machine = None;
        }
        monitor.machines = hosts;
        match monitor.machine.clone() {
            Some(host) => {
                monitor.remote_snap = self.remotes.snapshot(&host).map(Arc::new);
                monitor.remote_state = crate::remote::state_label(&host, self.remotes.state(&host));
            }
            None => {
                monitor.remote_snap = None;
                monitor.remote_state = None;
            }
        }
    }

    /// Gives the server tree the listings it is waiting for (asking the
    /// channel for the missing ones).
    fn feed_remote_tree(&mut self) {
        let Some(host) = self.sidebar.files.machine.clone() else {
            return;
        };
        let files = &mut self.sidebar.files;
        for dir in files.relist.drain(..) {
            self.remotes.forget_listing(&host, &dir.to_string_lossy());
        }
        for dir in files.tree.visible_dirs() {
            let path = dir.to_string_lossy().into_owned();
            let updated = self.remotes.take_updated(&host, &path);
            if !updated && !files.tree.needs_listing(&dir) {
                continue;
            }
            match self.remotes.listing(&host, &path) {
                Some(Ok(entries)) => {
                    let mut entries: Vec<mao_fs::Entry> = entries
                        .iter()
                        .map(|e| mao_fs::Entry {
                            name: e.name.clone(),
                            path: std::path::PathBuf::from(remote_join(&path, &e.name)),
                            is_dir: e.is_dir,
                        })
                        .collect();
                    entries.sort_by(|a, b| {
                        b.is_dir
                            .cmp(&a.is_dir)
                            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                    });
                    files.tree.on_listed(&dir, entries);
                }
                Some(Err(e)) => files.tree.on_failed(&dir, e.clone()),
                None => {}
            }
        }
    }

    /// The focused pane's server, its shell's integration setup and rc file.
    fn integration_target(&self) -> Option<(String, Option<&'static str>)> {
        let host = self.ws.focused_pane()?.remote.as_ref()?.host.clone();
        let rc = self
            .remotes
            .shell(&host)
            .map(mao_terminal::ShellKind::detect)
            .and_then(mao_terminal::integration::remote_setup)
            .map(|setup| setup.rc);
        Some((host, rc))
    }

    /// Asks before installing/removing the integration on the focused pane's
    /// server, naming the file that changes.
    fn confirm_integration(&mut self, install: bool) {
        let Some((host, rc)) = self.integration_target() else {
            tracing::info!("the focused pane is not on a server");
            return;
        };
        let Some(rc) = rc else {
            let shell = self.remotes.shell(&host).unwrap_or("its shell").to_owned();
            let lines = vec![
                format!("Can't integrate with {shell} on {host}."),
                "Supported: bash, zsh, fish.".to_owned(),
            ];
            if let Some(id) = self.ws.focused_id() {
                self.mascot.show(
                    id,
                    mascot::Mood::Error,
                    lines,
                    mascot::HOLD_FINISHED,
                    Instant::now(),
                );
            }
            return;
        };
        let (w, h) = (self.layout.status.right(), self.layout.status.y);
        let x = (self.cursor.x as f32).min(w - 320.0).max(0.0);
        let y = (self.cursor.y as f32).min(h - 80.0).max(0.0);
        self.context = Some(ContextMenu::install(x, y, &host, rc, install));
        self.window.request_redraw();
    }

    /// Sends the (confirmed) install/uninstall to `host`.
    fn run_integration(&mut self, host: &str, install: bool) {
        let Some(mao_terminal::integration::RemoteSetup { files, rc, line }) = self
            .remotes
            .shell(host)
            .map(mao_terminal::ShellKind::detect)
            .and_then(mao_terminal::integration::remote_setup)
        else {
            return;
        };
        let req = if install {
            mao_remote::Request::Install {
                rc: rc.to_owned(),
                line: line.to_owned(),
                files: files
                    .into_iter()
                    .map(|(name, text)| (name.to_owned(), text.as_bytes().to_vec()))
                    .collect(),
            }
        } else {
            mao_remote::Request::Uninstall { rc: rc.to_owned() }
        };
        self.remotes.queue(host, req);
    }

    /// Install/uninstall results from `host`: Maō says how it went.
    fn show_remote_notices(&mut self, host: &str) {
        for (ok, message) in self.remotes.take_notices(host) {
            let mut lines = vec![message];
            if ok && lines[0].starts_with("Integration installed") {
                lines.push("Reconnect, or run there: exec $SHELL -l".to_owned());
            }
            let anchor = self
                .pane_on(host)
                .map(|(id, _)| id)
                .or(self.ws.focused_id());
            if let Some(id) = anchor {
                let mood = if ok {
                    mascot::Mood::Success
                } else {
                    mascot::Mood::Error
                };
                self.mascot
                    .show(id, mood, lines, mascot::HOLD_SUMMON, Instant::now());
            }
            self.window.request_redraw();
        }
    }

    /// Reads a server file for the viewer (opened read-only when it arrives).
    fn open_remote_file(&mut self, path: &std::path::Path) {
        if let Some(host) = self.sidebar.files.machine.clone() {
            self.remotes
                .read(&host, &path.to_string_lossy(), REMOTE_FILE_LIMIT);
        }
    }

    /// Files a server sent: saved to a cache folder and shown read-only.
    fn open_remote_reads(&mut self, config: &Config, host: &str) {
        for (path, data) in self.remotes.take_reads(host) {
            let file = match data {
                Ok(f) => f,
                Err(e) => {
                    tracing::warn!("cannot read {host}:{path}: {e}");
                    continue;
                }
            };
            // Editable only if the login user may write it and it came whole.
            let lock = if !file.writable {
                Some("no permission")
            } else if file.size > file.bytes.len() as u64 {
                Some("too large")
            } else {
                None
            };
            let bytes = file.bytes;
            let cache = remote_cache_path(host, &path);
            let written = cache
                .parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|()| std::fs::write(&cache, &bytes));
            if let Err(e) = written {
                tracing::warn!("cannot cache {host}:{path}: {e}");
                continue;
            }
            // Already shown (F5): the viewer reloads the new copy by itself.
            let shown = self.ws.docs.values().any(|d| d.path == cache);
            if !shown {
                self.open_document(config, &cache, false);
            }
            for doc in self.ws.docs.values_mut() {
                if doc.path == cache {
                    doc.remote = Some(format!("{host}:{path}"));
                    doc.remote_lock = lock;
                    doc.dirty = true;
                }
            }
            if shown {
                continue;
            }
            self.sidebar.files.focused = true;
        }
    }

    /// Saves of server files that ended: the local copy takes what the server
    /// now has (through the document service, which then marks the pane
    /// saved), or the pane shows why not.
    fn apply_remote_saves(&mut self, host: &str) {
        for saved in self.remotes.take_saved(host) {
            let cache = remote_cache_path(host, &saved.path);
            let Some(doc) = self.ws.docs.values_mut().find(|d| d.path == cache) else {
                continue;
            };
            match saved.result {
                Ok(bytes) => match self.docs.as_ref() {
                    Some(service) => service.save(&cache, bytes, saved.version),
                    None => doc.on_saved(saved.version, Ok(())),
                },
                Err(crate::remote::SaveError::Conflict) => doc.on_conflict(saved.version),
                Err(crate::remote::SaveError::Failed(why)) => {
                    doc.on_saved(saved.version, Err(why));
                }
            }
            self.window.request_redraw();
        }
    }

    /// What followed server files gained: written to their copies, which the
    /// viewer watches (and stays at the end of, like `tail -f`).
    fn apply_remote_growth(&mut self, host: &str) {
        use std::io::Write;
        for grown in self.remotes.take_grown(host) {
            let cache = remote_cache_path(host, &grown.path);
            if !self.ws.docs.values().any(|d| d.path == cache) {
                continue;
            }
            let written = if grown.replace {
                std::fs::write(&cache, &grown.bytes)
            } else {
                std::fs::OpenOptions::new()
                    .append(true)
                    .open(&cache)
                    .and_then(|mut f| f.write_all(&grown.bytes))
            };
            if let Err(e) = written {
                tracing::warn!("cannot update {host}:{}: {e}", grown.path);
            }
        }
    }

    /// What the panels on screen need from the servers.
    fn remote_needs(&self) -> crate::remote::Needs {
        let mut needs = crate::remote::Needs::default();
        let hosts = self.connected_hosts();
        // Server files on screen are followed (logs grow), sidebar or not,
        // while a pane is still connected to their server.
        if let Some(tab) = self.ws.active_tab() {
            for id in tab.tree.panes() {
                if let Some((host, path)) = self
                    .ws
                    .docs
                    .get(&id)
                    .filter(|d| !d.is_modified() && !d.is_saving())
                    .and_then(|d| d.remote.as_deref())
                    .and_then(|r| r.split_once(':'))
                    && hosts.iter().any(|h| h == host)
                {
                    needs.follow.push((host.to_owned(), path.to_owned()));
                }
            }
        }
        if !self.sidebar.visible {
            return needs;
        }
        match self.sidebar.panel {
            Panel::Monitor => {
                if let Some(host) = self.sidebar.monitor.machine.clone()
                    && hosts.contains(&host)
                {
                    needs.ps.push(host.clone());
                    needs.sys = Some(host);
                }
            }
            Panel::Agents => needs.ps = hosts,
            Panel::Files => {
                needs.files = self
                    .ws
                    .focused_pane()
                    .and_then(|p| p.remote.as_ref())
                    .map(|r| r.host.clone());
                if needs.files.is_some() && needs.files == self.sidebar.files.machine {
                    needs.dirs = self
                        .sidebar
                        .files
                        .tree
                        .visible_dirs()
                        .iter()
                        .map(|d| d.to_string_lossy().into_owned())
                        .collect();
                }
            }
            Panel::Ssh => {}
        }
        needs
    }

    /// Keeps the channels in step with the panels; returns when to call again.
    fn remote_tick(&mut self) -> Option<Instant> {
        if self.sidebar.visible && self.sidebar.panel == Panel::Monitor {
            self.refresh_monitor();
        }
        let needs = self.remote_needs();
        let wake = self.remotes.sync(&needs, Instant::now());
        // The chips follow the panes' connections.
        if self.sidebar.visible && self.sidebar.panel == Panel::Monitor {
            let before = self.sidebar.monitor.machines.clone();
            self.refresh_monitor();
            if self.sidebar.monitor.machines != before {
                self.window.request_redraw();
            }
        }
        wake
    }

    /// Focuses a pane wherever it is.
    fn go_to_pane(&mut self, id: PaneId) {
        if let Some(t) = self.ws.tab_of(id) {
            self.activate_tab(t);
            self.ws.focus(id);
            self.sidebar.blur();
            self.update_title();
            self.window.request_redraw();
        }
    }

    /// Opens a terminal tab in `dir`.
    fn open_tab_in(&mut self, config: &Config, dir: &std::path::Path) {
        self.file_action(config, FileAction::OpenInNewTab, dir);
    }

    fn update_hover(&mut self) {
        let hit = self.hit();
        let icon = match &hit {
            Hit::Resize(d) => {
                use winit::window::ResizeDirection as D;
                match d {
                    D::East | D::West => CursorIcon::EwResize,
                    D::North | D::South => CursorIcon::NsResize,
                    D::NorthEast | D::SouthWest => CursorIcon::NeswResize,
                    D::NorthWest | D::SouthEast => CursorIcon::NwseResize,
                }
            }
            Hit::WindowButton(_) => CursorIcon::Default,
            Hit::TitleBar => CursorIcon::Default,
            Hit::Divider(d) if d.dir == SplitDir::Right => CursorIcon::ColResize,
            Hit::Divider(_) => CursorIcon::RowResize,
            Hit::Pane(_) => CursorIcon::Text,
            Hit::SidebarEdge => CursorIcon::ColResize,
            Hit::Tab(_)
            | Hit::CloseTab(_)
            | Hit::NewTab
            | Hit::PaletteRow(_)
            | Hit::Activity(_)
            | Hit::ContextItem(_)
            | Hit::DocButton(..)
            | Hit::MonitorSort(_)
            | Hit::Process(_)
            | Hit::SettingsClose
            | Hit::SettingsSegment(..)
            | Hit::SettingsControl(_)
            | Hit::SidebarRow(_)
            | Hit::Mascot
            | Hit::SshEditConfig
            | Hit::RemoteInstall
            | Hit::MonitorMachine(_) => CursorIcon::Pointer,
            Hit::Settings | Hit::SettingsRow(_) => CursorIcon::Default,
            Hit::None | Hit::Palette | Hit::Sidebar | Hit::Context => CursorIcon::Default,
        };
        if icon != self.cursor_icon {
            self.cursor_icon = icon;
            self.window.set_cursor(icon);
        }
        // Only chrome hover changes need a redraw.
        let chrome_hover = |h: &Hit| !matches!(h, Hit::Pane(_) | Hit::None);
        if hit != self.hover && (chrome_hover(&hit) || chrome_hover(&self.hover)) {
            self.window.request_redraw();
        }
        self.hover = hit;
    }

    fn on_cursor_moved(&mut self, config: &Config, pos: PhysicalPosition<f64>) {
        self.cursor = pos;
        if let Some(i) = self.slider_drag {
            self.settings_slide(i);
            return;
        }
        if self.sidebar_resize {
            // Measured from the sidebar's fixed side (the window edge), never
            // from something that moves as it resizes.
            if let Some(sb) = self.layout.sidebar {
                let x = pos.x as f32;
                let px = if self.sidebar_right {
                    sb.right() - x
                } else {
                    x - sb.x
                };
                self.sidebar.width =
                    (px / self.scale).clamp(crate::sidebar::MIN_WIDTH, crate::sidebar::MAX_WIDTH);
                self.relayout(config.terminal.padding);
            }
            return;
        }
        if let Some(drag) = self.tab_drag.as_mut() {
            if !drag.active {
                let moved = (pos.x - drag.start.x).hypot(pos.y - drag.start.y);
                drag.active = moved > f64::from(6.0 * self.scale);
            }
            if drag.active
                && let Some(slot) = self.layout.tabs.get(drag.index)
            {
                let tabs = &self.layout.tabs;
                let left = crate::workspace::lifted_left(tabs, slot.w, pos.x as f32, drag.grab);
                let now = Instant::now();
                // A fast drag can pass several tabs in one move; each passed
                // tab slides from its old slot to the one the dragged tab left.
                for _ in 0..tabs.len() {
                    let to = crate::workspace::drag_step(tabs, drag.index, left);
                    if to == drag.index {
                        break;
                    }
                    if let (Some(tab), Some(a), Some(b)) =
                        (self.ws.tabs.get(to), tabs.get(to), tabs.get(drag.index))
                    {
                        self.tab_slides.start(tab.id, a.x - b.x, now);
                    }
                    // Tabs are equal width: same rects, new order.
                    self.ws.move_tab(drag.index, to);
                    drag.index = to;
                }
                // The lifted tab follows the pointer.
                self.window.request_redraw();
            }
            return;
        }
        if let Some(drag) = self.tree_drag.as_mut() {
            let moved = (pos.x - drag.start.x).hypot(pos.y - drag.start.y);
            if moved > f64::from(6.0 * self.scale) {
                drag.active = true;
            }
            if drag.active {
                self.window.request_redraw();
            }
            return;
        }
        if let Some(d) = self.drag.clone() {
            if let Some(tab) = self.ws.active_tab_mut() {
                tab.tree.drag_divider(&d, pos.x as f32, pos.y as f32);
            }
            self.relayout(config.terminal.padding);
            return;
        }
        let (cell, mods) = (self.cell(), input::modifiers(self.modifiers));
        if let Some(id) = self.capture
            && let Some(doc) = self.ws.docs.get_mut(&id)
        {
            if doc.drag(pos.x as f32, pos.y as f32) {
                self.window.request_redraw();
            }
            return;
        }
        if let Some(id) = self.capture {
            if let Some(pane) = self.ws.panes.get_mut(&id)
                && pane.on_mouse_move(pos, cell, mods)
            {
                self.window.request_redraw();
            }
            return;
        }
        self.update_hover();
        if let Hit::Pane(id) = self.hover
            && let Some(pane) = self.ws.panes.get_mut(&id)
            && pane.on_mouse_move(pos, cell, mods)
        {
            self.window.request_redraw();
        }
    }

    fn on_mouse_input(
        &mut self,
        config: &Config,
        state: ElementState,
        button: MouseButton,
    ) -> Flow {
        let (cell, mods) = (self.cell(), input::modifiers(self.modifiers));
        // A click (not a selection) on the output of a running command: type to it.
        if state == ElementState::Released
            && button == MouseButton::Left
            && let Some(id) = self.capture
            && let Some(pane) = self.ws.panes.get_mut(&id)
            && pane.can_queue(config.input.editor)
            && !pane.terminal.has_selection()
        {
            pane.to_program = true;
            self.window.request_redraw();
        }
        if state == ElementState::Released {
            self.slider_drag = None;
            self.drag = None;
            if let Some(drag) = self.tab_drag.take() {
                self.drop_tab(&drag);
            }
            self.sidebar_resize = false;
            if let Some(drag) = self.tree_drag.take() {
                if drag.active {
                    // Dropped on a terminal: insert the path there.
                    if let Hit::Pane(id) = self.hit() {
                        self.ws.focus(id);
                        self.insert_path(config, &drag.path);
                    }
                } else if button == MouseButton::Left {
                    match self.sidebar.files.click(&drag.path, drag.is_dir) {
                        // A single click previews files; the tree keeps focus.
                        RowAction::None if !drag.is_dir && self.sidebar.files.machine.is_some() => {
                            self.open_remote_file(&drag.path);
                            self.sidebar.files.focused = true;
                        }
                        RowAction::None if !drag.is_dir => {
                            self.open_document(config, &drag.path, false);
                            self.sidebar.files.focused = true;
                        }
                        RowAction::None => {}
                        RowAction::Open(path) => self.file_action(config, FileAction::Open, &path),
                        RowAction::Cd(path) => self.cd_into(config, &path),
                    }
                }
                self.window.request_redraw();
                return Flow::Continue;
            }
            if let Some(id) = self.capture
                && let Some(doc) = self.ws.docs.get_mut(&id)
            {
                doc.release();
                self.capture = None;
                return Flow::Continue;
            }
            if let Some(id) = self.capture
                && let Some(pane) = self.ws.panes.get_mut(&id)
            {
                if pane.on_mouse_button(
                    state,
                    button,
                    self.cursor,
                    cell,
                    mods,
                    self.clipboard.as_mut(),
                ) {
                    self.window.request_redraw();
                }
                if !pane.has_mouse_capture() {
                    self.capture = None;
                }
            }
            return Flow::Continue;
        }

        let hit = self.hit();
        if self.settings.is_some() && self.palette.is_none() {
            match hit {
                Hit::SettingsClose => self.settings = None,
                Hit::SettingsSegment(i, k) => {
                    if let Some(v) = self.settings.as_mut() {
                        v.selected = i;
                    }
                    self.settings_change = self.settings_row(i).and_then(|r| r.choose(k));
                }
                Hit::SettingsControl(i) => {
                    if let Some(v) = self.settings.as_mut() {
                        v.selected = i;
                    }
                    let slider = self.settings_row(i).is_some_and(|r| {
                        matches!(r.control, crate::settings::Control::Slider { .. })
                    });
                    if slider {
                        self.slider_drag = Some(i);
                        self.settings_slide(i);
                    } else {
                        self.settings_change = self.settings_row(i).and_then(|r| r.activate());
                    }
                }
                Hit::SettingsRow(i) => {
                    if let Some(v) = self.settings.as_mut() {
                        v.selected = i;
                    }
                }
                Hit::Settings => {}
                // A click outside the card closes it.
                _ => self.settings = None,
            }
            self.window.request_redraw();
            return Flow::Continue;
        }
        if let Some(menu) = self.context.take() {
            if let Hit::ContextItem(i) = hit
                && let Some(&action) = menu.items.get(i)
            {
                match action {
                    FileAction::GoToPane => {
                        if let Some(id) = menu.pane {
                            self.go_to_pane(id);
                        }
                    }
                    FileAction::OpenSessions => {
                        if let Some(dir) = &menu.sessions
                            && let Err(e) = mao_fs::open_with_default_app(dir)
                        {
                            tracing::warn!("cannot open {}: {e}", dir.display());
                        }
                    }
                    FileAction::CopyPid => {
                        if let (Some((pid, _)), Some(clipboard)) =
                            (&menu.process, self.clipboard.as_mut())
                        {
                            let _ = clipboard.set_text(pid.to_string());
                        }
                    }
                    // Ask again before killing.
                    FileAction::KillProcess => self.context = Some(menu.confirm_kill()),
                    FileAction::ConfirmKill => {
                        if let (Some((pid, _)), Some(sampler)) = (&menu.process, &self.sampler) {
                            sampler.kill(*pid);
                        }
                    }
                    FileAction::Cancel => {}
                    FileAction::Connect | FileAction::ConnectSplit => {
                        if let Some(alias) = &menu.ssh {
                            self.connect_ssh(config, alias, action == FileAction::ConnectSplit);
                        }
                    }
                    FileAction::CopySshCommand => {
                        if let (Some(alias), Some(clipboard)) = (&menu.ssh, self.clipboard.as_mut())
                        {
                            let _ = clipboard.set_text(format!("ssh {alias}"));
                        }
                    }
                    FileAction::EditSshConfig => self.open_document(config, &menu.target, true),
                    FileAction::SaveAndClose => {
                        if let Some(id) = menu.pane {
                            if let Some(doc) = self.ws.docs.get_mut(&id) {
                                doc.close_when_saved = true;
                            }
                            self.save_document(id);
                        }
                    }
                    FileAction::CloseWithoutSaving => {
                        if let Some(id) = menu.pane {
                            return self.close_pane_now(config, id);
                        }
                    }
                    FileAction::QuitWithoutSaving => return Flow::Quit,
                    FileAction::InstallIntegration | FileAction::UninstallIntegration => {
                        if let Some(host) = &menu.ssh {
                            self.run_integration(host, action == FileAction::InstallIntegration);
                        }
                    }
                    _ => self.file_action(config, action, &menu.target),
                }
            }
            self.window.request_redraw();
            return Flow::Continue;
        }
        if self.palette.is_some() {
            match hit {
                Hit::PaletteRow(i) => {
                    let item = self
                        .palette
                        .as_ref()
                        .and_then(|p| p.matches.get(i).copied());
                    let theme = self
                        .palette
                        .as_ref()
                        .zip(item)
                        .and_then(|(p, i)| p.theme(i))
                        .map(|t| t.name.clone());
                    let host = self
                        .palette
                        .as_ref()
                        .zip(item)
                        .and_then(|(p, i)| p.host(i))
                        .map(str::to_owned);
                    self.palette = None;
                    self.window.request_redraw();
                    if let Some(alias) = host {
                        self.connect_ssh(config, &alias, false);
                        return Flow::Continue;
                    }
                    match (theme, item) {
                        (Some(name), _) => self.theme_request = Some((name, true)),
                        (None, Some(crate::palette::Item::Action(action))) => {
                            return self.run(config, action);
                        }
                        _ => {}
                    }
                }
                Hit::Palette => {}
                _ => {
                    if let Some(original) = self.palette.as_ref().and_then(Palette::original_theme)
                    {
                        self.theme_request = Some((original.to_owned(), false));
                    }
                    self.palette = None;
                    self.window.request_redraw();
                }
            }
            return Flow::Continue;
        }

        match (hit, button) {
            (Hit::Resize(dir), MouseButton::Left) => {
                if let Err(e) = self.window.drag_resize_window(dir) {
                    tracing::debug!("resize drag failed: {e}");
                }
            }
            (Hit::WindowButton(b), MouseButton::Left) => match b {
                chrome::WindowButton::Minimize => self.window.set_minimized(true),
                chrome::WindowButton::Maximize => {
                    self.window.set_maximized(!self.window.is_maximized());
                }
                chrome::WindowButton::Close => return self.request_quit(),
            },
            (Hit::TitleBar, MouseButton::Left) => {
                let now = Instant::now();
                let double = self
                    .title_click
                    .is_some_and(|t| now.duration_since(t) < std::time::Duration::from_millis(400));
                self.title_click = (!double).then_some(now);
                if double {
                    self.window.set_maximized(!self.window.is_maximized());
                } else if let Err(e) = self.window.drag_window() {
                    tracing::debug!("window drag failed: {e}");
                }
            }
            (Hit::Tab(i), MouseButton::Left) => {
                self.activate_tab(i);
                let grab = self
                    .layout
                    .tabs
                    .get(i)
                    .map_or(0.0, |r| self.cursor.x as f32 - r.x);
                self.tab_drag = Some(TabDrag {
                    index: i,
                    start: self.cursor,
                    grab,
                    active: false,
                });
            }
            (Hit::Tab(i) | Hit::CloseTab(i), MouseButton::Middle)
            | (Hit::CloseTab(i), MouseButton::Left) => return self.close_tab(config, i),
            (Hit::NewTab, MouseButton::Left) => return self.run(config, Action::NewTab),
            (Hit::Divider(d), MouseButton::Left) => self.drag = Some(d),
            (Hit::Activity(Activity::Panel(panel)), MouseButton::Left) => {
                let show = !(self.sidebar.visible && self.sidebar.panel == panel);
                self.set_sidebar(config, show, panel);
            }
            (Hit::Mascot, MouseButton::Left) => {
                self.mascot.dismiss();
                self.mascot_place = None;
                self.window.request_redraw();
            }
            (Hit::Activity(Activity::Settings), MouseButton::Left) => {
                return self.run(config, Action::OpenSettings);
            }
            (Hit::SidebarEdge, MouseButton::Left) => self.sidebar_resize = true,
            (Hit::DocButton(id, button), MouseButton::Left) => {
                self.ws.focus(id);
                self.update_title();
                let source = self.ws.docs.get(&id).is_some_and(|d| d.source);
                let action = match button {
                    DocButton::Close => return self.close_pane(config, id),
                    // Segmented: only a change of view toggles.
                    DocButton::Preview | DocButton::Source
                        if source == (button == DocButton::Source) =>
                    {
                        return Flow::Continue;
                    }
                    DocButton::Preview | DocButton::Source => Action::ToggleMarkdownSource,
                    DocButton::Wrap => Action::ToggleWordWrap,
                    DocButton::External => Action::OpenDocumentExternally,
                    DocButton::Fit => {
                        if let Some(doc) = self.ws.docs.get_mut(&id) {
                            if doc.zoom.is_none() {
                                doc.zoom_actual();
                            } else {
                                doc.zoom_fit();
                            }
                        }
                        self.window.request_redraw();
                        return Flow::Continue;
                    }
                };
                self.doc_action(action);
            }
            (Hit::Pane(id), _) if self.ws.docs.contains_key(&id) => {
                self.sidebar.blur();
                if self.ws.focused_id() != Some(id) {
                    self.ws.focus(id);
                    self.update_title();
                }
                let shift = self.modifiers.shift_key();
                let (x, y) = (self.cursor.x as f32, self.cursor.y as f32);
                if let Some(doc) = self.ws.docs.get_mut(&id)
                    && button == MouseButton::Left
                    && doc.body.contains(x, y)
                {
                    doc.press(x, y, shift);
                    if doc.has_capture() {
                        self.capture = Some(id);
                    }
                }
                self.window.request_redraw();
            }
            (Hit::SidebarRow(i), MouseButton::Left | MouseButton::Right)
                if self.sidebar.panel == Panel::Ssh =>
            {
                if let Some(host) = self.sidebar.ssh.host_at_row(i).cloned() {
                    self.sidebar.ssh.selected = i;
                    self.sidebar.ssh.focused = true;
                    if button == MouseButton::Right {
                        self.context = Some(ContextMenu::ssh(
                            self.cursor.x as f32,
                            self.cursor.y as f32,
                            &host,
                        ));
                    } else {
                        self.connect_ssh(config, &host.alias, false);
                    }
                    self.window.request_redraw();
                }
            }
            (Hit::SidebarRow(i), MouseButton::Left | MouseButton::Right)
                if self.sidebar.panel == Panel::Agents =>
            {
                if let Some(entry) = self.sidebar.agents.entry_at_row(i).cloned() {
                    self.sidebar.agents.selected = Some(entry.agent.pid);
                    if button == MouseButton::Right {
                        self.context = Some(ContextMenu::agent(
                            self.cursor.x as f32,
                            self.cursor.y as f32,
                            &entry,
                        ));
                    } else if let Some((pane, _)) = entry.pane {
                        self.go_to_pane(pane);
                    } else if let Some(cwd) =
                        entry.agent.cwd.as_ref().filter(|_| entry.machine.is_none())
                    {
                        self.open_tab_in(config, cwd);
                    }
                    self.window.request_redraw();
                }
            }
            (Hit::SshEditConfig, MouseButton::Left) => self.edit_ssh_config(config),
            (Hit::RemoteInstall, MouseButton::Left) => self.confirm_integration(true),
            (Hit::MonitorMachine(i), MouseButton::Left) => {
                let monitor = &mut self.sidebar.monitor;
                monitor.machine = i
                    .checked_sub(1)
                    .and_then(|k| monitor.machines.get(k).cloned());
                monitor.selected = None;
                monitor.scroll = 0.0;
                self.refresh_monitor();
                self.window.request_redraw();
            }
            (Hit::MonitorSort(sort), MouseButton::Left) => {
                self.sidebar.monitor.sort = sort;
                self.window.request_redraw();
            }
            (Hit::Process(pid), MouseButton::Left | MouseButton::Right) => {
                self.sidebar.monitor.selected = Some(pid);
                if button == MouseButton::Right {
                    let name = self
                        .sidebar
                        .monitor
                        .shown()
                        .and_then(|s| s.processes.as_ref())
                        .and_then(|ps| ps.iter().find(|p| p.pid == pid))
                        .map_or_else(|| "process".to_owned(), |p| p.name.clone());
                    let mut menu =
                        ContextMenu::process(self.cursor.x as f32, self.cursor.y as f32, pid, name);
                    // A server's process: killing it here would hit a local pid.
                    if self.sidebar.monitor.machine.is_some() {
                        menu.items.retain(|a| *a == FileAction::CopyPid);
                    }
                    self.context = Some(menu);
                }
                self.window.request_redraw();
            }
            (Hit::SidebarRow(i), MouseButton::Left | MouseButton::Right) => {
                let rows = self.sidebar.files.row_paths();
                if let Some((path, is_dir)) = rows.get(i).cloned() {
                    self.sidebar.files.focused = true;
                    self.sidebar.files.selected = Some(path.clone());
                    if button == MouseButton::Right {
                        let (x, y) = (self.cursor.x as f32, self.cursor.y as f32);
                        self.context = Some(if self.sidebar.files.machine.is_some() {
                            ContextMenu::remote_entry(x, y, path, is_dir)
                        } else {
                            ContextMenu::new(x, y, path, is_dir)
                        });
                    } else {
                        // Resolved on release: a click, or a drag onto a terminal.
                        self.tree_drag = Some(TreeDrag {
                            path,
                            is_dir,
                            start: self.cursor,
                            active: false,
                        });
                    }
                    self.window.request_redraw();
                }
            }
            (Hit::Sidebar, _) => {
                self.sidebar.files.focused = self.sidebar.panel == Panel::Files;
                self.sidebar.ssh.focused = self.sidebar.panel == Panel::Ssh;
                self.window.request_redraw();
            }
            (Hit::Pane(id), _)
                if self
                    .ws
                    .panes
                    .get(&id)
                    .and_then(|p| p.input_drawn)
                    .is_some_and(|r| r.contains(self.cursor.x as f32, self.cursor.y as f32)) =>
            {
                self.sidebar.blur();
                if self.ws.focused_id() != Some(id) {
                    self.ws.focus(id);
                    self.update_title();
                }
                if let Some(pane) = self.ws.panes.get_mut(&id) {
                    pane.to_program = false;
                }
                self.right_click_editor(config, id, state, button);
                self.window.request_redraw();
            }
            (Hit::Pane(id), _) => {
                self.sidebar.blur();
                if self.ws.focused_id() != Some(id) {
                    self.ws.focus(id);
                    self.update_title();
                    self.window.request_redraw();
                }
                if self.right_click_editor(config, id, state, button) {
                    return Flow::Continue;
                }
                if let Some(pane) = self.ws.panes.get_mut(&id) {
                    if pane.on_mouse_button(
                        state,
                        button,
                        self.cursor,
                        cell,
                        mods,
                        self.clipboard.as_mut(),
                    ) {
                        self.window.request_redraw();
                    }
                    if pane.has_mouse_capture() {
                        self.capture = Some(id);
                    }
                }
            }
            _ => {}
        }
        Flow::Continue
    }

    /// Windows: a right click at the prompt copies the selection (terminal or
    /// input editor), else pastes into the input editor rather than behind it.
    /// Returns whether it was handled.
    fn right_click_editor(
        &mut self,
        config: &Config,
        id: PaneId,
        state: ElementState,
        button: MouseButton,
    ) -> bool {
        if !cfg!(windows) || button != MouseButton::Right || state != ElementState::Pressed {
            return false;
        }
        let Some(pane) = self.ws.panes.get_mut(&id) else {
            return false;
        };
        if !pane.editor_active(config.input.editor) {
            return false;
        }
        if pane.copy_selection(self.clipboard.as_mut()) {
            pane.terminal.clear_selection();
        } else if let Some(text) = pane.editor.line.selected_text() {
            if let Some(clipboard) = self.clipboard.as_mut() {
                let _ = clipboard.set_text(text.to_owned());
            }
        } else if let Some(text) = self.clipboard.as_mut().and_then(|c| c.get_text().ok()) {
            self.paste_into_editor(config, id, &text);
        }
        self.window.request_redraw();
        true
    }

    fn on_wheel(&mut self, delta: winit::event::MouseScrollDelta) {
        let (cell, mods, pos) = (self.cell(), input::modifiers(self.modifiers), self.cursor);
        let hit = self.hit();
        if self.settings.is_some()
            && matches!(
                hit,
                Hit::Settings
                    | Hit::SettingsRow(_)
                    | Hit::SettingsControl(_)
                    | Hit::SettingsSegment(..)
            )
        {
            let dy = match delta {
                winit::event::MouseScrollDelta::LineDelta(_, y) => -y * self.metrics.px(40.0),
                winit::event::MouseScrollDelta::PixelDelta(p) => -p.y as f32,
            };
            if let Some(g) = self.settings_geometry()
                && let Some(v) = self.settings.as_mut()
            {
                v.scroll = (v.scroll + dy).clamp(0.0, (g.content_h - g.list.h).max(0.0));
            }
            self.window.request_redraw();
            return;
        }
        if matches!(
            hit,
            Hit::SidebarRow(_) | Hit::Sidebar | Hit::Process(_) | Hit::MonitorSort(_)
        ) {
            let rows = match delta {
                winit::event::MouseScrollDelta::LineDelta(_, y) => -(y * 3.0) as isize,
                winit::event::MouseScrollDelta::PixelDelta(p) => {
                    -(p.y as f32 / self.metrics.row) as isize
                }
            };
            let visible = self.layout.visible_rows(&self.metrics);
            match self.sidebar.panel {
                Panel::Files => self.sidebar.files.scroll_by(rows, visible),
                Panel::Agents => self.sidebar.agents.scroll_by(rows, visible),
                Panel::Ssh => self.sidebar.ssh.scroll_by(rows, visible),
                Panel::Monitor => {
                    let max = (self.panel_hits.content_h - self.layout.sidebar_rows.h).max(0.0);
                    let m = &mut self.sidebar.monitor;
                    m.scroll = (m.scroll + rows as f32 * self.metrics.row).clamp(0.0, max);
                }
            }
            self.update_hover();
            self.window.request_redraw();
            return;
        }
        if let Hit::Pane(id) | Hit::DocButton(id, _) = hit
            && let Some(doc) = self.ws.docs.get_mut(&id)
        {
            let lines = match delta {
                winit::event::MouseScrollDelta::LineDelta(x, y) => (x, y),
                winit::event::MouseScrollDelta::PixelDelta(p) => {
                    (p.x as f32 / cell.height, p.y as f32 / cell.height)
                }
            };
            if doc.image().is_some() {
                if lines.1 != 0.0 {
                    let factor = 1.15f32.powf(lines.1);
                    doc.zoom_by(factor);
                }
            } else if mods.shift || lines.0 != 0.0 {
                let dx = if lines.0 != 0.0 { -lines.0 } else { -lines.1 };
                doc.scroll_columns((dx * 6.0).round() as isize);
            } else {
                doc.scroll_by((-lines.1 * 3.0).round() as isize);
            }
            self.window.request_redraw();
            return;
        }
        if let Hit::Pane(id) = hit
            && let Some(pane) = self.ws.panes.get_mut(&id)
            && pane.on_wheel(delta, pos, cell, mods)
        {
            self.window.request_redraw();
        }
    }

    fn on_terminal_event(&mut self, pane_id: PaneId, session: u64, event: TerminalEvent) {
        if self.sessions.get(&pane_id) != Some(&session) {
            return; // From a terminal that was closed or replaced.
        }
        let visible = self.ws.active_tab().is_some_and(|t| {
            t.layout(self.layout.content, self.metrics.gap)
                .iter()
                .any(|(id, _)| *id == pane_id)
        });
        let tab_index = self.ws.tab_of(pane_id);
        let Some(pane) = self.ws.panes.get_mut(&pane_id) else {
            return;
        };
        match event {
            TerminalEvent::Wakeup => {
                if pane.pending_submit.is_some() {
                    pane.last_output = Instant::now();
                }
                if visible {
                    self.window.request_redraw();
                } else if let Some(tab) = tab_index.and_then(|i| self.ws.tabs.get_mut(i))
                    && !tab.activity
                {
                    tab.activity = true;
                    self.window.request_redraw();
                }
            }
            TerminalEvent::Title(title) => {
                pane.title = title;
                self.update_title();
                self.window.request_redraw();
            }
            TerminalEvent::ResetTitle => {
                pane.title.clear();
                self.update_title();
                self.window.request_redraw();
            }
            TerminalEvent::Bell => {
                tracing::debug!(pane = pane_id, "bell");
                self.window.request_user_attention(None);
            }
            TerminalEvent::ClipboardStore(text) => {
                if let Some(clipboard) = self.clipboard.as_mut() {
                    let _ = clipboard.set_text(text);
                }
            }
            TerminalEvent::Exited(code) => pane.on_shell_exit(code),
            TerminalEvent::Shell(mao_terminal::ShellEvent::Open(path)) if pane.remote.is_some() => {
                // `mao open` on a server: that server's file, read-only.
                let host = pane
                    .remote
                    .as_ref()
                    .map(|r| r.host.clone())
                    .unwrap_or_default();
                // (Windows turned `file://host/p` into `\\host\p`: back to `/p`.)
                let mut remote_path = path.to_string_lossy().replace('\\', "/");
                if let Some(rest) = remote_path.strip_prefix("//") {
                    remote_path = rest
                        .find('/')
                        .map_or_else(|| "/".to_owned(), |i| rest[i..].to_owned());
                }
                tracing::debug!(host, remote_path, "mao open on a server");
                self.remotes.read(&host, &remote_path, REMOTE_FILE_LIMIT);
                self.window.request_redraw();
            }
            TerminalEvent::Shell(mao_terminal::ShellEvent::Open(path)) => {
                tracing::debug!(path = %path.display(), "mao open");
                // Opened by the caller, which has the config.
                self.pending_open = Some(path);
                self.window.request_redraw();
            }
            TerminalEvent::Shell(event) => {
                tracing::trace!(pane = pane_id, ?event, "shell event");
                let call = self.mascot_call(pane_id, tab_index, &event);
                let prompt_ready = event == mao_terminal::ShellEvent::PromptEnd;
                if let Some(pane) = self.ws.panes.get_mut(&pane_id) {
                    // Windows: a host in OSC 7 outside an SSH session is a file
                    // share (`\\server\share`), not a server.
                    let event = match event {
                        mao_terminal::ShellEvent::HostCwd { host, path }
                            if cfg!(windows) && pane.remote.is_none() =>
                        {
                            mao_terminal::ShellEvent::Cwd(mao_terminal::unc_path(&host, &path))
                        }
                        e => e,
                    };
                    pane.on_shell_event(event);
                }
                // A line queued for this pane's first prompt (SSH connect):
                // submitted once the prompt settles (`pending_tick`).
                if prompt_ready && let Some(pane) = self.ws.panes.get_mut(&pane_id) {
                    pane.take_queued();
                }
                if prompt_ready
                    && let Some(pane) = self.ws.panes.get_mut(&pane_id)
                    && pane.pending_submit.is_some()
                {
                    pane.prompt_seen.get_or_insert_with(Instant::now);
                }
                if let Some((anchor, mood, lines, hold)) = call {
                    self.mascot.show(anchor, mood, lines, hold, Instant::now());
                }
                self.update_title();
                self.window.request_redraw();
            }
        }
    }

    fn draw(&mut self, background: [u8; 3]) -> Result<FrameOutcome, mao_render::RenderError> {
        self.sync_sidebar();
        // The input box appears/disappears (integration seen, full-screen apps):
        // that changes the terminal's size.
        let bottom = self.input_bottom;
        if self
            .ws
            .panes
            .values()
            .any(|p| p.wants_box(bottom) != p.input_rect.is_some())
        {
            self.relayout(self.metrics.pad / self.scale);
        }
        self.visible.clear();
        self.inputs.clear();
        let cell = self.cell();
        let editor_enabled = self.editor_enabled;
        let input_colors = OverlayColors {
            bg: self.colors.raised,
            ..self.overlay_colors
        };
        if let Some(tab) = self.ws.active_tab() {
            let focused_pane = tab.focused;
            self.images.clear();
            for (id, _) in tab.layout(self.layout.content, self.metrics.gap) {
                if let Some(doc) = self.ws.docs.get_mut(&id) {
                    doc.upload_image(&mut self.renderer);
                    if let Some(draw) = doc.image_draw() {
                        self.images.push(draw);
                    } else {
                        doc.render(&mut self.renderer, &self.doc_colors, &mut self.row_buf);
                        self.visible.push(id);
                    }
                    continue;
                }
                self.visible.push(id);
                let Some(pane) = self.ws.panes.get_mut(&id) else {
                    continue;
                };
                let full = std::mem::take(&mut pane.full_redraw);
                if full {
                    self.renderer.invalidate_grid(id);
                }
                let focused = self.focused && id == focused_pane && self.palette.is_none();

                // Bottom mode: the editor lives in the input box; the live prompt
                // rows are hidden from the output above.
                if let Some(base) = pane.input_rect {
                    let at_prompt = pane.editor_active(editor_enabled);
                    let editing = at_prompt || pane.queueing(editor_enabled);
                    let (m, pad) = (&self.metrics, self.metrics.pad);
                    let grid_x = (base.x + pad).round();
                    let cols = (((base.w - 2.0 * pad) / cell.width).floor().max(4.0)) as usize;
                    let input_id = id | INPUT_GRID;
                    let mut hidden: Vec<usize> = Vec::new();
                    let mut rect = base;
                    let mut grid_rect = None;
                    // Rows of output (the rest of the screen is empty).
                    let mut used = rows_in_use(
                        pane.terminal.cursor_position().map(|(r, _)| r),
                        usize::from(pane.terminal.size().rows),
                    );
                    if editing {
                        if at_prompt && let Some((row, _)) = pane.terminal.cursor_position() {
                            let start = pane.terminal.wrapped_start(row);
                            hidden = (start..=row).collect();
                            used = start;
                        }
                        let o = overlay::layout(
                            &pane.editor,
                            (0, 2),
                            cols,
                            MAX_INPUT_ROWS,
                            &input_colors,
                        );
                        let n = o.rows.len().max(1);
                        let extra = (n - 1) as f32 * cell.height;
                        rect = Rect::new(
                            base.x,
                            (base.y - extra).max(pane.rect.y),
                            base.w,
                            base.h + extra,
                        );
                        let gy = (rect.y + m.px(30.0)).round();
                        let g =
                            Rect::new(grid_x, gy, cols as f32 * cell.width, n as f32 * cell.height);
                        self.renderer.set_grid_layout(
                            input_id,
                            (g.x, g.y),
                            cols,
                            n,
                            [g.x, g.y, g.w, g.h],
                        );
                        let blank = mao_render::GridCell {
                            ch: ' ',
                            fg: input_colors.fg,
                            bg: input_colors.bg,
                            style: mao_render::CellStyle::default(),
                        };
                        for r in 0..n {
                            self.row_buf.clear();
                            self.row_buf.resize(cols, blank);
                            if r == 0 {
                                self.row_buf[0] = mao_render::GridCell {
                                    ch: '❯',
                                    fg: self.overlay_colors.cursor,
                                    ..blank
                                };
                            }
                            for (rr, c, cellv) in &o.cells {
                                if *rr == r
                                    && let Some(slot) = self.row_buf.get_mut(*c)
                                {
                                    *slot = *cellv;
                                }
                            }
                            self.renderer.set_row(input_id, r, self.row_buf.drain(..));
                        }
                        self.renderer.set_cursor(
                            input_id,
                            Some(mao_render::Cursor {
                                row: o.caret.0,
                                col: o.caret.1,
                                shape: if focused {
                                    mao_render::CursorShape::Beam
                                } else {
                                    mao_render::CursorShape::HollowBlock
                                },
                                color: self.overlay_colors.cursor,
                                wide: false,
                            }),
                        );
                        self.visible.push(input_id);
                        let (_, mc) = o.menu_anchor;
                        pane.menu_anchor = Some((
                            g.x + mc as f32 * cell.width,
                            self.layout.content.bottom() + 10_000.0,
                            rect.y,
                        ));
                        grid_rect = Some(g);
                    } else {
                        pane.menu_anchor = None;
                    }
                    // Warp-style: short output sits right above the input box.
                    let size = pane.terminal.size();
                    let shift = usize::from(size.rows).saturating_sub(used) as f32 * cell.height;
                    pane.origin = (pane.base_origin.0, pane.base_origin.1 + shift);
                    // Keep the output's text out of a grown box.
                    self.renderer.set_grid_layout(
                        id,
                        pane.origin,
                        usize::from(size.cols),
                        usize::from(size.rows),
                        [pane.rect.x, pane.rect.y, pane.rect.w, rect.y - pane.rect.y],
                    );
                    pane.input_drawn = Some(rect);
                    // On a server: its place, and no local git branch.
                    let (cwd, branch) = match pane.remote_label() {
                        Some(label) => (format!("⇄ {label}"), None),
                        None => (
                            pane.cwd
                                .as_ref()
                                .map_or_else(String::new, |p| short_path(p)),
                            pane.git_branch().map(str::to_owned),
                        ),
                    };
                    self.inputs.push(InputView {
                        rect,
                        grid: grid_rect,
                        cwd,
                        branch,
                        exit: pane.last_exit,
                        running: pane
                            .running
                            .as_ref()
                            .filter(|_| !at_prompt)
                            .map(|cmd| match pane.queue.len() {
                                _ if pane.to_program => format!("{cmd}  · typing to program"),
                                0 => cmd.clone(),
                                n => format!("{cmd}  · {n} queued"),
                            }),
                        focused,
                    });

                    let stale = std::mem::replace(&mut pane.overlay_rows, hidden);
                    pane.terminal.invalidate_rows(
                        stale.into_iter().chain(pane.overlay_rows.iter().copied()),
                    );
                    let renderer = &mut self.renderer;
                    let row_buf = &mut self.row_buf;
                    let hidden = &pane.overlay_rows;
                    let bg = self.overlay_colors.bg;
                    let info = pane.terminal.render(
                        RenderOptions {
                            focused,
                            force_full: full,
                            hide_cursor: editing,
                        },
                        |row, cells| {
                            if hidden.contains(&row) {
                                row_buf.clear();
                                row_buf.extend(cells.iter().map(|_| mao_render::GridCell {
                                    ch: ' ',
                                    fg: bg,
                                    bg,
                                    style: mao_render::CellStyle::default(),
                                }));
                                renderer.set_row(id, row, row_buf.drain(..));
                            } else {
                                renderer.set_row(id, row, cells.iter().map(to_grid_cell));
                            }
                        },
                    );
                    renderer.set_cursor(
                        id,
                        if editing {
                            None
                        } else {
                            info.cursor.map(to_cursor)
                        },
                    );
                    continue;
                }
                pane.input_drawn = None;

                // The prompt editor, drawn over the terminal where the prompt ends.
                let size = pane.terminal.size();
                let overlay = if pane.editor_active(editor_enabled) {
                    pane.terminal.cursor_position().map(|start| {
                        overlay::layout(
                            &pane.editor,
                            start,
                            usize::from(size.cols),
                            usize::from(size.rows),
                            &self.overlay_colors,
                        )
                    })
                } else {
                    None
                };
                let new_rows = overlay.as_ref().map(|o| o.rows.clone()).unwrap_or_default();
                let stale = std::mem::replace(&mut pane.overlay_rows, new_rows);
                pane.terminal
                    .invalidate_rows(stale.into_iter().chain(pane.overlay_rows.iter().copied()));

                let renderer = &mut self.renderer;
                let row_buf = &mut self.row_buf;
                let info = pane.terminal.render(
                    RenderOptions {
                        focused,
                        force_full: full,
                        hide_cursor: overlay.is_some(),
                    },
                    |row, cells| match &overlay {
                        Some(o) if o.rows.contains(&row) => {
                            row_buf.clear();
                            row_buf.extend(cells.iter().map(to_grid_cell));
                            for (r, c, cell) in &o.cells {
                                if *r == row
                                    && let Some(slot) = row_buf.get_mut(*c)
                                {
                                    *slot = *cell;
                                }
                            }
                            renderer.set_row(id, row, row_buf.drain(..));
                        }
                        _ => renderer.set_row(id, row, cells.iter().map(to_grid_cell)),
                    },
                );
                let cursor = match &overlay {
                    Some(o) => Some(mao_render::Cursor {
                        row: o.caret.0,
                        col: o.caret.1,
                        shape: if focused {
                            mao_render::CursorShape::Beam
                        } else {
                            mao_render::CursorShape::HollowBlock
                        },
                        color: self.overlay_colors.cursor,
                        wide: false,
                    }),
                    None => info.cursor.map(to_cursor),
                };
                renderer.set_cursor(id, cursor);
                pane.menu_anchor = overlay.as_ref().map(|o| {
                    let (r, c) = o.menu_anchor;
                    let x = pane.origin.0 + c as f32 * cell.width;
                    let top = pane.origin.1 + r as f32 * cell.height;
                    (x, top + cell.height, top)
                });
            }
        }
        let lifted_tab = self.tab_motion();
        let drag_label = self.tree_drag.as_ref().filter(|d| d.active).map(|d| {
            d.path.file_name().map_or_else(
                || d.path.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            )
        });
        let menu = self.ws.focused_pane().and_then(|p| {
            let menu = p.editor.menu.as_ref()?;
            let (x, below, above) = p.menu_anchor?;
            Some(MenuView {
                menu,
                x,
                below,
                above,
            })
        });
        // Maō hides behind menus and modal screens (they share his layer).
        let now = Instant::now();
        let covered = self.palette.is_some()
            || self.settings.is_some()
            || self.context.is_some()
            || menu.is_some();
        self.mascot_place = self
            .mascot
            .current
            .as_ref()
            .filter(|_| !covered)
            .and_then(|a| {
                Some(crate::mascot::place(
                    a,
                    self.mascot_area(a.pane)?,
                    &self.metrics,
                    now,
                ))
            });
        let mascot = self
            .mascot
            .current
            .as_ref()
            .zip(self.mascot_place.as_ref())
            .map(|(a, p)| (a, p, now));
        self.panel_hits = chrome::draw(
            &mut self.ui,
            &DrawState {
                mascot,
                settings: self
                    .settings
                    .as_ref()
                    .map(|v| (v, self.settings_entries.as_slice())),
                inputs: &self.inputs,
                maximized: self.custom_frame && self.window.is_maximized(),
                layout: &self.layout,
                metrics: &self.metrics,
                colors: &self.colors,
                workspace: &self.ws,
                palette: self.palette.as_ref(),
                hover: &self.hover,
                window_focused: self.focused,
                menu,
                sidebar: &self.sidebar,
                icons: self.renderer.icon_font(),
                context: self.context.as_ref(),
                drag: drag_label
                    .as_deref()
                    .map(|l| (l, self.cursor.x as f32, self.cursor.y as f32)),
                tab_dx: &self.tab_dx,
                lifted_tab,
            },
        );
        self.renderer
            .render(background, &self.visible, &self.images, &self.ui)
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.win.is_some() {
            return;
        }
        match self.create_window(event_loop) {
            Ok(mut win) => {
                // Testing aid: submit this line at the first prompt, as if typed.
                if let Ok(line) = std::env::var("MAO_DEBUG_SUBMIT")
                    && let Some(pane) = win.ws.focused_pane_mut()
                {
                    pane.pending_submit = Some(line);
                }
                // Testing aid: open this file in a document pane at startup.
                // (`ssh:<host>:<path>`: that server's file, as from the file tree.)
                if let Ok(path) = std::env::var("MAO_DEBUG_OPEN") {
                    if let Some((host, file)) =
                        path.strip_prefix("ssh:").and_then(|r| r.split_once(':'))
                    {
                        win.remotes.read(host, file, REMOTE_FILE_LIMIT);
                    } else {
                        win.open_document(&self.config, std::path::Path::new(&path), true);
                    }
                }
                // Testing aid: run actions by palette name at startup, separated by `|`
                // (e.g. `MAO_DEBUG_ACTIONS="Split Pane Right|New Tab"`); `ssh:<alias>`
                // connects like a click on that host in the SSH panel.
                if let Ok(list) = std::env::var("MAO_DEBUG_ACTIONS") {
                    for name in list.split('|').map(str::trim).filter(|n| !n.is_empty()) {
                        if let Some(alias) = name.strip_prefix("ssh:") {
                            win.connect_ssh(&self.config, alias, false);
                            continue;
                        }
                        match crate::actions::PALETTE
                            .iter()
                            .chain(&[Action::CommandPalette])
                            .find(|a| a.name().eq_ignore_ascii_case(name))
                        {
                            Some(&action) => {
                                win.run(&self.config, action);
                            }
                            None => tracing::warn!(name, "MAO_DEBUG_ACTIONS: unknown action"),
                        }
                    }
                }
                self.win = Some(win);
                // Draw the first frame right away: hidden windows may never
                // receive `RedrawRequested` on some platforms.
                self.redraw(event_loop);
            }
            Err(e) => self.fail(event_loop, e.context("failed to start")),
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        let Some(w) = self.win.as_mut() else {
            return;
        };
        match event {
            UserEvent::Terminal {
                pane,
                session,
                event,
            } => {
                w.on_terminal_event(pane, session, event);
                if let Some(path) = w.pending_open.take() {
                    w.open_document(&self.config, &path, false);
                }
            }
            UserEvent::Fs(event) => {
                w.sidebar.files.on_event(event);
                w.window.request_redraw();
            }
            UserEvent::Doc(mao_docs::DocEvent::Loaded(doc)) => w.on_document(doc),
            UserEvent::Doc(mao_docs::DocEvent::Saved {
                path,
                version,
                result,
            }) => {
                let mut close = Vec::new();
                for pane in w.ws.docs.values_mut() {
                    if pane.path == path {
                        pane.on_saved(version, result.clone());
                        if pane.close_when_saved && !pane.is_modified() {
                            close.push(pane.id);
                        }
                    }
                }
                for id in close {
                    if w.close_pane_now(&self.config, id) == Flow::Quit {
                        event_loop.exit();
                        return;
                    }
                }
                w.update_title();
                w.window.request_redraw();
            }
            UserEvent::Sys(snap) => w.on_sample(snap),
            UserEvent::Remote(host, event) => {
                if w.remotes.on_event(&host, event, Instant::now()) {
                    w.refresh_monitor();
                    w.refresh_agents();
                    w.feed_remote_tree();
                    w.open_remote_reads(&self.config, &host);
                    w.apply_remote_growth(&host);
                    w.apply_remote_saves(&host);
                    w.show_remote_notices(&host);
                    if w.sidebar.visible {
                        w.window.request_redraw();
                    }
                }
            }
            UserEvent::Ssh(hosts) => {
                tracing::debug!(count = hosts.len(), "SSH hosts loaded");
                w.engine.set_ssh_hosts(
                    hosts
                        .iter()
                        .map(|h| mao_complete::HostHint {
                            alias: h.alias.clone(),
                            detail: h.target(),
                        })
                        .collect(),
                );
                w.sidebar.ssh.set(hosts);
                w.window.request_redraw();
            }
            UserEvent::Executables(names) => {
                tracing::debug!(count = names.len(), "PATH executables scanned");
                w.engine.set_executables(names);
            }
            UserEvent::Config(loaded, read_at) => {
                self.on_config_reloaded(loaded.map(|c| *c), read_at);
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        // Render on demand: a timer only while Maō is out (docs/specs/mascot.md),
        // a queued line waits for its prompt to settle or a resize settles.
        let wake = self.win.as_mut().and_then(|w| {
            let mascot = w.mascot_tick();
            let pending = w.pending_tick();
            let docs = w.docs_tick();
            let remote = w.remote_tick();
            let resize = w.resize_tick();
            let tabs = w.tabs_tick();
            mascot
                .into_iter()
                .chain(tabs)
                .chain(pending)
                .chain(docs)
                .chain(remote)
                .chain(resize)
                .min()
        });
        event_loop.set_control_flow(wake.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        if let WindowEvent::RedrawRequested = event {
            self.redraw(event_loop);
            return;
        }
        let config = &self.config;
        let Some(w) = self.win.as_mut() else {
            return;
        };
        let flow = match event {
            WindowEvent::CloseRequested => w.request_quit(),
            WindowEvent::Resized(size) => {
                w.renderer.resize(size.width, size.height);
                w.relayout(config.terminal.padding);
                Flow::Continue
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                w.scale = scale_factor as f32;
                let size = w.renderer.font_size();
                w.set_font_size(config, size);
                Flow::Continue
            }
            WindowEvent::Focused(focused) => {
                w.focused = focused;
                if let Some(pane) = w.ws.focused_pane() {
                    pane.terminal.report_focus(focused);
                }
                w.window.request_redraw();
                Flow::Continue
            }
            WindowEvent::ModifiersChanged(mods) => {
                w.modifiers = mods.state();
                Flow::Continue
            }
            WindowEvent::KeyboardInput { event, .. } => w.on_key(config, &event),
            WindowEvent::MouseInput { state, button, .. } => {
                w.on_mouse_input(config, state, button)
            }
            WindowEvent::CursorMoved { position, .. } => {
                w.on_cursor_moved(config, position);
                Flow::Continue
            }
            WindowEvent::CursorLeft { .. } => {
                if w.hover != Hit::None {
                    w.hover = Hit::None;
                    w.window.request_redraw();
                }
                Flow::Continue
            }
            WindowEvent::MouseWheel { delta, .. } => {
                w.on_wheel(delta);
                Flow::Continue
            }
            _ => Flow::Continue,
        };
        if flow == Flow::Quit {
            event_loop.exit();
        }
        self.handle_theme_request();
        self.handle_new_theme();
        self.handle_settings_change();
    }
}

impl App {
    /// Applies a theme the window asked for (preview or keep).
    fn handle_theme_request(&mut self) {
        let Some(w) = self.win.as_mut() else {
            return;
        };
        let Some((name, keep)) = w.theme_request.take() else {
            return;
        };
        let Some(theme) = mao_config::themes::find(&name) else {
            tracing::warn!(name, "theme not found");
            return;
        };
        if self.config.palette != theme_with_overrides(&self.config, &theme) {
            self.config.set_theme(&theme);
            w.apply_theme(&self.config);
        } else {
            self.config.set_theme(&theme);
        }
        // The settings screen (if open) shows the theme's name.
        w.refresh_settings(&self.config);
        w.window.request_redraw();
        if keep {
            match mao_config::config_file_path() {
                Some(path) => match mao_config::themes::save_choice(&path, &theme.name) {
                    Ok(()) => {
                        self.config_saved_at = Some(Instant::now());
                        tracing::info!(theme = theme.name, "theme saved");
                    }
                    Err(e) => tracing::error!("cannot save the theme choice: {e}"),
                },
                None => tracing::warn!("no config directory; theme not saved"),
            }
        }
    }
}

impl App {
    /// Creates the theme the user named from the colors on screen, makes it
    /// the active one and opens its file for editing (saves apply live).
    fn handle_new_theme(&mut self) {
        let Some(w) = self.win.as_mut() else {
            return;
        };
        let Some(name) = w.new_theme_request.take() else {
            return;
        };
        let created = mao_config::themes::themes_dir()
            .ok_or_else(|| std::io::Error::other("no config directory on this system"))
            .and_then(|dir| mao_config::themes::create(&dir, &name, &self.config.palette));
        match created {
            Ok(path) => {
                tracing::info!(path = %path.display(), "theme created");
                w.theme_request = Some((name.trim().to_owned(), true));
                self.handle_theme_request();
                let Some(w) = self.win.as_mut() else {
                    return;
                };
                w.settings = None;
                w.open_document(&self.config, &path, true);
                w.window.request_redraw();
            }
            Err(e) => {
                tracing::warn!("cannot create the theme: {e}");
                if let Some(id) = w.ws.focused_id() {
                    w.mascot.show(
                        id,
                        mascot::Mood::Error,
                        vec![format!("Cannot create the theme: {e}")],
                        mascot::HOLD_SUMMON,
                        Instant::now(),
                    );
                }
                w.window.request_redraw();
            }
        }
    }

    /// Applies a change made on the settings screen and saves it.
    fn handle_settings_change(&mut self) {
        let Some(w) = self.win.as_mut() else {
            return;
        };
        let Some(change) = w.settings_change.take() else {
            return;
        };
        if let Some((section, key, v)) = apply_change(w, &mut self.config, &change)
            && let Some(path) = mao_config::config_file_path()
        {
            match mao_config::edit::set(&path, section, key, v) {
                Ok(()) => self.config_saved_at = Some(Instant::now()),
                Err(e) => tracing::error!("cannot save the setting {section}.{key}: {e}"),
            }
        }
        w.refresh_settings(&self.config);
        w.window.request_redraw();
    }

    /// Follows `config.toml` after it changed on disk (another window, an
    /// editor): applies what can change live, keeps the rest for new tabs and
    /// the next start. `read_at` is when the file was read: a read older than
    /// our own last save is stale (the save will trigger another reload).
    fn on_config_reloaded(&mut self, loaded: Result<Config, String>, read_at: Instant) {
        let mut new = match loaded {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!(
                    "config.toml changed but cannot be loaded, keeping the current one: {e}"
                );
                return;
            }
        };
        if self.config_saved_at.is_some_and(|saved| read_at < saved) {
            return;
        }
        keep_theme_preview(self.win.as_mut(), &self.config, &mut new);
        if new == self.config {
            return;
        }
        tracing::info!("config.toml changed, applying it");
        let Some(w) = self.win.as_mut() else {
            self.config = new;
            return;
        };
        for change in reload_changes(&self.config, &new) {
            apply_change(w, &mut self.config, &change);
        }
        let palette_changed = new.palette != self.config.palette;
        self.config = new;
        if palette_changed {
            w.apply_theme(&self.config);
        }
        w.refresh_settings(&self.config);
        w.window.request_redraw();
    }
}

/// Applies a settings change to the window and the config; returns what to
/// write to `config.toml` (`None` for actions that only open something).
fn apply_change(
    w: &mut Win,
    config: &mut Config,
    change: &crate::settings::Change,
) -> Option<(&'static str, &'static str, mao_config::edit::Value)> {
    use crate::settings::Change;
    use mao_config::edit::Value;
    match change.clone() {
        Change::PickTheme => {
            w.run(config, Action::SelectTheme);
            None
        }
        Change::PickFont => {
            let current = w.renderer.font_family().unwrap_or("").to_owned();
            w.palette = Some(Palette::fonts(w.renderer.monospace_families(), &current));
            None
        }
        Change::SetFont(family) => {
            w.renderer.set_font_family(&family);
            config.font.family = family.clone();
            w.relayout(config.terminal.padding);
            Some(("font", "family", Value::Str(family)))
        }
        Change::FontSize(v) => {
            config.font.size = v;
            w.set_font_size(config, v);
            Some(("font", "size", Value::Float(f64::from(v))))
        }
        Change::Opacity(v) => {
            config.window.opacity = v;
            w.renderer.set_opacity(v);
            Some(("window", "opacity", Value::Float(f64::from(v))))
        }
        Change::Tint(v) => {
            config.window.tint = v;
            w.renderer.set_tint(v);
            Some(("window", "tint", Value::Float(f64::from(v))))
        }
        Change::Backdrop(b) => {
            config.window.backdrop = b;
            crate::platform::set_backdrop(&w.window, b);
            let name = match b {
                mao_config::Backdrop::Acrylic => "acrylic",
                mao_config::Backdrop::Mica => "mica",
                mao_config::Backdrop::None => "none",
            };
            Some(("window", "backdrop", Value::Str(name.into())))
        }
        Change::TitleBar(d) => {
            config.window.decorations = d;
            w.custom_frame = d == mao_config::Decorations::Custom;
            w.window.set_decorations(!w.custom_frame);
            w.relayout(config.terminal.padding);
            let name = if w.custom_frame { "custom" } else { "system" };
            Some(("window", "decorations", Value::Str(name.into())))
        }
        Change::InputPosition(p) => {
            config.input.position = p;
            w.input_bottom = config.input.editor && p == mao_config::InputPosition::Bottom;
            w.relayout(config.terminal.padding);
            let name = if p == mao_config::InputPosition::Bottom {
                "bottom"
            } else {
                "inline"
            };
            Some(("input", "position", Value::Str(name.into())))
        }
        Change::SidebarPosition(p) => {
            config.sidebar.position = p;
            w.sidebar_right = p == mao_config::SidebarPosition::Right;
            w.relayout(config.terminal.padding);
            let name = if w.sidebar_right { "right" } else { "left" };
            Some(("sidebar", "position", Value::Str(name.into())))
        }
        Change::Editor(on) => {
            config.input.editor = on;
            w.editor_enabled = on;
            w.input_bottom = on && config.input.position == mao_config::InputPosition::Bottom;
            w.relayout(config.terminal.padding);
            Some(("input", "editor", Value::Bool(on)))
        }
        Change::Mascot(on) => {
            config.mascot.enabled = on;
            w.mascot_enabled = on;
            if !on {
                w.mascot.dismiss();
            }
            Some(("mascot", "enabled", Value::Bool(on)))
        }
        Change::Suggestions(on) => {
            config.input.suggestions = on;
            Some(("input", "suggestions", Value::Bool(on)))
        }
        Change::Padding(v) => {
            config.terminal.padding = v;
            w.relayout(v);
            Some(("terminal", "padding", Value::Float(f64::from(v))))
        }
        Change::OpenConfigFile => {
            w.run(config, Action::OpenSettingsFile);
            None
        }
        Change::OpenThemesFolder => {
            w.run(config, Action::OpenThemesFolder);
            None
        }
        Change::NewTheme => {
            w.run(config, Action::NewTheme);
            None
        }
    }
}

/// While the theme picker previews a theme, a reload keeps the preview on
/// screen: the file's theme becomes the one Esc goes back to instead.
fn keep_theme_preview(w: Option<&mut Win>, current: &Config, new: &mut Config) {
    let Some(palette) = w.and_then(|w| w.palette.as_mut()) else {
        return;
    };
    if palette.original_theme().is_none() {
        return;
    }
    if let Some(name) = new.theme_name() {
        palette.set_original_theme(name);
    }
    new.theme = current.theme.clone();
    new.palette = current.palette.clone();
}

/// The live-applicable differences between two configs, as settings changes.
fn reload_changes(old: &Config, new: &Config) -> Vec<crate::settings::Change> {
    use crate::settings::Change;
    let mut out = Vec::new();
    if new.font.family != old.font.family {
        out.push(Change::SetFont(new.font.family.clone()));
    }
    if new.font.size != old.font.size {
        out.push(Change::FontSize(new.font.size));
    }
    if new.window.opacity != old.window.opacity {
        out.push(Change::Opacity(new.window.opacity));
    }
    if new.window.tint != old.window.tint {
        out.push(Change::Tint(new.window.tint));
    }
    if new.window.backdrop != old.window.backdrop {
        out.push(Change::Backdrop(new.window.backdrop));
    }
    if new.window.decorations != old.window.decorations {
        out.push(Change::TitleBar(new.window.decorations));
    }
    if new.sidebar.position != old.sidebar.position {
        out.push(Change::SidebarPosition(new.sidebar.position));
    }
    // The editor before its position: the position's effect depends on it.
    if new.input.editor != old.input.editor {
        out.push(Change::Editor(new.input.editor));
    }
    if new.input.position != old.input.position {
        out.push(Change::InputPosition(new.input.position));
    }
    if new.input.suggestions != old.input.suggestions {
        out.push(Change::Suggestions(new.input.suggestions));
    }
    if new.mascot.enabled != old.mascot.enabled {
        out.push(Change::Mascot(new.mascot.enabled));
    }
    if new.terminal.padding != old.terminal.padding {
        out.push(Change::Padding(new.terminal.padding));
    }
    out
}

/// Watches the config folder, sending every reload to the UI thread.
fn start_config_watch(
    proxy: &EventLoopProxy<UserEvent>,
) -> Option<mao_config::watch::ConfigWatcher> {
    let dir = mao_config::config_dir()?;
    let proxy = proxy.clone();
    mao_config::watch::ConfigWatcher::start(dir, move |loaded| {
        let read_at = Instant::now();
        let loaded = loaded.map_err(|e| e.to_string()).map(Box::new);
        let _ = proxy.send_event(UserEvent::Config(loaded, read_at));
    })
    .map_err(|e| tracing::warn!("cannot watch the config folder: {e}"))
    .ok()
}

/// The colors `theme` would give with the config's overrides.
fn theme_with_overrides(
    config: &Config,
    theme: &mao_config::themes::Theme,
) -> mao_config::ThemeConfig {
    let mut colors = theme.colors.clone();
    config.colors.apply(&mut colors);
    colors
}

/// Spawns the configured shell, forwarding its events to the UI thread.
/// Server files bigger than this are shown cut (like local ones over the limit).
const REMOTE_FILE_LIMIT: u64 = 8 * 1024 * 1024;

/// `dir/name` with `/` (server paths are POSIX whatever runs here).
fn remote_join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

/// Where a server file read for the viewer is kept: the temp folder,
/// `mao-term-remote/<host>/<path>` (path made safe as one relative path).
fn remote_cache_path(host: &str, path: &str) -> PathBuf {
    let safe = |s: &str| -> String {
        s.chars()
            .map(|c| match c {
                '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
                c => c,
            })
            .collect()
    };
    let mut out = std::env::temp_dir()
        .join("mao-term-remote")
        .join(safe(host));
    for part in path.split('/').filter(|p| !p.is_empty() && *p != "..") {
        out.push(safe(part));
    }
    out
}

fn spawn_terminal(
    config: &Config,
    grid: GridSize,
    proxy: &EventLoopProxy<UserEvent>,
    pane: PaneId,
    session: u64,
    cwd: Option<PathBuf>,
) -> anyhow::Result<Terminal> {
    let palette = term_palette(config);
    let proxy = proxy.clone();
    let terminal = Terminal::spawn(
        SpawnOptions {
            program: config.shell.program.clone(),
            args: config.shell.args.clone(),
            working_directory: cwd.filter(|p| p.is_dir()).or_else(default_cwd),
            scrollback: config.terminal.scrollback,
            palette,
            integration_dir: config
                .shell
                .integration
                .then(|| mao_config::data_dir().map(|d| d.join("shell-integration")))
                .flatten(),
        },
        grid,
        move |event| {
            // Fails only if the event loop is gone (shutting down).
            let _ = proxy.send_event(UserEvent::Terminal {
                pane,
                session,
                event,
            });
        },
    )?;
    Ok(terminal)
}

/// The folder given with `--cwd` (set once at startup, before any shell).
static START_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Records the `--cwd` folder: shells with no pane folder start there.
pub fn set_start_dir(dir: PathBuf) {
    let _ = START_DIR.set(dir);
}

/// Where a shell starts when no pane gives a folder: the `--cwd` folder if
/// given; else the folder Mao-Term was started in, unless that is just where
/// the program lives (Start-menu and taskbar shortcuts start it in the install
/// folder) or a system folder (`C:\Windows\System32` from Run, `/` from some
/// launchers): then home.
fn default_cwd() -> Option<PathBuf> {
    if let Some(dir) = START_DIR.get().filter(|d| d.is_dir()) {
        return Some(dir.clone());
    }
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .filter(|h| h.is_dir());
    let Ok(cwd) = std::env::current_dir() else {
        return home;
    };
    let exe = std::env::current_exe().ok();
    let exe_dir = exe.as_deref().and_then(std::path::Path::parent);
    let windows_dir = std::env::var_os("SystemRoot").map(PathBuf::from);
    pick_start_dir(cwd, exe_dir, windows_dir.as_deref(), home)
}

/// [`default_cwd`]'s choice, without the environment (testable).
fn pick_start_dir(
    cwd: PathBuf,
    exe_dir: Option<&std::path::Path>,
    windows_dir: Option<&std::path::Path>,
    home: Option<PathBuf>,
) -> Option<PathBuf> {
    // Windows paths ignore case (`C:\WINDOWS` vs `C:\Windows\system32`).
    let key = |p: &std::path::Path| {
        let s = p.to_string_lossy().trim_end_matches(['\\', '/']).to_owned();
        if cfg!(windows) { s.to_lowercase() } else { s }
    };
    let here = key(&cwd);
    let sep = std::path::MAIN_SEPARATOR;
    let not_a_place = exe_dir.is_some_and(|d| key(d) == here)
        || windows_dir
            .map(key)
            .is_some_and(|w| here == w || here.starts_with(&format!("{w}{sep}")))
        || cwd.parent().is_none();
    if not_a_place {
        home.or(Some(cwd))
    } else {
        Some(cwd)
    }
}

#[cfg(test)]
mod start_dir_tests {
    use super::pick_start_dir;
    use std::path::{Path, PathBuf};

    #[cfg(windows)]
    #[test]
    fn shortcuts_and_run_start_at_home() {
        let home = Some(PathBuf::from(r"C:\Users\me"));
        let exe = Some(Path::new(r"C:\Users\me\AppData\Local\Mao-Term"));
        let win = Some(Path::new(r"C:\WINDOWS"));
        let pick = |cwd: &str| pick_start_dir(PathBuf::from(cwd), exe, win, home.clone());
        // Start menu / taskbar: the install folder (any case, trailing slash).
        assert_eq!(pick(r"C:\Users\me\AppData\Local\Mao-Term"), home);
        assert_eq!(pick(r"c:\users\me\appdata\local\mao-term\"), home);
        // Win+R: System32.
        assert_eq!(pick(r"C:\Windows\system32"), home);
        assert_eq!(pick(r"C:\"), home);
        // Started from a terminal in a project: stay there.
        assert_eq!(pick(r"D:\code\app"), Some(PathBuf::from(r"D:\code\app")));
        assert_eq!(pick(r"C:\Windowsy"), Some(PathBuf::from(r"C:\Windowsy")));
        assert_eq!(
            pick(r"C:\Users\me\AppData\Local\Mao-Term\sub"),
            Some(PathBuf::from(r"C:\Users\me\AppData\Local\Mao-Term\sub"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn launchers_start_at_home() {
        let home = Some(PathBuf::from("/home/me"));
        let pick = |cwd: &str| {
            pick_start_dir(
                PathBuf::from(cwd),
                Some(Path::new("/usr/bin")),
                None,
                home.clone(),
            )
        };
        assert_eq!(pick("/"), home);
        assert_eq!(pick("/usr/bin"), home);
        assert_eq!(pick("/home/me/code"), Some(PathBuf::from("/home/me/code")));
    }
}

/// A folder for display, with the home folder as `~`.
/// Rows of the viewport holding output, for aligning short output above the
/// input box. `cursor_row` is `None` when the cursor is below the viewport
/// (scrolled back into history): the screen is then full, nothing to align.
fn rows_in_use(cursor_row: Option<usize>, rows: usize) -> usize {
    cursor_row.map_or(rows, |r| (r + 1).min(rows))
}

fn short_path(p: &std::path::Path) -> String {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
    if let Some(home) = home
        && let Ok(rest) = p.strip_prefix(&home)
    {
        if rest.as_os_str().is_empty() {
            return "~".to_owned();
        }
        let sep = std::path::MAIN_SEPARATOR;
        return format!("~{sep}{}", rest.display());
    }
    p.display().to_string()
}

/// Built-in agent detectors plus the user's (same name = replaced).
fn detectors(config: &Config) -> Vec<mao_agents::Detector> {
    let mut list = mao_agents::default_detectors();
    for d in &config.agents.detectors {
        let detector = mao_agents::Detector {
            name: d.name.clone(),
            exe: d.exe.clone(),
            cmdline: d.cmdline.clone(),
            exclude: d.exclude.clone(),
            sessions_dir: d.sessions_dir.clone(),
        };
        match list
            .iter_mut()
            .find(|x| x.name.eq_ignore_ascii_case(&d.name))
        {
            Some(slot) => *slot = detector,
            None => list.push(detector),
        }
    }
    list
}

/// Terminal colors from the theme.
fn term_palette(config: &Config) -> TermPalette {
    let theme = &config.palette;
    TermPalette::new(
        theme.ansi.map(|c| c.to_array()),
        theme.foreground.to_array(),
        theme.background.to_array(),
        theme.cursor.to_array(),
        theme.selection.to_array(),
    )
}

/// Document colors from the terminal theme.
fn doc_theme(t: &mao_config::ThemeConfig) -> mao_docs::Theme {
    let (bg, fg) = (t.background.to_array(), t.foreground.to_array());
    let luma =
        |c: [u8; 3]| 0.299 * f32::from(c[0]) + 0.587 * f32::from(c[1]) + 0.114 * f32::from(c[2]);
    mao_docs::Theme {
        fg,
        bg,
        muted: chrome::mix(fg, bg, 0.5),
        accent: t.cursor.to_array(),
        heading: t.ansi[12].to_array(),
        link: t.ansi[14].to_array(),
        code_fg: t.ansi[11].to_array(),
        code_bg: chrome::mix(bg, fg, 0.07),
        dark: luma(bg) < 128.0,
    }
}

fn doc_colors(t: &mao_config::ThemeConfig) -> DocColors {
    let (bg, fg) = (t.background.to_array(), t.foreground.to_array());
    let yellow = t.ansi[3].to_array();
    DocColors {
        fg,
        bg,
        muted: chrome::mix(fg, bg, 0.55),
        selection: t.selection.to_array(),
        matched: chrome::mix(bg, yellow, 0.35),
        current: chrome::mix(bg, yellow, 0.7),
    }
}

fn to_grid_cell(c: &mao_terminal::CellView) -> mao_render::GridCell {
    mao_render::GridCell {
        ch: c.ch,
        fg: c.fg,
        bg: c.bg,
        style: mao_render::CellStyle {
            bold: c.style.bold,
            italic: c.style.italic,
            underline: c.style.underline,
            strikeout: c.style.strikeout,
            spacer: c.style.spacer,
        },
    }
}

fn to_cursor(c: mao_terminal::CursorView) -> mao_render::Cursor {
    mao_render::Cursor {
        row: c.row,
        col: c.col,
        shape: match c.shape {
            mao_terminal::CursorShape::Block => mao_render::CursorShape::Block,
            mao_terminal::CursorShape::HollowBlock => mao_render::CursorShape::HollowBlock,
            mao_terminal::CursorShape::Beam => mao_render::CursorShape::Beam,
            mao_terminal::CursorShape::Underline => mao_render::CursorShape::Underline,
        },
        color: c.color,
        wide: c.wide,
    }
}

#[cfg(test)]
mod tests {
    use super::{remote_cache_path, remote_join, rows_in_use};

    #[test]
    fn server_paths() {
        assert_eq!(remote_join("/home/me", "app"), "/home/me/app");
        assert_eq!(remote_join("/", "etc"), "/etc");
        let p = remote_cache_path("web1", "/etc/../nginx/a:b.conf");
        let base = std::env::temp_dir().join("mao-term-remote").join("web1");
        assert_eq!(p, base.join("etc").join("nginx").join("a_b.conf"));
    }

    #[test]
    fn output_rows_follow_the_cursor() {
        // Short output: only the rows down to the cursor.
        assert_eq!(rows_in_use(Some(4), 25), 5);
        assert_eq!(rows_in_use(Some(24), 25), 25);
        // Scrolled back: the cursor is below the viewport, the screen is full
        // (it used to count 0 rows and push the history off the screen).
        assert_eq!(rows_in_use(None, 25), 25);
    }
}

#[cfg(test)]
mod reload_tests {
    use super::reload_changes;
    use crate::settings::Change;
    use mao_config::Config;

    #[test]
    fn only_what_changed_editor_before_position() {
        let old = Config::default();
        assert!(reload_changes(&old, &old).is_empty());
        let mut new = old.clone();
        new.window.opacity = 0.42;
        new.input.position = mao_config::InputPosition::Inline;
        new.input.editor = !old.input.editor;
        assert_eq!(
            reload_changes(&old, &new),
            vec![
                Change::Opacity(0.42),
                Change::Editor(new.input.editor),
                Change::InputPosition(mao_config::InputPosition::Inline),
            ]
        );
    }
}
