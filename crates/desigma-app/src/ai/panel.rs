//! The AI panel in the left sidebar: the conversation log above, the brief composer below.

use super::{history, Backend, Entry, Menu, Reply, Status, ACTIONS, EXAMPLES, FORMATS, STYLES};
use crate::app::App;
use crate::comments::ui::{button, submit_keys, text_box};
use crate::icons::{self, Icon};
use crate::panels::{clipped, scrollbar, wheel_scroll};
use crate::theme;
use crate::widgets;
use crate::widgets::menu::{popup_menu, MenuItem, MenuResult};
use egui::{Align2, Color32, Id, Painter, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, Vec2};

const PAD: f32 = 12.0;
const ROW: f32 = 28.0;
const GAP: f32 = 6.0;
const HEAD: f32 = 56.0;
const STEP_ROW: f32 = 18.0;
/// Steps listed under a reply; earlier ones are counted.
const STEPS_SHOWN: usize = 6;
const OK: Color32 = Color32::from_rgb(0x14, 0xAE, 0x5C);

pub fn show(app: &mut App, ui: &mut Ui, area: Rect) {
    let p = ui.painter().clone();

    header(app, ui, area);
    widgets::hline(&p, area.left(), area.right(), area.top() + HEAD - 1.0, theme::BORDER);

    // ---- composer pinned to the bottom, log fills the rest
    let w = area.width() - PAD * 2.0;
    let text_h = prompt_height(&p, &app.ai_panel.prompt, w);
    let missing = missing_note(app).map(|n| p.layout(n, theme::font_small(), theme::DANGER, w).size().y + GAP).unwrap_or(0.0);
    let comp_h = PAD + (ROW + GAP) * 3.0 + text_h + GAP + ROW + GAP + missing + 2.0 + 32.0 + PAD;
    let comp = Rect::from_min_max(Pos2::new(area.left(), (area.bottom() - comp_h).max(area.top() + HEAD + 80.0)), area.max);
    let log_rect = Rect::from_min_max(Pos2::new(area.left(), area.top() + HEAD), Pos2::new(area.right(), comp.top()));
    log(app, ui, log_rect);
    widgets::hline(&p, area.left(), area.right(), comp.top(), theme::BORDER);
    composer(app, ui, comp, text_h);
    menus(app, ui);

    if app.ai_panel.running() {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(60));
    }
}

/// The open chat's title (click for this file's chats), new chat and chat actions, then the
/// live-editing state, or the rename field and the delete confirmation.
fn header(app: &mut App, ui: &mut Ui, area: Rect) {
    let p = ui.painter().clone();
    let x0 = area.left() + theme::PANEL_PADDING_X;
    let btn = theme::PANEL_ACTION_BUTTON;
    let more = Rect::from_min_size(Pos2::new(area.right() - theme::PANEL_ACTION_RIGHT_PAD - btn, area.top() + 8.0), Vec2::splat(btn));
    let plus = more.translate(Vec2::new(-btn - 2.0, 0.0));
    let title_rect = Rect::from_min_max(Pos2::new(x0 - 6.0, area.top() + 8.0), Pos2::new(plus.left() - 4.0, area.top() + 8.0 + btn));
    let running = app.ai_panel.running();
    let corner = theme::cr(theme::RADIUS_MEDIUM);

    if app.ai_panel.renaming {
        let id = Id::new("ai-chat-rename");
        let seen = id.with("seen");
        p.rect_filled(title_rect, corner, theme::BG_SECONDARY);
        p.rect_stroke(title_rect, corner, Stroke::new(1.0, theme::BORDER_SELECTED), StrokeKind::Inside);
        let te = egui::TextEdit::singleline(&mut app.ai_panel.rename_text)
            .id(id)
            .font(theme::font_body_strong())
            .text_color(theme::TEXT)
            .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(6, 5)))
            .desired_width(title_rect.width());
        let resp = clipped(ui, title_rect, |ui| ui.put(title_rect, te));
        if !ui.data(|d| d.get_temp::<bool>(seen).unwrap_or(false)) {
            resp.request_focus();
            ui.data_mut(|d| d.insert_temp(seen, true));
        }
        let (enter, esc) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
        if esc || enter || resp.lost_focus() {
            if !esc {
                let title = app.ai_panel.rename_text.clone();
                app.ai_panel.rename_chat(&title);
            }
            app.ai_panel.renaming = false;
            ui.data_mut(|d| d.remove_temp::<bool>(seen));
        }
    } else {
        let title = app.ai_panel.current_chat().map(|c| c.title.clone()).unwrap_or_else(|| history::UNTITLED.to_string());
        let r = ui.interact(title_rect, ui.id().with("ai-chat-title"), Sense::click());
        if r.hovered() || is_open(app, Menu::Chats) {
            p.rect_filled(title_rect, corner, theme::BG_HOVER);
        }
        let font = theme::font_body_strong();
        let shown = widgets::elide(&p, &title, &font, title_rect.width() - 30.0);
        let tw = widgets::text_width(&p, &shown, &font);
        p.text(Pos2::new(x0, title_rect.center().y), Align2::LEFT_CENTER, &shown, font, theme::TEXT);
        icons::paint(&p, Icon::ChevronDown, Pos2::new(x0 + tw + 10.0, title_rect.center().y), 12.0, theme::ICON_SECONDARY);
        if r.on_hover_text("Chats in this file").clicked() {
            toggle(app, Menu::Chats, title_rect);
        }
    }
    if widgets::icon_button(ui, plus, "ai-new-chat", Icon::Plus, false, "New chat (earlier chats stay in the list)").clicked() && !running {
        app.ai_panel.new_chat();
    }
    if crate::comments::ui::dots_button(ui, more, "ai-chat-more", "Rename, pin or delete this chat").clicked() {
        toggle(app, Menu::ChatActions, more);
    }

    let y = area.top() + 44.0;
    if app.ai_panel.confirm_delete {
        p.text(Pos2::new(x0, y), Align2::LEFT_CENTER, "Delete this chat?", theme::font_small_strong(), theme::TEXT);
        let yes = Rect::from_min_size(Pos2::new(area.right() - 118.0, y - 10.0), Vec2::new(54.0, 20.0));
        let no = Rect::from_min_size(Pos2::new(area.right() - 60.0, y - 10.0), Vec2::new(50.0, 20.0));
        if small_link(ui, yes, "ai-delete-yes", "Delete", theme::DANGER).clicked() {
            app.ai_panel.delete_chat();
        }
        if small_link(ui, no, "ai-delete-no", "Cancel", theme::TEXT_SECONDARY).clicked() {
            app.ai_panel.confirm_delete = false;
        }
    } else {
        let chats = app.ai_panel.chats.iter().filter(|c| !c.entries.is_empty()).count();
        let live = if running {
            "Building in this file\u{2026}"
        } else if app.bridge.bridge.is_some() {
            "Live editing on"
        } else {
            "Live editing turns on when you send a brief"
        };
        let line = if chats > 1 { format!("{live} \u{b7} {chats} chats in this file") } else { live.to_string() };
        let line = widgets::elide(&p, &line, &theme::font_small(), area.width() - theme::PANEL_PADDING_X * 2.0);
        p.text(Pos2::new(x0, y), Align2::LEFT_CENTER, line, theme::font_small(), theme::TEXT_TERTIARY);
    }
}

fn small_link(ui: &mut Ui, rect: Rect, key: &str, label: &str, color: Color32) -> egui::Response {
    let r = ui.interact(rect, ui.id().with(key), Sense::click());
    if r.hovered() {
        ui.painter().rect_filled(rect, theme::cr(theme::RADIUS_MEDIUM), theme::BG_HOVER);
    }
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, label, theme::font_small_strong(), color);
    r
}

fn prompt_height(p: &Painter, text: &str, w: f32) -> f32 {
    let g = p.layout(if text.is_empty() { " ".into() } else { text.to_string() }, theme::font_body(), theme::TEXT, (w - 20.0).max(10.0));
    (g.size().y + 20.0).clamp(64.0, 160.0)
}

/// What to say when the selected agent is not installed.
fn missing_note(app: &App) -> Option<String> {
    let b = app.ai_panel.backend;
    (!app.ai_panel.agent_ready()).then(|| format!("{} is not installed. {}", b.label(), b.install_hint()))
}

// ---------- log ----------

fn log(app: &mut App, ui: &mut Ui, rect: Rect) {
    let max = (app.ai_panel.log_h - rect.height()).max(0.0);
    if app.ai_panel.stick_bottom {
        app.ai_panel.scroll = max;
    }
    let before = app.ai_panel.scroll;
    wheel_scroll(ui, rect, &mut app.ai_panel.scroll, app.ai_panel.log_h);
    if app.ai_panel.scroll < before - 0.5 {
        app.ai_panel.stick_bottom = false;
    } else if app.ai_panel.scroll >= max - 1.0 && app.ai_panel.log_h > rect.height() {
        app.ai_panel.stick_bottom = true;
    }
    let scroll = app.ai_panel.scroll;
    let now = app.now;
    let x = rect.left() + PAD;
    let w = rect.width() - PAD * 2.0;
    let mut picked = None;
    let entries = &app.ai_panel.entries;
    let content_h = clipped(ui, rect, |ui| {
        let p = ui.painter().clone();
        let mut y = rect.top() + PAD - scroll;
        if entries.is_empty() {
            let intro = "Describe a screen, page or component. An agent builds it in this file as editable layers, and you can keep asking for changes.";
            let g = p.layout(intro.into(), theme::font_body(), theme::TEXT_SECONDARY, w);
            let gh = g.size().y;
            p.galley(Pos2::new(x, y), g, theme::TEXT_SECONDARY);
            y += gh + 14.0;
            // Starter briefs: a click puts one in the box (with its format) to edit and send.
            for (i, (tag, brief, _)) in EXAMPLES.iter().enumerate() {
                let g = p.layout(brief.to_string(), theme::font_body(), theme::TEXT, w - 20.0);
                let card = Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, g.size().y + 34.0));
                let hovered = if card.intersects(rect) {
                    let r = ui.interact(card.intersect(rect), ui.id().with(("ai-example", i)), Sense::click());
                    if r.clicked() {
                        picked = Some(i);
                    }
                    r.hovered()
                } else {
                    false
                };
                p.rect_filled(card, theme::cr(theme::RADIUS_MEDIUM), if hovered { theme::BG_HOVER } else { theme::BG });
                let edge = if hovered { theme::BORDER_SELECTED } else { theme::BORDER };
                p.rect_stroke(card, theme::cr(theme::RADIUS_MEDIUM), Stroke::new(1.0, edge), StrokeKind::Inside);
                p.text(Pos2::new(x + 10.0, y + 13.0), Align2::LEFT_CENTER, tag.to_uppercase(), theme::font_small(), theme::TEXT_TERTIARY);
                let card_h = card.height();
                p.galley(Pos2::new(x + 10.0, y + 24.0), g, theme::TEXT);
                y += card_h + 8.0;
            }
        } else {
            for e in entries {
                y = match e {
                    Entry::Brief { text, opts } => brief(&p, text, opts, x, y, w),
                    Entry::Reply(r) => reply(&p, r, x, y, w, now),
                } + 12.0;
            }
        }
        y + scroll - rect.top()
    });
    app.ai_panel.log_h = content_h;
    scrollbar(ui, rect, app.ai_panel.scroll, content_h);
    if let Some(i) = picked {
        let (_, text, format) = EXAMPLES[i];
        app.ai_panel.prompt = text.into();
        app.ai_panel.format = format;
        app.ai_panel.focus_prompt = true;
    }
}

fn brief(p: &Painter, text: &str, opts: &str, x: f32, y: f32, w: f32) -> f32 {
    let g = p.layout(text.to_string(), theme::font_body(), theme::TEXT, w - 20.0);
    let og = (!opts.is_empty()).then(|| p.layout(opts.to_string(), theme::font_small(), theme::TEXT_SECONDARY, w - 20.0));
    let gh = g.size().y;
    let h = 16.0 + gh + og.as_ref().map(|g| g.size().y + 4.0).unwrap_or(0.0);
    p.rect_filled(Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, h)), theme::cr(8), theme::BG_SELECTED);
    p.galley(Pos2::new(x + 10.0, y + 8.0), g, theme::TEXT);
    if let Some(og) = og {
        p.galley(Pos2::new(x + 10.0, y + 12.0 + gh), og, theme::TEXT_SECONDARY);
    }
    y + h
}

fn reply(p: &Painter, r: &Reply, x: f32, mut y: f32, w: f32, now: f64) -> f32 {
    let cy = y + 10.0;
    let dot = Pos2::new(x + 5.0, cy);
    match r.status {
        Status::Running => spinner(p, dot, now),
        Status::Done => {
            p.circle_filled(dot, 4.0, OK);
        }
        Status::Failed | Status::Stopped => {
            p.circle_filled(dot, 4.0, theme::DANGER);
        }
    }
    let label = match r.status {
        Status::Running => "Designing\u{2026}",
        Status::Done => "Done",
        Status::Stopped => "Stopped",
        Status::Failed => "Didn't finish",
    };
    p.text(Pos2::new(x + 16.0, cy), Align2::LEFT_CENTER, label, theme::font_body_strong(), theme::TEXT);
    let secs = r.seconds.unwrap_or(now - r.started).max(0.0);
    let n = r.steps.len();
    let time = if secs < 60.0 { format!("{}s", secs as u64) } else { format!("{}m {}s", secs as u64 / 60, secs as u64 % 60) };
    let steps_time = if n > 0 { format!("{n} step{} \u{b7} {time}", if n == 1 { "" } else { "s" }) } else { time };
    let meta = match &r.model {
        Some(m) if !m.is_empty() => format!("{m} \u{b7} {steps_time}"),
        _ => steps_time,
    };
    let label_w = widgets::text_width(p, label, &theme::font_body_strong()) + 28.0;
    let meta = widgets::elide(p, &meta, &theme::font_small(), (w - label_w).max(40.0));
    p.text(Pos2::new(x + w, cy), Align2::RIGHT_CENTER, meta, theme::font_small(), theme::TEXT_TERTIARY);
    y += 24.0;
    if let Some(note) = &r.note {
        let g = p.layout(note.clone(), theme::font_small(), theme::TEXT_SECONDARY, w - 16.0);
        let gh = g.size().y;
        p.galley(Pos2::new(x + 16.0, y), g, theme::TEXT_SECONDARY);
        y += gh + 6.0;
    }

    let shown = n.min(STEPS_SHOWN);
    if n > shown {
        p.text(Pos2::new(x + 16.0, y + STEP_ROW / 2.0), Align2::LEFT_CENTER, format!("{} earlier steps", n - shown), theme::font_small(), theme::TEXT_TERTIARY);
        y += STEP_ROW;
    }
    for s in &r.steps[n - shown..] {
        let cy = y + STEP_ROW / 2.0;
        let col = match s.ok {
            Some(true) => OK,
            Some(false) => theme::DANGER,
            None => theme::TEXT_TERTIARY,
        };
        p.circle_filled(Pos2::new(x + 5.0, cy), 2.5, col);
        let verb_font = theme::font_small_strong();
        let vw = widgets::text_width(p, &s.verb, &verb_font);
        p.text(Pos2::new(x + 16.0, cy), Align2::LEFT_CENTER, &s.verb, verb_font, theme::TEXT);
        let detail = widgets::elide(p, &s.detail, &theme::font_small(), (w - 16.0 - vw - 6.0).max(0.0));
        p.text(Pos2::new(x + 16.0 + vw + 6.0, cy), Align2::LEFT_CENTER, detail, theme::font_small(), theme::TEXT_SECONDARY);
        y += STEP_ROW;
    }
    if !r.text.is_empty() {
        y += 6.0;
        let g = p.layout(r.text.clone(), theme::font_body(), theme::TEXT, w);
        let gh = g.size().y;
        p.galley(Pos2::new(x, y), g, theme::TEXT);
        y += gh;
    }
    if let Some(err) = &r.error {
        y += 6.0;
        let g = p.layout(err.clone(), theme::font_small(), theme::DANGER, w);
        let gh = g.size().y;
        p.galley(Pos2::new(x, y), g, theme::DANGER);
        y += gh;
    }
    y
}

fn spinner(p: &Painter, c: Pos2, t: f64) {
    p.circle_stroke(c, 5.0, Stroke::new(1.5, theme::BORDER));
    let start = (t * 6.0 % std::f64::consts::TAU) as f32;
    let pts: Vec<Pos2> = (0..=12).map(|i| start + i as f32 * (std::f32::consts::PI * 0.6 / 12.0)).map(|a| c + Vec2::new(a.cos(), a.sin()) * 5.0).collect();
    p.add(Shape::line(pts, Stroke::new(1.5, theme::BG_BRAND)));
}

// ---------- composer ----------

fn composer(app: &mut App, ui: &mut Ui, rect: Rect, text_h: f32) {
    let x = rect.left() + PAD;
    let w = rect.width() - PAD * 2.0;
    let mut y = rect.top() + PAD;
    let mut submit = false;

    let qr = Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, ROW));
    if select(ui, qr, "action", "Quick action", "Choose\u{2026}", is_open(app, Menu::Action)).clicked() {
        toggle(app, Menu::Action, qr);
    }
    y += ROW + GAP;

    let fr = Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, ROW));
    if select(ui, fr, "format", "Format", FORMATS[app.ai_panel.format].0, is_open(app, Menu::Format)).clicked() {
        toggle(app, Menu::Format, fr);
    }
    y += ROW + GAP;

    let vw = 78.0;
    let sr = Rect::from_min_size(Pos2::new(x, y), Vec2::new(w - vw - GAP, ROW));
    if select(ui, sr, "style", "Style", STYLES[app.ai_panel.style], is_open(app, Menu::Style)).clicked() {
        toggle(app, Menu::Style, sr);
    }
    stepper(app, ui, Rect::from_min_size(Pos2::new(sr.right() + GAP, y), Vec2::new(vw, ROW)));
    y += ROW + GAP;

    let tr = Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, text_h));
    let id = Id::new("ai-prompt");
    let focus = std::mem::take(&mut app.ai_panel.focus_prompt);
    text_box(ui, tr, id, &mut app.ai_panel.prompt, "Describe what to design\u{2026}", focus);
    widgets::record(ui, "ai-prompt", tr);
    if ui.memory(|m| m.has_focus(id)) {
        let (send, esc) = submit_keys(ui.ctx());
        submit |= send;
        if esc {
            ui.memory_mut(|m| m.surrender_focus(id));
        }
    }
    y += text_h + GAP;

    let bw = ((w - GAP) * 0.56).round();
    let br = Rect::from_min_size(Pos2::new(x, y), Vec2::new(bw, ROW));
    if select(ui, br, "backend", "", app.ai_panel.backend.label(), is_open(app, Menu::Backend)).clicked() {
        toggle(app, Menu::Backend, br);
    }
    let mr = Rect::from_min_size(Pos2::new(br.right() + GAP, y), Vec2::new(w - bw - GAP, ROW));
    let (model, _) = app.ai_panel.model_choice();
    if select(ui, mr, "model", "", &model, is_open(app, Menu::Model)).clicked() {
        toggle(app, Menu::Model, mr);
    }
    y += ROW + GAP;

    // A missing agent says so, with how to install it, and Design waits for it.
    let ready = app.ai_panel.agent_ready();
    if let Some(note) = missing_note(app) {
        let g = ui.painter().layout(note, theme::font_small(), theme::DANGER, w);
        let gh = g.size().y;
        ui.painter().galley(Pos2::new(x, y), g, theme::DANGER);
        y += gh + GAP;
    }
    y += 2.0;

    let ar = Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, 32.0));
    if app.ai_panel.running() {
        ui.painter().rect_stroke(ar, theme::cr(theme::RADIUS_MEDIUM), Stroke::new(1.0, theme::BORDER), StrokeKind::Inside);
        if button(ui, ar, "ai-stop", "Stop", false, true).clicked() {
            app.ai_panel_stop();
        }
    } else {
        let enabled = ready && !app.ai_panel.prompt.trim().is_empty();
        if button(ui, ar, "ai-send", "Design", true, enabled).on_hover_text("Ctrl+Enter").clicked() {
            submit = true;
        }
    }
    widgets::record(ui, "ai-send", ar);
    if submit && ready {
        let ctx = ui.ctx().clone();
        app.ai_panel_submit(&ctx);
    }
}

/// A dropdown field: an optional small label, the value, a chevron.
fn select(ui: &mut Ui, rect: Rect, key: &str, label: &str, value: &str, open: bool) -> egui::Response {
    let resp = ui.interact(rect, ui.id().with(("ai-select", key)), Sense::click());
    let p = ui.painter();
    if open || resp.hovered() {
        p.rect_filled(rect, theme::cr(theme::RADIUS_MEDIUM), theme::BG_HOVER);
    }
    let edge = if open { theme::BORDER_SELECTED } else { theme::BORDER };
    p.rect_stroke(rect, theme::cr(theme::RADIUS_MEDIUM), Stroke::new(1.0, edge), StrokeKind::Inside);
    let mut tx = rect.left() + 8.0;
    if !label.is_empty() {
        p.text(Pos2::new(tx, rect.center().y), Align2::LEFT_CENTER, label, theme::font_small(), theme::TEXT_TERTIARY);
        tx += widgets::text_width(p, label, &theme::font_small()) + 6.0;
    }
    let shown = widgets::elide(p, value, &theme::font_body(), (rect.right() - 22.0 - tx).max(0.0));
    p.text(Pos2::new(tx, rect.center().y), Align2::LEFT_CENTER, shown, theme::font_body(), theme::TEXT);
    crate::icons::paint(p, crate::icons::Icon::ChevronDown, Pos2::new(rect.right() - 12.0, rect.center().y), 12.0, theme::ICON_SECONDARY);
    resp
}

/// Number of variations, 1–6.
fn stepper(app: &mut App, ui: &mut Ui, r: Rect) {
    ui.painter().rect_stroke(r, theme::cr(theme::RADIUS_MEDIUM), Stroke::new(1.0, theme::BORDER), StrokeKind::Inside);
    let n = app.ai_panel.variations();
    let minus = Rect::from_min_size(r.min, Vec2::new(24.0, r.height()));
    let plus = Rect::from_min_size(Pos2::new(r.right() - 24.0, r.top()), Vec2::new(24.0, r.height()));
    if widgets::icon_button(ui, minus, "ai-var-minus", Icon::Minus, false, "Fewer variations").clicked() && n > 1 {
        app.ai_panel.more -= 1;
    }
    if widgets::icon_button(ui, plus, "ai-var-plus", Icon::Plus, false, "More variations").clicked() && n < 6 {
        app.ai_panel.more += 1;
    }
    let mid = Rect::from_min_max(Pos2::new(minus.right(), r.top()), Pos2::new(plus.left(), r.bottom()));
    ui.painter().text(mid.center(), Align2::CENTER_CENTER, format!("{}\u{d7}", app.ai_panel.variations()), theme::font_body(), theme::TEXT);
    ui.interact(mid, ui.id().with("ai-variations"), Sense::hover()).on_hover_text("Variations: how many different designs to make, side by side");
}

fn is_open(app: &App, menu: Menu) -> bool {
    app.ai_panel.menu.is_some_and(|(m, _)| m == menu)
}

fn toggle(app: &mut App, menu: Menu, anchor: Rect) {
    app.ai_panel.menu = if is_open(app, menu) { None } else { Some((menu, anchor)) };
}

fn menus(app: &mut App, ui: &mut Ui) {
    let Some((menu, anchor)) = app.ai_panel.menu else { return };
    let backend = app.ai_panel.backend.index();
    let running = app.ai_panel.running();
    let chat_ids: Vec<String> = app.ai_panel.sorted_chats().iter().map(|c| c.id.clone()).collect();
    let (labels, current): (Vec<String>, usize) = match menu {
        Menu::Chats | Menu::ChatActions => (vec![], usize::MAX),
        Menu::Action => (ACTIONS.iter().map(|a| a.0.to_string()).collect(), usize::MAX),
        Menu::Format => (FORMATS.iter().map(|f| f.0.to_string()).collect(), app.ai_panel.format),
        Menu::Style => (STYLES.iter().map(|s| s.to_string()).collect(), app.ai_panel.style),
        Menu::Backend => {
            (Backend::ALL.iter().map(|b| if b.installed() { b.label().to_string() } else { format!("{} (not installed)", b.label()) }).collect(), backend)
        }
        Menu::Model => {
            let models = app.ai_panel.models();
            let current = app.ai_panel.model[backend].min(models.len() - 1);
            (models.into_iter().map(|(label, _)| label).collect(), current)
        }
    };
    let items: Vec<MenuItem> = match menu {
        Menu::Chats => {
            let mut v = vec![MenuItem::new("New chat").disabled(running)];
            for c in app.ai_panel.sorted_chats() {
                let when = history::ago(c.updated);
                let note = if c.pinned { format!("Pinned \u{b7} {when}") } else { when };
                v.push(MenuItem::new(c.title.clone()).checked(c.id == app.ai_panel.chat_id).shortcut(&note).disabled(running && c.id != app.ai_panel.chat_id));
            }
            v
        }
        Menu::ChatActions => {
            let pinned = app.ai_panel.current_chat().is_some_and(|c| c.pinned);
            vec![MenuItem::new("Rename chat"), MenuItem::new(if pinned { "Unpin" } else { "Pin to top" }), MenuItem::new("Delete chat").disabled(running)]
        }
        _ => labels.into_iter().enumerate().map(|(i, l)| MenuItem::new(l).checked(i == current)).collect(),
    };
    let pos = anchor.left_bottom() + Vec2::new(0.0, 4.0);
    match popup_menu(ui.ctx(), Id::new(("ai-menu", menu as u8)), pos, anchor.width(), &items, Some(anchor)) {
        MenuResult::Picked(i) => {
            match menu {
                Menu::Chats => {
                    if i == 0 {
                        app.ai_panel.new_chat();
                    } else if let Some(id) = chat_ids.get(i - 1) {
                        if !running {
                            app.ai_panel.open_chat(id);
                            app.ai_panel.save();
                        }
                    }
                }
                Menu::ChatActions => match i {
                    0 => {
                        app.ai_panel.rename_text = app.ai_panel.current_chat().map(|c| c.title.clone()).unwrap_or_default();
                        app.ai_panel.renaming = true;
                    }
                    1 => app.ai_panel.toggle_pin(),
                    _ => app.ai_panel.confirm_delete = true,
                },
                Menu::Action => {
                    app.ai_panel.prompt = ACTIONS[i].1.to_string();
                    app.ai_panel.focus_prompt = true;
                }
                Menu::Format => app.ai_panel.format = i,
                Menu::Style => app.ai_panel.style = i,
                Menu::Backend => app.ai_panel.backend = Backend::ALL[i],
                Menu::Model => app.ai_panel.model[backend] = i,
            }
            app.ai_panel.menu = None;
        }
        MenuResult::Closed => app.ai_panel.menu = None,
        MenuResult::Open => {}
    }
}
