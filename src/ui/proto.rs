//! gRPC e Protobuf na tela: os serviços de um servidor, a mensagem e os arquivos `.proto`.

use super::graphql::{line, type_link};
use super::highlight::{Syntax, format_json};
use super::kit::{self, icon, icon_button};
use super::widgets::{VarEdit, named, pal};
use super::{Action, theme};
use crate::jsonc;
use crate::model::{Request, Workspace};
use crate::prepare;
use crate::proto::{self, Method, ProtoRef, Schema};
use crate::vars::{Problems, Scope};
use egui::{Id, Label, RichText, Sense, Ui, vec2};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use uuid::Uuid;

#[derive(Default)]
struct View {
    search: String,
    /// Tipos abertos, do primeiro ao atual.
    trail: Vec<String>,
}

struct Checked {
    text: String,
    ty: String,
    many: bool,
    schema: Arc<Schema>,
    vars: HashMap<String, (String, String)>,
    problem: Option<String>,
}

pub struct State {
    open: bool,
    /// Servidores a que se está perguntando, e o que deu errado.
    loading: HashSet<String>,
    errors: HashMap<String, String>,
    views: HashMap<Uuid, View>,
    checked: Option<Checked>,
    filter: String,
}

impl Default for State {
    fn default() -> Self {
        Self { open: true, loading: HashSet::new(), errors: HashMap::new(), views: HashMap::new(), checked: None, filter: String::new() }
    }
}

/// O servidor da request, se o endereço já dá para entender.
pub fn address(req: &Request, scope: &Scope) -> Result<String, String> {
    prepare::server(scope, req).map(|u| proto::address(&u))
}

impl State {
    /// `false` se já havia uma busca em andamento.
    pub fn start(&mut self, address: &str) -> bool {
        self.errors.remove(address);
        self.loading.insert(address.to_owned())
    }

    pub fn loaded(&mut self, address: String, result: Result<(), String>) {
        self.loading.remove(&address);
        if let Err(e) = result {
            self.errors.insert(address, e);
        }
    }

    pub fn busy(&self, address: &str) -> bool {
        self.loading.contains(address)
    }

    pub fn error(&self, address: &str) -> Option<&str> {
        self.errors.get(address).map(String::as_str)
    }

    /// Confere a mensagem como ela iria, com os valores das variáveis.
    fn check(&mut self, schema: &Arc<Schema>, ty: &str, many: bool, text: &str, scope: &Scope) -> Option<&str> {
        let same = |c: &Checked| c.text == text && c.ty == ty && c.many == many && Arc::ptr_eq(&c.schema, schema) && c.vars == scope.vars;
        if !self.checked.as_ref().is_some_and(same) {
            let mut problems = Problems::default();
            let resolved = scope.resolve(&jsonc::strip(text), &mut problems);
            let list = match serde_json::from_str(&resolved) {
                Ok(serde_json::Value::Array(list)) if many => list.iter().map(|v| v.to_string()).collect(),
                _ => vec![resolved],
            };
            // Sem um valor não há como saber se a mensagem está certa.
            let problem = if problems.is_empty() { list.iter().find_map(|t| schema.encode(ty, t).err()) } else { None };
            self.checked = Some(Checked { text: text.to_owned(), ty: ty.to_owned(), many, schema: schema.clone(), vars: scope.vars.clone(), problem });
        }
        self.checked.as_ref().and_then(|c| c.problem.as_deref())
    }
}

/// De onde vêm os tipos: do servidor ou de arquivos importados.
fn source(ui: &mut Ui, id: Id, req: &mut Request, scope: &Scope, server: bool, width: f32, actions: &mut Vec<Action>) -> bool {
    let before = req.proto.set;
    let from_server = tr!("From the server", "Do próprio servidor");
    let current = match req.proto.set {
        Some(id) => scope.protos.iter().find(|p| p.id == id).map_or(tr!("Files not found", "Arquivos não encontrados"), |p| p.name.as_str()),
        None if server => from_server,
        None => tr!("Choose the .proto files", "Escolha os arquivos .proto"),
    };
    let combo = kit::combo(id.with("fonte"), current, width).show_ui(ui, |ui| {
        if server && kit::choice(ui, req.proto.set.is_none(), from_server).on_hover_text(tr!("The server says what it offers (reflection)", "O servidor informa o que oferece (reflexão)")).clicked() {
            req.proto.set = None;
        }
        for p in &scope.protos {
            if kit::choice(ui, req.proto.set == Some(p.id), &p.name).clicked() {
                req.proto.set = Some(p.id);
            }
        }
        if server || !scope.protos.is_empty() {
            ui.separator();
        }
        for (folder, text) in [(false, tr!("Import .proto files…", "Importar arquivos .proto…")), (true, tr!("Import a folder…", "Importar uma pasta…"))] {
            if kit::choice(ui, false, text).clicked() {
                actions.push(Action::PickProtos { folder, request: Some(req.id) });
            }
        }
        if !scope.protos.is_empty() && kit::choice(ui, false, tr!("See the .proto files…", "Ver os arquivos .proto…")).clicked() {
            actions.push(Action::Protos);
        }
    });
    named(&combo.response, tr!("Where the types come from", "De onde vêm os tipos"));
    combo.response.on_hover_text(tr!("Where the types come from", "De onde vêm os tipos"));
    before != req.proto.set
}

/// O schema da request e, se não houver, o que deu errado.
pub fn schema(proto: &ProtoRef, address: Option<&str>, scope: &Scope) -> Result<Option<Arc<Schema>>, String> {
    match proto.set {
        Some(id) => scope.protos.iter().find(|p| p.id == id).map(|p| p.schema()).transpose(),
        None => Ok(address.and_then(|a| scope.servers.get(a))),
    }
}

/// Coloca o exemplo do tipo, a menos que a pessoa já tenha escrito algo.
fn suggest(text: &mut String, schema: &Schema, old: &str, new: &str) {
    let untouched = matches!(text.trim(), "" | "{}") || schema.example(old).is_some_and(|e| e == *text);
    if untouched && let Some(e) = schema.example(new) {
        *text = e;
    }
}

pub fn show(ui: &mut Ui, id: Id, req: &mut Request, scope: &Scope, state: &mut State, actions: &mut Vec<Action>) -> bool {
    let p = pal(ui);
    let address = address(req, scope);
    let found = schema(&req.proto, address.as_deref().ok(), scope);
    let known = found.as_ref().ok().and_then(|s| s.clone());
    let mut changed = false;
    let mut go = None;

    ui.horizontal(|ui| {
        if kit::toggle(ui, state.open, tr!("Methods", "Métodos")).on_hover_text(tr!("Browse the services and pick what to call", "Ver os serviços e escolher o que chamar")).clicked() {
            state.open = !state.open;
        }
        if let Some(s) = &known
            && let Some(m) = s.method(&req.proto.method)
        {
            if ui.button(tr!("Example", "Exemplo")).on_hover_text(tr!("Replace the message with one that has every field", "Trocar a mensagem por uma com todos os campos")).clicked()
                && let Some(e) = s.example(&m.input)
            {
                req.body.text = e;
                changed = true;
            }
            if serde_json::from_str::<serde::de::IgnoredAny>(&req.body.text).is_ok() && ui.button(tr!("Format", "Formatar")).clicked() {
                let new = format_json(&req.body.text);
                changed |= new != req.body.text;
                req.body.text = new;
            }
        }
        match req.proto.method.as_str() {
            "" => ui.label(RichText::new(tr!("Choose a method", "Escolha um método")).color(p.orange)),
            m => ui.add(Label::new(RichText::new(m).font(theme::mono(13.0)).strong()).truncate()),
        };
    });
    ui.add_space(2.0);

    if state.open {
        let width = ui.available_width();
        let frame = egui::Frame::new().inner_margin(egui::Margin { right: 8, ..Default::default() });
        let panel = egui::SidePanel::left("metodos").resizable(true).default_width((width * 0.4).clamp(190.0, 330.0)).width_range(170.0..=(width - 200.0).max(180.0)).frame(frame);
        panel.show_inside(ui, |ui| {
            ui.set_min_size(ui.available_size());
            let width = ui.available_width() - 2.0;
            changed |= source(ui, id, req, scope, true, width, actions);
            changed |= explorer(ui, req, &found, &address, state, actions);
        });
    }
    let margin = egui::Margin { left: if state.open { 8 } else { 0 }, ..Default::default() };
    egui::CentralPanel::default().frame(egui::Frame::new().inner_margin(margin)).show_inside(ui, |ui| {
        egui::ScrollArea::vertical().id_salt(id.with("mensagem")).auto_shrink([false, false]).show(ui, |ui| {
            let method = known.as_ref().and_then(|s| Some((s, s.method(&req.proto.method)?)));
            if let Some((_, m)) = method {
                ui.horizontal_wrapped(|ui| {
                    for (label, ty, many) in [(tr!("Sends", "Envia"), &m.input, m.client_stream), (tr!("receives", "recebe"), &m.output, m.server_stream)] {
                        ui.label(RichText::new(label).small().color(p.muted));
                        if type_link(ui, short(ty)).on_hover_text(ty).clicked() {
                            go = Some(ty.clone());
                        }
                        if many {
                            ui.label(RichText::new(tr!("(several)", "(várias)")).small().color(p.muted));
                        }
                    }
                });
            }
            let rows = ((ui.available_height() - 50.0) / 16.0).max(6.0) as usize;
            changed |= VarEdit::code(&mut req.body.text, scope, id.with("grpc"), Syntax::Json, rows).label(tr!("Message", "Mensagem")).show(ui).changed();
            if let Some((s, m)) = method {
                if let Some(e) = state.check(s, &m.input, m.client_stream, &req.body.text, scope) {
                    ui.add(Label::new(RichText::new(e).small().color(p.orange)).wrap());
                }
                if m.client_stream {
                    kit::help(ui, tr!("This method takes several messages: send one at a time, or write a list [ … ] to send them all and finish.", "Este método aceita várias mensagens: envie uma por vez, ou escreva uma lista [ … ] para enviar todas e encerrar."));
                }
            }
        });
    });
    if let Some(ty) = go {
        state.open = true;
        state.views.entry(req.id).or_default().trail = vec![ty];
    }
    changed
}

fn short(ty: &str) -> &str {
    ty.rsplit('.').next().unwrap_or(ty)
}

fn explorer(ui: &mut Ui, req: &mut Request, found: &Result<Option<Arc<Schema>>, String>, address: &Result<String, String>, state: &mut State, actions: &mut Vec<Action>) -> bool {
    let p = pal(ui);
    let server = req.proto.set.is_none();
    let loading = address.as_ref().is_ok_and(|a| state.loading.contains(a));
    let error = address.as_ref().ok().filter(|_| server).and_then(|a| state.errors.get(a));
    let schema = match found {
        Err(e) => {
            kit::note(ui, kit::Tone::Error, e);
            return false;
        }
        Ok(Some(s)) => s,
        Ok(None) if !server => {
            kit::note(ui, kit::Tone::Warning, tr!("These .proto files are gone. Choose others.", "Estes arquivos .proto não existem mais. Escolha outros."));
            return false;
        }
        Ok(None) => {
            ui.add_space(4.0);
            kit::help(ui, tr!("Ask the server which services and messages it has. If it does not answer that, import its .proto files.", "Pergunte ao servidor quais serviços e mensagens ele tem. Se ele não responder a isso, importe os arquivos .proto."));
            if loading {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(tr!("Asking the server…", "Perguntando ao servidor…"));
                });
            } else {
                let ready = address.is_ok();
                let r = ui.add_enabled_ui(ready, |ui| kit::primary(ui, tr!("Load methods", "Carregar métodos"))).inner;
                if r.on_disabled_hover_text(tr!("First, write the address above", "Antes, escreva o endereço acima")).clicked() {
                    actions.push(Action::LoadMethods(req.id));
                }
            }
            if let Some(e) = error {
                ui.add(Label::new(RichText::new(e).small().color(p.red)).wrap());
            }
            return false;
        }
    };

    let view = state.views.entry(req.id).or_default();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let width = ui.available_width() - if server { kit::CONTROL + 4.0 } else { 0.0 };
        kit::search(ui, &mut view.search, tr!("Search", "Buscar"), tr!("Search methods", "Buscar métodos"), width);
        if loading {
            ui.spinner();
        } else if server && icon_button(ui, icon::ARROWS_CLOCKWISE, tr!("Ask the server again", "Perguntar de novo ao servidor")).clicked() {
            actions.push(Action::LoadMethods(req.id));
        }
    });
    if let Some(e) = error {
        ui.add(Label::new(RichText::new(e).small().color(p.red)).wrap());
    }
    if let Some(ty) = view.trail.last().cloned() {
        type_page(ui, schema, &ty, &mut view.trail);
        return false;
    }
    let needle = view.search.trim().to_lowercase();
    let mut picked: Option<&Method> = None;
    egui::ScrollArea::vertical().id_salt("servicos").auto_shrink([false, false]).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        let mut any = false;
        for s in &schema.services {
            let whole = needle.is_empty() || s.name.to_lowercase().contains(&needle);
            let methods: Vec<_> = s.methods.iter().filter(|m| whole || m.name.to_lowercase().contains(&needle)).collect();
            if methods.is_empty() && !(whole && !needle.is_empty()) {
                continue;
            }
            any = true;
            let r = ui.add(Label::new(RichText::new(&s.name).small().strong().color(p.muted)).truncate());
            if !s.description.is_empty() {
                r.on_hover_text(&s.description);
            }
            for m in methods {
                let on = m.path == req.proto.method;
                let r = kit::row(ui, on, Sense::click(), &m.name);
                let mut right = r.rect.right() - 8.0;
                if !m.unary() {
                    let mark = match (m.client_stream, m.server_stream) {
                        (true, true) => icon::ARROWS_DOWN_UP,
                        (true, false) => icon::ARROW_UP,
                        _ => icon::ARROW_DOWN,
                    };
                    ui.painter().text(r.rect.right_center() - vec2(8.0, 0.0), egui::Align2::RIGHT_CENTER, mark, egui::FontId::proportional(14.0), p.purple);
                    right -= 20.0;
                }
                let color = if m.deprecated { p.muted } else { p.text };
                kit::cut_text(ui, r.rect.left_center() + vec2(8.0, 0.0), right, &m.name, 14.0, color);
                if r.clicked() {
                    picked = Some(m);
                }
                r.on_hover_ui(|ui| tip(ui, m));
            }
            ui.add_space(6.0);
        }
        if !any {
            kit::help(ui, if schema.services.is_empty() { tr!("No services here: these files only have messages.", "Nenhum serviço aqui: estes arquivos só têm mensagens.") } else { tr!("Nothing found", "Nada encontrado") });
        }
    });
    let Some(m) = picked.filter(|m| m.path != req.proto.method) else { return false };
    let old = schema.method(&req.proto.method).map(|m| m.input.clone()).unwrap_or_default();
    suggest(&mut req.body.text, schema, &old, &m.input);
    if crate::model::DEFAULT_NAMES.contains(&req.name.as_str()) || req.name == super::grpc_name() || req.proto.method.rsplit('/').next() == Some(&req.name) {
        req.name = m.name.clone();
    }
    req.proto.method = m.path.clone();
    true
}

fn tip(ui: &mut Ui, m: &Method) {
    let p = pal(ui);
    ui.set_max_width(380.0);
    ui.label(RichText::new(format!("{}({}): {}", m.name, short(&m.input), short(&m.output))).monospace());
    if !m.description.is_empty() {
        ui.label(&m.description);
    }
    let kind = match (m.client_stream, m.server_stream) {
        (false, false) => tr!("One message each way", "Uma mensagem de cada lado"),
        (false, true) => tr!("The server answers with several messages", "O servidor responde com várias mensagens"),
        (true, false) => tr!("You send several messages", "Você envia várias mensagens"),
        (true, true) => tr!("Several messages both ways", "Várias mensagens dos dois lados"),
    };
    ui.label(RichText::new(kind).small().color(p.muted));
    if m.deprecated {
        ui.label(RichText::new(tr!("Deprecated", "Obsoleto")).small().color(p.orange));
    }
}

/// Os campos de uma mensagem, ou os valores de um enum.
fn type_page(ui: &mut Ui, schema: &Schema, ty: &str, trail: &mut Vec<String>) {
    let p = pal(ui);
    let mono = |s: &str| RichText::new(s).font(theme::mono(13.0));
    let mut go = None;
    let mut back = false;
    ui.horizontal(|ui| {
        back = icon_button(ui, icon::ARROW_LEFT, tr!("Back", "Voltar")).clicked();
        ui.add(Label::new(RichText::new(short(ty)).font(theme::mono(14.0)).strong()).truncate()).on_hover_text(ty);
    });
    egui::ScrollArea::vertical().id_salt(("tipo", ty)).auto_shrink([false, false]).show(ui, |ui| {
        let about = |ui: &mut Ui, text: &str| {
            if !text.is_empty() {
                ui.add(Label::new(RichText::new(text).small().color(p.muted)).wrap());
            }
        };
        if let Some(m) = schema.message(ty) {
            about(ui, &proto::comment(&m.parent_file(), m.path()));
            let mut oneof = None;
            for name in m.descriptor_proto().field.iter().map(|f| f.name()) {
                let Some(f) = m.get_field_by_name(name) else { continue };
                let group = f.containing_oneof().filter(|o| !o.is_synthetic()).map(|o| o.name().to_owned());
                if group != oneof
                    && let Some(g) = &group
                {
                    ui.label(RichText::new(trf!("only one of {g}:", "só um de {g}:")).small().color(p.purple));
                }
                line(ui, usize::from(group.is_some()), |ui| {
                    let r = ui.label(mono(f.name()));
                    let note = proto::comment(&f.parent_file(), f.path());
                    if !note.is_empty() {
                        r.on_hover_text(note);
                    }
                    let full = proto::field_type(&f);
                    match proto::field_target(&f) {
                        Some(target) => {
                            if type_link(ui, &full.replace(&target, short(&target))).on_hover_text(&full).clicked() {
                                go = Some(target);
                            }
                        }
                        None => drop(ui.label(RichText::new(full).font(theme::mono(12.0)).color(p.muted))),
                    }
                });
                oneof = group;
            }
            if m.fields().len() == 0 {
                kit::help(ui, tr!("No fields: send {}", "Sem campos: envie {}"));
            }
        } else if let Some(e) = schema.enumeration(ty) {
            about(ui, &proto::comment(&e.parent_file(), e.path()));
            for v in e.values() {
                line(ui, 0, |ui| {
                    ui.label(mono(v.name()));
                    ui.label(RichText::new(v.number().to_string()).small().color(p.muted));
                });
            }
        }
    });
    if back {
        trail.pop();
    }
    trail.extend(go);
}

// ---------------------------------------------------------------- corpo em HTTP

/// Tipo de mensagem, com busca. `none` é o texto de quando não há um.
fn message_combo(ui: &mut Ui, id: Id, label: &str, none: &str, names: &[String], current: &mut String, filter: &mut String) -> bool {
    let before = current.clone();
    let shown = if current.is_empty() { none } else { short(current) };
    let combo = kit::combo(id, shown, 170.0).searchable().show_ui(ui, |ui| {
        ui.set_min_width(260.0);
        if names.len() > 12 {
            let width = ui.available_width();
            kit::search(ui, filter, tr!("Search", "Buscar"), tr!("Search messages", "Buscar mensagens"), width);
        }
        if kit::choice(ui, current.is_empty(), none).clicked() {
            current.clear();
            ui.close();
        }
        let needle = filter.trim().to_lowercase();
        for n in names.iter().filter(|n| n.to_lowercase().contains(&needle)).take(300) {
            if kit::choice(ui, n == current, n).clicked() {
                current.clone_from(n);
                ui.close();
            }
        }
    });
    named(&combo.response, label);
    combo.response.on_hover_text(label);
    if before != *current {
        filter.clear();
        return true;
    }
    false
}

pub fn body(ui: &mut Ui, id: Id, req: &mut Request, scope: &Scope, state: &mut State, actions: &mut Vec<Action>) -> bool {
    let p = pal(ui);
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        changed |= source(ui, id, req, scope, false, 190.0, actions);
        let Ok(Some(s)) = schema(&req.proto, None, scope) else { return };
        let names = s.messages();
        ui.label(tr!("Sends", "Envia"));
        let old = req.proto.request.clone();
        if message_combo(ui, id.with("envia"), tr!("Message in the body", "Mensagem do corpo"), tr!("no body", "sem corpo"), &names, &mut req.proto.request, &mut state.filter) {
            suggest(&mut req.body.text, &s, &old, &req.proto.request);
            changed = true;
        }
        ui.label(tr!("receives", "recebe"));
        changed |= message_combo(ui, id.with("recebe"), tr!("Message in the response", "Mensagem da resposta"), tr!("not Protobuf", "não é Protobuf"), &names, &mut req.proto.response, &mut state.filter);
    });
    let s = match schema(&req.proto, None, scope) {
        Ok(Some(s)) => s,
        Err(e) => {
            kit::note(ui, kit::Tone::Error, &e);
            return changed;
        }
        Ok(None) => {
            let text = tr!("You write the message in JSON, and it goes out in binary. The .proto files say which fields it has.", "Você escreve a mensagem em JSON, e ela sai em binário. Os arquivos .proto dizem quais campos ela tem.");
            kit::empty_with(ui, icon::FILE_CODE, tr!("Protobuf in the body", "Protobuf no corpo"), text, 40.0, |ui| {
                if kit::action(ui, icon::FILE_ARROW_DOWN, tr!("Import .proto files…", "Importar arquivos .proto…")).clicked() {
                    actions.push(Action::PickProtos { folder: false, request: Some(req.id) });
                }
            });
            return changed;
        }
    };
    if req.proto.request.is_empty() {
        kit::empty(ui, icon::FILE_DASHED, "", tr!("This request has no body. Choose a message above to send one.", "Esta request não envia corpo. Escolha uma mensagem acima para enviar."));
        return changed;
    }
    let rows = ((ui.available_height() - 40.0) / 16.0).max(6.0) as usize;
    changed |= VarEdit::code(&mut req.body.text, scope, id.with("protobuf"), Syntax::Json, rows).label(tr!("Message", "Mensagem")).show(ui).changed();
    if let Some(e) = state.check(&s, &req.proto.request, false, &req.body.text, scope) {
        ui.add(Label::new(RichText::new(e).small().color(p.orange)).wrap());
    }
    changed
}

// ---------------------------------------------------------------- arquivos

pub fn dialog(ui: &mut Ui, ws: &Workspace, actions: &mut Vec<Action>, close: &mut bool) {
    let p = pal(ui);
    kit::width(ui, kit::Size::M);
    kit::title(ui, tr!(".proto files", "Arquivos .proto"), close);
    kit::help(ui, tr!("Used by gRPC requests and Protobuf bodies. Importing again with the same name updates them.", "Usados pelas requests gRPC e pelos corpos Protobuf. Importar de novo com o mesmo nome atualiza."));
    ui.add_space(4.0);
    if ws.protos.is_empty() {
        kit::empty(ui, icon::FILE_CODE, tr!("No files yet", "Nenhum arquivo ainda"), tr!("A gRPC server that says what it offers does not need them.", "Um servidor gRPC que informa o que oferece não precisa deles."));
    }
    egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
        for set in &ws.protos {
            let mut used = 0;
            ws.items.iter().for_each(|n| n.clone().each_request(&mut |r| used += usize::from(r.proto.set == Some(set.id))));
            ui.horizontal(|ui| {
                ui.label(RichText::new(icon::FILE_CODE).size(kit::ICON).color(p.purple));
                let names: Vec<_> = set.files.iter().map(|f| f.name.as_str()).take(30).collect();
                ui.label(&set.name).on_hover_text(names.join("\n"));
                let about = match set.schema() {
                    Ok(s) => set.summary(s.services.len()),
                    Err(e) => e,
                };
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let tip = match used {
                        0 => tr!("Delete", "Excluir").to_owned(),
                        n => trf!("Delete. Requests that use it: {n}", "Excluir. Requests que usam: {n}"),
                    };
                    if icon_button(ui, icon::TRASH, &tip).clicked() {
                        actions.push(Action::DeleteProto(set.id));
                    }
                    ui.add(Label::new(RichText::new(about).small().color(p.muted)).truncate());
                });
            });
        }
    });
    kit::footer(ui, |ui| {
        if kit::primary(ui, tr!("Import files…", "Importar arquivos…")).clicked() {
            actions.push(Action::PickProtos { folder: false, request: None });
        }
        if ui.button(tr!("Import a folder…", "Importar uma pasta…")).clicked() {
            actions.push(Action::PickProtos { folder: true, request: None });
        }
    });
}
