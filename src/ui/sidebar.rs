use super::kit::{self, icon, icon_button};
use super::widgets::pal;
use super::Action;
use crate::model::*;
use super::theme::Palette;
use egui::{Align2, Color32, CornerRadius, FontId, Key, Rect, RichText, Sense, Stroke, StrokeKind, TextEdit, Ui, pos2, vec2};
use uuid::Uuid;

const ROW: f32 = kit::CONTROL;
const INDENT: f32 = 14.0;

#[derive(Default)]
pub struct State {
    search: String,
    renaming: Option<Rename>,
    view: View,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum View {
    #[default]
    Requests,
    Tests,
    History,
}

struct Rename {
    id: Uuid,
    text: String,
    focus: bool,
}

impl State {
    pub fn start_rename(&mut self, id: Uuid, name: &str) {
        self.renaming = Some(Rename { id, text: name.to_owned(), focus: true });
    }
}

struct Row {
    id: Uuid,
    depth: usize,
    name: String,
    /// `Some(aberta)` para pastas.
    folder: Option<bool>,
    tag: String,
    color: Color32,
    unsaved: bool,
}

/// Rótulo curto do tipo da request.
pub fn tag(r: &Request) -> String {
    match (r.protocol, r.body.mode) {
        (Protocol::WebSocket, _) => "WS".into(),
        (Protocol::Grpc, _) => "gRPC".into(),
        (_, BodyMode::GraphQl) => "GQL".into(),
        _ => short(&r.method),
    }
}

pub fn short(method: &str) -> String {
    match method {
        "DELETE" => "DEL".into(),
        "OPTIONS" => "OPT".into(),
        m => m.chars().take(5).collect(),
    }
}

pub fn tag_color(r: &Request, p: &Palette) -> Color32 {
    let special = r.protocol != Protocol::Http || r.body.mode == BodyMode::GraphQl;
    if special { p.purple } else { p.method(&r.method) }
}

fn matches(n: &Node, needle: &str) -> bool {
    n.name().to_lowercase().contains(needle)
        || match n {
            Node::Request(r) => r.url.to_lowercase().contains(needle),
            Node::Folder(f) => f.items.iter().any(|n| matches(n, needle)),
        }
}

fn flatten(ws: &Workspace, items: &[Node], depth: usize, needle: &str, p: &Palette, out: &mut Vec<Row>) {
    for n in items {
        if !needle.is_empty() && !matches(n, needle) {
            continue;
        }
        match n {
            Node::Folder(f) => {
                let open = f.open || !needle.is_empty();
                out.push(Row {
                    id: f.id,
                    depth,
                    name: f.name.clone(),
                    folder: Some(open),
                    tag: String::new(),
                    color: Color32::TRANSPARENT,
                    unsaved: false,
                });
                if open {
                    // Se o nome da própria pasta combina, mostra tudo dentro dela.
                    let inner = if f.name.to_lowercase().contains(needle) { "" } else { needle };
                    flatten(ws, &f.items, depth + 1, inner, p, out);
                }
            }
            Node::Request(r) => out.push(Row {
                id: r.id,
                depth,
                name: r.name.clone(),
                folder: None,
                tag: tag(r),
                color: tag_color(r, p),
                unsaved: ws.unsaved(r.id),
            }),
        }
    }
}

pub fn show(ui: &mut Ui, ws: &mut Workspace, state: &mut State, actions: &mut Vec<Action>) -> bool {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        kit::tab_value(ui, &mut state.view, View::Requests, "Requests", "");
        kit::tab_value(ui, &mut state.view, View::Tests, tr!("Suites", "Suítes"), "");
        kit::tab_value(ui, &mut state.view, View::History, tr!("History", "Histórico"), "");
    });
    kit::line(ui);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let button = if state.view == View::History { kit::CONTROL } else { kit::action_width(ui, tr!("New", "Novo")) };
        let width = ui.available_width() - button - 4.0;
        kit::search(ui, &mut state.search, tr!("Filter", "Filtrar"), tr!("Filter the list", "Filtrar a lista"), width);
        match state.view {
            View::Requests => {
                if kit::action(ui, icon::PLUS, tr!("New", "Novo")).on_hover_text(keys!("N")).clicked() {
                    actions.push(Action::AskNew(None));
                }
            }
            View::Tests => {
                if kit::action(ui, icon::PLUS, tr!("New", "Novo")).on_hover_text(tr!("New test suite", "Nova suíte de testes")).clicked() {
                    actions.push(Action::NewSuite);
                }
            }
            View::History => {
                if icon_button(ui, icon::TRASH, tr!("Clear history", "Limpar histórico")).clicked() {
                    actions.push(Action::ClearHistory);
                }
            }
        }
    });
    ui.add_space(2.0);
    let needle = state.search.trim().to_lowercase();
    match state.view {
        View::Requests => {}
        View::Tests => {
            super::suites::list(ui, ws, &needle, actions);
            return false;
        }
        View::History => {
            history(ui, ws, &needle, actions);
            return false;
        }
    }

    let mut rows = vec![];
    flatten(ws, &ws.items, 0, &state.search.trim().to_lowercase(), pal(ui), &mut rows);
    if rows.is_empty() {
        if ws.items.is_empty() {
            kit::empty_with(ui, icon::FOLDER_OPEN, tr!("No requests yet", "Nenhuma request ainda"), tr!("Create one or import what you already have.", "Crie uma ou importe o que você já tem."), kit::CONTROL, |ui| {
                ui.add_space(4.0);
                if ui.button(tr!("New…", "Novo…")).clicked() {
                    actions.push(Action::AskNew(None));
                }
            });
        } else {
            kit::empty(ui, icon::MAGNIFYING_GLASS, tr!("Nothing found", "Nada encontrado"), "");
        }
        return false;
    }
    ui.spacing_mut().item_spacing.y = 0.0;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, ROW, rows.len(), |ui, range| {
        for row in &rows[range] {
            show_row(ui, row, ws.active_tab == Some(row.id), state, actions);
        }
        // Solto no espaço vazio: vai para o fim da raiz.
        let rest = ui.available_size();
        if rest.y > 4.0 {
            let (_, r) = ui.allocate_exact_size(rest, Sense::click());
            if let (Some(id), Some(last)) = (r.dnd_release_payload::<Uuid>(), ws.items.last()) {
                actions.push(Action::Move(*id, last.id(), DropPos::After));
            }
            r.context_menu(|ui| {
                if ui.button(tr!("New…", "Novo…")).clicked() {
                    actions.push(Action::AskNew(None));
                }
            });
        }
    });
    false
}

fn show_row(ui: &mut Ui, row: &Row, active: bool, state: &mut State, actions: &mut Vec<Action>) {
    let p = pal(ui);
    let id = ui.id().with(row.id);
    let rect = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), ROW));
    ui.advance_cursor_after_rect(rect);
    let x = rect.left() + 6.0 + row.depth as f32 * INDENT;

    if let Some(edit) = state.renaming.as_mut().filter(|r| r.id == row.id) {
        let field = Rect::from_min_max(pos2(x + 14.0, rect.top() + 1.0), rect.max - vec2(4.0, 1.0));
        let r = ui.put(field, TextEdit::singleline(&mut edit.text) // guideline: dentro da linha
            .id(id.with("nome")).margin(vec2(6.0, 3.0)));
        if edit.focus {
            edit.focus = false;
            r.request_focus();
            let end = edit.text.chars().count();
            let mut s = egui::text_edit::TextEditState::load(ui.ctx(), r.id).unwrap_or_default();
            s.cursor.set_char_range(Some(egui::text::CCursorRange::two(
                egui::text::CCursor::new(0),
                egui::text::CCursor::new(end),
            )));
            s.store(ui.ctx(), r.id);
        } else if r.lost_focus() {
            if !ui.input(|i| i.key_pressed(Key::Escape)) {
                actions.push(Action::Rename(row.id, edit.text.clone()));
            }
            state.renaming = None;
        }
        return;
    }

    let r = ui.interact(rect, id, Sense::click_and_drag());
    r.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, active, &row.name));
    r.dnd_set_drag_payload(row.id);
    let painter = ui.painter();
    let round = CornerRadius::same(6);
    kit::row_back(ui, rect, active, r.hovered() || r.context_menu_opened());
    let mid = rect.center().y;
    let text_x;
    if let Some(open) = row.folder {
        let caret = if open { icon::CARET_DOWN } else { icon::CARET_RIGHT };
        painter.text(pos2(x + 4.0, mid), Align2::CENTER_CENTER, caret, FontId::proportional(12.0), p.muted);
        painter.text(pos2(x + 20.0, mid), Align2::CENTER_CENTER, if open { icon::FOLDER_OPEN } else { icon::FOLDER }, FontId::proportional(kit::ICON), p.muted);
        text_x = x + 34.0;
    } else {
        painter.text(pos2(x, mid), Align2::LEFT_CENTER, &row.tag, kit::tag_font(), row.color);
        text_x = x + 38.0;
    }
    kit::cut_text(ui, pos2(text_x, mid), rect.right() - if row.unsaved { 18.0 } else { 4.0 }, &row.name, 14.0, p.text);

    if row.unsaved {
        painter.circle_filled(pos2(rect.right() - 9.0, mid), 3.0, p.accent);
    }

    // Arrastar e soltar: terço de cima/baixo posiciona ao lado; meio da pasta entra nela.
    if let (Some(payload), Some(pos)) = (r.dnd_hover_payload::<Uuid>(), ui.input(|i| i.pointer.interact_pos()))
        && *payload != row.id
    {
        let t = (pos.y - rect.top()) / ROW;
        let drop = match row.folder {
            Some(_) if (0.25..=0.75).contains(&t) => DropPos::Inside,
            Some(true) if t > 0.75 => DropPos::Inside,
            _ if t < 0.5 => DropPos::Before,
            _ => DropPos::After,
        };
        let stroke = Stroke::new(2.0_f32, p.accent);
        match drop {
            DropPos::Inside => {
                painter.rect_stroke(rect, round, stroke, StrokeKind::Inside);
            }
            DropPos::Before => {
                painter.hline(x..=rect.right(), rect.top(), stroke);
            }
            DropPos::After => {
                painter.hline(x..=rect.right(), rect.bottom(), stroke);
            }
        }
        if let Some(dragged) = r.dnd_release_payload::<Uuid>() {
            actions.push(Action::Move(*dragged, row.id, drop));
        }
    }

    if r.double_clicked() || (active && r.hovered() && ui.input(|i| i.key_pressed(Key::F2))) {
        state.start_rename(row.id, &row.name);
        if row.folder.is_some() && r.double_clicked() {
            actions.push(Action::Toggle(row.id)); // desfaz o efeito do primeiro clique
        }
    } else if r.clicked() {
        actions.push(if row.folder.is_some() { Action::Toggle(row.id) } else { Action::Open(row.id) });
    }
    r.context_menu(|ui| {
        if row.folder.is_some() {
            if ui.button(tr!("New…", "Novo…")).clicked() {
                actions.push(Action::AskNew(Some(row.id)));
            }
            if ui.button(tr!("Run tests", "Rodar testes")).clicked() {
                actions.push(Action::RunTests(row.id));
            }
            if ui.button(tr!("Documentation…", "Documentação…")).clicked() {
                actions.push(Action::OpenDocs(Some(row.id)));
            }
            if ui.button(tr!("Variables, auth and scripts…", "Variáveis, autenticação e scripts…")).clicked() {
                actions.push(Action::FolderSettings(row.id));
            }
        } else {
            if ui.button(tr!("Send", "Enviar")).clicked() {
                actions.extend([Action::Open(row.id), Action::Send(row.id)]);
            }
            if ui.button(tr!("Copy as cURL", "Copiar como cURL")).clicked() {
                actions.push(Action::CopyCurl(row.id));
            }
        }
        ui.separator();
        if ui.button(tr!("Rename", "Renomear")).clicked() {
            state.start_rename(row.id, &row.name);
        }
        if ui.button(tr!("Duplicate", "Duplicar")).clicked() {
            actions.push(Action::Duplicate(row.id));
        }
        ui.menu_button(tr!("Export", "Exportar"), |ui| {
            if ui.button(tr!("Requester format…", "Formato Requester…")).clicked() {
                actions.push(Action::ExportBundle(Some(row.id)));
            }
            if ui.button(tr!("Postman format…", "Formato Postman…")).clicked() {
                actions.push(Action::ExportPostman(Some(row.id)));
            }
            if ui.button(tr!("Insomnia format…", "Formato Insomnia…")).clicked() {
                actions.push(Action::ExportInsomnia(Some(row.id)));
            }
        });
        ui.separator();
        if ui.button(RichText::new(tr!("Delete…", "Excluir…")).color(pal(ui).red)).clicked() {
            actions.push(Action::AskDelete(row.id));
        }
    });
}

fn history(ui: &mut Ui, ws: &Workspace, needle: &str, actions: &mut Vec<Action>) {
    let p = pal(ui);
    if ws.history.is_empty() {
        kit::empty(ui, icon::CLOCK_COUNTER_CLOCKWISE, tr!("Nothing sent yet", "Nada enviado ainda"), tr!("Sent requests show up here.", "As requests enviadas aparecem aqui."));
        return;
    }
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        for (i, h) in ws.history.iter().enumerate() {
            if !needle.is_empty() && !h.request.url.to_lowercase().contains(needle) {
                continue;
            }
            let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click());
            r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &h.request.url));
            kit::row_back(ui, rect, false, r.hovered() || r.has_focus());
            let (top, bottom) = (rect.top() + 14.0, rect.top() + 31.0);
            ui.painter().text(pos2(rect.left() + 6.0, top), Align2::LEFT_CENTER, tag(&h.request), kit::tag_font(), tag_color(&h.request, p));
            let (status, color) = match h.status {
                Some(s) => (s.to_string(), p.status(s)),
                None => (tr!("error", "erro").to_owned(), p.red),
            };
            kit::cut_text(ui, pos2(rect.left() + 44.0, top), rect.right(), &status, 12.0, color);
            let when = h.at.format(tr!("%b %-d %H:%M:%S", "%d/%m %H:%M:%S")).to_string();
            ui.painter().text(pos2(rect.right() - 6.0, top), Align2::RIGHT_CENTER, when, FontId::proportional(12.0), p.muted);
            let url: String = h.request.url.chars().take(90).collect();
            let mut job = super::highlight::url(&url, FontId::proportional(13.0), p);
            job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 12.0);
            let galley = ui.painter().layout_job(job);
            ui.painter().galley(pos2(rect.left() + 6.0, bottom - galley.size().y / 2.0), galley, p.text);
            if r.on_hover_text(tr!("Open as it was sent", "Abrir como foi enviada")).clicked() {
                actions.push(Action::Restore(i));
            }
        }
    });
}
