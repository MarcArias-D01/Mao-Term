//! Window chrome: panel buttons, sidebar, tab bar, status bar, pane dividers,
//! context menu and the command palette.
//! Geometry (for hit-testing) and drawing (into a `UiFrame`).

use mao_config::ThemeConfig;
use mao_render::{Align, IconFont, Rgb8, UiFrame, UiText};
use mao_ui::{Divider, PaneId, Rect};

use crate::docpane::{ButtonKind, DocButton, DocPane};
use crate::editor::{MENU_ROWS, Menu};
use crate::palette::{MAX_VISIBLE, Palette};
use crate::panels::{self, PanelHits};
use crate::settings::{self, Control, Entry, SettingsView};
use crate::sidebar::{Panel, Sidebar, SortBy};
use crate::workspace::Workspace;

/// Pixel sizes derived from the display scale.
#[derive(Debug, Clone, Copy)]
pub struct Metrics {
    pub scale: f32,
    pub ui_text: f32,
    pub tab_bar: f32,
    pub status_bar: f32,
    /// Divider thickness between panes.
    pub gap: f32,
    /// Padding inside each pane around the grid.
    pub pad: f32,
    /// Side of the rounded panel buttons in the tab bar.
    pub activity_button: f32,
    /// Height of a sidebar tree row.
    pub row: f32,
    /// We draw the title bar: minimize/maximize/close live in the tab bar.
    pub window_buttons: bool,
    /// The sidebar opens on the right, under the tab bar (else full height on the left).
    pub sidebar_right: bool,
    /// Width of the invisible resize border (0 when maximized / system frame).
    pub resize_border: f32,
}

impl Metrics {
    pub fn new(scale: f32, padding: f32) -> Self {
        let px = |v: f32| (v * scale).round();
        Self {
            scale,
            ui_text: 13.0 * scale,
            tab_bar: px(36.0),
            status_bar: px(24.0),
            gap: px(1.0).max(1.0),
            pad: px(padding),
            activity_button: px(28.0),
            row: px(24.0),
            window_buttons: false,
            sidebar_right: false,
            resize_border: 0.0,
        }
    }

    pub fn px(&self, v: f32) -> f32 {
        (v * self.scale).round()
    }
}

/// Window buttons of the custom title bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowButton {
    Minimize,
    Maximize,
    Close,
}

/// Panel and settings buttons (rounded, in the tab bar).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activity {
    Panel(Panel),
    Settings,
}

/// Where things are in the window.
#[derive(Debug, Clone, Default)]
pub struct Layout {
    pub activity_buttons: Vec<(Activity, Rect)>,
    /// The sidebar, when open.
    pub sidebar: Option<Rect>,
    /// Part of the sidebar holding tree rows.
    pub sidebar_rows: Rect,
    pub tab_bar: Rect,
    pub content: Rect,
    pub status: Rect,
    pub tabs: Vec<Rect>,
    pub closes: Vec<Rect>,
    pub plus: Rect,
    /// Minimize/maximize/close (custom title bar).
    pub window_buttons: Vec<(WindowButton, Rect)>,
}

/// Height of the sidebar header: panel title (in the title-bar strip, level
/// with the tabs) + folder name.
fn sidebar_header(m: &Metrics) -> f32 {
    m.tab_bar + m.px(26.0)
}

impl Layout {
    /// `sidebar_width` in physical pixels, `None` when closed.
    pub fn new(
        window: (u32, u32),
        m: &Metrics,
        tab_count: usize,
        sidebar_width: Option<f32>,
    ) -> Self {
        let full = Rect::new(0.0, 0.0, window.0 as f32, window.1 as f32);
        let (body, status) = full.split_bottom(m.status_bar);

        // On the left, the sidebar runs the full height (top of the window to
        // the status bar) and the tab bar starts at its right edge. On the
        // right, it sits under a full-width tab bar. Either way the panel and
        // window buttons are right-aligned in the tab bar, so they stay put
        // when the sidebar opens or closes.
        let fit = |w: f32, room: f32| w.min((room - m.px(200.0)).max(0.0)).round();
        let (sidebar, tab_bar, content) = if m.sidebar_right {
            let (tab_bar, rest) = body.split_top(m.tab_bar);
            match sidebar_width.map(|w| fit(w, rest.w)) {
                Some(w) => {
                    let content = Rect::new(rest.x, rest.y, rest.w - w, rest.h);
                    let sidebar = Rect::new(content.right(), rest.y, w, rest.h);
                    (Some(sidebar), tab_bar, content)
                }
                None => (None, tab_bar, rest),
            }
        } else {
            let mut main = body;
            let sidebar = sidebar_width.map(|w| {
                let r = Rect::new(main.x, main.y, fit(w, main.w), main.h);
                main = Rect::new(r.right(), main.y, (main.w - r.w).max(0.0), main.h);
                r
            });
            let (tab_bar, content) = main.split_top(m.tab_bar);
            (sidebar, tab_bar, content)
        };
        let sidebar_rows = sidebar.map_or_else(Rect::default, |r| {
            let (_, rows) = r.split_top(sidebar_header(m));
            rows
        });

        let plus_w = m.tab_bar;
        let mut window_buttons = Vec::new();
        let mut right = tab_bar.right();
        if m.window_buttons {
            let w = m.px(46.0);
            for (i, b) in [
                WindowButton::Minimize,
                WindowButton::Maximize,
                WindowButton::Close,
            ]
            .into_iter()
            .enumerate()
            {
                let x = tab_bar.right() - (3 - i) as f32 * w;
                window_buttons.push((b, Rect::new(x, tab_bar.y, w, tab_bar.h)));
            }
            right -= 3.0 * w;
        }

        // Panel buttons + settings, right-aligned before the window buttons.
        let b = m.activity_button.min(tab_bar.h);
        let step = b + m.px(4.0);
        let by = tab_bar.y + ((tab_bar.h - b) / 2.0).round();
        let group = [
            Activity::Panel(Panel::Files),
            Activity::Panel(Panel::Agents),
            Activity::Panel(Panel::Monitor),
            Activity::Panel(Panel::Ssh),
            Activity::Settings,
        ];
        let group_x = right - m.px(10.0) - (group.len() as f32 * step - m.px(4.0));
        let activity_buttons: Vec<(Activity, Rect)> = group
            .into_iter()
            .enumerate()
            .map(|(i, a)| (a, Rect::new(group_x + i as f32 * step, by, b, b)))
            .collect();

        // Tabs fill the rest, leaving some empty bar to grab the window by.
        let tabs_x = tab_bar.x;
        let grab = if m.window_buttons { m.px(48.0) } else { 0.0 };
        let available = (group_x - tabs_x - plus_w - m.px(8.0) - grab).max(0.0);
        let tab_w = if tab_count == 0 {
            0.0
        } else {
            // Shrink as needed so tabs never overflow the bar.
            (available / tab_count as f32).min(m.px(220.0)).floor()
        };
        let close_w = m.px(28.0);
        let mut tabs = Vec::with_capacity(tab_count);
        let mut closes = Vec::with_capacity(tab_count);
        for i in 0..tab_count {
            let r = Rect::new(tabs_x + i as f32 * tab_w, tab_bar.y, tab_w, tab_bar.h);
            closes.push(Rect::new(r.right() - close_w, r.y, close_w, r.h));
            tabs.push(r);
        }
        let plus = Rect::new(
            tabs_x + tab_count as f32 * tab_w,
            tab_bar.y,
            plus_w,
            tab_bar.h,
        );
        Self {
            activity_buttons,
            sidebar,
            sidebar_rows,
            tab_bar,
            content,
            status,
            tabs,
            closes,
            plus,
            window_buttons,
        }
    }

    /// Tree rows that fit in the sidebar.
    pub fn visible_rows(&self, m: &Metrics) -> usize {
        (self.sidebar_rows.h / m.row).floor().max(0.0) as usize
    }
}

/// Something to do with a file or folder from the context menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileAction {
    /// In the document viewer.
    Open,
    OpenExternally,
    Cd,
    OpenInNewTab,
    InsertPath,
    CopyPath,
    CopyRelativePath,
    Reveal,
    /// Agents and processes.
    GoToPane,
    OpenSessions,
    CopyPid,
    KillProcess,
    ConfirmKill,
    Cancel,
    /// SSH hosts (`ContextMenu::ssh`).
    Connect,
    ConnectSplit,
    CopySshCommand,
    EditSshConfig,
    /// A document with unsaved edits (`ContextMenu::unsaved`).
    SaveAndClose,
    CloseWithoutSaving,
    QuitWithoutSaving,
    /// Server integration (`ContextMenu::install`).
    InstallIntegration,
    UninstallIntegration,
}

impl FileAction {
    fn label(self) -> &'static str {
        match self {
            Self::GoToPane => "Go to Pane",
            Self::OpenSessions => "Open Sessions Folder",
            Self::CopyPid => "Copy PID",
            Self::KillProcess => "Kill Process…",
            Self::ConfirmKill => "Kill",
            Self::Cancel => "Cancel",
            Self::Connect => "Connect",
            Self::ConnectSplit => "Connect in Split Right",
            Self::CopySshCommand => "Copy ssh Command",
            Self::EditSshConfig => "Edit in SSH Config",
            Self::SaveAndClose => "Save and Close",
            Self::CloseWithoutSaving => "Close Without Saving",
            Self::QuitWithoutSaving => "Quit Without Saving",
            Self::InstallIntegration => "Install",
            Self::UninstallIntegration => "Uninstall",
            Self::Open => "Open",
            Self::OpenExternally => "Open with Default App",
            Self::Cd => "cd Here",
            Self::OpenInNewTab => "Open in New Tab",
            Self::InsertPath => "Insert Path in Terminal",
            Self::CopyPath => "Copy Path",
            Self::CopyRelativePath => "Copy Relative Path",
            Self::Reveal => {
                if cfg!(windows) {
                    "Reveal in File Explorer"
                } else {
                    "Open Containing Folder"
                }
            }
        }
    }
}

/// Right-click menu on a tree entry.
#[derive(Debug, Clone, PartialEq)]
pub struct ContextMenu {
    pub x: f32,
    pub y: f32,
    pub target: std::path::PathBuf,
    pub items: Vec<FileAction>,
    /// Process the menu is about (agents and monitor), with its name.
    pub process: Option<(u32, String)>,
    pub sessions: Option<std::path::PathBuf>,
    pub pane: Option<PaneId>,
    /// SSH host alias the menu is about.
    pub ssh: Option<String>,
    /// What a confirmation item does, in words (install on a server).
    pub note: Option<String>,
}

impl ContextMenu {
    /// Menu of an agent session.
    pub fn agent(x: f32, y: f32, e: &crate::sidebar::AgentEntry) -> Self {
        use FileAction::*;
        let a = &e.agent;
        let mut items = Vec::new();
        if e.pane.is_some() {
            items.push(GoToPane);
        }
        if e.machine.is_some() {
            // On a server: nothing here can open its folder or signal its pid.
            if a.cwd.is_some() {
                items.push(CopyPath);
            }
            items.push(CopyPid);
        } else {
            if a.cwd.is_some() {
                items.extend([OpenInNewTab, Reveal, CopyPath]);
            }
            if a.sessions_dir.is_some() {
                items.push(OpenSessions);
            }
            items.extend([CopyPid, KillProcess]);
        }
        Self {
            x,
            y,
            target: a.cwd.clone().unwrap_or_default(),
            items,
            process: Some((a.pid, a.name.clone())),
            sessions: a.sessions_dir.clone(),
            pane: e.pane.map(|(p, _)| p),
            ssh: None,
            note: None,
        }
    }

    /// Menu of a process in the monitor.
    pub fn process(x: f32, y: f32, pid: u32, name: String) -> Self {
        Self {
            x,
            y,
            target: std::path::PathBuf::new(),
            items: vec![FileAction::CopyPid, FileAction::KillProcess],
            process: Some((pid, name)),
            sessions: None,
            pane: None,
            ssh: None,
            note: None,
        }
    }

    /// The same menu turned into a kill confirmation.
    pub fn confirm_kill(&self) -> Self {
        Self {
            items: vec![FileAction::ConfirmKill, FileAction::Cancel],
            ..self.clone()
        }
    }

    /// Label of an item (some depend on the target).
    pub fn label(&self, action: FileAction) -> String {
        match (action, &self.process) {
            (FileAction::ConfirmKill, Some((pid, name))) => format!("Kill {name} (pid {pid})"),
            (FileAction::InstallIntegration | FileAction::UninstallIntegration, _)
                if self.note.is_some() =>
            {
                self.note.clone().unwrap_or_default()
            }
            (FileAction::QuitWithoutSaving, Some((n, _))) => match n {
                1 => "Quit Without Saving 1 File".to_owned(),
                n => format!("Quit Without Saving {n} Files"),
            },
            _ => action.label().to_owned(),
        }
    }

    pub fn new(x: f32, y: f32, target: std::path::PathBuf, is_dir: bool) -> Self {
        use FileAction::*;
        let items = if is_dir {
            vec![
                Cd,
                OpenInNewTab,
                InsertPath,
                CopyPath,
                CopyRelativePath,
                Reveal,
            ]
        } else {
            vec![
                Open,
                OpenExternally,
                InsertPath,
                CopyPath,
                CopyRelativePath,
                Reveal,
            ]
        };
        Self {
            x,
            y,
            target,
            items,
            process: None,
            sessions: None,
            pane: None,
            ssh: None,
            note: None,
        }
    }

    /// Confirms installing (or removing) the integration on `host`, saying
    /// exactly which file changes.
    pub fn install(x: f32, y: f32, host: &str, rc: &str, install: bool) -> Self {
        let (action, note) = if install {
            (
                FileAction::InstallIntegration,
                format!("Install on {host}: add 3 lines to ~/{rc}"),
            )
        } else {
            (
                FileAction::UninstallIntegration,
                format!("Uninstall from {host}: restore ~/{rc}"),
            )
        };
        Self {
            items: vec![action, FileAction::Cancel],
            ssh: Some(host.to_owned()),
            note: Some(note),
            target: std::path::PathBuf::from(rc),
            ..Self::process(x, y, 0, String::new())
        }
    }

    /// Closing document pane `pane` with unsaved edits.
    pub fn unsaved(x: f32, y: f32, pane: PaneId) -> Self {
        use FileAction::*;
        Self {
            x,
            y,
            target: std::path::PathBuf::new(),
            items: vec![SaveAndClose, CloseWithoutSaving, Cancel],
            process: None,
            sessions: None,
            pane: Some(pane),
            ssh: None,
            note: None,
        }
    }

    /// Quitting with `count` documents not saved.
    pub fn quit_unsaved(x: f32, y: f32, count: usize) -> Self {
        Self {
            x,
            y,
            target: std::path::PathBuf::new(),
            items: vec![FileAction::QuitWithoutSaving, FileAction::Cancel],
            process: Some((count as u32, String::new())),
            sessions: None,
            pane: None,
            ssh: None,
            note: None,
        }
    }

    /// Menu of a file or folder on a server (only what works there).
    pub fn remote_entry(x: f32, y: f32, target: std::path::PathBuf, is_dir: bool) -> Self {
        use FileAction::*;
        let first = if is_dir { Cd } else { Open };
        Self {
            items: vec![first, InsertPath, CopyPath],
            ..Self::new(x, y, target, is_dir)
        }
    }

    /// Menu of an SSH host (`target` = the config file, for config hosts).
    pub fn ssh(x: f32, y: f32, host: &mao_ssh::Host) -> Self {
        use FileAction::*;
        let mut items = vec![Connect, ConnectSplit, CopySshCommand];
        let target = match &host.origin {
            mao_ssh::Origin::Config { file, .. } => {
                items.push(EditSshConfig);
                file.clone()
            }
            mao_ssh::Origin::KnownHost => std::path::PathBuf::new(),
        };
        Self {
            x,
            y,
            target,
            items,
            process: None,
            sessions: None,
            pane: None,
            ssh: Some(host.alias.clone()),
            note: None,
        }
    }

    fn geometry(&self, l: &Layout, m: &Metrics) -> (Rect, Vec<Rect>) {
        let row_h = m.px(28.0);
        let pad = m.px(4.0);
        // Wide enough for the longest label (confirmations say a lot).
        let longest = self
            .items
            .iter()
            .map(|a| self.label(*a).chars().count())
            .max()
            .unwrap_or(0);
        let w = m
            .px(230.0)
            .max((longest as f32 * m.ui_text * 0.56 + m.px(32.0)).round());
        let h = self.items.len() as f32 * row_h + 2.0 * pad;
        let win_w = l.status.right();
        let win_h = l.status.y;
        let x = self.x.min(win_w - w - m.px(4.0)).max(0.0);
        let y = if self.y + h > win_h {
            (self.y - h).max(0.0)
        } else {
            self.y
        };
        let rows = (0..self.items.len())
            .map(|i| Rect::new(x + pad, y + pad + i as f32 * row_h, w - 2.0 * pad, row_h))
            .collect();
        (Rect::new(x, y, w, h), rows)
    }
}

/// What is under the pointer.
#[derive(Debug, Clone, PartialEq)]
pub enum Hit {
    None,
    Tab(usize),
    CloseTab(usize),
    NewTab,
    Divider(Divider),
    Pane(PaneId),
    PaletteRow(usize),
    /// Inside the palette box but not on a row.
    Palette,
    Activity(Activity),
    /// Tree row, as an index into the visible rows (scroll applied).
    SidebarRow(usize),
    /// Elsewhere in the sidebar.
    Sidebar,
    /// The sidebar's right edge (drag to resize).
    SidebarEdge,
    ContextItem(usize),
    /// Inside the context menu but not on an item.
    Context,
    /// A button in a document pane's header.
    DocButton(PaneId, DocButton),
    /// Settings screen: close button, a row, a choice segment, a control, the card.
    SettingsClose,
    SettingsRow(usize),
    SettingsSegment(usize, usize),
    SettingsControl(usize),
    Settings,
    /// Custom title bar: a window button, the empty bar (drag), a resize edge.
    WindowButton(WindowButton),
    TitleBar,
    Resize(winit::window::ResizeDirection),
    /// A column header of the monitor's process list.
    MonitorSort(SortBy),
    /// A process row in the monitor.
    Process(u32),
    /// Maō or his speech bubble.
    Mascot,
    /// The SSH panel's *Edit SSH config* button.
    SshEditConfig,
    /// A machine chip in the monitor (0 = this PC, then the servers).
    MonitorMachine(usize),
    /// The file tree's *Follow folders* button (install the integration).
    RemoteInstall,
}

/// What hit-testing needs to know about the window.
pub struct Scene<'a> {
    pub layout: &'a Layout,
    pub metrics: &'a Metrics,
    pub workspace: &'a Workspace,
    pub palette: Option<&'a Palette>,
    pub context: Option<&'a ContextMenu>,
    pub sidebar: &'a Sidebar,
    /// Panel geometry from the last frame.
    pub panel_hits: &'a PanelHits,
    pub settings: Option<(&'a SettingsView, &'a [Entry])>,
    /// Where Maō is (last frame).
    pub mascot: Option<&'a crate::mascot::Placement>,
}

pub fn hit_test(x: f32, y: f32, scene: &Scene<'_>) -> Hit {
    let Scene {
        layout,
        metrics: m,
        workspace: ws,
        palette,
        context,
        sidebar,
        panel_hits,
        settings: settings_view,
        mascot,
    } = *scene;
    // Invisible resize border around an undecorated window.
    let b = m.resize_border;
    if b > 0.0 {
        use winit::window::ResizeDirection as D;
        let (w, h) = (layout.status.right(), layout.status.bottom());
        let (left, right, top, bottom) = (x < b, x >= w - b, y < b, y >= h - b);
        let corner = 2.0 * b;
        let dir = match (
            left || x < corner && (top || bottom),
            right || x >= w - corner && (top || bottom),
            top || y < corner && (left || right),
            bottom || y >= h - corner && (left || right),
        ) {
            (true, _, true, _) => Some(D::NorthWest),
            (_, true, true, _) => Some(D::NorthEast),
            (true, _, _, true) => Some(D::SouthWest),
            (_, true, _, true) => Some(D::SouthEast),
            (true, ..) => Some(D::West),
            (_, true, ..) => Some(D::East),
            (_, _, true, _) => Some(D::North),
            (.., true) => Some(D::South),
            _ => None,
        };
        if let Some(d) = dir {
            return Hit::Resize(d);
        }
    }
    if let Some(menu) = context {
        let (frame, rows) = menu.geometry(layout, m);
        if frame.contains(x, y) {
            return rows
                .iter()
                .position(|r| r.contains(x, y))
                .map_or(Hit::Context, Hit::ContextItem);
        }
    }
    if mascot.is_some_and(|p| p.contains(x, y)) {
        return Hit::Mascot;
    }
    // The palette (font/theme pickers) sits above the settings card.
    let palette_hit =
        palette.is_some_and(|p| PaletteGeometry::new(layout, m, p).frame.contains(x, y));
    if !palette_hit && let Some((view, entries)) = settings_view {
        let g = settings::geometry(layout.content, m, entries, view);
        if g.card.contains(x, y) {
            if g.close.contains(x, y) {
                return Hit::SettingsClose;
            }
            for (i, row, control, segments) in &g.rows {
                if let Some(k) = segments.iter().position(|s| s.contains(x, y)) {
                    return Hit::SettingsSegment(*i, k);
                }
                if control.inset(-m.px(4.0)).contains(x, y) {
                    return Hit::SettingsControl(*i);
                }
                if row.contains(x, y) {
                    return Hit::SettingsRow(*i);
                }
            }
            return Hit::Settings;
        }
    }
    if let Some(p) = palette {
        let geo = PaletteGeometry::new(layout, m, p);
        if geo.frame.contains(x, y) {
            return geo
                .rows
                .iter()
                .position(|r| r.contains(x, y))
                .map_or(Hit::Palette, |r| Hit::PaletteRow(p.scroll + r));
        }
    }
    if let Some((a, _)) = layout
        .activity_buttons
        .iter()
        .find(|(_, r)| r.contains(x, y))
    {
        return Hit::Activity(*a);
    }
    if let Some(sb) = layout.sidebar {
        let grab = m.px(4.0);
        let edge = if m.sidebar_right { sb.x } else { sb.right() };
        if (x - edge).abs() <= grab && y >= sb.y && y < sb.bottom() {
            return Hit::SidebarEdge;
        }
        if sb.contains(x, y) {
            // On the left, its top strip is part of the custom title bar: drag
            // the window.
            if m.window_buttons && !m.sidebar_right && y < sb.y + m.tab_bar {
                return Hit::TitleBar;
            }
            if sidebar.panel == Panel::Ssh && panel_hits.ssh_edit.contains(x, y) {
                return Hit::SshEditConfig;
            }
            if sidebar.panel == Panel::Files
                && sidebar.files.machine.is_some()
                && sidebar.files.install_offer
                && follow_button(sb, m).contains(x, y)
            {
                return Hit::RemoteInstall;
            }
            if sidebar.panel == Panel::Monitor
                && let Some(i) = panel_hits.machines.iter().position(|r| r.contains(x, y))
            {
                return Hit::MonitorMachine(i);
            }
            if layout.sidebar_rows.contains(x, y) {
                let row = ((y - layout.sidebar_rows.y) / m.row) as usize;
                match sidebar.panel {
                    Panel::Files => {
                        let i = row + sidebar.files.scroll;
                        if i < sidebar.files.tree.rows().len() {
                            return Hit::SidebarRow(i);
                        }
                    }
                    Panel::Agents => {
                        let i = row + sidebar.agents.scroll;
                        if sidebar.agents.entry_at_row(i).is_some() {
                            return Hit::SidebarRow(i);
                        }
                    }
                    Panel::Monitor => {
                        if let Some(hit) = panel_hits.hit(x, y) {
                            return hit;
                        }
                    }
                    Panel::Ssh => {
                        let i = row + sidebar.ssh.scroll;
                        if sidebar.ssh.host_at_row(i).is_some() {
                            return Hit::SidebarRow(i);
                        }
                    }
                }
            }
            return Hit::Sidebar;
        }
    }
    if layout.tab_bar.contains(x, y) {
        for (i, tab) in layout.tabs.iter().enumerate() {
            if tab.contains(x, y) {
                return if layout.closes[i].contains(x, y) {
                    Hit::CloseTab(i)
                } else {
                    Hit::Tab(i)
                };
            }
        }
        if let Some((b, _)) = layout.window_buttons.iter().find(|(_, r)| r.contains(x, y)) {
            return Hit::WindowButton(*b);
        }
        return if layout.plus.contains(x, y) {
            Hit::NewTab
        } else if m.window_buttons {
            Hit::TitleBar
        } else {
            Hit::None
        };
    }
    let Some(tab) = ws.active_tab() else {
        return Hit::None;
    };
    if tab.zoomed.is_none() {
        // Dividers are 1px; give them a comfortable grab zone.
        let grab = m.px(4.0);
        for d in tab.tree.dividers(layout.content, m.gap) {
            if d.rect.inset(-grab).contains(x, y) {
                return Hit::Divider(d);
            }
        }
    }
    let Some(id) = tab
        .layout(layout.content, m.gap)
        .into_iter()
        .find(|(_, r)| r.contains(x, y))
        .map(|(id, _)| id)
    else {
        return Hit::None;
    };
    if let Some(doc) = ws.docs.get(&id)
        && doc.header.contains(x, y)
    {
        return doc_buttons(doc, m)
            .into_iter()
            .find(|(_, r, ..)| r.contains(x, y))
            .map_or(Hit::Pane(id), |(b, ..)| Hit::DocButton(id, b));
    }
    Hit::Pane(id)
}

/// Height of a document pane's header bar.
pub fn doc_header(m: &Metrics) -> f32 {
    m.px(30.0)
}

fn doc_buttons(
    doc: &DocPane,
    m: &Metrics,
) -> Vec<(DocButton, Rect, &'static str, bool, ButtonKind)> {
    doc.buttons(|v| m.px(v), m.ui_text * 0.92)
}

/// Colors derived from the terminal theme.
pub struct Colors {
    pub(crate) bg: Rgb8,
    pub(crate) fg: Rgb8,
    pub(crate) dim: Rgb8,
    pub(crate) accent: Rgb8,
    pub(crate) selection: Rgb8,
    pub(crate) chrome: Rgb8,
    pub(crate) hover: Rgb8,
    pub(crate) divider: Rgb8,
    pub(crate) raised: Rgb8,
    pub(crate) branch: Rgb8,
    pub(crate) option: Rgb8,
    pub(crate) warn: Rgb8,
    pub(crate) error: Rgb8,
}

impl Colors {
    pub fn new(theme: &ThemeConfig) -> Self {
        let bg = theme.background.to_array();
        let fg = theme.foreground.to_array();
        let chrome = mix(bg, [0, 0, 0], 0.28);
        Self {
            bg,
            fg,
            dim: mix(fg, bg, 0.45),
            accent: theme.cursor.to_array(),
            selection: theme.selection.to_array(),
            chrome,
            hover: mix(chrome, fg, 0.07),
            divider: mix(bg, fg, 0.16),
            raised: mix(bg, fg, 0.06),
            branch: theme.ansi[10].to_array(),
            option: theme.ansi[14].to_array(),
            warn: theme.ansi[11].to_array(),
            error: theme.ansi[9].to_array(),
        }
    }
}

pub fn mix(a: Rgb8, b: Rgb8, t: f32) -> Rgb8 {
    let m = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
    [m(a[0], b[0]), m(a[1], b[1]), m(a[2], b[2])]
}

// Text cache keys (stable across frames).
const KEY_TAB_TITLE: u64 = 1 << 48;
const KEY_TAB_CLOSE: u64 = 2 << 48;
const KEY_PLUS: u64 = 3 << 48;
const KEY_STATUS: u64 = 4 << 48;
const KEY_PALETTE: u64 = 5 << 48;
const KEY_PALETTE_ROW: u64 = 6 << 48;
const KEY_PALETTE_SHORTCUT: u64 = 7 << 48;
const KEY_MENU_LABEL: u64 = 8 << 48;
const KEY_MENU_DETAIL: u64 = 9 << 48;
const KEY_MENU_COUNT: u64 = 10 << 48;
const KEY_ACTIVITY: u64 = 11 << 48;
const KEY_SIDEBAR: u64 = 12 << 48;
const KEY_TREE_NAME: u64 = 13 << 48;
const KEY_TREE_CHEVRON: u64 = 14 << 48;
const KEY_TREE_ICON: u64 = 15 << 48;
const KEY_CONTEXT: u64 = 16 << 48;
const KEY_DRAG: u64 = 17 << 48;
const KEY_DOC: u64 = 18 << 48;
const KEY_WINDOW_BUTTON: u64 = 23 << 48;
pub(crate) const KEY_AGENTS: u64 = 19 << 48;
pub(crate) const KEY_MONITOR: u64 = 20 << 48;
pub(crate) const KEY_SSH: u64 = 26 << 48;
const KEY_BADGE: u64 = 21 << 48;

/// Icon glyphs for one icon font (code points differ per font).
struct Icons {
    files: &'static str,
    agents: &'static str,
    monitor: &'static str,
    ssh: &'static str,
    settings: &'static str,
    chevron_right: &'static str,
    chevron_down: &'static str,
    folder: &'static str,
    file: &'static str,
    minimize: &'static str,
    maximize: &'static str,
    restore: &'static str,
    close: &'static str,
}

fn icon_set(font: IconFont) -> &'static Icons {
    match font {
        IconFont::Segoe => &SEGOE_ICONS,
        IconFont::Nerd => &NERD_ICONS,
        IconFont::None => &TEXT_ICONS,
    }
}

/// Segoe Fluent Icons / MDL2 Assets.
const SEGOE_ICONS: Icons = Icons {
    files: "\u{EC50}",
    agents: "\u{E99A}",
    monitor: "\u{E9D9}",
    // Globe.
    ssh: "\u{E774}",
    settings: "\u{E713}",
    chevron_right: "\u{E76C}",
    chevron_down: "\u{E70D}",
    folder: "\u{E8B7}",
    file: "\u{E8A5}",
    minimize: "\u{E921}",
    maximize: "\u{E922}",
    restore: "\u{E923}",
    close: "\u{E8BB}",
};

/// Nerd Fonts Codicons (`cod-files`, `cod-hubot`, `cod-pulse`, …).
const NERD_ICONS: Icons = Icons {
    files: "\u{EAF0}",
    agents: "\u{EB08}",
    monitor: "\u{EB31}",
    // `cod-remote`.
    ssh: "\u{EB3A}",
    settings: "\u{EB51}",
    chevron_right: "\u{EAB6}",
    chevron_down: "\u{EAB4}",
    folder: "\u{EA83}",
    file: "\u{EA7B}",
    minimize: "\u{EABA}",
    maximize: "\u{EAB9}",
    restore: "\u{EABB}",
    close: "\u{EAB8}",
};

const TEXT_ICONS: Icons = Icons {
    files: "≡",
    agents: "◎",
    monitor: "◔",
    ssh: "⇄",
    settings: "⚙",
    chevron_right: "▸",
    chevron_down: "▾",
    folder: "",
    file: "",
    minimize: "–",
    maximize: "□",
    restore: "□",
    close: "×",
};

/// The completion menu of the focused pane and where to put it.
pub struct MenuView<'a> {
    pub menu: &'a Menu,
    /// Left edge (the completed token's first cell).
    pub x: f32,
    /// Top of the row below the caret.
    pub below: f32,
    /// Top of the caret row (the menu goes above it if there's no room below).
    pub above: f32,
}

/// The bottom input box of a terminal pane.
pub struct InputView {
    /// The whole box (grown upward for long lines).
    pub rect: Rect,
    /// Where the editor grid is drawn (`None` while a command runs).
    pub grid: Option<Rect>,
    pub cwd: String,
    pub branch: Option<String>,
    pub exit: Option<i32>,
    pub running: Option<String>,
    pub focused: bool,
}

pub struct DrawState<'a> {
    /// Maō, when out, where, and the time to animate him at.
    pub mascot: Option<(
        &'a crate::mascot::Appearance,
        &'a crate::mascot::Placement,
        std::time::Instant,
    )>,
    pub inputs: &'a [InputView],
    pub settings: Option<(&'a SettingsView, &'a [Entry])>,
    /// The window is maximized (custom title bar shows "restore").
    pub maximized: bool,
    pub sidebar: &'a Sidebar,
    /// Icon font in use (picks the icon code points).
    pub icons: IconFont,
    pub context: Option<&'a ContextMenu>,
    /// Entry being dragged from the tree, and the pointer position.
    pub drag: Option<(&'a str, f32, f32)>,
    /// Per-slot horizontal offset of sliding tabs (empty: none slides).
    pub tab_dx: &'a [f32],
    /// The tab being dragged (its slot) and the left edge it is drawn at.
    pub lifted_tab: Option<(usize, f32)>,
    pub layout: &'a Layout,
    pub metrics: &'a Metrics,
    pub colors: &'a Colors,
    pub workspace: &'a Workspace,
    pub palette: Option<&'a Palette>,
    pub hover: &'a Hit,
    pub window_focused: bool,
    pub menu: Option<MenuView<'a>>,
}

/// Draws the chrome; returns the panels' clickable geometry.
pub fn draw(ui: &mut UiFrame, s: &DrawState<'_>) -> PanelHits {
    ui.clear();
    let mut hits = PanelHits::default();
    if let Some(r) = s.layout.sidebar {
        hits = draw_sidebar(ui, s, r);
    }
    draw_tab_bar(ui, s);
    draw_activity_buttons(ui, s);
    draw_docs(ui, s);
    draw_inputs(ui, s);
    draw_panes_decor(ui, s);
    draw_status(ui, s);
    // Floating things go on the top layer so they cover the text below them.
    let top = ui.top();
    // Hidden by the app while a menu or popup shares this layer.
    if let Some((a, p, now)) = s.mascot {
        crate::mascot::draw(top, a, p, s.metrics, s.colors, now);
    }
    if let Some(menu) = &s.menu {
        draw_menu(top, s, menu);
    }
    if let Some(menu) = s.context {
        draw_context(top, s, menu);
    }
    if let Some((label, x, y)) = s.drag {
        draw_drag(top, s, label, x, y);
    }
    if let Some((view, entries)) = s.settings {
        draw_settings(top, s, view, entries);
    }
    if let Some(p) = s.palette {
        // Above the settings card (its pickers open from there).
        let layer = if s.settings.is_some() { top.top() } else { top };
        draw_palette(layer, s, p);
    }
    hits
}

pub(crate) fn icon(key: u64, glyph: &str, r: Rect, size: f32, color: Rgb8) -> UiText {
    let mut t = text(key, glyph, r, size, color, Align::Center);
    t.icon = true;
    t
}

/// The rounded panel buttons (and settings) in the tab bar.
fn draw_activity_buttons(ui: &mut UiFrame, s: &DrawState<'_>) {
    let (l, m, c) = (s.layout, s.metrics, s.colors);
    let icons = icon_set(s.icons);
    let radius = m.px(7.0);
    for (i, (act, r)) in l.activity_buttons.iter().enumerate() {
        let active =
            matches!(act, Activity::Panel(p) if s.sidebar.visible && s.sidebar.panel == *p);
        let hovered = *s.hover == Hit::Activity(*act);
        let fill = if active {
            mix(c.chrome, c.accent, 0.28)
        } else if hovered {
            mix(c.chrome, c.fg, 0.14)
        } else {
            mix(c.chrome, c.fg, 0.06)
        };
        ui.rounded_rect(r.x, r.y, r.w, r.h, fill, radius);
        let glyph = match act {
            Activity::Panel(Panel::Files) => icons.files,
            Activity::Panel(Panel::Agents) => icons.agents,
            Activity::Panel(Panel::Monitor) => icons.monitor,
            Activity::Panel(Panel::Ssh) => icons.ssh,
            Activity::Settings => icons.settings,
        };
        let color = if active || hovered { c.fg } else { c.dim };
        ui.texts
            .push(icon(KEY_ACTIVITY | i as u64, glyph, *r, m.px(15.0), color));
        // Number of agents running (known while the agents/monitor panel samples).
        let agents = s.sidebar.agents.entries.len();
        if *act == Activity::Panel(Panel::Agents) && agents > 0 && s.sidebar.interest().processes {
            let d = m.px(13.0);
            let b = Rect::new(r.right() - d + m.px(3.0), r.y - m.px(3.0), d, d);
            // Top layer: the badge overhangs the button and must cover the icon.
            let top = ui.top();
            top.rounded_rect(b.x, b.y, b.w, b.h, c.accent, d / 2.0);
            top.texts.push(text(
                KEY_BADGE,
                agents.min(99).to_string(),
                b,
                m.ui_text * 0.68,
                c.bg,
                Align::Center,
            ));
        }
    }
    // Separator between the buttons and the window buttons.
    if let (Some((_, last)), Some((_, min))) = (l.activity_buttons.last(), l.window_buttons.first())
    {
        let x = ((last.right() + min.x) / 2.0).round();
        let h = (l.tab_bar.h * 0.45).round();
        ui.rect(
            x,
            l.tab_bar.y + (l.tab_bar.h - h) / 2.0,
            m.gap,
            h,
            c.divider,
        );
    }
}

fn draw_sidebar(ui: &mut UiFrame, s: &DrawState<'_>, r: Rect) -> PanelHits {
    let (l, m, c) = (s.layout, s.metrics, s.colors);
    ui.rect(r.x, r.y, r.w, r.h, c.chrome);
    let edge = if *s.hover == Hit::SidebarEdge {
        c.accent
    } else {
        c.divider
    };
    let edge_x = if m.sidebar_right {
        r.x
    } else {
        r.right() - m.gap
    };
    ui.rect(edge_x, r.y, m.gap, r.h, edge);

    let pad = m.px(14.0);
    let title = match s.sidebar.panel {
        Panel::Files => "EXPLORER",
        Panel::Agents => "AGENTS",
        Panel::Monitor => "SYSTEM MONITOR",
        Panel::Ssh => "SSH",
    };
    let mut t = text(
        KEY_SIDEBAR,
        title,
        // Centered in the title-bar strip, level with the tabs.
        Rect::new(
            r.x + pad,
            r.y + ((m.tab_bar - m.px(28.0)) / 2.0).round(),
            r.w - 2.0 * pad,
            m.px(28.0),
        ),
        m.ui_text * 0.85,
        c.dim,
        Align::Left,
    );
    t.bold = true;
    ui.texts.push(t);

    let subtitle = |ui: &mut UiFrame, label: String| {
        let mut t = text(
            KEY_SIDEBAR | 2,
            label,
            Rect::new(r.x + pad, r.y + m.tab_bar, r.w - 2.0 * pad, m.px(26.0)),
            m.ui_text,
            c.fg,
            Align::Left,
        );
        t.bold = true;
        ui.texts.push(t);
    };
    let _ = l;
    match s.sidebar.panel {
        Panel::Files => draw_files(ui, s, r),
        Panel::Agents => {
            subtitle(ui, panels::agents_summary(s));
            panels::draw_agents(ui, s);
        }
        Panel::Monitor => {
            // With servers connected, that line holds the machine chips.
            if s.sidebar.monitor.machines.is_empty() {
                let host = s
                    .sidebar
                    .monitor
                    .shown()
                    .map_or_else(String::new, |snap| snap.host.clone());
                subtitle(ui, host);
            }
            return panels::draw_monitor(ui, s);
        }
        Panel::Ssh => {
            subtitle(ui, panels::ssh_summary(s));
            return panels::draw_ssh(ui, s, r);
        }
    }
    PanelHits::default()
}

/// The file tree's *Follow folders* button, right-aligned on its header line.
pub(crate) fn follow_button(r: Rect, m: &Metrics) -> Rect {
    let label_w = (FOLLOW_LABEL.chars().count() as f32 * m.ui_text * 0.58 + m.px(16.0)).round();
    let h = m.px(20.0);
    Rect::new(
        r.right() - m.px(14.0) - label_w,
        r.y + m.tab_bar + ((m.px(26.0) - h) / 2.0).round(),
        label_w,
        h,
    )
}

const FOLLOW_LABEL: &str = "Follow folders";

fn draw_files(ui: &mut UiFrame, s: &DrawState<'_>, r: Rect) {
    let (l, m, c) = (s.layout, s.metrics, s.colors);
    let files = &s.sidebar.files;
    let icons = icon_set(s.icons);
    let pad = m.px(14.0);

    // Folder name line.
    let root_name = files.tree.root().map_or_else(String::new, |p| {
        p.file_name().map_or_else(
            || p.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        )
    });
    let suffix = if files.show_ignored {
        "  (all files)"
    } else {
        ""
    };
    // A server's tree says which server.
    let root_name = match &files.machine {
        Some(host) if root_name.is_empty() => format!("⇄ {host}"),
        Some(host) => format!("⇄ {host} · {root_name}"),
        None => root_name,
    };
    let suffix = if files.machine.is_some() { "" } else { suffix };
    let mut name_w = r.w - 2.0 * pad;
    if files.machine.is_some() && files.install_offer {
        let b = follow_button(r, m);
        name_w = (b.x - r.x - pad - m.px(6.0)).max(0.0);
        let hovered = *s.hover == Hit::RemoteInstall;
        ui.rounded_rect(
            b.x,
            b.y,
            b.w,
            b.h,
            mix(c.chrome, c.accent, if hovered { 0.45 } else { 0.25 }),
            m.px(5.0),
        );
        ui.texts.push(text(
            KEY_SIDEBAR | 4,
            FOLLOW_LABEL,
            b,
            m.ui_text * 0.85,
            c.fg,
            Align::Center,
        ));
    }
    let mut t = text(
        KEY_SIDEBAR | 2,
        format!("{root_name}{suffix}"),
        Rect::new(r.x + pad, r.y + m.tab_bar, name_w, m.px(26.0)),
        m.ui_text,
        c.fg,
        Align::Left,
    );
    t.bold = true;
    ui.texts.push(t);

    let area = l.sidebar_rows;
    let rows = files.tree.rows();
    if rows.is_empty() {
        let msg = match files.tree.root_error() {
            _ if files.machine.is_some() && files.remote_note.is_some() => {
                files.remote_note.clone().unwrap_or_default()
            }
            Some(e) => format!("Cannot read folder: {e}"),
            None if files.tree.root().is_none() => {
                "No folder (the shell hasn't reported one yet)".to_owned()
            }
            None => "Empty or loading…".to_owned(),
        };
        ui.texts.push(text(
            KEY_SIDEBAR | 3,
            msg,
            Rect::new(area.x + pad, area.y, area.w - 2.0 * pad, m.row),
            m.ui_text * 0.95,
            c.dim,
            Align::Left,
        ));
        return;
    }

    let visible = l.visible_rows(m);
    for (slot, row) in rows.iter().enumerate().skip(files.scroll).take(visible) {
        let y = area.y + (slot - files.scroll) as f32 * m.row;
        let rr = Rect::new(area.x, y, area.w - m.gap, m.row);
        let selected = files.selected.as_deref() == Some(row.entry.path.as_path());
        let hovered = *s.hover == Hit::SidebarRow(slot);
        if selected {
            ui.rect(
                rr.x,
                rr.y,
                rr.w,
                rr.h,
                if files.focused { c.selection } else { c.hover },
            );
        } else if hovered {
            ui.rect(rr.x, rr.y, rr.w, rr.h, c.hover);
        }
        let k = (slot - files.scroll) as u64;
        let mut x = rr.x + m.px(8.0) + row.depth as f32 * m.px(14.0);
        let chevron_w = m.px(16.0);
        if row.entry.is_dir {
            let glyph = if row.expanded {
                icons.chevron_down
            } else {
                icons.chevron_right
            };
            ui.texts.push(icon(
                KEY_TREE_CHEVRON | k,
                glyph,
                Rect::new(x, rr.y, chevron_w, rr.h),
                m.px(10.0),
                c.dim,
            ));
        }
        x += chevron_w;
        let glyph = if row.entry.is_dir {
            icons.folder
        } else {
            icons.file
        };
        if !glyph.is_empty() {
            let color = if row.entry.is_dir { c.accent } else { c.dim };
            ui.texts.push(icon(
                KEY_TREE_ICON | k,
                glyph,
                Rect::new(x, rr.y, m.px(18.0), rr.h),
                m.px(13.0),
                color,
            ));
            x += m.px(22.0);
        }
        let name = if row.loading {
            format!("{} …", row.entry.name)
        } else {
            row.entry.name.clone()
        };
        ui.texts.push(text(
            KEY_TREE_NAME | k,
            name,
            Rect::new(x, rr.y, (rr.right() - x - m.px(6.0)).max(0.0), rr.h),
            m.ui_text,
            c.fg,
            Align::Left,
        ));
    }

    // Scrollbar.
    if rows.len() > visible && visible > 0 {
        let track = area.h;
        let thumb = (track * visible as f32 / rows.len() as f32).max(m.px(20.0));
        let y = area.y + (track - thumb) * files.scroll as f32 / (rows.len() - visible) as f32;
        ui.rect(area.right() - m.px(6.0), y, m.px(4.0), thumb, c.divider);
    }
}

fn draw_context(ui: &mut UiFrame, s: &DrawState<'_>, menu: &ContextMenu) {
    let (m, c) = (s.metrics, s.colors);
    let (frame, rows) = menu.geometry(s.layout, m);
    let b = m.gap;
    ui.rect(
        frame.x - b,
        frame.y - b,
        frame.w + 2.0 * b,
        frame.h + 2.0 * b,
        c.divider,
    );
    ui.rect(frame.x, frame.y, frame.w, frame.h, c.raised);
    for (i, (row, action)) in rows.iter().zip(&menu.items).enumerate() {
        if *s.hover == Hit::ContextItem(i) {
            ui.rect(row.x, row.y, row.w, row.h, c.selection);
        }
        let inner = Rect::new(row.x + m.px(10.0), row.y, row.w - m.px(20.0), row.h);
        ui.texts.push(text(
            KEY_CONTEXT | i as u64,
            menu.label(*action),
            inner,
            m.ui_text,
            c.fg,
            Align::Left,
        ));
    }
}

fn draw_drag(ui: &mut UiFrame, s: &DrawState<'_>, label: &str, x: f32, y: f32) {
    let (m, c) = (s.metrics, s.colors);
    let w = m.px(220.0);
    let h = m.px(26.0);
    let (x, y) = (x + m.px(12.0), y + m.px(8.0));
    ui.rect(x, y, w, h, c.selection);
    ui.texts.push(text(
        KEY_DRAG,
        label,
        Rect::new(x + m.px(8.0), y, w - m.px(16.0), h),
        m.ui_text,
        c.fg,
        Align::Left,
    ));
}

pub(crate) fn text(
    key: u64,
    text: impl Into<String>,
    r: Rect,
    size: f32,
    color: Rgb8,
    align: Align,
) -> UiText {
    UiText {
        key,
        text: text.into(),
        x: r.x,
        y: r.y,
        w: r.w,
        h: r.h,
        size,
        color,
        bold: false,
        mono: false,
        icon: false,
        align,
    }
}

/// One tab, drawn `dx` pixels away from its slot `i`. A lifted (dragged) tab
/// gets an outline so it reads as picked up over the bar.
fn draw_tab(ui: &mut UiFrame, s: &DrawState<'_>, i: usize, dx: f32, lifted: bool) {
    let (l, m, c, ws) = (s.layout, s.metrics, s.colors, s.workspace);
    let (Some(tab), Some(slot), Some(close)) = (ws.tabs.get(i), l.tabs.get(i), l.closes.get(i))
    else {
        return;
    };
    let r = Rect::new(slot.x + dx, slot.y, slot.w, slot.h);
    let close = Rect::new(close.x + dx, close.y, close.w, close.h);
    let active = i == ws.active;
    let hovered = !lifted && matches!(s.hover, Hit::Tab(h) | Hit::CloseTab(h) if *h == i);
    if lifted {
        let b = m.px(1.0);
        ui.rect(r.x - b, r.y, r.w + 2.0 * b, r.h, c.divider);
        ui.rect(r.x, r.y, r.w, r.h, if active { c.bg } else { c.raised });
        ui.rect(r.x, r.y, r.w, m.px(2.0), c.accent);
    } else if active {
        ui.rect(r.x, r.y, r.w, r.h, c.bg);
        ui.rect(r.x, r.y, r.w, m.px(2.0), c.accent);
    } else if hovered {
        ui.rect(r.x, r.y, r.w, r.h, c.hover);
    } else if i + 1 != ws.active && i + 1 < ws.tabs.len() {
        // Thin separator between two inactive tabs.
        let h = (r.h * 0.45).round();
        ui.rect(
            r.right() - m.gap,
            r.y + (r.h - h) / 2.0,
            m.gap,
            h,
            c.divider,
        );
    }

    let title = ws.pane_name(tab.focused);
    let pad = m.px(14.0);
    let mut text_x = r.x + pad;
    if tab.activity && !active {
        let d = m.px(6.0);
        ui.rect(r.x + pad, r.y + (r.h - d) / 2.0, d, d, c.accent);
        text_x += d + m.px(8.0);
    }
    let label = if tab.zoomed.is_some() {
        format!("{title} (max)")
    } else if tab.tree.len() > 1 {
        format!("{title} +{}", tab.tree.len() - 1)
    } else {
        title.clone()
    };
    let text_w = (close.x - text_x).max(0.0);
    let color = if active || lifted { c.fg } else { c.dim };
    ui.texts.push(text(
        KEY_TAB_TITLE | tab.id,
        label,
        Rect::new(text_x, r.y, text_w, r.h),
        m.ui_text,
        color,
        Align::Left,
    ));

    if active || hovered {
        let close_hovered = !lifted && *s.hover == Hit::CloseTab(i);
        if close_hovered {
            let d = m.px(20.0);
            ui.rect(
                close.x + (close.w - d) / 2.0,
                close.y + (close.h - d) / 2.0,
                d,
                d,
                c.hover,
            );
        }
        ui.texts.push(text(
            KEY_TAB_CLOSE | i as u64,
            "×",
            close,
            m.ui_text * 1.2,
            if close_hovered { c.fg } else { c.dim },
            Align::Center,
        ));
    }
}

fn draw_tab_bar(ui: &mut UiFrame, s: &DrawState<'_>) {
    let (l, m, c, ws) = (s.layout, s.metrics, s.colors, s.workspace);
    let bar = l.tab_bar;
    ui.rect(bar.x, bar.y, bar.w, bar.h, c.chrome);

    let count = ws.tabs.len().min(l.tabs.len());
    let lifted = s.lifted_tab.filter(|(i, _)| *i < count);
    for i in 0..count {
        if lifted.is_some_and(|(li, _)| li == i) {
            // Its slot stays empty; the tab is drawn on top, under the pointer.
            continue;
        }
        let dx = s.tab_dx.get(i).copied().unwrap_or(0.0);
        // The active tab gliding home after a drop passes over its
        // neighbors: on top, so their titles don't show through it.
        let layer = if i == ws.active && dx != 0.0 {
            ui.top()
        } else {
            &mut *ui
        };
        draw_tab(layer, s, i, dx, false);
    }
    if let Some((i, left)) = lifted {
        draw_tab(ui.top(), s, i, left - l.tabs[i].x, true);
    }

    if *s.hover == Hit::NewTab {
        let p = l.plus;
        ui.rect(p.x, p.y, p.w, p.h, c.hover);
    }
    // Custom title bar buttons.
    for (i, (b, r)) in l.window_buttons.iter().enumerate() {
        let hovered = *s.hover == Hit::WindowButton(*b);
        let close = *b == WindowButton::Close;
        if hovered {
            ui.top().rect(
                r.x,
                r.y,
                r.w,
                r.h,
                if close { [0xc4, 0x2b, 0x1c] } else { c.hover },
            );
        }
        let icons = icon_set(s.icons);
        let glyph = match (b, s.maximized) {
            (WindowButton::Minimize, _) => icons.minimize,
            (WindowButton::Maximize, false) => icons.maximize,
            (WindowButton::Maximize, true) => icons.restore,
            (WindowButton::Close, _) => icons.close,
        };
        let color = if hovered && close {
            [0xff, 0xff, 0xff]
        } else if s.window_focused {
            c.fg
        } else {
            c.dim
        };
        let t = icon(KEY_WINDOW_BUTTON | i as u64, glyph, *r, m.px(10.0), color);
        // On the top layer so the hover fill (also on top) doesn't hide it.
        ui.top().texts.push(t);
    }
    ui.texts.push(text(
        KEY_PLUS,
        "+",
        l.plus,
        m.ui_text * 1.35,
        c.dim,
        Align::Center,
    ));
}

/// Document panes: header (name, info, buttons, search box) and messages.
fn draw_docs(ui: &mut UiFrame, s: &DrawState<'_>) {
    let (l, m, c, ws) = (s.layout, s.metrics, s.colors, s.workspace);
    let Some(tab) = ws.active_tab() else {
        return;
    };
    for (id, _) in tab.layout(l.content, m.gap) {
        let Some(doc) = ws.docs.get(&id) else {
            continue;
        };
        let key = |slot: u64| KEY_DOC | (id << 8) | slot;
        let h = doc.header;
        ui.rect(h.x, h.y, h.w, h.h, c.raised);
        ui.rect(h.x, h.bottom() - m.gap, h.w, m.gap, c.divider);
        let pad = m.px(10.0);
        let size = m.ui_text * 0.92;
        let buttons = doc_buttons(doc, m);
        let buttons_x = buttons.first().map_or(h.right() - pad, |(_, r, ..)| r.x);

        // File name, then either the info line or the search box.
        let name = doc.name();
        let name_w = (name.chars().count() as f32 * m.ui_text * 0.6 + pad).min(h.w * 0.45);
        let mut t = text(
            key(0),
            name,
            Rect::new(h.x + pad, h.y, name_w, h.h),
            m.ui_text,
            c.fg,
            Align::Left,
        );
        t.bold = true;
        ui.texts.push(t);
        let info_x = h.x + pad + name_w + m.px(8.0);
        let info_w = (buttons_x - info_x - m.px(8.0)).max(0.0);
        if let Some(search) = &doc.search {
            let r = Rect::new(info_x, h.y + m.px(4.0), info_w, h.h - m.px(8.0));
            ui.rect(r.x, r.y, r.w, r.h, c.bg);
            ui.rect(r.x, r.bottom() - m.px(2.0), r.w, m.px(2.0), c.accent);
            let status = doc.search_status().unwrap_or_default();
            // The field that has the keys ends with a caret mark.
            let mark = |on: bool| if on { "▏" } else { "" };
            let label = match &search.replace {
                Some(with) => format!(
                    "Find: {}{}   →   Replace: {}{}",
                    search.query,
                    mark(!search.in_replace),
                    with,
                    mark(search.in_replace)
                ),
                None => format!("Find: {}", search.query),
            };
            ui.texts.push(text(
                key(1),
                label,
                r.inset(m.px(6.0)),
                size,
                c.fg,
                Align::Left,
            ));
            ui.texts.push(text(
                key(2),
                status,
                r.inset(m.px(6.0)),
                size,
                c.dim,
                Align::Right,
            ));
        } else if let Some(alert) = doc.alert() {
            ui.texts.push(text(
                key(1),
                alert,
                Rect::new(info_x, h.y, info_w, h.h),
                size,
                c.warn,
                Align::Left,
            ));
        } else {
            ui.texts.push(text(
                key(1),
                doc.info(),
                Rect::new(info_x, h.y, info_w, h.h),
                size,
                c.dim,
                Align::Left,
            ));
        }

        for (i, (b, r, label, on, kind)) in buttons.iter().enumerate() {
            let hovered = *s.hover == Hit::DocButton(id, *b);
            let color = match kind {
                ButtonKind::Segment => {
                    // A framed group; the chosen part is filled with the accent.
                    ui.rect(r.x, r.y, r.w, r.h, c.divider);
                    let fill = if *on {
                        c.accent
                    } else if hovered {
                        c.hover
                    } else {
                        c.raised
                    };
                    ui.rect(
                        r.x + m.gap,
                        r.y + m.gap,
                        r.w - 2.0 * m.gap,
                        r.h - 2.0 * m.gap,
                        fill,
                    );
                    if *on { c.bg } else { c.fg }
                }
                ButtonKind::Toggle => {
                    if hovered {
                        ui.rect(r.x, r.y, r.w, r.h, c.hover);
                    }
                    if *on { c.accent } else { c.dim }
                }
                ButtonKind::Action => {
                    if hovered {
                        ui.rect(r.x, r.y, r.w, r.h, c.hover);
                    }
                    c.fg
                }
            };
            let mut t = text(
                key(8 + i as u64),
                *label,
                *r,
                if *b == DocButton::Close {
                    size * 1.3
                } else {
                    size
                },
                color,
                Align::Center,
            );
            t.bold = *kind == ButtonKind::Segment && *on;
            ui.texts.push(t);
        }

        // Loading / can't show.
        let message = match (&doc.doc, doc.message()) {
            (None, _) => Some("Loading…"),
            (_, Some(msg)) => Some(msg),
            _ => None,
        };
        if let Some(msg) = message {
            ui.texts.push(text(
                key(3),
                msg,
                doc.body.inset(m.px(16.0)),
                m.ui_text,
                c.dim,
                Align::Center,
            ));
        }
    }
}

const KEY_INPUT: u64 = 22 << 48;
const KEY_SETTINGS: u64 = 24 << 48;

/// The settings card (top layer).
fn draw_settings(ui: &mut UiFrame, s: &DrawState<'_>, view: &SettingsView, entries: &[Entry]) {
    let (m, c, l) = (s.metrics, s.colors, s.layout);
    let g = settings::geometry(l.content, m, entries, view);
    let card = g.card;
    let b = m.gap;
    ui.rect(
        card.x - b,
        card.y - b,
        card.w + 2.0 * b,
        card.h + 2.0 * b,
        c.divider,
    );
    ui.rect(card.x, card.y, card.w, card.h, mix(c.chrome, c.bg, 0.5));
    let pad = m.px(24.0);

    let mut t = text(
        KEY_SETTINGS,
        "Settings",
        Rect::new(card.x + pad, card.y + m.px(10.0), card.w * 0.5, m.px(30.0)),
        m.ui_text * 1.45,
        c.fg,
        Align::Left,
    );
    t.bold = true;
    ui.texts.push(t);
    ui.texts.push(text(
        KEY_SETTINGS | 1,
        "Changes apply now and are saved to config.toml",
        Rect::new(card.x + pad, card.y + m.px(38.0), card.w * 0.7, m.px(20.0)),
        m.ui_text * 0.85,
        c.dim,
        Align::Left,
    ));
    if *s.hover == Hit::SettingsClose {
        ui.rect(g.close.x, g.close.y, g.close.w, g.close.h, c.hover);
    }
    // Which build this is (to tell what a bug report is about).
    let version_x = card.x + card.w * 0.5;
    ui.texts.push(text(
        KEY_SETTINGS | 3,
        concat!("Mao-Term ", env!("CARGO_PKG_VERSION")),
        Rect::new(
            version_x,
            card.y + m.px(10.0),
            (g.close.x - m.px(8.0) - version_x).max(0.0),
            m.px(30.0),
        ),
        m.ui_text * 0.85,
        c.dim,
        Align::Right,
    ));
    ui.texts.push(text(
        KEY_SETTINGS | 2,
        "×",
        g.close,
        m.ui_text * 1.5,
        c.fg,
        Align::Center,
    ));
    ui.rect(card.x, g.list.y - b, card.w, b, c.divider);

    for (k, (title, r)) in g.headers.iter().enumerate() {
        let mut t = text(
            KEY_SETTINGS | 0x100 | k as u64,
            *title,
            *r,
            m.ui_text * 0.8,
            c.accent,
            Align::Left,
        );
        t.bold = true;
        ui.texts.push(t);
    }

    let rows = settings::rows(entries);
    for (i, rr, control, segments) in &g.rows {
        let Some(row) = rows.get(*i) else {
            continue;
        };
        let key = KEY_SETTINGS | 0x1000 | (*i as u64) << 6;
        let selected = view.selected == *i;
        let hovered = matches!(s.hover, Hit::SettingsRow(h) | Hit::SettingsControl(h) | Hit::SettingsSegment(h, _) if h == i);
        if selected {
            ui.rect(rr.x, rr.y, rr.w, rr.h, mix(c.raised, c.accent, 0.12));
            ui.rect(rr.x, rr.y, m.px(3.0), rr.h, c.accent);
        } else if hovered {
            ui.rect(rr.x, rr.y, rr.w, rr.h, c.raised);
        }
        let label_w = (control.x - rr.x - pad - m.px(16.0)).max(0.0);
        ui.texts.push(text(
            key,
            row.label,
            Rect::new(
                rr.x + pad - m.px(8.0),
                rr.y + m.px(7.0),
                label_w,
                m.px(22.0),
            ),
            m.ui_text,
            c.fg,
            Align::Left,
        ));
        ui.texts.push(text(
            key | 1,
            row.help.clone(),
            Rect::new(
                rr.x + pad - m.px(8.0),
                rr.y + m.px(28.0),
                label_w,
                m.px(20.0),
            ),
            m.ui_text * 0.82,
            c.dim,
            Align::Left,
        ));
        let cr = *control;
        match &row.control {
            Control::Choice { options, selected } => {
                ui.rect(cr.x, cr.y, cr.w, cr.h, c.divider);
                for (k, (seg, label)) in segments.iter().zip(options.iter()).enumerate() {
                    let on = k == *selected;
                    let seg_hover = *s.hover == Hit::SettingsSegment(*i, k);
                    let fill = if on {
                        c.accent
                    } else if seg_hover {
                        c.hover
                    } else {
                        c.raised
                    };
                    ui.rect(seg.x + b, seg.y + b, seg.w - 2.0 * b, seg.h - 2.0 * b, fill);
                    let mut t = text(
                        key | (8 + k as u64),
                        *label,
                        *seg,
                        m.ui_text * 0.9,
                        if on { c.bg } else { c.fg },
                        Align::Center,
                    );
                    t.bold = on;
                    ui.texts.push(t);
                }
            }
            Control::Toggle(on) => {
                ui.rect(
                    cr.x,
                    cr.y,
                    cr.w,
                    cr.h,
                    if *on { c.accent } else { c.divider },
                );
                let knob = cr.h - m.px(6.0);
                let kx = if *on {
                    cr.right() - knob - m.px(3.0)
                } else {
                    cr.x + m.px(3.0)
                };
                ui.rect(
                    kx,
                    cr.y + m.px(3.0),
                    knob,
                    knob,
                    if *on { c.bg } else { c.fg },
                );
            }
            Control::Slider {
                min,
                max,
                value,
                label,
                ..
            } => {
                let value_w = m.px(56.0);
                ui.texts.push(text(
                    key | 2,
                    label.clone(),
                    Rect::new(cr.x, cr.y, value_w, cr.h),
                    m.ui_text * 0.9,
                    c.fg,
                    Align::Left,
                ));
                let track = settings_track(cr, m);
                let frac = ((value - min) / (max - min)).clamp(0.0, 1.0);
                let ty = track.y + track.h / 2.0 - m.px(2.0);
                ui.rect(track.x, ty, track.w, m.px(4.0), c.divider);
                ui.rect(track.x, ty, track.w * frac, m.px(4.0), c.accent);
                let k = m.px(14.0);
                ui.rect(
                    track.x + track.w * frac - k / 2.0,
                    track.y + (track.h - k) / 2.0,
                    k,
                    k,
                    c.fg,
                );
            }
            Control::Button(label) => {
                ui.rect(cr.x, cr.y, cr.w, cr.h, c.divider);
                let fill = if *s.hover == Hit::SettingsControl(*i) {
                    c.hover
                } else {
                    c.raised
                };
                ui.rect(cr.x + b, cr.y + b, cr.w - 2.0 * b, cr.h - 2.0 * b, fill);
                ui.texts.push(text(
                    key | 3,
                    format!("{label}  ›"),
                    cr.inset(m.px(10.0)),
                    m.ui_text * 0.9,
                    c.fg,
                    Align::Left,
                ));
            }
        }
    }
}

/// The draggable part of a slider control (right of its value label).
pub fn settings_track(control: Rect, m: &Metrics) -> Rect {
    let value_w = m.px(56.0);
    Rect::new(
        control.x + value_w + m.px(8.0),
        control.y,
        (control.w - value_w - m.px(16.0)).max(1.0),
        control.h,
    )
}

/// Input boxes at the bottom of terminal panes: context line + frame around
/// the editor grid (the grid itself draws the text).
fn draw_inputs(ui: &mut UiFrame, s: &DrawState<'_>) {
    let (m, c) = (s.metrics, s.colors);
    for (n, v) in s.inputs.iter().enumerate() {
        let r = v.rect;
        let key = KEY_INPUT | (n as u64) << 8;
        // Background everywhere except over the editor grid (UI rects are drawn
        // after grid text and would hide it).
        match v.grid {
            Some(g) => {
                ui.rect(r.x, r.y, r.w, g.y - r.y, c.raised);
                ui.rect(r.x, g.y, g.x - r.x, g.h, c.raised);
                ui.rect(g.right(), g.y, r.right() - g.right(), g.h, c.raised);
                ui.rect(r.x, g.bottom(), r.w, r.bottom() - g.bottom(), c.raised);
            }
            None => ui.rect(r.x, r.y, r.w, r.h, c.raised),
        }
        ui.rect(
            r.x,
            r.y,
            r.w,
            m.gap,
            if v.focused {
                mix(c.accent, c.raised, 0.4)
            } else {
                c.divider
            },
        );

        // Context line: folder, git branch, last exit code / running command.
        let pad = m.px(12.0);
        let line = Rect::new(r.x + pad, r.y + m.px(4.0), r.w - 2.0 * pad, m.px(22.0));
        let size = m.ui_text * 0.9;
        let cwd_w = (v.cwd.chars().count() as f32 * size * 0.56 + m.px(6.0)).min(line.w * 0.6);
        ui.texts.push(text(
            key,
            v.cwd.clone(),
            Rect::new(line.x, line.y, cwd_w, line.h),
            size,
            c.dim,
            Align::Left,
        ));
        let mut x = line.x + cwd_w + m.px(10.0);
        if let Some(b) = &v.branch {
            let w = (b.chars().count() as f32 + 2.0) * size * 0.58 + m.px(10.0);
            let chip = Rect::new(x, line.y + m.px(2.0), w, line.h - m.px(4.0));
            ui.rect(
                chip.x,
                chip.y,
                chip.w,
                chip.h,
                mix(c.raised, c.branch, 0.15),
            );
            ui.texts.push(text(
                key | 1,
                format!("⎇ {b}"),
                chip,
                size * 0.95,
                c.branch,
                Align::Center,
            ));
            x += w + m.px(8.0);
        }
        if let Some(code) = v.exit.filter(|c| *c != 0) {
            let label = format!("✗ {code}");
            let w = (label.chars().count() as f32) * size * 0.6 + m.px(12.0);
            let chip = Rect::new(x, line.y + m.px(2.0), w, line.h - m.px(4.0));
            ui.rect(chip.x, chip.y, chip.w, chip.h, mix(c.raised, c.error, 0.18));
            ui.texts.push(text(
                key | 2,
                label,
                chip,
                size * 0.95,
                c.error,
                Align::Center,
            ));
        }
        if let Some(cmd) = &v.running {
            ui.texts.push(text(
                key | 3,
                format!("running  {cmd}"),
                line,
                size,
                c.accent,
                Align::Right,
            ));
        }
        if v.grid.is_none() {
            let body = Rect::new(
                r.x + pad,
                line.bottom(),
                r.w - 2.0 * pad,
                r.bottom() - line.bottom(),
            );
            ui.texts.push(text(
                key | 4,
                "Keys go to the running program",
                body,
                size,
                mix(c.dim, c.raised, 0.3),
                Align::Left,
            ));
        }
    }
}

fn draw_panes_decor(ui: &mut UiFrame, s: &DrawState<'_>) {
    let (l, m, c) = (s.layout, s.metrics, s.colors);
    let Some(tab) = s.workspace.active_tab() else {
        return;
    };
    if tab.zoomed.is_some() {
        return;
    }
    let dividers = tab.tree.dividers(l.content, m.gap);
    for d in &dividers {
        let color = if matches!(s.hover, Hit::Divider(h) if h.path == d.path) {
            c.accent
        } else {
            c.divider
        };
        ui.rect(d.rect.x, d.rect.y, d.rect.w, d.rect.h, color);
    }
    if !dividers.is_empty() && s.window_focused {
        // Mark the focused pane with an accent line on top.
        if let Some((_, r)) = tab
            .layout(l.content, m.gap)
            .into_iter()
            .find(|(id, _)| *id == tab.focused)
        {
            ui.rect(r.x, r.y, r.w, m.px(2.0), c.accent);
        }
    }
}

fn draw_status(ui: &mut UiFrame, s: &DrawState<'_>) {
    let (l, m, c, ws) = (s.layout, s.metrics, s.colors, s.workspace);
    let r = l.status;
    ui.rect(r.x, r.y, r.w, r.h, c.chrome);
    ui.rect(r.x, r.y, r.w, m.gap, c.divider);
    let pad = m.px(12.0);
    let inner = Rect::new(r.x + pad, r.y, (r.w - 2.0 * pad).max(0.0), r.h);
    let size = m.ui_text * 0.92;

    let doc = ws.focused_doc();
    let left = if let Some(d) = doc {
        d.path.display().to_string()
    } else {
        ws.focused_pane().map_or(String::new(), |p| {
            let place = match p.remote_label() {
                Some(label) => format!("⇄ {label}"),
                None => p
                    .cwd
                    .as_ref()
                    .map_or_else(|| p.title.clone(), |c| c.display().to_string()),
            };
            match p.last_exit {
                Some(code) if code != 0 => format!("{place}   ✗ exit {code}"),
                _ => place,
            }
        })
    };
    ui.texts.push(text(
        KEY_STATUS,
        left,
        Rect::new(inner.x, inner.y, inner.w * 0.6, inner.h),
        size,
        c.dim,
        Align::Left,
    ));

    let right = match (ws.active_tab(), ws.focused_pane()) {
        (Some(tab), _) if doc.is_some() => {
            let d = doc.map_or(String::new(), |d| {
                let total = d.total_rows();
                if total == 0 {
                    return String::new();
                }
                let pct = if d.max_scroll() == 0 {
                    100
                } else {
                    d.scroll * 100 / d.max_scroll()
                };
                format!("  ·  row {}/{}  ({pct}%)", d.scroll + 1, total)
            });
            format!(
                "tab {}/{}  ·  pane {}/{}{d}",
                ws.active + 1,
                ws.tabs.len(),
                tab.tree
                    .panes()
                    .iter()
                    .position(|&id| id == tab.focused)
                    .unwrap_or(0)
                    + 1,
                tab.tree.len()
            )
        }
        (Some(tab), Some(pane)) => {
            let grid = pane.terminal.size();
            let panes = tab.tree.len();
            let index = tab
                .tree
                .panes()
                .iter()
                .position(|&id| id == tab.focused)
                .unwrap_or(0);
            format!(
                "tab {}/{}  ·  pane {}/{}  ·  {}×{}",
                ws.active + 1,
                ws.tabs.len(),
                index + 1,
                panes,
                grid.cols,
                grid.rows
            )
        }
        _ => String::new(),
    };
    // Live metrics while a sampling panel is open.
    let right = match s.sidebar.monitor.snap.as_deref() {
        Some(snap) if s.sidebar.interest().any() => {
            let agents = match s.sidebar.agents.entries.len() {
                0 => String::new(),
                1 => "1 agent  ·  ".into(),
                n => format!("{n} agents  ·  "),
            };
            format!(
                "{agents}CPU {:.0}%  ·  RAM {} / {}  ·  {right}",
                snap.cpu,
                mao_sysmon::human_bytes(snap.mem_used),
                mao_sysmon::human_bytes(snap.mem_total)
            )
        }
        _ => right,
    };
    ui.texts.push(text(
        KEY_STATUS | 1,
        right,
        inner,
        size,
        c.dim,
        Align::Right,
    ));
}

fn draw_menu(ui: &mut UiFrame, s: &DrawState<'_>, v: &MenuView<'_>) {
    let (m, c, l) = (s.metrics, s.colors, s.layout);
    let items = &v.menu.completions.items;
    if items.is_empty() {
        return;
    }
    let rows = items.len().min(MENU_ROWS);
    let row_h = m.px(26.0);
    let footer = if items.len() > MENU_ROWS {
        m.px(22.0)
    } else {
        0.0
    };
    let pad = m.px(4.0);
    let h = rows as f32 * row_h + 2.0 * pad + footer;
    let w = m.px(440.0).min(l.content.w - m.px(16.0)).max(m.px(120.0));
    // Align the labels (inset by `pad` + 8px) with the token being completed.
    let x = (v.x - pad - m.px(8.0))
        .min(l.content.right() - w - m.px(8.0))
        .max(l.content.x + m.px(4.0));
    let y = if v.below + h <= l.content.bottom() {
        v.below + m.px(2.0)
    } else {
        (v.above - h - m.px(2.0)).max(l.content.y)
    };
    let b = m.gap;
    ui.rect(x - b, y - b, w + 2.0 * b, h + 2.0 * b, c.divider);
    ui.rect(x, y, w, h, c.raised);

    let start = v.menu.scroll.min(items.len().saturating_sub(rows));
    for (i, item) in items.iter().enumerate().skip(start).take(rows) {
        let ry = y + pad + (i - start) as f32 * row_h;
        let row = Rect::new(x + pad, ry, w - 2.0 * pad, row_h);
        if i == v.menu.selected {
            ui.rect(row.x, row.y, row.w, row.h, c.selection);
        }
        let color = match item.kind {
            mao_complete::ItemKind::Directory => c.accent,
            mao_complete::ItemKind::Branch | mao_complete::ItemKind::Host => c.branch,
            mao_complete::ItemKind::Option => c.option,
            _ => c.fg,
        };
        let inner = Rect::new(row.x + m.px(8.0), row.y, row.w - m.px(16.0), row.h);
        let label_w = inner.w * 0.62;
        let mut label = text(
            KEY_MENU_LABEL | (i - start) as u64,
            item.label.clone(),
            Rect::new(inner.x, inner.y, label_w, inner.h),
            m.ui_text,
            color,
            Align::Left,
        );
        label.mono = true;
        ui.texts.push(label);
        ui.texts.push(text(
            KEY_MENU_DETAIL | (i - start) as u64,
            item.detail.clone(),
            Rect::new(inner.x + label_w, inner.y, inner.w - label_w, inner.h),
            m.ui_text * 0.88,
            c.dim,
            Align::Right,
        ));
    }
    if footer > 0.0 {
        let fy = y + pad + rows as f32 * row_h;
        ui.texts.push(text(
            KEY_MENU_COUNT,
            format!("{}/{}", v.menu.selected + 1, items.len()),
            Rect::new(x + m.px(12.0), fy, w - m.px(24.0), footer),
            m.ui_text * 0.85,
            c.dim,
            Align::Right,
        ));
    }
}

/// Palette box geometry, shared by drawing and hit-testing.
struct PaletteGeometry {
    frame: Rect,
    input: Rect,
    rows: Vec<Rect>,
}

impl PaletteGeometry {
    fn new(l: &Layout, m: &Metrics, p: &Palette) -> Self {
        let w = m.px(620.0).min(l.content.w - m.px(32.0)).max(0.0);
        let x = (l.content.x + (l.content.w - w) / 2.0).round();
        let y = l.content.y + m.px(12.0);
        let input_h = m.px(42.0);
        let row_h = m.px(32.0);
        let n = p.matches.len().min(MAX_VISIBLE);
        let pad = m.px(6.0);
        let input = Rect::new(x, y, w, input_h);
        let rows = (0..n)
            .map(|i| {
                Rect::new(
                    x + pad,
                    y + input_h + pad + i as f32 * row_h,
                    w - 2.0 * pad,
                    row_h,
                )
            })
            .collect::<Vec<_>>();
        let h = input_h
            + if n > 0 {
                2.0 * pad + n as f32 * row_h
            } else {
                0.0
            };
        Self {
            frame: Rect::new(x, y, w, h),
            input,
            rows,
        }
    }
}

fn draw_palette(ui: &mut UiFrame, s: &DrawState<'_>, p: &Palette) {
    let (m, c) = (s.metrics, s.colors);
    let g = PaletteGeometry::new(s.layout, m, p);
    let f = g.frame;
    let b = m.gap;
    // Border, then body.
    ui.rect(f.x - b, f.y - b, f.w + 2.0 * b, f.h + 2.0 * b, c.divider);
    ui.rect(f.x, f.y, f.w, f.h, c.raised);
    ui.rect(g.input.x, g.input.bottom() - b, g.input.w, b, c.divider);

    let pad = m.px(14.0);
    let input_text = Rect::new(g.input.x + pad, g.input.y, g.input.w - 2.0 * pad, g.input.h);
    if p.query.is_empty() {
        ui.texts.push(text(
            KEY_PALETTE,
            p.placeholder(),
            input_text,
            m.ui_text * 1.05,
            c.dim,
            Align::Left,
        ));
    } else {
        ui.texts.push(text(
            KEY_PALETTE,
            format!("{}▏", p.query),
            input_text,
            m.ui_text * 1.05,
            c.fg,
            Align::Left,
        ));
    }

    for (slot, (row, (i, item))) in g.rows.iter().zip(p.visible()).enumerate() {
        let selected = i == p.selected;
        let hovered = *s.hover == Hit::PaletteRow(i);
        if selected {
            ui.rect(row.x, row.y, row.w, row.h, c.selection);
        } else if hovered {
            ui.rect(row.x, row.y, row.w, row.h, c.hover);
        }
        let mut inner = Rect::new(row.x + m.px(10.0), row.y, row.w - m.px(20.0), row.h);
        // Themes: a swatch of the theme's background and normal colors.
        if let Some(theme) = p.theme(item) {
            let t = &theme.colors;
            let sw = m.px(14.0);
            let n = 8.0;
            let x0 = inner.right() - n * sw - m.px(6.0);
            let y0 = row.y + (row.h - sw) / 2.0;
            ui.rect(
                x0 - m.px(4.0),
                y0 - m.px(3.0),
                n * sw + m.px(8.0),
                sw + m.px(6.0),
                t.background.to_array(),
            );
            for (k, color) in t.ansi[..8].iter().enumerate() {
                ui.rect(x0 + k as f32 * sw + 1.0, y0, sw - 2.0, sw, color.to_array());
            }
            inner.w = (x0 - inner.x - m.px(12.0)).max(0.0);
        }
        ui.texts.push(text(
            KEY_PALETTE_ROW | slot as u64,
            p.label(item),
            inner,
            m.ui_text,
            c.fg,
            Align::Left,
        ));
        ui.texts.push(text(
            KEY_PALETTE_SHORTCUT | slot as u64,
            p.detail(item),
            inner,
            m.ui_text * 0.9,
            c.dim,
            Align::Right,
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_splits_window() {
        let m = Metrics::new(1.0, 8.0);
        let l = Layout::new((1000, 600), &m, 3, None);
        assert_eq!(l.tab_bar, Rect::new(0.0, 0.0, 1000.0, 36.0));
        assert_eq!(l.status, Rect::new(0.0, 576.0, 1000.0, 24.0));
        assert_eq!(l.content, Rect::new(0.0, 36.0, 1000.0, 540.0));
        // Panel buttons and settings together at the right end.
        let buttons: Vec<Rect> = l.activity_buttons.iter().map(|(_, r)| *r).collect();
        assert_eq!(buttons.len(), 5);
        assert_eq!(buttons[4], Rect::new(1000.0 - 10.0 - 28.0, 4.0, 28.0, 28.0));
        assert_eq!(buttons[0].x, buttons[4].x - 4.0 * 32.0);
        assert_eq!(l.tabs.len(), 3);
        assert_eq!(l.tabs[0].x, 0.0);
        assert!(l.plus.right() <= buttons[0].x);
        let with_sidebar = Layout::new((1000, 600), &m, 1, Some(250.0));
        // Full height on the left; tabs start at its right edge.
        assert_eq!(
            with_sidebar.sidebar,
            Some(Rect::new(0.0, 0.0, 250.0, 576.0))
        );
        assert_eq!(with_sidebar.tab_bar, Rect::new(250.0, 0.0, 750.0, 36.0));
        assert_eq!(with_sidebar.tabs[0].x, 250.0);
        assert_eq!(with_sidebar.content, Rect::new(250.0, 36.0, 750.0, 540.0));
        // The buttons don't move when the sidebar opens.
        assert_eq!(with_sidebar.activity_buttons, l.activity_buttons);
    }

    #[test]
    fn sidebar_on_the_right_sits_under_the_tab_bar() {
        let mut m = Metrics::new(1.0, 8.0);
        m.sidebar_right = true;
        let closed = Layout::new((1000, 600), &m, 1, None);
        assert_eq!(closed.content, Rect::new(0.0, 36.0, 1000.0, 540.0));
        let l = Layout::new((1000, 600), &m, 1, Some(250.0));
        assert_eq!(l.sidebar, Some(Rect::new(750.0, 36.0, 250.0, 540.0)));
        assert_eq!(l.tab_bar, Rect::new(0.0, 0.0, 1000.0, 36.0));
        assert_eq!(l.content, Rect::new(0.0, 36.0, 750.0, 540.0));
        assert_eq!(l.activity_buttons, closed.activity_buttons);
        // The resize grip is its left edge.
        let (ws, sidebar, panel_hits) = (
            Workspace::default(),
            Sidebar::default(),
            PanelHits::default(),
        );
        let scene = Scene {
            layout: &l,
            metrics: &m,
            workspace: &ws,
            palette: None,
            context: None,
            sidebar: &sidebar,
            panel_hits: &panel_hits,
            settings: None,
            mascot: None,
        };
        assert_eq!(hit_test(751.0, 300.0, &scene), Hit::SidebarEdge);
        assert_eq!(hit_test(1000.0 - 1.0, 300.0, &scene), Hit::Sidebar);
    }

    #[test]
    fn tabs_shrink_when_many() {
        let m = Metrics::new(1.0, 8.0);
        let l = Layout::new((800, 600), &m, 20, None);
        assert!(l.tabs[19].right() <= 800.0 - 36.0);
    }
}
