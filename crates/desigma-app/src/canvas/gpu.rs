//! Canvas rendering on the GPU (`desigma-gpu`): the visible page is compiled
//! to a frame while the UI is painted and drawn by an egui paint callback.
//! Pan and zoom only change the view transform: geometry is cached per node,
//! nothing is re-rasterised on the CPU. A frame identical to the one on the
//! GPU is drawn again as it is. During a zoom gesture the last frame is shown
//! scaled, and during a pan the last frame is shown translated, until the view
//! has been still for [`ZOOM_SETTLE`] (the same idea as the CPU tiles). A pan
//! compiles a padded frame once, then slides that texture on the GPU so
//! scrolling up, down, left and right does not re-tessellate every tick.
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

/// Device pixels of page rendered past each edge of the viewport while panning.
const PAN_PAD: f32 = 256.0;
/// How far an exact (unpadded) frame may slide, in device pixels, before a new one is compiled.
const PAN_SLACK: f32 = 96.0;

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

impl FrameKey {
    /// How the texture rendered for `self` maps onto the viewport of `now` when both are the
    /// same size (zoom gesture: scale, and the offset change that keeps the cursor still).
    fn view_for(&self, now: &FrameKey) -> PresentView {
        let k = self.zoom * self.ppp;
        let shift = |d: f32, size: u32| d * k / size.max(1) as f32;
        let s = self.zoom / now.zoom;
        PresentView { scale: [s, s], offset: [shift(now.offset.0 - self.offset.0, now.size.0), shift(now.offset.1 - self.offset.1, now.size.1)] }
    }
}

/// Same document, pixels and fonts: only the viewport may differ.
fn same_picture(a: &FrameKey, b: &FrameKey) -> bool {
    a.rev == b.rev && a.page == b.page && a.ppp == b.ppp && a.fonts == b.fonts
}

/// A viewport texture large enough that a pan can slide inside it.
fn padded_target(screen: &FrameKey, max_texture: u32) -> FrameKey {
    let room_x = max_texture.saturating_sub(screen.size.0) / 2;
    let room_y = max_texture.saturating_sub(screen.size.1) / 2;
    let pad = PAN_PAD.min(room_x as f32).min(room_y as f32).max(0.0);
    if pad < 32.0 {
        return *screen;
    }
    let k = (screen.zoom * screen.ppp).max(1e-4);
    FrameKey {
        offset: (screen.offset.0 - pad / k, screen.offset.1 - pad / k),
        size: ((screen.size.0 as f32 + pad * 2.0).round() as u32, (screen.size.1 as f32 + pad * 2.0).round() as u32),
        ..*screen
    }
}

/// How to show `tex` inside `screen` while panning at the same zoom.
///
/// `None` when the viewport would leave the texture (past [`PAN_SLACK`] when the texture is
/// only the viewport). The shader draws nothing outside the texture, so a small slack shows
/// the page background instead of compiling a new frame on every tick.
fn pan_view(tex: &FrameKey, screen: &FrameKey) -> Option<PresentView> {
    if !same_picture(tex, screen) || tex.zoom != screen.zoom {
        return None;
    }
    let k = tex.zoom * tex.ppp;
    let dx = (screen.offset.0 - tex.offset.0) * k;
    let dy = (screen.offset.1 - tex.offset.1) * k;
    let (tw, th) = (tex.size.0 as f32, tex.size.1 as f32);
    let (sw, sh) = (screen.size.0 as f32, screen.size.1 as f32);
    if tw < 1.0 || th < 1.0 {
        return None;
    }
    let spare_x = (tw - sw).max(0.0);
    let spare_y = (th - sh).max(0.0);
    let slack_x = if spare_x > 1.0 { 0.0 } else { PAN_SLACK };
    let slack_y = if spare_y > 1.0 { 0.0 } else { PAN_SLACK };
    if dx < -slack_x || dy < -slack_y || dx + sw > tw + slack_x || dy + sh > th + slack_y {
        return None;
    }
    Some(PresentView { scale: [sw / tw, sh / th], offset: [dx / tw, dy / th] })
}

/// The cached texture is the viewport itself, at a different zoom.
fn zoom_reuse(tex: FrameKey, screen: FrameKey) -> bool {
    tex.zoom != screen.zoom && tex.size == screen.size && FrameKey { offset: tex.offset, zoom: tex.zoom, ..screen } == tex
}

/// App-side GPU state.
pub struct GpuView {
    /// Preferences -> "Use GPU rendering".
    pub pref: bool,
    /// The device and renderer initialised.
    pub available: bool,
    max_texture: u32,
    compiler: SceneCompiler,
    /// The frame the renderer's output holds (the viewport, or a padded pan frame).
    out: Option<FrameKey>,
    /// `out` has no stale geometry, so it can be drawn again as it is.
    complete: bool,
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
            complete: false,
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
    let max_texture = g.max_texture;
    // Decide before compiling: a match borrow cannot also mutably use the compiler.
    let plan = match g.out {
        Some(out) if out == key && g.complete => Plan::Keep(PresentView::IDENTITY),
        // Zoom: the last viewport frame, scaled, until the zoom is still.
        Some(out) if gesturing && zoom_reuse(out, key) => Plan::Keep(out.view_for(&key)),
        // Pan: slide a padded texture. An exact frame is replaced by one on the first
        // tick, so the scroll reveals pixels that were already drawn. When the device
        // cannot pad, the exact frame still slides by PAN_SLACK.
        Some(out) if gesturing && out.zoom == key.zoom => {
            let padded = padded_target(&key, max_texture);
            let spare = out.size.0 > key.size.0 + 1 || out.size.1 > key.size.1 + 1;
            match pan_view(&out, &key) {
                Some(view) if spare || padded.size == key.size => Plan::Keep(view),
                _ => Plan::Compile(padded),
            }
        }
        _ => Plan::Compile(key),
    };
    let painter = ui.painter().with_clip_rect(rect);
    let (frame, view) = match plan {
        Plan::Keep(view) => (None, view),
        Plan::Compile(target) => {
            let doc = c.motion.document(app.motion.enabled, &app.doc);
            let target_vp = Viewport { offset: Vec2::new(target.offset.0, target.offset.1), zoom: target.zoom, dpr: target.ppp };
            let frame = g.compiler.compile(doc, page, rev, &target_vp, target.size);
            g.last_stats = Some(frame.stats());
            g.last_compile_ms = start.elapsed().as_secs_f32() * 1000.0;
            g.out = Some(target);
            g.complete = g.compiler.geom.stale_hits == 0;
            if !g.complete && !gesturing {
                // some meshes still have the previous zoom's flattening: refine next frame
                ui.ctx().request_repaint();
            }
            let view = pan_view(&target, &key).unwrap_or(PresentView::IDENTITY);
            (Some(Arc::new(frame)), view)
        }
    };
    if view != PresentView::IDENTITY && !board {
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

enum Plan {
    Keep(PresentView),
    Compile(FrameKey),
}

#[cfg(test)]
mod tests {
    use super::*;
    use desigma_doc::NodeId;

    fn key(ox: f32, oy: f32, zoom: f32, size: (u32, u32)) -> FrameKey {
        FrameKey { rev: 1, page: NodeId(1), offset: (ox, oy), zoom, ppp: 1.0, size, fonts: 0 }
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-4
    }

    #[test]
    fn zoom_gesture_scales_the_cached_frame() {
        let cached = key(10.0, 20.0, 1.0, (1000, 800));
        let screen = key(10.0, 20.0, 2.0, (1000, 800));
        assert!(zoom_reuse(cached, screen));
        let view = cached.view_for(&screen);
        assert!(close(view.scale[0], 0.5) && close(view.scale[1], 0.5));
        assert!(close(view.offset[0], 0.0) && close(view.offset[1], 0.0));
    }

    #[test]
    fn padded_pan_frame_slides_until_the_margin_is_used_up() {
        let screen = key(0.0, 0.0, 1.0, (1000, 800));
        let tex = padded_target(&screen, 8192);
        assert_eq!(tex.size, (1000 + 512, 800 + 512));
        assert!(close(tex.offset.0, -PAN_PAD) && close(tex.offset.1, -PAN_PAD));
        let at_rest = pan_view(&tex, &screen).unwrap();
        assert!(close(at_rest.offset[0], PAN_PAD / tex.size.0 as f32));
        assert!(close(at_rest.scale[0], 1000.0 / tex.size.0 as f32));
        // 100px right, 40px down: still inside the pad
        let moved = pan_view(&tex, &key(100.0, 40.0, 1.0, (1000, 800))).unwrap();
        assert!(moved.offset[0] > at_rest.offset[0]);
        assert!(moved.offset[1] > at_rest.offset[1]);
        // past the pad on the right, and past it upward
        assert!(pan_view(&tex, &key(300.0, 0.0, 1.0, (1000, 800))).is_none());
        assert!(pan_view(&tex, &key(0.0, -300.0, 1.0, (1000, 800))).is_none());
    }

    #[test]
    fn an_exact_frame_slides_a_short_pan_in_every_direction() {
        let tex = key(0.0, 0.0, 1.0, (1000, 800));
        assert!(pan_view(&tex, &tex).unwrap() == PresentView::IDENTITY);
        assert!(pan_view(&tex, &key(40.0, 0.0, 1.0, (1000, 800))).is_some(), "right");
        assert!(pan_view(&tex, &key(-40.0, 0.0, 1.0, (1000, 800))).is_some(), "left");
        assert!(pan_view(&tex, &key(0.0, 40.0, 1.0, (1000, 800))).is_some(), "down");
        assert!(pan_view(&tex, &key(0.0, -40.0, 1.0, (1000, 800))).is_some(), "up");
        assert!(pan_view(&tex, &key(PAN_SLACK + 20.0, 0.0, 1.0, (1000, 800))).is_none());
    }
}
