//! Effects section of the inspector: the "+" menu, one row per effect (type dropdown,
//! settings button, eye, minus) and the settings popovers for every effect type.

use super::properties::{open_picker, title, Pane, PickTarget};
use crate::app::App;
use crate::icons::Icon;
use crate::theme;
use crate::widgets::field::{self, Prefix};
use crate::widgets::menu::{dropdown, popup_menu, MenuItem, MenuResult};
use crate::widgets::{self, popover};
use desigma_doc::motion::{self, first_drop_shadow, first_layer_blur, AnimProperty, AnimValue};
use desigma_doc::Vec2 as DVec2;
use desigma_doc::*;
use egui::{Color32, Id, Pos2, Rect, Ui, Vec2};

/// Which popover is open (shared with the stroke settings popover).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PopKind {
    Effect(usize),
    Stroke,
    /// Type settings of text layers: OpenType features and paragraph settings.
    TextDetails,
    /// Shared text style editor popover (opened from Styles list or Typography applied style).
    TextStyleEdit,
}

#[derive(Clone, Debug)]
pub struct PopState {
    pub kind: PopKind,
    pub anchor: Rect,
    pub ids: Vec<NodeId>,
}

/// Menu order (matches Figma's "+" menu and the type dropdown of a row).
pub const KINDS: [(&str, Icon); 7] = [
    ("Inner shadow", Icon::InnerShadow),
    ("Drop shadow", Icon::DropShadow),
    ("Layer blur", Icon::LayerBlur),
    ("Background blur", Icon::BackgroundBlur),
    ("Noise", Icon::Noise),
    ("Texture", Icon::Texture),
    ("Glass", Icon::Glass),
];

pub fn kind_of(e: &Effect) -> usize {
    match e {
        Effect::InnerShadow { .. } => 0,
        Effect::DropShadow { .. } => 1,
        Effect::LayerBlur { .. } => 2,
        Effect::BackgroundBlur { .. } => 3,
        Effect::Noise(_) => 4,
        Effect::Texture(_) => 5,
        Effect::Glass(_) => 6,
    }
}

pub fn set_visible(e: &mut Effect, v: bool) {
    match e {
        Effect::DropShadow { visible, .. }
        | Effect::InnerShadow { visible, .. }
        | Effect::LayerBlur { visible, .. }
        | Effect::BackgroundBlur { visible, .. } => *visible = v,
        Effect::Noise(n) => n.visible = v,
        Effect::Texture(t) => t.visible = v,
        Effect::Glass(g) => g.visible = v,
    }
}

/// A fresh effect of `kind` (index into [`KINDS`]).
pub fn default_effect(kind: usize, seed: u32) -> Effect {
    let shadow = |inner: bool| {
        let (color, offset, radius, spread, visible) = (Color::rgba(0, 0, 0, 64), DVec2::new(0.0, 4.0), 4.0, 0.0, true);
        if inner {
            Effect::InnerShadow { color, offset, radius, spread, visible }
        } else {
            Effect::DropShadow { color, offset, radius, spread, visible, show_behind: false }
        }
    };
    match kind {
        0 => shadow(true),
        1 => shadow(false),
        2 => Effect::LayerBlur { radius: 4.0, visible: true },
        3 => Effect::BackgroundBlur { radius: 4.0, visible: true },
        4 => Effect::Noise(NoiseEffect {
            mode: NoiseMode::Mono { color: Color::BLACK },
            size: 1.0,
            density: 0.5,
            opacity: 0.25,
            blend: BlendMode::Normal,
            seed,
            visible: true,
        }),
        5 => Effect::Texture(TextureEffect { size: 2.0, radius: 2.0, clip_to_shape: true, seed, visible: true }),
        _ => Effect::Glass(GlassEffect { light_angle: 315.0, light_intensity: 0.5, refraction: 0.5, depth: 10.0, dispersion: 0.25, frost: 4.0, visible: true }),
    }
}

/// Converts `e` to another type, carrying over what the two types share (colour, offsets, radius).
pub fn convert(e: &Effect, kind: usize) -> Effect {
    if kind_of(e) == kind {
        return e.clone();
    }
    let mut out = default_effect(kind, 1);
    let visible = e.visible();
    let shared = match e {
        Effect::DropShadow { color, offset, radius, spread, .. } | Effect::InnerShadow { color, offset, radius, spread, .. } => {
            Some((*color, *offset, *radius, *spread))
        }
        Effect::LayerBlur { radius, .. } | Effect::BackgroundBlur { radius, .. } => Some((Color::rgba(0, 0, 0, 64), DVec2::new(0.0, 4.0), *radius, 0.0)),
        _ => None,
    };
    if let Some((color, offset, radius, spread)) = shared {
        match &mut out {
            Effect::DropShadow { color: c, offset: o, radius: r, spread: s, .. } | Effect::InnerShadow { color: c, offset: o, radius: r, spread: s, .. } => {
                (*c, *o, *r, *s) = (color, offset, radius, spread);
            }
            Effect::LayerBlur { radius: r, .. } | Effect::BackgroundBlur { radius: r, .. } => *r = radius,
            _ => {}
        }
    }
    set_visible(&mut out, visible);
    out
}

/// "Effects" header with the "+" button (a `bg_selected` tile while its menu is open) and the menu.
fn header(app: &mut App, ui: &mut Ui, pane: &mut Pane, sel: &[NodeId], empty: bool) {
    title(ui, pane, "Effects", None, empty);
    let btn = pane.rect(theme::SECTION_TRAILING_X, -theme::SECTION_TITLE_HEIGHT + 8.0, theme::PANEL_ACTION_BUTTON, theme::PANEL_ACTION_BUTTON);
    let open = app.props.fx_menu;
    if widgets::icon_button(ui, btn, "fx-add", Icon::Plus, open, "").clicked() {
        app.props.fx_menu = !open;
    }
    if !app.props.fx_menu {
        return;
    }
    let mut items: Vec<MenuItem> = KINDS.iter().map(|(n, i)| MenuItem { icon: Some(*i), ..MenuItem::new(*n) }).collect();
    if let Some(last) = items.last_mut() {
        last.separator_after = true;
    }
    items.push(MenuItem { icon: Some(Icon::Shader), disabled: true, ..MenuItem::new("Shader").shortcut("Soon") });
    let w = 168.0;
    let pos = Pos2::new(btn.right() - w, btn.bottom() + 4.0);
    match popup_menu(ui.ctx(), Id::new("fx-add-menu"), pos, w, &items, Some(btn)) {
        MenuResult::Picked(k) if k < KINDS.len() => {
            app.props.fx_menu = false;
            let seed = app.doc.nodes.len() as u32 + 1;
            let e = default_effect(k, seed);
            app.edit_nodes(sel, |n| n.effects.push(e.clone()));
        }
        MenuResult::Picked(_) | MenuResult::Closed => app.props.fx_menu = false,
        MenuResult::Open => {}
    }
}

pub(crate) fn section(app: &mut App, ui: &mut Ui, pane: &mut Pane, sel: &[NodeId], effects: &[Effect]) {
    header(app, ui, pane, sel, effects.is_empty());
    let names: Vec<String> = KINDS.iter().map(|(n, _)| n.to_string()).collect();
    if !effects.is_empty() {
        pane.y += 4.0;
    }
    for (i, e) in effects.iter().enumerate() {
        let kind = kind_of(e);
        let dd = pane.rect(theme::SECTION_CONTENT_X, 0.0, 134.0, theme::FIELD_HEIGHT);
        if let Some(k) = dropdown(ui, dd, ("fx-kind", i), names[kind].as_str(), &names) {
            let new = convert(e, k);
            app.edit_nodes(sel, |n| {
                if let Some(slot) = n.effects.get_mut(i) {
                    *slot = new.clone();
                }
            });
        }
        let set_r = pane.rect(theme::RIGHT_NAME_ACTION_X[1] - 25.0, 0.0, theme::PANEL_ACTION_BUTTON, theme::PANEL_ACTION_BUTTON);
        let open = app.props.pop.as_ref().is_some_and(|p| p.kind == PopKind::Effect(i));
        if widgets::icon_button(ui, set_r, ("fx-settings", i), Icon::StrokeSettings, open, "Effect settings").clicked() {
            app.props.pop = (!open).then(|| PopState { kind: PopKind::Effect(i), anchor: set_r, ids: sel.to_vec() });
        }
        let eye_r = pane.rect(theme::RIGHT_NAME_ACTION_X[1] - 1.0 + 4.0, 0.0, theme::PANEL_ACTION_BUTTON, theme::PANEL_ACTION_BUTTON);
        let visible = e.visible();
        if widgets::icon_button(ui, eye_r, ("fx-eye", i), if visible { Icon::Eye } else { Icon::EyeOff }, false, "").clicked() {
            app.edit_nodes(sel, |n| {
                if let Some(e) = n.effects.get_mut(i) {
                    set_visible(e, !visible);
                }
            });
        }
        let minus_r = pane.rect(theme::SECTION_TRAILING_X, 0.0, theme::PANEL_ACTION_BUTTON, theme::PANEL_ACTION_BUTTON);
        if widgets::icon_button(ui, minus_r, ("fx-minus", i), Icon::Minus, false, "").clicked() {
            app.props.pop = None;
            app.edit_nodes(sel, |n| {
                if i < n.effects.len() {
                    n.effects.remove(i);
                }
            });
        }
        pane.y += theme::FIELD_HEIGHT + 8.0;
    }
    if !effects.is_empty() {
        pane.y += 8.0;
    }
}

// ---------------------------------------------------------------- popover
fn edit_effect(app: &mut App, ids: &[NodeId], i: usize, f: impl Fn(&mut Effect)) {
    app.edit_nodes(ids, |n| {
        if let Some(e) = n.effects.get_mut(i) {
            f(e);
        }
    });
}

/// Whether effect `i` of the first selected node is the one `prop` animates (the first drop
/// shadow for the shadow properties, the first layer blur for the blur radius) and Motion mode is
/// on: only then does a field get a keyframe diamond.
fn animatable(app: &App, ids: &[NodeId], i: usize, prop: AnimProperty) -> bool {
    let Some(n) = ids.first().and_then(|id| app.doc.get(*id)) else { return false };
    app.motion.enabled
        && match prop {
            AnimProperty::BlurRadius => first_layer_blur(&n.effects) == Some(i),
            _ => first_drop_shadow(&n.effects) == Some(i),
        }
}

/// The effect with its animated values at the playhead (Motion mode), so the popover shows what
/// is on the canvas.
fn shown_effect(app: &App, ids: &[NodeId], i: usize, mut e: Effect) -> Effect {
    let Some(n) = ids.first().and_then(|id| app.doc.get(*id)) else { return e };
    let t = app.motion.playhead_ms as f32;
    match &mut e {
        Effect::DropShadow { color, offset, radius, .. } if animatable(app, ids, i, AnimProperty::ShadowX) => {
            let get = |p| motion::value_at(n, p, t);
            offset.x = get(AnimProperty::ShadowX).and_then(|v| v.scalar()).unwrap_or(offset.x);
            offset.y = get(AnimProperty::ShadowY).and_then(|v| v.scalar()).unwrap_or(offset.y);
            *radius = get(AnimProperty::ShadowBlur).and_then(|v| v.scalar()).unwrap_or(*radius);
            *color = get(AnimProperty::ShadowColor).and_then(|v| v.color()).unwrap_or(*color);
        }
        Effect::LayerBlur { radius, .. } if animatable(app, ids, i, AnimProperty::BlurRadius) => {
            *radius = motion::value_at(n, AnimProperty::BlurRadius, t).and_then(|v| v.scalar()).unwrap_or(*radius);
        }
        _ => {}
    }
    e
}

/// Draws the keyframe diamond at the right end of a popover control when `prop` is animatable and
/// returns the (narrowed) rect left for the control.
fn keyed(app: &mut App, ui: &mut Ui, rc: Rect, ids: &[NodeId], i: usize, prop: AnimProperty) -> Rect {
    if !animatable(app, ids, i, prop) {
        return rc;
    }
    let d = Rect::from_min_size(Pos2::new(rc.right() - 24.0, rc.top()), Vec2::splat(24.0));
    crate::motion::inspector::diamond_for(app, ui, ids, prop, d);
    Rect::from_min_max(rc.min, Pos2::new(rc.right() - 28.0, rc.bottom()))
}

/// Edits one animatable value: through auto-key (a keyframe at the playhead when the property is
/// keyframed, else the static value) in Motion mode, a plain effect edit otherwise.
fn set_fx(app: &mut App, ids: &[NodeId], i: usize, prop: AnimProperty, v: AnimValue, f: impl Fn(&mut Effect)) {
    if animatable(app, ids, i, prop) {
        crate::motion::inspector::edit_prop(app, ids, prop, |_| v);
    } else {
        edit_effect(app, ids, i, f);
    }
}

fn num(ui: &mut Ui, r: Rect, key: impl widgets::Key, v: f32, suffix: &str) -> Option<f32> {
    field::num_field(ui, r, key, Prefix::None, Some(v), suffix)
}

fn pct(v: f32) -> f32 {
    (v * 100.0).round()
}

/// Colour row: swatch (opens the picker) and hex.
fn color_row(app: &mut App, ui: &mut Ui, r: Rect, key: (usize, u8), c: Color, target: PickTarget, ids: &[NodeId]) -> Option<Color> {
    let sw = Rect::from_min_size(Pos2::new(r.left() + 4.0, r.center().y - 8.0), Vec2::splat(theme::SWATCH_SIZE));
    let hex_r = Rect::from_min_max(Pos2::new(r.left() + 24.0, r.top()), r.right_bottom());
    let mut out = None;
    let id = ui.id().with(("fx-color", key));
    field::field_bg(ui, r, id.with("hex"));
    let swr = ui.interact(sw.expand(2.0), id.with("sw"), egui::Sense::click());
    widgets::swatch(ui.painter(), sw, Color32::from_rgb((c.r * 255.0).round() as u8, (c.g * 255.0).round() as u8, (c.b * 255.0).round() as u8));
    if swr.clicked() {
        let c32 = Color32::from_rgb((c.r * 255.0).round() as u8, (c.g * 255.0).round() as u8, (c.b * 255.0).round() as u8);
        open_picker(app, target, c32, sw, ids.to_vec());
    }
    if let Some(s) = field::edit_text(ui, hex_r, id.with("hex"), &c.to_hex(), theme::font_body(), theme::TEXT, 0.0) {
        if let Some(nc) = Color::from_hex(&s) {
            out = Some(Color { a: c.a, ..nc });
        }
    }
    out
}

pub(crate) fn popover_ui(app: &mut App, ui: &mut Ui, region: Rect) {
    let Some(st) = app.props.pop.clone() else { return };
    let ctx = ui.ctx().clone();
    match st.kind {
        PopKind::Effect(i) => {
            let Some(e) = app.doc.get(st.ids.first().copied().unwrap_or(NodeId(0))).and_then(|n| n.effects.get(i)).cloned() else {
                app.props.pop = None;
                return;
            };
            let e = shown_effect(app, &st.ids, i, e);
            let rows = match &e {
                Effect::DropShadow { .. } => 6,
                Effect::InnerShadow { .. } => 5,
                Effect::LayerBlur { .. } | Effect::BackgroundBlur { .. } => 1,
                Effect::Noise(n) => match n.mode {
                    NoiseMode::Mono { .. } => 5,
                    NoiseMode::Duo { .. } => 6,
                    NoiseMode::Multi => 4,
                },
                Effect::Texture(_) => 3,
                Effect::Glass(_) => 6,
            };
            let title = KINDS[kind_of(&e)].0;
            let ids = st.ids.clone();
            let pop = popover::show(&ctx, Id::new("inspector-popover"), st.anchor, region, 240.0, popover::height(rows), title, |ui, body| {
                effect_body(app, ui, body, &e, i, &ids);
            });
            if pop {
                app.props.pop = None;
            }
        }
        PopKind::Stroke => super::stroke::popover_ui(app, ui, region, &st),
        PopKind::TextDetails => super::typography::details_popover(app, ui, region, &st),
        PopKind::TextStyleEdit => super::typography::style_edit_popover(app, ui, region, &st),
    }
}

fn effect_body(app: &mut App, ui: &mut Ui, body: Rect, e: &Effect, i: usize, ids: &[NodeId]) {
    let mut r = 0usize;
    let mut next = || {
        r += 1;
        r - 1
    };
    let shadow = match e {
        Effect::DropShadow { color, offset, radius, spread, show_behind, .. } => Some((*color, *offset, *radius, *spread, Some(*show_behind))),
        Effect::InnerShadow { color, offset, radius, spread, .. } => Some((*color, *offset, *radius, *spread, None)),
        _ => None,
    };
    if let Some((color, offset, radius, spread, behind)) = shadow {
        // only a drop shadow animates (`behind` is None for inner shadows)
        let drop = behind.is_some();
        popover::row(ui, body, next(), "X", |ui, rc| {
            let rc = if drop { keyed(app, ui, rc, ids, i, AnimProperty::ShadowX) } else { rc };
            if let Some(v) = num(ui, rc, ("fxp-x", i), offset.x, "") {
                set_fx(app, ids, i, AnimProperty::ShadowX, AnimValue::Scalar(v), |e| set_shadow(e, |_, o, _, _| o.x = v));
            }
        });
        popover::row(ui, body, next(), "Y", |ui, rc| {
            let rc = if drop { keyed(app, ui, rc, ids, i, AnimProperty::ShadowY) } else { rc };
            if let Some(v) = num(ui, rc, ("fxp-y", i), offset.y, "") {
                set_fx(app, ids, i, AnimProperty::ShadowY, AnimValue::Scalar(v), |e| set_shadow(e, |_, o, _, _| o.y = v));
            }
        });
        popover::row(ui, body, next(), "Blur", |ui, rc| {
            let rc = if drop { keyed(app, ui, rc, ids, i, AnimProperty::ShadowBlur) } else { rc };
            if let Some(v) = num(ui, rc, ("fxp-b", i), radius, "") {
                set_fx(app, ids, i, AnimProperty::ShadowBlur, AnimValue::Scalar(v.max(0.0)), |e| set_shadow(e, |_, _, rr, _| *rr = v.max(0.0)));
            }
        });
        popover::row(ui, body, next(), "Spread", |ui, rc| {
            if let Some(v) = num(ui, rc, ("fxp-s", i), spread, "") {
                edit_effect(app, ids, i, |e| set_shadow(e, |_, _, _, sp| *sp = v));
            }
        });
        popover::row(ui, body, next(), "Color", |ui, rc| {
            let rc = if drop { keyed(app, ui, rc, ids, i, AnimProperty::ShadowColor) } else { rc };
            if let Some(nc) = color_row(app, ui, rc, (i, 0), color, PickTarget::Shadow(i), ids) {
                set_fx(app, ids, i, AnimProperty::ShadowColor, AnimValue::Color(nc), |e| set_shadow(e, |c, _, _, _| *c = nc));
            }
        });
        if let Some(b) = behind {
            popover::row(ui, body, next(), "Show behind", |ui, rc| {
                if let Some(v) = popover::check(ui, rc, ("fxp-behind", i), b) {
                    edit_effect(app, ids, i, |e| {
                        if let Effect::DropShadow { show_behind, .. } = e {
                            *show_behind = v;
                        }
                    });
                }
            });
        }
        return;
    }
    match e {
        Effect::LayerBlur { radius, .. } | Effect::BackgroundBlur { radius, .. } => {
            let layer = matches!(e, Effect::LayerBlur { .. });
            popover::row(ui, body, next(), "Blur", |ui, rc| {
                let rc = if layer { keyed(app, ui, rc, ids, i, AnimProperty::BlurRadius) } else { rc };
                if let Some(v) = num(ui, rc, ("fxp-blur", i), *radius, "") {
                    set_fx(app, ids, i, AnimProperty::BlurRadius, AnimValue::Scalar(v.max(0.0)), |e| {
                        if let Effect::LayerBlur { radius, .. } | Effect::BackgroundBlur { radius, .. } = e {
                            *radius = v.max(0.0);
                        }
                    });
                }
            });
        }
        Effect::Noise(n) => {
            let modes = ["Monotone", "Duotone", "Multitone"].map(String::from);
            let cur = match n.mode {
                NoiseMode::Mono { .. } => 0,
                NoiseMode::Duo { .. } => 1,
                NoiseMode::Multi => 2,
            };
            popover::row(ui, body, next(), "Mode", |ui, rc| {
                if let Some(k) = dropdown(ui, rc, ("fxp-mode", i), &modes[cur], &modes) {
                    edit_effect(app, ids, i, |e| {
                        if let Effect::Noise(n) = e {
                            let (a, b) = match &n.mode {
                                NoiseMode::Mono { color } => (*color, Color::WHITE),
                                NoiseMode::Duo { color, secondary } => (*color, *secondary),
                                NoiseMode::Multi => (Color::BLACK, Color::WHITE),
                            };
                            n.mode = match k {
                                0 => NoiseMode::Mono { color: a },
                                1 => NoiseMode::Duo { color: a, secondary: b },
                                _ => NoiseMode::Multi,
                            };
                        }
                    });
                }
            });
            let (c1, c2) = match &n.mode {
                NoiseMode::Mono { color } => (Some(*color), None),
                NoiseMode::Duo { color, secondary } => (Some(*color), Some(*secondary)),
                NoiseMode::Multi => (None, None),
            };
            if let Some(c) = c1 {
                popover::row(ui, body, next(), if c2.is_some() { "Color 1" } else { "Color" }, |ui, rc| {
                    if let Some(nc) = color_row(app, ui, rc, (i, 1), c, PickTarget::NoiseColor(i, false), ids) {
                        edit_effect(app, ids, i, |e| set_noise_color(e, false, nc));
                    }
                });
            }
            if let Some(c) = c2 {
                popover::row(ui, body, next(), "Color 2", |ui, rc| {
                    if let Some(nc) = color_row(app, ui, rc, (i, 2), c, PickTarget::NoiseColor(i, true), ids) {
                        edit_effect(app, ids, i, |e| set_noise_color(e, true, nc));
                    }
                });
            }
            popover::row(ui, body, next(), "Size", |ui, rc| {
                if let Some(v) = num(ui, rc, ("fxp-nsize", i), n.size, "") {
                    edit_effect(app, ids, i, |e| {
                        if let Effect::Noise(n) = e {
                            n.size = v.max(0.1);
                        }
                    });
                }
            });
            popover::row(ui, body, next(), "Density", |ui, rc| {
                if let Some(v) = num(ui, rc, ("fxp-dens", i), pct(n.density), "%") {
                    edit_effect(app, ids, i, |e| {
                        if let Effect::Noise(n) = e {
                            n.density = (v / 100.0).clamp(0.0, 1.0);
                        }
                    });
                }
            });
            popover::row(ui, body, next(), "Opacity", |ui, rc| {
                if let Some(v) = num(ui, rc, ("fxp-nop", i), pct(n.opacity), "%") {
                    edit_effect(app, ids, i, |e| {
                        if let Effect::Noise(n) = e {
                            n.opacity = (v / 100.0).clamp(0.0, 1.0);
                        }
                    });
                }
            });
        }
        Effect::Texture(t) => {
            popover::row(ui, body, next(), "Size", |ui, rc| {
                if let Some(v) = num(ui, rc, ("fxp-tsize", i), t.size, "") {
                    edit_effect(app, ids, i, |e| {
                        if let Effect::Texture(t) = e {
                            t.size = v.max(0.1);
                        }
                    });
                }
            });
            popover::row(ui, body, next(), "Radius", |ui, rc| {
                if let Some(v) = num(ui, rc, ("fxp-trad", i), t.radius, "") {
                    edit_effect(app, ids, i, |e| {
                        if let Effect::Texture(t) = e {
                            t.radius = v.max(0.0);
                        }
                    });
                }
            });
            popover::row(ui, body, next(), "Clip to shape", |ui, rc| {
                if let Some(v) = popover::check(ui, rc, ("fxp-clip", i), t.clip_to_shape) {
                    edit_effect(app, ids, i, |e| {
                        if let Effect::Texture(t) = e {
                            t.clip_to_shape = v;
                        }
                    });
                }
            });
        }
        Effect::Glass(g) => {
            popover::row(ui, body, next(), "Light angle", |ui, rc| {
                let dial_r = Rect::from_min_size(rc.min, Vec2::splat(24.0));
                let num_r = Rect::from_min_max(Pos2::new(rc.left() + 32.0, rc.top()), rc.right_bottom());
                let mut v = popover::dial(ui, dial_r, ("fxp-dial", i), g.light_angle);
                if let Some(n) = field::num_field(ui, num_r, ("fxp-angle", i), Prefix::None, Some(g.light_angle), "°") {
                    v = Some(n.rem_euclid(360.0));
                }
                if let Some(v) = v {
                    edit_effect(app, ids, i, |e| {
                        if let Effect::Glass(g) = e {
                            g.light_angle = v;
                        }
                    });
                }
            });
            let sliders: [(&str, f32, &str, u8); 5] = [
                ("Intensity", pct(g.light_intensity), "%", 0),
                ("Refraction", pct(g.refraction), "%", 1),
                ("Depth", g.depth, "", 2),
                ("Dispersion", pct(g.dispersion), "%", 3),
                ("Frost", g.frost, "", 4),
            ];
            for (label, val, suffix, which) in sliders {
                popover::row(ui, body, next(), label, |ui, rc| {
                    if let Some(v) = num(ui, rc, ("fxp-glass", i, which), val, suffix) {
                        edit_effect(app, ids, i, |e| {
                            if let Effect::Glass(g) = e {
                                let unit = (v / 100.0).clamp(0.0, 1.0);
                                match which {
                                    0 => g.light_intensity = unit,
                                    1 => g.refraction = unit,
                                    2 => g.depth = v.max(0.0),
                                    3 => g.dispersion = unit,
                                    _ => g.frost = v.max(0.0),
                                }
                            }
                        });
                    }
                });
            }
        }
        _ => {}
    }
}

pub fn set_noise_color(e: &mut Effect, secondary: bool, c: Color) {
    if let Effect::Noise(n) = e {
        match (&mut n.mode, secondary) {
            (NoiseMode::Mono { color }, false) | (NoiseMode::Duo { color, .. }, false) => *color = Color { a: 1.0, ..c },
            (NoiseMode::Duo { secondary, .. }, true) => *secondary = Color { a: 1.0, ..c },
            _ => {}
        }
    }
}

pub fn set_shadow(e: &mut Effect, f: impl FnOnce(&mut Color, &mut DVec2, &mut f32, &mut f32)) {
    match e {
        Effect::DropShadow { color, offset, radius, spread, .. } | Effect::InnerShadow { color, offset, radius, spread, .. } => {
            f(color, offset, radius, spread)
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_order_and_kinds_agree() {
        for (k, _) in KINDS.iter().enumerate() {
            assert_eq!(kind_of(&default_effect(k, 7)), k);
        }
        assert_eq!(KINDS[0].0, "Inner shadow");
        assert_eq!(KINDS[6].0, "Glass");
    }

    #[test]
    fn convert_keeps_shared_values_and_visibility() {
        let e =
            Effect::DropShadow { color: Color::rgba(1, 2, 3, 40), offset: DVec2::new(2.0, 3.0), radius: 9.0, spread: 1.0, visible: false, show_behind: false };
        let inner = convert(&e, 0);
        assert!(matches!(inner, Effect::InnerShadow { radius, visible: false, .. } if radius == 9.0));
        let blur = convert(&e, 2);
        assert!(matches!(blur, Effect::LayerBlur { radius, visible: false } if radius == 9.0));
        assert!(matches!(convert(&e, 6), Effect::Glass(g) if !g.visible));
    }
}
