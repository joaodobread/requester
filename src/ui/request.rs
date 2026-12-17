use super::kit::{self, icon, icon_button};
use super::call::Call;
use super::highlight::{Syntax, check_json, format_json};
use super::widgets::{VarEdit, eye_button, kv_table, named, notes, pal};
use super::{Action, PickTarget, graphql, proto};
use crate::answers::{Answer, CALL};
use crate::checks::{self, Check, Kind, Op};
use crate::curl;
use crate::model::*;
use crate::urlparts;
use crate::vars::Scope;
use egui::{Event, Id, Key, RichText, TextEdit, Ui, vec2};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Params,
    Headers,
    Auth,
    Body,
    Scripts,
    Tests,
    Docs,
    Preview,
}

const METHODS: [&str; 7] = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];

/// O que a tela mostra e que não está na própria request.
pub struct Inherited {
    pub unsaved: bool,
    pub auth: String,
    pub scripts: Option<String>,
    /// Última resposta, de onde saem sugestões de testes.
    pub answer: Option<std::sync::Arc<Answer>>,
}

pub fn inherited(ws: &Workspace, req: &Request) -> Inherited {
    let folders: Vec<_> =
        ws.ancestors(req.id).into_iter().filter(|f| f.scripts.count() > 0).map(|f| f.name.as_str()).collect();
    let scripts = if !ws.settings.run_scripts {
        Some(tr!("Scripts are turned off in the settings.", "Os scripts estão desligados nas configurações.").to_owned())
    } else if folders.is_empty() {
        None
    } else {
        let names = folders.join(", ");
        Some(trf!("Scripts from these folders run first: {names}", "Antes rodam os scripts destas pastas: {names}"))
    };
    Inherited { unsaved: ws.drafts.contains_key(&req.id), auth: auth_origin(ws, req), scripts, answer: ws.answers.get(&(req.id, ws.active_env)).cloned() }
}

/// De onde vem a autenticação quando a request herda.
fn auth_origin(ws: &Workspace, req: &Request) -> String {
    let source = ws.ancestors(req.id).into_iter().rev().find(|f| f.auth.kind != AuthKind::Inherit);
    match source {
        Some(f) => trf!("Inherited from folder “{}”: {}", "Herdando da pasta “{}”: {}", f.name, kind_label(f.auth.kind)),
        None => tr!("No parent folder sets authentication, so nothing will be sent.", "Nenhuma pasta acima define autenticação, então nada será enviado.").into(),
    }
}

fn kind_label(kind: AuthKind) -> &'static str {
    match kind {
        AuthKind::Inherit => tr!("Inherit from folder", "Herdar da pasta"),
        AuthKind::None => tr!("None", "Nenhuma"),
        AuthKind::Basic => "Basic",
        AuthKind::Bearer => "Bearer token",
        AuthKind::ApiKey => "API key",
    }
}

pub fn show(
    ui: &mut Ui,
    req: &mut Request,
    scope: &Scope,
    tab: &mut Tab,
    busy: bool,
    inherited: &Inherited,
    preview: Option<(&Result<Call, String>, Option<&str>)>,
    gql: &mut graphql::State,
    grpc: &mut proto::State,
    actions: &mut Vec<Action>,
) -> bool {
    let id = Id::new(("request", req.id));
    let ws = req.protocol == Protocol::WebSocket;
    let is_grpc = req.protocol == Protocol::Grpc;
    let mut changed = false;

    ui.horizontal(|ui| {
        let name = TextEdit::singleline(&mut req.name) // guideline: o nome é um título editável
            .frame(false) // guideline: idem
            .font(egui::TextStyle::Heading)
            .hint_text(tr!("Request name", "Nome da request"))
            .desired_width(ui.available_width() - 220.0);
        changed |= ui.add(name).changed();
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.add_enabled_ui(inherited.unsaved, |ui| kit::action(ui, icon::FLOPPY_DISK, tr!("Save", "Salvar"))).inner.on_hover_text(keys!("S")).clicked() {
                actions.push(Action::Save(req.id));
            }
            let copy = if is_grpc { tr!("Copy grpcurl", "Copiar grpcurl") } else { tr!("Copy cURL", "Copiar cURL") };
            if !ws && kit::action(ui, icon::COPY, copy).on_hover_text(tr!("With the variables already resolved", "Com as variáveis já resolvidas")).clicked() {
                actions.push(Action::CopyCurl(req.id));
            }
        });
    });

    changed |= address_bar(ui, id, req, scope, busy, actions);
    ui.add_space(4.0);

    if ws && matches!(tab, Tab::Body | Tab::Tests | Tab::Preview) {
        *tab = Tab::Params;
    }
    if is_grpc && *tab == Tab::Params {
        *tab = Tab::Body;
    }
    let count = |list: &[KeyValue]| list.iter().filter(|p| p.enabled && !p.is_blank()).count();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(0.0, 2.0);
        let named = urlparts::path_param_names(&req.url).len();
        if is_grpc {
            kit::tab_value(ui, tab, Tab::Body, tr!("Message", "Mensagem"), "");
        } else {
            kit::tab_value(ui, tab, Tab::Params, tr!("Params", "Parâmetros"), &kit::count(count(&req.params) + named));
        }
        let headers = if is_grpc { tr!("Metadata", "Metadados") } else { tr!("Headers", "Cabeçalhos") };
        kit::tab_value(ui, tab, Tab::Headers, headers, &kit::count(count(&req.headers)));
        let auth = match req.auth.kind {
            AuthKind::Inherit | AuthKind::None => "",
            k => kind_label(k),
        };
        kit::tab_value(ui, tab, Tab::Auth, tr!("Auth", "Autenticação"), auth);
        if !ws && !is_grpc {
            let mode = if req.body.mode == BodyMode::None { "" } else { req.body.mode.label() };
            kit::tab_value(ui, tab, Tab::Body, tr!("Body", "Corpo"), mode);
        }
        kit::tab_value(ui, tab, Tab::Scripts, "Scripts", &kit::count(req.scripts.count()));
        if !ws {
            kit::tab_value(ui, tab, Tab::Tests, tr!("Tests", "Testes"), &kit::count(req.checks.iter().filter(|c| c.enabled).count()));
        }
        kit::tab_value(ui, tab, Tab::Docs, tr!("Notes", "Notas"), "");
        if !ws {
            kit::tab_value(ui, tab, Tab::Preview, tr!("Preview", "Prévia"), "").on_hover_text(tr!("The whole call, with the values in place of the variables", "A chamada completa, com os valores no lugar das variáveis"));
        }
    });
    kit::line(ui);

    if *tab == Tab::Body && is_grpc {
        return changed | proto::show(ui, id, req, scope, grpc, actions);
    }
    if *tab == Tab::Body && req.body.mode == BodyMode::GraphQl {
        // O explorador e o editor têm cada um a própria rolagem.
        return changed | body(ui, id, req, scope, gql, grpc, actions);
    }
    // Identidade por aba: cada uma mantém a própria rolagem.
    egui::ScrollArea::vertical().id_salt((id, *tab as u8)).auto_shrink([false, false]).show(ui, |ui| match tab {
        Tab::Params => changed |= params(ui, id, req, scope),
        Tab::Headers => {
            changed |= kv_table(ui, id.with("headers"), &mut req.headers, scope, (tr!("Header", "Cabeçalho"), tr!("Value", "Valor")));
        }
        Tab::Auth => {
            changed |= auth_editor(ui, id.with("auth"), &mut req.auth, scope);
            if req.auth.kind == AuthKind::Inherit {
                ui.label(RichText::new(&inherited.auth).color(pal(ui).muted));
            }
        }
        Tab::Body => changed |= body(ui, id, req, scope, gql, grpc, actions),
        Tab::Scripts => {
            if let Some(note) = &inherited.scripts {
                ui.label(RichText::new(note).small().color(pal(ui).muted));
            }
            changed |= scripts_editor(ui, id.with("scripts"), &mut req.scripts, !ws, scope);
        }
        Tab::Tests => changed |= checks_editor(ui, id.with("checks"), &mut req.checks, is_grpc, inherited.answer.as_deref(), scope),
        Tab::Preview => {
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr!("What will be sent. Nothing goes out until you send it.", "O que será enviado. Nada sai até você enviar.")).small().color(pal(ui).muted));
                if ui.button(tr!("New values", "Novos valores")).on_hover_text(tr!("Generate dates, ids and random values again", "Gerar de novo datas, ids e valores aleatórios")).clicked() {
                    actions.push(Action::RefreshPreview);
                }
            });
            if let Some((call, problem)) = preview {
                if let Some(text) = problem.or(call.as_ref().err().map(String::as_str)) {
                    ui.label(RichText::new(text).color(pal(ui).orange));
                }
                if let Ok(call) = call {
                    call.show(ui);
                }
                super::select::follow(ui);
            }
        }
        Tab::Docs => {
            let tip = tr!("Notes about this request", "Anotações sobre esta request");
            changed |= notes(ui, Id::new("notas"), &mut req.description, None, tip);
        }
    });
    changed
}

fn checks_editor(ui: &mut Ui, id: Id, list: &mut Vec<Check>, grpc: bool, answer: Option<&Answer>, scope: &Scope) -> bool {
    let p = pal(ui);
    let mut changed = false;
    let mut remove = None;
    ui.label(RichText::new(tr!("What the response must have. Checked on every send and in test suites.", "O que a resposta precisa ter. Conferido a cada envio e nas suítes de testes.")).small().color(p.muted));
    for (i, c) in list.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            changed |= ui.checkbox(&mut c.enabled, "").on_hover_text(tr!("Use this line", "Usar esta linha")).changed();
            if !c.enabled {
                ui.set_opacity(0.5);
            }
            let kind = c.kind();
            let combo = kit::combo(id.with((i, "alvo")), kind.label(), 130.0).show_ui(ui, |ui| {
                for k in Kind::ALL {
                    if kit::choice(ui, k == kind, k.label()).clicked() && k != kind {
                        c.key = if k == Kind::Json { "$.".into() } else { k.start().into() };
                        changed = true;
                    }
                }
            });
            named(&combo.response, &trf!("What to check {}", "O que verificar {}", i + 1));
            let free = (ui.available_width() - 210.0).max(160.0);
            let prefix = match kind {
                Kind::Json => Some(("$.user.id", "")),
                Kind::Header => Some(("Content-Type", Kind::Header.start())),
                _ => None,
            };
            if let Some((example, prefix)) = prefix {
                let mut name = c.key[prefix.len()..].to_owned();
                let field = kit::field(ui, &mut name, example).font(egui::TextStyle::Monospace).desired_width(free * 0.45);
                let r = ui.add(field);
                named(&r, &trf!("Field {}", "Campo {}", i + 1));
                if r.changed() {
                    // O `$` mantém a linha sendo um campo do JSON enquanto a pessoa digita.
                    let dollar = if kind == Kind::Json && !name.starts_with('$') { if name.starts_with(['.', '[']) { "$" } else { "$." } } else { "" };
                    c.key = format!("{prefix}{dollar}{name}");
                    changed = true;
                }
            }
            let combo = kit::combo(id.with((i, "op")), c.op.label(), 140.0).show_ui(ui, |ui| {
                for op in Op::ALL {
                    changed |= ui.selectable_value(&mut c.op, op, op.label()).changed();
                }
            });
            named(&combo.response, &trf!("Comparison {}", "Comparação {}", i + 1));
            let rest = ui.available_width() - 52.0;
            if c.op.has_value() {
                let example = match kind {
                    Kind::Status if grpc => tr!("0 is OK", "0 é OK"),
                    Kind::Status => tr!("200 or 2xx", "200 ou 2xx"),
                    Kind::Time => "500",
                    _ => tr!("Value", "Valor"),
                };
                changed |= VarEdit::line(&mut c.value, scope, id.with((i, "v")), example).width(rest).label(&trf!("Expected {}", "Esperado {}", i + 1)).show(ui).changed();
            }
            if icon_button(ui, icon::X, tr!("Remove line", "Remover linha")).clicked() {
                remove = Some(i);
            }
        });
        if let Err(e) = c.valid().as_ref().map_err(|e| e.as_str()).map(|_| ()).or_else(|e| if c.key == "$." || c.key == "header." { Ok(()) } else { Err(e) }) {
            ui.label(RichText::new(e).small().color(p.red));
        }
    }
    if let Some(i) = remove {
        list.remove(i);
        changed = true;
    }
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        if kit::action(ui, icon::PLUS, tr!("Add test", "Adicionar teste")).clicked() {
            list.push(match list.iter().any(|c| c.key == "status") {
                false => Check::new("status", Op::Equals, if grpc { "0" } else { "200" }),
                true => Check::new("$.", Op::Exists, ""),
            });
            changed = true;
        }
        match answer {
            None => {
                ui.label(RichText::new(tr!("Send the request once to pick from its response.", "Envie a request uma vez para escolher a partir da resposta.")).small().color(p.muted));
            }
            Some(a) => {
                ui.menu_button(tr!("From the response", "A partir da resposta"), |ui| {
                    ui.set_min_width(340.0);
                    egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                        for c in checks::suggestions(a).into_iter().filter(|c| !list.iter().any(|o| o.key == c.key)).collect::<Vec<_>>() {
                            let mut text = c.label(&c.value);
                            if text.chars().count() > 70 {
                                text = text.chars().take(70).chain(['…']).collect();
                            }
                            if ui.button(text).clicked() {
                                list.push(c);
                                changed = true;
                            }
                        }
                    });
                });
            }
        }
    });
    changed
}

/// `(inglês, português, depois da resposta, código)`
const SNIPPETS: &[(&str, &str, bool, &str)] = &[
    ("Set a variable", "Definir uma variável", false, "pm.environment.set(\"name\", \"value\");\n"),
    (
        "Get a token before sending",
        "Buscar um token antes de enviar",
        false,
        "const login = await pm.sendRequest({\n  url: \"{{baseUrl}}/login\",\n  method: \"POST\",\n  header: { \"Content-Type\": \"application/json\" },\n  body: { mode: \"raw\", raw: { user: \"me\", password: \"{{password}}\" } },\n});\npm.environment.set(\"token\", login.json().token);\n",
    ),
    (
        "Sign with HMAC SHA-256",
        "Assinar com HMAC SHA-256",
        false,
        "const body = pm.variables.replaceIn(pm.request.body.toString());\nconst signature = CryptoJS.HmacSHA256(body, pm.environment.get(\"secret\")).toString();\npm.request.headers.upsert({ key: \"X-Signature\", value: signature });\n",
    ),
    ("Set a header", "Definir um cabeçalho", false, "pm.request.headers.upsert({ key: \"X-Name\", value: \"value\" });\n"),
    (
        "Save a value from the response",
        "Guardar um valor da resposta",
        true,
        "pm.environment.set(\"token\", pm.response.json().token);\n",
    ),
    (
        "Test: status is 200",
        "Teste: status é 200",
        true,
        "pm.test(\"Status is 200\", () => {\n  pm.response.to.have.status(200);\n});\n",
    ),
    (
        "Test: value in the JSON",
        "Teste: valor no JSON",
        true,
        "pm.test(\"Has an id\", () => {\n  pm.expect(pm.response.json()).to.have.property(\"id\");\n});\n",
    ),
    (
        "Test: response time",
        "Teste: tempo de resposta",
        true,
        "pm.test(\"Answers in under 500 ms\", () => {\n  pm.expect(pm.response.responseTime).to.be.below(500);\n});\n",
    ),
];

/// Editor dos dois scripts. Um WebSocket só tem o de antes.
pub fn scripts_editor(ui: &mut Ui, id: Id, scripts: &mut Scripts, has_post: bool, scope: &Scope) -> bool {
    let p = pal(ui);
    let mut after: bool = ui.data(|d| d.get_temp(id)).unwrap_or(false) && has_post;
    let mut changed = false;
    ui.horizontal(|ui| {
        let mark = |code: &str| if code.trim().is_empty() { "" } else { "•" };
        kit::tab_value(ui, &mut after, false, tr!("Pre-request", "Antes do envio"), mark(&scripts.pre));
        if has_post {
            kit::tab_value(ui, &mut after, true, tr!("Post-response", "Depois da resposta"), mark(&scripts.post));
        }
        ui.menu_button(tr!("Snippets", "Exemplos"), |ui| {
            for (en, pt, _, code) in SNIPPETS.iter().filter(|s| s.2 == after) {
                if ui.button(tr!(*en, *pt)).clicked() {
                    let text = if after { &mut scripts.post } else { &mut scripts.pre };
                    if !text.is_empty() && !text.ends_with('\n') {
                        text.push('\n');
                    }
                    text.push_str(code);
                    changed = true;
                }
            }
        });
        let tip = if after {
            tr!("JavaScript, runs when the response arrives", "JavaScript, roda quando a resposta chega")
        } else {
            tr!("JavaScript, runs before sending", "JavaScript, roda antes do envio")
        };
        ui.label(RichText::new(tip).small().color(p.muted));
    });
    ui.data_mut(|d| d.insert_temp(id, after));
    let (text, label) = if after {
        (&mut scripts.post, tr!("Post-response script", "Script depois da resposta"))
    } else {
        (&mut scripts.pre, tr!("Pre-request script", "Script antes do envio"))
    };
    let rows = ((ui.available_height() - 20.0) / 16.0).clamp(6.0, 60.0) as usize;
    changed | VarEdit::code(text, scope, id.with(after), Syntax::Js, rows).label(label).show(ui).changed()
}

fn address_bar(ui: &mut Ui, id: Id, req: &mut Request, scope: &Scope, busy: bool, actions: &mut Vec<Action>) -> bool {
    let p = pal(ui);
    let mut changed = false;
    let url_id = id.with("url");
    let mut pasted = None;
    if ui.memory(|m| m.has_focus(url_id)) {
        // Antes de o campo trocar as quebras de linha por espaços.
        ui.input_mut(|i| {
            i.events.retain(|e| match e {
                Event::Paste(t) if curl::looks_like_curl(t) => {
                    pasted = Some(t.clone());
                    false
                }
                _ => true,
            });
        });
    }
    if let Some(text) = pasted {
        actions.push(Action::ReplaceFromCurl(req.id, text));
    }

    ui.horizontal(|ui| {
        let ws = req.protocol == Protocol::WebSocket;
        let is_grpc = req.protocol == Protocol::Grpc;
        let (label, color) = match req.protocol {
            Protocol::WebSocket => ("WebSocket".to_owned(), p.purple),
            Protocol::Grpc => ("gRPC".to_owned(), p.purple),
            Protocol::Http => (req.method.clone(), p.method(&req.method)),
        };
        kit::combo(id.with("metodo"), RichText::new(label).strong().color(color), 104.0)
            .show_ui(ui, |ui| {
                for m in METHODS {
                    let on = !ws && !is_grpc && req.method == m;
                    if kit::choice(ui, on, RichText::new(m).color(p.method(m))).clicked() {
                        req.method = m.into();
                        req.protocol = Protocol::Http;
                        changed = true;
                    }
                }
                if kit::choice(ui, ws, RichText::new("WebSocket").color(p.purple)).clicked() {
                    req.protocol = Protocol::WebSocket;
                    changed = true;
                }
                if kit::choice(ui, is_grpc, RichText::new("gRPC").color(p.purple)).clicked() {
                    req.protocol = Protocol::Grpc;
                    changed = true;
                }
                ui.separator();
                ui.label(RichText::new(tr!("Other method", "Outro método")).small().color(p.muted));
                let mut custom = req.method.clone();
                if ui.add(kit::field(ui, &mut custom, "").desired_width(90.0)).changed() {
                    req.method = custom.trim().to_uppercase();
                    req.protocol = Protocol::Http;
                    changed = true;
                }
            });

        let example = if is_grpc { "localhost:50051" } else if ws { tr!("wss://example.com/socket", "wss://exemplo.com/socket") } else { tr!("https://api.example.com/users/:id  or paste a cURL", "https://api.exemplo.com/users/:id  ou cole um cURL") };
        let width = ui.available_width() - 122.0;
        let url = VarEdit::line(&mut req.url, scope, url_id, example).syntax(Syntax::Url).width(width).label("URL").show(ui);
        if url.changed() {
            changed = true;
            let lower = req.url.trim_start().to_lowercase();
            if lower.starts_with("ws://") || lower.starts_with("wss://") {
                req.protocol = Protocol::WebSocket;
            } else if lower.starts_with("grpc://") || lower.starts_with("grpcs://") {
                req.protocol = Protocol::Grpc;
            }
            urlparts::params_from_url(req);
            urlparts::sync_path_params(req);
        }
        if url.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) && !busy {
            actions.push(Action::Send(req.id));
        }
        if busy {
            let text = if ws { tr!("Disconnect", "Desconectar") } else { tr!("Cancel", "Cancelar") };
            if ui.add(egui::Button::new(text).min_size(vec2(96.0, kit::CONTROL))).clicked() {
                actions.push(Action::Cancel(req.id));
            }
        } else if kit::primary(ui, if ws { tr!("Connect", "Conectar") } else { tr!("Send", "Enviar") }).on_hover_text(keys!("Enter")).clicked() {
            actions.push(Action::Send(req.id));
        }
    });
    changed
}

fn params(ui: &mut Ui, id: Id, req: &mut Request, scope: &Scope) -> bool {
    let p = pal(ui);
    let mut changed = false;
    let names = urlparts::path_param_names(&req.url);
    if names.is_empty() {
        ui.label(RichText::new(tr!("Tip: write /:name in the URL to create a named parameter.", "Dica: escreva /:nome na URL para criar um parâmetro nomeado.")).small().color(p.muted));
    } else {
        kit::section(ui, tr!("Named parameters", "Parâmetros nomeados"));
        for name in &names {
            let Some(row) = req.path_params.iter_mut().find(|r| &r.key == name) else { continue };
            ui.horizontal(|ui| {
                let label = ui.label(RichText::new(format!(":{name}")).monospace().color(p.orange));
                ui.add_space((150.0 - label.rect.width()).max(0.0));
                changed |= VarEdit::line(&mut row.value, scope, id.with(("caminho", name)), tr!("Value", "Valor"))
                    .label(name)
                    .width(ui.available_width() - 52.0)
                    .show(ui)
                    .changed();
            });
        }
        ui.add_space(8.0);
    }
    kit::section(ui, "Query");
    if kv_table(ui, id.with("query"), &mut req.params, scope, (tr!("Parameter", "Parâmetro"), tr!("Value", "Valor"))) {
        urlparts::url_from_params(req);
        changed = true;
    }
    changed
}

fn secret(ui: &mut Ui, id: Id, text: &mut String, scope: &Scope, label: &str) -> bool {
    let mut visible: bool = ui.data(|d| d.get_temp(id)).unwrap_or(false);
    let mut changed = false;
    ui.horizontal(|ui| {
        let width = ui.available_width() - 52.0;
        // Uma referência a variável não é segredo: melhor poder lê-la, e já durante a digitação.
        let typing = !text.is_empty() && (CALL.starts_with(text.as_str()) || text == "{");
        let reference = typing || text.contains("{{") || text.contains(CALL);
        if visible || text.is_empty() || reference {
            changed = VarEdit::line(text, scope, id.with("campo"), "").label(label).width(width).show(ui).changed();
        } else {
            let field = kit::field(ui, text, "").id(id.with("campo")).password(true).desired_width(width);
            changed = ui.add(field).changed();
        }
        if !reference && eye_button(ui, visible).clicked() {
            visible = !visible;
            ui.data_mut(|d| d.insert_temp(id, visible));
        }
    });
    changed
}

pub fn auth_editor(ui: &mut Ui, id: Id, auth: &mut Auth, scope: &Scope) -> bool {
    let before = auth.kind;
    kit::combo(id, kind_label(auth.kind), 180.0).show_ui(ui, |ui| {
        for k in [AuthKind::Inherit, AuthKind::None, AuthKind::Bearer, AuthKind::Basic, AuthKind::ApiKey] {
            ui.selectable_value(&mut auth.kind, k, kind_label(k));
        }
    });
    let mut changed = before != auth.kind;
    ui.add_space(4.0);
    let mut text = |ui: &mut Ui, label: &str, value: &mut String| {
        ui.label(label);
        let width = ui.available_width() - 52.0;
        changed |= VarEdit::line(value, scope, id.with(label), "").label(label).width(width).show(ui).changed();
    };
    match auth.kind {
        AuthKind::Inherit | AuthKind::None => {}
        AuthKind::Bearer => {
            ui.label("Token");
            changed |= secret(ui, id.with("token"), &mut auth.token, scope, "Token");
        }
        AuthKind::Basic => {
            text(ui, tr!("Username", "Usuário"), &mut auth.username);
            ui.label(tr!("Password", "Senha"));
            changed |= secret(ui, id.with("senha"), &mut auth.password, scope, tr!("Password", "Senha"));
        }
        AuthKind::ApiKey => {
            text(ui, tr!("Key name", "Nome da chave"), &mut auth.key);
            ui.label(tr!("Value", "Valor"));
            changed |= secret(ui, id.with("valor"), &mut auth.value, scope, tr!("Key value", "Valor da chave"));
            ui.horizontal(|ui| {
                ui.label(tr!("Send in", "Enviar em"));
                changed |= ui.radio_value(&mut auth.in_query, false, tr!("header", "cabeçalho")).changed();
                changed |= ui.radio_value(&mut auth.in_query, true, "query").changed();
            });
        }
    }
    changed
}

fn body(ui: &mut Ui, id: Id, req: &mut Request, scope: &Scope, gql: &mut graphql::State, grpc: &mut proto::State, actions: &mut Vec<Action>) -> bool {
    let p = pal(ui);
    let b = &mut req.body;
    let before = b.mode;
    let mut changed = false;
    ui.horizontal(|ui| {
        kit::combo(id.with("modo"), b.mode.label(), 170.0).show_ui(
            ui,
            |ui| {
                for m in BodyMode::ALL {
                    ui.selectable_value(&mut b.mode, m, m.label());
                }
            },
        );
        if b.mode == BodyMode::GraphQl {
            changed |= graphql::toolbar(ui, b, gql);
        }
        if b.mode == BodyMode::Json {
            match check_json(&b.text, scope.bare) {
                _ if b.text.trim().is_empty() => {}
                Ok(()) => {
                    if ui.button(tr!("Format", "Formatar")).clicked() {
                        b.text = format_json(&b.text);
                        changed = true;
                    }
                }
                Err(e) => {
                    ui.label(RichText::new(trf!("Invalid JSON: {e}", "JSON inválido: {e}")).small().color(p.orange));
                }
            }
        }
    });
    if before != b.mode {
        changed = true;
        if matches!(b.mode, BodyMode::GraphQl | BodyMode::Protobuf) && req.method == "GET" {
            req.method = "POST".into();
        }
    }
    ui.add_space(2.0);
    match b.mode {
        BodyMode::None => {
            kit::empty(ui, icon::FILE_DASHED, "", tr!("This request has no body.", "Esta request não envia corpo."));
        }
        BodyMode::Json | BodyMode::Xml | BodyMode::Text => {
            let syntax = match b.mode {
                BodyMode::Json => Syntax::Json,
                BodyMode::Xml => Syntax::Xml,
                _ => Syntax::Plain,
            };
            let rows = ((ui.available_height() - 20.0) / 16.0).max(6.0) as usize;
            changed |= VarEdit::code(&mut b.text, scope, id.with("texto"), syntax, rows).show(ui).changed();
        }
        BodyMode::Form => changed |= kv_table(ui, id.with("form"), &mut b.form, scope, (tr!("Field", "Campo"), tr!("Value", "Valor"))),
        BodyMode::Multipart => changed |= multipart(ui, id.with("multipart"), req.id, &mut b.multipart, scope, actions),
        BodyMode::Protobuf => changed |= proto::body(ui, id, req, scope, grpc, actions),
        BodyMode::GraphQl => changed |= graphql::show(ui, id, req, scope, gql, actions),
        BodyMode::Binary => {
            ui.horizontal(|ui| {
                let width = ui.available_width() - 130.0;
                changed |=
                    VarEdit::line(&mut b.file, scope, id.with("arquivo"), tr!("File path", "Caminho do arquivo")).width(width).show(ui).changed();
                if ui.button(tr!("Choose…", "Escolher…")).clicked() {
                    actions.push(Action::PickFile(PickTarget::Body(req.id)));
                }
            });
        }
    }
    changed
}

fn multipart(
    ui: &mut Ui,
    id: Id,
    request: uuid::Uuid,
    parts: &mut Vec<Part>,
    scope: &Scope,
    actions: &mut Vec<Action>,
) -> bool {
    let mut changed = false;
    let mut remove = None;
    let mut blank = Part::default();
    let count = parts.len();
    for i in 0..=count {
        let is_blank = i == count;
        let part = if is_blank { &mut blank } else { &mut parts[i] };
        ui.horizontal(|ui| {
            ui.scope(|ui| {
                if is_blank {
                    ui.set_invisible();
                }
                changed |= ui.checkbox(&mut part.enabled, "").changed();
            });
            let total = ui.available_width();
            changed |= VarEdit::line(&mut part.key, scope, id.with((i, "k")), tr!("Field", "Campo")).width(total * 0.24).show(ui).changed();
            kit::combo(id.with((i, "tipo")), if part.is_file { tr!("File", "Arquivo") } else { tr!("Text", "Texto") }, 84.0)
                .show_ui(ui, |ui| {
                    changed |= ui.selectable_value(&mut part.is_file, false, tr!("Text", "Texto")).changed();
                    changed |= ui.selectable_value(&mut part.is_file, true, tr!("File", "Arquivo")).changed();
                });
            let extra = if part.is_file && !is_blank { 48.0 } else { 0.0 };
            let width = (ui.available_width() - 200.0 - extra).max(60.0);
            let example = if part.is_file { tr!("File path", "Caminho do arquivo") } else { tr!("Value", "Valor") };
            changed |= VarEdit::line(&mut part.value, scope, id.with((i, "v")), example).width(width).show(ui).changed();
            if part.is_file && !is_blank && icon_button(ui, icon::FOLDER_OPEN, tr!("Choose file", "Escolher arquivo")).clicked() {
                actions.push(Action::PickFile(PickTarget::Part(request, i)));
            }
            let width = (ui.available_width() - 52.0).max(40.0);
            changed |= VarEdit::line(&mut part.content_type, scope, id.with((i, "c")), "Content-Type")
                .width(width)
                .show(ui)
                .changed();
            if !is_blank && icon_button(ui, icon::X, tr!("Remove field", "Remover campo")).clicked() {
                remove = Some(i);
            }
        });
    }
    if blank != Part::default() {
        parts.push(blank);
    }
    if let Some(i) = remove {
        parts.remove(i);
        changed = true;
    }
    changed
}
