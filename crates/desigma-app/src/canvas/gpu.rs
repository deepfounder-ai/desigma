//! Canvas rendering on the GPU (`desigma-gpu`): the visible page is compiled
//! to a frame while the UI is painted and drawn by an egui paint callback.
//! Pan and zoom only change the view transform: geometry is cached per node,
//! nothing is re-rasterised on the CPU. A frame identical to the one on the
//! GPU is drawn again as it is. A frame is compiled with a margin of page
//! around the viewport. During a zoom gesture it is shown scaled, and during a
//! pan translated (one transform, [`present_view`]), until the view has been
//! still for [`ZOOM_SETTLE`] (the same idea as the CPU tiles). So scrolling up,
//! down, left and right never waits for a compile, and a scroll does not start
//! with one: the frame at rest already has its margin.
//!
//! The CPU tile path (`tiles.rs`) stays the fallback: it is used when the GPU
//! cannot be initialised, when "Use GPU rendering" is off, and for
//! `--screenshot` unless `--gpu` is given (pixel diffs must be deterministic).

use super::tiles::ZOOM_SETTLE;
use crate::app::App;
use desigma_doc::NodeId;
use desigma_doc::Vec2;
use desigma_gpu::{Canvas, Frame, PresentView, SceneCompiler};
use desigma_render::Viewport;
use eframe::egui_wgpu;
use egui::{Rect as ERect, Ui};
use std::sync::Arc;
use std::time::Duration;

/// Most pixels a frame with a margin may have (the margin shrinks to fit).
const PAD_AREA: f32 = 14.0e6;
/// Smallest margin worth rendering, in device pixels.
const PAD_MIN: f32 = 32.0;
/// Share of the viewport a pan may leave uncovered before the frame is refreshed.
const BLANK_MAX: f32 = 0.25;
/// Seconds between two refreshes while a pan is still going.
const PAN_REFRESH: f64 = 0.5;
/// Margin, in device pixels, that lets a slow page keep its frame after a pan.
const KEEP_MARGIN: f32 = 128.0;
/// Compile time, in milliseconds, from which a page counts as slow to draw.
const HEAVY_MS: f32 = 5.0;

/// Everything the rendered page texture depends on.
#[derive(Clone, Copy, PartialEq)]
struct FrameKey {
    rev: u64,
    page: NodeId,
    offset: (f32, f32),
    zoom: f32,
    ppp: f32,
    size: (u32, u32),
    fonts: usize,
}

/// Same document, pixels and fonts: only the viewport may differ.
fn same_picture(a: &FrameKey, b: &FrameKey) -> bool {
    a.rev == b.rev && a.page == b.page && a.ppp == b.ppp && a.fonts == b.fonts
}

/// The viewport with a margin of page around it, so a pan can slide inside the texture.
/// The margin is whole device pixels, which keeps the viewport texel-exact in the centre.
fn padded_target(screen: &FrameKey, max_texture: u32) -> FrameKey {
    let (w, h) = (screen.size.0 as f32, screen.size.1 as f32);
    let room = (max_texture.saturating_sub(screen.size.0.max(screen.size.1)) / 2) as f32;
    let mut pad = (w.min(h) * 0.5).min(room).floor();
    while pad >= PAD_MIN && (w + 2.0 * pad) * (h + 2.0 * pad) > PAD_AREA {
        pad = (pad * 0.9).floor();
    }
    if pad < PAD_MIN {
        return *screen;
    }
    let k = (screen.zoom * screen.ppp).max(1e-4);
    FrameKey {
        offset: (screen.offset.0 - pad / k, screen.offset.1 - pad / k),
        size: (screen.size.0 + 2 * pad as u32, screen.size.1 + 2 * pad as u32),
        ..*screen
    }
}

/// How the texture rendered for `tex` maps onto the viewport `screen`. One transform for
/// both gestures: a zoom scales it (about the cursor, through the offset change) and a pan
/// translates it. The shader draws nothing outside the texture.
fn present_view(tex: &FrameKey, screen: &FrameKey) -> PresentView {
    let k = tex.zoom * tex.ppp;
    let s = tex.zoom / screen.zoom;
    let (tw, th) = (tex.size.0.max(1) as f32, tex.size.1.max(1) as f32);
    PresentView {
        scale: [screen.size.0 as f32 / tw * s, screen.size.1 as f32 / th * s],
        offset: [(screen.offset.0 - tex.offset.0) * k / tw, (screen.offset.1 - tex.offset.1) * k / th],
    }
}

/// Screen uv span (start, end) the texture covers along one axis.
fn span(scale: f32, offset: f32) -> (f32, f32) {
    if scale <= 0.0 {
        return (0.0, 0.0);
    }
    (-offset / scale, (1.0 - offset) / scale)
}

/// Share of the screen, along its worse axis, that the texture does not reach.
fn uncovered(v: &PresentView) -> f32 {
    let axis = |scale: f32, offset: f32| {
        let (lo, hi) = span(scale, offset);
        1.0 - (hi.min(1.0) - lo.max(0.0)).max(0.0)
    };
    axis(v.scale[0], v.offset[0]).max(axis(v.scale[1], v.offset[1]))
}

/// Device pixels of texture left past the nearest screen edge (negative once an edge is uncovered).
fn margin(v: &PresentView, size: (u32, u32)) -> f32 {
    let axis = |scale: f32, offset: f32, len: u32| {
        let (lo, hi) = span(scale, offset);
        (-lo).min(hi - 1.0) * len as f32
    };
    axis(v.scale[0], v.offset[0], size.0).min(axis(v.scale[1], v.offset[1], size.1))
}

/// The view with its shift rounded to whole device pixels of `tex`, so it is sharp.
fn snapped(v: PresentView, tex: &FrameKey) -> PresentView {
    let snap = |o: f32, len: u32| (o * len as f32).round() / len.max(1) as f32;
    PresentView { scale: v.scale, offset: [snap(v.offset[0], tex.size.0), snap(v.offset[1], tex.size.1)] }
}

/// The shift is whole device pixels already.
fn aligned(v: &PresentView, tex: &FrameKey) -> bool {
    let whole = |o: f32, len: u32| ((o * len as f32) - (o * len as f32).round()).abs() < 0.02;
    whole(v.offset[0], tex.size.0) && whole(v.offset[1], tex.size.1)
}

/// The frame the renderer's output holds.
#[derive(Clone, Copy)]
struct Out {
    key: FrameKey,
    /// No stale geometry, so it can be drawn again as it is.
    complete: bool,
    /// When it was compiled (egui time).
    at: f64,
}

enum Plan {
    Keep(PresentView),
    Compile(FrameKey),
}

struct PlanCtx {
    now: f64,
    gesturing: bool,
    /// The last compile was slow, so page edits and a still view skip the margin work.
    heavy: bool,
    max_texture: u32,
}

/// What to draw for `key`: the frame on the GPU moved or scaled, or a new one.
///
/// A frame is compiled with a margin, so a pan only slides it and a scroll starts without a
/// compile. A zoom scales it. Both keep going until the view has been still for
/// [`ZOOM_SETTLE`], except that a long pan refreshes the frame once too much of the viewport
/// is uncovered. A slow page keeps its frame after a pan (shifted to whole pixels) rather than
/// compiling again, so the next scroll does not start with a freeze.
fn plan(out: Option<&Out>, key: FrameKey, c: &PlanCtx) -> Plan {
    let target = || padded_target(&key, c.max_texture);
    let Some(o) = out else { return Plan::Compile(target()) };
    if !same_picture(&o.key, &key) {
        // an edit: a slow page redraws just the viewport so a drag does not pay for the margin
        return Plan::Compile(if c.heavy { key } else { target() });
    }
    let view = present_view(&o.key, &key);
    let same_zoom = o.key.zoom == key.zoom;
    if c.gesturing {
        if same_zoom && uncovered(&view) > BLANK_MAX && c.now - o.at > PAN_REFRESH {
            return Plan::Compile(target());
        }
        return Plan::Keep(view);
    }
    if o.complete && same_zoom && uncovered(&view) <= 0.0 {
        if aligned(&view, &o.key) {
            return Plan::Keep(view);
        }
        if c.heavy && margin(&view, key.size) >= KEEP_MARGIN {
            return Plan::Keep(snapped(view, &o.key));
        }
    }
    Plan::Compile(target())
}
/// App-side GPU state.
pub struct GpuView {
    /// Preferences -> "Use GPU rendering".
    pub pref: bool,
    /// The device and renderer initialised.
    pub available: bool,
    max_texture: u32,
    compiler: SceneCompiler,
    /// The frame the renderer's output holds (the viewport, usually with a margin).
    out: Option<Out>,
    /// A viewport has been painted, so the next change is a user gesture (not the first frame).
    tracked: bool,
    /// Viewport at the last paint, and when it last moved (pan and zoom gesture detection).
    last_offset: (f32, f32),
    last_zoom: f32,
    view_changed_at: Option<f64>,
    /// Milliseconds the last frame took to compile (CPU side).
    pub last_compile_ms: f32,
    pub last_stats: Option<desigma_gpu::FrameStats>,
}

impl Default for GpuView {
    fn default() -> Self {
        let mut compiler = SceneCompiler::new();
        // re-flattening curves for a new zoom level may take at most this long per frame
        compiler.geom.budget = Some(Duration::from_millis(6));
        Self {
            pref: true,
            available: false,
            max_texture: 0,
            compiler,
            out: None,
            tracked: false,
            last_offset: (0.0, 0.0),
            last_zoom: 0.0,
            view_changed_at: None,
            last_compile_ms: 0.0,
            last_stats: None,
        }
    }
}

impl GpuView {
    /// Whether the canvas is drawn by the GPU right now.
    pub fn active(&self) -> bool {
        self.pref && self.available
    }

    /// Forgets cached geometry (the document was replaced).
    pub fn reset(&mut self) {
        self.compiler.geom.clear();
        self.out = None;
    }

    /// Largest texture edge the device supports.
    pub fn set_max_texture(&mut self, max: u32) {
        self.compiler.opts.max_texture = max;
        self.max_texture = max;
    }
}

struct Cb {
    /// `None`: draw the renderer's current output again.
    frame: Option<Arc<Frame>>,
    view: PresentView,
}

impl egui_wgpu::CallbackTrait for Cb {
    fn prepare(
        &self,
        device: &egui_wgpu::wgpu::Device,
        queue: &egui_wgpu::wgpu::Queue,
        _screen: &egui_wgpu::ScreenDescriptor,
        encoder: &mut egui_wgpu::wgpu::CommandEncoder,
        resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<egui_wgpu::wgpu::CommandBuffer> {
        if let Some(c) = resources.get_mut::<Canvas>() {
            if let Some(frame) = &self.frame {
                c.prepare(device, encoder, frame);
            }
            c.set_view(queue, self.view);
        }
        Vec::new()
    }

    fn paint(&self, _info: egui::PaintCallbackInfo, pass: &mut egui_wgpu::wgpu::RenderPass<'static>, resources: &egui_wgpu::CallbackResources) {
        if let Some(c) = resources.get::<Canvas>() {
            c.paint(pass);
        }
    }
}

impl App {
    /// Preferences -> "Use GPU rendering": switches between the GPU canvas and the CPU tiles.
    pub fn toggle_gpu(&mut self) {
        if !self.canvas.gpu.available {
            self.show_toast("GPU rendering is not available on this system", true);
            return;
        }
        self.canvas.gpu.pref = !self.canvas.gpu.pref;
        let on = self.canvas.gpu.pref;
        if let Some(lib) = &self.lib {
            if let Err(e) = crate::comments::settings::save_flag(lib.root(), "use_gpu", on) {
                self.show_toast(e, true);
            }
        }
        // the tile cache may be stale after a long GPU session
        self.canvas.tiles.invalidate_all();
    }
}

/// Creates the GPU renderer on eframe's device. Returns false (and the app keeps
/// using the CPU tiles) when that is not possible.
pub fn init(rs: &egui_wgpu::RenderState) -> Option<u32> {
    match Canvas::new(&rs.device, &rs.queue, rs.target_format, 1) {
        Ok(c) => {
            let max = c.max_texture_dimension();
            rs.renderer.write().callback_resources.insert(c);
            Some(max)
        }
        Err(e) => {
            eprintln!("desigma: GPU rendering unavailable, using the CPU renderer ({e})");
            None
        }
    }
}

/// Paints the page with the GPU into `rect`; false when the CPU path must do it.
pub fn paint(app: &mut App, ui: &Ui, rect: ERect) -> bool {
    if !app.canvas.gpu.active() {
        return false;
    }
    let ppp = ui.ctx().pixels_per_point();
    let size = ((rect.width() * ppp).round().max(1.0) as u32, (rect.height() * ppp).round().max(1.0) as u32);
    if size.0 > app.canvas.gpu.max_texture.max(1) || size.1 > app.canvas.gpu.max_texture.max(1) {
        return false;
    }
    let rev = super::tiles::take_rev(app);
    let start = std::time::Instant::now();
    let vp = Viewport { offset: app.view.offset, zoom: app.view.zoom, dpr: ppp };
    let page = app.page;
    let key = FrameKey { rev, page, offset: (vp.offset.x, vp.offset.y), zoom: vp.zoom, ppp, size, fonts: desigma_render::font_generation() };
    let now = ui.input(|i| i.time);
    let bg = super::tiles::page_background(app);
    let board = app.is_board();
    let c = &mut app.canvas;
    let g = &mut c.gpu;
    if g.tracked && (key.zoom != g.last_zoom || key.offset != g.last_offset) {
        g.view_changed_at = Some(now);
    }
    g.last_zoom = key.zoom;
    g.last_offset = key.offset;
    g.tracked = true;
    let gesturing = g.view_changed_at.is_some_and(|t| now - t < ZOOM_SETTLE);
    let ctx = PlanCtx { now, gesturing, heavy: g.last_compile_ms > HEAVY_MS, max_texture: g.max_texture };
    let painter = ui.painter().with_clip_rect(rect);
    let (frame, view) = match plan(g.out.as_ref(), key, &ctx) {
        Plan::Keep(view) => (None, view),
        Plan::Compile(target) => {
            let doc = c.motion.document(app.motion.enabled, &app.doc);
            let target_vp = Viewport { offset: Vec2::new(target.offset.0, target.offset.1), zoom: target.zoom, dpr: target.ppp };
            let frame = g.compiler.compile(doc, page, rev, &target_vp, target.size);
            g.last_stats = Some(frame.stats());
            g.last_compile_ms = start.elapsed().as_secs_f32() * 1000.0;
            let complete = g.compiler.geom.stale_hits == 0;
            g.out = Some(Out { key: target, complete, at: now });
            if !complete && !gesturing {
                // some meshes still have the previous zoom's flattening: refine next frame
                ui.ctx().request_repaint();
            }
            (Some(Arc::new(frame)), present_view(&target, &key))
        }
    };
    if uncovered(&view) > 0.0 && !board {
        // what the cached frame does not cover (zoom scale, or a pan past the texture)
        painter.rect_filled(rect, 0.0, bg);
    }
    if gesturing {
        let idle = now - g.view_changed_at.unwrap_or(now);
        ui.ctx().request_repaint_after(Duration::from_secs_f64((ZOOM_SETTLE - idle).max(0.0) + 0.005));
    }
    painter.add(egui_wgpu::Callback::new_paint_callback(rect, Cb { frame, view }));
    c.last_render_ms = start.elapsed().as_secs_f32() * 1000.0;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: (u32, u32) = (1000, 800);

    fn key(ox: f32, oy: f32, zoom: f32) -> FrameKey {
        FrameKey { rev: 1, page: NodeId(1), offset: (ox, oy), zoom, ppp: 1.0, size: SCREEN, fonts: 0 }
    }

    fn ctx(gesturing: bool, heavy: bool, now: f64) -> PlanCtx {
        PlanCtx { now, gesturing, heavy, max_texture: 8192 }
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-4
    }

    /// The frame a first paint of `key` compiles, as the GPU would hold it.
    fn held(key: FrameKey) -> Out {
        Out { key: padded_target(&key, 8192), complete: true, at: 0.0 }
    }

    #[test]
    fn the_first_frame_has_a_margin() {
        let Plan::Compile(t) = plan(None, key(0.0, 0.0, 1.0), &ctx(false, false, 0.0)) else { panic!("compiles") };
        assert!(t.size.0 > SCREEN.0 && t.size.1 > SCREEN.1);
        assert!(close(t.offset.0, -((t.size.0 - SCREEN.0) as f32) / 2.0));
    }

    #[test]
    fn the_margin_shrinks_to_the_pixel_budget_and_the_device() {
        let big = FrameKey { size: (3840, 2160), ..key(0.0, 0.0, 1.0) };
        let t = padded_target(&big, 16384);
        assert!(t.size.0 > 3840 && (t.size.0 * t.size.1) as f32 <= PAD_AREA);
        assert_eq!(padded_target(&big, 3840).size, big.size, "no room on the device");
    }

    #[test]
    fn a_fresh_frame_is_drawn_texel_exact_at_rest() {
        let k = key(10.0, 20.0, 1.0);
        let Plan::Keep(v) = plan(Some(&held(k)), k, &ctx(false, false, 5.0)) else { panic!("kept") };
        assert!(aligned(&v, &held(k).key) && uncovered(&v) == 0.0);
        let exact = Out { key: k, complete: true, at: 0.0 };
        let Plan::Keep(v) = plan(Some(&exact), k, &ctx(false, true, 5.0)) else { panic!("kept") };
        assert!(v == PresentView::IDENTITY);
    }

    #[test]
    fn a_pan_slides_the_frame_in_every_direction_without_compiling() {
        let out = held(key(0.0, 0.0, 1.0));
        for (dx, dy) in [(120.0, 0.0), (-120.0, 0.0), (0.0, 90.0), (0.0, -90.0)] {
            let Plan::Keep(v) = plan(Some(&out), key(dx, dy, 1.0), &ctx(true, false, 0.1)) else { panic!("slides {dx} {dy}") };
            assert!(uncovered(&v) == 0.0, "still covered {dx} {dy}");
        }
    }

    #[test]
    fn a_long_pan_refreshes_the_frame_but_not_every_tick() {
        let out = held(key(0.0, 0.0, 1.0));
        let far = key(900.0, 0.0, 1.0);
        assert!(matches!(plan(Some(&out), far, &ctx(true, false, 0.1)), Plan::Keep(_)), "too soon");
        assert!(matches!(plan(Some(&out), far, &ctx(true, false, 1.0)), Plan::Compile(_)));
    }

    #[test]
    fn a_zoom_gesture_scales_the_frame_whatever_its_margin() {
        let out = held(key(10.0, 20.0, 1.0));
        let Plan::Keep(v) = plan(Some(&out), key(10.0, 20.0, 2.0), &ctx(true, false, 9.0)) else { panic!("scaled") };
        assert!(close(v.scale[0], SCREEN.0 as f32 / out.key.size.0 as f32 * 0.5));
        assert!(matches!(plan(Some(&out), key(10.0, 20.0, 2.0), &ctx(false, false, 9.0)), Plan::Compile(_)), "redrawn once still");
    }

    #[test]
    fn an_edit_recompiles_and_a_slow_page_skips_the_margin() {
        let out = held(key(0.0, 0.0, 1.0));
        let edited = FrameKey { rev: 2, ..key(0.0, 0.0, 1.0) };
        let Plan::Compile(t) = plan(Some(&out), edited, &ctx(false, false, 1.0)) else { panic!("compiles") };
        assert!(t.size.0 > SCREEN.0);
        let Plan::Compile(t) = plan(Some(&out), edited, &ctx(false, true, 1.0)) else { panic!("compiles") };
        assert_eq!(t.size, SCREEN);
    }

    #[test]
    fn a_slow_page_keeps_its_frame_after_a_pan_and_a_quick_one_recentres() {
        let out = held(key(0.0, 0.0, 1.0));
        let moved = key(100.3, 40.6, 1.0);
        let Plan::Keep(v) = plan(Some(&out), moved, &ctx(false, true, 5.0)) else { panic!("kept") };
        assert!(aligned(&v, &out.key), "shifted to whole pixels");
        assert!(matches!(plan(Some(&out), moved, &ctx(false, false, 5.0)), Plan::Compile(_)));
        let edge = key(out.key.size.0 as f32, 0.0, 1.0);
        assert!(matches!(plan(Some(&out), edge, &ctx(false, true, 5.0)), Plan::Compile(_)), "margin used up");
    }

    #[test]
    fn stale_geometry_is_refined_when_the_view_is_still() {
        let k = key(0.0, 0.0, 1.0);
        let out = Out { complete: false, ..held(k) };
        assert!(matches!(plan(Some(&out), k, &ctx(false, true, 5.0)), Plan::Compile(_)));
        assert!(matches!(plan(Some(&out), k, &ctx(true, true, 5.0)), Plan::Keep(_)));
    }
}
