//! A LLM cria, lê, altera e envia, com o app fechado, aberto e pelo executável.

mod support;

use requester::mcp::{Server, lock, serve};
use requester::model::*;
use requester::ui::App;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Devolve o que recebeu. `/login` dá um token; `/stream` nunca termina; `/big` é grande.
fn server() -> String {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    std::thread::spawn(move || {
        for s in l.incoming() {
            std::thread::spawn(move || {
                let mut s = s.unwrap();
                s.set_read_timeout(Some(Duration::from_millis(80))).unwrap();
                let (mut all, mut buf) = (vec![], [0; 4096]);
                while let Ok(n @ 1..) = s.read(&mut buf) {
                    all.extend(&buf[..n]);
                }
                let text = String::from_utf8_lossy(&all).into_owned();
                if text.contains(" /stream ") {
                    let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\ndata: um\n\n");
                    std::thread::sleep(Duration::from_secs(20));
                    return;
                }
                let body = match () {
                    _ if text.contains(" /login ") => json!({"access_token": "TOKEN-DO-SERVIDOR", "user": "ana"}).to_string(),
                    _ if text.contains(" /big ") => json!({"items": vec!["x".repeat(30_000), "fim".into()]}).to_string(),
                    _ => json!({"eco": text}).to_string(),
                };
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nSet-Cookie: s=BISCOITO\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            });
        }
    });
    url
}

fn data(ws: &Workspace) -> Dir {
    let dir = Dir(std::env::temp_dir().join(format!("requester-mcp-{}", uuid::Uuid::new_v4())));
    std::fs::create_dir_all(&dir.0).unwrap();
    std::fs::write(dir.0.join("workspace.json"), serde_json::to_vec(ws).unwrap()).unwrap();
    dir
}
fn saved(dir: &Dir) -> Workspace {
    serde_json::from_slice(&std::fs::read(dir.0.join("workspace.json")).unwrap()).unwrap()
}
fn ok(s: &Server, tool: &str, a: Value) -> Value {
    let text = s.call(tool, &a).unwrap_or_else(|e| panic!("{tool}: {e}"));
    serde_json::from_str(&text).unwrap_or(Value::String(text))
}
fn err(s: &Server, tool: &str, a: Value) -> String {
    s.call(tool, &a).expect_err(tool)
}

fn sample(url: &str) -> Workspace {
    let env = Environment {
        name: "Dev".into(),
        variables: vec![KeyValue::new("host", url), KeyValue::new("token", "SEGREDO-DA-VARIAVEL")],
        ..Default::default()
    };
    let r = Request {
        name: "Antiga".into(),
        url: format!("{url}/x?api_key=SEGREDO-NA-URL&a=1"),
        params: vec![KeyValue::new("api_key", "SEGREDO-NA-URL"), KeyValue::new("a", "1")],
        headers: vec![KeyValue::new("X-Api-Key", "SEGREDO-NO-HEADER"), KeyValue::new("Accept", "*/*")],
        auth: Auth { kind: AuthKind::Basic, username: "ana".into(), password: "SENHA-SECRETA".into(), ..Default::default() },
        ..Default::default()
    };
    Workspace {
        items: vec![Node::Folder(Folder { name: "Loja".into(), items: vec![Node::Request(Box::new(r))], ..Default::default() })],
        active_env: Some(env.id),
        environments: vec![env],
        ..Default::default()
    }
}

/// O mesmo roteiro vale para o app aberto e fechado.
fn scenario(s: &Server, read: &dyn Fn() -> Workspace) {
    let list = ok(s, "list_requests", json!({}));
    assert!(list.as_str().unwrap().contains("GET Loja/Antiga") && !list.to_string().contains("SEGREDO"), "{list}");

    // Criar com pastas novas, corpo em objeto e variáveis.
    let made = ok(s, "create_request", json!({
        "name": "Login", "folder": "Loja/Contas", "method": "post", "url": "{{host}}/login",
        "body": {"type": "json", "content": {"user": "ana"}}, "post_response_script": "pm.test('ok', () => pm.expect(pm.response.code).to.equal(200)); pm.environment.set('visto', 'sim')"
    }));
    assert_eq!((made["path"].as_str(), made["method"].as_str()), (Some("Loja/Contas/Login"), Some("POST")));
    ok(s, "update_folder", json!({"folder": "Loja/Contas", "auth": {"type": "bearer", "token": "{{token}}"}, "variables": {"v": "1"}}));
    ok(s, "create_request", json!({"name": "Perfil", "folder": "Loja/Contas", "url": "{{host}}/me/:id?q={{v}}", "path_params": {"id": "7"}, "headers": {"X-Sessao": "{{$response(Login, $.access_token)}}"}}));

    // Enviar: herda a autenticação, envia o Login antes e não mostra segredo nenhum.
    let sent = ok(s, "send_request", json!({"request": "Perfil"}));
    let text = sent.to_string();
    assert_eq!(sent["status"], 200, "{text}");
    assert!(text.contains("GET /me/7?q=1") && text.contains("[hidden]"), "{text}");
    assert!(!["SEGREDO", "TOKEN-DO", "BISCOITO"].iter().any(|t| text.contains(t)), "{text}");
    let login = ok(s, "send_request", json!({"request": "Loja/Contas/Login"}));
    assert_eq!((&login["tests"][0]["status"], login["body"].as_str().unwrap()), (&json!("passed"), r#"{"access_token":"[hidden]","user":"ana"}"#));
    assert_eq!(ok(s, "get_response", json!({"request": "Login", "path": "$.user"}))["body"], "ana");
    assert_eq!(ok(s, "get_response", json!({"request": "Login", "path": "$.access_token"}))["body"], "[hidden]");
    let ws = read();
    assert!(ws.environments[0].variables.iter().any(|v| v.key == "visto"));
    assert_eq!(ws.history.len(), 3);

    // Alterar sem perder segredos que ela nem viu.
    let seen = ok(s, "get_request", json!({"request": "Antiga"}));
    assert!(!seen.to_string().contains("SEGREDO") && !seen.to_string().contains("SENHA"), "{seen}");
    let url = seen["url"].as_str().unwrap().replace("a=1", "a=2").replace("/x", "/y");
    ok(s, "update_request", json!({"request": "Antiga", "url": url, "headers": {"accept": "text/plain", "X-Api-Key": "[hidden]", "Novo": "1"}, "auth": {"type": "basic", "username": "bia", "password": "[hidden]"}}));
    let ws = read();
    let Some(Node::Folder(f)) = ws.items.first() else { panic!() };
    let Node::Request(r) = &f.items[0] else { panic!() };
    assert!(r.url.ends_with("/y?api_key=SEGREDO-NA-URL&a=2"), "{}", r.url);
    assert_eq!(r.headers, [KeyValue::new("X-Api-Key", "SEGREDO-NO-HEADER"), KeyValue::new("Accept", "text/plain"), KeyValue::new("Novo", "1")]);
    assert_eq!((r.auth.username.as_str(), r.auth.password.as_str()), ("bia", "SENHA-SECRETA"));
    // O servidor ecoa tudo, inclusive o Basic em base64.
    let text = ok(s, "send_request", json!({"request": "Antiga"})).to_string();
    assert!(!["SEGREDO", "SENHA", "YmlhOlNFTkhB"].iter().any(|t| text.contains(t)), "{text}");

    // Respostas sem fim e grandes.
    ok(s, "create_request", json!({"name": "Eventos", "url": "{{host}}/stream"}));
    let cut = ok(s, "send_request", json!({"request": "Eventos", "timeout_seconds": 1}));
    assert!(cut["timed_out"].is_string() && cut["body"].as_str().unwrap().contains("data: um"), "{cut}");
    ok(s, "create_request", json!({"name": "Grande", "url": "{{host}}/big"}));
    let big = ok(s, "send_request", json!({"request": "Grande"}));
    assert_eq!(big["body"].as_str().unwrap().len(), 20_000);
    assert!(ok(s, "get_response", json!({"request": "Grande", "offset": 20_000}))["body"].as_str().unwrap().ends_with("\"fim\"]}"));

    // Variáveis, importação e exclusão.
    ok(s, "set_variables", json!({"environment": "Prod", "variables": {"host": "https://p"}}));
    ok(s, "set_variables", json!({"variables": {"g": "1"}}));
    let vars = ok(s, "list_variables", json!({}));
    assert_eq!((&vars["active_environment"], &vars["environments"][0]["variables"][1]["value"], &vars["globals"][0]["name"]), (&json!("Dev"), &json!("[hidden]"), &json!("g")));
    ok(s, "activate_environment", json!({"environment": "Prod"}));
    assert_eq!(read().active_environment().unwrap().name, "Prod");
    ok(s, "import_collection", json!({"folder": "Importadas", "text": r#"{"openapi":"3.0.0","info":{"title":"T"},"servers":[{"url":"https://h"}],"paths":{"/a":{"get":{"summary":"Lista"}}}}"#}));
    assert!(ok(s, "list_requests", json!({"query": "lista"})).as_str().unwrap().contains("Importadas/"));
    ok(s, "create_from_curl", json!({"curl": "curl -X PUT https://h/z -H 'A: b'", "name": "Do cURL"}));
    assert_eq!(ok(s, "delete_item", json!({"item": "Loja"}))["requests"], 3);
    assert!(!ok(s, "list_requests", json!({})).to_string().contains("Loja"));

    // Erros que ensinam, sem mudar nada.
    let before = read();
    for (tool, a, text) in [
        ("get_request", json!({"request": "Nada"}), "no saved request"),
        ("create_request", json!({"name": "x"}), "url is required"),
        ("create_request", json!({"name": "x", "url": "h", "metodo": "GET"}), "Unknown field metodo"),
        ("create_request", json!({"name": "x", "url": "h", "auth": {"type": "oauth"}}), "must be one of"),
        ("create_request", json!({"name": "x", "url": "h", "headers": {"Authorization": "[hidden]"}}), "no stored value"),
        ("create_request", json!({"name": "x", "url": "h", "body": {"type": "json", "content": "[hidden]"}}), "placeholder"),
        ("create_from_curl", json!({"curl": "curl https://h -F a=@/etc/passwd"}), "cannot choose files"),
        ("activate_environment", json!({"environment": "Nada"}), "There are: Dev, Prod"),
        ("import_collection", json!({"file": "/nada.json"}), "Could not read"),
        ("apagar_tudo", json!({}), "Unknown tool"),
    ] {
        let e = err(s, tool, a);
        assert!(e.contains(text), "{tool}: {e}");
    }
    assert_eq!(read(), before);
}

#[test]
fn calls_a_grpc_server() {
    let dir = data(&sample("http://h"));
    let s = Server::new(dir.0.clone());
    let address = support::server(support::Reflection::V1);
    let off = support::server(support::Reflection::Off);
    let made = ok(&s, "create_request", json!({"name": "Pedido", "method": "gRPC", "url": address, "headers": {"x-quem": "ana"}}));
    assert_eq!(made["method"], "gRPC", "{made}");
    let list = ok(&s, "list_grpc_methods", json!({"request": "Pedido"}));
    assert!(list.as_str().unwrap().contains("loja.v1.Pedidos/Acompanhar (loja.v1.Busca) -> loja.v1.Pedido [server stream]"), "{list}");
    let one = ok(&s, "list_grpc_methods", json!({"request": "Pedido", "method": "loja.v1.Pedidos/Buscar"}));
    assert_eq!(one["example"], json!({"codigo": "", "quantos": 0}), "{one}");
    let seen = ok(&s, "update_request", json!({"request": "Pedido", "proto": {"method": "loja.v1.Pedidos/Buscar"}, "body": {"type": "json", "content": {"codigo": "k"}}}));
    assert_eq!((&seen["proto"]["method"], &seen["method"]), (&json!("loja.v1.Pedidos/Buscar"), &json!("gRPC")), "{seen}");
    let sent = ok(&s, "send_request", json!({"request": "Pedido"}));
    assert_eq!(sent["status"], 0, "{sent}");
    assert!(sent["body"].as_str().unwrap().contains("\"codigo\":\"k\""), "{sent}");
    // Uma conversa termina sozinha: não há quem a encerre.
    ok(&s, "update_request", json!({"request": "Pedido", "proto": {"method": "loja.v1.Pedidos/Conversar"}, "body": {"content": {"texto": "oi"}}}));
    let sent = ok(&s, "send_request", json!({"request": "Pedido", "timeout_seconds": 10}));
    assert!(sent["timed_out"].is_null() && sent["body"].as_str().unwrap().contains("OI"), "{sent}");

    // Sem reflexão, com os arquivos.
    ok(&s, "update_request", json!({"request": "Pedido", "url": off}));
    assert!(err(&s, "list_grpc_methods", json!({"request": "Pedido"})).contains(".proto"));
    let files = dir.0.join("protos/comum");
    std::fs::create_dir_all(&files).unwrap();
    std::fs::write(files.join("dinheiro.proto"), support::DINHEIRO).unwrap();
    std::fs::write(dir.0.join("protos/loja.proto"), support::LOJA).unwrap();
    let a = requester::ui::llm::read_files("import_collection", &json!({"file": dir.0.join("protos")})).unwrap();
    let got = ok(&s, "import_collection", a);
    assert_eq!(got["proto_files"], json!(["protos"]), "{got}");
    assert!(err(&s, "update_request", json!({"request": "Pedido", "proto": {"files": "x"}})).contains("protos"));
    ok(&s, "update_request", json!({"request": "Pedido", "proto": {"files": "protos", "method": "loja.v1.Pedidos/Buscar"}, "body": {"content": {"codigo": "w"}}}));
    assert_eq!(ok(&s, "send_request", json!({"request": "Pedido"}))["status"], 0);
    // Voltar para HTTP.
    assert_eq!(ok(&s, "update_request", json!({"request": "Pedido", "method": "GET", "url": "https://h"}))["method"], "GET");
}

#[test]
fn with_the_app_closed() {
    let dir = data(&sample(&server()));
    scenario(&Server::new(dir.0.clone()), &|| saved(&dir));
}

#[test]
fn with_the_app_open() {
    let dir = data(&sample(&server()));
    let app = Arc::new(Mutex::new(App::new(&dir.0).unwrap()));
    serve(app.clone(), egui::Context::default(), &dir.0).unwrap();
    // Nenhum quadro é desenhado: é o caso da janela escondida.
    scenario(&Server::new(dir.0.clone()), &|| saved(&dir));
    assert_eq!(lock(&app).ws.items, saved(&dir).items, "a pessoa vê as mudanças na janela");
}

#[test]
fn unsaved_edits_of_the_user_survive() {
    let mut ws = sample("http://h");
    let mut ids = vec![];
    ws.items[0].request_ids(&mut ids);
    ws.open_tabs = ids.clone();
    let dir = data(&ws);
    let app = Arc::new(Mutex::new(App::new(&dir.0).unwrap()));
    serve(app.clone(), egui::Context::default(), &dir.0).unwrap();
    let mut draft = ws.request(ids[0]).unwrap().clone();
    draft.description = "da pessoa".into();
    lock(&app).ws.edit(draft);
    let s = Server::new(dir.0.clone());
    ok(&s, "update_request", json!({"request": "Antiga", "name": "Nova"}));
    let app = lock(&app);
    let (now, stored) = (app.ws.current(ids[0]).unwrap(), app.ws.request(ids[0]).unwrap());
    assert_eq!((now.name.as_str(), now.description.as_str()), ("Nova", "da pessoa"));
    assert_eq!((stored.name.as_str(), stored.description.as_str()), ("Nova", ""));
}

#[test]
fn settings_decide_what_the_llm_gets() {
    let mut ws = sample("http://h");
    ws.settings.mcp_secrets = true;
    let dir = data(&ws);
    assert!(ok(&Server::new(dir.0.clone()), "get_request", json!({"request": "Antiga"})).to_string().contains("SENHA-SECRETA"));
    ws.settings.mcp = false;
    let dir = data(&ws);
    for (tool, a) in [("list_requests", json!({})), ("send_request", json!({"request": "Antiga"}))] {
        assert!(err(&Server::new(dir.0.clone()), tool, a).contains("turned off"));
    }
}

#[test]
fn speaks_the_protocol() {
    let dir = data(&sample(&server()));
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_requester"))
        .arg("mcp")
        .env("REQUESTER_DATA_DIR", &dir.0)
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut ask = |m: Value| -> Value {
        writeln!(input, "{m}").unwrap();
        serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap()
    };
    let hello = ask(json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}}));
    assert_eq!((&hello["id"], &hello["result"]["protocolVersion"]), (&json!(0), &json!("2025-06-18")));
    // A notificação não tem resposta: a próxima linha já é a da lista.
    writeln!(input, "{}", json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).unwrap();
    let mut ask = |m: Value| -> Value {
        writeln!(input, "{m}").unwrap();
        serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap()
    };
    let tools = ask(json!({"jsonrpc": "2.0", "id": "a", "method": "tools/list"}));
    assert!(tools["result"]["tools"].as_array().unwrap().iter().all(|t| t["inputSchema"]["type"] == "object"));
    let r = ask(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "get_request", "arguments": {"request": "Nada"}}}));
    assert_eq!(r["result"]["isError"], true);
    let r = ask(json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "send_request", "arguments": {"request": "Antiga"}}}));
    assert_eq!(r["result"]["isError"], false, "{r}");
    assert_eq!(ask(json!({"jsonrpc": "2.0", "id": 4, "method": "nada"}))["error"]["code"], -32601);
    drop(input);
    assert!(child.wait().unwrap().success());
}
