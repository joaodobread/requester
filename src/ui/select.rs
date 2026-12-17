//! Seleção de texto que continua valendo fora da parte visível, e a rolagem ao arrastar.
//!
//! A seleção dos rótulos do egui some quando uma das pontas sai da tela, o que
//! impede selecionar mais do que cabe nela.

use super::widgets::pal;
use egui::style::ScrollAnimation;
use egui::text::CCursor;
use egui::{Event, Galley, Id, Pos2, Rect, Sense, Ui, Vec2, pos2, vec2};
use std::ops::Range;
use std::sync::Arc;

/// Distância da borda em que a rolagem já começa, para quem está com a janela colada na tela.
const EDGE: f32 = 14.0;

/// Posições em bytes do texto inteiro.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Selection {
    pub anchor: usize,
    pub head: usize,
}

impl Selection {
    pub fn range(self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }
}

/// Um pedaço do texto que está na tela.
pub struct Line {
    pub range: Range<usize>,
    pub pos: Pos2,
    pub galley: Arc<Galley>,
}

impl Line {
    fn x(&self, text: &str, at: usize) -> f32 {
        let chars = text[self.range.start..at.clamp(self.range.start, self.range.end)].chars().count();
        self.pos.x + self.galley.pos_from_cursor(CCursor::new(chars)).left()
    }

    /// O fundo da parte selecionada.
    pub fn highlight(&self, text: &str, s: Selection, height: f32) -> Option<Rect> {
        let r = s.range();
        if r.is_empty() || r.start > self.range.end || r.end <= self.range.start {
            return None;
        }
        // Um pouco além do fim mostra que a quebra de linha está junto.
        let extra = if r.end > self.range.end { 6.0 } else { 0.0 };
        let (a, b) = (self.x(text, r.start), self.x(text, r.end) + extra);
        (b > a).then(|| Rect::from_min_max(pos2(a, self.pos.y), pos2(b, self.pos.y + height)))
    }
}

fn locate(text: &str, lines: &[Line], height: f32, pos: Pos2) -> Option<usize> {
    let line = lines.iter().find(|l| pos.y < l.pos.y + height).or(lines.last())?;
    let chars = line.galley.cursor_from_pos(vec2(pos.x - line.pos.x, height * 0.5)).index;
    let shown = &text[line.range.clone()];
    Some(line.range.start + shown.char_indices().nth(chars).map_or(shown.len(), |(i, _)| i))
}

fn word(text: &str, at: usize) -> Selection {
    let part = |c: char| c.is_alphanumeric() || c == '_' || c == '-';
    let start = text[..at].char_indices().rev().take_while(|(_, c)| part(*c)).last().map_or(at, |(i, _)| i);
    let end = text[at..].find(|c| !part(c)).map_or(text.len(), |i| at + i);
    Selection { anchor: start, head: end }
}

fn row(text: &str, at: usize) -> Selection {
    let start = text[..at].rfind('\n').map_or(0, |i| i + 1);
    Selection { anchor: start, head: text[at..].find('\n').map_or(text.len(), |i| at + i) }
}

/// Mouse e teclado sobre as linhas visíveis. Chamar dentro da rolagem, depois de desenhá-las.
pub fn interact(ui: &mut Ui, id: Id, text: &str, lines: &[Line], height: f32, selected: &mut Option<Selection>) {
    let r = ui.interact(ui.clip_rect(), id, Sense::click_and_drag()).on_hover_cursor(egui::CursorIcon::Text);
    let shift = ui.input(|i| i.modifiers.shift);
    let pos = r.interact_pointer_pos();
    if let Some(at) = pos.and_then(|p| locate(text, lines, height, p)) {
        let pressed = r.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_pressed());
        if r.triple_clicked() {
            *selected = Some(row(text, at));
        } else if r.double_clicked() {
            *selected = Some(word(text, at));
        } else if pressed {
            r.request_focus();
            let anchor = selected.filter(|_| shift).map_or(at, |s| s.anchor);
            *selected = Some(Selection { anchor, head: at });
        } else if r.dragged_by(egui::PointerButton::Primary)
            && let Some(s) = selected
        {
            s.head = at;
        }
    }
    if r.dragged_by(egui::PointerButton::Primary) {
        scroll(ui);
    }
    let chosen = selected.map(|s| &text[s.range()]).filter(|t| !t.is_empty());
    if r.has_focus() {
        let (copy, all) = ui.input_mut(|i| (i.events.iter().any(|e| matches!(e, Event::Copy)), i.consume_key(egui::Modifiers::COMMAND, egui::Key::A)));
        if let Some(t) = chosen.filter(|_| copy) {
            ui.ctx().copy_text(t.to_owned());
        }
        if all {
            *selected = Some(Selection { anchor: 0, head: text.len() });
        }
    }
    r.context_menu(|ui| {
        if ui.add_enabled(chosen.is_some(), egui::Button::new(tr!("Copy selection", "Copiar seleção")).shortcut_text(keys!("C"))).clicked()
            && let Some(t) = chosen
        {
            ui.ctx().copy_text(t.to_owned());
        }
        if ui.add(egui::Button::new(tr!("Select all", "Selecionar tudo")).shortcut_text(keys!("A"))).clicked() {
            *selected = Some(Selection { anchor: 0, head: text.len() });
            r.request_focus();
        }
    });
}

/// Cor de fundo da seleção.
pub fn color(ui: &Ui) -> egui::Color32 {
    pal(ui).selection
}

/// Rola enquanto o ponteiro arrasta para fora da área, mais rápido quanto mais longe.
fn scroll(ui: &mut Ui) {
    let area = ui.clip_rect();
    let (pos, origin, dt) = ui.input(|i| (i.pointer.latest_pos(), i.pointer.press_origin(), i.stable_dt.min(0.05)));
    let (Some(pos), Some(origin)) = (pos, origin) else { return };
    let axis = |pos: f32, origin: f32, min: f32, max: f32| {
        // Perto da borda só conta quem foi até lá arrastando.
        if pos > max - EDGE && pos > origin + EDGE {
            -(pos - max + EDGE)
        } else if pos < min + EDGE && pos < origin - EDGE {
            min + EDGE - pos
        } else {
            0.0
        }
    };
    let past: Vec2 = vec2(axis(pos.x, origin.x, area.left(), area.right()), axis(pos.y, origin.y, area.top(), area.bottom()));
    if past != Vec2::ZERO {
        let speed = |d: f32| d.signum() * (d.abs() * 14.0 + 40.0 * f32::from(d != 0.0)).min(4000.0);
        ui.scroll_with_delta_animation(vec2(speed(past.x), speed(past.y)) * dt, ScrollAnimation::none());
        ui.ctx().request_repaint();
    }
}

/// O mesmo para áreas com rótulos comuns, que têm a seleção do egui.
pub fn follow(ui: &mut Ui) {
    let inside = ui.input(|i| i.pointer.primary_down().then(|| i.pointer.press_origin()).flatten()).is_some_and(|p| ui.clip_rect().contains(p));
    let plugin = ui.ctx().plugin::<egui::text_selection::LabelSelectionState>();
    let selecting = inside && plugin.lock().has_selection();
    if selecting {
        scroll(ui);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_and_rows() {
        let t = "{\n  \"não-id\": 12\n}";
        let at = t.find('o').unwrap();
        assert_eq!(&t[word(t, at).range()], "não-id");
        assert_eq!(&t[row(t, at).range()], "  \"não-id\": 12");
        assert_eq!((word(t, 0).range(), row(t, t.len()).range()), (0..0, t.len() - 1..t.len()));
    }
}
