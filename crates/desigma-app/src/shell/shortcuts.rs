//! Design-editor bindings shared by the native and simulated input paths.
use super::*;
use crate::app::{RailItem, RightTab};
use crate::ops::Align;
use desigma_doc::{NodeId, NodeKind};
use egui::{Modifiers, Ui};

fn step(ids: &[NodeId], current: Option<NodeId>, back: bool) -> Option<NodeId> {
    if ids.is_empty() {
        return None;
    }
    let i = current.and_then(|v| ids.iter().position(|id| *id == v));
    Some(
        ids[match (i, back) {
            (None, false) => 0,
            (None, true) => ids.len() - 1,
            (Some(i), true) => (i + ids.len() - 1) % ids.len(),
            (Some(i), false) => (i + 1) % ids.len(),
        }],
    )
}
fn navigate(app: &mut App, back: bool, frames: bool, zoom: bool) {
    let mut id = app.selection.first().copied();
    if frames {
        while let Some(p) = id.and_then(|v| app.doc.get(v)?.parent).filter(|p| *p != app.page) {
            id = Some(p);
        }
    }
    let parent = if frames { app.page } else { id.and_then(|v| app.doc.get(v)?.parent).unwrap_or(app.page) };
    let Some(n) = app.doc.get(parent) else { return };
    let mut ids: Vec<_> = n
        .children
        .iter()
        .copied()
        .filter(|v| app.doc.get(*v).is_some_and(|c| c.visible && !c.locked && (!frames || matches!(c.kind, NodeKind::Frame(_)))))
        .collect();
    if !frames {
        ids.reverse();
    }
    if let Some(next) = step(&ids, id, back) {
        app.select_only(next);
        if zoom {
            app.fit_selection()
        } else if frames {
            if let Some(b) = app.selection_bounds() {
                app.view.offset = desigma_doc::Vec2::new(
                    b.x + b.w / 2. - app.canvas_rect.width() / 2. / app.view.zoom,
                    b.y + b.h / 2. - app.canvas_rect.height() / 2. / app.view.zoom,
                );
            }
        }
    }
}
fn editable(app: &App) -> Vec<NodeId> {
    app.selection
        .iter()
        .copied()
        .filter(|id| app.doc.get(*id).is_some_and(|n| !n.locked && (!desigma_doc::is_linked(n) || desigma_doc::in_slot(&app.doc, *id))))
        .collect()
}
fn digit(k: Key) -> Option<u8> {
    [Key::Num0, Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9].iter().position(|v| *v == k).map(|v| v as u8)
}
fn change_paints(app: &mut App, key: Key, alt: bool) {
    let ids = editable(app);
    app.edit_nodes(&ids, |n| {
        let fill = match &mut n.kind {
            NodeKind::Text(t) => &mut t.style.fills,
            _ => &mut n.fills,
        };
        if key == Key::X {
            std::mem::swap(fill, &mut n.stroke.paints);
            if !n.stroke.paints.is_empty() {
                n.stroke.weight = n.stroke.weight.max(1.);
            }
        } else if alt {
            fill.clear()
        } else {
            n.stroke.paints.clear()
        }
        if alt || key == Key::X {
            n.style_refs.remove("fill");
        }
        if !alt || key == Key::X {
            n.style_refs.remove("stroke");
        }
    });
}
fn properties(app: &mut App, copy: bool) {
    if copy {
        if let Some(n) = app.selection.first().and_then(|id| app.doc.get(*id)) {
            app.ui.copied_appearance = Some(Box::new(n.clone()));
        }
    } else if let Some(source) = app.ui.copied_appearance.clone() {
        let ids = editable(app);
        app.edit_nodes(&ids, |n| {
            n.opacity = source.opacity;
            n.blend = source.blend;
            n.effects = source.effects.clone();
            n.stroke = source.stroke.clone();
            n.corner_radii = source.corner_radii;
            let paints = if let NodeKind::Text(t) = &source.kind { &t.style.fills } else { &source.fills };
            if let NodeKind::Text(t) = &mut n.kind {
                if let NodeKind::Text(src) = &source.kind {
                    t.style = src.style.clone();
                    t.runs.clear();
                } else {
                    t.style.fills = paints.clone();
                }
                n.size = crate::layout::fit_text(t, n.size);
            } else {
                n.fills = paints.clone();
            }
            for k in ["fill", "stroke", "effect", "text"] {
                n.style_refs.remove(k);
                if let Some(v) = source.style_refs.get(k) {
                    if k != "text" || matches!(n.kind, NodeKind::Text(_)) {
                        n.style_refs.insert(k.into(), v.clone());
                    }
                }
            }
        });
    }
}
fn annotate(app: &mut App, id: NodeId) {
    app.ui.right_tab = Some(RightTab::Design);
    app.ui.dev_mode = true;
    app.ui.hide_ui = false;
    app.select_only(id);
    app.dev.annot = Some(crate::dev::AnnotEdit { node: id, index: None, text: String::new(), props: Vec::new() });
}
pub(super) fn design_key(app: &mut App, ctx: &Context, key: Key, m: Modifiers) -> bool {
    use Key::*;
    if app.is_board() || app.is_deck() {
        return false;
    }
    let cmd = m.command || m.ctrl;
    let alt = m.alt;
    let shift = m.shift;
    if key == Escape && (app.ui.picking_color || app.ui.annotating) {
        app.ui.picking_color = false;
        app.ui.annotating = false;
        return true;
    }
    if key != I {
        app.ui.picking_color = false;
    }
    if key != Y {
        app.ui.annotating = false;
    }
    if digit(key).is_none() || cmd || alt || shift {
        app.ui.opacity_key = None;
    }
    if app.canvas.vedit.is_some()
        && !cmd
        && !alt
        && matches!(key, Enter | Delete | Backspace | Escape | ArrowUp | ArrowLeft | ArrowRight | ArrowDown | V | K | B)
    {
        return false;
    }
    if !app.read_only() && canvas::textsession::format_key(app, key, m) {
        return true;
    }
    let action = match (cmd, alt, shift, key) {
        (true, true, false, Backslash | Pipe) => {
            app.ui.hide_cursors ^= true;
            return true;
        }
        (true, false, false, Backslash | Pipe) => Action::ToggleSidebar,
        (true, false, true, O) => {
            app.ui.outlines ^= true;
            return true;
        }
        (true, false, true, P) => {
            app.ui.pixel_preview ^= true;
            app.canvas.tiles.invalidate_all();
            return true;
        }
        (false, false, true, G) => Action::ToggleLayoutGrids,
        (false, false, true, Num1 | Exclamationmark) => Action::FitAll,
        (false, false, true, Num2) => Action::FitSelection,
        (true, false, false, Num0) => Action::Zoom100,
        (false, true, false, Num1 | Num2 | Num3 | Num8 | Num9) => {
            app.ui.hide_ui = false;
            if matches!(key, Num1 | Num2 | Num3) {
                app.ui.left_collapsed = false;
                app.ui.rail = Some(if key == Num1 { RailItem::File } else { RailItem::Assets });
                app.close_find();
            }
            if key == Num3 {
                app.open_libraries();
            }
            if matches!(key, Num8 | Num9) {
                app.ui.dev_mode = false;
                app.ui.right_tab = Some(if key == Num9 { RightTab::Prototype } else { RightTab::Design });
            }
            return true;
        }
        (false, false, false, PageUp | PageDown) => {
            if let Some(id) = step(&app.doc.pages, Some(app.page), key == PageUp) {
                app.switch_page(id);
            }
            return true;
        }
        (false, false, _, N | Home | End) => {
            navigate(app, key == Home || key == N && shift, true, key == N);
            return true;
        }
        (false, false, _, Tab) => {
            navigate(app, shift, false, false);
            return true;
        }
        (false, false, false, Slash) if app.selection.is_empty() => Action::CursorChat,
        (false, false, false, Slash) => Action::SelectParent,
        (true, false, false, Slash) => Action::OpenPalette,
        (false, false, true, Questionmark | Slash) | (true, false, true, Slash | Questionmark) => Action::Shortcuts,
        (false, false, false, I) => {
            if let Some(pk) = app.props.picker.as_mut() {
                pk.eyedrop = true;
            } else {
                app.ui.picking_color = true;
            }
            return true;
        }
        (_, _, _, _) if app.read_only() => return false,
        (false, false, false, Enter)
            if app.canvas.vedit.is_none()
                && app.canvas.pen.is_none()
                && app.selection.len() == 1
                && app.doc.get(app.selection[0]).is_some_and(panels::layers::is_image) =>
        {
            let id = app.selection[0];
            if editable(app).contains(&id) {
                if let Some(index) = app.doc.get(id).and_then(|n| n.fills.iter().position(|p| matches!(p.kind, desigma_doc::PaintKind::Image { .. }))) {
                    app.ui.right_tab = Some(RightTab::Design);
                    app.ui.hide_ui = false;
                    let anchor = Rect::from_center_size(app.canvas_rect.right_center(), Vec2::splat(18.));
                    panels::properties::open_picker(app, panels::properties::PickTarget::Fill(index), egui::Color32::GRAY, anchor, vec![id]);
                }
            }
            return true;
        }

        (false, false, false, Y) => {
            if let [id] = app.selection.as_slice() {
                annotate(app, *id);
            } else {
                app.ui.annotating = true;
            }
            return true;
        }
        (false, false, true, B) => {
            if let [id] = app.selection.as_slice() {
                let id = *id;
                if editable(app).contains(&id) && (app.canvas.vedit.is_some() || canvas::vector::enter(app, id)) {
                    canvas::vector::set_tool(app, canvas::vector::VTool::Bucket);
                }
            }
            return true;
        }
        (true, false, false, Backspace) => Action::Ungroup,
        (true, false, true, H) => Action::ShowHide,
        (true, false, true, L) => Action::LockUnlock,
        (true, true, false, M) => Action::UseAsMask,
        (false, false, true, H | V) => Action::Flip(key == H),
        (false, false, false, CloseBracket) => Action::BringToFront,
        (false, false, false, OpenBracket) => Action::SendToBack,
        (false, true, false, A) => Action::Align(Align::Left),
        (false, true, false, D) => Action::Align(Align::Right),
        (false, true, false, W) => Action::Align(Align::Top),
        (false, true, false, S) => Action::Align(Align::Bottom),
        (false, true, false, H) => Action::Align(Align::HCenter),
        (false, true, false, V) => Action::Align(Align::VCenter),
        (false, true, true, H | V) => {
            app.distribute_axis(Some(key == H));
            return true;
        }
        (true, true, true, T) => {
            app.tidy_selection();
            return true;
        }
        (_, true, true, F) => Action::Flatten,
        (true, false, true, E) => Action::Export,
        (true, false, true, C) => Action::CopyFormat(panels::export::CopyKind::Png),
        (true, true, false, C | V) => {
            properties(app, key == C);
            return true;
        }
        (true, false, true, R | V) => {
            app.paste_selection_at_target(key == R);
            return true;
        }
        (true, false, true, S) if app.slot_target().is_some() => Action::ToggleSlot,
        (true, false, true, K)
            if !(app.selection.len() > 1 && app.selection.iter().all(|id| app.doc.get(*id).is_some_and(|n| matches!(n.kind, NodeKind::Component(_))))) =>
        {
            let at = app.view.to_page(app.canvas_rect.min, app.canvas_rect.center());
            interact::place_image(app, at);
            return true;
        }
        (true, true, true, A) => {
            if app.selection.iter().all(|id| app.doc.get(*id).and_then(|n| n.kind.frame_props()).is_none_or(|f| f.auto_layout.is_none())) {
                app.toggle_auto_layout();
            }
            return true;
        }
        (false, true, true, A)
            if app.selection.len() == 1 && app.doc.get(app.selection[0]).and_then(|n| n.kind.frame_props()).is_some_and(|f| f.auto_layout.is_some()) =>
        {
            app.set_flow(0);
            return true;
        }
        (false, true, false, Slash) | (false, false, true, Backslash | Pipe | X) => {
            change_paints(app, key, alt);
            return true;
        }
        (false, false, false, k) if digit(k).is_some() && !app.selection.is_empty() => {
            let ids = editable(app);
            let d = digit(k).unwrap();
            let value = if let Some((last, _, _)) = app.ui.opacity_key.take().filter(|(_, t, prior)| app.now - *t < 0.6 && prior == &ids) {
                10 * last + d
            } else {
                app.ui.opacity_key = Some((d, app.now, ids.clone()));
                if d == 0 {
                    100
                } else {
                    10 * d
                }
            };
            app.edit_nodes(&ids, |n| n.opacity = value as f32 / 100.);
            return true;
        }
        _ => return false,
    };
    menus::run(app, ctx, action);
    true
}
pub(crate) fn canvas_pick(app: &mut App, ui: &Ui, rect: Rect) -> bool {
    if !app.ui.picking_color && !app.ui.annotating {
        return false;
    }
    ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
    if let Some(p) = ui.input(|i| i.pointer.interact_pos().filter(|p| rect.contains(*p) && i.pointer.primary_clicked())) {
        if app.ui.annotating {
            if let Some(id) = interact::hit_under(app, app.view.to_page(rect.min, p), true) {
                annotate(app, id);
            }
        } else if let Some([r, g, b]) = panels::properties::sample_canvas(app, p) {
            let color = desigma_doc::Color::rgba(r, g, b, 255);
            let ids = editable(app);
            if ids.is_empty() {
                ui.ctx().copy_text(format!("#{r:02X}{g:02X}{b:02X}"));
            } else {
                app.edit_nodes(&ids, |n| {
                    let fills = if let NodeKind::Text(t) = &mut n.kind { &mut t.style.fills } else { &mut n.fills };
                    *fills = vec![desigma_doc::Paint::solid(color)];
                    n.style_refs.remove("fill");
                });
            }
        }
        app.ui.picking_color = false;
        app.ui.annotating = false;
    }
    true
}
