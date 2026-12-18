//! Dirige a interface de verdade, sem janela. Com REQUESTER_SHOTS=dir, grava imagens.

mod support;

use egui::accesskit::Role;
use egui::{Event, Key, Modifiers};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use requester::model::*;
use requester::ui::App;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::time::Duration;

fn server() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let mut s = s.unwrap();
            s.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
            let (mut all, mut buf) = (vec![], [0; 4096]);
            while let Ok(n) = s.read(&mut buf) {
                if n == 0 {
                    break;
                }
                all.extend(&buf[..n]);
            }
            let text = String::from_utf8_lossy(&all).into_owned();
            let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
            let mut lines = head.lines();
            let first = lines.next().unwrap_or_default();
            let headers: serde_json::Map<_, _> =
                lines.filter_map(|l| l.split_once(": ")).map(|(k, v)| (k.to_owned(), v.into())).collect();
            let reply = serde_json::json!({"linha": first, "cabecalhos": headers, "corpo": body, "ok": true, "itens": [1, 2.5, null]}).to_string();
            let _ = write!(
                s,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                reply.len()
            );
        }
    });
    port
}

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn start(ws: Option<Workspace>) -> (Harness<'static, App>, Dir) {
    let dir = Dir(std::env::temp_dir().join(format!("requester-ui-{}", uuid::Uuid::new_v4())));
    std::fs::create_dir_all(&dir.0).unwrap();
    if let Some(ws) = ws {
        std::fs::write(dir.0.join("workspace.json"), serde_json::to_vec(&ws).unwrap()).unwrap();
    }
    let app = App::new(&dir.0).unwrap();
    let mut h = Harness::builder().with_size([1240.0, 800.0]).with_step_dt(1.0 / 60.0).build_state(|ctx, app: &mut App| app.ui(ctx), app);
    h.run_steps(4);
    (h, dir)
}

fn shot(h: &mut Harness<App>, name: &str) {
    if let Ok(dir) = std::env::var("REQUESTER_SHOTS") {
        h.run_steps(3);
        // O carregador do Vulkan cai se vários testes o iniciarem ao mesmo tempo.
        static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _one = ONE.lock();
        h.render().unwrap().save(format!("{dir}/{name}.png")).unwrap();
    }
}

fn wait(h: &mut Harness<App>, what: &str, ok: impl Fn(&Harness<App>) -> bool) {
    for _ in 0..200 {
        h.step();
        if ok(h) {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("não aconteceu: {what}");
}

fn click(h: &mut Harness<App>, label: &str) {
    // Botões e abas primeiro: o mesmo texto pode existir como rótulo.
    let button = h.get_all_by_label(label).find(|n| n.accesskit_node().role() == Role::Button);
    match button {
        Some(b) => b.click(),
        None => h.get_by_label(label).click(),
    }
    h.run_steps(4);
}

fn active(h: &Harness<App>) -> Request {
    h.state().ws.current(h.state().ws.active_tab.unwrap()).unwrap().clone()
}

fn sample(port: u16) -> Workspace {
    let get = Request {
        name: "Buscar usuário".into(),
        url: "{{baseUrl}}/users/:id?expandir=perfil&desde=$pastDate(30d)".into(),
        path_params: vec![KeyValue::new("id", "{{userId}}")],
        params: vec![
            KeyValue::new("expandir", "perfil"),
            KeyValue::new("desde", "$pastDate(30d)"),
            KeyValue { enabled: false, ..KeyValue::new("debug", "true") },
        ],
        headers: vec![KeyValue::new("X-Request-Id", "{{$uuid}}")],
        ..Default::default()
    };
    let id = get.id;
    let post = Request {
        name: "Criar pedido".into(),
        method: "POST".into(),
        url: "{{baseUrl}}/pedidos".into(),
        body: Body {
            mode: BodyMode::Json,
            text: "{\n  \"id\": \"{{$uuid}}\",\n  \"cliente\": {{userId}},\n  \"entrega\": \"$futureDate(7d)\",\n  \"cpf\": \"{{$randomCPF}}\",\n  \"cupom\": \"{{cupom}}\",\n  \"ativo\": true\n}".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    let wsr = Request { name: "Eventos".into(), protocol: Protocol::WebSocket, url: "wss://h/ws".into(), ..Default::default() };
    let gql = Request {
        name: "Catálogo".into(),
        method: "POST".into(),
        body: Body {
            mode: BodyMode::GraphQl,
            graphql_query: "query Lista($n: Int!) {\n  produtos(primeiros: $n) { id nome }\n}".into(),
            graphql_variables: "{\"n\": 10}".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    let del = Request { name: "Remover usuário".into(), method: "DELETE".into(), ..Default::default() };
    let node = |r: &Request| Node::Request(Box::new(r.clone()));
    let users = Folder { name: "Usuários".into(), items: vec![node(&get), node(&del)], ..Default::default() };
    let orders = Folder { name: "Pedidos".into(), items: vec![node(&post), node(&gql)], ..Default::default() };
    let api = Folder {
        name: "API Loja".into(),
        auth: Auth { kind: AuthKind::Bearer, token: "{{token}}".into(), ..Default::default() },
        items: vec![Node::Folder(users), Node::Folder(orders), node(&wsr)],
        ..Default::default()
    };
    let env = Environment {
        name: "Local".into(),
        variables: vec![
            KeyValue::new("baseUrl", format!("http://127.0.0.1:{port}")),
            KeyValue::new("userId", "42"),
            KeyValue::new("token", "abc123"),
        ],
        ..Default::default()
    };
    Workspace {
        items: vec![Node::Folder(api)],
        active_env: Some(env.id),
        environments: vec![env],
        open_tabs: vec![id, post.id, gql.id],
        active_tab: Some(id),
        ..Default::default()
    }
}

#[test]
fn sends_with_variables_and_shows_the_response() {
    let (mut h, dir) = start(Some(sample(server())));
    click(&mut h, "Send");
    wait(&mut h, "resposta", |h| h.query_by_label("200 OK").is_some());
    h.run_steps(3);
    let date = (chrono::Local::now() - chrono::Duration::days(30)).format("%Y-%m-%d");
    assert!(h.query_by_label_contains(&format!("GET /users/42?expandir=perfil&desde={date} HTTP/1.1")).is_some());
    assert!(h.query_by_label_contains("Bearer abc123").is_some(), "autenticação herdada");
    shot(&mut h, "resposta");

    h.get_by_label("Find in response").focus();
    h.event(Event::Text("bearer".into()));
    h.run_steps(4);
    assert!(h.query_by_label("1 of 1").is_some());
    shot(&mut h, "busca");
    click(&mut h, "Sent");
    assert!(h.query_by_label_contains("/users/42?expandir=perfil&desde=").is_some() && h.query_by_label_contains("X-Request-Id: ").is_some());

    click(&mut h, "History");
    assert_eq!(h.state().ws.history[0].status, Some(200));
    shot(&mut h, "historico");
    h.state_mut().save_now();
    let saved: Workspace = serde_json::from_slice(&std::fs::read(dir.0.join("workspace.json")).unwrap()).unwrap();
    // As respostas ficam só na memória.
    assert!(!h.state().ws.answers.is_empty());
    assert_eq!(saved, Workspace { answers: Default::default(), ..h.state().ws.clone() });
}

#[test]
fn pasting_curl_in_the_url_fills_the_request() {
    let (mut h, _d) = start(None);
    shot(&mut h, "vazio");
    click(&mut h, "New request");
    h.get_by_label("URL").focus();
    h.run_steps(2);
    h.event(Event::Paste("curl -X PUT 'https://h/v1/itens/9?x=1' \\\n  -H 'Content-Type: application/json' \\\n  -d '{\"a\":1}'".into()));
    h.run_steps(4);
    let r = active(&h);
    assert_eq!((r.method.as_str(), r.url.as_str(), r.name.as_str()), ("PUT", "https://h/v1/itens/9?x=1", "9"));
    assert_eq!((r.body.mode, r.body.text.as_str()), (BodyMode::Json, "{\"a\":1}"));
}

#[test]
fn typing_url_creates_params_and_autocomplete_inserts_variables() {
    let (mut h, _d) = start(Some(sample(1)));
    h.key_press_modifiers(Modifiers::COMMAND, Key::N);
    h.run_steps(4);
    // O primeiro cartão já vem escolhido.
    h.key_press(Key::Enter);
    h.run_steps(4);
    assert_eq!(h.state().ws.ancestors(active(&h).id).last().unwrap().name, "Usuários");
    h.get_by_label("URL").focus();
    h.run_steps(2);
    h.event(Event::Text("{{bas".into()));
    h.run_steps(3);
    shot(&mut h, "autocompletar");
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert_eq!(active(&h).url, "{{baseUrl}}");
    h.event(Event::Text("/a/:codigo?q=1".into()));
    h.run_steps(3);
    let r = active(&h);
    assert_eq!(r.url, "{{baseUrl}}/a/:codigo?q=1");
    assert_eq!((r.path_params[0].key.as_str(), r.params[0].key.as_str()), ("codigo", "q"));
    h.get_by_label("Value 1").focus();
    h.run_steps(2);
    h.event(Event::Text("2".into()));
    h.run_steps(3);
    let url = active(&h).url;
    assert!(url.ends_with("q=12") || url.ends_with("q=21"), "{url}");
    h.get_by_label("Parameter 2").focus();
    h.run_steps(2);
    h.event(Event::Text("nov".into()));
    h.run_steps(2);
    h.event(Event::Text("o".into()));
    h.run_steps(3);
    assert!(active(&h).url.ends_with("&novo"), "{}", active(&h).url);
    // Faltando o parâmetro nomeado: explica em vez de enviar errado.
    click(&mut h, "Send");
    assert!(h.query_by_label("No value: :codigo").is_some() && h.query_by_label("Not sent").is_some());
    shot(&mut h, "erro");
}

#[test]
fn folders_dialogs_and_deletion() {
    let (mut h, _d) = start(Some(sample(1)));
    click(&mut h, "Criar pedido");
    h.get_by_label("Body (JSON)").click();
    h.run_steps(4);
    shot(&mut h, "corpo");
    click(&mut h, "Catálogo");
    shot(&mut h, "graphql");
    click(&mut h, "Auth");
    assert!(h.query_by_label("Inherited from folder “API Loja”: Bearer token").is_some());
    click(&mut h, "Environments and variables");
    shot(&mut h, "ambientes");
    h.key_press(Key::Escape);
    h.run_steps(4);
    click(&mut h, "Value generators");
    shot(&mut h, "geradores");
    h.key_press(Key::Escape);
    h.run_steps(4);
    click(&mut h, "Settings");
    shot(&mut h, "configuracoes");
    h.key_press(Key::Escape);
    h.run_steps(4);

    h.get_by_label("Usuários").click_secondary();
    h.run_steps(4);
    shot(&mut h, "menu");
    click(&mut h, "Variables, auth and scripts…");
    shot(&mut h, "pasta");
    h.key_press(Key::Escape);
    h.run_steps(4);
    h.get_by_label("Usuários").click_secondary();
    h.run_steps(4);
    click(&mut h, "Delete…");
    assert!(h.query_by_label_contains("2 requests").is_some());
    click(&mut h, "Delete");
    assert!(h.query_by_label("Usuários").is_none());
    assert_eq!(h.state().ws.open_tabs.len(), 2);
    h.get_by_label("Light theme").click();
    h.run_steps(4);
    shot(&mut h, "claro");
}

#[test]
fn drag_request_into_another_folder() {
    let (mut h, _d) = start(Some(sample(1)));
    let from = h.get_by_label("Remover usuário").rect().center();
    let to = h.get_by_label("Pedidos").rect().center();
    h.drag_at(from);
    h.run_steps(2);
    for t in [0.3, 0.7, 1.0] {
        h.hover_at(from + (to - from) * t);
        h.run_steps(2);
    }
    shot(&mut h, "arrastar");
    h.drop_at(to);
    h.run_steps(4);
    let Node::Folder(api) = &h.state().ws.items[0] else { panic!() };
    let Node::Folder(orders) = &api.items[1] else { panic!() };
    assert_eq!(orders.items.last().unwrap().name(), "Remover usuário");
}

#[test]
fn double_click_renames() {
    let (mut h, _d) = start(Some(sample(1)));
    let pos = h.get_by_label("Remover usuário").rect().center();
    for _ in 0..2 {
        for pressed in [true, false] {
            h.event(Event::PointerMoved(pos));
            h.run_steps(1);
            h.event(Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
        }
    }
    h.run_steps(4);
    h.event(Event::Text("Apagar".into()));
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(4);
    assert!(h.query_all_by_label("Apagar").count() == 2 && h.query_by_label("Remover usuário").is_none());
}

#[test]
fn websocket_conversation() {
    use futures_util::{SinkExt, StreamExt};
    let rt = tokio::runtime::Runtime::new().unwrap();
    let l = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let port = l.local_addr().unwrap().port();
    rt.spawn(async move {
        let (s, _) = l.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(s).await.unwrap();
        while let Some(Ok(m)) = ws.next().await {
            if m.is_text() {
                ws.send(format!("eco {}", m.to_text().unwrap()).into()).await.unwrap();
            }
        }
    });
    let r = Request {
        name: "Eco".into(),
        protocol: Protocol::WebSocket,
        url: format!("ws://127.0.0.1:{port}/"),
        ws_message: "{\"oi\": {{n}}}".into(),
        ..Default::default()
    };
    let id = r.id;
    let (mut h, _d) = start(Some(Workspace {
        items: vec![Node::Request(Box::new(r))],
        globals: vec![KeyValue::new("n", "7")],
        open_tabs: vec![id],
        active_tab: Some(id),
        ..Default::default()
    }));
    click(&mut h, "Connect");
    wait(&mut h, "conexão", |h| h.query_by_label("Connected").is_some());
    click(&mut h, "Send");
    wait(&mut h, "eco", |h| h.query_by_label("eco {\"oi\": 7}").is_some());
    shot(&mut h, "websocket");
    click(&mut h, "Disconnect");
    wait(&mut h, "fim", |h| h.query_by_label("Disconnected").is_some());
    assert_eq!(h.state().ws.history.len(), 1);
}

#[test]
fn scripts_run_around_the_request() {
    let mut ws = sample(server());
    let id = ws.active_tab.unwrap();
    let Node::Folder(api) = &mut ws.items[0] else { panic!() };
    api.scripts.pre = "console.log('folder', pm.info.requestName);".into();
    let r = ws.request_mut(id).unwrap();
    r.url = "{{baseUrl}}/users/:id?sig={{signature}}".into();
    r.scripts.pre = "// Signs the request before sending\nconst id = pm.environment.get(\"userId\");\nconst signature = CryptoJS.HmacSHA256(id, \"secret\").toString();\n\npm.variables.set(\"signature\", signature.slice(0, 8));\npm.request.headers.upsert({ key: \"X-Sign\", value: signature });\nconsole.log(\"signed\", id);\n".into();
    r.scripts.post = "const data = pm.response.json();\npm.environment.set(\"line\", data.linha);\npm.test(\"Status is 200\", () => pm.response.to.have.status(200));\npm.test(\"Sends the signature\", () => {\n  pm.expect(pm.request.url.toString()).to.include(\"sig=\" + pm.variables.get(\"signature\"));\n  pm.expect(pm.request.headers.get(\"authorization\")).to.equal(\"Bearer abc123\");\n});\npm.test(\"Has three items\", () => {\n  pm.expect(data.itens).to.have.lengthOf(4);\n});\nconsole.warn(\"done in\", pm.response.responseTime > 0);\n".into();
    let before = r.clone();
    let (mut h, _d) = start(Some(ws));
    click(&mut h, "Scripts (2)");
    click(&mut h, "Send");
    wait(&mut h, "testes", |h| h.query_by_label("Tests (2/3)").is_some());
    shot(&mut h, "script-antes");
    let ws = &h.state().ws;
    let vars = &ws.active_environment().unwrap().variables;
    let line = &vars.iter().find(|v| v.key == "line").unwrap().value;
    assert!(line.starts_with("GET /users/42?sig=") && line.len() == "GET /users/42?sig=12345678 HTTP/1.1".len(), "{line}");
    // O script muda o que é enviado, não a request salva.
    assert_eq!(ws.request(id).unwrap(), &before);
    assert_eq!(ws.history.len(), 1);
    click(&mut h, "Post-response (•)");
    click(&mut h, "Tests (2/3)");
    assert!(h.query_by_label_contains("to have a length of 4, but got 3").is_some());
    shot(&mut h, "script-testes");
    click(&mut h, "Console (3)");
    assert!(h.query_by_label("folder Buscar usuário").is_some() && h.query_by_label("signed 42").is_some());
    shot(&mut h, "script-console");
    click(&mut h, "Response");
    assert!(h.query_by_label_contains("x-sign").is_some());

    h.get_by_label("Post-response script").focus();
    h.run_steps(2);
    h.event(Event::Text("\npm.env".into()));
    h.run_steps(3);
    shot(&mut h, "script-autocompletar");
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert!(active(&h).scripts.post.contains("\npm.environment.get(\"\")"), "{}", active(&h).scripts.post);
}

#[test]
fn failing_pre_script_blocks_and_skip_does_not_send() {
    let mut ws = sample(1);
    let id = ws.active_tab.unwrap();
    ws.request_mut(id).unwrap().scripts.pre = "console.log('here');\nboom();".into();
    let (mut h, _d) = start(Some(ws));
    click(&mut h, "Send");
    wait(&mut h, "erro", |h| h.query_by_label("The pre-request script failed, so nothing was sent").is_some());
    assert!(h.query_by_label("here").is_some());
    assert!(h.state().ws.history.is_empty());
    shot(&mut h, "script-erro");
    h.state_mut().ws.request_mut(id).unwrap().scripts.pre = "pm.execution.skipRequest()".into();
    click(&mut h, "Send");
    wait(&mut h, "pulada", |h| h.query_by_label_contains("chose not to send").is_some());
    h.state_mut().ws.request_mut(id).unwrap().scripts.pre = "setInterval(() => {}, 10)".into();
    click(&mut h, "Send");
    wait(&mut h, "rodando", |h| h.query_by_label_contains("Running the script").is_some());
    click(&mut h, "Cancel");
    assert!(h.query_by_label("Script cancelled by you").is_some());
}

fn type_in(h: &mut Harness<App>, label: &str, text: &str) {
    h.get_by_role_and_label(Role::TextInput, label).focus();
    h.run_steps(2);
    h.event(Event::Text(text.into()));
    h.run_steps(3);
}

fn tab_menu(h: &mut Harness<App>, name: &str, item: &str) {
    // As abas ficam à direita da barra lateral, acima do título.
    let pos = h.get_all_by_label(name).map(|n| n.rect().center()).find(|p| p.x > 280.0 && p.y < 90.0).unwrap();
    for pressed in [true, false] {
        h.event(Event::PointerMoved(pos));
        h.event(Event::PointerButton { pos, button: egui::PointerButton::Secondary, pressed, modifiers: Modifiers::NONE });
        h.run_steps(2);
    }
    h.run_steps(3);
    if item.is_empty() {
        return;
    }
    h.get_all_by_label_contains(item).last().unwrap().click();
    h.run_steps(5);
}

#[test]
fn opening_every_tab_changes_nothing() {
    let (mut h, _d) = start(Some(sample(1)));
    for name in ["Criar pedido", "Catálogo", "Eventos", "Remover usuário", "Buscar usuário"] {
        click(&mut h, name);
        for tab in ["Headers", "Auth", "Scripts", "Notes"] {
            if h.query_by_label(tab).is_some() {
                click(&mut h, tab);
            }
        }
    }
    assert!(h.state().ws.drafts.is_empty());
}

#[test]
fn edits_are_drafts_until_ctrl_s() {
    let (mut h, dir) = start(Some(sample(1)));
    let id = h.state().ws.active_tab.unwrap();
    let original = active(&h);
    type_in(&mut h, "URL", "X");
    assert_ne!(active(&h).url, original.url);
    assert_eq!(h.state().ws.request(id), Some(&original), "a salva fica como estava");
    shot(&mut h, "rascunho");

    // Reabrir o app mantém o rascunho, ainda sem salvar.
    h.state_mut().save_now();
    let file = || -> Workspace { serde_json::from_slice(&std::fs::read(dir.0.join("workspace.json")).unwrap()).unwrap() };
    let (again, _d2) = start(Some(file()));
    assert!(again.state().ws.unsaved(id) && again.state().ws.request(id) == Some(&original));

    h.key_press_modifiers(Modifiers::COMMAND, Key::S);
    h.run_steps(4);
    assert!(h.state().ws.drafts.is_empty());
    assert!(h.state().ws.request(id).unwrap().url.contains('X'));
    h.state_mut().save_now();
    assert!(file().request(id).unwrap().url.contains('X'));
}

#[test]
fn closing_asks_about_unsaved_changes() {
    let (mut h, _d) = start(Some(sample(1)));
    let id = h.state().ws.active_tab.unwrap();
    let original = active(&h);
    type_in(&mut h, "URL", "X");
    h.key_press_modifiers(Modifiers::COMMAND, Key::W);
    h.run_steps(4);
    assert!(h.query_by_label("Save the changes to “Buscar usuário”?").is_some());
    shot(&mut h, "fechar");
    click(&mut h, "Cancel");
    assert!(h.state().ws.open_tabs.contains(&id) && h.state().ws.unsaved(id));
    h.key_press_modifiers(Modifiers::COMMAND, Key::W);
    h.run_steps(4);
    click(&mut h, "Don't save");
    assert!(!h.state().ws.open_tabs.contains(&id) && h.state().ws.drafts.is_empty());
    assert_eq!(h.state().ws.request(id), Some(&original));
}

#[test]
fn new_tab_is_saved_into_a_chosen_folder() {
    let (mut h, _d) = start(Some(sample(1)));
    let tree = h.state().ws.items.clone();
    click(&mut h, if cfg!(target_os = "macos") { "New tab (Cmd+T)" } else { "New tab (Ctrl+T)" });
    let id = h.state().ws.active_tab.unwrap();
    assert_eq!((h.state().ws.open_tabs.len(), h.state().ws.open_tabs[3]), (4, id));
    assert_eq!(h.state().ws.items, tree, "só entra na árvore ao salvar");
    // Intocada, fecha sem perguntar.
    h.key_press_modifiers(Modifiers::COMMAND, Key::W);
    h.run_steps(4);
    assert_eq!(h.state().ws.open_tabs.len(), 3);

    h.key_press_modifiers(Modifiers::COMMAND, Key::T);
    h.run_steps(4);
    let id = h.state().ws.active_tab.unwrap();
    type_in(&mut h, "URL", "https://h/x");
    shot(&mut h, "aba-nova");
    h.key_press_modifiers(Modifiers::COMMAND, Key::S);
    h.run_steps(5);
    h.event(Event::Text(" 2".into()));
    h.run_steps(3);
    shot(&mut h, "salvar-como");
    h.get_all_by_label("Pedidos").last().unwrap().click();
    h.run_steps(3);
    h.get_all_by_label("Save").last().unwrap().click();
    h.run_steps(5);
    let ws = &h.state().ws;
    assert_eq!(ws.ancestors(id).last().unwrap().name, "Pedidos");
    assert_eq!((ws.request(id).unwrap().name.as_str(), ws.request(id).unwrap().url.as_str()), ("New request 2", "https://h/x"));
    assert!(ws.drafts.is_empty() && ws.open_tabs.contains(&id));
}

#[test]
fn tab_context_menu() {
    let (mut h, _d) = start(Some(sample(1)));
    let tabs = h.state().ws.open_tabs.clone();
    type_in(&mut h, "URL", "X");
    tab_menu(&mut h, "Criar pedido", "");
    shot(&mut h, "menu-aba");
    h.key_press(Key::Escape);
    h.run_steps(4);
    tab_menu(&mut h, "Criar pedido", "Close tabs to the right");
    assert_eq!(h.state().ws.open_tabs, tabs[..2]);
    tab_menu(&mut h, "Criar pedido", "Close saved");
    assert_eq!(h.state().ws.open_tabs, tabs[..1]);
    tab_menu(&mut h, "Buscar usuário", "Discard changes");
    assert!(h.state().ws.drafts.is_empty());
}

#[test]
fn close_all_saving_or_not() {
    for save in [true, false] {
        let (mut h, _d) = start(Some(sample(1)));
        let first = h.state().ws.active_tab.unwrap();
        type_in(&mut h, "URL", "Y");
        click(&mut h, if cfg!(target_os = "macos") { "New tab (Cmd+T)" } else { "New tab (Ctrl+T)" });
        type_in(&mut h, "URL", "https://novo");
        let new = h.state().ws.active_tab.unwrap();
        if save {
            tab_menu(&mut h, "Criar pedido", "");
            h.get_by_label("Close all").click();
            h.run_steps(5);
            assert!(h.query_by_label("Save the changes to 2 requests?").is_some());
            h.get_all_by_label("Save").last().unwrap().click();
            h.run_steps(5);
            assert!(h.query_by_label("Save request").is_some());
            h.get_all_by_label("Save").last().unwrap().click();
            h.run_steps(5);
        } else {
            tab_menu(&mut h, "Criar pedido", "Close all without saving");
        }
        let ws = &h.state().ws;
        assert!(ws.open_tabs.is_empty() && ws.drafts.is_empty());
        assert_eq!(ws.request(first).unwrap().url.contains('Y'), save);
        assert_eq!(ws.request(new).is_some(), save);
    }
}

#[test]
fn imports_swagger_from_the_docs_page() {
    // A página é HTML; a especificação fica ao lado, como no NestJS.
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let mut s = s.unwrap();
            let mut buf = [0; 4096];
            let n = s.read(&mut buf).unwrap();
            let spec = r#"{"openapi":"3.0.0","info":{"title":"Minha API"},"paths":{"/gatos/{id}":{"get":{"tags":["Gatos"],"summary":"Ver gato"}}}}"#;
            let (status, body) = match String::from_utf8_lossy(&buf[..n]).split(' ').nth(1).unwrap() {
                "/docs" => ("200 OK", "<!DOCTYPE html><html><body>Swagger UI</body></html>"),
                "/docs-json" => ("200 OK", spec),
                _ => ("404 Not Found", ""),
            };
            let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });
    let (mut h, _d) = start(None);
    let import = |h: &mut Harness<App>, url: String| {
        click(h, "Import");
        click(h, "Swagger/OpenAPI from a URL…");
        h.event(Event::Text(url));
        h.run_steps(3);
        shot(h, "swagger");
        h.key_press(Key::Enter);
        h.run_steps(3);
    };
    import(&mut h, format!("http://127.0.0.1:{port}/docs#/Gatos"));
    wait(&mut h, "importação", |h| !h.state().ws.items.is_empty());
    let Node::Folder(api) = &h.state().ws.items[0] else { panic!() };
    assert_eq!((api.name.as_str(), &api.variables[0]), ("Minha API", &KeyValue::new("baseUrl", format!("http://127.0.0.1:{port}"))));
    let Node::Folder(cats) = &api.items[0] else { panic!() };
    let Node::Request(r) = &cats.items[0] else { panic!() };
    assert_eq!(r.url, "{{baseUrl}}/gatos/:id");
    import(&mut h, "http://127.0.0.1:1/docs".into());
    wait(&mut h, "erro", |h| h.query_by_label_contains("Could not import").is_some());
}

#[test]
fn dialogs_keep_their_size_and_notes_resize() {
    let (mut h, _d) = start(Some(sample(1)));
    // Uma janela pequena antes não pode espremer a próxima.
    click(&mut h, "Settings");
    h.key_press(Key::Escape);
    h.run_steps(4);
    click(&mut h, "Value generators");
    let visible = h.get_all_by_label_contains("$").filter(|n| n.rect().bottom() < 760.0).count();
    assert!(visible > 12, "{visible}");
    shot(&mut h, "geradores");
    h.key_press(Key::Escape);
    h.run_steps(4);

    click(&mut h, "Notes");
    let before = h.get_by_label("Notes text").rect().height();
    let grip = h.get_by_label("Resize notes").rect().center();
    h.drag_at(grip);
    h.run_steps(2);
    for dy in [-20.0, -60.0, -80.0] {
        h.hover_at(grip + egui::vec2(0.0, dy));
        h.run_steps(2);
    }
    h.drop_at(grip + egui::vec2(0.0, -80.0));
    h.run_steps(4);
    let after = h.get_by_label("Notes text").rect().height();
    assert!((before - after - 80.0).abs() < 12.0, "{before} {after}");
    shot(&mut h, "notas");
}

#[test]
fn two_computers_sync_and_resolve_a_conflict() {
    let remote = Dir(std::env::temp_dir().join(format!("requester-remoto-{}", uuid::Uuid::new_v4())));
    assert!(std::process::Command::new("git").args(["init", "-q", "--bare"]).arg(&remote.0).status().unwrap().success());
    let idle = |h: &Harness<App>| h.query_by_label("Synced").is_some();
    let connect = |h: &mut Harness<App>| {
        click(h, "Sync");
        h.get_by_label("Repository").focus();
        h.run_steps(2);
        h.event(Event::Text(remote.0.to_str().unwrap().into()));
        h.run_steps(3);
        shot(h, "sync-conectar");
        click(h, "Connect");
        wait(h, "primeira sincronização", idle);
        shot(h, "sync-conectado");
        h.key_press(Key::Escape);
        h.run_steps(4);
    };
    let sync_now = |h: &mut Harness<App>| {
        click(h, "Synced");
        click(h, "Sync now");
        wait(h, "sincronização", |h| h.query_by_label("Synced").is_some() || h.query_by_label("Conflicts").is_some());
    };
    let (mut a, _da) = start(Some(sample(1)));
    let (mut b, _db) = start(None);
    let id = a.state().ws.active_tab.unwrap();
    let saved = |h: &Harness<App>| h.state().ws.request(id).unwrap().url.clone();
    connect(&mut a);
    connect(&mut b);
    assert_eq!(saved(&a), saved(&b));
    click(&mut b, "Synced");
    assert!(b.query_by_label_contains("Local: token").is_some());
    b.key_press(Key::Escape);
    b.run_steps(4);
    click(&mut a, "Environments and variables");
    assert!(a.query_by_label_contains("Secret: the value is not synced").is_some());
    click(&mut a, "Local");
    shot(&mut a, "sync-ambientes");
    a.key_press(Key::Escape);
    a.run_steps(4);

    // Rascunho não vai; salvo, vai sozinho depois de alguns segundos.
    click(&mut b, "API Loja");
    click(&mut b, "Usuários");
    click(&mut b, "Buscar usuário");
    type_in(&mut a, "URL", "A");
    a.state_mut().save_now();
    sync_now(&mut a);
    a.key_press(Key::Escape);
    a.run_steps(4);
    sync_now(&mut b);
    b.key_press(Key::Escape);
    b.run_steps(4);
    assert!(!saved(&b).contains('A'));
    a.key_press_modifiers(Modifiers::COMMAND, Key::S);
    a.run_steps(3);
    let base = |h: &Harness<App>| h.state().ws.sync.clone().unwrap().base;
    let before = base(&a);
    for _ in 0..400 {
        a.step();
        std::thread::sleep(Duration::from_millis(20));
        if base(&a) != before {
            break;
        }
    }
    assert_ne!(base(&a), before, "envio automático");

    type_in(&mut b, "URL", "B");
    b.key_press_modifiers(Modifiers::COMMAND, Key::S);
    b.run_steps(3);
    sync_now(&mut b);
    shot(&mut b, "sync-conflito");
    assert!(b.query_by_label("Conflicts").is_some() && saved(&b).contains('B'));
    // A janela cresce com a lista e só se centraliza no quadro seguinte.
    b.run_steps(2);
    click(&mut b, "Other computer");
    click(&mut b, "Apply");
    wait(&mut b, "resolvido", idle);
    assert_eq!(saved(&a), saved(&b));
}

#[test]
fn uses_the_response_of_another_request() {
    let port = server();
    let url = |p: &str| format!("http://127.0.0.1:{port}/{p}");
    let login = Request { name: "Login".into(), url: url("login"), ..Default::default() };
    let me = Request { name: "Eu".into(), url: url("me"), auth: Auth { kind: AuthKind::Bearer, ..Default::default() }, ..Default::default() };
    let id = me.id;
    let nodes = |list: &[&Request]| list.iter().map(|r| Node::Request(Box::new((*r).clone()))).collect::<Vec<_>>();
    let ws = Workspace { items: nodes(&[&login, &me]), open_tabs: vec![id], active_tab: Some(id), ..Default::default() };
    let (mut h, _d) = start(Some(ws));
    let sent = |h: &Harness<App>| h.state().ws.history.iter().map(|e| e.request.name.clone()).collect::<Vec<_>>();

    // Digitar `$res`, escolher a request e, sem resposta ainda, escrever o campo.
    click(&mut h, "Auth (Bearer token)");
    type_in(&mut h, "Token", "$res");
    shot(&mut h, "response-1");
    h.key_press(Key::Enter);
    h.run_steps(3);
    shot(&mut h, "response-2");
    h.key_press(Key::ArrowDown);
    h.key_press(Key::Enter);
    h.run_steps(3);
    let token = |h: &Harness<App>| active(h).auth.token;
    assert!(token(&h).starts_with("$response(") && token(&h).ends_with(", "), "{}", token(&h));
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.run_steps(2);
    type_in(&mut h, "Token", "$response(Login, $.linha)");
    h.key_press(Key::Escape);
    h.key_press_modifiers(Modifiers::COMMAND, Key::Enter);
    wait(&mut h, "resposta", |h| sent(h).len() == 2 && h.query_by_label_contains("200").is_some());
    assert_eq!(sent(&h), ["Eu", "Login"], "o login foi antes, sozinho");
    click(&mut h, "Sent");
    assert!(h.query_by_label_contains("Bearer GET /login HTTP/1.1").is_some());
    // Agora há resposta: não envia o login de novo, e os campos dela aparecem.
    h.key_press_modifiers(Modifiers::COMMAND, Key::Enter);
    wait(&mut h, "segunda", |h| sent(h).len() == 3);
    assert_eq!(sent(&h), ["Eu", "Eu", "Login"]);
    h.get_by_role_and_label(Role::TextInput, "Token").focus();
    h.run_steps(2);
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.run_steps(2);
    type_in(&mut h, "Token", "$response(Login, $.");
    shot(&mut h, "response-3");
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert!(token(&h).ends_with(')'), "{}", token(&h));

    // As duas se citam: erro claro, sem ficar em laço.
    let mut l = login.clone();
    l.headers = vec![KeyValue::new("X", "$response(Eu, $.linha, 0)")];
    *h.state_mut().ws.request_mut(login.id).unwrap() = l;
    let mut e = active(&h);
    e.auth.token = "$response(Login, $.linha, 0)".into();
    h.state_mut().ws.edit(e);
    h.key_press_modifiers(Modifiers::COMMAND, Key::Enter);
    wait(&mut h, "erro", |h| h.query_by_label_contains("could not be sent").is_some());
    assert_eq!(sent(&h).len(), 3);
}

#[test]
fn the_eye_changes_when_hiding() {
    let r = Request { auth: Auth { kind: AuthKind::Bearer, token: "4asdf".into(), ..Default::default() }, url: "http://h".into(), ..Default::default() };
    let id = r.id;
    let ws = Workspace { items: vec![Node::Request(Box::new(r))], open_tabs: vec![id], active_tab: Some(id), ..Default::default() };
    let (mut h, _d) = start(Some(ws));
    click(&mut h, "Auth (Bearer token)");
    let crossed = |h: &Harness<App>, label: &str| {
        let eye = h.get_by_label(label).rect();
        h.output().shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == egui_phosphor::regular::EYE_SLASH && eye.contains_rect(t.visual_bounding_rect())))
    };
    shot(&mut h, "olho-oculto");
    assert!(crossed(&h, "Show"));
    click(&mut h, "Show");
    shot(&mut h, "olho-visivel");
    assert!(!crossed(&h, "Hide"));
}

#[test]
fn settings_explain_how_to_connect_an_llm() {
    let (mut h, _d) = start(None);
    click(&mut h, "Settings");
    assert!(h.query_by_label_contains("sees [hidden]").is_some());
    shot(&mut h, "mcp");
    click(&mut h, "Copy Claude Code command");
    let copied = h.output().platform_output.commands.iter().any(|c| matches!(c, egui::OutputCommand::CopyText(t) if t.ends_with(" mcp")));
    assert!(copied || h.query_by_label("Copied. Run it in a terminal").is_some());
    click(&mut h, "Show it secret values too");
    assert!(h.state().ws.settings.mcp_secrets && h.query_by_label_contains("will go to the LLM's provider").is_some());
    click(&mut h, "Let an LLM read, create and send requests");
    assert!(!h.state().ws.settings.mcp && h.query_by_label("Copy JSON").is_none());
}

#[test]
fn url_parts_have_their_own_colors() {
    let url = "{{url}}/v2/lojas/:id/authenticate?lang=pt-br&desde=$pastDate(7d)&t={{nada}}";
    let mut r = Request { name: "Autenticar".into(), url: url.into(), ..Default::default() };
    requester::urlparts::params_from_url(&mut r);
    requester::urlparts::sync_path_params(&mut r);
    let id = r.id;
    let mut ws = Workspace { items: vec![Node::Request(Box::new(r))], open_tabs: vec![id], active_tab: Some(id), globals: vec![KeyValue::new("url", "https://h")], ..Default::default() };
    for dark in [true, false] {
        ws.settings.dark = dark;
        let (mut h, _d) = start(Some(ws.clone()));
        let colors = h.output().shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == url => Some(t.galley.job.sections.iter().map(|s| s.format.color).collect::<std::collections::HashSet<_>>().len()),
            _ => None,
        });
        // Texto, variável, variável sem valor, separador, nome, valor e `:id`.
        assert_eq!(colors, Some(7));
        shot(&mut h, if dark { "url-escuro" } else { "url-claro" });
    }
}

#[test]
fn tests_without_code_and_suites() {
    let mut ws = sample(server());
    let mut ids = vec![];
    ws.items[0].request_ids(&mut ids);
    for id in ids {
        if let Some(r) = ws.request_mut(id).filter(|r| r.url.is_empty()) {
            r.url = "{{baseUrl}}/x".into();
        }
    }
    let (mut h, dir) = start(Some(ws));
    click(&mut h, "Send");
    wait(&mut h, "resposta", |h| h.query_by_label("200 OK").is_some());
    // Escolhe a partir da resposta e acrescenta uma que falha.
    click(&mut h, "Tests");
    click(&mut h, "Add test");
    click(&mut h, "From the response");
    click(&mut h, "$.ok is true");
    h.key_press(egui::Key::Escape);
    click(&mut h, "Add test");
    let r = active(&h);
    assert_eq!(r.checks.iter().map(|c| c.key.as_str()).collect::<Vec<_>>(), ["status", "$.ok", "$."]);
    h.get_by_label("Field 3").focus();
    h.run_steps(2);
    h.event(Event::Text("nada".into()));
    h.run_steps(2);
    assert_eq!(active(&h).checks[2].key, "$.nada");
    click(&mut h, "Send");
    wait(&mut h, "testes", |h| h.query_by_label("Tests (2/3)").is_some());
    click(&mut h, "Tests (2/3)");
    assert!(h.query_by_label("$.nada exists").is_some());
    shot(&mut h, "testes-da-request");
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::S);
    h.run_steps(3);

    // Suíte com uma pasta e uma request avulsa.
    click(&mut h, "Suites");
    click(&mut h, "New");
    h.run_steps(2);
    click(&mut h, "Add “Catálogo”");
    click(&mut h, "Add “Usuários”");
    click(&mut h, "Move up");
    let suite = h.state().ws.suites[0].clone();
    assert_eq!(suite.steps.len(), 2);
    click(&mut h, "Run tests");
    wait(&mut h, "fim", |h| h.query_by_label("2 passed").is_some() && h.query_by_label("1 failed").is_some());
    shot(&mut h, "suite");
    assert!(h.query_by_label_contains("$.nada exists").is_some());
    click(&mut h, "API Loja/Usuários/Buscar usuário");
    assert_eq!(active(&h).name, "Buscar usuário");

    h.state_mut().save_now();
    let saved: Workspace = serde_json::from_slice(&std::fs::read(dir.0.join("workspace.json")).unwrap()).unwrap();
    assert_eq!(saved.suites.len(), 1);
}

#[test]
fn comments_in_the_body_and_the_whole_call() {
    let mut ws = sample(server());
    let mut ids = vec![];
    ws.items[0].request_ids(&mut ids);
    let id = *ids.iter().find(|id| ws.request(**id).unwrap().name == "Criar pedido").unwrap();
    let r = ws.request_mut(id).unwrap();
    r.url = "{{baseUrl}}/pedidos?canal=app%20novo".into();
    requester::urlparts::params_from_url(r);
    r.body.text = "{\n  // quem pediu\n  \"cliente\": {{userId}}, /* vem do ambiente */\n  \"id\": \"{{$uuid}}\",\n  \"site\": \"http://loja\",\n  // \"cupom\": \"{{cupom}}\"\n}".into();
    ws.active_tab = Some(id);
    let (mut h, _d) = start(Some(ws));
    click(&mut h, "Body (JSON)");
    assert!(h.query_by_label_contains("Invalid JSON").is_none());
    shot(&mut h, "comentarios");
    click(&mut h, "Preview");
    let body = |h: &Harness<App>| h.query_by_label_contains("\"cliente\": 42").and_then(|n| n.accesskit_node().label().or(n.accesskit_node().value())).unwrap_or_default();
    let first = body(&h);
    assert!(first.contains("\"site\": \"http://loja\"") && !first.contains("quem pediu") && !first.contains("cupom"), "{first}");
    assert!(h.query_by_label_contains("Authorization: Bearer abc123").is_some() && h.query_by_label("canal: app novo").is_some() && h.query_by_label_contains("User-Agent: ").is_some());
    h.run_steps(5);
    assert_eq!(body(&h), first, "os valores gerados não mudam sozinhos");
    shot(&mut h, "previa");
    click(&mut h, "New values");
    assert_ne!(body(&h), first);

    click(&mut h, "Send");
    wait(&mut h, "resposta", |h| h.query_by_label("200 OK").is_some());
    h.run_steps(3);
    click(&mut h, "Params (1)");
    click(&mut h, "Sent");
    assert!(body(&h).contains("\"cliente\": 42") && h.query_by_label_contains("Content-Length: ").is_some());
    shot(&mut h, "enviado");
}

#[test]
fn autocomplete_says_why_there_are_no_fields() {
    let (mut h, _d) = start(Some(sample(server())));
    click(&mut h, "Headers (1)");
    let mut write = |text: &str| {
        h.get_by_label("Value 2").focus();
        h.run_steps(2);
        h.key_press_modifiers(Modifiers::COMMAND, Key::A);
        h.event(Event::Text(text.into()));
        h.run_steps(4);
        (h.query_by_label_contains("Send that request once").is_some(), h.query_by_label_contains("no saved request called").is_some())
    };
    assert_eq!(write("$response(Criar pedido, $."), (true, false));
    assert_eq!(write("$response(Criar, $."), (false, true));
}

#[test]
fn documentation_from_requests_and_responses() {
    let mut ws = sample(server());
    let Node::Folder(big) = &mut ws.items[0] else { panic!() };
    let many = (0..2000).map(|i| Node::Request(Box::new(Request { name: format!("Rota {i}"), url: format!("{{{{baseUrl}}}}/rotas/{i}"), ..Default::default() }))).collect();
    big.items.push(Node::Folder(Folder { name: "Muitas".into(), open: false, items: many, ..Default::default() }));
    let (mut h, _d) = start(Some(ws));
    click(&mut h, "Send");
    wait(&mut h, "resposta", |h| h.query_by_label("200 OK").is_some());
    h.run_steps(3);
    click(&mut h, "Documentation");
    h.run_steps(2);
    h.get_by_label("Filter routes").focus();
    h.event(Event::Text("buscar".into()));
    h.run_steps(3);
    assert!(h.query_by_label("only in this session").is_some() && h.query_by_label("Rota 1").is_none());
    shot(&mut h, "docs");
    if let Ok(dir) = std::env::var("REQUESTER_SHOTS") {
        let mut ws = h.state().ws.clone();
        let Node::Folder(f) = &mut ws.items[0] else { panic!() };
        f.items.pop();
        let docs = requester::docs::build(&ws, None);
        std::fs::write(format!("{dir}/docs.html"), requester::docs::html(&docs)).unwrap();
        std::fs::write(format!("{dir}/docs.json"), requester::docs::openapi(&docs).0.to_string()).unwrap();
    }
    click(&mut h, "Keep responses (1)");
    h.run_steps(3);
    assert!(h.query_by_label("only in this session").is_none() && h.query_by_label("Remove example 200").is_some());
    let id = h.state().ws.active_tab.unwrap();
    assert_eq!(h.state().ws.request(id).unwrap().examples.len(), 1);
    assert!(!h.state().ws.unsaved(id));

    h.get_by_label("Filter routes").focus();
    h.run_steps(2);
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.event(Event::Text("rota".into()));
    h.run_steps(3);
    let start = std::time::Instant::now();
    h.run_steps(20);
    println!("quadro com 2000 rotas: {:?}", start.elapsed() / 20);
    assert!(h.query_by_label_contains("Rota 1999").is_none(), "só as linhas visíveis são desenhadas");
    click(&mut h, "Open request");
    assert_eq!(h.state().ws.request(h.state().ws.active_tab.unwrap()).unwrap().name, "Rota 0");
}

/// Responde a introspecção com um schema de exemplo e o resto com o próprio corpo recebido.
fn graphql_server() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let mut s = s.unwrap();
            s.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
            let (mut all, mut buf) = (vec![], [0; 4096]);
            while let Ok(n @ 1..) = s.read(&mut buf) {
                all.extend(&buf[..n]);
            }
            let text = String::from_utf8_lossy(&all).into_owned();
            let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
            let reply = if head.starts_with("POST /fechado") {
                r#"{"errors": [{"message": "introspection is disabled"}]}"#.to_owned()
            } else if !body.contains("__schema") {
                format!("{{\"data\": null, \"recebido\": {body}}}")
            } else if head.to_lowercase().contains("authorization: bearer abc123") {
                include_str!("graphql-schema.json").to_owned()
            } else {
                r#"{"errors": [{"message": "sem token"}]}"#.to_owned()
            };
            let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len());
        }
    });
    port
}

/// Troca todo o texto do campo.
fn replace(h: &mut Harness<App>, label: &str, text: &str) {
    h.get_by_role_and_label(Role::TextInput, label).focus();
    h.run_steps(2);
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.run_steps(2);
    h.event(Event::Text(text.into()));
    h.run_steps(3);
}

fn check_box(h: &mut Harness<App>, label: &str) {
    h.get_by_role_and_label(Role::CheckBox, label).click();
    h.run_steps(4);
}

#[test]
fn graphql_explorer_builds_and_checks_the_query() {
    let port = graphql_server();
    let request = Request {
        name: "Loja".into(),
        method: "POST".into(),
        url: "{{host}}/graphql".into(),
        auth: Auth { kind: AuthKind::Bearer, token: "abc123".into(), ..Default::default() },
        body: Body { mode: BodyMode::GraphQl, ..Default::default() },
        ..Default::default()
    };
    let id = request.id;
    let ws = Workspace {
        items: vec![Node::Request(Box::new(request))],
        globals: vec![KeyValue::new("host", format!("http://127.0.0.1:{port}"))],
        open_tabs: vec![id],
        active_tab: Some(id),
        ..Default::default()
    };
    let (mut h, dir) = start(Some(ws));
    click(&mut h, "Body (GraphQL)");
    shot(&mut h, "gql-0-sem-schema");
    click(&mut h, "Load schema");
    wait(&mut h, "o schema", |h| h.query_by_label("Search the schema").is_some());

    // Montar com cliques: variáveis entram na query e no JSON.
    check_box(&mut h, "produto");
    let b = active(&h).body;
    assert_eq!(b.graphql_query, "query Query($id: ID!) {\n  produto(id: $id) {\n    id\n  }\n}");
    assert_eq!(b.graphql_variables, "{\n  \"id\": \"\"\n}");
    check_box(&mut h, "nome");
    shot(&mut h, "gql-1-explorador");
    h.state_mut().ws.settings.side_by_side = true;
    h.run_steps(4);
    click(&mut h, "Open avaliacoes");
    check_box(&mut h, "nota");
    assert!(active(&h).body.graphql_query.contains("    nome\n    avaliacoes {\n      nota\n    }"), "{}", active(&h).body.graphql_query);
    shot(&mut h, "gql-2-lado-a-lado");
    h.state_mut().ws.settings.side_by_side = false;
    h.run_steps(3);
    check_box(&mut h, "produto");
    let b = active(&h).body;
    assert_eq!((b.graphql_query.as_str(), b.graphql_variables.as_str()), ("", ""));

    // Digitar: sugestões pelo lugar do cursor, e erros.
    replace(&mut h, "GraphQL query", "{ eu { em");
    h.run_steps(3);
    shot(&mut h, "gql-3-sugestoes");
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert_eq!(active(&h).body.graphql_query, "{ eu { email");
    replace(&mut h, "GraphQL query", "{ eu { emial codigo } busca { x } }");
    h.run_steps(3);
    shot(&mut h, "gql-4-erros");
    assert!(h.query_by_label("Line 1: Cliente has no field emial").is_some());
    assert!(h.query_by_label("Line 1: busca needs texto").is_some());

    // Com duas operações, vai a escolhida.
    replace(&mut h, "GraphQL query", "query A { versao } mutation B { cancelarPedido(id: 1) { id } }");
    h.run_steps(3);
    click(&mut h, "Operation to send");
    h.get_all_by_label("B").last().unwrap().click();
    h.run_steps(3);
    assert_eq!(active(&h).body.graphql_operation, "B");
    click(&mut h, "Send");
    wait(&mut h, "a resposta", |h| h.state().ws.history.first().is_some_and(|e| e.status == Some(200)));
    let sent = requester::prepare::prepare(&h.state().ws, &active(&h)).unwrap();
    assert!(format!("{:?}", sent.payload).contains(r#"\"operationName\":\"B\""#), "{:?}", sent.payload);

    // Os tipos, e a busca no schema inteiro.
    click(&mut h, "Types");
    replace(&mut h, "Search the schema", "preco");
    h.run_steps(3);
    shot(&mut h, "gql-5-busca");
    click(&mut h, "Produto.preco");
    shot(&mut h, "gql-6-tipo");
    h.state_mut().ws.settings.side_by_side = true;
    h.run_steps(4);
    click(&mut h, "Moeda");
    assert!(h.query_by_label("USD").is_some());

    // O schema fica guardado para a próxima vez que o app abrir.
    h.state_mut().save_now();
    let data = std::fs::read_dir(dir.0.join("schemas")).unwrap().count();
    assert_eq!(data, 1);
    drop(h);
    let app = App::new(&dir.0).unwrap();
    let mut h = Harness::builder().with_size([1240.0, 800.0]).build_state(|ctx, app: &mut App| app.ui(ctx), app);
    h.run_steps(4);
    click(&mut h, "Body (GraphQL)");
    wait(&mut h, "o schema guardado", |h| h.query_by_label("Search the schema").is_some());

    // Um servidor que não deixa ler o schema diz por quê.
    replace(&mut h, "URL", "{{host}}/fechado");
    h.run_steps(3);
    click(&mut h, "Load schema");
    wait(&mut h, "a recusa", |h| h.query_by_label_contains("introspection is disabled").is_some());
    shot(&mut h, "gql-7-recusa");
}

#[test]
fn response_beside_or_below() {
    let (mut h, _dir) = start(Some(sample(1)));
    click(&mut h, "Response beside the request");
    assert!(h.state().ws.settings.side_by_side);
    shot(&mut h, "lado-1");
    h.set_size(egui::vec2(820.0, 520.0));
    h.run_steps(4);
    shot(&mut h, "lado-2-minimo");
    click(&mut h, "Response below the request");
    assert!(!h.state().ws.settings.side_by_side);
}

/// Segura o botão em `from`, arrasta até `to`, espera e solta.
fn drag(h: &mut Harness<App>, from: egui::Pos2, to: egui::Pos2, frames: usize) {
    let button = |pos, pressed| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    h.event(Event::PointerMoved(from));
    h.run_steps(2);
    h.event(button(from, true));
    h.run_steps(2);
    h.event(Event::PointerMoved(from + (to - from) * 0.5));
    h.run_steps(2);
    h.event(Event::PointerMoved(to));
    h.run_steps(frames);
    h.event(button(to, false));
    h.run_steps(2);
}

fn copied(h: &mut Harness<App>) -> String {
    h.event(Event::Copy);
    h.step();
    let found = h.output().platform_output.commands.iter().find_map(|c| match c {
        egui::OutputCommand::CopyText(t) => Some(t.clone()),
        _ => None,
    });
    found.unwrap_or_default()
}

#[test]
fn selecting_past_the_visible_part_scrolls() {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let body: String = (1..=400).map(|i| format!("linha {i} {}fim{i}\n", "x".repeat(300))).collect();
    let reply = body.clone();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let mut s = s.unwrap();
            let _ = s.read(&mut [0; 4096]);
            let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len());
        }
    });
    let (mut h, _dir) = start(Some(sample(port)));
    click(&mut h, "Send");
    // O status aparece antes do corpo.
    wait(&mut h, "resposta", |h| h.query_by_label_contains("linha 1 x").is_some());
    h.run_steps(3);
    let first = h.get_by_label_contains("linha 1 x").rect();

    // Para baixo e para a direita: a seleção começa em uma linha que sai da tela.
    let from = first.left_top() + egui::vec2(1.0, 5.0);
    drag(&mut h, from, egui::pos2(1236.0, 798.0), 90);
    assert!(h.query_by_label_contains("linha 1 x").is_none(), "rolou");
    let text = copied(&mut h);
    assert!(text.len() > 10_000 && body.starts_with(&text), "{}", text.len());
    shot(&mut h, "selecao");

    // De volta para cima e para a esquerda, até o começo.
    drag(&mut h, egui::pos2(800.0, 700.0), egui::pos2(272.0, 300.0), 200);
    let text = copied(&mut h);
    assert!(h.query_by_label_contains("linha 1 x").is_some() && body.starts_with(&text) && text.len() > 1000, "{}", text.len());

    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.run_steps(2);
    assert_eq!(copied(&mut h), body);
    // Um clique desfaz a seleção.
    drag(&mut h, from, from, 2);
    assert_eq!(copied(&mut h), "");
}

#[test]
fn new_dialog_creates_everything() {
    let (mut h, _d) = start(Some(sample(1)));
    let open = |h: &mut Harness<App>| {
        click(h, "New");
        h.run_steps(3);
    };
    open(&mut h);
    shot(&mut h, "novo");
    click(&mut h, "GraphQL");
    assert_eq!(active(&h).body.mode, BodyMode::GraphQl);
    open(&mut h);
    click(&mut h, "WebSocket");
    assert_eq!(active(&h).protocol, Protocol::WebSocket);
    open(&mut h);
    click(&mut h, "Environment");
    assert_eq!(h.state().ws.environments.len(), 2);
    shot(&mut h, "novo-ambiente");
    h.key_press(Key::Escape);
    h.run_steps(4);
    let folders = h.state().ws.items.len();
    open(&mut h);
    click(&mut h, "Folder");
    assert_eq!(h.state().ws.items.len(), folders + 1);
    h.key_press(Key::Escape);
    h.run_steps(3);
    open(&mut h);
    click(&mut h, "cURL");
    assert!(h.query_by_label("Import cURL").is_some());
}

#[test]
fn palette_finds_runs_and_sends() {
    let port = server();
    let (mut h, _d) = start(Some(sample(port)));
    let search = |h: &mut Harness<App>, text: &str| {
        h.key_press_modifiers(Modifiers::COMMAND, Key::P);
        h.run_steps(4);
        if !text.is_empty() {
            h.event(Event::Text(text.into()));
            h.run_steps(4);
        }
    };
    let enter = |h: &mut Harness<App>| {
        h.key_press(Key::Enter);
        h.run_steps(4);
    };
    search(&mut h, "");
    shot(&mut h, "comandos");
    h.event(Event::Text("catalogo".into()));
    h.run_steps(4);
    shot(&mut h, "comandos-busca");
    enter(&mut h);
    assert_eq!(active(&h).name, "Catálogo");
    assert!(h.query_by_label("Search").is_none());

    // Comando, e a seta muda a escolha.
    let dark = h.state().ws.settings.dark;
    search(&mut h, "theme");
    enter(&mut h);
    assert_ne!(h.state().ws.settings.dark, dark);
    search(&mut h, "new folder");
    h.key_press(Key::ArrowUp);
    enter(&mut h);
    assert!(h.state().ws.items.iter().chain(h.state().ws.items.iter().flat_map(|n| if let Node::Folder(f) = n { f.items.iter() } else { [].iter() })).count() > 0);
    h.key_press(Key::Escape);
    h.run_steps(3);

    // O que não existe pode ser criado com o nome digitado.
    search(&mut h, "Estornar cobrança");
    enter(&mut h);
    assert_eq!(active(&h).name, "Estornar cobrança");

    // Um cURL colado, com quebras de linha, sai para a rede.
    search(&mut h, "");
    h.event(Event::Paste(format!("curl -X POST 'http://127.0.0.1:{port}/colado' \\\n  -H 'Content-Type: application/json' \\\n  -d '{{\"a\": 1}}'")));
    h.run_steps(4);
    shot(&mut h, "comandos-curl");
    enter(&mut h);
    wait(&mut h, "resposta", |h| h.query_by_label("200 OK").is_some());
    assert_eq!((active(&h).method.as_str(), active(&h).body.text.as_str()), ("POST", "{\"a\": 1}"));
}

#[test]
fn grpc_from_the_server_to_the_answer() {
    let address = support::server(support::Reflection::V1);
    let request = Request { name: "New gRPC request".into(), protocol: Protocol::Grpc, url: "{{host}}".into(), headers: vec![KeyValue::new("x-quem", "ana")], ..Default::default() };
    let id = request.id;
    let ws = Workspace { items: vec![Node::Request(Box::new(request))], globals: vec![KeyValue::new("host", &address)], open_tabs: vec![id], active_tab: Some(id), ..Default::default() };
    let (mut h, dir) = start(Some(ws));
    assert!(h.query_by_label("Params").is_none() && h.query_by_label("Metadata (1)").is_some());
    shot(&mut h, "grpc-0");
    click(&mut h, "Load methods");
    wait(&mut h, "os métodos", |h| h.query_by_label("Buscar").is_some());
    shot(&mut h, "grpc-1-metodos");
    click(&mut h, "Buscar");
    let r = active(&h);
    assert_eq!((r.name.as_str(), r.proto.method.as_str()), ("Buscar", "loja.v1.Pedidos/Buscar"));
    assert_eq!(r.body.text, "{\n  \"codigo\": \"\",\n  \"quantos\": 0\n}");
    click(&mut h, "Acompanhar");
    click(&mut h, "Buscar");
    assert_eq!(active(&h).name, "Buscar", "o nome segue o método enquanto a pessoa não escolhe outro");

    replace(&mut h, "Message", "{\"codigo\": \"a1\", \"quanto\": 1}");
    h.run_steps(3);
    assert!(h.query_by_label_contains("quanto").is_some(), "o erro aparece antes de enviar");
    shot(&mut h, "grpc-2-erro");
    replace(&mut h, "Message", "{\n  \"codigo\": \"a1\"\n}");
    click(&mut h, "Send");
    wait(&mut h, "a resposta", |h| h.state().ws.history.first().is_some_and(|e| e.status == Some(0)));
    h.run_steps(4);
    shot(&mut h, "grpc-3-resposta");
    assert!(h.query_by_label("0 OK").is_some());

    // Os campos de um tipo, e os dos tipos dentro dele.
    h.get_all_by_label("Pedido").last().unwrap().click();
    h.run_steps(4);
    shot(&mut h, "grpc-4-tipo");
    click(&mut h, "Situacao");
    assert!(h.query_by_label("ENTREGUE").is_some());
    click(&mut h, "Back");
    click(&mut h, "Back");

    click(&mut h, "Conversar");
    replace(&mut h, "Message", "{\"texto\": \"oi\"}");
    click(&mut h, "Send");
    wait(&mut h, "o eco", |h| h.query_by_label_contains("OI").is_some());
    replace(&mut h, "Message", "{\"texto\": \"mais uma\"}");
    click(&mut h, "Send message");
    wait(&mut h, "o segundo eco", |h| h.query_by_label_contains("MAIS UMA").is_some());
    shot(&mut h, "grpc-5-conversa");
    click(&mut h, "Finish");
    wait(&mut h, "o fim", |h| h.query_by_label("0 OK").is_some());
    shot(&mut h, "grpc-6-fim");
    h.state_mut().ws.settings.dark = false;
    h.state_mut().ws.settings.side_by_side = true;
    h.run_steps(4);
    shot(&mut h, "grpc-7-claro");

    // O que o servidor contou continua depois de reabrir.
    h.state_mut().save_now();
    let app = App::new(&dir.0).unwrap();
    assert!(app.ws.servers.get(&format!("http://{address}")).is_some());
}

#[test]
fn protobuf_body_and_files() {
    let port = server();
    let request = Request { name: "Corpo".into(), method: "POST".into(), url: format!("http://127.0.0.1:{port}/p"), body: Body { mode: BodyMode::Protobuf, ..Default::default() }, ..Default::default() };
    let id = request.id;
    let ws = Workspace { items: vec![Node::Request(Box::new(request))], open_tabs: vec![id], active_tab: Some(id), ..Default::default() };
    let (mut h, dir) = start(Some(ws));
    click(&mut h, "Body (Protobuf)");
    shot(&mut h, "pb-0");
    let files = dir.0.join("protos");
    std::fs::create_dir_all(files.join("comum")).unwrap();
    std::fs::write(files.join("loja.proto"), support::LOJA).unwrap();
    std::fs::write(files.join("comum/dinheiro.proto"), support::DINHEIRO).unwrap();
    // Soltar o arquivo na janela: o que ele importa vem junto, e a request aberta passa a usá-lo.
    h.input_mut().dropped_files.push(egui::DroppedFile { path: Some(files.join("loja.proto")), ..Default::default() });
    wait(&mut h, "os arquivos", |h| h.state().ws.protos.len() == 1);
    h.run_steps(3);
    assert_eq!(active(&h).proto.set, Some(h.state().ws.protos[0].id));
    assert_eq!(h.state().ws.protos[0].files.len(), 2);
    click(&mut h, "Message in the body");
    click(&mut h, "loja.v1.Item");
    assert_eq!(active(&h).body.text, "{\n  \"nome\": \"\",\n  \"quantidade\": 0\n}");
    click(&mut h, "Message in the response");
    shot(&mut h, "pb-1-tipos");
    h.get_all_by_label("loja.v1.Pedido").last().unwrap().click();
    h.run_steps(4);
    assert_eq!(active(&h).proto.response, "loja.v1.Pedido");
    // Este servidor responde JSON, que aparece como veio.
    click(&mut h, "Send");
    wait(&mut h, "a resposta", |h| h.state().ws.history.first().is_some_and(|e| e.status == Some(200)));
    shot(&mut h, "pb-2-resposta");
    click(&mut h, "Preview");
    shot(&mut h, "pb-3-previa");

    h.key_press_modifiers(Modifiers::COMMAND, Key::P);
    h.run_steps(4);
    h.event(Event::Text("see the .proto".into()));
    h.run_steps(4);
    h.key_press(Key::Enter);
    h.run_steps(5);
    shot(&mut h, "pb-4-arquivos");
    assert!(h.query_by_label("2 files · 1 service").is_some());
}

#[test]
fn the_environment_list_shows_more_and_says_so() {
    let named = |n: usize| (1..=n).map(|i| Environment { name: format!("Ambiente {i}"), ..Default::default() }).collect::<Vec<_>>();
    let (mut h, _d) = start(Some(Workspace { environments: named(1), ..Default::default() }));
    let open = |h: &mut Harness<App>| {
        h.get_all_by_role(Role::ComboBox).find(|n| n.accesskit_node().value().as_deref() == Some("No environment")).unwrap().click();
        h.run_steps(8);
    };
    open(&mut h);
    shot(&mut h, "amb-1");
    h.key_press(Key::Escape);
    h.run_steps(4);
    // Criados depois de a lista já ter sido aberta.
    let some = named(8);
    h.state_mut().ws.environments = some.clone();
    h.run_steps(4);
    open(&mut h);
    shot(&mut h, "amb-8");
    // Um clique de verdade: só funciona no que está à vista.
    let at = h.get_by_label("Ambiente 8").rect().center();
    drag(&mut h, at, at, 2);
    assert_eq!(h.state().ws.active_env, Some(some[7].id));
    h.state_mut().ws.active_env = None;
    let many = named(40);
    h.state_mut().ws.environments = many.clone();
    h.run_steps(4);
    open(&mut h);
    shot(&mut h, "amb-40");
    h.key_press(Key::Escape);
    h.run_steps(4);
    // Com um do fim escolhido, a lista abre nele.
    h.state_mut().ws.active_env = Some(many[30].id);
    h.run_steps(4);
    h.get_all_by_role(Role::ComboBox).find(|n| n.accesskit_node().value().as_deref() == Some("Ambiente 31")).unwrap().click();
    h.run_steps(30);
    shot(&mut h, "amb-31");
    let at = h.get_by_label("Ambiente 33").rect().center();
    drag(&mut h, at, at, 2);
    h.run_steps(4);
    assert_eq!(h.state().ws.active_env, Some(many[32].id));
    assert!(h.query_by_label("Ambiente 34").is_none(), "escolher fecha a lista");
}

#[test]
fn a_new_version_is_announced_until_skipped() {
    let (mut h, dir) = start(Some(sample(1)));
    assert!(h.query_by_label("Update").is_none() && h.state().ws.settings.check_updates);
    h.state_mut().latest = Some("9.1.0".into());
    h.run_steps(3);
    shot(&mut h, "versao-barra");
    click(&mut h, "Update");
    assert!(h.query_by_label("Version 9.1.0 is available").is_some());
    shot(&mut h, "versao");
    click(&mut h, "Download");
    assert!(h.query_by_label("Version 9.1.0 is available").is_none());
    click(&mut h, "Update");
    click(&mut h, "Skip this version");
    assert!(h.query_by_label("Update").is_none());
    h.state_mut().save_now();
    assert_eq!(App::new(&dir.0).unwrap().ws.settings.skipped_version, "9.1.0");
    // A seguinte aparece.
    h.state_mut().latest = Some("9.2.0".into());
    h.run_steps(3);
    assert!(h.query_by_label("Update").is_some());
    click(&mut h, "Settings");
    shot(&mut h, "versao-config");
}

/// Responde conforme o caminho: uma página, um CSV, um Markdown ou uma imagem.
fn pages_server() -> u16 {
    use base64::Engine;
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let mut png = std::io::Cursor::new(vec![]);
    image::RgbImage::from_fn(240, 90, |x, y| image::Rgb([x as u8, (y * 2) as u8, 160])).write_to(&mut png, image::ImageFormat::Png).unwrap();
    let png = png.into_inner();
    let inside = base64::engine::general_purpose::STANDARD.encode(&png);
    let html = format!(
        "<!doctype html><html><head><title>Loja do Bread</title><style>h1{{color:red}}</style></head><body><h1>Pedido <em>1042</em> confirmado</h1>\
        <p>Olá, <b>Ana</b>! Seu pedido saiu às <code>14:30</code>. Acompanhe em <a href='/pedidos/1042'>esta página</a> ou fale com a <a href='https://ajuda.exemplo.com'>central de ajuda</a>.</p>\
        <h2>Itens</h2><table><tr><th>Produto<th>Quantidade<th>Preço<tr><td>Café em grãos, torra média<td>2<td>R$ 59,80<tr><td>Filtro de papel<td>1<td>R$ 7,90</table>\
        <h3>Próximos passos</h3><ul><li>Separação<li>Envio<ol><li>Coleta<li>Entrega</ol></ul><blockquote>Guarde este e-mail: ele é o seu comprovante.</blockquote>\
        <img src='data:image/png;base64,{inside}'><img src='/logo.png' alt='Logo da loja'><pre>GET /pedidos/1042\nAccept: text/html</pre><script>document.write('não aparece')</script>{}</body></html>",
        "<p>Uma linha de rodapé.</p>".repeat(400)
    );
    std::thread::spawn(move || {
        for s in l.incoming() {
            let mut s = s.unwrap();
            let mut buf = [0; 4096];
            let n = s.read(&mut buf).unwrap_or(0);
            let request = String::from_utf8_lossy(&buf[..n]).into_owned();
            let path = request.split(' ').nth(1).unwrap_or_default().to_owned();
            let cookie = request.lines().find_map(|l| l.strip_prefix("cookie: ").or_else(|| l.strip_prefix("Cookie: "))).unwrap_or("nenhum").to_owned();
            let extra = if path == "/login" { "Set-Cookie: sessao=abc123; Path=/; HttpOnly\r\nSet-Cookie: tema=escuro; Path=/; Max-Age=7200\r\n" } else { "" };
            let (kind, body) = match path.as_str() {
                "/html" => ("text/html; charset=utf-8", html.clone().into_bytes()),
                "/csv" => ("text/csv", "nome;cidade;total\nAna;São Paulo;12,50\nBia;\"Rio; centro\";8,00\n".as_bytes().to_vec()),
                "/md" => ("text/markdown", b"# Requester\n\nUm cliente **nativo** de APIs.\n\n1. Baixe\n2. Instale\n\n```\nrequester test\n```\n".to_vec()),
                "/png" => ("image/png", png.clone()),
                "/json" => ("application/json", br#"{"loja":"Bread","itens":[{"id":7,"nome":"Cafe","preco":29.9},{"id":8,"nome":"Filtro","preco":7.9},{"id":9,"nome":"Caneca","preco":45}]}"#.to_vec()),
                "/login" => ("text/plain", b"ok".to_vec()),
                "/eco" => ("text/plain", format!("cookies: {cookie}").into_bytes()),
                "/spa" => ("text/html", b"<div id=root></div><script src=/app.js></script>".to_vec()),
                _ => ("text/plain", "uma linha bem comprida ".repeat(40).into_bytes()),
            };
            let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            let _ = s.write_all(&body);
        }
    });
    port
}

fn opened(h: &mut Harness<App>) -> Option<String> {
    h.output().platform_output.commands.iter().find_map(|c| match c {
        egui::OutputCommand::OpenUrl(u) => Some(u.url.clone()),
        _ => None,
    })
}

#[test]
fn responses_as_pages() {
    let port = pages_server();
    let request = Request { name: "Página".into(), url: format!("http://127.0.0.1:{port}/html"), ..Default::default() };
    let id = request.id;
    let ws = Workspace { items: vec![Node::Request(Box::new(request))], open_tabs: vec![id], active_tab: Some(id), ..Default::default() };
    let (mut h, _d) = start(Some(ws));
    h.state_mut().ws.settings.side_by_side = true;
    h.run_steps(3);
    let go = |h: &mut Harness<App>, path: &str| {
        let mut r = active(h);
        r.url = format!("http://127.0.0.1:{port}/{path}");
        h.state_mut().ws.edit(r);
        let before = h.state().ws.history.len();
        click(h, "Send");
        wait(h, path, |h| h.state().ws.history.len() > before && h.query_by_label("Save to a file").is_some());
        h.run_steps(5);
    };
    // Os botões da resposta ficam à direita dos da request.
    let toggle = |h: &mut Harness<App>| {
        h.get_all_by_label("Preview").max_by(|a, b| a.rect().left().total_cmp(&b.rect().left())).unwrap().click();
        h.run_steps(5);
    };
    go(&mut h, "html");
    assert!(h.query_by_label("Find in response").is_some(), "começa no texto original");
    toggle(&mut h);
    shot(&mut h, "pagina-html");
    assert!(h.query_by_label("Pedido 1042 confirmado").is_some() && h.query_by_label("Café em grãos, torra média").is_some());
    assert!(h.query_by_label_contains("não aparece").is_none());
    // O link do meio do texto, com o endereço completo.
    let text = h.get_by_label_contains("Olá, Ana").rect();
    let mut found = None;
    for x in (0..text.width() as i32).step_by(6) {
        let at = text.left_top() + egui::vec2(x as f32, 10.0);
        h.event(Event::PointerMoved(at));
        h.step();
        for pressed in [true, false] {
            h.event(Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
            h.step();
            found = found.or(opened(&mut h));
        }
        if found.is_some() {
            break;
        }
    }
    assert_eq!(found, Some(format!("http://127.0.0.1:{port}/pedidos/1042")));
    // Rolar até o fim, com alturas medidas aos poucos.
    h.event(Event::PointerMoved(egui::pos2(1000.0, 500.0)));
    for _ in 0..80 {
        h.event(Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0.0, -400.0), modifiers: Modifiers::NONE });
        h.step();
    }
    h.run_steps(20);
    shot(&mut h, "pagina-fim");
    assert!(h.query_by_label("Pedido 1042 confirmado").is_none() && h.query_all_by_label("Uma linha de rodapé.").count() > 5);

    h.get_by_label("Open in the browser").click();
    h.step();
    let url = opened(&mut h).or_else(|| { h.step(); opened(&mut h) }).expect("endereço");
    assert!(url.starts_with("http://127.0.0.1:") && !url.contains(&port.to_string()), "{url}");

    // Continua como página ao enviar de novo.
    for (path, shown) in [("csv", "Rio; centro"), ("md", "requester test"), ("spa", "This page has no text")] {
        go(&mut h, path);
        shot(&mut h, &format!("pagina-{path}"));
        assert!(h.query_all_by_label(shown).count() > 0, "{path}");
    }
    go(&mut h, "txt");
    assert!(h.get_by_label_contains("uma linha bem comprida").rect().height() > 40.0, "quebra as linhas");
    go(&mut h, "png");
    shot(&mut h, "pagina-png");
    assert!(h.query_by_label_contains("240 × 90").is_some());
}

#[test]
fn json_filter_and_cookies() {
    let port = pages_server();
    let request = Request { name: "Loja".into(), url: format!("http://127.0.0.1:{port}/json"), ..Default::default() };
    let id = request.id;
    let ws = Workspace { items: vec![Node::Request(Box::new(request))], open_tabs: vec![id], active_tab: Some(id), ..Default::default() };
    let (mut h, _d) = start(Some(ws));
    h.state_mut().ws.settings.side_by_side = true;
    h.run_steps(3);
    let go = |h: &mut Harness<App>, path: &str| {
        let mut r = active(h);
        r.url = format!("http://127.0.0.1:{port}/{path}");
        h.state_mut().ws.edit(r);
        let before = h.state().ws.history.len();
        click(h, "Send");
        wait(h, path, |h| h.state().ws.history.len() > before && h.query_by_label("Save to a file").is_some());
        h.run_steps(5);
    };
    let filter = "Filter the JSON by path";
    go(&mut h, "json");
    assert!(h.query_by_label_contains("\"Filtro\"").is_some());
    type_in(&mut h, filter, "$.itens[?(@.preco > 10)].nome");
    shot(&mut h, "filtro-json");
    assert!(h.query_by_label_contains("\"Cafe\"").is_some() && h.query_by_label_contains("\"Caneca\"").is_some());
    assert!(h.query_by_label_contains("\"Filtro\"").is_none() && h.query_by_label_contains("loja").is_none());
    replace(&mut h, filter, "$.itens[");
    assert!(h.query_by_label_contains("invalid path at character 9").is_some());
    replace(&mut h, filter, "$.nada");
    assert!(h.query_by_label("Nothing at this path.").is_some());
    // Vale também ao enviar de novo.
    replace(&mut h, filter, "$..id");
    go(&mut h, "json");
    assert!(h.query_by_label_contains("\"Cafe\"").is_none() && h.query_by_label_contains("8,").is_some());

    go(&mut h, "login");
    h.key_press_modifiers(Modifiers::COMMAND, Key::P);
    h.run_steps(4);
    h.event(Event::Text("edit and delete cookies".into()));
    h.run_steps(4);
    h.key_press(Key::Enter);
    h.run_steps(5);
    shot(&mut h, "cookies");
    assert!(h.query_by_label("sessao").is_some() && h.query_by_label("tema").is_some());
    assert!(h.query_by_label_contains("Session · HttpOnly").is_some() && h.query_by_label_contains("Expires in 2 h").is_some());
    // Edita um valor e apaga o outro.
    h.get_all_by_role(Role::TextInput).find(|n| n.value().as_deref() == Some("abc123")).unwrap().focus();
    h.run_steps(2);
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.event(Event::Text("trocado".into()));
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(4);
    h.get_by_label("Delete tema").click();
    h.run_steps(4);
    assert!(h.query_by_label("tema").is_none());
    h.key_press(Key::Escape);
    h.run_steps(4);
    go(&mut h, "eco");
    assert!(h.query_by_label_contains("cookies: sessao=trocado").is_some(), "o valor novo foi enviado");
}
