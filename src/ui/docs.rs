//! Janela da documentação. A lista só desenha as linhas visíveis e o lado direito, só a
//! rota escolhida: o tamanho da API não pesa.

use super::dialogs::title;
use super::highlight::{Colored, Syntax};
use super::widgets::{icon_button, named, pal};
use super::{Action, theme::mono};
use crate::docs::{self, Content, Docs};
use crate::model::Workspace;
use egui::{Label, RichText, ScrollArea, TextEdit, Ui, vec2};
use uuid::Uuid;

pub struct View {
    source: Option<Uuid>,
    docs: Docs,
    filter: String,
    /// Índice da rota escolhida e os textos dela, já coloridos.
    selected: usize,
    page: Option<Page>,
}

struct Page {
    body: Option<(Colored, Vec<(String, String)>)>,
    replies: Vec<(Colored, Vec<(String, String)>)>,
}

impl View {
    pub fn new(ws: &Workspace, source: Option<Uuid>) -> Self {
        Self { source, docs: docs::build(ws, source), filter: String::new(), selected: 0, page: None }
    }

    /// Depois de mudar os exemplos.
    pub fn refresh(&mut self, ws: &Workspace) {
        self.docs = docs::build(ws, self.source);
        self.page = None;
    }

    pub fn docs(&self) -> &Docs {
        &self.docs
    }
}

fn colored(c: &Content) -> (Colored, Vec<(String, String)>) {
    let syntax = if c.json.is_some() && c.text.trim_start().starts_with(['{', '[', '"']) {
        Syntax::Json
    } else if c.kind.contains("xml") || c.kind.contains("html") {
        Syntax::Xml
    } else {
        Syntax::Plain
    };
    (Colored::new(c.text.clone(), syntax), c.fields())
}

enum Line<'a> {
    Group(&'a str),
    Route(usize),
}

pub fn dialog(ui: &mut Ui, view: &mut View, actions: &mut Vec<Action>, close: &mut bool) {
    let p = pal(ui);
    let screen = ui.ctx().content_rect().size();
    let height = (screen.y - 190.0).clamp(240.0, 900.0);
    ui.set_width(1100.0_f32.min(screen.x - 80.0));
    title(ui, &trf!("Documentation of “{}”", "Documentação de “{}”", view.docs.title), close);
    ui.horizontal(|ui| {
        let r = ui.add(TextEdit::singleline(&mut view.filter).hint_text(tr!("Filter by name or path", "Filtrar por nome ou caminho")).desired_width(280.0).margin(vec2(8.0, 6.0)));
        named(&r, tr!("Filter routes", "Filtrar rotas"));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button(tr!("Export OpenAPI…", "Exportar OpenAPI…")).clicked() {
                actions.push(Action::ExportDocs { html: false });
            }
            if ui.button(tr!("Export page (HTML)…", "Exportar página (HTML)…")).clicked() {
                actions.push(Action::ExportDocs { html: true });
            }
            let received: Vec<Uuid> = view.docs.routes.iter().filter(|r| r.replies.iter().any(|a| !a.saved)).map(|r| r.id).collect();
            if !received.is_empty()
                && ui
                    .button(trf!("Keep responses ({})", "Guardar respostas ({})", received.len()))
                    .on_hover_text(tr!("Saves the responses received in this session as examples. Without this, they are forgotten when the app closes.", "Salva como exemplo as respostas recebidas nesta sessão. Sem isso, elas são esquecidas ao fechar o app."))
                    .clicked()
            {
                actions.push(Action::KeepExamples(received));
            }
        });
    });
    ui.add_space(8.0);

    let needle = view.filter.trim().to_lowercase();
    let mut lines = vec![];
    let mut group = None;
    for (i, r) in view.docs.routes.iter().enumerate() {
        if !needle.is_empty() && ![&r.name, &r.path, &r.group].iter().any(|t| t.to_lowercase().contains(&needle)) {
            continue;
        }
        if group != Some(&r.group) {
            group = Some(&r.group);
            if !r.group.is_empty() {
                lines.push(Line::Group(&r.group));
            }
        }
        lines.push(Line::Route(i));
    }
    let mut chosen = view.selected;
    if !lines.iter().any(|l| matches!(l, Line::Route(i) if *i == chosen)) {
        chosen = lines.iter().find_map(|l| if let Line::Route(i) = l { Some(*i) } else { None }).unwrap_or(usize::MAX);
    }
    ui.horizontal_top(|ui| {
        let width = (ui.available_width() * 0.36).min(400.0);
        ui.allocate_ui_with_layout(vec2(width, height), egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.set_width(width);
            ScrollArea::vertical().id_salt("rotas").max_height(height).min_scrolled_height(height).auto_shrink([false, false]).show_rows(ui, 26.0, lines.len(), |ui, range| {
                for line in &lines[range] {
                    match line {
                        Line::Group(name) => {
                            let label = Label::new(RichText::new(*name).strong().color(p.muted)).truncate();
                            let row = egui::Layout::left_to_right(egui::Align::Center);
                            ui.allocate_ui_with_layout(vec2(ui.available_width(), 26.0), row, |ui| {
                                ui.set_min_height(26.0);
                                ui.add(label);
                            });
                        }
                        Line::Route(i) => {
                            let r = &view.docs.routes[*i];
                            let mut job = egui::text::LayoutJob::default();
                            job.append(&format!("{:<7}", r.method), 0.0, egui::TextFormat::simple(mono(11.0), p.method(&r.method)));
                            job.append(&r.name, 0.0, egui::TextFormat::simple(egui::TextStyle::Button.resolve(ui.style()), p.text));
                            let button = egui::Button::selectable(*i == chosen, job).truncate().min_size(vec2(ui.available_width(), 26.0));
                            if ui.add(button).on_hover_text(&r.path).clicked() {
                                chosen = *i;
                            }
                        }
                    }
                }
            });
        });
        ui.separator();
        if chosen != view.selected {
            (view.selected, view.page) = (chosen, None);
        }
        ui.vertical(|ui| {
            ScrollArea::vertical().id_salt(("rota", chosen)).max_height(height).min_scrolled_height(height).auto_shrink([false, false]).show(ui, |ui| match view.docs.routes.get(chosen) {
                Some(route) => {
                    let page = view.page.get_or_insert_with(|| Page { body: route.body.as_ref().map(colored), replies: route.replies.iter().map(|a| colored(&a.content)).collect() });
                    show(ui, &view.docs, route, page, actions, close);
                }
                None => {
                    ui.label(RichText::new(tr!("No request here.", "Nenhuma request aqui.")).color(p.muted));
                }
            });
        });
    });
}

fn show(ui: &mut Ui, docs: &Docs, r: &docs::Route, page: &Page, actions: &mut Vec<Action>, close: &mut bool) {
    let p = pal(ui);
    let section = |ui: &mut Ui, text: &str, detail: &str| {
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(text).strong());
            ui.label(RichText::new(detail).small().color(p.muted));
        });
    };
    let mono_text = |text: &str, color| Label::new(RichText::new(text).monospace().color(color)).wrap();
    ui.horizontal(|ui| {
        ui.heading(&r.name);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button(tr!("Open request", "Abrir request")).clicked() {
                actions.push(Action::Open(r.id));
                *close = true;
            }
        });
    });
    ui.horizontal_top(|ui| {
        ui.label(RichText::new(&r.method).monospace().strong().color(p.method(&r.method)));
        ui.add(mono_text(&r.path, p.text));
    });
    let env = docs.servers.first().filter(|(s, _)| *s == r.server).map(|(_, name)| name.as_str()).unwrap_or_default();
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(&r.server).monospace().color(p.muted));
        ui.label(RichText::new(env).small().color(p.muted));
    });
    let auth = docs::auth_text(&r.auth);
    if !auth.is_empty() {
        ui.label(RichText::new(trf!("Authentication: {auth}", "Autenticação: {auth}")).color(p.muted));
    }
    if !r.description.is_empty() {
        ui.add_space(6.0);
        ui.add(Label::new(&r.description).wrap());
    }
    if !r.params.is_empty() {
        section(ui, tr!("Parameters", "Parâmetros"), "");
        egui::Grid::new(("parametros", r.id)).num_columns(3).spacing([24.0, 4.0]).show(ui, |ui| {
            for x in &r.params {
                ui.label(RichText::new(&x.name).monospace().color(p.blue));
                let optional = if x.optional { tr!(", optional", ", opcional") } else { "" };
                ui.label(RichText::new(format!("{}{optional}", docs::place_text(x.place))).color(p.muted));
                ui.add(mono_text(&x.example, p.text));
                ui.end_row();
            }
        });
    }
    if let (Some(c), Some(shown)) = (&r.body, &page.body) {
        section(ui, tr!("Body", "Corpo"), &c.kind);
        content(ui, c, shown, ("corpo", 0));
    }
    for (a, shown) in r.replies.iter().zip(&page.replies) {
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr!("Response", "Resposta")).strong());
            ui.label(RichText::new(format!("{} {}", a.status, docs::reason(a.status))).strong().color(p.status(a.status)));
            ui.label(RichText::new(&a.content.kind).small().color(p.muted));
            if a.saved {
                if icon_button(ui, "✖", &trf!("Remove example {}", "Remover exemplo {}", a.status)).clicked() {
                    actions.push(Action::RemoveExample(r.id, a.status.to_string()));
                }
            } else {
                ui.label(RichText::new(tr!("only in this session", "só nesta sessão")).small().color(p.orange));
            }
        });
        if a.content.text.is_empty() {
            ui.label(RichText::new(tr!("No text body.", "Sem corpo em texto.")).color(p.muted));
        }
        content(ui, &a.content, shown, ("resposta", a.status));
    }
    if r.replies.is_empty() {
        section(ui, tr!("Response", "Resposta"), "");
        ui.label(RichText::new(tr!("Send the request once and its response shows up here.", "Envie a request uma vez e a resposta aparece aqui.")).color(p.muted));
    }
}

fn content(ui: &mut Ui, c: &Content, (text, fields): &(Colored, Vec<(String, String)>), id: (&str, u16)) {
    let p = pal(ui);
    if !c.form.is_empty() {
        egui::Grid::new(("formulario", id)).num_columns(2).spacing([24.0, 4.0]).show(ui, |ui| {
            for (k, v, file) in &c.form {
                ui.label(RichText::new(k).monospace().color(p.blue));
                ui.label(RichText::new(if *file { tr!("file", "arquivo") } else { v.as_str() }).monospace());
                ui.end_row();
            }
        });
    }
    text.show(ui);
    if !fields.is_empty() {
        egui::CollapsingHeader::new(trf!("Fields ({})", "Campos ({})", fields.len())).id_salt(("campos", id)).show(ui, |ui| {
            egui::Grid::new(("tabela", id)).num_columns(2).spacing([24.0, 4.0]).show(ui, |ui| {
                for (k, t) in fields {
                    ui.label(RichText::new(k).monospace().color(p.blue));
                    ui.label(RichText::new(t).color(p.muted));
                    ui.end_row();
                }
            });
        });
    }
}
