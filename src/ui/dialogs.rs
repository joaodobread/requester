use super::kit::{self, Size, icon};
use super::widgets::{hint, notes, pal, variable_table};
use super::{Action, cookies, create, docs, palette, request, suites, sync};
use crate::curl;
use crate::i18n::Lang;
use crate::model::*;
use crate::vars::{GENERATORS, Scope, generate};
use crate::update;
use egui::{Context, Id, Modal, RichText, ScrollArea, TextEdit, Ui, vec2};
use uuid::Uuid;

pub enum Dialog {
    None,
    /// Com a pasta onde criar.
    New { parent: Option<Uuid>, focus: bool },
    Palette(palette::State),
    /// `None` seleciona as variáveis globais.
    Environments(Option<Uuid>),
    Folder(Uuid),
    Curl { text: String, focus: bool },
    ImportUrl { text: String, focus: bool },
    Delete(Uuid),
    /// Abas a fechar, com algo não salvo entre elas.
    Close(Vec<Uuid>),
    SaveAs { id: Uuid, name: String, parent: Option<Uuid>, close: Option<Vec<Uuid>>, focus: bool },
    Generators,
    Protos,
    Settings,
    /// Com a versão nova.
    Update(String),
    Sync(sync::Form),
    /// Suíte, ou pasta cujos testes rodam. O texto filtra o que adicionar.
    Tests(Uuid, String),
    Docs(Box<docs::View>),
    Cookies(cookies::View),
}

impl Dialog {
    pub fn suite(id: Uuid) -> Self {
        Dialog::Tests(id, String::new())
    }

    pub fn curl() -> Self {
        Dialog::Curl { text: String::new(), focus: true }
    }
}

/// Devolve `true` se os dados mudaram.
pub fn show(ctx: &Context, dialog: &mut Dialog, ws: &mut Workspace, sync: &sync::State, run: Option<&suites::Run>, now: &palette::Now, actions: &mut Vec<Action>) -> bool {
    if matches!(dialog, Dialog::None) {
        return false;
    }
    let mut close = false;
    let mut changed = false;
    // Cada janela guarda o próprio tamanho; com um nome só, a menor espremeria as outras.
    let id = Id::new(("dialogo", std::mem::discriminant(dialog)));
    let mut area = Modal::default_area(id);
    if matches!(dialog, Dialog::Palette(_)) {
        area = area.anchor(egui::Align2::CENTER_TOP, vec2(0.0, 64.0));
    }
    let frame = egui::Frame::popup(&ctx.style()).inner_margin(16).corner_radius(10);
    let response = Modal::new(id).area(area).frame(frame).show(ctx, |ui| match dialog {
        Dialog::None => {}
        Dialog::New { parent, focus } => create::dialog(ui, ws, *parent, focus, actions, &mut close),
        Dialog::Palette(state) => palette::show(ui, ws, state, now, actions, &mut close),
        Dialog::Environments(selected) => changed = environments(ui, ws, selected, actions, &mut close),
        Dialog::Folder(id) => changed = folder(ui, ws, *id, &mut close),
        Dialog::Curl { text, focus } => import_curl(ui, text, focus, actions, &mut close),
        Dialog::ImportUrl { text, focus } => import_url(ui, text, focus, actions, &mut close),
        Dialog::Delete(id) => delete(ui, ws, *id, actions, &mut close),
        Dialog::Close(ids) => close_tabs(ui, ws, ids, actions, &mut close),
        Dialog::SaveAs { id, name, parent, close: then, focus } => {
            if save_as(ui, ws, name, parent, focus, &mut close) {
                actions.push(Action::SaveAs { id: *id, name: name.trim().to_owned(), parent: *parent, close: then.take() });
            }
        }
        Dialog::Generators => generators(ui, actions, &mut close),
        Dialog::Protos => super::proto::dialog(ui, ws, actions, &mut close),
        Dialog::Sync(form) => changed = sync::dialog(ui, ws, sync, form, actions, &mut close),
        Dialog::Tests(id, search) => changed = suites::dialog(ui, ws, *id, search, run, actions, &mut close),
        Dialog::Docs(view) => docs::dialog(ui, view, actions, &mut close),
        Dialog::Update(version) => new_version(ui, version, actions, &mut close),
        Dialog::Cookies(view) => cookies::dialog(ui, view, ws.settings.store_cookies, actions, &mut close),
        Dialog::Settings => changed = settings(ui, &mut ws.settings, actions, &mut close),
    });
    if close || response.should_close() {
        *dialog = Dialog::None;
    }
    changed
}

fn environments(
    ui: &mut Ui,
    ws: &mut Workspace,
    selected: &mut Option<Uuid>,
    actions: &mut Vec<Action>,
    close: &mut bool,
) -> bool {
    kit::width(ui, Size::L);
    kit::title(ui, tr!("Environments and variables", "Ambientes e variáveis"), close);
    let mut changed = false;
    if selected.is_some_and(|id| !ws.environments.iter().any(|e| e.id == id)) {
        *selected = None;
    }
    let scope = Scope::for_node(ws, None);
    let height = 400.0_f32.min(ui.ctx().content_rect().height() - 180.0);
    ui.horizontal_top(|ui| {
        ui.allocate_ui(vec2(180.0, height), |ui| {
            ui.vertical(|ui| {
                ui.set_width(180.0);
                ScrollArea::vertical().id_salt("lista").max_height(height - 40.0).min_scrolled_height(height - 40.0).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let active = ws.active_env;
                    for (id, name) in [(None, tr!("Globals", "Globais"))].into_iter().chain(ws.environments.iter().map(|e| (Some(e.id), e.name.as_str()))) {
                        let r = kit::row(ui, *selected == id, egui::Sense::click(), name);
                        let (mark, color) = match id {
                            None => (icon::GLOBE, pal(ui).muted),
                            Some(_) if id == active => (icon::CHECK_CIRCLE, pal(ui).green),
                            Some(_) => (icon::BRACKETS_CURLY, pal(ui).muted),
                        };
                        kit::row_text(ui, r.rect, r.rect.left() + 4.0, mark, color, name);
                        if r.clicked() {
                            *selected = id;
                        }
                    }
                });
                if kit::action(ui, icon::PLUS, tr!("New environment", "Novo ambiente")).clicked() {
                    let e = Environment::default();
                    *selected = Some(e.id);
                    ws.active_env.get_or_insert(e.id);
                    ws.environments.push(e);
                    changed = true;
                }
            });
        });
        ui.separator();
        ui.vertical(|ui| {
            ui.set_min_height(height);
            let mut duplicate = None;
            let mut remove = None;
            match ws.environments.iter_mut().find(|e| Some(e.id) == *selected) {
                Some(env) => {
                    ui.horizontal(|ui| {
                        changed |= ui.add(kit::field(ui, &mut env.name, tr!("Name", "Nome")).desired_width(240.0)).changed();
                        if ui.button(tr!("Duplicate", "Duplicar")).clicked() {
                            duplicate = Some(env.clone());
                        }
                        if ui.button(tr!("Export…", "Exportar…")).clicked() {
                            actions.push(Action::ExportEnvironment(env.id));
                        }
                        let ask = Id::new(("excluir ambiente", env.id));
                        let armed: bool = ui.data(|d| d.get_temp(ask)).unwrap_or(false);
                        let label = if armed { tr!("Confirm deletion", "Confirmar exclusão") } else { tr!("Delete", "Excluir") };
                        if kit::danger(ui, label).clicked() {
                            if armed {
                                remove = Some(env.id);
                            }
                            ui.data_mut(|d| d.insert_temp(ask, !armed));
                        }
                    });
                    ScrollArea::vertical().id_salt(env.id).max_height(height - 70.0).min_scrolled_height(height - 70.0).show(ui, |ui| {
                        changed |= variable_table(ui, Id::new(env.id), &mut env.variables, &scope, (tr!("Variable", "Variável"), tr!("Value", "Valor")));
                    });
                }
                None => {
                    ui.label(RichText::new(tr!("Always available, in any environment.", "Valem sempre, em qualquer ambiente.")).color(pal(ui).muted));
                    ScrollArea::vertical().id_salt("globais").max_height(height - 70.0).min_scrolled_height(height - 70.0).show(ui, |ui| {
                        changed |= variable_table(ui, Id::new("globais"), &mut ws.globals, &scope, (tr!("Variable", "Variável"), tr!("Value", "Valor")));
                    });
                }
            }
            ui.label(
                RichText::new(tr!("Use as {{name}}. If a name repeats, the order is: active environment, then the nearest folder, then globals.", "Use como {{nome}}. Se o nome se repete, vale: ambiente ativo, depois a pasta mais próxima, depois globais."))
                    .small()
                    .color(pal(ui).muted),
            );
            if let Some(mut e) = duplicate {
                e.id = Uuid::new_v4();
                e.name.push_str(tr!(" (copy)", " (cópia)"));
                *selected = Some(e.id);
                ws.environments.push(e);
                changed = true;
            }
            if let Some(id) = remove {
                ws.environments.retain(|e| e.id != id);
                if ws.active_env == Some(id) {
                    ws.active_env = None;
                }
                changed = true;
            }
        });
    });
    changed
}

fn folder(ui: &mut Ui, ws: &mut Workspace, id: Uuid, close: &mut bool) -> bool {
    kit::width(ui, Size::M);
    let mut scope = Scope::for_node(ws, Some(id));
    let Some(f) = ws.folder_mut(id) else {
        *close = true;
        return false;
    };
    scope.add(&f.name, &f.variables);
    kit::title(ui, &trf!("Folder “{}”", "Pasta “{}”", f.name), close);
    let mut changed = false;
    let height = 480.0_f32.min(ui.ctx().content_rect().height() - 160.0);
    ScrollArea::vertical().max_height(height).min_scrolled_height(height).show(ui, |ui| {
        kit::section(ui, tr!("Variables", "Variáveis"));
        ui.label(RichText::new(tr!("Available to everything inside this folder.", "Disponíveis para tudo que está dentro desta pasta.")).small().color(pal(ui).muted));
        changed |= variable_table(ui, Id::new(("pasta", id)), &mut f.variables, &scope, (tr!("Variable", "Variável"), tr!("Value", "Valor")));
        ui.add_space(10.0);
        kit::section(ui, tr!("Auth", "Autenticação"));
        ui.label(RichText::new(tr!("Used by requests that inherit from the folder.", "Usada pelas requests que herdam da pasta.")).small().color(pal(ui).muted));
        changed |= request::auth_editor(ui, Id::new(("pasta auth", id)), &mut f.auth, &scope);
        ui.add_space(10.0);
        kit::section(ui, "Scripts");
        let about = tr!(
            "Run for every request inside this folder, before the request's own scripts.",
            "Rodam para toda request dentro desta pasta, antes dos scripts da própria request."
        );
        ui.label(RichText::new(about).small().color(pal(ui).muted));
        ui.scope(|ui| {
            ui.set_max_height(150.0);
            changed |= request::scripts_editor(ui, Id::new(("pasta scripts", id)), &mut f.scripts, true, &scope);
        });
        ui.add_space(10.0);
        kit::section(ui, tr!("Notes", "Notas"));
        changed |= notes(ui, Id::new("notas da pasta"), &mut f.description, Some(70.0), "");
    });
    changed
}

fn import_curl(ui: &mut Ui, text: &mut String, focus: &mut bool, actions: &mut Vec<Action>, close: &mut bool) {
    kit::width(ui, Size::M);
    kit::title(ui, tr!("Import cURL", "Importar cURL"), close);
    ui.label(RichText::new(tr!("You can also paste the command straight into the URL field.", "Também dá para colar o comando direto no campo de URL.")).color(pal(ui).muted));
    ScrollArea::vertical().max_height(320.0).min_scrolled_height(320.0).show(ui, |ui| {
        let field = TextEdit::multiline(text)
            .code_editor()
            .desired_rows(10)
            .desired_width(f32::INFINITY)
            .margin(vec2(8.0, 6.0))
            .hint_text(hint(ui, tr!("curl https://api.example.com/users -H 'Accept: application/json'", "curl https://api.exemplo.com/users -H 'Accept: application/json'")));
        let r = ui.add(field);
        if std::mem::take(focus) {
            r.request_focus();
        }
    });
    let parsed = (!text.trim().is_empty()).then(|| curl::parse(text));
    match &parsed {
        Some(Err(e)) => {
            ui.label(RichText::new(trf!("Could not read the command: {e}", "Não entendi o comando: {e}")).color(pal(ui).red));
        }
        Some(Ok(p)) => {
            let url: String = p.request.url.chars().take(80).collect();
            ui.label(RichText::new(format!("{} {url}", p.request.method)).monospace().color(pal(ui).green));
        }
        None => {}
    }
    let ready = matches!(parsed, Some(Ok(_)));
    let enter = ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter));
    let clicked = kit::footer(ui, |ui| ui.add_enabled_ui(ready, |ui| kit::primary(ui, tr!("Create request", "Criar request")).clicked()).inner);
    if (clicked || enter)
        && let Some(Ok(p)) = parsed
    {
        actions.push(Action::AddImported(Box::new(p.request), p.warnings));
        *close = true;
    }
}

fn import_url(ui: &mut Ui, text: &mut String, focus: &mut bool, actions: &mut Vec<Action>, close: &mut bool) {
    kit::width(ui, Size::M);
    kit::title(ui, tr!("Import Swagger/OpenAPI", "Importar Swagger/OpenAPI"), close);
    ui.label(RichText::new(tr!("Address of the JSON/YAML file or of the Swagger page.", "Endereço do arquivo JSON/YAML ou da página do Swagger.")).color(pal(ui).muted));
    let field = ui.add(
        kit::field(ui, text, "http://localhost:3000/docs"),
    );
    super::widgets::named(&field, tr!("Address", "Endereço"));
    if std::mem::take(focus) {
        field.request_focus();
    }
    let ready = !text.trim().is_empty();
    let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    let clicked = kit::footer(ui, |ui| ui.add_enabled_ui(ready, |ui| kit::primary(ui, tr!("Import", "Importar")).clicked()).inner);
    if ready && (clicked || enter) {
        actions.push(Action::ImportUrl(text.trim().to_owned()));
        *close = true;
    }
}

fn delete(ui: &mut Ui, ws: &Workspace, id: Uuid, actions: &mut Vec<Action>, close: &mut bool) {
    let Some(node) = ws.node(id) else {
        *close = true;
        return;
    };
    kit::width(ui, Size::S);
    kit::title(ui, &trf!("Delete “{}”?", "Excluir “{}”?", node.name()), close);
    let mut ids = vec![];
    node.request_ids(&mut ids);
    let text = match (node, ids.len()) {
        (Node::Folder(_), 0) => tr!("The folder has no requests.", "A pasta está sem requests.").to_owned(),
        (Node::Folder(_), 1) => tr!("The folder and the request inside it will be deleted. This cannot be undone.", "A pasta e a request dentro dela serão apagadas. Não dá para desfazer.").to_owned(),
        (Node::Folder(_), n) => trf!("The folder and the {n} requests inside it will be deleted. This cannot be undone.", "A pasta e as {n} requests dentro dela serão apagadas. Não dá para desfazer."),
        _ => tr!("This cannot be undone.", "Não dá para desfazer.").to_owned(),
    };
    ui.label(text);
    kit::footer(ui, |ui| {
        if kit::danger(ui, tr!("Delete", "Excluir")).clicked() {
            actions.push(Action::Delete(id));
            *close = true;
        }
        *close |= ui.button(tr!("Cancel", "Cancelar")).clicked();
    });
}

fn close_tabs(ui: &mut Ui, ws: &Workspace, ids: &[Uuid], actions: &mut Vec<Action>, close: &mut bool) {
    let names: Vec<_> = ids.iter().filter(|id| ws.unsaved(**id)).filter_map(|id| ws.current(*id)).map(|r| r.name.as_str()).collect();
    kit::width(ui, Size::S);
    if let [name] = names[..] {
        kit::title(ui, &trf!("Save the changes to “{name}”?", "Salvar as alterações de “{name}”?"), close);
    } else {
        kit::title(ui, &trf!("Save the changes to {} requests?", "Salvar as alterações de {} requests?", names.len()), close);
        for name in names.iter().take(6) {
            ui.label(format!("• {name}"));
        }
        if names.len() > 6 {
            ui.label(trf!("and {} more", "e mais {}", names.len() - 6));
        }
    }
    ui.label(RichText::new(tr!("If you don't save, they will be lost.", "Se não salvar, elas serão perdidas.")).color(pal(ui).muted));
    kit::footer(ui, |ui| {
        if kit::primary(ui, tr!("Save", "Salvar")).clicked() {
            actions.push(Action::SaveAndClose(ids.to_vec()));
            *close = true;
        }
        if kit::danger(ui, tr!("Don't save", "Não salvar")).clicked() {
            actions.push(Action::CloseWithoutSaving(ids.to_vec()));
            *close = true;
        }
        *close |= ui.button(tr!("Cancel", "Cancelar")).clicked();
    });
}

/// Devolve `true` ao confirmar.
fn save_as(ui: &mut Ui, ws: &Workspace, name: &mut String, parent: &mut Option<Uuid>, focus: &mut bool, close: &mut bool) -> bool {
    fn folders<'a>(items: &'a [Node], depth: usize, out: &mut Vec<(usize, &'a Folder)>) {
        for n in items {
            if let Node::Folder(f) = n {
                out.push((depth, f));
                folders(&f.items, depth + 1, out);
            }
        }
    }
    kit::width(ui, Size::S);
    kit::title(ui, tr!("Save request", "Salvar request"), close);
    let field = ui.add(
        kit::field(ui, name, tr!("Name", "Nome")),
    );
    super::widgets::named(&field, tr!("Name", "Nome"));
    let opening = std::mem::take(focus);
    if opening {
        field.request_focus();
    }
    ui.add_space(6.0);
    ui.label(tr!("Folder", "Pasta"));
    let mut list = vec![];
    folders(&ws.items, 0, &mut list);
    egui::Frame::new().fill(pal(ui).field).corner_radius(6).inner_margin(6).show(ui, |ui| {
        ScrollArea::vertical().max_height(260.0).min_scrolled_height(260.0).auto_shrink([false, true]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let top = (0, None, tr!("No folder", "Sem pasta"), icon::TRAY);
            for (depth, id, name, mark) in [top].into_iter().chain(list.iter().map(|(d, f)| (*d, Some(f.id), f.name.as_str(), icon::FOLDER))) {
                let r = kit::row(ui, *parent == id, egui::Sense::click(), name);
                kit::row_text(ui, r.rect, r.rect.left() + 4.0 + 14.0 * depth as f32, mark, pal(ui).muted, name);
                if r.clicked() {
                    *parent = id;
                }
                if opening && id.is_some() && *parent == id {
                    r.scroll_to_me(None);
                }
            }
        });
    });
    let ready = !name.trim().is_empty();
    let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    let mut ok = false;
    kit::footer(ui, |ui| {
        ok = ui.add_enabled_ui(ready, |ui| kit::primary(ui, tr!("Save", "Salvar")).clicked()).inner || (ready && enter);
        *close |= ui.button(tr!("Cancel", "Cancelar")).clicked();
    });
    *close |= ok;
    ok
}

fn generators(ui: &mut Ui, actions: &mut Vec<Action>, close: &mut bool) {
    let window = ui.ctx().content_rect().size();
    kit::width(ui, Size::L);
    kit::title(ui, tr!("Value generators", "Geradores de valores"), close);
    let p = pal(ui);
    for line in [
        tr!("They work in the URL, params, headers, auth and body. Each use generates a new value.", "Funcionam na URL, nos parâmetros, cabeçalhos, autenticação e corpo. Cada uso gera um valor novo."),
        tr!("Offsets: 30s, 15min, 12h, 7d, 2w, 3M (months), 1y. Formats: %d/%m/%Y, %H:%M, %Y-%m-%dT%H:%M:%S…", "Prazos: 30s, 15min, 12h, 7d, 2w, 3M (meses), 1y. Formatos: %d/%m/%Y, %H:%M, %Y-%m-%dT%H:%M:%S…"),
        tr!("Examples: {{$futureDate(7d)}}   {{$futureDate(1M, %d/%m/%Y)}}   {{$randomInt(1, 6)}}", "Exemplos: {{$futureDate(7d)}}   {{$futureDate(1M, %d/%m/%Y)}}   {{$randomInt(1, 6)}}"),
        tr!("From another request: {{$response(Login, $.token)}} uses its last response, and sends it first if there is none.", "De outra request: {{$response(Login, $.token)}} usa a última resposta dela, e a envia antes se não houver."),
    ] {
        ui.label(RichText::new(line).color(p.muted));
    }
    ui.add_space(6.0);
    let height = (window.y - 280.0).max(120.0);
    ScrollArea::vertical().max_height(height).min_scrolled_height(height).auto_shrink([false, true]).show(ui, |ui| {
        egui::Grid::new("geradores").num_columns(3).striped(true).spacing(vec2(16.0, 4.0)).show(ui, |ui| {
            for g in GENERATORS {
                let label = RichText::new(format!("${}{}", g.name, g.args())).monospace().color(p.known);
                if ui.add(egui::Button::new(label).frame(false) /* guideline: código clicável */).on_hover_text(tr!("Copy", "Copiar")).clicked() {
                    ui.ctx().copy_text(format!("{{{{${}}}}}", g.name));
                    actions.push(Action::Toast(trf!("{{{{${}}}}} copied", "{{{{${}}}}} copiado", g.name)));
                }
                // O exemplo fica fixo enquanto a janela está aberta.
                let sample_id = Id::new(("exemplo", g.name));
                let sample: String = ui.data(|d| d.get_temp(sample_id)).unwrap_or_else(|| {
                    let v = generate(g.name, &[]).and_then(Result::ok).unwrap_or_default();
                    ui.data_mut(|d| d.insert_temp(sample_id, v.clone()));
                    v
                });
                ui.label(g.help());
                let mut short: String = sample.chars().take(48).collect();
                if short.len() < sample.len() {
                    short.push('…');
                }
                ui.label(RichText::new(short).monospace().small().color(p.muted)).on_hover_text(sample);
                ui.end_row();
            }
        });
    });
}

/// Como outro programa inicia este.
fn program() -> String {
    let path = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    // O Linux acrescenta isto quando o arquivo foi trocado por uma versão nova.
    match path.trim_end_matches(" (deleted)") {
        "" | "/usr/bin/requester" => "requester".into(),
        p => p.into(),
    }
}

fn new_version(ui: &mut Ui, version: &str, actions: &mut Vec<Action>, close: &mut bool) {
    kit::width(ui, Size::M);
    kit::title(ui, &trf!("Version {version} is available", "A versão {version} está disponível"), close);
    ui.label(trf!("You have {}. Your requests stay as they are.", "Você tem a {}. Suas requests continuam como estão.", update::CURRENT));
    let command = update::command();
    match command {
        Some(c) => {
            ui.label(tr!("Run this in a terminal, then open Requester again:", "Rode isto em um terminal e depois abra o Requester de novo:"));
            ui.horizontal(|ui| {
                if kit::icon_button(ui, icon::COPY, tr!("Copy command", "Copiar comando")).clicked() {
                    ui.ctx().copy_text(c.to_owned());
                    actions.push(Action::Toast(tr!("Copied. Run it in a terminal", "Copiado. Rode em um terminal").into()));
                }
                ui.add(egui::Label::new(RichText::new(c).monospace()).wrap());
            });
        }
        None => drop(ui.label(tr!("Download the file for your system, close Requester, and install it over this version.", "Baixe o arquivo do seu sistema, feche o Requester e instale por cima desta versão."))),
    }
    kit::footer(ui, |ui| {
        let text = if command.is_some() { tr!("See what changed", "Ver o que mudou") } else { tr!("Download", "Baixar") };
        if kit::primary(ui, text).clicked() {
            ui.ctx().open_url(egui::OpenUrl::new_tab(update::page(version)));
            *close = true;
        }
        if ui.button(tr!("Skip this version", "Pular esta versão")).clicked() {
            actions.push(Action::SkipUpdate(version.to_owned()));
            *close = true;
        }
    });
}

fn settings(ui: &mut Ui, s: &mut Settings, actions: &mut Vec<Action>, close: &mut bool) -> bool {
    kit::width(ui, Size::M);
    kit::title(ui, tr!("Settings", "Configurações"), close);
    let before = s.clone();
    ui.horizontal(|ui| {
        // Nos dois idiomas, para quem abriu o app no idioma errado.
        ui.label(tr!("Language", "Idioma (Language)"));
        kit::combo("idioma", s.language.name(), 180.0).show_ui(ui, |ui| {
            for l in Lang::ALL {
                ui.selectable_value(&mut s.language, l, l.name());
            }
        });
    });
    ui.horizontal(|ui| {
        ui.label(tr!("Timeout without a response", "Tempo limite sem resposta"));
        ui.add(egui::DragValue::new(&mut s.timeout_secs).range(0..=86_400).suffix(" s"));
        ui.label(RichText::new(tr!("0 = no limit", "0 = sem limite")).small().color(pal(ui).muted));
    });
    ui.checkbox(&mut s.follow_redirects, tr!("Follow redirects", "Seguir redirecionamentos"));
    ui.checkbox(&mut s.verify_tls, tr!("Verify TLS certificates", "Verificar certificados TLS"));
    if !s.verify_tls {
        ui.label(RichText::new(tr!("Without verification, anyone on the network can impersonate the server.", "Sem verificação, qualquer um na rede pode se passar pelo servidor.")).small().color(pal(ui).orange));
    }
    ui.checkbox(&mut s.bare_generators, tr!("Accept generators without braces ($uuid as well as {{$uuid}})", "Aceitar geradores sem chaves ($uuid além de {{$uuid}})"));
    ui.checkbox(&mut s.run_scripts, tr!("Run pre-request and post-response scripts", "Executar scripts de antes e depois do envio"));
    ui.horizontal(|ui| {
        ui.checkbox(&mut s.store_cookies, tr!("Keep cookies between requests", "Guardar cookies entre requests"));
        if ui.button(tr!("See cookies", "Ver cookies")).clicked() {
            actions.push(Action::Cookies);
        }
    });
    ui.horizontal(|ui| {
        ui.label("Proxy");
        ui.add(
            kit::field(ui, &mut s.proxy, tr!("empty = system proxy; e.g. http://localhost:8888", "vazio = proxy do sistema; ex.: http://localhost:8888")),
        );
    });
    ui.separator();
    kit::section(ui, tr!("LLM access (MCP)", "Acesso de LLM (MCP)"));
    ui.checkbox(&mut s.mcp, tr!("Let an LLM read, create and send requests", "Deixar uma LLM ler, criar e enviar requests"));
    if s.mcp {
        ui.checkbox(&mut s.mcp_secrets, tr!("Show it secret values too", "Mostrar a ela também os valores secretos"));
        let note = if s.mcp_secrets {
            RichText::new(tr!("Your tokens and passwords will go to the LLM's provider.", "Seus tokens e senhas irão para o provedor da LLM.")).color(pal(ui).orange)
        } else {
            RichText::new(tr!("It can send requests that use your tokens, but sees [hidden] in their place.", "Ela pode enviar requests que usam seus tokens, mas vê [hidden] no lugar deles.")).color(pal(ui).muted)
        };
        ui.label(note.small());
        let program = program();
        ui.horizontal(|ui| {
            ui.label(tr!("To connect:", "Para conectar:"));
            let word = if cfg!(windows) { format!("\"{program}\"") } else if program.contains([' ', '\'', '"']) { format!("'{}'", program.replace('\'', "'\\''")) } else { program.clone() };
            let command = format!("claude mcp add --scope user requester -- {word} mcp");
            if ui.button(tr!("Copy Claude Code command", "Copiar comando do Claude Code")).on_hover_text(&command).clicked() {
                ui.ctx().copy_text(command);
                actions.push(Action::Toast(tr!("Copied. Run it in a terminal", "Copiado. Rode em um terminal").into()));
            }
            let config = serde_json::json!({"mcpServers": {"requester": {"command": program, "args": ["mcp"]}}});
            let config = serde_json::to_string_pretty(&config).unwrap_or_default();
            if ui.button(tr!("Copy JSON", "Copiar JSON")).on_hover_text(trf!("For other apps, such as Cursor\n{config}", "Para outros apps, como o Cursor\n{config}")).clicked() {
                ui.ctx().copy_text(config);
                actions.push(Action::Toast(tr!("Copied. Paste it in the app's MCP settings", "Copiado. Cole nas configurações de MCP do app").into()));
            }
        });
    }
    ui.separator();
    ui.horizontal(|ui| {
        ui.checkbox(&mut s.check_updates, tr!("Tell me about new versions", "Avisar sobre versões novas"));
        if ui.button(tr!("Check now", "Procurar agora")).clicked() {
            actions.push(Action::CheckUpdate);
        }
        ui.label(RichText::new(format!("Requester {}", update::CURRENT)).small().color(pal(ui).muted));
    });
    if s.check_updates {
        kit::help(ui, tr!("Asks GitHub once a day. None of your data is sent.", "Pergunta ao GitHub uma vez por dia. Nenhum dado seu é enviado."));
    }
    ui.separator();
    let path = crate::storage::default_dir();
    ui.label(RichText::new(trf!("Your data stays only on this computer, unencrypted, in {}", "Seus dados ficam só neste computador, sem criptografia, em {}", path.display())).small().color(pal(ui).muted));
    before != *s
}
