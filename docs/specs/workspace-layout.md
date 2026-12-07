# Spec: Workspace — tabs, splits, sidebar and palette

- **Status:** In progress
- **Milestone:** M2 (sidebar in M4, done)
- **Crates:** `mao-ui`, `mao-app`
- **Related:** [file-tree](file-tree.md), [agents-panel](agents-panel.md), [system-monitor](system-monitor.md)

## Goal

Open several terminals (and documents) effortlessly, organize them in tabs and panes, and reach the side panels with one click or shortcut.

## Scope

- **Tabs**: create, close, reorder (drag), rename, duplicate (same cwd), activity/bell indicator.
  Reordering: press a tab and move ≥ 6 px; the tab lifts (drawn on the top layer with a soft shadow) and follows the pointer, clamped to the tab strip. It swaps with a neighbor once its leading edge passes that neighbor's middle (`workspace::drag_step`; stable by construction, no swapping back and forth). The neighbor slides to its new slot and, on release, the dragged tab glides into its slot (`tabslide`: ~150 ms ease-out, frames requested only while something moves; idle stays at 0% CPU).
- **Splits**: binary tree per tab; split right/down, resize by dragging, close, temporarily maximize a pane.
- **Panes**: `Terminal` or `Document`. A new pane inherits the cwd of the focused pane.
- **Panel buttons** in the tab bar: small rounded Files, Agents, Monitor, Settings buttons at the right end, before the window buttons (with badges: number of agents, system alerts). By default the sidebar runs the full height on the left (top of the window to the status bar, its title level with the tabs; its top strip drags the window); the tab bar starts at its right edge. With `[sidebar] position = "right"` (also in Settings) it sits on the right under a full-width tab bar. Panel and window buttons are right-aligned, so they never move.
- **Sidebar**: shows the active panel, resizable by dragging its inner edge (width measured from the window edge it is attached to, so it follows the pointer), collapsible; remembers its width.
- **Status bar**: cwd, git branch, compact CPU/RAM, agent count.
- **Command palette**: fuzzy search over all registered actions + their shortcuts.
- Restore layout (tabs, splits, cwd) on reopen — optional, configurable.

## Out of scope

- Multiple synchronized windows, dragging tabs between windows (Future).
- Custom title bar (M7).

## Behavior

| Action | Shortcut |
|---|---|
| New tab | `Ctrl+Shift+T` |
| Close pane/tab | `Ctrl+Shift+W` |
| Next / previous tab | `Ctrl+Tab` / `Ctrl+Shift+Tab` |
| Go to tab N | `Alt+1…9` |
| Split right / down | `Ctrl+Shift+D` / `Ctrl+Shift+E` |
| Move focus between panes | `Alt+Arrows` |
| Maximize pane | `Ctrl+Shift+Enter` |
| Command palette | `Ctrl+Shift+P` |
| Toggle sidebar | `Ctrl+Shift+B` |
| Files / Agents / Monitor / SSH panel | `Ctrl+Shift+1` / `2` / `3` / `4` |

## Technical design

```rust
enum PaneKind { Terminal(SessionId), Document(DocId) }
enum SplitNode { Leaf(PaneId), Split { dir: Axis, ratio: f32, a: Box<SplitNode>, b: Box<SplitNode> } }
struct Tab { title: String, root: SplitNode, focused: PaneId }
struct Workspace { tabs: Vec<Tab>, active: usize, sidebar: SidebarState }
```

- **Action registry**: each action (`Action::NewTab`, `Action::SplitRight`…) has an id, name and default shortcut. The palette, keybindings and menus all use the same registry.
- Chrome layout via `taffy`; each pane's interior is drawn by its owner.
- Non-visible panes (other tabs) keep processing their PTY but are not rendered.

## Performance

- Switching tabs < 1 frame.
- 20 open tabs at idle: ~0% CPU.

## Acceptance criteria

- [ ] Every action in the table works via shortcut and from the palette.
- [ ] Resizing a split resizes the PTYs on both sides.
- [ ] Closing the last pane of a tab closes the tab; the last tab closes the window (configurable).
- [ ] A new pane inherits cwd when shell integration is active.
- [x] Dragging a tab left/right reorders the tabs live (after 6 px; a plain click only activates); the active tab stays the same tab; tabs never swap back and forth under the pointer (unit tests on the step rule; dragged live on Linux, Hyprland/Wayland).
- [ ] While dragged, the tab follows the pointer; neighbors slide into place and the tab glides into its slot on release; no frames are drawn once the motion ends (unit tests on the slide curve).

## Open questions

- Tab bar on top or vertical (side)?
- Session restore enabled by default?
