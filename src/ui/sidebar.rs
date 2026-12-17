use super::widgets::{hint, icon_button, pal};
use super::{Action, NewKind};
use crate::model::*;
use super::theme::Palette;
use egui::{Align2, Color32, CornerRadius, FontId, Key, Rect, RichText, Sense, Stroke, StrokeKind, TextEdit, Ui, pos2, vec2};
use uuid::Uuid;

const ROW: f32 = 26.0;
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
        (_, BodyMode::GraphQl) => "GQL".into(),
        _ => match r.method.as_str() {
            "DELETE" => "DEL".into(),
            "OPTIONS" => "OPT".into(),
            m => m.chars().take(5).collect(),
        },
    }
}

pub fn tag_color(r: &Request, p: &Palette) -> Color32 {
    let special = r.protocol == Protocol::WebSocket || r.body.mode == BodyMode::GraphQl;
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

pub fn new_menu(ui: &mut Ui, parent: Option<Uuid>, actions: &mut Vec<Action>) {
    for (label, kind) in
        [(tr!("HTTP request", "Request HTTP"), NewKind::Http), (tr!("GraphQL query", "Query GraphQL"), NewKind::GraphQl), ("WebSocket", NewKind::WebSocket)]
    {
        if ui.button(label).clicked() {
            actions.push(Action::New(parent, kind));
        }
    }
    ui.separator();
    if ui.button(if parent.is_some() { tr!("Subfolder", "Subpasta") } else { tr!("Folder", "Pasta") }).clicked() {
        actions.push(Action::NewFolder(parent));
    }
}

pub fn show(ui: &mut Ui, ws: &mut Workspace, state: &mut State, actions: &mut Vec<Action>) -> bool {
    ui.horizontal(|ui| {
        ui.selectable_value(&mut state.view, View::Requests, "Requests");
        ui.selectable_value(&mut state.view, View::Tests, tr!("Suites", "Suítes"));
        ui.selectable_value(&mut state.view, View::History, tr!("History", "Histórico"));
    });
    ui.add_space(2.0);
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            match state.view {
                View::Requests => {
                    ui.menu_button(tr!("➕ New", "➕ Novo"), |ui| new_menu(ui, None, actions));
                }
                View::Tests => {
                    if ui.button(tr!("➕ New", "➕ Nova")).on_hover_text(tr!("New test suite", "Nova suíte de testes")).clicked() {
                        actions.push(Action::NewSuite);
                    }
                }
                View::History => {
                    if icon_button(ui, "🗑", tr!("Clear history", "Limpar histórico")).clicked() {
                        actions.push(Action::ClearHistory);
                    }
                }
            }
            ui.add(TextEdit::singleline(&mut state.search).hint_text(hint(ui, tr!("Filter by name or URL", "Filtrar por nome ou URL"))).desired_width(f32::INFINITY).margin(vec2(8.0, 5.0)));
        });
    });
    ui.add_space(4.0);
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
        let text = if ws.items.is_empty() { tr!("Create folders and requests under “New”.", "Crie pastas e requests em “Novo”.") } else { tr!("Nothing found.", "Nada encontrado.") };
        ui.label(RichText::new(text).color(pal(ui).muted));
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
            r.context_menu(|ui| new_menu(ui, None, actions));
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
        let r = ui.put(field, TextEdit::singleline(&mut edit.text).id(id.with("nome")).margin(vec2(6.0, 3.0)));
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
    let round = CornerRadius::same(5);
    if active {
        painter.rect_filled(rect, round, p.selection);
    } else if r.hovered() || r.context_menu_opened() {
        painter.rect_filled(rect, round, p.hover);
    }
    let mid = rect.center().y;
    let mut text_x = x + 14.0;
    if let Some(open) = row.folder {
        let c = pos2(x + 4.0, mid);
        let points = if open {
            vec![c + vec2(-4.0, -2.0), c + vec2(4.0, -2.0), c + vec2(0.0, 3.0)]
        } else {
            vec![c + vec2(-2.0, -4.0), c + vec2(3.0, 0.0), c + vec2(-2.0, 4.0)]
        };
        painter.add(egui::Shape::convex_polygon(points, p.muted, Stroke::NONE));
    } else {
        painter.text(pos2(x, mid), Align2::LEFT_CENTER, &row.tag, FontId::proportional(11.0), row.color);
        text_x = x + 38.0;
    }
    let mut job = egui::text::LayoutJob::simple_singleline(row.name.clone(), FontId::proportional(14.0), p.text);
    job.wrap = egui::text::TextWrapping::truncate_at_width((rect.right() - text_x - if row.unsaved { 18.0 } else { 4.0 }).max(10.0));
    let galley = painter.layout_job(job);
    painter.galley(pos2(text_x, mid - galley.size().y / 2.0), galley, p.text);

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
            ui.menu_button(tr!("New", "Novo"), |ui| new_menu(ui, Some(row.id), actions));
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
        ui.label(RichText::new(tr!("Sent requests show up here.", "As requests enviadas aparecem aqui.")).color(p.muted));
        return;
    }
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        for (i, h) in ws.history.iter().enumerate() {
            if !needle.is_empty() && !h.request.url.to_lowercase().contains(needle) {
                continue;
            }
            let mut job = egui::text::LayoutJob::default();
            let font = FontId::proportional(13.0);
            let mut add = |t: &str, c| job.append(t, 0.0, egui::TextFormat::simple(font.clone(), c));
            add(&format!("{}  ", tag(&h.request)), tag_color(&h.request, p));
            match h.status {
                Some(s) => add(&format!("{s}  "), p.status(s)),
                None => add(tr!("error  ", "erro  "), p.red),
            }
            add(&format!("{}\n", h.at.format(tr!("%b %-d %H:%M:%S", "%d/%m %H:%M:%S"))), p.muted);
            let url: String = h.request.url.chars().take(90).collect();
            for s in super::highlight::url(&url, font.clone(), p).sections {
                job.append(&url[s.byte_range], 0.0, s.format);
            }
            job.wrap = egui::text::TextWrapping {
                max_width: ui.available_width() - 20.0,
                max_rows: 2,
                break_anywhere: true,
                ..Default::default()
            };
            let galley = ui.painter().layout_job(job);
            let button = egui::Button::new(galley).frame(false).min_size(vec2(ui.available_width(), 40.0));
            if ui.add(button).on_hover_text(tr!("Open as it was sent", "Abrir como foi enviada")).clicked() {
                actions.push(Action::Restore(i));
            }
            ui.separator();
        }
    });
}
