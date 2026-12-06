//! The settings page, shown in place of the terminal. Every control writes
//! straight to the [`Settings`] global, which saves the file and notifies
//! the views; there is no Apply button.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    App, Bounds, Context, CursorStyle, DispatchPhase, Div, ElementId, EventEmitter, FocusHandle,
    Focusable, FontWeight, HitboxBehavior, Hsla, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathPromptOptions, Pixels, Render, SharedString,
    Stateful, Subscription, Window, canvas, div, point, prelude::*, px, relative, size,
};
use terminal_core::ColorScheme;

use crate::element::rgb_to_hsla;
use crate::keybindings::{Action, Group, KeyChord};
use crate::palette::ColorPalette;
use crate::settings::{
    DEFAULT_BACKGROUND_TINT, DEFAULT_SIDEBAR_WIDTH, MAX_BACKGROUND_BLUR, MAX_FONT_SIZE,
    MIN_FONT_SIZE, NewTabDirectory, Settings, TabLayout, TextCursorStyle,
};
use crate::theme;
use crate::view::PREFERRED_FONTS;
use crate::wallpaper::{self, Wallpaper};

/// Monospace families commonly installed on Windows or by developers.
const KNOWN_MONOSPACE: &[&str] = &[
    "Cascadia Mono",
    "Cascadia Code",
    "Consolas",
    "Courier New",
    "Lucida Console",
    "JetBrains Mono",
    "Fira Code",
    "Fira Mono",
    "Source Code Pro",
    "Hack",
    "Iosevka",
    "IBM Plex Mono",
    "Roboto Mono",
    "Ubuntu Mono",
    "DejaVu Sans Mono",
    "Inconsolata",
    "Victor Mono",
];
const MAX_FONTS_LISTED: usize = 30;
const SCROLLBACK_CHOICES: &[(usize, &str)] = &[
    (1_000, "1,000"),
    (10_000, "10,000"),
    (50_000, "50,000"),
    (100_000, "100,000"),
];

#[derive(Clone, Copy, Debug)]
pub enum SettingsEvent {
    Close,
}

/// The settings page's tabs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Page {
    #[default]
    General,
    Shortcuts,
}

/// A message on the Shortcuts tab about the last key pressed.
#[derive(Clone, Debug)]
struct Notice {
    text: String,
    error: bool,
}

pub struct SettingsView {
    focus_handle: FocusHandle,
    page: Page,
    /// Installed monospace families, measured once when the page opens.
    fonts: Vec<String>,
    /// Slider whose thumb is being dragged.
    slider_drag: Rc<Cell<Option<&'static str>>>,
    /// Waiting for the keys of a new shortcut for this action.
    recording: Option<Action>,
    notice: Option<Notice>,
    _observe: [Subscription; 2],
}

impl SettingsView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let installed = window.text_system().all_font_names();
        Self {
            focus_handle: cx.focus_handle(),
            page: Page::default(),
            fonts: monospace_fonts(&installed),
            slider_drag: Rc::default(),
            recording: None,
            notice: None,
            _observe: [
                cx.observe_global::<Settings>(|_, cx| cx.notify()),
                cx.observe_global::<Wallpaper>(|_, cx| cx.notify()),
            ],
        }
    }

    pub fn focus_handle_ref(&self) -> &FocusHandle {
        &self.focus_handle
    }

    /// Recording a shortcut: window shortcuts must not run meanwhile.
    pub fn is_recording(&self) -> bool {
        self.recording.is_some()
    }

    fn set_page(&mut self, page: Page, cx: &mut Context<Self>) {
        self.page = page;
        self.recording = None;
        self.notice = None;
        cx.notify();
    }

    fn start_recording(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        self.recording = Some(action);
        self.notice = None;
        window.focus(&self.focus_handle);
        cx.notify();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &event.keystroke;
        let m = &k.modifiers;
        let plain_escape = k.key == "escape" && !m.control && !m.alt && !m.shift && !m.platform;
        if let Some(action) = self.recording {
            cx.stop_propagation();
            window.prevent_default();
            if event.is_held {
                return;
            }
            if plain_escape {
                self.recording = None;
                self.notice = None;
                cx.notify();
                return;
            }
            // A modifier pressed on its own: wait for the key.
            let Some(chord) = KeyChord::from_keystroke(k) else {
                return;
            };
            if let Err(e) = chord.check() {
                self.notice = Some(Notice {
                    text: format!("{}: {e}", chord.label()),
                    error: true,
                });
                cx.notify();
                return;
            }
            self.recording = None;
            let mut moved = None;
            Settings::update(cx, |s| moved = s.keybindings.add(action, chord));
            self.notice = moved.map(|other| Notice {
                text: format!(
                    "{} moved from \u{201c}{}\u{201d} to \u{201c}{}\u{201d}.",
                    chord.label(),
                    other.label(),
                    action.label()
                ),
                error: false,
            });
            cx.notify();
            return;
        }
        if plain_escape {
            cx.emit(SettingsEvent::Close);
            cx.stop_propagation();
            window.prevent_default();
        }
    }
}

/// Families worth offering as terminal fonts: known monospace names plus
/// anything that calls itself Mono or Code. Vertical-text variants (`@`)
/// are skipped.
pub fn monospace_fonts(installed: &[String]) -> Vec<String> {
    let mut out: Vec<String> = installed
        .iter()
        .filter(|n| !n.starts_with('@'))
        .filter(|n| {
            KNOWN_MONOSPACE.iter().any(|k| n.eq_ignore_ascii_case(k))
                || n.split_whitespace().any(|w| w == "Mono" || w == "Code")
        })
        .cloned()
        .collect();
    out.sort_by_key(|n| n.to_ascii_lowercase());
    out.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    out.truncate(MAX_FONTS_LISTED);
    out
}

impl EventEmitter<SettingsEvent> for SettingsView {}

impl Focusable for SettingsView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// A selectable pill. `on_select` runs on press.
fn choice(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    on_select: impl Fn(&mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .px_3()
        .py_1()
        .rounded_md()
        .border_1()
        .whitespace_nowrap()
        .when(selected, |d| {
            d.bg(theme::accent())
                .border_color(theme::accent())
                .text_color(theme::accent_text())
        })
        .when(!selected, |d| {
            d.border_color(theme::border())
                .text_color(theme::text())
                .hover(|s| s.bg(theme::hover()))
        })
        .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
            on_select(cx)
        })
        .child(label.into())
}

fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on_press: impl Fn(&mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .px_3()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(theme::border())
        .text_color(theme::text())
        .hover(|s| s.bg(theme::hover()))
        .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
            on_press(cx)
        })
        .child(label.into())
}

fn row(
    title: &'static str,
    description: impl Into<SharedString>,
    control: impl IntoElement,
) -> Div {
    let description = description.into();
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_6()
        .py_3()
        .border_b_1()
        .border_color(theme::border())
        .child(
            div()
                .flex()
                .flex_col()
                .gap_0p5()
                .min_w(px(200.))
                .child(div().text_color(theme::text()).child(title))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(theme::text_muted())
                        .child(description),
                ),
        )
        .child(control)
}

/// A row whose control needs the full width, below its title.
fn block(title: &'static str, description: &'static str, content: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_3()
        .py_3()
        .border_b_1()
        .border_color(theme::border())
        .child(
            div()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(div().text_color(theme::text()).child(title))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(theme::text_muted())
                        .child(description),
                ),
        )
        .child(content)
}

const SLIDER_THUMB: Pixels = px(14.);

/// A horizontal slider over `0.0..=1.0`. Press anywhere on it to jump,
/// then drag; the drag keeps working outside the slider.
fn slider(
    id: &'static str,
    fraction: f32,
    drag: Rc<Cell<Option<&'static str>>>,
    on_change: impl Fn(f32, &mut App) + 'static,
) -> Div {
    let fraction = fraction.clamp(0., 1.);
    let half = SLIDER_THUMB / 2.;
    let track = div()
        .absolute()
        .left_0()
        .right_0()
        .top(half - px(2.))
        .h(px(4.))
        .rounded_full()
        .bg(theme::pressed())
        .child(
            div()
                .h_full()
                .w(relative(fraction))
                .rounded_full()
                .bg(theme::accent()),
        );
    let thumb = div()
        .absolute()
        .top_0()
        .left(relative(fraction))
        .ml(-half)
        .size(SLIDER_THUMB)
        .rounded_full()
        .bg(theme::accent())
        .border_2()
        .border_color(theme::accent_text());
    let input = canvas(
        move |bounds, window, _| {
            // The thumb overhangs the track ends by half its width.
            let hit = Bounds::new(
                bounds.origin - point(half, px(0.)),
                bounds.size + size(SLIDER_THUMB, px(0.)),
            );
            window.insert_hitbox(hit, HitboxBehavior::Normal)
        },
        move |bounds, hitbox, window, _| {
            window.set_cursor_style(CursorStyle::PointingHand, &hitbox);
            let value = move |x: Pixels| {
                if bounds.size.width <= px(0.) {
                    0.
                } else {
                    ((x - bounds.left()) / bounds.size.width).clamp(0., 1.)
                }
            };
            let on_change = Rc::new(on_change);
            let (d, change) = (drag.clone(), on_change.clone());
            window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble
                    && e.button == MouseButton::Left
                    && hitbox.is_hovered(window)
                {
                    d.set(Some(id));
                    change(value(e.position.x), cx);
                }
            });
            let d = drag.clone();
            window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                if phase != DispatchPhase::Bubble || d.get() != Some(id) {
                    return;
                }
                if e.pressed_button == Some(MouseButton::Left) {
                    on_change(value(e.position.x), cx);
                } else {
                    d.set(None);
                }
            });
            window.on_mouse_event(move |_: &MouseUpEvent, phase, _, _| {
                if phase == DispatchPhase::Bubble && drag.get() == Some(id) {
                    drag.set(None);
                }
            });
        },
    )
    .absolute()
    .inset_0();
    div().px(half).child(
        div()
            .relative()
            .h(SLIDER_THUMB)
            .child(track)
            .child(thumb)
            .child(input),
    )
}

/// Title and value above a slider.
fn labeled_slider(title: &'static str, value: String, slider: Div) -> Div {
    div()
        .flex_1()
        .min_w(px(200.))
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .flex()
                .justify_between()
                .child(div().text_color(theme::text()).child(title))
                .child(div().text_color(theme::text_muted()).child(value)),
        )
        .child(slider)
}

/// A few lines of a shell session in `colors`, over the wallpaper.
fn palette_preview(colors: &ColorScheme, font: SharedString, tint: f32, cx: &App) -> Div {
    let c = |rgb| rgb_to_hsla(rgb);
    let (fg, bg) = (c(colors.foreground), c(colors.background));
    let [_, red, green, yellow, blue, magenta, cyan, ..] = colors.ansi.map(c);
    let span = |text: &'static str, color: Hsla| div().text_color(color).child(text);
    let line = |spans: Vec<Div>| div().flex().whitespace_nowrap().children(spans);
    let prompt = || {
        vec![
            span("user@terminal", green),
            span(":", fg),
            span("~/projects/app", blue),
            span("$ ", fg),
        ]
    };
    let mut first = prompt();
    first.push(span("git status -sb", fg));
    let mut last = prompt();
    last.push(div().w(px(8.)).h(px(16.)).bg(c(colors.cursor)));
    let wallpaper = Wallpaper::image(cx);
    div()
        .relative()
        .overflow_hidden()
        .rounded_lg()
        .border_1()
        .border_color(theme::border())
        .bg(bg)
        .when_some(wallpaper, |d, image| {
            d.child(wallpaper::cover(image))
                .child(div().absolute().inset_0().bg(bg.opacity(tint)))
        })
        .child(
            div()
                .relative()
                .flex()
                .flex_col()
                .gap_1()
                .px_4()
                .py_3()
                .font_family(font)
                .text_size(px(13.))
                .child(line(first))
                .child(line(vec![
                    span("## main", green),
                    span("...", fg),
                    span("origin/main", cyan),
                ]))
                .child(line(vec![
                    span(" M", yellow),
                    span(" src/main.rs  ", fg),
                    span("D", red),
                    span(" old.css  ", fg),
                    span("??", magenta),
                    span(" themes.rs", fg),
                ]))
                .child(line(last).items_center()),
        )
}

fn palette_card(palette: ColorPalette, selected: bool) -> Stateful<Div> {
    let colors = palette.colors();
    let c = |rgb| rgb_to_hsla(rgb);
    let dots = [1, 2, 4, 5].map(|i| div().size(px(8.)).rounded_full().bg(c(colors.ansi[i])));
    div()
        .id(("palette", palette as usize))
        .flex()
        .flex_col()
        .gap_2()
        .p_2()
        .rounded_lg()
        .border_2()
        .bg(theme::chrome_bg())
        .when(selected, |d| d.border_color(theme::accent()))
        .when(!selected, |d| {
            d.border_color(theme::border())
                .hover(|s| s.bg(theme::hover()))
        })
        .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
            Settings::update(cx, |s| s.color_palette = palette)
        })
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .h(px(22.))
                .px_2()
                .rounded_md()
                .border_1()
                .border_color(theme::border())
                .bg(c(colors.background))
                .child(div().flex().gap_1().children(dots))
                .child(
                    div()
                        .w(px(16.))
                        .h(px(3.))
                        .rounded_full()
                        .bg(c(colors.foreground)),
                ),
        )
        .child(
            div()
                .text_color(theme::text())
                .whitespace_nowrap()
                .truncate()
                .child(palette.name()),
        )
}

fn choose_background_image(cx: &mut App) {
    let picked = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some("Use as background".into()),
    });
    cx.spawn(async move |cx| {
        if let Ok(Ok(Some(paths))) = picked.await
            && let Some(path) = paths.into_iter().next()
        {
            let _ = cx.update(|cx| Settings::update(cx, |s| s.background_image = Some(path)));
        }
    })
    .detach();
}

fn section(title: &'static str) -> Div {
    div()
        .pt_6()
        .pb_1()
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme::text_muted())
        .child(title.to_uppercase())
}

fn segmented(children: impl IntoIterator<Item = Stateful<Div>>) -> Div {
    div()
        .flex()
        .flex_wrap()
        .gap_1()
        .justify_end()
        .children(children)
}

/// A key chord as a key cap, with a × that unbinds it.
fn chord_chip(action: Action, index: usize, chord: KeyChord) -> Div {
    div()
        .flex()
        .items_center()
        .gap_1()
        .pl_2()
        .pr_0p5()
        .h(px(24.))
        .rounded_md()
        .border_1()
        .border_color(theme::border())
        .bg(theme::chrome_bg())
        .text_color(theme::text())
        .whitespace_nowrap()
        .child(chord.label())
        .child(
            div()
                .id((action.id(), index))
                .w(px(18.))
                .h(px(18.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_sm()
                .text_color(theme::text_muted())
                .hover(|s| s.bg(theme::pressed()).text_color(theme::accent_text()))
                .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
                    Settings::update(cx, |s| s.keybindings.remove(action, chord))
                })
                .child("×"),
        )
}

impl SettingsView {
    fn shortcut_row(&self, action: Action, s: &Settings, cx: &mut Context<Self>) -> Div {
        let chords = s.keybindings.chords(action);
        let recording = self.recording == Some(action);
        let unbound = chords.is_empty() && !recording;
        let keys = div()
            .flex()
            .flex_wrap()
            .justify_end()
            .items_center()
            .gap_1()
            .children(
                chords
                    .into_iter()
                    .enumerate()
                    .map(|(i, chord)| chord_chip(action, i, chord)),
            )
            .when(unbound, |d| {
                d.child(div().text_color(theme::text_muted()).child("Not set"))
            })
            .when(recording, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .px_2()
                        .h(px(24.))
                        .rounded_md()
                        .border_1()
                        .border_color(theme::accent())
                        .text_color(theme::accent())
                        .whitespace_nowrap()
                        .child("Press keys… (Esc cancels)"),
                )
            })
            .when(!recording, |d| {
                d.child(
                    button(("add-shortcut", action as usize), "+", |_| {}).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                            this.start_recording(action, window, cx)
                        }),
                    ),
                )
            })
            .when(!s.keybindings.is_default(action), |d| {
                d.child(button(
                    ("reset-shortcut", action as usize),
                    "Reset",
                    move |cx| Settings::update(cx, |s| s.keybindings.reset(action)),
                ))
            });
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_6()
            .py_2()
            .border_b_1()
            .border_color(theme::border())
            .child(
                div()
                    .flex_shrink_0()
                    .text_color(theme::text())
                    .child(action.label()),
            )
            .child(keys)
    }

    fn shortcuts_page(&self, s: &Settings, cx: &mut Context<Self>) -> Div {
        let intro = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .pt_2()
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(theme::text_muted())
                    .child(
                        "Press + and then the keys to add a shortcut. A key already in use \
                         moves to the new action. Other keys go to the shell.",
                    ),
            )
            .when(!s.keybindings.is_all_default(), |d| {
                d.child(
                    button("reset-all-shortcuts", "Reset all", |cx| {
                        Settings::update(cx, |s| s.keybindings.reset_all())
                    })
                    .flex_shrink_0(),
                )
            });
        let notice = self.notice.clone().map(|n| {
            div()
                .mt_3()
                .px_3()
                .py_2()
                .rounded_md()
                .border_1()
                .text_size(px(12.))
                .when(n.error, |d| {
                    d.border_color(gpui::rgb(0xff8a8a))
                        .text_color(gpui::rgb(0xff8a8a))
                })
                .when(!n.error, |d| {
                    d.border_color(theme::border()).text_color(theme::text())
                })
                .child(n.text)
        });
        let mut page = div().flex().flex_col().child(intro).children(notice);
        for group in Group::ALL {
            page = page.child(section(group.name()));
            for &action in Action::ALL.iter().filter(|a| a.group() == group) {
                page = page.child(self.shortcut_row(action, s, cx));
            }
        }
        page
    }

    fn general_page(&self, s: &Settings, cx: &mut Context<Self>) -> Div {
        let layout = segmented(
            [
                (TabLayout::Horizontal, "Horizontal"),
                (TabLayout::Vertical, "Vertical"),
            ]
            .map(|(value, label)| {
                choice(
                    ("layout", value as usize),
                    label,
                    s.tab_layout == value,
                    move |cx| Settings::update(cx, |s| s.tab_layout = value),
                )
            }),
        );

        let sidebar = div()
            .flex()
            .items_center()
            .gap_2()
            .child(segmented([(true, "Expanded"), (false, "Collapsed")].map(
                |(value, label)| {
                    choice(
                        ("sidebar", value as usize),
                        label,
                        s.sidebar_visible == value,
                        move |cx| Settings::update(cx, |s| s.sidebar_visible = value),
                    )
                },
            )))
            .child(
                div()
                    .w(px(56.))
                    .flex()
                    .justify_end()
                    .text_color(theme::text_muted())
                    .child(format!("{} px", s.sidebar_width)),
            )
            .child(button("sidebar-reset", "Reset width", |cx| {
                Settings::update(cx, |s| s.sidebar_width = DEFAULT_SIDEBAR_WIDTH)
            }));

        let directory = segmented(
            [
                (NewTabDirectory::Current, "Current tab's folder"),
                (NewTabDirectory::Home, "Home folder"),
            ]
            .map(|(value, label)| {
                choice(
                    ("new-tab-dir", value as usize),
                    label,
                    s.new_tab_directory == value,
                    move |cx| Settings::update(cx, |s| s.new_tab_directory = value),
                )
            }),
        );

        let default_font = PREFERRED_FONTS
            .iter()
            .find(|p| self.fonts.iter().any(|f| f.eq_ignore_ascii_case(p)))
            .copied()
            .unwrap_or("Consolas");
        let fonts = std::iter::once(
            choice(
                ("font", 0usize),
                format!("Automatic ({default_font})"),
                s.font_family.is_none(),
                |cx| Settings::update(cx, |s| s.font_family = None),
            )
            .font_family(default_font),
        )
        .chain(self.fonts.iter().enumerate().map(|(i, name)| {
            let selected = s
                .font_family
                .as_deref()
                .is_some_and(|f| f.eq_ignore_ascii_case(name));
            let value = name.clone();
            choice(("font", i + 1), name.clone(), selected, move |cx| {
                let value = value.clone();
                Settings::update(cx, |s| s.font_family = Some(value))
            })
            .font_family(SharedString::from(name.clone()))
        }));
        // Each font name is drawn in its own face as a preview.
        let fonts = div()
            .flex()
            .flex_wrap()
            .gap_1()
            .max_w(px(420.))
            .justify_end()
            .children(fonts);

        let size = s.font_size;
        let font_size = div()
            .flex()
            .items_center()
            .gap_2()
            .child(button("font-smaller", "−", move |cx| {
                Settings::update(cx, |s| s.font_size = (size - 1.).max(MIN_FONT_SIZE))
            }))
            .child(
                div()
                    .w(px(48.))
                    .flex()
                    .justify_center()
                    .text_color(theme::text())
                    .child(format!("{size} px")),
            )
            .child(button("font-larger", "+", move |cx| {
                Settings::update(cx, |s| s.font_size = (size + 1.).min(MAX_FONT_SIZE))
            }))
            .child(button("font-reset", "Reset", |cx| {
                Settings::update(cx, |s| s.font_size = Settings::default().font_size)
            }));

        let tint = f32::from(s.background_tint) / 100.;
        let preview_font = SharedString::from(
            s.font_family
                .clone()
                .unwrap_or_else(|| default_font.to_owned()),
        );
        let palettes = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(palette_preview(
                &s.color_palette.colors(),
                preview_font,
                tint,
                cx,
            ))
            .child(
                div()
                    .grid()
                    .grid_cols(5)
                    .gap_2()
                    .children(ColorPalette::ALL.map(|p| palette_card(p, p == s.color_palette))),
            );

        let image_name = s.background_image.as_ref().map(|p| {
            p.file_name()
                .unwrap_or(p.as_os_str())
                .to_string_lossy()
                .into_owned()
        });
        let wallpaper_error = Wallpaper::error(cx);
        let thumbnail = Wallpaper::image(cx).map(|image| {
            div()
                .relative()
                .flex_shrink_0()
                .w(px(40.))
                .h(px(26.))
                .rounded_sm()
                .overflow_hidden()
                .child(wallpaper::cover(image))
        });
        let image_controls = div()
            .flex()
            .items_center()
            .gap_2()
            .child(button(
                "choose-image",
                if image_name.is_some() {
                    "Change image…"
                } else {
                    "Choose image…"
                },
                choose_background_image,
            ))
            .when(image_name.is_some(), |d| {
                d.child(
                    button("remove-image", "Remove", |cx| {
                        Settings::update(cx, |s| s.background_image = None)
                    })
                    .text_color(gpui::rgb(0xff8a8a)),
                )
            })
            .child(div().flex_1())
            .when_some(image_name, |d, name| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .min_w_0()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .border_1()
                        .border_color(theme::border())
                        .bg(theme::chrome_bg())
                        .children(thumbnail)
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_color(theme::text())
                                .child(name),
                        ),
                )
            });
        let blur = s.background_blur;
        let max_blur = f32::from(MAX_BACKGROUND_BLUR);
        let background = div()
            .flex()
            .flex_col()
            .gap_4()
            .child(image_controls)
            .when_some(wallpaper_error, |d, e| {
                d.child(
                    div()
                        .text_size(px(12.))
                        .text_color(gpui::rgb(0xff8a8a))
                        .child(format!("Cannot show this picture: {e}")),
                )
            })
            .when(s.background_image.is_some(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_x_8()
                        .gap_y_4()
                        .child(labeled_slider(
                            "Tint opacity",
                            format!("{}%", s.background_tint),
                            slider("tint", tint, self.slider_drag.clone(), |v, cx| {
                                let v = (v * 100.).round() as u8;
                                Settings::update(cx, |s| s.background_tint = v)
                            }),
                        ))
                        .child(labeled_slider(
                            "Blur",
                            format!("{blur} px"),
                            slider(
                                "blur",
                                f32::from(blur) / max_blur,
                                self.slider_drag.clone(),
                                move |v, cx| {
                                    let v = (v * max_blur).round() as u8;
                                    Settings::update(cx, |s| s.background_blur = v)
                                },
                            ),
                        )),
                )
                .child(div().flex().justify_end().child(button(
                    "background-reset",
                    "Reset tint and blur",
                    |cx| {
                        Settings::update(cx, |s| {
                            s.background_tint = DEFAULT_BACKGROUND_TINT;
                            s.background_blur = 0;
                        })
                    },
                )))
            });

        let editor = segmented([(true, "On"), (false, "Off")].map(|(value, label)| {
            choice(
                ("editor", value as usize),
                label,
                s.input_editor == value,
                move |cx| Settings::update(cx, |s| s.input_editor = value),
            )
        }));

        let scrollback = segmented(SCROLLBACK_CHOICES.iter().map(|&(value, label)| {
            choice(
                ("scrollback", value),
                label,
                s.scrollback_lines == value,
                move |cx| Settings::update(cx, |s| s.scrollback_lines = value),
            )
        }));

        let cursor = segmented(
            [
                (TextCursorStyle::Block, "Block"),
                (TextCursorStyle::Bar, "Line"),
            ]
            .map(|(value, label)| {
                choice(
                    ("cursor-style", value as usize),
                    label,
                    s.cursor_style == value,
                    move |cx| Settings::update(cx, |s| s.cursor_style = value),
                )
            }),
        );
        let cursor_help = match s.keybindings.label(Action::ToggleCursorStyle) {
            Some(key) => format!("{key} switches it. "),
            None => String::new(),
        } + "Programs like editors can still choose their own.";

        let sidebar_help = match s.keybindings.label(Action::ToggleSidebar) {
            Some(key) => format!("{key} collapses it to a rail of numbered tabs or expands it. "),
            None => String::new(),
        } + "Drag its right edge to resize; double-click the edge to reset.";

        div()
            .flex()
            .flex_col()
            .child(section("Tabs"))
            .child(row(
                "Tab layout",
                "Tabs in a strip above the terminal, or in a sidebar on the left.",
                layout,
            ))
            .when(s.tab_layout == TabLayout::Vertical, |d| {
                d.child(row("Tab sidebar", sidebar_help, sidebar))
            })
            .child(row(
                "New tabs open in",
                "Where a new tab's shell starts.",
                directory,
            ))
            .child(section("Appearance"))
            .child(row("Font", "Monospace fonts installed on this PC.", fonts))
            .child(row("Font size", "Applies to all tabs.", font_size))
            .child(row("Cursor", cursor_help, cursor))
            .child(block(
                "Color palette",
                "Foreground, background, cursor and the 16 ANSI colors. \
                 Applies to all tabs; programs can still set their own.",
                palettes,
            ))
            .child(section("Background image"))
            .child(block(
                "Wallpaper",
                "A picture behind the terminal text, tinted with the palette's \
                 background so text stays readable.",
                background,
            ))
            .child(section("Shell"))
            .child(row(
                "Input editor",
                "Edit PowerShell commands with the mouse and selection. New tabs.",
                editor,
            ))
            .child(row(
                "Scrollback",
                "Lines of history kept per tab. New tabs.",
                scrollback,
            ))
    }
}

impl Render for SettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = Settings::get(cx).clone();
        let path = Settings::path();
        let file_row = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .pt_6()
            .text_size(px(12.))
            .text_color(theme::text_muted())
            .child(
                div().min_w_0().truncate().child(
                    path.as_ref()
                        .map_or("APPDATA is not set; settings are not saved".into(), |p| {
                            p.display().to_string()
                        }),
                ),
            )
            .when_some(path, |d, path| {
                d.child(button("open-file", "Open settings file", move |cx| {
                    if !path.exists()
                        && let Err(e) = Settings::get(cx).save()
                    {
                        tracing::warn!("cannot save settings: {e:#}");
                        return;
                    }
                    cx.open_with_system(&path);
                }))
            });

        let close_hint = match s.keybindings.label(Action::ToggleSettings) {
            Some(key) => format!("Esc to close · {key} to toggle"),
            None => "Esc to close".to_owned(),
        };
        let tabs = div().flex().gap_1().pt_2().children(
            [(Page::General, "General"), (Page::Shortcuts, "Shortcuts")].map(|(page, label)| {
                choice(
                    ("settings-tab", page as usize),
                    label,
                    self.page == page,
                    |_| {},
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _: &MouseDownEvent, _, cx| this.set_page(page, cx)),
                )
            }),
        );
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .pb_2()
            .child(
                div()
                    .text_size(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::text())
                    .child("Settings"),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(theme::text_muted())
                            .child(close_hint),
                    )
                    .child(button("close-settings", "Close", |_| {}).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _: &MouseDownEvent, _, cx| cx.emit(SettingsEvent::Close)),
                    )),
            );

        div()
            .id("settings-page")
            .track_focus(&self.focus_handle)
            .key_context("Settings")
            .on_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .bg(theme::surface())
            .text_size(px(13.))
            .overflow_y_scroll()
            .child(
                div()
                    .mx_auto()
                    .max_w(px(760.))
                    .px_8()
                    .py_6()
                    .flex()
                    .flex_col()
                    .child(header)
                    .child(tabs)
                    .child(match self.page {
                        Page::General => self.general_page(&s, cx),
                        Page::Shortcuts => self.shortcuts_page(&s, cx),
                    })
                    .child(file_row),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monospace_filter() {
        let installed: Vec<String> = [
            "Arial",
            "Consolas",
            "@MS Gothic",
            "Cascadia Code",
            "cascadia code",
            "Noto Sans Mono",
            "Segoe UI",
            "Monotype Corsiva",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(
            monospace_fonts(&installed),
            ["Cascadia Code", "Consolas", "Noto Sans Mono"]
        );
    }
}
