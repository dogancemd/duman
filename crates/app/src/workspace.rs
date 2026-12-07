//! The window's root view: tabs (in a strip on top or a sidebar on the
//! left), each split into one or more panes that each own a terminal (one
//! shell session), and the settings page. Only the active tab is rendered;
//! the others keep running in the background.

use std::cell::Cell;
use std::rc::Rc;

use crate::element::rgb_to_hsla;
use crate::keybindings::Action;
use crate::panes::{Axis, Direction, Divider, Node, PaneId};
use crate::profiles::Profile;
#[cfg(test)]
use crate::profiles::Shell;
use crate::settings::{
    DEFAULT_SIDEBAR_WIDTH, NewTabDirectory, Settings, TabLayout, TextCursorStyle,
    clamp_sidebar_width,
};
use crate::settings_view::{SettingsEvent, SettingsView};
use crate::theme;
use crate::view::{TerminalView, TerminalViewEvent};
use crate::wallpaper::{self, Slot, Wallpaper, slot_for};

/// Wallpapers drawn by single panes (when a tab's panes differ).
type PaneWallpapers = std::collections::HashMap<PaneId, std::sync::Arc<gpui::RenderImage>>;
use gpui::{
    AnyElement, AnyView, App, Bounds, ClickEvent, Context, CursorStyle, Div, ElementId, Entity,
    Hsla, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, Point, Render, ScrollWheelEvent, SharedString, Stateful, Subscription, Window,
    anchored, canvas, div, prelude::*, px, relative,
};

const TAB_BAR_HEIGHT: f32 = 34.;
const TAB_MIN_WIDTH: f32 = 90.;
const TAB_MAX_WIDTH: f32 = 220.;
/// Terminal width kept free when the sidebar is dragged wide.
const MIN_CONTENT_WIDTH: f32 = 200.;
const RESIZE_HANDLE_WIDTH: f32 = 6.;
const SIDEBAR_ROW_HEIGHT: f32 = 30.;
/// Width of the collapsed sidebar (Ctrl+B): one numbered button per tab.
const RAIL_WIDTH: f32 = 44.;
const RAIL_BUTTON_SIZE: f32 = 32.;
const GEAR: &str = "\u{2699}";
/// Split panes keep at least this much room when a divider is dragged.
const MIN_PANE_SIZE: f32 = 80.;
/// Grab area around a split divider (the line itself is 1 px).
const DIVIDER_GRAB: f32 = 7.;
/// Keyboard resize step, as a share of the tab.
const RESIZE_STEP: f32 = 0.05;
/// Unfocused split panes are dimmed towards the background this much.
const INACTIVE_PANE_DIM: f32 = 0.35;

/// Window shortcuts, handled before the terminal sees the key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    NewTab,
    /// Pick the new tab's shell from a menu.
    NewTabMenu,
    /// Close the focused pane (the tab with its last pane).
    ClosePane,
    Next,
    Prev,
    /// 0-based index; `usize::MAX` = last tab.
    Select(usize),
    ToggleSettings,
    /// Block cursor <-> line cursor.
    ToggleCursorStyle,
    /// Vertical layout only; otherwise the key goes to the shell.
    ToggleSidebar,
    /// Split the focused pane; the new pane goes on that side.
    Split(Direction),
    FocusPane(Direction),
    ResizePane(Direction),
    /// Show the focused pane alone and back. Only with several panes;
    /// otherwise the key goes to the shell.
    ToggleZoom,
}

/// A split divider is being dragged.
#[derive(Clone, Debug)]
struct SplitDrag {
    divider: Divider,
}

/// What a popup menu is for.
#[derive(Clone, Copy, Debug)]
enum MenuTarget {
    /// The right-click menu over a pane.
    Pane { pane: PaneId, has_selection: bool },
    /// The shells a new tab can run.
    NewTab,
}

/// An open popup menu.
#[derive(Clone, Copy, Debug)]
struct ContextMenu {
    target: MenuTarget,
    /// Window position of its top-left corner (the click).
    position: Point<Pixels>,
    /// Row picked with the arrow keys (new-tab menu).
    highlighted: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuAction {
    Copy,
    Paste,
    SelectAll,
    Split(Direction),
    ToggleZoom,
    ClosePane,
    /// Open a tab running the n-th profile.
    OpenProfile(usize),
}

impl MenuAction {
    /// The shortcut whose key the menu shows as a hint.
    fn shortcut(self) -> Option<Action> {
        Some(match self {
            MenuAction::Copy => Action::Copy,
            MenuAction::Paste => Action::Paste,
            MenuAction::SelectAll => Action::SelectAll,
            MenuAction::Split(Direction::Right) => Action::SplitRight,
            MenuAction::Split(Direction::Left) => Action::SplitLeft,
            MenuAction::Split(Direction::Down) => Action::SplitDown,
            MenuAction::Split(Direction::Up) => Action::SplitUp,
            MenuAction::ToggleZoom => Action::ToggleZoom,
            MenuAction::ClosePane => Action::ClosePane,
            MenuAction::OpenProfile(_) => return None,
        })
    }
}

/// A row as drawn: label, action, enabled, key hint; `None` is a separator.
type MenuRow = Option<(SharedString, MenuAction, bool, Option<SharedString>)>;

/// A menu row; `None` is a separator.
type MenuItem = Option<(&'static str, MenuAction, bool)>;

/// The menu's rows: label, action, enabled.
fn menu_items(has_selection: bool, split: bool, zoomed: bool) -> Vec<MenuItem> {
    let mut items = vec![
        Some(("Copy", MenuAction::Copy, has_selection)),
        Some(("Paste", MenuAction::Paste, true)),
        Some(("Select all", MenuAction::SelectAll, true)),
        None,
        Some((
            "Split pane right",
            MenuAction::Split(Direction::Right),
            true,
        )),
        Some(("Split pane left", MenuAction::Split(Direction::Left), true)),
        Some(("Split pane down", MenuAction::Split(Direction::Down), true)),
        Some(("Split pane up", MenuAction::Split(Direction::Up), true)),
    ];
    if split {
        items.push(None);
        items.push(Some((
            if zoomed {
                "Restore panes"
            } else {
                "Maximize pane"
            },
            MenuAction::ToggleZoom,
            true,
        )));
    }
    items.push(None);
    items.push(Some((
        if split { "Close pane" } else { "Close tab" },
        MenuAction::ClosePane,
        true,
    )));
    items
}

/// The new-tab menu: one row per profile, the default one marked, with the
/// digit that opens it while the menu is up.
fn profile_rows(profiles: &[Profile], default_id: &str) -> Vec<MenuRow> {
    profiles
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let label: SharedString = if p.id == default_id {
                format!("{} (default)", p.name).into()
            } else {
                p.name.clone().into()
            };
            let hint = (i < 9).then(|| SharedString::from(format!("{}", i + 1)));
            Some((label, MenuAction::OpenProfile(i), true, hint))
        })
        .collect()
}

/// The sidebar edge is being dragged.
#[derive(Clone, Copy, Debug)]
struct SidebarDrag {
    /// Pointer x minus sidebar width at the press.
    grab: Pixels,
    /// Live width; saved to the settings on release.
    width: f32,
}

/// The window command for a shortcut; `None` for the terminal's own
/// shortcuts (copy, paste, scrolling), which the focused pane handles.
fn command(action: Action) -> Option<Command> {
    use Direction::*;
    Some(match action {
        Action::ToggleSettings => Command::ToggleSettings,
        Action::ToggleCursorStyle => Command::ToggleCursorStyle,
        Action::NewTab => Command::NewTab,
        Action::NewTabMenu => Command::NewTabMenu,
        Action::ClosePane => Command::ClosePane,
        Action::NextTab => Command::Next,
        Action::PrevTab => Command::Prev,
        Action::SelectTab1 => Command::Select(0),
        Action::SelectTab2 => Command::Select(1),
        Action::SelectTab3 => Command::Select(2),
        Action::SelectTab4 => Command::Select(3),
        Action::SelectTab5 => Command::Select(4),
        Action::SelectTab6 => Command::Select(5),
        Action::SelectTab7 => Command::Select(6),
        Action::SelectTab8 => Command::Select(7),
        Action::SelectLastTab => Command::Select(usize::MAX),
        Action::ToggleSidebar => Command::ToggleSidebar,
        Action::SplitRight => Command::Split(Right),
        Action::SplitDown => Command::Split(Down),
        Action::SplitLeft => Command::Split(Left),
        Action::SplitUp => Command::Split(Up),
        Action::ToggleZoom => Command::ToggleZoom,
        Action::FocusPaneLeft => Command::FocusPane(Left),
        Action::FocusPaneRight => Command::FocusPane(Right),
        Action::FocusPaneUp => Command::FocusPane(Up),
        Action::FocusPaneDown => Command::FocusPane(Down),
        Action::ResizePaneLeft => Command::ResizePane(Left),
        Action::ResizePaneRight => Command::ResizePane(Right),
        Action::ResizePaneUp => Command::ResizePane(Up),
        Action::ResizePaneDown => Command::ResizePane(Down),
        Action::Copy
        | Action::Paste
        | Action::SelectAll
        | Action::ScrollPageUp
        | Action::ScrollPageDown
        | Action::ScrollLineUp
        | Action::ScrollLineDown => return None,
    })
}

struct Pane {
    id: PaneId,
    view: Entity<TerminalView>,
    _subscriptions: [Subscription; 2],
}

struct Tab {
    panes: Vec<Pane>,
    layout: Node,
    focused: PaneId,
    /// Pane shown alone (Ctrl+Shift+Enter).
    zoomed: Option<PaneId>,
}

impl Tab {
    fn pane(&self, id: PaneId) -> Option<&Pane> {
        self.panes.iter().find(|p| p.id == id)
    }

    fn focused_view(&self) -> Option<&Entity<TerminalView>> {
        self.pane(self.focused).map(|p| &p.view)
    }
}

struct SettingsPage {
    view: Entity<SettingsView>,
    _subscription: Subscription,
}

pub struct Workspace {
    tabs: Vec<Tab>,
    active: usize,
    next_pane: PaneId,
    /// Open settings page; shown in place of the active terminal.
    settings: Option<SettingsPage>,
    sidebar_drag: Option<SidebarDrag>,
    split_drag: Option<SplitDrag>,
    /// Open right-click menu.
    context_menu: Option<ContextMenu>,
    /// Where the last frame drew the active tab's panes (divider drags).
    pane_area: Rc<Cell<Option<Bounds<Pixels>>>>,
    _observe_settings: Subscription,
}

impl Workspace {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            tabs: Vec::new(),
            active: 0,
            next_pane: 0,
            settings: None,
            sidebar_drag: None,
            split_drag: None,
            context_menu: None,
            pane_area: Rc::default(),
            _observe_settings: cx.observe_global::<Settings>(|_, cx| cx.notify()),
        };
        this.open_tab(window, cx);
        this
    }

    fn active_view(&self) -> Option<&Entity<TerminalView>> {
        self.tabs.get(self.active).and_then(Tab::focused_view)
    }

    /// Where a new tab or pane starts: the focused terminal's directory or
    /// home, per the settings.
    fn new_terminal_cwd(&self, cx: &Context<Self>) -> Option<std::path::PathBuf> {
        match Settings::get(cx).new_tab_directory {
            NewTabDirectory::Current => self
                .active_view()
                .and_then(|v| v.read(cx).cwd().map(ToOwned::to_owned)),
            // The PTY starts in the home directory by default.
            NewTabDirectory::Home => None,
        }
    }

    fn new_pane(&mut self, profile: Profile, window: &mut Window, cx: &mut Context<Self>) -> Pane {
        let cwd = self.new_terminal_cwd(cx);
        let id = self.next_pane;
        self.next_pane += 1;
        let view = cx.new(|cx| TerminalView::new(profile, cwd, window, cx));
        let events = cx.subscribe_in(&view, window, Self::on_terminal_event);
        // Clicking a pane focuses its terminal; follow it.
        let handle = view.read(cx).focus_handle_ref().clone();
        let focus = cx.on_focus(&handle, window, move |this, window, cx| {
            this.pane_focused(id, window, cx)
        });
        Pane {
            id,
            view,
            _subscriptions: [events, focus],
        }
    }

    /// Open a tab running the default profile after the active one.
    fn open_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let profile = Settings::get(cx).default_profile();
        self.open_tab_with(profile, window, cx);
    }

    /// Open a tab running `profile` after the active one.
    fn open_tab_with(&mut self, profile: Profile, window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.new_pane(profile, window, cx);
        let index = if self.tabs.is_empty() {
            0
        } else {
            self.active + 1
        };
        self.tabs.insert(
            index,
            Tab {
                layout: Node::Leaf(pane.id),
                focused: pane.id,
                zoomed: None,
                panes: vec![pane],
            },
        );
        self.activate(index, window, cx);
    }

    /// Show tab `index` (closing the settings page) and focus its pane.
    fn activate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.tabs.get(index).and_then(Tab::focused_view) else {
            return;
        };
        let view = view.read(cx);
        window.focus(view.focus_handle_ref());
        self.active = index;
        self.settings = None;
        self.context_menu = None;
        cx.notify();
    }

    fn close_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index >= self.tabs.len() {
            return;
        }
        let tab = self.tabs.remove(index);
        for pane in &tab.panes {
            pane.view.update(cx, |v, _| v.close());
        }
        if self.tabs.is_empty() {
            cx.quit();
            return;
        }
        // Closing the active tab selects its right neighbour (or the new
        // last tab); closing one to its left keeps the same tab active.
        let next = if index < self.active || self.active >= self.tabs.len() {
            self.active.saturating_sub(1)
        } else {
            self.active
        };
        if self.settings.is_some() {
            // A shell exiting in the background does not close the page.
            self.active = next;
            cx.notify();
        } else {
            self.activate(next, window, cx);
        }
    }

    /// Split the active tab's focused pane and focus the new one.
    fn split(&mut self, side: Direction, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.is_some() || self.active >= self.tabs.len() {
            return;
        }
        // A split runs the same shell as the pane it splits.
        let profile = match self.active_view() {
            // As the profile is now (it may have been edited since).
            Some(view) => {
                let started = view.read(cx).profile();
                Settings::get(cx)
                    .profile(&started.id)
                    .unwrap_or(started)
                    .clone()
            }
            None => Settings::get(cx).default_profile(),
        };
        let pane = self.new_pane(profile, window, cx);
        let tab = &mut self.tabs[self.active];
        if !tab.layout.split(tab.focused, pane.id, side) {
            return;
        }
        tab.focused = pane.id;
        tab.zoomed = None;
        self.split_drag = None;
        tab.panes.push(pane);
        self.activate(self.active, window, cx);
    }

    /// Close one pane; the tab closes with its last pane.
    fn close_pane(
        &mut self,
        tab_index: usize,
        id: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tabs.get_mut(tab_index) else {
            return;
        };
        if tab.layout.is_leaf() {
            self.close_tab(tab_index, window, cx);
            return;
        }
        let Some(next) = tab.layout.remove(id) else {
            return;
        };
        if let Some(i) = tab.panes.iter().position(|p| p.id == id) {
            let pane = tab.panes.remove(i);
            pane.view.update(cx, |v, _| v.close());
        }
        self.context_menu = None;
        self.split_drag = None;
        if tab.zoomed == Some(id) {
            tab.zoomed = None;
        }
        if tab.focused == id {
            tab.focused = next;
        }
        if tab_index == self.active && self.settings.is_none() {
            self.activate(self.active, window, cx);
        } else {
            cx.notify();
        }
    }

    /// A pane's terminal got focus (click or keyboard navigation).
    fn pane_focused(&mut self, id: PaneId, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.pane(id).is_some()) else {
            return;
        };
        tab.focused = id;
        cx.notify();
    }

    fn focus_pane(&mut self, dir: Direction, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        if let Some(next) = tab.layout.neighbor(tab.focused, dir) {
            tab.focused = next;
            tab.zoomed = None;
            self.activate(self.active, window, cx);
        }
    }

    fn resize_pane(&mut self, dir: Direction, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.get_mut(self.active)
            && tab.zoomed.is_none()
            && tab.layout.resize(tab.focused, dir, RESIZE_STEP)
        {
            cx.notify();
        }
    }

    fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.context_menu = None;
        if self.settings.is_none() {
            let view = cx.new(|cx| SettingsView::new(window, cx));
            let subscription = cx.subscribe_in(
                &view,
                window,
                |this, _, event: &SettingsEvent, window, cx| match event {
                    SettingsEvent::Close => this.close_settings(window, cx),
                },
            );
            self.settings = Some(SettingsPage {
                view,
                _subscription: subscription,
            });
        }
        if let Some(page) = &self.settings {
            window.focus(page.view.read(cx).focus_handle_ref());
        }
        cx.notify();
    }

    fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.activate(self.active, window, cx);
    }

    fn on_terminal_event(
        &mut self,
        view: &Entity<TerminalView>,
        event: &TerminalViewEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((index, id)) = self
            .tabs
            .iter()
            .enumerate()
            .find_map(|(i, t)| t.panes.iter().find(|p| &p.view == view).map(|p| (i, p.id)))
        else {
            return;
        };
        match event {
            TerminalViewEvent::TitleChanged => {
                // Only tab labels follow the shell; the window title stays
                // "duman".
                cx.notify();
            }
            TerminalViewEvent::Exited => self.close_pane(index, id, window, cx),
            TerminalViewEvent::ContextMenu(position) => {
                self.split_drag = None;
                self.context_menu = Some(ContextMenu {
                    target: MenuTarget::Pane {
                        pane: id,
                        has_selection: view.read(cx).has_selection(),
                    },
                    position: *position,
                    highlighted: None,
                });
                cx.notify();
            }
        }
    }

    fn run_menu_action(&mut self, action: MenuAction, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.context_menu.take() else {
            return;
        };
        cx.notify();
        if let MenuAction::OpenProfile(i) = action {
            if let Some(profile) = Settings::get(cx).all_profiles().get(i).cloned() {
                self.open_tab_with(profile, window, cx);
            }
            return;
        }
        let MenuTarget::Pane { pane, .. } = menu.target else {
            return;
        };
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        let Some(view) = tab.pane(pane).map(|p| p.view.clone()) else {
            return;
        };
        // The right-click focused this pane; act on it even if focus moved.
        tab.focused = pane;
        match action {
            MenuAction::Copy => view.update(cx, |v, cx| v.copy(cx)),
            MenuAction::Paste => view.update(cx, |v, cx| v.paste_clipboard(window, cx)),
            MenuAction::SelectAll => view.update(cx, |v, _| v.select_all()),
            MenuAction::Split(side) => return self.split(side, window, cx),
            MenuAction::ToggleZoom => return self.run(Command::ToggleZoom, window, cx),
            MenuAction::ClosePane => return self.close_pane(self.active, pane, window, cx),
            MenuAction::OpenProfile(_) => unreachable!("handled above"),
        }
        self.activate(self.active, window, cx);
    }

    fn run(&mut self, cmd: Command, window: &mut Window, cx: &mut Context<Self>) {
        let n = self.tabs.len();
        match cmd {
            Command::NewTab => self.open_tab(window, cx),
            Command::NewTabMenu => {
                // From the keyboard: at the top-left of the terminal area,
                // first row highlighted.
                let at = self
                    .pane_area
                    .get()
                    .map_or(Point::new(px(8.), px(8.)), |b| {
                        b.origin + Point::new(px(8.), px(8.))
                    });
                self.open_profile_menu(at, Some(0), cx)
            }
            Command::ClosePane if self.settings.is_some() => self.close_settings(window, cx),
            Command::ClosePane => {
                if let Some(tab) = self.tabs.get(self.active) {
                    self.close_pane(self.active, tab.focused, window, cx)
                }
            }
            Command::Next => self.activate((self.active + 1) % n, window, cx),
            Command::Prev => self.activate((self.active + n - 1) % n, window, cx),
            Command::Select(i) => self.activate(i.min(n - 1), window, cx),
            Command::ToggleSidebar => {
                Settings::update(cx, |s| s.sidebar_visible = !s.sidebar_visible)
            }
            Command::ToggleSettings if self.settings.is_some() => self.close_settings(window, cx),
            Command::ToggleSettings => self.open_settings(window, cx),
            Command::ToggleCursorStyle => {
                // The focused terminal's profile if it has its own cursor,
                // else the default for all.
                let id = self.active_view().map(|v| v.read(cx).profile().id.clone());
                Settings::update(cx, |s| {
                    let own = id.as_deref().and_then(|id| {
                        s.profile(id)?.appearance.cursor_style?;
                        s.profile_mut(id)
                    });
                    match own {
                        Some(p) => {
                            p.appearance.cursor_style =
                                p.appearance.cursor_style.map(TextCursorStyle::toggled)
                        }
                        None => s.appearance.cursor_style = s.appearance.cursor_style.toggled(),
                    }
                })
            }
            Command::Split(side) => self.split(side, window, cx),
            Command::FocusPane(dir) => self.focus_pane(dir, window, cx),
            Command::ResizePane(dir) => self.resize_pane(dir, cx),
            Command::ToggleZoom => {
                if let Some(tab) = self.tabs.get_mut(self.active) {
                    tab.zoomed = match tab.zoomed {
                        Some(_) => None,
                        None => Some(tab.focused),
                    };
                    cx.notify();
                }
            }
        }
    }

    /// Capture phase: runs before the focused terminal's key handler.
    fn on_key_capture(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let k = &event.keystroke;
        if self.profile_menu_key(event, window, cx) {
            cx.stop_propagation();
            window.prevent_default();
            return;
        }
        // Any other key closes the menu; Escape does nothing else.
        if self.context_menu.take().is_some() {
            cx.notify();
            if k.key == "escape" {
                cx.stop_propagation();
                return;
            }
        }
        // The settings page is recording a new shortcut; it gets every key.
        if self
            .settings
            .as_ref()
            .is_some_and(|page| page.view.read(cx).is_recording())
        {
            return;
        }
        let Some(cmd) = Settings::get(cx)
            .keybindings
            .lookup_keystroke(k)
            .and_then(command)
        else {
            return;
        };
        let split = self
            .tabs
            .get(self.active)
            .is_some_and(|t| !t.layout.is_leaf());
        // These keys are the shell's (readline, tmux prefix, the editor's
        // newline) unless there is something for them to do.
        let shell_key = match cmd {
            Command::ToggleSidebar => Settings::get(cx).tab_layout != TabLayout::Vertical,
            Command::ToggleZoom | Command::FocusPane(_) | Command::ResizePane(_) => {
                !split || self.settings.is_some()
            }
            _ => false,
        };
        if shell_key {
            return;
        }
        cx.stop_propagation();
        window.prevent_default();
        // Holding a shortcut should not open or close a tab per key repeat.
        let repeats = matches!(
            cmd,
            Command::Next | Command::Prev | Command::FocusPane(_) | Command::ResizePane(_)
        );
        if event.is_held && !repeats {
            return;
        }
        self.run(cmd, window, cx);
    }

    /// The `×` on a tab. Pressing it must not also activate the tab.
    fn close_button(&self, i: usize, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id(("close", i))
            .flex_shrink_0()
            .w(px(20.))
            .h(px(20.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_sm()
            .text_color(theme::text_muted())
            .hover(|s| s.bg(theme::pressed()).text_color(theme::accent_text()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.close_tab(i, window, cx)
                }),
            )
            .child("×")
    }

    /// A tab: click to show it, middle-click to close it.
    fn tab_item(&self, i: usize, cx: &mut Context<Self>) -> Stateful<Div> {
        let label = self.tabs[i]
            .focused_view()
            .map(|v| v.read(cx).label())
            .unwrap_or_default();
        div()
            .id(("tab", i))
            .flex()
            .items_center()
            .gap_1()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                    this.activate(i, window, cx)
                }),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                    this.close_tab(i, window, cx)
                }),
            )
            .child(div().flex_1().min_w_0().truncate().child(label))
            .child(self.close_button(i, cx))
    }

    fn icon_button(
        &self,
        id: &'static str,
        icon: &'static str,
        selected: bool,
        on_press: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .text_color(if selected {
                theme::text()
            } else {
                theme::text_muted()
            })
            .when(selected, |d| d.bg(theme::pressed()))
            .hover(|s| s.bg(theme::hover()).text_color(theme::text()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, window, cx| on_press(this, window, cx)),
            )
            .child(icon)
    }

    /// The `▾` beside a new-tab button: opens the menu of shells.
    fn profile_menu_button(&self, id: &'static str, cx: &mut Context<Self>) -> Stateful<Div> {
        let open = matches!(
            self.context_menu,
            Some(ContextMenu {
                target: MenuTarget::NewTab,
                ..
            })
        );
        let tip: SharedString = match Settings::get(cx).keybindings.label(Action::NewTabMenu) {
            Some(key) => format!("New tab with another shell ({key})").into(),
            None => "New tab with another shell".into(),
        };
        div()
            .id(id)
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .font_family(theme::SYMBOL_FONT)
            .text_size(px(10.))
            .text_color(if open {
                theme::text()
            } else {
                theme::text_muted()
            })
            .when(open, |d| d.bg(theme::pressed()))
            .hover(|s| s.bg(theme::hover()).text_color(theme::text()))
            .tooltip(move |_, cx| Tooltip::view(tip.clone(), cx))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, _, cx| this.profile_menu_from_click(e, cx)),
            )
            .child("\u{25BE}")
    }

    fn settings_button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        self.icon_button(
            "settings",
            GEAR,
            self.settings.is_some(),
            |this, window, cx| this.run(Command::ToggleSettings, window, cx),
            cx,
        )
        .font_family(theme::SYMBOL_FONT)
    }

    fn render_tab_strip(&self, terminal_bg: Hsla, cx: &mut Context<Self>) -> Div {
        let showing_tab = self.settings.is_none();
        let tabs: Vec<_> = (0..self.tabs.len())
            .map(|i| {
                let active = i == self.active;
                self.tab_item(i, cx)
                    .h_full()
                    .min_w(px(TAB_MIN_WIDTH))
                    .max_w(px(TAB_MAX_WIDTH))
                    .flex_shrink()
                    .pl_3()
                    .pr_1()
                    .border_r_1()
                    .border_color(theme::border())
                    .when(active && showing_tab, |d| {
                        d.bg(terminal_bg).text_color(theme::text_on(terminal_bg))
                    })
                    .when(active && !showing_tab, |d| d.text_color(theme::text()))
                    .when(!active, |d| {
                        d.text_color(theme::text_muted())
                            .hover(|s| s.bg(theme::hover()))
                    })
            })
            .collect();
        let new_tab = self
            .icon_button(
                "new-tab",
                "+",
                false,
                |this, w, cx| this.open_tab(w, cx),
                cx,
            )
            .w(px(TAB_BAR_HEIGHT))
            .h_full()
            .text_size(px(16.))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, e: &MouseDownEvent, _, cx| this.profile_menu_from_click(e, cx)),
            );
        let new_tab_menu = self
            .profile_menu_button("new-tab-menu", cx)
            .w(px(20.))
            .h_full();
        div()
            .flex()
            .flex_shrink_0()
            .h(px(TAB_BAR_HEIGHT))
            .w_full()
            .bg(theme::chrome_bg())
            .border_b_1()
            .border_color(theme::border())
            .child(
                div()
                    .flex()
                    .h_full()
                    .min_w_0()
                    .overflow_hidden()
                    .children(tabs),
            )
            .child(new_tab)
            .child(new_tab_menu)
            .child(div().flex_1())
            .child(self.settings_button(cx).w(px(TAB_BAR_HEIGHT)).h_full())
    }

    fn render_sidebar(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let showing_tab = self.settings.is_none();
        let tabs: Vec<_> = (0..self.tabs.len())
            .map(|i| {
                let active = i == self.active;
                self.tab_item(i, cx)
                    .h(px(SIDEBAR_ROW_HEIGHT))
                    .flex_shrink_0()
                    .pl_3()
                    .pr_1()
                    .rounded_md()
                    .border_l_2()
                    .when(active, |d| {
                        d.bg(theme::pressed())
                            .text_color(theme::text())
                            .border_color(if showing_tab {
                                theme::accent()
                            } else {
                                theme::pressed()
                            })
                    })
                    .when(!active, |d| {
                        d.border_color(theme::chrome_bg())
                            .text_color(theme::text_muted())
                            .hover(|s| s.bg(theme::hover()))
                    })
            })
            .collect();
        let footer_row =
            |id, icon, label: &'static str, selected, on_press, cx: &mut Context<Self>| {
                self.icon_button(id, "", selected, on_press, cx)
                    .justify_start()
                    .gap_2()
                    .h(px(SIDEBAR_ROW_HEIGHT))
                    .px_3()
                    .rounded_md()
                    .child(
                        div()
                            .w(px(14.))
                            .flex()
                            .justify_center()
                            .font_family(theme::SYMBOL_FONT)
                            .child(icon),
                    )
                    .child(label)
            };
        let new_tab = footer_row(
            "new-tab",
            "+",
            "New tab",
            false,
            Box::new(|this: &mut Self, w: &mut Window, cx: &mut Context<Self>| this.open_tab(w, cx))
                as Box<dyn Fn(&mut Self, &mut Window, &mut Context<Self>)>,
            cx,
        )
        .pr_1()
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(|this, e: &MouseDownEvent, _, cx| this.profile_menu_from_click(e, cx)),
        )
        .child(div().flex_1())
        .child(
            self.profile_menu_button("sidebar-new-tab-menu", cx)
                .w(px(22.))
                .h(px(22.))
                .rounded_sm(),
        );
        let settings = footer_row(
            "settings",
            GEAR,
            "Settings",
            self.settings.is_some(),
            Box::new(|this: &mut Self, w: &mut Window, cx: &mut Context<Self>| {
                this.run(Command::ToggleSettings, w, cx)
            }),
            cx,
        );
        // Same place as the rail's `»`, so the toggle does not move.
        let collapse_tip: SharedString =
            match Settings::get(cx).keybindings.label(Action::ToggleSidebar) {
                Some(key) => format!("Collapse sidebar ({key})").into(),
                None => "Collapse sidebar".into(),
            };
        let collapse = footer_row(
            "sidebar-collapse",
            "\u{00AB}",
            "Collapse",
            false,
            Box::new(|this: &mut Self, w: &mut Window, cx: &mut Context<Self>| {
                this.run(Command::ToggleSidebar, w, cx)
            }),
            cx,
        )
        .tooltip(move |_, cx| Tooltip::view(collapse_tip.clone(), cx));
        // Drag the right edge to resize; double-click it to reset.
        let dragging = self.sidebar_drag.is_some();
        let handle = div()
            .id("sidebar-resize")
            .absolute()
            .top_0()
            .bottom_0()
            .right_0()
            .w(px(RESIZE_HANDLE_WIDTH))
            .cursor(CursorStyle::ResizeLeftRight)
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right_0()
                    .w(px(2.))
                    .when(dragging, |d| d.bg(theme::accent())),
            )
            .hover(|s| s.bg(theme::accent().opacity(0.5)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if e.click_count >= 2 {
                        this.sidebar_drag = None;
                        Settings::update(cx, |s| s.sidebar_width = DEFAULT_SIDEBAR_WIDTH);
                        return;
                    }
                    this.sidebar_drag = Some(SidebarDrag {
                        grab: e.position.x - px(width),
                        width,
                    });
                    cx.notify();
                }),
            );
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .w(px(width))
            .h_full()
            .bg(theme::chrome_bg())
            .border_r_1()
            .border_color(theme::border())
            .child(
                div()
                    .id("tab-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .p_1()
                    .children(tabs),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .p_1()
                    .border_t_1()
                    .border_color(theme::border())
                    .child(new_tab)
                    .child(settings)
                    .child(collapse),
            )
            .child(handle)
    }

    /// The collapsed sidebar: each tab as a numbered button (the number
    /// Ctrl+1…9 selects it) with its name as a tooltip, the active one
    /// marked; new tab, settings and expand at the bottom.
    fn render_tab_rail(&self, cx: &mut Context<Self>) -> Div {
        let showing_tab = self.settings.is_none();
        let rail_button = |id: ElementId, label: SharedString, tip: SharedString| {
            div()
                .id(id)
                .flex_shrink_0()
                .size(px(RAIL_BUTTON_SIZE))
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .tooltip(move |_, cx| Tooltip::view(tip.clone(), cx))
                .child(label)
        };
        let tabs: Vec<_> = (0..self.tabs.len())
            .map(|i| {
                let active = i == self.active;
                let name = self.tabs[i]
                    .focused_view()
                    .map(|v| v.read(cx).label())
                    .unwrap_or_default();
                let number = if i < 9 {
                    format!("{}", i + 1)
                } else {
                    "·".into()
                };
                rail_button(("rail-tab", i).into(), number.into(), name.into())
                    .border_l_2()
                    .when(active, |d| {
                        d.bg(theme::pressed())
                            .text_color(theme::text())
                            .border_color(if showing_tab {
                                theme::accent()
                            } else {
                                theme::pressed()
                            })
                    })
                    .when(!active, |d| {
                        d.border_color(theme::chrome_bg())
                            .text_color(theme::text_muted())
                            .hover(|s| s.bg(theme::hover()).text_color(theme::text()))
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                            this.activate(i, window, cx)
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                            this.close_tab(i, window, cx)
                        }),
                    )
            })
            .collect();
        // Tooltips name the current shortcut (key bindings are configurable).
        let keys = &Settings::get(cx).keybindings;
        let tip = |text: &str, action: Action| match keys.label(action) {
            Some(key) => format!("{text} ({key})"),
            None => text.to_owned(),
        };
        let expand_tip = tip("Show tabs", Action::ToggleSidebar);
        let new_tab_tip = tip("New tab", Action::NewTab) + ", right-click for another shell";
        let settings_tip = tip("Settings", Action::ToggleSettings);
        let tool = |id: &'static str, icon: &'static str, tip: String, selected: bool| {
            rail_button(id.into(), icon.into(), tip.into())
                .font_family(theme::SYMBOL_FONT)
                .text_color(if selected {
                    theme::text()
                } else {
                    theme::text_muted()
                })
                .when(selected, |d| d.bg(theme::pressed()))
                .hover(|s| s.bg(theme::hover()).text_color(theme::text()))
        };
        let expand = tool("rail-expand", "\u{00BB}", expand_tip, false).on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _: &MouseDownEvent, window, cx| {
                this.run(Command::ToggleSidebar, window, cx)
            }),
        );
        let new_tab = tool("rail-new-tab", "+", new_tab_tip, false)
            .text_size(px(16.))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| this.open_tab(window, cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, e: &MouseDownEvent, _, cx| this.profile_menu_from_click(e, cx)),
            );
        let settings = tool("rail-settings", GEAR, settings_tip, self.settings.is_some())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    this.run(Command::ToggleSettings, window, cx)
                }),
            );
        div()
            .flex()
            .flex_col()
            .items_center()
            .flex_shrink_0()
            .w(px(RAIL_WIDTH))
            .h_full()
            .bg(theme::chrome_bg())
            .border_r_1()
            .border_color(theme::border())
            .child(
                div()
                    .id("rail-tab-list")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_0p5()
                    .py_1()
                    .children(tabs),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_0p5()
                    .py_1()
                    .border_t_1()
                    .border_color(theme::border())
                    .child(new_tab)
                    .child(settings)
                    .child(expand),
            )
    }

    /// Sidebar width for this frame: the live drag, else the setting,
    /// leaving the terminal at least [`MIN_CONTENT_WIDTH`].
    fn sidebar_width(&self, window: &Window, cx: &Context<Self>) -> f32 {
        let width = self
            .sidebar_drag
            .map_or(Settings::get(cx).sidebar_width, |d| d.width);
        let room = f32::from(window.viewport_size().width) - MIN_CONTENT_WIDTH;
        width.min(room).max(0.)
    }

    /// Covers the window while the sidebar edge is dragged, so moves over
    /// the terminal (and the release anywhere) reach the drag.
    fn drag_overlay(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let finish = |this: &mut Self, cx: &mut Context<Self>| {
            if let Some(drag) = this.sidebar_drag.take() {
                Settings::update(cx, |s| s.sidebar_width = drag.width);
                cx.notify();
            }
        };
        div()
            .id("sidebar-drag-overlay")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .cursor(CursorStyle::ResizeLeftRight)
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                let Some(drag) = &mut this.sidebar_drag else {
                    return;
                };
                if !e.dragging() {
                    // The release happened where we could not see it.
                    let width = drag.width;
                    this.sidebar_drag = None;
                    Settings::update(cx, |s| s.sidebar_width = width);
                    cx.notify();
                    return;
                }
                let width = clamp_sidebar_width(f32::from(e.position.x - drag.grab));
                if width != drag.width {
                    drag.width = width;
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseUpEvent, _, cx| finish(this, cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseUpEvent, _, cx| finish(this, cx)),
            )
    }
}

/// Split panes.
impl Workspace {
    /// The active tab's panes. Panes that show the same wallpaper share
    /// one drawn behind all of them, so it spans the split; otherwise each
    /// pane draws its own.
    fn render_panes(&self, bg: Hsla, cx: &mut Context<Self>) -> Div {
        let area = self.pane_area.clone();
        let recorder = canvas(move |bounds, _, _| area.set(Some(bounds)), |_, _, _, _| {})
            .absolute()
            .size_full();
        let root = div().relative().flex().size_full().overflow_hidden();
        let Some(tab) = self.tabs.get(self.active) else {
            return root.child(recorder);
        };
        let zoomed = tab.zoomed.and_then(|id| tab.pane(id));
        let shown: Vec<&Pane> = match zoomed {
            Some(pane) => vec![pane],
            None => tab.panes.iter().collect(),
        };
        let settings = Settings::get(cx);
        let slots: Vec<(PaneId, Slot)> = shown
            .iter()
            .map(|p| (p.id, slot_for(settings, &p.view.read(cx).profile().id)))
            .collect();
        let shared = slots
            .first()
            .filter(|(_, first)| slots.iter().all(|(_, s)| s == first))
            .map(|(_, s)| s.clone());
        let own: PaneWallpapers = match &shared {
            Some(_) => PaneWallpapers::default(),
            None => slots
                .iter()
                .filter_map(|(id, slot)| Some((*id, Wallpaper::image(cx, slot)?)))
                .collect(),
        };
        let root = root
            .when_some(shared.and_then(|s| Wallpaper::image(cx, &s)), |d, image| {
                d.child(wallpaper::cover(image))
            })
            .child(recorder);
        if let Some(pane) = zoomed {
            return root.child(
                div()
                    .relative()
                    .size_full()
                    .when_some(own.get(&pane.id).cloned(), |d, image| {
                        d.child(wallpaper::cover(image))
                    })
                    .child(pane.view.clone()),
            );
        }
        let handles: Vec<_> = tab
            .layout
            .dividers()
            .into_iter()
            .enumerate()
            .map(|(i, d)| self.divider_handle(i, d, cx))
            .collect();
        root.child(self.render_node(tab, &tab.layout, bg, &own))
            .children(handles)
    }

    fn render_node(&self, tab: &Tab, node: &Node, bg: Hsla, own: &PaneWallpapers) -> AnyElement {
        match node {
            Node::Leaf(id) => {
                let Some(pane) = tab.pane(*id) else {
                    return div().size_full().into_any_element();
                };
                // Unfocused panes are dimmed towards the background.
                // The overlay has no listeners, so the pointer goes
                // through to the terminal.
                div()
                    .relative()
                    .size_full()
                    .when_some(own.get(id).cloned(), |d, image| {
                        d.child(wallpaper::cover(image))
                    })
                    .child(pane.view.clone())
                    .when(*id != tab.focused, |d| {
                        d.child(div().absolute().inset_0().bg(bg.opacity(INACTIVE_PANE_DIM)))
                    })
                    .into_any_element()
            }
            Node::Split {
                axis,
                ratio,
                first,
                second,
            } => {
                let row = *axis == Axis::Horizontal;
                // Flex shares split the room left beside the 1 px line.
                let part = |node: &Node, share: f32| {
                    let mut d = div()
                        .flex_basis(px(0.))
                        .min_w_0()
                        .min_h_0()
                        .overflow_hidden()
                        .when(row, |d| d.h_full())
                        .when(!row, |d| d.w_full())
                        .child(self.render_node(tab, node, bg, own));
                    d.style().flex_grow = Some(share);
                    d
                };
                let line = div()
                    .flex_shrink_0()
                    .bg(theme::border())
                    .when(row, |d| d.w(px(1.)).h_full())
                    .when(!row, |d| d.h(px(1.)).w_full());
                div()
                    .size_full()
                    .flex()
                    .when(row, |d| d.flex_row())
                    .when(!row, |d| d.flex_col())
                    .child(part(first, *ratio))
                    .child(line)
                    .child(part(second, 1. - *ratio))
                    .into_any_element()
            }
        }
    }

    /// Grab area over a divider: drag to resize, double-click to even out.
    fn divider_handle(&self, index: usize, d: Divider, cx: &mut Context<Self>) -> Stateful<Div> {
        let row = d.axis == Axis::Horizontal;
        let at = match d.axis {
            Axis::Horizontal => d.rect.x + d.rect.w * d.ratio,
            Axis::Vertical => d.rect.y + d.rect.h * d.ratio,
        };
        let dragging = self
            .split_drag
            .as_ref()
            .is_some_and(|s| s.divider.path == d.path);
        let grab = px(DIVIDER_GRAB);
        div()
            .id(("divider", index))
            .absolute()
            .occlude()
            .when(row, |e| {
                e.left(relative(at))
                    .top(relative(d.rect.y))
                    .h(relative(d.rect.h))
                    .w(grab)
                    .ml(-grab / 2.)
                    .cursor(CursorStyle::ResizeLeftRight)
            })
            .when(!row, |e| {
                e.top(relative(at))
                    .left(relative(d.rect.x))
                    .w(relative(d.rect.w))
                    .h(grab)
                    .mt(-grab / 2.)
                    .cursor(CursorStyle::ResizeUpDown)
            })
            .when(dragging, |e| e.bg(theme::accent().opacity(0.5)))
            .hover(|s| s.bg(theme::accent().opacity(0.5)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if e.click_count >= 2 {
                        this.split_drag = None;
                        if let Some(tab) = this.tabs.get_mut(this.active) {
                            tab.layout.set_ratio(&d.path, 0.5);
                        }
                    } else {
                        this.split_drag = Some(SplitDrag { divider: d.clone() });
                    }
                    cx.notify();
                }),
            )
    }

    /// Covers the window while a divider is dragged, so moves over the
    /// terminals (and the release anywhere) reach the drag.
    fn split_drag_overlay(&self, axis: Axis, cx: &mut Context<Self>) -> Stateful<Div> {
        let finish = |this: &mut Self, cx: &mut Context<Self>| {
            if this.split_drag.take().is_some() {
                cx.notify();
            }
        };
        div()
            .id("split-drag-overlay")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .cursor(match axis {
                Axis::Horizontal => CursorStyle::ResizeLeftRight,
                Axis::Vertical => CursorStyle::ResizeUpDown,
            })
            .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| {
                if !e.dragging() {
                    // The release happened where we could not see it.
                    finish(this, cx);
                    return;
                }
                let (Some(drag), Some(area)) = (&this.split_drag, this.pane_area.get()) else {
                    return;
                };
                let d = &drag.divider;
                let (start, len, pos) = match d.axis {
                    Axis::Horizontal => (
                        area.origin.x + area.size.width * d.rect.x,
                        area.size.width * d.rect.w,
                        e.position.x,
                    ),
                    Axis::Vertical => (
                        area.origin.y + area.size.height * d.rect.y,
                        area.size.height * d.rect.h,
                        e.position.y,
                    ),
                };
                let len = f32::from(len);
                if len <= 0. {
                    return;
                }
                let min = (MIN_PANE_SIZE / len).min(0.5);
                let ratio = (f32::from(pos - start) / len).clamp(min, 1. - min);
                let path = d.path.clone();
                if let Some(tab) = this.tabs.get_mut(this.active) {
                    tab.layout.set_ratio(&path, ratio);
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseUpEvent, _, cx| finish(this, cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseUpEvent, _, cx| finish(this, cx)),
            )
    }
}

/// Popup menus: the right-click menu over a pane and the new-tab menu.
impl Workspace {
    fn close_context_menu(&mut self, cx: &mut Context<Self>) {
        if self.context_menu.take().is_some() {
            cx.notify();
        }
    }

    /// The shells a new tab can run, with its top-left corner at `position`.
    fn open_profile_menu(
        &mut self,
        position: Point<Pixels>,
        highlighted: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        self.split_drag = None;
        self.context_menu = Some(ContextMenu {
            target: MenuTarget::NewTab,
            position,
            highlighted,
        });
        cx.notify();
    }

    /// A press on a new-tab button's menu part (or a right-click on it).
    fn profile_menu_from_click(&mut self, e: &MouseDownEvent, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if matches!(
            self.context_menu,
            Some(ContextMenu {
                target: MenuTarget::NewTab,
                ..
            })
        ) {
            // A second press on the button closes the menu.
            self.close_context_menu(cx);
        } else {
            self.open_profile_menu(e.position, None, cx);
        }
    }

    /// Keys while the new-tab menu is open: arrows move, Enter opens the
    /// highlighted shell, 1-9 open one directly, and the menu's own
    /// shortcut closes it (its key repeats do nothing). Returns whether
    /// the key was used.
    fn profile_menu_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let k = &event.keystroke;
        let Some(menu) = &mut self.context_menu else {
            return false;
        };
        if !matches!(menu.target, MenuTarget::NewTab) {
            return false;
        }
        if Settings::get(cx).keybindings.lookup_keystroke(k) == Some(Action::NewTabMenu) {
            if !event.is_held {
                self.close_context_menu(cx);
            }
            return true;
        }
        if k.modifiers.control || k.modifiers.alt || k.modifiers.platform {
            return false;
        }
        let count = Settings::get(cx).all_profiles().len();
        if count == 0 {
            return false;
        }
        let pick = match k.key.as_str() {
            "down" => {
                menu.highlighted = Some(menu.highlighted.map_or(0, |i| (i + 1) % count));
                None
            }
            "up" => {
                menu.highlighted = Some(
                    menu.highlighted
                        .map_or(count - 1, |i| (i + count - 1) % count),
                );
                None
            }
            "home" => {
                menu.highlighted = Some(0);
                None
            }
            "end" => {
                menu.highlighted = Some(count - 1);
                None
            }
            "enter" | "space" => Some(menu.highlighted.unwrap_or(0)),
            key => match key.parse::<usize>() {
                Ok(n @ 1..=9) if n <= count => Some(n - 1),
                _ => return false,
            },
        };
        match pick {
            Some(i) => self.run_menu_action(MenuAction::OpenProfile(i), window, cx),
            None => cx.notify(),
        }
        true
    }

    /// The menu's rows as drawn.
    fn menu_rows(&self, menu: &ContextMenu, cx: &App) -> Vec<MenuRow> {
        let settings = Settings::get(cx);
        let bindings = &settings.keybindings;
        match menu.target {
            MenuTarget::Pane { has_selection, .. } => {
                let (split, zoomed) = self.tabs.get(self.active).map_or((false, false), |t| {
                    (!t.layout.is_leaf(), t.zoomed.is_some())
                });
                menu_items(has_selection, split, zoomed)
                    .into_iter()
                    .map(|item| {
                        item.map(|(label, action, enabled)| {
                            let hint = action.shortcut().and_then(|a| bindings.label(a));
                            (label.into(), action, enabled, hint.map(Into::into))
                        })
                    })
                    .collect()
            }
            MenuTarget::NewTab => {
                profile_rows(settings.all_profiles(), &settings.default_profile().id)
            }
        }
    }

    /// The menu at the click, kept inside the window, over a layer that
    /// closes it on a press anywhere else.
    fn render_context_menu(&self, menu: ContextMenu, cx: &mut Context<Self>) -> Stateful<Div> {
        let rows: Vec<AnyElement> = self
            .menu_rows(&menu, cx)
            .into_iter()
            .enumerate()
            .map(|(i, item)| match item {
                None => div()
                    .mx_1()
                    .my_1()
                    .h(px(1.))
                    .bg(theme::border())
                    .into_any_element(),
                Some((label, action, enabled, hint)) => div()
                    .id(("menu-item", i))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_6()
                    .h(px(26.))
                    .px_3()
                    .rounded_sm()
                    .when(menu.highlighted == Some(i), |d| d.bg(theme::hover()))
                    .when(enabled, |d| {
                        d.text_color(theme::text())
                            .hover(|s| s.bg(theme::hover()))
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                this.run_menu_action(action, window, cx)
                            }))
                    })
                    .when(!enabled, |d| d.text_color(theme::text_muted().opacity(0.6)))
                    .child(label)
                    .children(hint.map(|h| {
                        div()
                            .text_color(theme::text_muted())
                            .when(!enabled, |d| d.opacity(0.6))
                            .child(h)
                    }))
                    .into_any_element(),
            })
            .collect();
        let panel = div()
            .id("context-menu")
            .occlude()
            .min_w(px(240.))
            .p_1()
            .flex()
            .flex_col()
            .bg(theme::surface())
            .border_1()
            .border_color(theme::border())
            .rounded_md()
            .shadow_lg()
            // Presses inside the menu do not close it.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .children(rows);
        let close = |button| {
            cx.listener(move |this: &mut Self, e: &MouseDownEvent, _, cx| {
                if e.button == button {
                    this.close_context_menu(cx)
                }
            })
        };
        div()
            .id("context-menu-overlay")
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(MouseButton::Left, close(MouseButton::Left))
            .on_mouse_down(MouseButton::Right, close(MouseButton::Right))
            .on_mouse_down(MouseButton::Middle, close(MouseButton::Middle))
            .on_scroll_wheel(
                cx.listener(|this, _: &ScrollWheelEvent, _, cx| this.close_context_menu(cx)),
            )
            .child(
                anchored()
                    .position(menu.position)
                    .snap_to_window_with_margin(px(8.))
                    .child(panel),
            )
    }
}

/// Hover text for the tab rail's buttons.
struct Tooltip(SharedString);

impl Tooltip {
    fn view(text: SharedString, cx: &mut App) -> AnyView {
        cx.new(|_| Self(text)).into()
    }
}

impl Render for Tooltip {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(theme::border())
            .bg(theme::surface())
            .text_size(px(12.))
            .text_color(theme::text())
            .child(self.0.clone())
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let terminal_bg = self
            .active_view()
            .and_then(|v| v.read(cx).snapshot.as_ref().map(|s| s.default_background))
            .map_or(gpui::black(), rgb_to_hsla);
        let content: AnyElement = match &self.settings {
            Some(page) => page.view.clone().into_any_element(),
            None => self.render_panes(terminal_bg, cx).into_any_element(),
        };
        let content = div().flex_1().min_w_0().min_h_0().child(content);
        let root = div()
            .relative()
            .size_full()
            .flex()
            .bg(terminal_bg)
            .text_size(px(12.))
            .capture_key_down(cx.listener(Self::on_key_capture));
        let settings = Settings::get(cx);
        let root = match settings.tab_layout {
            TabLayout::Horizontal => root
                .flex_col()
                .child(self.render_tab_strip(terminal_bg, cx))
                .child(content),
            TabLayout::Vertical if settings.sidebar_visible => {
                let width = self.sidebar_width(window, cx);
                root.flex_row()
                    .child(self.render_sidebar(width, cx))
                    .child(content)
                    .when(self.sidebar_drag.is_some(), |d| {
                        d.child(self.drag_overlay(cx))
                    })
            }
            TabLayout::Vertical => root
                .flex_row()
                .child(self.render_tab_rail(cx))
                .child(content),
        };
        let split_axis = self.split_drag.as_ref().map(|s| s.divider.axis);
        root.when_some(split_axis, |d, axis| {
            d.child(self.split_drag_overlay(axis, cx))
        })
        .when_some(self.context_menu, |d, menu| {
            d.child(self.render_context_menu(menu, cx))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmd(chord: &str) -> Option<Command> {
        let chord = crate::keybindings::KeyChord::parse(chord).unwrap();
        crate::keybindings::Keybindings::default()
            .lookup(chord)
            .and_then(command)
    }

    #[test]
    fn shortcuts() {
        assert_eq!(cmd("ctrl+shift+t"), Some(Command::NewTab));
        assert_eq!(cmd("ctrl+shift+w"), Some(Command::ClosePane));
        assert_eq!(cmd("ctrl+tab"), Some(Command::Next));
        assert_eq!(cmd("ctrl+shift+tab"), Some(Command::Prev));
        assert_eq!(cmd("ctrl+1"), Some(Command::Select(0)));
        assert_eq!(cmd("ctrl+8"), Some(Command::Select(7)));
        assert_eq!(cmd("ctrl+9"), Some(Command::Select(usize::MAX)));
        assert_eq!(cmd("ctrl+,"), Some(Command::ToggleSettings));
        assert_eq!(cmd("ctrl+b"), Some(Command::ToggleSidebar));
    }

    #[test]
    fn terminal_shortcuts_are_left_to_the_pane() {
        assert_eq!(cmd("ctrl+shift+c"), None);
        assert_eq!(cmd("ctrl+shift+up"), None);
        assert_eq!(cmd("ctrl+t"), None);
    }

    #[test]
    fn every_menu_action_has_a_shortcut_action() {
        for item in menu_items(true, true, false).into_iter().flatten() {
            let action = item.1.shortcut().expect("pane menu actions have shortcuts");
            assert!(!action.label().is_empty());
        }
        assert_eq!(
            MenuAction::Split(Direction::Up).shortcut(),
            Some(Action::SplitUp)
        );
        assert_eq!(MenuAction::OpenProfile(0).shortcut(), None);
    }

    #[test]
    fn new_tab_menu() {
        assert_eq!(cmd("ctrl+shift+space"), Some(Command::NewTabMenu));
        let profiles: Vec<Profile> = (0..11)
            .map(|i| Profile::new(&format!("s{i}"), &format!("Shell {i}"), Shell::Cmd))
            .collect();
        let rows = profile_rows(&profiles, "s2");
        let row = |i: usize| rows[i].clone().unwrap();
        assert_eq!(row(0).0, "Shell 0");
        assert_eq!(row(2).0, "Shell 2 (default)");
        assert_eq!(row(2).1, MenuAction::OpenProfile(2));
        assert_eq!(row(0).3, Some("1".into()));
        assert_eq!(row(8).3, Some("9".into()));
        assert_eq!(row(9).3, None);
    }

    #[test]
    fn context_menu_items() {
        let labels = |items: Vec<MenuItem>| -> Vec<&str> {
            items.iter().map(|i| i.map_or("-", |i| i.0)).collect()
        };
        let single = menu_items(false, false, false);
        // Copy is greyed out without a selection.
        assert_eq!(single[0].unwrap().1, MenuAction::Copy);
        assert!(!single[0].unwrap().2);
        assert!(menu_items(true, false, false)[0].unwrap().2);
        assert_eq!(
            labels(single),
            [
                "Copy",
                "Paste",
                "Select all",
                "-",
                "Split pane right",
                "Split pane left",
                "Split pane down",
                "Split pane up",
                "-",
                "Close tab"
            ]
        );
        let split = labels(menu_items(false, true, false));
        assert!(split.contains(&"Maximize pane") && split.ends_with(&["Close pane"]));
        assert!(labels(menu_items(false, true, true)).contains(&"Restore panes"));
    }

    #[test]
    fn pane_shortcuts() {
        assert_eq!(cmd("ctrl+shift+d"), Some(Command::Split(Direction::Right)));
        assert_eq!(cmd("ctrl+shift+e"), Some(Command::Split(Direction::Down)));
        assert_eq!(
            cmd("ctrl+alt+left"),
            Some(Command::FocusPane(Direction::Left))
        );
        assert_eq!(
            cmd("ctrl+alt+shift+down"),
            Some(Command::ResizePane(Direction::Down))
        );
        assert_eq!(cmd("ctrl+shift+enter"), Some(Command::ToggleZoom));
    }
}
