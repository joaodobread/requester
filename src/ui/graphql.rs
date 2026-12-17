//! Explorador e editor de GraphQL, dentro do corpo da request.

use super::highlight::Syntax;
use super::widgets::{Assist, VarEdit, hint, icon_button, named, pal, primary_button};
use super::{Action, theme};
use crate::graphql::edit::{self, Edit, Step};
use crate::graphql::query::{self, Doc, OpKind, Problem, What};
use crate::graphql::schema::{Field, Input, INTROSPECTION};
use crate::graphql::{Kind, Schema, Type};
use crate::model::{Body, Request};
use crate::vars::Scope;
use egui::text::{CCursor, CCursorRange};
use egui::text_edit::TextEditState;
use egui::{Id, Label, RichText, Sense, TextEdit, Ui, vec2};
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use uuid::Uuid;

const ROW: f32 = 24.0;

#[derive(Default)]
struct Entry {
    schema: Option<Arc<Schema>>,
    loading: bool,
    error: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Root(OpKind),
    Types,
}

struct View {
    page: Page,
    /// Tipos abertos, do primeiro ao atual.
    trail: Vec<String>,
    search: String,
    expanded: HashSet<String>,
}

#[derive(Default)]
struct Analysis {
    text: String,
    schema: Option<Arc<Schema>>,
    doc: Doc,
    problems: Vec<Problem>,
}

pub struct State {
    open: bool,
    /// Por endereço: requests do mesmo servidor dividem o schema.
    schemas: HashMap<String, Entry>,
    views: HashMap<Uuid, View>,
    current: Option<Analysis>,
}

impl Default for State {
    fn default() -> Self {
        Self { open: true, schemas: HashMap::new(), views: HashMap::new(), current: None }
    }
}

/// Endereço do servidor, com as variáveis no lugar.
pub fn address(req: &Request, scope: &Scope) -> String {
    scope.resolve(req.url.trim(), &mut Default::default())
}

/// A request que busca o schema: igual à do usuário, com a mesma autenticação e cabeçalhos.
pub fn introspection(req: &Request) -> Request {
    let mut r = req.clone();
    r.body.graphql_query = INTROSPECTION.into();
    r.body.graphql_variables.clear();
    r.body.graphql_operation.clear();
    if r.method == "GET" {
        r.method = "POST".into();
    }
    r
}

pub fn cache_path(dir: &Path, address: &str) -> PathBuf {
    let mut h = DefaultHasher::new();
    address.hash(&mut h);
    dir.join("schemas").join(format!("{:016x}.json", h.finish()))
}

impl State {
    /// `true` na primeira vez que um endereço aparece: pode haver um schema guardado dele.
    pub fn first_seen(&mut self, address: &str) -> bool {
        let new = !self.schemas.contains_key(address);
        if new {
            self.schemas.insert(address.to_owned(), Entry::default());
        }
        new
    }

    /// `false` se já havia uma busca em andamento.
    pub fn loading(&mut self, address: &str) -> bool {
        let e = self.schemas.entry(address.to_owned()).or_default();
        e.error = None;
        !std::mem::replace(&mut e.loading, true)
    }

    pub fn loaded(&mut self, address: String, result: Result<Schema, String>) {
        let e = self.schemas.entry(address).or_default();
        e.loading = false;
        match result {
            Ok(s) => (e.schema, e.error) = (Some(Arc::new(s)), None),
            // O schema anterior continua servindo.
            Err(text) => e.error = Some(text),
        }
    }

    /// Só refaz quando a query ou o schema mudam.
    fn analyse(&mut self, text: &str, schema: Option<Arc<Schema>>) -> &Analysis {
        let same = |a: &Analysis| a.text == text && a.schema.as_ref().map(Arc::as_ptr) == schema.as_ref().map(Arc::as_ptr);
        if !self.current.as_ref().is_some_and(same) {
            let doc = query::parse(text);
            let problems = query::check(&doc, schema.as_deref());
            self.current = Some(Analysis { text: text.to_owned(), schema, doc, problems });
        }
        self.current.get_or_insert_default()
    }
}

/// Fica na linha do tipo de corpo.
pub fn toolbar(ui: &mut Ui, b: &mut Body, state: &mut State) -> bool {
    let mut changed = false;
    let tip = tr!("Browse what the server offers and build the query with clicks", "Ver o que o servidor oferece e montar a query com cliques");
    if ui.selectable_label(state.open, tr!("Explorer", "Explorador")).on_hover_text(tip).clicked() {
        state.open = !state.open;
    }
    if ui.button(tr!("Format", "Formatar")).clicked() {
        let new = edit::format(&b.graphql_query);
        changed = new != b.graphql_query;
        b.graphql_query = new;
    }
    let doc = query::parse(&b.graphql_query);
    let names: Vec<&str> = doc.operations().filter_map(|(_, d)| d.name.as_ref()).map(|n| n.text.as_str()).collect();
    if doc.operations().count() > 1 && !names.is_empty() {
        let current = doc.operation_name(&b.graphql_operation).unwrap_or_default();
        let combo = egui::ComboBox::from_id_salt("operacao").selected_text(&current).width(130.0).show_ui(ui, |ui| {
            for n in names {
                if ui.selectable_label(n == current, n).clicked() && n != b.graphql_operation {
                    b.graphql_operation = n.to_owned();
                    changed = true;
                }
            }
        });
        named(&combo.response, tr!("Operation to send", "Operação a enviar"));
        combo.response.on_hover_text(tr!("Operation to send", "Operação a enviar"));
    }
    changed
}

pub fn show(ui: &mut Ui, id: Id, req: &mut Request, scope: &Scope, state: &mut State, actions: &mut Vec<Action>) -> bool {
    let address = address(req, scope);
    let b = &mut req.body;
    let schema = state.schemas.get(&address).and_then(|e| e.schema.clone());
    let mut changed = false;
    if state.open {
        state.analyse(&b.graphql_query, schema.clone());
        let view = state.views.entry(req.id).or_insert_with(|| View { page: Page::Root(OpKind::Query), trail: vec![], search: String::new(), expanded: HashSet::new() });
        let doc = state.current.as_ref().map(|c| &c.doc);
        let entry = state.schemas.get(&address);
        let width = ui.available_width();
        let frame = egui::Frame::new().inner_margin(egui::Margin { right: 8, ..Default::default() });
        let panel = egui::SidePanel::left("explorador").resizable(true).default_width((width * 0.4).clamp(170.0, 330.0)).width_range(150.0..=(width - 200.0).max(160.0)).frame(frame);
        let edit = panel
            .show_inside(ui, |ui| {
                ui.set_min_size(ui.available_size());
                explorer(ui, req.id, view, entry, doc, b, actions)
            })
            .inner;
        if let Some(e) = edit {
            if let Some(v) = schema.as_ref().and_then(|s| edit::fill_variables(&b.graphql_variables, &b.graphql_query, &e.text, s)) {
                b.graphql_variables = v;
            }
            (b.graphql_query, b.graphql_operation) = (e.text, e.operation);
            changed = true;
        }
    }
    let margin = egui::Margin { left: if state.open { 8 } else { 0 }, ..Default::default() };
    let now = state.analyse(&b.graphql_query, schema);
    egui::CentralPanel::default().frame(egui::Frame::new().inner_margin(margin)).show_inside(ui, |ui| {
        egui::ScrollArea::vertical().id_salt(id.with("editor")).auto_shrink([false, false]).show(ui, |ui| {
            let query_id = id.with("gql");
            let rows = ((ui.available_height() - 150.0) / 16.0).max(7.0) as usize;
            let assist = Assist { schema: now.schema.as_deref(), problems: &now.problems };
            changed |= VarEdit::code(&mut b.graphql_query, scope, query_id, Syntax::GraphQl, rows)
                .label(tr!("GraphQL query", "Query GraphQL"))
                .assist(assist)
                .show(ui)
                .changed();
            problems(ui, query_id, now);
            if now.doc.chosen(&b.graphql_operation).is_some_and(|i| now.doc.defs[i].kind == OpKind::Subscription) {
                let text = tr!("Subscriptions need a WebSocket connection, which GraphQL requests do not open yet.", "Subscriptions precisam de uma conexão WebSocket, que as requests GraphQL ainda não abrem.");
                ui.label(RichText::new(text).small().color(pal(ui).orange));
            }
            ui.horizontal(|ui| {
                ui.label(tr!("Variables (JSON)", "Variáveis (JSON)"));
                if let Some(s) = &now.schema
                    && now.doc.defs.iter().any(|d| !d.vars.is_empty())
                    && let Some(v) = edit::fill_variables(&b.graphql_variables, "", &b.graphql_query, s)
                    && ui.small_button(tr!("Fill in", "Preencher")).on_hover_text(tr!("Add the variables the query declares", "Acrescentar as variáveis que a query declara")).clicked()
                {
                    b.graphql_variables = v;
                    changed = true;
                }
            });
            changed |= VarEdit::code(&mut b.graphql_variables, scope, id.with("gqlv"), Syntax::Json, 4)
                .label(tr!("GraphQL variables", "Variáveis GraphQL"))
                .show(ui)
                .changed();
        });
    });
    changed
}

fn problems(ui: &mut Ui, query_id: Id, now: &Analysis) {
    const SHOWN: usize = 4;
    let p = pal(ui);
    for e in now.problems.iter().take(SHOWN) {
        let before = &now.text[..e.span.start];
        let line = before.matches('\n').count() + 1;
        let text = RichText::new(trf!("Line {line}: {}", "Linha {line}: {}", e.text)).small().color(if e.warning { p.orange } else { p.red });
        if ui.add(Label::new(text).wrap().sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            let mut s = TextEditState::load(ui.ctx(), query_id).unwrap_or_default();
            let at = before.chars().count();
            let end = at + now.text[e.span.clone()].chars().count();
            s.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(at), CCursor::new(end))));
            s.store(ui.ctx(), query_id);
            ui.memory_mut(|m| m.request_focus(query_id));
        }
    }
    let more = now.problems.len().saturating_sub(SHOWN);
    if more > 0 {
        ui.label(RichText::new(trf!("and {more} more", "e mais {more}")).small().color(p.muted));
    }
}

// ---------------------------------------------------------------- explorador

fn explorer(ui: &mut Ui, request: Uuid, view: &mut View, entry: Option<&Entry>, doc: Option<&Doc>, b: &Body, actions: &mut Vec<Action>) -> Option<Edit> {
    let p = pal(ui);
    let loading = entry.is_some_and(|e| e.loading);
    let error = entry.and_then(|e| e.error.as_ref());
    let Some(schema) = entry.and_then(|e| e.schema.as_deref()) else {
        ui.add_space(8.0);
        ui.label(tr!("Load the schema to browse the fields, build the query with clicks, and get suggestions and errors as you type.", "Carregue o schema para navegar pelos campos, montar a query com cliques e ter sugestões e erros enquanto digita."));
        if loading {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(tr!("Loading the schema…", "Carregando o schema…"));
            });
        } else if primary_button(ui, tr!("Load schema", "Carregar schema"), 150.0).clicked() {
            actions.push(Action::LoadSchema(request));
        }
        match error {
            Some(e) => ui.label(RichText::new(e).color(p.red)),
            None => ui.label(RichText::new(tr!("Sends an introspection query to the address above, with this request's authentication and headers.", "Envia uma query de introspecção ao endereço acima, com a autenticação e os cabeçalhos desta request.")).small().color(p.muted)),
        };
        return None;
    };

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let width = ui.available_width() - 34.0;
        let search = ui.add(TextEdit::singleline(&mut view.search).hint_text(hint(ui, tr!("Search", "Buscar"))).desired_width(width - 16.0).margin(vec2(8.0, 5.0)));
        named(&search, tr!("Search the schema", "Buscar no schema"));
        if loading {
            ui.spinner();
        } else if icon_button(ui, "⟳", tr!("Load the schema again", "Carregar o schema de novo")).clicked() {
            actions.push(Action::LoadSchema(request));
        }
    });
    if let Some(e) = error {
        ui.label(RichText::new(e).small().color(p.red));
    }
    if matches!(view.page, Page::Root(k) if k.root(schema).is_none()) {
        view.page = Page::Root(OpKind::Query);
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let pages = OpKind::ROOTS.into_iter().filter(|k| k.root(schema).is_some()).map(|k| (Page::Root(k), k.title()));
        for (page, title) in pages.chain([(Page::Types, tr!("Types", "Tipos"))]) {
            if ui.selectable_label(view.page == page, title).clicked() {
                view.page = page;
                view.trail.clear();
            }
        }
    });
    match view.page {
        Page::Root(kind) => tree(ui, view, schema, kind, doc?, b),
        Page::Types => {
            types(ui, view, schema);
            None
        }
    }
}

enum Item<'a> {
    Field(&'a Field),
    Arg(&'a Input),
    On(&'a Type),
}

struct Row<'a> {
    item: Item<'a>,
    depth: usize,
    parent: Option<usize>,
    /// `None` se não há o que abrir.
    open: Option<bool>,
}

struct Flat<'a> {
    schema: &'a Schema,
    expanded: &'a HashSet<String>,
    rows: Vec<Row<'a>>,
    key: String,
}

impl<'a> Flat<'a> {
    /// Campos de um tipo, e os dos tipos concretos quando ele é uma interface ou união.
    fn ty(&mut self, ty: &'a Type, parent: Option<usize>, depth: usize, keep: &dyn Fn(&Field) -> bool) {
        for f in ty.fields.iter().filter(|f| keep(f)) {
            let inner = self.schema.ty(f.ty.name()).filter(|t| t.kind.composite());
            self.node(Item::Field(f), &f.name, inner, &f.args, parent, depth);
        }
        for t in ty.possible.iter().filter(|n| **n != ty.name).filter_map(|n| self.schema.ty(n)) {
            self.node(Item::On(t), &t.name, Some(t), &[], parent, depth);
        }
    }

    fn node(&mut self, item: Item<'a>, name: &str, inner: Option<&'a Type>, args: &'a [Input], parent: Option<usize>, depth: usize) {
        let len = self.key.len();
        self.key.push('/');
        self.key.push_str(name);
        let open = (inner.is_some() || !args.is_empty()).then(|| self.expanded.contains(&self.key));
        let me = self.rows.len();
        self.rows.push(Row { item, depth, parent, open });
        if open == Some(true) {
            self.rows.extend(args.iter().map(|a| Row { item: Item::Arg(a), depth: depth + 1, parent: Some(me), open: None }));
            if let Some(t) = inner {
                self.ty(t, Some(me), depth + 1, &|_| true);
            }
        }
        self.key.truncate(len);
    }

    fn path(&self, mut at: usize) -> Vec<Step> {
        let mut out = vec![];
        loop {
            match self.rows[at].item {
                Item::Field(f) => out.push(Step::Field(f.name.clone())),
                Item::On(t) => out.push(Step::On(t.name.clone())),
                Item::Arg(_) => {}
            }
            match self.rows[at].parent {
                Some(p) => at = p,
                None => break,
            }
        }
        out.reverse();
        out
    }
}

fn key(kind: OpKind, path: &[Step]) -> String {
    path.iter().fold(kind.word().to_owned(), |k, s| match s {
        Step::Field(n) | Step::On(n) => format!("{k}/{n}"),
    })
}

fn tree(ui: &mut Ui, view: &mut View, schema: &Schema, kind: OpKind, doc: &Doc, b: &Body) -> Option<Edit> {
    let p = pal(ui);
    let root = kind.root(schema).and_then(|r| schema.ty(r))?;
    let needle = view.search.trim().to_lowercase();
    let keep = |f: &Field| needle.is_empty() || f.name.to_lowercase().contains(&needle) || f.description.to_lowercase().contains(&needle);
    let mut flat = Flat { schema, expanded: &view.expanded, rows: vec![], key: kind.word().to_owned() };
    flat.ty(root, None, 0, &keep);
    if flat.rows.is_empty() {
        ui.label(RichText::new(tr!("Nothing found here. “Types” searches the whole schema.", "Nada encontrado aqui. “Tipos” busca no schema inteiro.")).color(p.muted));
        return None;
    }
    let broken = !doc.problems.is_empty() && edit::add(&b.graphql_query, schema, kind, &b.graphql_operation, &[Step::Field("__typename".into())]).is_none();
    if broken {
        ui.label(RichText::new(tr!("Fix the query to choose fields here.", "Corrija a query para escolher campos aqui.")).small().color(p.orange));
    }
    let target = edit::target(doc, kind, &b.graphql_operation).map(|i| &doc.defs[i]);
    let mut toggled = None;
    let mut open_type = None;
    let mut edit = None;
    egui::ScrollArea::vertical().id_salt(("arvore", kind.word())).auto_shrink([false, false]).show_rows(ui, ROW - ui.spacing().item_spacing.y, flat.rows.len(), |ui, range| {
        for i in range {
            let row = &flat.rows[i];
            let path = flat.path(i);
            let found = target.and_then(|d| edit::selected(d, &path));
            line(ui, row.depth, |ui| {
                match row.open {
                    Some(open) => {
                        if arrow(ui, open, &path).clicked() {
                            toggled = Some(key(kind, &path));
                        }
                    }
                    None => ui.add_space(18.0),
                }
                let (name, color, ty, on) = match row.item {
                    Item::Field(f) => (f.name.clone(), p.text, f.ty.to_string(), found.is_some()),
                    Item::On(t) => (format!("... on {}", t.name), p.purple, String::new(), found.is_some()),
                    Item::Arg(a) => {
                        let on = found.is_some_and(|s| matches!(&s.what, What::Field { args, .. } if args.iter().any(|g| g.name.text == a.name)));
                        (format!("{}:", a.name), p.known, a.ty.to_string(), on)
                    }
                };
                let mut checked = on;
                let mut text = RichText::new(&name).font(theme::mono(13.0)).color(color);
                if matches!(row.item, Item::Field(f) if f.deprecated.is_some()) {
                    text = text.strikethrough().color(p.muted);
                }
                let check = ui.add_enabled(!broken, egui::Checkbox::new(&mut checked, text));
                let check = check.on_hover_ui(|ui| match row.item {
                    Item::Field(f) => field_tip(ui, f),
                    Item::Arg(a) => input_tip(ui, a),
                    Item::On(t) => {
                        ui.label(&t.description);
                    }
                });
                if check.changed() {
                    let (q, op) = (&b.graphql_query, &b.graphql_operation);
                    edit = match row.item {
                        Item::Arg(a) => edit::toggle_arg(q, schema, kind, op, &path, a),
                        _ if on => edit::remove(q, kind, op, &path),
                        _ => edit::add(q, schema, kind, op, &path),
                    };
                    if !on && row.open == Some(false) {
                        toggled = Some(key(kind, &path));
                    }
                }
                if !ty.is_empty() && type_link(ui, &ty).clicked() {
                    open_type = Some(match row.item {
                        Item::Arg(a) => a.ty.name().to_owned(),
                        Item::Field(f) => f.ty.name().to_owned(),
                        Item::On(t) => t.name.clone(),
                    });
                }
            });
        }
    });
    if let Some(k) = toggled
        && !view.expanded.remove(&k)
    {
        view.expanded.insert(k);
    }
    if let Some(t) = open_type {
        view.page = Page::Types;
        view.trail = vec![t];
    }
    edit
}

/// Linhas de altura fixa: só as visíveis são desenhadas, mesmo com milhares de campos.
fn line(ui: &mut Ui, depth: usize, add: impl FnOnce(&mut Ui)) {
    let size = vec2(ui.available_width(), ROW - ui.spacing().item_spacing.y);
    ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_min_size(size);
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.spacing_mut().interact_size.y = size.y;
        ui.add_space(14.0 * depth as f32);
        add(ui);
    });
}

fn arrow(ui: &mut Ui, open: bool, path: &[Step]) -> egui::Response {
    let (rect, r) = ui.allocate_exact_size(vec2(14.0, 18.0), Sense::click());
    let name = path.last().map_or("", |s| match s {
        Step::Field(n) | Step::On(n) => n,
    });
    let label = if open { trf!("Close {name}", "Recolher {name}") } else { trf!("Open {name}", "Abrir {name}") };
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &label));
    let color = if r.hovered() { pal(ui).text } else { pal(ui).muted };
    let c = rect.center();
    let points = if open { [(-4.0, -2.0), (4.0, -2.0), (0.0, 3.0)] } else { [(-2.0, -4.0), (3.0, 0.0), (-2.0, 4.0)] };
    ui.painter().add(egui::Shape::convex_polygon(points.map(|(x, y)| c + vec2(x, y)).to_vec(), color, egui::Stroke::NONE));
    r
}

fn type_link(ui: &mut Ui, ty: &str) -> egui::Response {
    let text = RichText::new(ty).font(theme::mono(12.0)).color(pal(ui).blue);
    ui.add(Label::new(text).truncate().sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn field_tip(ui: &mut Ui, f: &Field) {
    let p = pal(ui);
    ui.set_max_width(380.0);
    ui.label(RichText::new(format!("{}: {}", f.name, f.ty)).monospace());
    if !f.description.is_empty() {
        ui.label(&f.description);
    }
    if let Some(why) = &f.deprecated {
        ui.label(RichText::new(trf!("Deprecated. {why}", "Obsoleto. {why}")).color(p.orange));
    }
    for a in &f.args {
        ui.label(RichText::new(format!("{}: {}", a.name, a.ty)).monospace().color(p.known));
    }
}

fn input_tip(ui: &mut Ui, a: &Input) {
    ui.set_max_width(380.0);
    let default = a.default.as_ref().map(|d| format!(" = {d}")).unwrap_or_default();
    ui.label(RichText::new(format!("{}: {}{default}", a.name, a.ty)).monospace());
    if !a.description.is_empty() {
        ui.label(&a.description);
    }
}

// ---------------------------------------------------------------- tipos

fn types(ui: &mut Ui, view: &mut View, schema: &Schema) {
    let p = pal(ui);
    let needle = view.search.trim().to_lowercase();
    let has = |s: &str| needle.is_empty() || s.to_lowercase().contains(&needle);
    let mut go = None;
    let current = view.trail.last().and_then(|t| schema.ty(t));
    let Some(t) = current else {
        // Tipos pelo nome e, com uma busca, também os campos de qualquer tipo.
        let visible = || schema.types.values().filter(|t| !t.name.starts_with("__"));
        let mut rows: Vec<(&Type, Option<&str>)> = visible().filter(|t| has(&t.name)).map(|t| (t, None)).collect();
        if !needle.is_empty() {
            for t in visible() {
                let names = t.fields.iter().map(|f| &f.name).chain(t.inputs.iter().map(|i| &i.name)).chain(t.values.iter().map(|v| &v.0));
                rows.extend(names.filter(|n| has(n)).map(|n| (t, Some(n.as_str()))));
            }
        }
        if rows.is_empty() {
            ui.label(RichText::new(tr!("Nothing found", "Nada encontrado")).color(p.muted));
        }
        egui::ScrollArea::vertical().id_salt("tipos").auto_shrink([false, false]).show_rows(ui, ROW - ui.spacing().item_spacing.y, rows.len(), |ui, range| {
            for (t, field) in &rows[range] {
                line(ui, 0, |ui| {
                    let name = field.map_or(t.name.clone(), |f| format!("{}.{f}", t.name));
                    let r = type_link(ui, &name);
                    ui.add(Label::new(RichText::new(t.kind.label()).small().color(p.muted)).truncate());
                    if r.clicked() {
                        go = Some((t.name.clone(), field.unwrap_or_default().to_owned()));
                    }
                    if !t.description.is_empty() {
                        r.on_hover_text(&t.description);
                    }
                });
            }
        });
        if let Some((t, field)) = go {
            // Com o campo na busca, ele fica à vista na página do tipo.
            (view.trail, view.search) = (vec![t], field);
        }
        return;
    };

    let mut go = None;
    let mut back = false;
    ui.horizontal(|ui| {
        back = icon_button(ui, "⬅", tr!("Back", "Voltar")).clicked();
        ui.label(RichText::new(&t.name).font(theme::mono(14.0)).strong());
        ui.label(RichText::new(t.kind.label()).small().color(p.muted));
    });
    if !t.description.is_empty() {
        let first: String = t.description.chars().take(240).collect();
        ui.add(Label::new(RichText::new(&first).color(p.muted)).wrap()).on_hover_text(&t.description);
    }
    enum Part<'a> {
        Title(&'static str),
        Field(&'a Field),
        /// Com o recuo: 1 nos argumentos de um campo.
        Input(&'a Input, usize),
        Value(&'a (String, String, Option<String>)),
        Type(&'a str),
    }
    let mut rows = vec![];
    for f in t.fields.iter().filter(|f| has(&f.name)) {
        rows.push(Part::Field(f));
        rows.extend(f.args.iter().map(|a| Part::Input(a, 1)));
    }
    rows.extend(t.inputs.iter().filter(|i| has(&i.name)).map(|i| Part::Input(i, 0)));
    rows.extend(t.values.iter().filter(|v| has(&v.0)).map(Part::Value));
    if !t.possible.is_empty() {
        rows.push(Part::Title(tr!("Can be", "Pode ser")));
        rows.extend(t.possible.iter().map(|n| Part::Type(n)));
    }
    if !t.interfaces.is_empty() {
        rows.push(Part::Title(tr!("Implements", "Implementa")));
        rows.extend(t.interfaces.iter().map(|n| Part::Type(n)));
    }
    if t.kind == Kind::Scalar && rows.is_empty() {
        ui.label(RichText::new(tr!("A single value, with no fields", "Um valor só, sem campos")).color(p.muted));
    }
    egui::ScrollArea::vertical().id_salt(("tipo", &t.name)).auto_shrink([false, false]).show_rows(ui, ROW - ui.spacing().item_spacing.y, rows.len(), |ui, range| {
        for row in &rows[range] {
            line(ui, if let Part::Input(_, depth) = row { *depth } else { 0 }, |ui| {
                let mono = |s: &str| RichText::new(s).font(theme::mono(13.0));
                match row {
                    Part::Title(s) => {
                        ui.label(RichText::new(*s).small().color(p.muted));
                    }
                    Part::Field(f) => {
                        let name = mono(&f.name);
                        let name = if f.deprecated.is_some() { name.strikethrough().color(p.muted) } else { name };
                        ui.label(name).on_hover_ui(|ui| field_tip(ui, f));
                        if type_link(ui, &f.ty.to_string()).clicked() {
                            go = Some(f.ty.name().to_owned());
                        }
                    }
                    Part::Input(i, depth) => {
                        let name = mono(&format!("{}:", i.name));
                        ui.label(if *depth > 0 { name.color(p.known) } else { name }).on_hover_ui(|ui| input_tip(ui, i));
                        if type_link(ui, &i.ty.to_string()).clicked() {
                            go = Some(i.ty.name().to_owned());
                        }
                    }
                    Part::Value((name, description, deprecated)) => {
                        let text = if deprecated.is_some() { mono(name).strikethrough().color(p.muted) } else { mono(name) };
                        ui.label(text);
                        ui.add(Label::new(RichText::new(description).small().color(p.muted)).truncate());
                    }
                    Part::Type(n) => {
                        if type_link(ui, n).clicked() {
                            go = Some((*n).to_owned());
                        }
                    }
                }
            });
        }
    });
    if back {
        view.trail.pop();
        view.search.clear();
    }
    if let Some(t) = go {
        view.trail.push(t);
        view.search.clear();
    }
}
