//! One native window with tabs; each tab holds split panes, each running its
//! own shell session.

// Release builds are GUI-subsystem apps (no console window).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod appearance;
mod editor;
mod element;
mod git;
mod keybindings;
mod keys;
mod palette;
mod panes;
mod profiles;
mod scrollbar;
mod settings;
mod settings_view;
mod startup;
mod text_field;
mod theme;
mod view;
mod wallpaper;
mod workspace;

use gpui::{
    App, AppContext, Application, Bounds, TitlebarOptions, WindowBounds, WindowOptions, px, size,
};

use crate::workspace::Workspace;

fn main() {
    startup::begin();
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_writer(std::io::stderr)
        .init();

    Application::new().run(|cx: &mut App| {
        startup::mark(startup::Mark::AppReady);
        cx.set_global(settings::Settings::load());
        wallpaper::Wallpaper::init(cx);
        let bounds = Bounds::centered(None, size(px(960.), px(600.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("duman".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            // The workspace focuses its first tab.
            |window, cx| {
                startup::mark(startup::Mark::WindowOpen);
                cx.new(|cx| Workspace::new(window, cx))
            },
        )
        .expect("failed to open window");
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        cx.activate(true);
    });
}
