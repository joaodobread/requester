//! Peças da interface. As regras de uso estão em `docs/ui.md`.

use super::theme::Palette;
use super::widgets::{hint, named, pal};
use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{Align, Align2, Button, Color32, ComboBox, CornerRadius, FontId, Layout, Margin, Pos2, Rect, Response, RichText, Sense, Stroke, StrokeKind, TextEdit, Ui, WidgetInfo, WidgetText, WidgetType, pos2, vec2};
pub use egui_phosphor::regular as icon;

/// Altura de tudo o que se clica ou preenche.
pub const CONTROL: f32 = 28.0;
pub const ICON: f32 = 16.0;
const ROUND: CornerRadius = CornerRadius::same(6);

fn icon_font(size: f32) -> FontId {
    FontId::proportional(size)
}

// ---------------------------------------------------------------- botões

fn labeled(r: Response, text: &str) -> Response {
    let on = r.enabled();
    r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, on, text));
    r
}

/// A ação principal da tela.
pub fn primary(ui: &mut Ui, text: &str) -> Response {
    let p = pal(ui);
    ui.add(Button::new(RichText::new(text).color(p.on_accent).strong()).fill(p.accent).stroke(Stroke::NONE).min_size(vec2(96.0, CONTROL)))
}

pub fn action(ui: &mut Ui, icon: &str, text: &str) -> Response {
    let color = pal(ui).text;
    action_in(ui, icon, text, color)
}

pub fn action_in(ui: &mut Ui, icon: &str, text: &str, color: Color32) -> Response {
    let r = ui.add(Button::new((RichText::new(icon).size(ICON).color(color), RichText::new(text).color(color))).min_size(vec2(0.0, CONTROL)));
    labeled(r, text)
}

/// Quanto um botão com ícone ocupa, para o campo ao lado ficar com o resto.
pub fn action_width(ui: &Ui, text: &str) -> f32 {
    let text = ui.painter().layout_no_wrap(text.to_owned(), FontId::proportional(14.0), Color32::WHITE).size().x;
    text + ICON + ui.spacing().icon_spacing + 2.0 * ui.spacing().button_padding.x + 2.0
}

/// Exclui, ou perde algo.
pub fn danger(ui: &mut Ui, text: &str) -> Response {
    let color = pal(ui).red;
    ui.add(Button::new(RichText::new(text).color(color)).min_size(vec2(0.0, CONTROL)))
}

pub fn icon_button(ui: &mut Ui, icon: &str, tip: &str) -> Response {
    let color = pal(ui).muted;
    icon_button_in(ui, icon, tip, color)
}

pub fn icon_button_in(ui: &mut Ui, icon: &str, tip: &str, color: Color32) -> Response {
    let p = pal(ui);
    let (rect, r) = ui.allocate_exact_size(vec2(CONTROL, CONTROL), Sense::click());
    let lit = r.hovered() || r.has_focus();
    if lit {
        ui.painter().rect_filled(rect, ROUND, p.hover);
    }
    let color = if lit && color == p.muted { p.text } else { color };
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, icon, icon_font(ICON), color);
    labeled(r, tip).on_hover_text(tip)
}

/// Liga e desliga um modo.
pub fn toggle(ui: &mut Ui, on: bool, text: &str) -> Response {
    ui.add(Button::new(text).selected(on).min_size(vec2(0.0, CONTROL)))
}

// ---------------------------------------------------------------- abas

/// `detail` aparece apagado ao lado do nome: uma contagem, o tipo do corpo.
pub fn tab(ui: &mut Ui, on: bool, text: &str, detail: &str) -> Response {
    tab_in(ui, on, text, detail, pal(ui).muted)
}

pub fn tab_in(ui: &mut Ui, on: bool, text: &str, detail: &str, color: Color32) -> Response {
    let p = pal(ui);
    let label = |color| {
        let mut job = LayoutJob::default();
        job.append(text, 0.0, TextFormat { valign: Align::Center, ..TextFormat::simple(FontId::proportional(14.0), color) });
        job
    };
    let mut job = label(if on { p.text } else { p.muted });
    if !detail.is_empty() {
        job.append(detail, 6.0, TextFormat { valign: Align::Center, ..TextFormat::simple(FontId::proportional(12.0), color) });
    }
    let galley = ui.painter().layout_job(job);
    let (rect, r) = ui.allocate_exact_size(vec2(galley.size().x + 16.0, CONTROL), Sense::click());
    let name = if detail.is_empty() { text.to_owned() } else { format!("{text} ({detail})") };
    let enabled = r.enabled();
    r.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, enabled, on, &name));
    if (r.hovered() || r.has_focus()) && !on {
        ui.painter().rect_filled(rect.shrink2(vec2(0.0, 2.0)), ROUND, p.hover);
    }
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, p.text);
    if on {
        // Termina em cima da linha que separa as abas do conteúdo.
        let y = rect.bottom() + 1.0;
        ui.painter().hline(rect.left() + 6.0..=rect.right() - 6.0, y, Stroke::new(2.0_f32, p.accent));
    }
    r
}

pub fn tab_value<T: PartialEq>(ui: &mut Ui, current: &mut T, value: T, text: &str, detail: &str) -> Response {
    let r = tab(ui, *current == value, text, detail);
    if r.clicked() {
        *current = value;
    }
    r
}

/// Contagem para o detalhe de uma aba; nada quando é zero.
pub fn count(n: usize) -> String {
    if n > 0 { n.to_string() } else { String::new() }
}

/// A linha logo abaixo das abas.
pub fn line(ui: &mut Ui) {
    let y = ui.cursor().top() - ui.spacing().item_spacing.y + 2.0;
    ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0_f32, pal(ui).border));
    ui.add_space(4.0);
}

// ---------------------------------------------------------------- campos

pub fn field<'a>(ui: &Ui, text: &'a mut String, tip: &str) -> TextEdit<'a> {
    TextEdit::singleline(text).hint_text(hint(ui, tip)).desired_width(f32::INFINITY).margin(vec2(8.0, 5.0))
}

/// Campo com a lupa, para filtrar ou buscar.
pub fn search(ui: &mut Ui, text: &mut String, tip: &str, label: &str, width: f32) -> Response {
    search_with(ui, field(ui, text, tip), label, width)
}

pub fn search_with(ui: &mut Ui, edit: TextEdit, label: &str, width: f32) -> Response {
    const LEFT: f32 = 28.0;
    let width = width.min(ui.available_width());
    let r = ui.add(edit.desired_width(width - LEFT - 8.0).margin(Margin { left: LEFT as i8, right: 8, top: 5, bottom: 5 }));
    let at = pos2(r.rect.left() + 15.0, r.rect.center().y);
    ui.painter().text(at, Align2::CENTER_CENTER, icon::MAGNIFYING_GLASS, icon_font(14.0), pal(ui).muted);
    named(&r, label);
    r
}

pub fn combo(id: impl std::hash::Hash, selected: impl Into<WidgetText>, width: f32) -> ComboBox {
    ComboBox::from_id_salt(id).selected_text(selected).width(width).height(400.0).icon(|ui, rect, visuals, _| {
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, icon::CARET_DOWN, icon_font(12.0), visuals.fg_stroke.color);
    })
}

// ---------------------------------------------------------------- textos

pub fn section(ui: &mut Ui, text: &str) {
    ui.add_space(2.0);
    ui.label(RichText::new(text).strong());
}

pub fn help(ui: &mut Ui, text: &str) -> Response {
    let color = pal(ui).muted;
    ui.add(egui::Label::new(RichText::new(text).small().color(color)).wrap())
}

#[derive(Clone, Copy, PartialEq)]
pub enum Tone {
    Warning,
    Error,
}

pub fn note(ui: &mut Ui, tone: Tone, text: &str) {
    let (icon, color) = match tone {
        Tone::Warning => (icon::WARNING, pal(ui).orange),
        Tone::Error => (icon::WARNING_CIRCLE, pal(ui).red),
    };
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.label(RichText::new(icon).color(color));
        ui.add(egui::Label::new(RichText::new(text).color(color)).wrap());
    });
}

/// Lugar ainda sem conteúdo, com o que fazer para preenchê-lo.
pub fn empty(ui: &mut Ui, icon: &str, title: &str, text: &str) {
    empty_with(ui, icon, title, text, 0.0, |_| {});
}

pub fn empty_with(ui: &mut Ui, icon: &str, title: &str, text: &str, extra: f32, more: impl FnOnce(&mut Ui)) {
    let p = pal(ui);
    ui.vertical_centered(|ui| {
        ui.add_space(((ui.available_height() - 96.0 - extra) * 0.45).max(8.0));
        ui.label(RichText::new(icon).size(32.0).color(p.muted.gamma_multiply(0.7)));
        ui.add_space(2.0);
        if !title.is_empty() {
            ui.label(RichText::new(title).strong());
        }
        ui.add(egui::Label::new(RichText::new(text).color(p.muted)).wrap());
        more(ui);
    });
}

// ---------------------------------------------------------------- listas

/// Uma linha clicável de lista, ainda sem conteúdo.
pub fn row(ui: &mut Ui, on: bool, sense: Sense, name: &str) -> Response {
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), CONTROL), sense);
    let enabled = r.enabled();
    r.widget_info(|| WidgetInfo::selected(WidgetType::Button, enabled, on, name));
    row_back(ui, rect, on, r.hovered() || r.has_focus() || r.context_menu_opened());
    r
}

pub fn row_back(ui: &Ui, rect: Rect, on: bool, lit: bool) {
    let p = pal(ui);
    if on {
        ui.painter().rect_filled(rect, ROUND, p.selection);
    } else if lit {
        ui.painter().rect_filled(rect, ROUND, p.hover);
    }
}

/// Um ícone e um texto em uma linha; corta o que passar de `right`.
pub fn row_text(ui: &Ui, rect: Rect, left: f32, icon: &str, icon_color: Color32, text: &str) {
    ui.painter().text(pos2(left + 8.0, rect.center().y), Align2::CENTER_CENTER, icon, icon_font(ICON), icon_color);
    cut_text(ui, pos2(left + 24.0, rect.center().y), rect.right() - 8.0, text, 14.0, pal(ui).text);
}

/// Texto em uma linha só, centrado na altura de `at`. Devolve onde terminou.
pub fn cut_text(ui: &Ui, at: Pos2, right: f32, text: &str, size: f32, color: Color32) -> f32 {
    let mut job = LayoutJob::simple_singleline(text.to_owned(), FontId::proportional(size), color);
    job.wrap = TextWrapping::truncate_at_width((right - at.x).max(10.0));
    let galley = ui.painter().layout_job(job);
    let end = at.x + galley.size().x;
    ui.painter().galley(pos2(at.x, at.y - galley.size().y / 2.0), galley, color);
    end
}

pub fn tag_font() -> FontId {
    FontId::proportional(11.0)
}

pub fn tag(ui: &mut Ui, text: &str, color: Color32) -> Response {
    ui.label(RichText::new(text).font(tag_font()).strong().color(color))
}

// ---------------------------------------------------------------- modais

#[derive(Clone, Copy)]
pub enum Size {
    /// Perguntas.
    S,
    /// Formulários.
    M,
    /// Listas com detalhe.
    L,
}

pub fn width(ui: &mut Ui, size: Size) {
    let window = ui.ctx().content_rect().width();
    let width = match size {
        Size::S => 440.0,
        Size::M => 640.0,
        Size::L => (window * 0.8).clamp(760.0, 1100.0),
    };
    ui.set_width(width.min(window - 80.0));
}

pub fn title(ui: &mut Ui, text: &str, close: &mut bool) {
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            *close |= icon_button(ui, icon::X, tr!("Close", "Fechar")).clicked();
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| ui.add(egui::Label::new(RichText::new(text).heading()).truncate()));
        });
    });
    ui.add_space(6.0);
}

/// Ações do modal. Vêm da direita para a esquerda: a principal é a primeira.
pub fn footer<T>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> T) -> T {
    ui.add_space(10.0);
    ui.allocate_ui_with_layout(vec2(ui.available_width(), CONTROL), Layout::right_to_left(Align::Center), add).inner
}

// ---------------------------------------------------------------- marca

/// O desenho de `assets/requester.svg`.
pub fn logo(ui: &mut Ui, size: f32) -> Response {
    let (rect, r) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    let at = |x: f32, y: f32| rect.min + vec2(x - 12.0, y - 12.0) * (size / 232.0);
    let painter = ui.painter();
    painter.rect_filled(rect, size * 0.23, Color32::from_rgb(0x20, 0x24, 0x2c));
    painter.rect_stroke(rect, size * 0.23, Stroke::new(1.0_f32, Color32::from_rgb(0x3a, 0x41, 0x4f)), StrokeKind::Inside);
    let width = size * 26.0 / 232.0;
    let draw = |points: Vec<Pos2>, color: Color32| {
        for end in [points[0], points[points.len() - 1]] {
            painter.circle_filled(end, width / 2.0, color);
        }
        painter.line(points, Stroke::new(width, color));
    };
    let bow = (0..=16).map(|i| (i as f32 / 16.0 - 0.5) * std::f32::consts::PI).map(|a| at(140.0 + 42.0 * a.cos(), 104.0 + 42.0 * a.sin()));
    draw([at(73.0, 196.0), at(73.0, 62.0)].into_iter().chain(bow).chain([at(118.0, 146.0)]).collect(), Color32::from_rgb(0xe8, 0xa6, 0x57));
    draw(vec![at(138.0, 120.0), at(112.0, 146.0), at(176.0, 196.0)], Color32::from_rgb(0x5f, 0xd0, 0xc5));
    r.widget_info(|| WidgetInfo::labeled(WidgetType::Image, true, "Requester"));
    r
}

/// Cor do ícone de cada coisa que se cria.
pub fn kind_color(p: &Palette, icon: &str) -> Color32 {
    match icon {
        icon::GLOBE => p.green,
        icon::GRAPH | icon::PLUGS_CONNECTED | icon::SHARE_NETWORK => p.purple,
        icon::FOLDER => p.accent,
        icon::BRACKETS_CURLY => p.known,
        icon::FLASK => p.blue,
        _ => p.muted,
    }
}

/// Opção dentro de um seletor ou menu.
pub fn choice(ui: &mut Ui, on: bool, text: impl Into<WidgetText>) -> Response {
    ui.selectable_label(on, text.into())
}
