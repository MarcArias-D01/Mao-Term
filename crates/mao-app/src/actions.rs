//! Every user-invokable action. Keybindings and the command palette share this list.

use mao_ui::Direction;

use crate::sidebar::Panel;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    CommandPalette,
    NewTab,
    ClosePane,
    CloseTab,
    NextTab,
    PrevTab,
    /// 0-based tab index.
    GoToTab(usize),
    SplitRight,
    SplitDown,
    Focus(Direction),
    ToggleZoomPane,
    Copy,
    /// Copy when there is a selection, otherwise send Ctrl+C.
    CopyOrInterrupt,
    Paste,
    FontBigger,
    FontSmaller,
    FontReset,
    ScrollPageUp,
    ScrollPageDown,
    ScrollToTop,
    ScrollToBottom,
    ToggleSidebar,
    /// Show (or hide, if already shown) a sidebar panel.
    ShowPanel(Panel),
    ToggleIgnoredFiles,
    CollapseFolders,
    OpenSettings,
    OpenSettingsFile,
    SelectTheme,
    NewTheme,
    OpenThemesFolder,
    /// Document panes.
    ToggleMarkdownSource,
    ToggleWordWrap,
    FindInDocument,
    /// Find & replace in an editable document.
    ReplaceInDocument,
    ReloadDocument,
    OpenDocumentExternally,
    /// Running command: type to the program or to the input box.
    ToggleInputTarget,
    SummonMascot,
    /// Fuzzy picker of SSH hosts.
    ConnectSshHost,
    /// Open `~/.ssh/config` (created if missing) in a document pane.
    EditSshConfig,
    /// Install / remove Mao-Term's shell integration on the focused pane's server.
    InstallServerIntegration,
    UninstallServerIntegration,
    Quit,
}

impl Action {
    /// Human-readable name, shown in the command palette.
    pub fn name(self) -> &'static str {
        match self {
            Self::CommandPalette => "Show Command Palette",
            Self::NewTab => "New Tab",
            Self::ClosePane => "Close Pane",
            Self::CloseTab => "Close Tab",
            Self::NextTab => "Next Tab",
            Self::PrevTab => "Previous Tab",
            Self::GoToTab(_) => "Go to Tab",
            Self::SplitRight => "Split Pane Right",
            Self::SplitDown => "Split Pane Down",
            Self::Focus(Direction::Left) => "Focus Pane Left",
            Self::Focus(Direction::Right) => "Focus Pane Right",
            Self::Focus(Direction::Up) => "Focus Pane Up",
            Self::Focus(Direction::Down) => "Focus Pane Down",
            Self::ToggleZoomPane => "Toggle Maximize Pane",
            Self::Copy => "Copy",
            Self::CopyOrInterrupt => "Copy or Interrupt",
            Self::Paste => "Paste",
            Self::FontBigger => "Increase Font Size",
            Self::FontSmaller => "Decrease Font Size",
            Self::FontReset => "Reset Font Size",
            Self::ScrollPageUp => "Scroll Page Up",
            Self::ScrollPageDown => "Scroll Page Down",
            Self::ScrollToTop => "Scroll to Top",
            Self::ScrollToBottom => "Scroll to Bottom",
            Self::ToggleSidebar => "Toggle Sidebar",
            Self::ShowPanel(Panel::Files) => "Show File Explorer",
            Self::ShowPanel(Panel::Agents) => "Show Agents",
            Self::ShowPanel(Panel::Monitor) => "Show System Monitor",
            Self::ShowPanel(Panel::Ssh) => "Show SSH Hosts",
            Self::ConnectSshHost => "Connect to SSH Host…",
            Self::EditSshConfig => "Edit SSH Config",
            Self::InstallServerIntegration => "Install Integration on Server…",
            Self::UninstallServerIntegration => "Uninstall Integration from Server…",
            Self::ToggleIgnoredFiles => "Toggle Ignored Files in Explorer",
            Self::CollapseFolders => "Collapse Folders in Explorer",
            Self::OpenSettings => "Open Settings",
            Self::OpenSettingsFile => "Open Settings File (config.toml)",
            Self::SelectTheme => "Select Theme…",
            Self::NewTheme => "New Theme from Current…",
            Self::OpenThemesFolder => "Open Themes Folder",
            Self::ToggleMarkdownSource => "Toggle Markdown Source",
            Self::ToggleWordWrap => "Toggle Word Wrap",
            Self::FindInDocument => "Find in Document",
            Self::ReplaceInDocument => "Replace in Document",
            Self::ReloadDocument => "Reload Document",
            Self::OpenDocumentExternally => "Open Document in Default App",
            Self::ToggleInputTarget => "Type to Program / Input Box",
            Self::SummonMascot => "Summon Maō",
            Self::Quit => "Quit Mao-Term",
        }
    }

    /// Default shortcut, for display.
    pub fn shortcut(self) -> &'static str {
        match self {
            Self::CommandPalette => "Ctrl+Shift+P",
            Self::NewTab => "Ctrl+Shift+T",
            Self::ClosePane => "Ctrl+Shift+W",
            Self::NextTab => "Ctrl+Tab",
            Self::PrevTab => "Ctrl+Shift+Tab",
            Self::GoToTab(_) => "Alt+1…9",
            Self::SplitRight => "Ctrl+Shift+D",
            Self::SplitDown => "Ctrl+Shift+E",
            Self::Focus(Direction::Left) => "Alt+Left",
            Self::Focus(Direction::Right) => "Alt+Right",
            Self::Focus(Direction::Up) => "Alt+Up",
            Self::Focus(Direction::Down) => "Alt+Down",
            Self::ToggleZoomPane => "Ctrl+Shift+Enter",
            Self::Copy => "Ctrl+Shift+C",
            Self::CopyOrInterrupt => "Ctrl+C",
            Self::Paste => "Ctrl+Shift+V",
            Self::FontBigger => "Ctrl+=",
            Self::FontSmaller => "Ctrl+-",
            Self::FontReset => "Ctrl+0",
            Self::ScrollPageUp => "Shift+PgUp",
            Self::ScrollPageDown => "Shift+PgDn",
            Self::ScrollToTop => "Shift+Home",
            Self::ScrollToBottom => "Shift+End",
            Self::ToggleSidebar => "Ctrl+Shift+B",
            Self::ShowPanel(Panel::Files) => "Ctrl+Shift+1",
            Self::ShowPanel(Panel::Agents) => "Ctrl+Shift+2",
            Self::ShowPanel(Panel::Monitor) => "Ctrl+Shift+3",
            Self::ShowPanel(Panel::Ssh) => "Ctrl+Shift+4",
            Self::ToggleInputTarget => "Ctrl+Shift+I",
            Self::OpenSettings => "Ctrl+,",
            Self::ToggleWordWrap => "Alt+Z",
            Self::FindInDocument => "Ctrl+F",
            Self::ReplaceInDocument => "Ctrl+H",
            Self::ReloadDocument => "F5",
            Self::CloseTab
            | Self::Quit
            | Self::ToggleIgnoredFiles
            | Self::CollapseFolders
            | Self::ToggleMarkdownSource
            | Self::OpenDocumentExternally
            | Self::SelectTheme
            | Self::NewTheme
            | Self::OpenSettingsFile
            | Self::OpenThemesFolder
            | Self::SummonMascot
            | Self::ConnectSshHost
            | Self::EditSshConfig
            | Self::InstallServerIntegration
            | Self::UninstallServerIntegration => "",
        }
    }
}

/// Actions offered in the command palette, in display order when the query is empty.
pub const PALETTE: &[Action] = &[
    Action::NewTab,
    Action::SplitRight,
    Action::SplitDown,
    Action::ClosePane,
    Action::CloseTab,
    Action::NextTab,
    Action::PrevTab,
    Action::Focus(Direction::Left),
    Action::Focus(Direction::Right),
    Action::Focus(Direction::Up),
    Action::Focus(Direction::Down),
    Action::ToggleZoomPane,
    Action::Copy,
    Action::Paste,
    Action::FontBigger,
    Action::FontSmaller,
    Action::FontReset,
    Action::ScrollPageUp,
    Action::ScrollPageDown,
    Action::ScrollToTop,
    Action::ScrollToBottom,
    Action::ShowPanel(Panel::Files),
    Action::ToggleSidebar,
    Action::ToggleIgnoredFiles,
    Action::CollapseFolders,
    Action::ShowPanel(Panel::Agents),
    Action::ShowPanel(Panel::Monitor),
    Action::ShowPanel(Panel::Ssh),
    Action::ConnectSshHost,
    Action::EditSshConfig,
    Action::InstallServerIntegration,
    Action::UninstallServerIntegration,
    Action::SelectTheme,
    Action::NewTheme,
    Action::OpenThemesFolder,
    Action::OpenSettings,
    Action::OpenSettingsFile,
    Action::ToggleMarkdownSource,
    Action::ToggleWordWrap,
    Action::FindInDocument,
    Action::ReplaceInDocument,
    Action::ReloadDocument,
    Action::OpenDocumentExternally,
    Action::ToggleInputTarget,
    Action::SummonMascot,
    Action::Quit,
];
