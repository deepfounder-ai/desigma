//! The copilot column, laid out like the chat panels of Cursor and VS Code: a header with
//! New chat, your messages in bubbles, the answers as plain text, a card for each applied
//! change with Undo, and a composer at the bottom that holds the context, the model and Send.

use super::{check_connection, design_rev, persist, send, undo_applied, Line, Speaker, CARD_ROWS};
use crate::app::App;
use crate::comments::ui as buttons;
use crate::i18n;
use crate::icons::{self, Icon};
use crate::theme;
use crate::widgets::{self, menu::popup_menu, menu::MenuItem, menu::MenuResult};
use egui::{Align, Align2, Id, Key, Margin, Modifiers, Pos2, Rect, RichText, ScrollArea, Sense, Stroke, StrokeKind, TextEdit, Ui, UiBuilder, Vec2};
use std::time::Duration;

pub const WIDTH: f32 = 340.0;

const PAD: f32 = 12.0;
const HEADER_H: f32 = 40.0;
const CHIP_H: f32 = 22.0;
const BAR_H: f32 = 28.0;
const INPUT_MIN: f32 = 36.0;
const INPUT_MAX: f32 = 140.0;
const ROW_H: f32 = 24.0;

pub fn show(app: &mut App, ui: &mut Ui, rect: Rect) {
    let p = ui.painter().clone();
    p.rect_filled(rect, 0.0, theme::BG);
    widgets::vline(&p, rect.left(), rect.top(), rect.bottom(), theme::BORDER);
    if !app.copilot.probed && !app.copilot.busy() {
        app.copilot.probed = true;
        check_connection(app, ui.ctx(), true);
    }
    header(app, ui, Rect::from_min_size(rect.min, Vec2::new(rect.width(), HEADER_H)));

    let body = Rect::from_min_max(Pos2::new(rect.left() + PAD, rect.top() + HEADER_H + 8.0), Pos2::new(rect.right() - PAD, rect.bottom() - PAD));
    let mut top = body.top();
    if app.copilot.settings {
        top = settings(app, ui, body.left(), body.width(), top);
    }
    let composer_r = Rect::from_min_max(Pos2::new(body.left(), body.bottom() - composer_height(app, ui, body.width())), body.max);
    messages(app, ui, Rect::from_min_max(Pos2::new(body.left(), top), Pos2::new(body.right(), composer_r.top() - 8.0)));
    composer(app, ui, composer_r);
}

fn header(app: &mut App, ui: &mut Ui, rect: Rect) {
    let p = ui.painter().clone();
    widgets::hline(&p, rect.left(), rect.right(), rect.bottom(), theme::BORDER);
    icons::paint(&p, Icon::Sparkle, Pos2::new(rect.left() + PAD + 8.0, rect.center().y), 16.0, theme::ICON_SELECTED);
    p.text(Pos2::new(rect.left() + PAD + 24.0, rect.center().y), Align2::LEFT_CENTER, i18n::tr("Copilot"), theme::font_body_strong(), theme::TEXT);
    let slot = |x: f32| Rect::from_min_size(Pos2::new(x, rect.center().y - 12.0), Vec2::splat(24.0));
    let mut x = rect.right() - PAD - 24.0;
    if widgets::icon_button(ui, slot(x), "copilot-close", Icon::Close, false, "Close").clicked() {
        app.copilot.open = false;
    }
    x -= 28.0;
    if buttons::dots_button(ui, slot(x), "copilot-settings", i18n::tr("Ollama settings")).clicked() {
        app.copilot.settings = !app.copilot.settings;
    }
    x -= 28.0;
    if widgets::icon_button(ui, slot(x), "copilot-new", Icon::Plus, false, "New chat").clicked() {
        app.copilot.new_chat();
    }
}

fn settings(app: &mut App, ui: &mut Ui, left: f32, width: f32, mut y: f32) -> f32 {
    let p = ui.painter().clone();
    p.text(Pos2::new(left, y + 8.0), Align2::LEFT_CENTER, i18n::tr("Ollama host"), theme::font_small(), theme::TEXT_SECONDARY);
    y += 18.0;
    field(ui, Rect::from_min_size(Pos2::new(left, y), Vec2::new(width, 28.0)), Id::new("copilot-host"), &mut app.copilot.host, "http://127.0.0.1:11434");
    y += 34.0;
    p.text(Pos2::new(left, y + 8.0), Align2::LEFT_CENTER, i18n::tr("Model"), theme::font_small(), theme::TEXT_SECONDARY);
    y += 18.0;
    field(ui, Rect::from_min_size(Pos2::new(left, y), Vec2::new(width, 28.0)), Id::new("copilot-model-name"), &mut app.copilot.model, "llama3.2");
    y += 36.0;
    let label = "Check connection";
    let r = Rect::from_min_size(Pos2::new(left, y), Vec2::new(buttons::button_width(&p, label).min(width), 28.0));
    if buttons::button(ui, r, "copilot-check", label, false, !app.copilot.busy()).clicked() {
        check_connection(app, ui.ctx(), false);
    }
    y + 40.0
}

fn messages(app: &mut App, ui: &mut Ui, rect: Rect) {
    if rect.height() < 24.0 {
        return;
    }
    if app.copilot.lines.is_empty() && !app.copilot.busy() {
        welcome(app, ui, rect);
        return;
    }
    let rev = design_rev(app);
    let busy = app.copilot.busy();
    let mut undo = None;
    let mut child = ui.new_child(UiBuilder::new().max_rect(rect));
    child.set_clip_rect(rect);
    ScrollArea::vertical().id_salt("copilot-log").auto_shrink([false, false]).stick_to_bottom(true).show(&mut child, |ui| {
        ui.set_width(rect.width());
        ui.spacing_mut().item_spacing.y = 10.0;
        for (i, line) in app.copilot.lines.iter().enumerate() {
            match line.speaker {
                Speaker::User => bubble(ui, &line.text),
                Speaker::Copilot => {
                    ui.label(RichText::new(&line.text).font(theme::font_body()).color(theme::TEXT));
                }
                Speaker::Note => {
                    ui.label(RichText::new(&line.text).font(theme::font_small()).color(theme::TEXT_SECONDARY));
                }
                Speaker::Error => {
                    ui.label(RichText::new(&line.text).font(theme::font_small()).color(theme::DANGER));
                }
                Speaker::Applied => {
                    if card(ui, line, rev) {
                        undo = Some(i);
                    }
                }
            }
        }
        if busy {
            thinking(ui);
        }
    });
    if let Some(i) = undo {
        undo_applied(app, i);
    }
}

/// Your message: a filled, rounded box.
fn bubble(ui: &mut Ui, text: &str) {
    egui::Frame::new()
        .fill(theme::BG_SECONDARY)
        .stroke(Stroke::new(1.0, theme::BORDER))
        .corner_radius(theme::cr(8))
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(text).font(theme::font_body()).color(theme::TEXT));
        });
}

/// What an answer changed, with Undo while it is still the latest edit. True when Undo was clicked.
fn card(ui: &mut Ui, line: &Line, rev: u64) -> bool {
    let mut undo = false;
    let count = line.changes.len();
    egui::Frame::new().fill(theme::BG).stroke(Stroke::new(1.0, theme::BORDER)).corner_radius(theme::cr(8)).inner_margin(Margin::same(8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let title = if line.undone {
            i18n::tr("Undone").to_string()
        } else if count == 1 {
            i18n::tr("1 change applied").to_string()
        } else {
            i18n::trf("{} changes applied", &[&count.to_string()])
        };
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
            let (icon, col) = if line.undone { (Icon::Reset, theme::ICON_TERTIARY) } else { (Icon::Check, theme::DEV_READY) };
            icons::paint(ui.painter(), icon, r.center(), 16.0, col);
            ui.label(RichText::new(title).font(theme::font_small_strong()).color(theme::TEXT));
            if !line.undone && line.rev == rev {
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    let (r, _) = ui.allocate_exact_size(Vec2::new(buttons::button_width(ui.painter(), "Undo"), 22.0), Sense::hover());
                    undo = buttons::button(ui, r, "copilot-undo", "Undo", false, true).clicked();
                });
            }
        });
        for row in line.changes.iter().take(CARD_ROWS) {
            ui.label(RichText::new(row).font(theme::font_small()).color(theme::TEXT_SECONDARY));
        }
        if count > CARD_ROWS {
            let more = i18n::trf("and {} more", &[&(count - CARD_ROWS).to_string()]);
            ui.label(RichText::new(more).font(theme::font_small()).color(theme::TEXT_TERTIARY));
        }
    });
    undo
}

/// Three pulsing dots while the model works.
fn thinking(ui: &mut Ui) {
    let t = ui.input(|i| i.time);
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(Vec2::new(28.0, 14.0), Sense::hover());
        for k in 0..3 {
            let phase = ((t * 5.0 - f64::from(k) * 0.7).sin() * 0.5 + 0.5) as f32;
            ui.painter().circle_filled(
                Pos2::new(r.left() + 4.0 + k as f32 * 9.0, r.center().y),
                2.4,
                theme::TEXT_SECONDARY.gamma_multiply(0.25 + 0.75 * phase),
            );
        }
        ui.label(RichText::new(i18n::tr("Thinking…")).font(theme::font_small()).color(theme::TEXT_TERTIARY));
    });
    ui.ctx().request_repaint_after(Duration::from_millis(50));
}

/// The empty chat: what Copilot is, and a few things to try.
fn welcome(app: &mut App, ui: &mut Ui, rect: Rect) {
    let p = ui.painter().with_clip_rect(rect);
    let c = Pos2::new(rect.left() + 20.0, rect.top() + 28.0);
    p.circle_filled(c, 18.0, theme::BG_SECONDARY);
    icons::paint(&p, Icon::Sparkle, c, 18.0, theme::ICON_SELECTED);
    let mut y = c.y + 30.0;
    p.text(Pos2::new(rect.left(), y), Align2::LEFT_TOP, i18n::tr("Ask Copilot"), theme::font_large_strong(), theme::TEXT);
    y += 26.0;
    let intro = i18n::tr("Describe a change in plain words. It reads this design and edits it on your computer with Ollama.");
    let g = p.layout(intro.to_string(), theme::font_small(), theme::TEXT_SECONDARY, rect.width());
    let h = g.size().y;
    p.galley(Pos2::new(rect.left(), y), g, theme::TEXT_SECONDARY);
    y += h + 16.0;
    let ideas = if app.selection.is_empty() {
        [i18n::tr("Summarize what is on this page"), i18n::tr("Add a title text at the top"), i18n::tr("Rename the layers so they describe their content")]
    } else {
        [i18n::tr("Make this 20% wider"), i18n::tr("Change the fill color to blue"), i18n::tr("Round the corners and add a border")]
    };
    for (i, idea) in ideas.into_iter().enumerate() {
        let r = Rect::from_min_size(Pos2::new(rect.left(), y), Vec2::new(rect.width(), 30.0));
        y += 36.0;
        if r.bottom() > rect.bottom() {
            break;
        }
        let hit = ui.interact(r, Id::new(("copilot-idea", i)), Sense::click());
        if hit.hovered() {
            p.rect_filled(r, theme::cr(theme::RADIUS_MEDIUM), theme::BG_SECONDARY);
        }
        p.rect_stroke(r, theme::cr(theme::RADIUS_MEDIUM), Stroke::new(1.0, theme::BORDER), StrokeKind::Inside);
        let shown = widgets::elide(&p, idea, &theme::font_small(), r.width() - 20.0);
        p.text(Pos2::new(r.left() + 10.0, r.center().y), Align2::LEFT_CENTER, shown, theme::font_small(), theme::TEXT);
        if hit.clicked() {
            app.copilot.draft = idea.to_string();
            app.copilot.focus = true;
        }
    }
}

/// What the model is shown: the selected layers, or the whole page.
fn context_label(app: &App) -> String {
    match app.selection.as_slice() {
        [] => i18n::tr("Whole page").to_string(),
        [id] => app.doc.get(*id).map(|n| n.name.clone()).unwrap_or_default(),
        many => i18n::trf("{} layers selected", &[&many.len().to_string()]),
    }
}

fn input_height(ui: &Ui, text: &str, width: f32) -> f32 {
    let probe = if text.is_empty() { " " } else { text };
    let g = ui.painter().layout(probe.to_string(), theme::font_body(), theme::TEXT, (width - 24.0).max(10.0));
    (g.size().y + 14.0).clamp(INPUT_MIN, INPUT_MAX)
}

fn composer_height(app: &App, ui: &Ui, width: f32) -> f32 {
    8.0 + CHIP_H + 4.0 + input_height(ui, &app.copilot.draft, width) + 4.0 + BAR_H + 8.0
}

fn composer(app: &mut App, ui: &mut Ui, rect: Rect) {
    let p = ui.painter().clone();
    let draft_id = Id::new("copilot-draft");
    let focused = ui.memory(|m| m.has_focus(draft_id));
    let radius = theme::cr(10);
    p.rect_filled(rect, radius, theme::BG_SECONDARY);
    p.rect_stroke(rect, radius, Stroke::new(1.0, if focused { theme::BORDER_SELECTED } else { theme::BORDER }), StrokeKind::Inside);

    // what the model will see
    let chip_text = widgets::elide(&p, &context_label(app), &theme::font_small(), rect.width() - 16.0 - 28.0);
    let chip_w = widgets::text_width(&p, &chip_text, &theme::font_small()) + 28.0;
    let chip = Rect::from_min_size(Pos2::new(rect.left() + 8.0, rect.top() + 8.0), Vec2::new(chip_w, CHIP_H));
    p.rect_filled(chip, theme::cr(theme::RADIUS_MEDIUM), theme::BG_TERTIARY);
    icons::paint(&p, Icon::Page, Pos2::new(chip.left() + 11.0, chip.center().y), 12.0, theme::ICON_SECONDARY);
    p.text(Pos2::new(chip.left() + 22.0, chip.center().y), Align2::LEFT_CENTER, chip_text, theme::font_small(), theme::TEXT_SECONDARY);

    // the message
    let ih = input_height(ui, &app.copilot.draft, rect.width());
    let input_r = Rect::from_min_size(Pos2::new(rect.left() + 8.0, chip.bottom() + 4.0), Vec2::new(rect.width() - 16.0, ih));
    let submit = focused && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
    let edit = TextEdit::multiline(&mut app.copilot.draft)
        .id(draft_id)
        .font(theme::font_body())
        .text_color(theme::TEXT)
        .frame(egui::Frame::NONE.inner_margin(Margin::symmetric(4, 4)))
        .hint_text(RichText::new(i18n::tr("Ask Copilot to change this design")).color(theme::TEXT_TERTIARY))
        .desired_width(input_r.width())
        .desired_rows(1);
    let resp = ui
        .scope_builder(UiBuilder::new().max_rect(input_r), |ui| {
            ScrollArea::vertical().id_salt("copilot-draft-scroll").max_height(ih).show(ui, |ui| ui.add(edit)).inner
        })
        .inner;
    if app.copilot.focus {
        resp.request_focus();
        app.copilot.focus = false;
    }
    if app.copilot.draft.chars().count() > 4000 {
        app.copilot.draft = app.copilot.draft.chars().take(4000).collect();
    }

    // model on the left, Send on the right
    let bar_y = rect.bottom() - 8.0 - BAR_H;
    model_pill(app, ui, rect, bar_y);
    let busy = app.copilot.busy();
    let can_send = !busy && !app.copilot.draft.trim().is_empty();
    let d = 26.0;
    let send_r = Rect::from_center_size(Pos2::new(rect.right() - 8.0 - d / 2.0, bar_y + BAR_H / 2.0), Vec2::splat(d));
    let hit = ui.interact(send_r, Id::new("copilot-send"), if busy || can_send { Sense::click() } else { Sense::hover() });
    let bg = match (busy, can_send, hit.hovered()) {
        (true, _, _) => theme::TEXT,
        (_, true, true) => theme::BG_BRAND_HOVER,
        (_, true, false) => theme::BG_BRAND,
        _ => theme::BG_TERTIARY,
    };
    p.circle_filled(send_r.center(), d / 2.0, bg);
    if busy {
        p.rect_filled(Rect::from_center_size(send_r.center(), Vec2::splat(8.0)), theme::cr(1), theme::BG);
    } else {
        arrow_up(&p, send_r.center(), if can_send { theme::TEXT } else { theme::TEXT_DISABLED });
    }
    let clicked = hit.clicked();
    hit.on_hover_text(i18n::tr(if busy { "Stop" } else { "Send" }));
    if clicked && busy {
        app.copilot.stop();
    } else if (clicked || submit) && can_send {
        send(app, ui.ctx());
    }
}

fn arrow_up(p: &egui::Painter, c: Pos2, col: egui::Color32) {
    let s = Stroke::new(1.8, col);
    p.line_segment([c + Vec2::new(0.0, 5.0), c + Vec2::new(0.0, -5.0)], s);
    p.line_segment([c + Vec2::new(-4.5, -0.5), c + Vec2::new(0.0, -5.0)], s);
    p.line_segment([c + Vec2::new(4.5, -0.5), c + Vec2::new(0.0, -5.0)], s);
}

/// The model name with a chevron; opens the list of models Ollama has.
fn model_pill(app: &mut App, ui: &mut Ui, rect: Rect, bar_y: f32) {
    let p = ui.painter().clone();
    let font = theme::font_small();
    let name = if app.copilot.model.trim().is_empty() { i18n::tr("Select model").to_string() } else { app.copilot.model.clone() };
    let shown = widgets::elide(&p, &name, &font, rect.width() - 16.0 - 26.0 - 8.0 - 28.0);
    let pill = Rect::from_min_size(Pos2::new(rect.left() + 8.0, bar_y + 2.0), Vec2::new(widgets::text_width(&p, &shown, &font) + 28.0, 24.0));
    let hit = ui.interact(pill, Id::new("copilot-model-pill"), Sense::click());
    let open_id = Id::new("copilot-model-open");
    let mut open = ui.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false);
    if hit.hovered() || open {
        p.rect_filled(pill, theme::cr(theme::RADIUS_MEDIUM), theme::BG_TERTIARY);
    }
    p.text(Pos2::new(pill.left() + 8.0, pill.center().y), Align2::LEFT_CENTER, shown, font, theme::TEXT_SECONDARY);
    icons::paint(&p, Icon::ChevronDown, Pos2::new(pill.right() - 10.0, pill.center().y), 12.0, theme::ICON_SECONDARY);
    if hit.clicked() {
        if app.copilot.models.is_empty() {
            // nothing listed yet: ask Ollama, and show the host in case it is not at the default
            app.copilot.settings = true;
            check_connection(app, ui.ctx(), true);
        } else {
            open = !open;
        }
    }
    if open {
        let items: Vec<MenuItem> = app.copilot.models.iter().map(|m| MenuItem::new(m.clone()).checked(*m == app.copilot.model)).collect();
        let height = items.len() as f32 * ROW_H + 12.0;
        match popup_menu(ui.ctx(), open_id.with("menu"), Pos2::new(pill.left(), pill.top() - height - 4.0), 200.0, &items, Some(pill)) {
            MenuResult::Picked(i) => {
                if let Some(name) = app.copilot.models.get(i).cloned() {
                    app.copilot.choose(&name);
                    persist(app);
                }
                open = false;
            }
            MenuResult::Closed => open = false,
            MenuResult::Open => {}
        }
    }
    ui.data_mut(|d| d.insert_temp(open_id, open));
}

fn field(ui: &mut Ui, rect: Rect, id: Id, text: &mut String, hint: &str) {
    ui.painter().rect_filled(rect, theme::cr(theme::RADIUS_MEDIUM), theme::BG_SECONDARY);
    ui.put(
        rect,
        TextEdit::singleline(text)
            .id(id)
            .font(theme::font_small())
            .text_color(theme::TEXT)
            .frame(egui::Frame::NONE.inner_margin(Margin::symmetric(8, 0)))
            .hint_text(RichText::new(hint).color(theme::TEXT_TERTIARY))
            .desired_width(rect.width()),
    );
}
