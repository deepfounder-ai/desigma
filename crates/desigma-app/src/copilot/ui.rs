//! The copilot column: a local model that can read and edit the open design.

use super::{check_connection, send, Speaker};
use crate::app::App;
use crate::comments::ui as buttons;
use crate::i18n;
use crate::theme;
use crate::widgets;
use egui::{Align2, Id, Key, Modifiers, Pos2, Rect, ScrollArea, Sense, TextEdit, Ui, Vec2};

pub const WIDTH: f32 = 320.0;

const PAD: f32 = 12.0;

pub fn show(app: &mut App, ui: &mut Ui, rect: Rect) {
    let p = ui.painter().clone();
    p.rect_filled(rect, 0.0, theme::BG);
    widgets::vline(&p, rect.left(), rect.top(), rect.bottom(), theme::BORDER);

    let left = rect.left() + PAD;
    let right = rect.right() - PAD;
    let width = (right - left).max(0.0);
    let title = i18n::tr("Copilot");
    p.text(Pos2::new(left, rect.top() + 22.0), Align2::LEFT_CENTER, title, theme::font_body_strong(), theme::TEXT);
    let close_w = buttons::button_width(&p, "Close");
    let close_r = Rect::from_min_size(Pos2::new(right - close_w, rect.top() + 8.0), Vec2::new(close_w, 28.0));
    if buttons::button(ui, close_r, "copilot-close", "Close", false, true).clicked() {
        app.copilot.open = false;
        return;
    }

    let model_label = if app.copilot.model.trim().is_empty() { i18n::tr("Model") } else { app.copilot.model.as_str() };
    let model_w = widgets::text_width(&p, model_label, &theme::font_small()).min(width - 8.0);
    let model_r = Rect::from_min_size(Pos2::new(left, rect.top() + 36.0), Vec2::new(model_w + 8.0, 18.0));
    let model_hit = ui.interact(model_r, ui.id().with("copilot-model"), Sense::click());
    p.text(model_r.left_center(), Align2::LEFT_CENTER, model_label, theme::font_small(), theme::TEXT_SECONDARY);
    if model_hit.clicked() {
        app.copilot.settings = !app.copilot.settings;
    }

    let mut y = rect.top() + 58.0;
    if app.copilot.settings || app.copilot.model.trim().is_empty() {
        y = settings(app, ui, left, width, y);
    }

    let input_h = 64.0;
    let input_top = rect.bottom() - PAD - input_h;
    let list = Rect::from_min_max(Pos2::new(left, y), Pos2::new(right, input_top - 8.0));
    if list.height() > 24.0 {
        messages(app, ui, list);
    }
    composer(app, ui, Rect::from_min_max(Pos2::new(left, input_top), Pos2::new(right, rect.bottom() - PAD)));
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
    let w = buttons::button_width(&p, label).min(width);
    let r = Rect::from_min_size(Pos2::new(left, y), Vec2::new(w, 28.0));
    if buttons::button(ui, r, "copilot-check", label, false, !app.copilot.busy()).clicked() {
        check_connection(app, ui.ctx());
    }
    y + 40.0
}

fn messages(app: &mut App, ui: &mut Ui, rect: Rect) {
    if app.copilot.lines.is_empty() && !app.copilot.busy() {
        ui.painter().text(
            rect.left_top() + Vec2::new(0.0, 8.0),
            Align2::LEFT_TOP,
            i18n::tr("Copilot uses a local Ollama model and can read and edit this design."),
            theme::font_small(),
            theme::TEXT_SECONDARY,
        );
        return;
    }
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    child.set_clip_rect(rect);
    ScrollArea::vertical().id_salt("copilot-log").auto_shrink([false, false]).stick_to_bottom(true).show(&mut child, |ui| {
        ui.set_width(rect.width());
        ui.spacing_mut().item_spacing.y = 8.0;
        for line in &app.copilot.lines {
            let (who, col) = match line.speaker {
                Speaker::User => (i18n::tr("You"), theme::TEXT),
                Speaker::Copilot => (i18n::tr("Copilot"), theme::TEXT),
                Speaker::Note => ("", theme::TEXT_SECONDARY),
            };
            if !who.is_empty() {
                ui.label(egui::RichText::new(who).font(theme::font_small_strong()).color(theme::TEXT_SECONDARY));
            }
            ui.label(egui::RichText::new(&line.text).font(theme::font_small()).color(col));
        }
        if app.copilot.busy() {
            ui.label(egui::RichText::new(i18n::tr("Thinking…")).font(theme::font_small()).color(theme::TEXT_TERTIARY));
        }
    });
}

fn composer(app: &mut App, ui: &mut Ui, rect: Rect) {
    let send_w = 72.0_f32.min(rect.width() * 0.4);
    let field = Rect::from_min_max(rect.min, Pos2::new(rect.right() - send_w - 6.0, rect.bottom()));
    ui.painter().rect_filled(field, theme::cr(theme::RADIUS_MEDIUM), theme::BG_SECONDARY);
    let draft_id = Id::new("copilot-draft");
    let focused = ui.memory(|m| m.has_focus(draft_id));
    let submit = focused && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
    ui.put(
        field,
        TextEdit::multiline(&mut app.copilot.draft)
            .id(draft_id)
            .font(theme::font_small())
            .text_color(theme::TEXT)
            .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(8, 6)))
            .hint_text(egui::RichText::new(i18n::tr("Ask Copilot to change this design")).color(theme::TEXT_TERTIARY))
            .desired_width(field.width())
            .desired_rows(2),
    );
    if app.copilot.draft.chars().count() > 4000 {
        app.copilot.draft = app.copilot.draft.chars().take(4000).collect();
    }
    let send_r = Rect::from_min_size(Pos2::new(rect.right() - send_w, rect.bottom() - 28.0), Vec2::new(send_w, 28.0));
    let can_send = !app.copilot.busy() && !app.copilot.draft.trim().is_empty();
    let sent = buttons::button(ui, send_r, "copilot-send", "Send", true, can_send).clicked() && can_send;
    if (sent || submit) && can_send {
        send(app, ui.ctx());
    }
}

fn field(ui: &mut Ui, rect: Rect, id: Id, text: &mut String, hint: &str) {
    ui.painter().rect_filled(rect, theme::cr(theme::RADIUS_MEDIUM), theme::BG_SECONDARY);
    ui.put(
        rect,
        TextEdit::singleline(text)
            .id(id)
            .font(theme::font_small())
            .text_color(theme::TEXT)
            .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(8, 0)))
            .hint_text(egui::RichText::new(hint).color(theme::TEXT_TERTIARY))
            .desired_width(rect.width()),
    );
}
