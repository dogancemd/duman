//! Custom GPUI element that paints a terminal snapshot as a fixed cell grid.
//!
//! Layers: cell backgrounds -> block cursor -> glyphs -> outline cursors and
//! IME composition. Glyph runs of single-width cells are shaped together
//! with a forced per-glyph advance of one cell; wide cells, graphemes with
//! combining marks, and the cursor cell are shaped individually and placed
//! at their own cell origin so the grid can never drift.

use std::sync::Arc;

use gpui::{
    App, Bounds, ContentMask, CursorStyle, DispatchPhase, Element, ElementId, ElementInputHandler,
    Entity, Font, FontStyle, FontWeight, GlobalElementId, Hitbox, HitboxBehavior, Hsla,
    InspectorElementId, IntoElement, LayoutId, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PaintQuad, Pixels, Point, Rgba, ShapedLine, SharedString, StrikethroughStyle, Style, TextRun,
    UnderlineStyle, Window, fill, point, px, relative, size,
};
use terminal_core::{Cell, CellWidth, CursorShape, GridSize, RenderSnapshot, Rgb, UnderlineKind};

use crate::scrollbar;
use crate::view::{CellMetrics, Layout, PADDING, TerminalView};

pub fn rgb_to_hsla(c: Rgb) -> Hsla {
    Rgba {
        r: f32::from(c.r) / 255.,
        g: f32::from(c.g) / 255.,
        b: f32::from(c.b) / 255.,
        a: 1.,
    }
    .into()
}

pub struct TerminalElement {
    view: Entity<TerminalView>,
}

impl TerminalElement {
    pub fn new(view: Entity<TerminalView>) -> Self {
        Self { view }
    }
}

impl TerminalElement {
    /// Pointer shape and mouse listeners. Listeners are registered on the
    /// window rather than a hovered div so a drag that leaves the surface
    /// (or the window, which captures the mouse) keeps extending the
    /// selection and still sees the release.
    fn paint_mouse_handlers(
        &self,
        hitbox: Hitbox,
        bar: Option<Hitbox>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let tracking = self.view.read(cx).modes().mouse_tracking;
        window.set_cursor_style(
            if tracking {
                CursorStyle::Arrow
            } else {
                CursorStyle::IBeam
            },
            &hitbox,
        );
        if let Some(bar) = &bar {
            window.set_cursor_style(CursorStyle::Arrow, bar);
        }

        let view = self.view.clone();
        let hb = hitbox.clone();
        window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && hb.is_hovered(window) {
                view.update(cx, |v, cx| v.mouse_down(e, window, cx));
            }
        });
        let view = self.view.clone();
        window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble {
                view.update(cx, |v, cx| v.mouse_up(e, window, cx));
            }
        });
        let view = self.view.clone();
        window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble {
                let hovered = hitbox.is_hovered(window);
                view.update(cx, |v, cx| v.mouse_move(e, hovered, cx));
            }
        });
    }
}

impl TerminalElement {
    /// Overlay scrollbar: thumb (and, while hovered, a faint track) in the
    /// default foreground color, faded by inactivity.
    fn prepaint_scrollbar(
        &self,
        snap: &RenderSnapshot,
        frame: &mut Frame,
        window: &mut Window,
        cx: &mut App,
    ) {
        let view = self.view.read(cx);
        let Some(g) = view.scrollbar_geometry() else {
            return;
        };
        frame.scrollbar_hitbox = Some(window.insert_hitbox(g.hit, HitboxBehavior::Normal));
        let now = std::time::Instant::now();
        let opacity = view.scrollbar.opacity(now);
        if view.scrollbar.fading(now) {
            window.request_animation_frame();
        }
        if opacity <= 0. {
            return;
        }
        let active = view.scrollbar.hovered || view.scrollbar.dragging;
        let mut color = rgb_to_hsla(snap.default_foreground);
        let radius = scrollbar::WIDTH / 2.;
        if active {
            color.a = 0.12 * opacity;
            frame
                .scrollbar
                .push(fill(g.track, color).corner_radii(radius));
        }
        color.a = if active { 0.6 } else { 0.4 } * opacity;
        frame
            .scrollbar
            .push(fill(g.thumb, color).corner_radii(radius));
    }
}

impl IntoElement for TerminalElement {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

#[derive(Default)]
pub struct Frame {
    metrics: Option<CellMetrics>,
    hitbox: Option<Hitbox>,
    backgrounds: Vec<PaintQuad>,
    glyphs: Vec<(Point<Pixels>, ShapedLine)>,
    /// Dashed and dotted underlines, painted over the glyphs.
    decorations: Vec<PaintQuad>,
    overlays: Vec<PaintQuad>,
    overlay_glyphs: Vec<(Point<Pixels>, ShapedLine)>,
    /// Overlay scrollbar, painted last.
    scrollbar: Vec<PaintQuad>,
    /// Right-edge strip where the pointer operates the scrollbar.
    scrollbar_hitbox: Option<Hitbox>,
}

/// Style key for grouping adjacent cells into one shaped run.
#[derive(Clone, Copy, PartialEq)]
struct RunKey {
    fg: Hsla,
    bold: bool,
    italic: bool,
    underline: UnderlineKind,
    underline_color: Hsla,
    strikethrough: bool,
}

impl RunKey {
    fn plain(fg: Hsla, underline: UnderlineKind) -> Self {
        Self {
            fg,
            bold: false,
            italic: false,
            underline,
            underline_color: fg,
            strikethrough: false,
        }
    }
}

/// Underlines GPUI's text runs cannot draw (dashed, dotted), drawn as
/// short quads under `x` on a pattern anchored at `row_x`, so neighbouring
/// cells line up.
fn broken_underline(
    out: &mut Vec<PaintQuad>,
    kind: UnderlineKind,
    x: std::ops::Range<Pixels>,
    row_x: Pixels,
    y: Pixels,
    color: Hsla,
) {
    let (on, period) = match kind {
        UnderlineKind::Dotted => (px(1.), px(2.)),
        _ => (px(3.), px(5.)),
    };
    let mut start = row_x + period * ((x.start - row_x) / period).floor();
    while start < x.end {
        let (a, b) = (start.max(x.start), (start + on).min(x.end));
        if b > a {
            out.push(fill(Bounds::new(point(a, y), size(b - a, px(1.))), color));
        }
        start += period;
    }
}

struct Shaper<'a> {
    window: &'a mut Window,
    font: &'a Font,
    font_size: Pixels,
    metrics: CellMetrics,
}

impl Shaper<'_> {
    fn font_for(&self, key: &RunKey) -> Font {
        let mut f = self.font.clone();
        if key.bold {
            f.weight = FontWeight::BOLD;
        }
        if key.italic {
            f.style = FontStyle::Italic;
        }
        f
    }

    fn shape(&mut self, text: String, key: &RunKey, force_cells: bool) -> ShapedLine {
        let run = TextRun {
            len: text.len(),
            font: self.font_for(key),
            color: key.fg,
            background_color: None,
            underline: matches!(
                key.underline,
                UnderlineKind::Single | UnderlineKind::Double | UnderlineKind::Curly
            )
            .then_some(UnderlineStyle {
                color: Some(key.underline_color),
                thickness: px(1.),
                wavy: key.underline == UnderlineKind::Curly,
            }),
            strikethrough: key.strikethrough.then_some(StrikethroughStyle {
                color: Some(key.fg),
                thickness: px(1.),
            }),
        };
        self.window.text_system().shape_line(
            SharedString::from(text),
            self.font_size,
            &[run],
            force_cells.then_some(self.metrics.width),
        )
    }
}

fn key_for(cell: &Cell) -> RunKey {
    let mut fg = rgb_to_hsla(cell.foreground);
    if cell.style.faint {
        fg.a *= 0.6;
    }
    RunKey {
        fg,
        bold: cell.style.bold,
        italic: cell.style.italic,
        underline: cell.style.underline,
        underline_color: cell.style.underline_color.map_or(fg, rgb_to_hsla),
        strikethrough: cell.style.strikethrough,
    }
}

fn compute_metrics(window: &mut Window, font: &Font, font_size: Pixels) -> CellMetrics {
    let scale = window.scale_factor();
    let ts = window.text_system();
    let font_id = ts.resolve_font(font);
    let advance = ts
        .advance(font_id, font_size, 'm')
        .map(|s| s.width)
        .unwrap_or(font_size * 0.6);
    let ascent = ts.ascent(font_id, font_size);
    // Snap to whole device pixels so cell edges never blur or drift.
    let snap = |v: Pixels| px(((f32::from(v) * scale).round().max(1.)) / scale);
    CellMetrics {
        width: snap(advance),
        height: snap(font_size * 1.3),
        ascent,
        descent: ts.descent(font_id, font_size),
    }
}

impl Element for TerminalElement {
    type RequestLayoutState = ();
    type PrepaintState = Frame;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _rl: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Frame {
        let view = self.view.read(cx);
        let font = view.font.clone();
        let font_size = view.font_size;
        let snapshot: Option<Arc<RenderSnapshot>> = view.snapshot.clone();
        let marked = view.marked_text.clone();
        let error = view.error.clone();
        let focused = view.focus_handle_ref().is_focused(window);

        let metrics = compute_metrics(window, &font, font_size);
        let origin = bounds.origin + point(PADDING, PADDING);
        let content = bounds.size - size(PADDING * 2., PADDING * 2.);
        let grid = GridSize {
            cols: (f32::from(content.width) / f32::from(metrics.width))
                .floor()
                .clamp(2., 2000.) as u16,
            rows: (f32::from(content.height) / f32::from(metrics.height))
                .floor()
                .clamp(1., 1000.) as u16,
        };
        let layout = Layout {
            bounds,
            origin,
            metrics,
            scale: window.scale_factor(),
        };
        // Only touch the view when geometry changed: updating an entity
        // marks it dirty and would schedule another frame forever.
        if !self.view.read(cx).layout_matches(grid, &layout) {
            self.view.update(cx, |v, _| v.set_layout(grid, layout));
        }

        let mut frame = Frame {
            metrics: Some(metrics),
            hitbox: Some(window.insert_hitbox(bounds, HitboxBehavior::Normal)),
            ..Frame::default()
        };
        let mut shaper = Shaper {
            window,
            font: &font,
            font_size,
            metrics,
        };
        let cell_origin = |col: usize, row: usize| {
            origin + point(metrics.width * col as f32, metrics.height * row as f32)
        };

        if let Some(err) = error {
            let key = RunKey::plain(gpui::red(), UnderlineKind::None);
            let line = shaper.shape(err.replace('\n', " "), &key, false);
            frame.glyphs.push((origin, line));
            return frame;
        }
        let Some(snap) = snapshot else { return frame };
        // At an integrated prompt the input editor is drawn into the grid.
        let composed = self.view.read(cx).compose_editor(&snap);
        let (lines, cursor) = match &composed {
            Some(c) => (c.lines.as_slice(), c.cursor),
            None => (snap.lines.as_slice(), snap.cursor),
        };

        let default_bg = rgb_to_hsla(snap.default_background);
        // Where GPUI draws text underlines (below the baseline), so dashed
        // ones sit at the same height.
        let underline_y = (metrics.height - metrics.ascent - metrics.descent) / 2.
            + metrics.ascent
            + metrics.descent * 0.618;
        let block_cursor = cursor.filter(|c| focused && c.shape == CursorShape::Block);

        for (row, line) in lines.iter().enumerate() {
            // --- Backgrounds: merge equal neighbours into one quad. ---
            let cells = &line.cells;
            let mut col = 0;
            while col < cells.len() {
                let Some(bg) = cells[col].background else {
                    col += 1;
                    continue;
                };
                let start = col;
                while col < cells.len() && cells[col].background == Some(bg) {
                    col += 1;
                }
                frame.backgrounds.push(fill(
                    Bounds::new(
                        cell_origin(start, row),
                        size(metrics.width * (col - start) as f32, metrics.height),
                    ),
                    rgb_to_hsla(bg),
                ));
            }

            // --- Glyphs. ---
            let mut run = String::new();
            let mut run_key: Option<RunKey> = None;
            let mut run_start = 0usize;
            let flush = |run: &mut String,
                         run_key: &mut Option<RunKey>,
                         run_start: usize,
                         shaper: &mut Shaper,
                         frame: &mut Frame| {
                if let Some(key) = run_key.take()
                    && !run.trim_end().is_empty()
                {
                    let shaped = shaper.shape(std::mem::take(run), &key, true);
                    frame.glyphs.push((cell_origin(run_start, row), shaped));
                }
                run.clear();
            };

            for (col, cell) in cells.iter().enumerate() {
                let is_cursor =
                    block_cursor.is_some_and(|c| c.row as usize == row && c.col as usize == col);
                let blank = cell.text.is_empty() || cell.style.invisible;
                if cell.width == CellWidth::WideContinuation || (blank && !is_cursor) {
                    flush(&mut run, &mut run_key, run_start, &mut shaper, &mut frame);
                    continue;
                }
                if !blank
                    && matches!(
                        cell.style.underline,
                        UnderlineKind::Dashed | UnderlineKind::Dotted
                    )
                {
                    let at = cell_origin(col, row);
                    let cells = if cell.width == CellWidth::WideLeading {
                        2.
                    } else {
                        1.
                    };
                    let key = key_for(cell);
                    broken_underline(
                        &mut frame.decorations,
                        cell.style.underline,
                        at.x..at.x + metrics.width * cells,
                        origin.x,
                        at.y + underline_y,
                        key.underline_color,
                    );
                }
                let simple =
                    cell.width == CellWidth::Single && !is_cursor && cell.text.chars().count() == 1;
                if simple {
                    let key = key_for(cell);
                    if run_key != Some(key) {
                        flush(&mut run, &mut run_key, run_start, &mut shaper, &mut frame);
                        run_key = Some(key);
                        run_start = col;
                    }
                    run.push_str(&cell.text);
                    continue;
                }
                flush(&mut run, &mut run_key, run_start, &mut shaper, &mut frame);
                if blank {
                    continue;
                }
                let mut key = key_for(cell);
                if is_cursor {
                    key.fg = default_bg;
                }
                let shaped = shaper.shape(cell.text.clone(), &key, false);
                frame.glyphs.push((cell_origin(col, row), shaped));
            }
            flush(&mut run, &mut run_key, run_start, &mut shaper, &mut frame);
        }

        // --- Cursor. ---
        if let Some(c) = cursor {
            let wide = lines
                .get(c.row as usize)
                .and_then(|l| l.cells.get(c.col as usize))
                .is_some_and(|cell| cell.width == CellWidth::WideLeading);
            let w = if wide {
                metrics.width * 2.
            } else {
                metrics.width
            };
            let at = cell_origin(c.col as usize, c.row as usize);
            let color = c
                .color
                .map_or_else(|| rgb_to_hsla(snap.default_foreground), rgb_to_hsla);
            let thick = px(2.);
            match (focused, c.shape) {
                (true, CursorShape::Block) => {
                    frame
                        .backgrounds
                        .push(fill(Bounds::new(at, size(w, metrics.height)), color));
                }
                (true, CursorShape::Bar) => {
                    frame
                        .overlays
                        .push(fill(Bounds::new(at, size(thick, metrics.height)), color));
                }
                (true, CursorShape::Underline) => frame.overlays.push(fill(
                    Bounds::new(at + point(px(0.), metrics.height - thick), size(w, thick)),
                    color,
                )),
                _ => {
                    // Unfocused or hollow: outline.
                    frame.overlays.push(gpui::outline(
                        Bounds::new(at, size(w, metrics.height)),
                        color,
                        gpui::BorderStyle::Solid,
                    ));
                }
            }

            // --- IME composition, drawn over the cursor position. ---
            if let Some(text) = marked.filter(|_| composed.is_none()) {
                let key =
                    RunKey::plain(rgb_to_hsla(snap.default_foreground), UnderlineKind::Single);
                let shaped = shaper.shape(text, &key, false);
                frame.overlays.push(fill(
                    Bounds::new(at, size(shaped.width.max(metrics.width), metrics.height)),
                    default_bg,
                ));
                frame.overlay_glyphs.push((at, shaped));
            }
        }

        self.prepaint_scrollbar(&snap, &mut frame, window, cx);

        tracing::debug!(
            generation = snap.generation,
            epoch = snap.layout_epoch,
            snap_cols = snap.size.cols,
            snap_rows = snap.size.rows,
            grid_cols = grid.cols,
            grid_rows = grid.rows,
            glyph_runs = frame.glyphs.len(),
            bg_quads = frame.backgrounds.len(),
            cursor = ?cursor.map(|c| (c.col, c.row)),
            "frame"
        );
        frame
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _rl: &mut (),
        frame: &mut Frame,
        window: &mut Window,
        cx: &mut App,
    ) {
        crate::startup::mark(crate::startup::Mark::FirstFrame);
        let focus = self.view.read(cx).focus_handle_ref().clone();
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.view.clone()),
            cx,
        );
        if let Some(hitbox) = frame.hitbox.take() {
            let bar = frame.scrollbar_hitbox.take();
            self.paint_mouse_handlers(hitbox, bar, window, cx);
        }
        let Some(metrics) = frame.metrics else { return };
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for q in frame.backgrounds.drain(..) {
                window.paint_quad(q);
            }
            for (origin, line) in &frame.glyphs {
                let _ = line.paint(*origin, metrics.height, window, cx);
            }
            for q in frame.decorations.drain(..) {
                window.paint_quad(q);
            }
            for q in frame.overlays.drain(..) {
                window.paint_quad(q);
            }
            for (origin, line) in &frame.overlay_glyphs {
                let _ = line.paint(*origin, metrics.height, window, cx);
            }
            for q in frame.scrollbar.drain(..) {
                window.paint_quad(q);
            }
        });
    }
}
