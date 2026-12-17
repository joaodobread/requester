//! gRPC e Protobuf contra servidores locais de verdade.

mod support;

use requester::engine::{Direction, Engine, Event, Job, WsCommand};
use requester::model::*;
use requester::prepare::{Prepared, prepare, prepare_reflection};
use requester::proto;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::sync::Arc;
use std::time::Duration;
use support::{Reflection, server};

fn request(address: &str, method: &str, body: &str) -> Request {
    let mut r = Request { protocol: Protocol::Grpc, url: address.into(), ..Default::default() };
    r.proto.method = format!("loja.v1.Pedidos/{method}");
    r.body.text = body.into();
    r
}

fn next(job: &Job) -> Event {
    job.events.recv_timeout(Duration::from_secs(10)).expect("evento")
}

#[derive(Default, Debug)]
struct Got {
    status: u16,
    reason: String,
    headers: Vec<(String, String)>,
    body: Value,
    messages: Vec<(bool, Value)>,
    notes: Vec<String>,
    url: String,
}

fn finish(job: &Job) -> Result<Got, String> {
    let mut got = Got::default();
    loop {
        match next(job) {
            Event::Head(h) => (got.status, got.reason, got.headers, got.url) = (h.status, h.reason, h.headers, h.url),
            Event::Chunk(c) => got.body = serde_json::from_slice(&c).unwrap(),
            Event::Done { .. } => return Ok(got),
            Event::Failed(e) => return Err(e),
            Event::WsMessage { direction, text, .. } => got.messages.push((direction == Direction::Sent, serde_json::from_str(&text).unwrap())),
            Event::Note(e) => got.notes.push(e),
            Event::Opened(_) => {}
            other => panic!("{other:?}"),
        }
    }
}

fn start(engine: &mut Engine, p: Prepared) -> Job {
    engine.send(p, &Settings::default(), Arc::new(|| ()))
}

fn run(ws: &Workspace, r: &Request) -> Result<Got, String> {
    let mut engine = Engine::new().unwrap();
    let job = start(&mut engine, prepare(ws, r)?);
    finish(&job)
}

#[test]
fn unary_through_reflection() {
    for mode in [Reflection::V1, Reflection::OnlyAlpha] {
        let ws = Workspace { globals: vec![KeyValue::new("cod", "a1")], ..Default::default() };
        let address = server(mode);
        let mut r = request(&format!("grpc://{address}"), "Buscar", "{\n  // o código\n  \"codigo\": \"{{cod}}\"\n}");
        r.headers = vec![KeyValue::new("X-Quem", "ana")];
        r.auth = Auth { kind: AuthKind::Bearer, token: "tk".into(), ..Default::default() };
        let got = run(&ws, &r).unwrap();
        assert_eq!((got.status, got.reason.as_str()), (0, "OK"));
        assert_eq!(got.body["codigo"], "a1");
        assert_eq!(got.body["situacao"], "PAGO");
        assert_eq!(got.body["total"], json!({"moeda": "BRL", "centavos": "1990"}), "veio de um arquivo importado");
        assert_eq!(got.body["criado_em"], "2026-01-02T03:04:05Z");
        assert_eq!(got.body["etiquetas"], json!({"quem": "ana", "token": "Bearer tk"}));
        assert!(got.headers.iter().any(|(k, v)| k == "x-servidor" && v == "teste") && got.headers.iter().any(|(k, v)| k == "x-fim" && v == "ok"), "{:?}", got.headers);
        assert!(got.url.ends_with("/loja.v1.Pedidos/Buscar"), "{}", got.url);
        assert!(got.messages.is_empty());
        // O que o servidor contou fica guardado.
        let known = ws.servers.get(&format!("http://{address}")).unwrap();
        assert_eq!(known.services.len(), 1, "a própria reflexão não aparece");
    }
}

#[test]
fn an_api_key_goes_as_metadata() {
    let mut r = request("h:1", "Buscar", "{}");
    r.auth = Auth { kind: AuthKind::ApiKey, key: "x-chave".into(), value: "v".into(), in_query: true, ..Default::default() };
    let p = prepare(&Workspace::default(), &r).unwrap();
    assert!(p.url.query().is_none() && p.headers.contains(&("x-chave".into(), "v".into())), "{:?}", p.headers);
}

#[test]
fn errors_come_with_their_details() {
    let ws = Workspace::default();
    let address = server(Reflection::V1);
    let got = run(&ws, &request(&address, "Buscar", r#"{"codigo": "some"}"#)).unwrap();
    assert_eq!((got.status, got.reason.as_str()), (5, "NOT_FOUND"));
    assert_eq!(got.body["message"], "pedido não existe");
    assert_eq!(got.body["details"][0]["field_violations"][0], json!({"field": "codigo", "description": "não existe"}), "{}", got.body);

    let e = run(&ws, &request(&address, "Buscar", r#"{"codigo": 1, "x": 2}"#)).unwrap_err();
    assert!(e.contains("loja.v1.Busca"), "{e}");
    let e = run(&ws, &request(&address, "Nada", "{}")).unwrap_err();
    assert!(e.contains("loja.v1.Pedidos/Nada"), "{e}");
    assert!(prepare(&ws, &Request { proto: Default::default(), ..request(&address, "", "") }).is_err());

    let off = server(Reflection::Off);
    let e = run(&ws, &request(&off, "Buscar", "{}")).unwrap_err();
    assert!(e.contains(".proto"), "{e}");
    let e = run(&ws, &request("127.0.0.1:1", "Buscar", "{}")).unwrap_err();
    assert!(e.contains("refused") && !e.contains("does not speak"), "{e}");
}

#[test]
fn a_server_that_is_not_grpc() {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = l.local_addr().unwrap().to_string();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let mut s = s.unwrap();
            let _ = s.read(&mut [0; 1024]);
            let _ = s.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        }
    });
    let e = run(&Workspace::default(), &request(&address, "Buscar", "{}")).unwrap_err();
    assert!(e.contains("does not speak gRPC"), "{e}");
}

#[test]
fn with_files_and_no_reflection() {
    let set = support::set();
    let ws = Workspace { protos: vec![Arc::new(set.clone())], ..Default::default() };
    let mut r = request(&server(Reflection::Off), "Buscar", r#"{"codigo": "z"}"#);
    r.proto.set = Some(set.id);
    assert_eq!(run(&ws, &r).unwrap().body["codigo"], "z");
    r.proto.set = Some(uuid::Uuid::new_v4());
    assert!(prepare(&ws, &r).unwrap_err().contains("gone"));
}

#[test]
fn streams() {
    let ws = Workspace::default();
    let address = server(Reflection::V1);
    let got = run(&ws, &request(&address, "Acompanhar", r#"{"quantos": 4}"#)).unwrap();
    assert_eq!(got.messages.len(), 5);
    assert_eq!(got.body.as_array().unwrap().iter().map(|v| v["codigo"].as_str().unwrap()).collect::<Vec<_>>(), ["p0", "p1", "p2", "p3"]);

    // Uma lista manda tudo e encerra.
    let got = run(&ws, &request(&address, "Importar", r#"[{"codigo": "a"}, {"codigo": "b"}]"#)).unwrap();
    assert_eq!(got.body, json!({"recebidos": 2, "codigos": ["a", "b"]}));

    // Uma por vez, com a pessoa encerrando.
    let mut engine = Engine::new().unwrap();
    let job = start(&mut engine, prepare(&ws, &request(&address, "Conversar", r#"{"texto": "oi"}"#)).unwrap());
    let mut seen = vec![];
    let until = |n: usize, seen: &mut Vec<String>| {
        while seen.len() < n {
            match next(&job) {
                Event::WsMessage { text, .. } => seen.push(serde_json::from_str::<Value>(&text).unwrap()["texto"].as_str().unwrap().to_owned()),
                Event::Opened(more) => assert!(more),
                other => panic!("{other:?}"),
            }
        }
    };
    until(2, &mut seen);
    job.ws.send(WsCommand::Send(r#"{"texto": "tchau"}"#.into())).unwrap();
    until(4, &mut seen);
    assert_eq!(seen, ["oi", "OI", "tchau", "TCHAU"]);
    job.ws.send(WsCommand::Send("{errado".into())).unwrap();
    assert!(matches!(next(&job), Event::Note(_)), "uma mensagem errada não derruba a conversa");
    job.ws.send(WsCommand::Close).unwrap();
    let got = finish(&job).unwrap();
    assert_eq!((got.status, got.body.as_array().unwrap().len()), (0, 2));

    // Sem ninguém para encerrar, termina sozinha.
    let mut p = prepare(&ws, &request(&address, "Conversar", r#"{"texto": "oi"}"#)).unwrap();
    let requester::prepare::Payload::Grpc(g) = &mut p.payload else { panic!() };
    g.once = true;
    assert_eq!(finish(&start(&mut engine, p)).unwrap().body, json!([{"texto": "OI"}]));
}

#[test]
fn a_silent_server_times_out() {
    let mut engine = Engine::new().unwrap();
    let settings = Settings { timeout_secs: 1, ..Default::default() };
    let p = prepare(&Workspace::default(), &request(&server(Reflection::V1), "Buscar", r#"{"codigo": "nunca"}"#)).unwrap();
    let e = finish(&engine.send(p, &settings, Arc::new(|| ()))).unwrap_err();
    assert!(e.contains("Timed out"), "{e}");
}

#[test]
fn asks_the_server_before_a_method_is_chosen() {
    let mut engine = Engine::new().unwrap();
    let ws = Workspace::default();
    let mut r = request(&server(Reflection::V1), "", "{isto ainda não é json");
    r.proto.method.clear();
    let p = prepare_reflection(&ws, &r).unwrap();
    let address = proto::address(&p.url);
    let (tx, rx) = std::sync::mpsc::channel();
    engine.fetcher(&ws.settings).reflect(p, ws.servers.clone(), move |r| tx.send(r).unwrap());
    rx.recv_timeout(Duration::from_secs(10)).unwrap().unwrap();
    assert_eq!(ws.servers.get(&address).unwrap().method("loja.v1.Pedidos/Importar").unwrap().kind(), "client stream");
}

/// Devolve em Protobuf o mesmo corpo que recebeu, ou um erro em JSON sem corpo.
fn http_server() -> String {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    std::thread::spawn(move || {
        for s in l.incoming() {
            let mut s = s.unwrap();
            s.set_read_timeout(Some(Duration::from_millis(80))).unwrap();
            let (mut all, mut buf) = (vec![], [0; 4096]);
            while let Ok(n @ 1..) = s.read(&mut buf) {
                all.extend(&buf[..n]);
            }
            let at = all.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
            let head = String::from_utf8_lossy(&all[..at]).to_lowercase();
            let (kind, body) = match () {
                _ if head.contains(" /lixo ") => ("application/x-protobuf", b"\xff\xff\xff".to_vec()),
                _ if head.contains("content-type: application/x-protobuf") && head.contains("accept: application/x-protobuf") => ("application/x-protobuf", all[at..].to_vec()),
                _ => ("application/json", br#"{"erro":"sem corpo"}"#.to_vec()),
            };
            let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            let _ = s.write_all(&body);
        }
    });
    url
}

#[test]
fn protobuf_over_http() {
    let set = support::set();
    let ws = Workspace { protos: vec![Arc::new(set.clone())], ..Default::default() };
    let url = http_server();
    let mut r = Request { method: "POST".into(), url: url.clone(), ..Default::default() };
    r.body = Body { mode: BodyMode::Protobuf, text: r#"{"codigo": "c", "itens": [{"nome": "Pão", "quantidade": 3}]}"#.into(), ..Default::default() };
    r.proto = proto::ProtoRef { set: Some(set.id), request: "loja.v1.Pedido".into(), response: "loja.v1.Pedido".into(), ..Default::default() };
    let got = run(&ws, &r).unwrap();
    assert_eq!((got.status, &got.body["itens"][0]), (200, &json!({"nome": "Pão", "quantidade": "3"})));

    let curl = requester::curl::generate(&prepare(&ws, &r).unwrap());
    assert!(curl.starts_with(r"printf '\012\001\143") && curl.contains("--data-binary @-"), "{curl}");

    // Sem mensagem não há corpo, e uma resposta em JSON continua como veio.
    r.proto.request.clear();
    assert_eq!(run(&ws, &r).unwrap().body, json!({"erro": "sem corpo"}));
    // O que não dá para ler aparece mesmo assim, com o aviso.
    r.url = format!("{url}/lixo");
    let mut engine = Engine::new().unwrap();
    let job = start(&mut engine, prepare(&ws, &r).unwrap());
    let (mut note, mut raw) = (String::new(), vec![]);
    loop {
        match next(&job) {
            Event::Note(n) => note = n,
            Event::Chunk(c) => raw = c,
            Event::Done { .. } => break,
            _ => {}
        }
    }
    assert!(note.contains("loja.v1.Pedido") && raw == b"\xff\xff\xff", "{note}");

    r.proto.request = "loja.v1.Pedido".into();
    r.body.text = r#"{"codigo": {{falta}}}"#.into();
    assert!(prepare(&ws, &r).unwrap_err().contains("falta"));
}

#[test]
fn grpcurl_command() {
    let mut r = request("https://h.com", "Importar", r#"[{"codigo": "it's"}, {"codigo": "b"}]"#);
    r.headers = vec![KeyValue::new("X-A", "1")];
    let curl = |r: &Request| requester::curl::generate(&prepare(&Workspace::default(), r).unwrap());
    let text = curl(&r);
    assert!(!text.contains("-plaintext") && text.contains("-H 'X-A: 1'") && text.ends_with("h.com:443 loja.v1.Pedidos/Importar"), "{text}");
    assert!(text.contains("{\"codigo\":\"it'\\''s\"}\n{\"codigo\":\"b\"}'"), "{text}");
    r.url = "localhost:50051".into();
    assert!(curl(&r).contains("-plaintext") && curl(&r).contains("localhost:50051 "));
    r.url = "api.x.com:443".into();
    assert!(!curl(&r).contains("-plaintext"));
}

#[test]
fn files_travel_with_the_requests() {
    use requester::interop;
    let set = support::set();
    let mut r = request("h", "Buscar", "{}");
    r.proto.set = Some(set.id);
    let node = Node::Request(Box::new(r.clone()));
    let ws = Workspace { items: vec![node.clone()], protos: vec![Arc::new(set.clone()), Arc::new(proto::ProtoSet::new("outro", vec![]))], ..Default::default() };
    let used = ws.protos_of(&node);
    assert_eq!(used.len(), 1);
    let text = serde_json::to_string(&interop::Bundle { protos: used, ..interop::Bundle::new(vec![node], vec![], vec![]) }).unwrap();

    // Em um lugar que tem outro conteúdo com o mesmo id, cada request fica com o seu.
    let mut other = proto::ProtoSet::new("loja", vec![]);
    other.id = set.id;
    let mut there = Workspace { protos: vec![Arc::new(other)], ..Default::default() };
    interop::import(&text).unwrap().merge_into(&mut there, None);
    let Node::Request(got) = &there.items[0] else { panic!() };
    assert_ne!(got.proto.set, Some(set.id));
    assert_eq!(there.protos.iter().find(|p| Some(p.id) == got.proto.set).unwrap().files, set.files);
    // De novo no mesmo lugar, nada se repete.
    let mut same = Workspace { protos: ws.protos.clone(), ..Default::default() };
    interop::import(&text).unwrap().merge_into(&mut same, None);
    assert_eq!(same.protos.len(), 2);

    // Sincronização e Insomnia.
    let files = requester::sync::export(&ws);
    let mut pulled = Workspace::default();
    requester::sync::apply(&mut pulled, &files).unwrap();
    assert_eq!((pulled.protos.len(), &pulled.protos[0].files), (2, &set.files));
    assert_eq!(pulled.request(r.id).unwrap().proto, r.proto);
    let folder = Folder { items: ws.items.clone(), ..Default::default() };
    let (file, lost) = interop::insomnia::export(&folder, &[], &[], &Default::default());
    assert!(lost.iter().any(|l| l.contains(".proto")), "{lost:?}");
    let back = interop::import(&file.to_string()).unwrap();
    let mut ids = vec![];
    back.items.iter().for_each(|n| n.request_ids(&mut ids));
    let ws = Workspace { items: back.items, ..Default::default() };
    let b = ws.request(ids[0]).unwrap();
    assert_eq!((b.protocol, b.proto.method.as_str(), b.body.text.as_str()), (Protocol::Grpc, "loja.v1.Pedidos/Buscar", "{}"));
}

/// Usa a internet: `cargo test -- --ignored`.
#[test]
#[ignore]
fn tls_against_public_servers() {
    let file = |name: &str, text: &str| proto::ProtoSet::new(name, vec![proto::ProtoFile { name: format!("{name}.proto"), text: text.into() }]);
    let eliza = file("eliza", "syntax = \"proto3\"; package connectrpc.eliza.v1; service ElizaService { rpc Say(SayRequest) returns (SayResponse); rpc Introduce(IntroduceRequest) returns (stream SayResponse); } message SayRequest { string sentence = 1; } message SayResponse { string sentence = 1; } message IntroduceRequest { string name = 1; }");
    let google = file("google", "syntax = \"proto3\"; package grpc.testing; service TestService { rpc EmptyCall(Empty) returns (Empty); } message Empty {}");
    let ws = Workspace { protos: vec![Arc::new(eliza.clone()), Arc::new(google.clone())], ..Default::default() };
    let call = |address: &str, set: &proto::ProtoSet, method: &str, body: &str| {
        let mut r = request(address, "", body);
        (r.proto.method, r.proto.set) = (method.into(), Some(set.id));
        run(&ws, &r).unwrap()
    };
    let got = call("https://demo.connectrpc.com", &eliza, "connectrpc.eliza.v1.ElizaService/Say", r#"{"sentence": "Hello"}"#);
    assert!(got.status == 0 && got.body["sentence"].as_str().is_some_and(|s| !s.is_empty()), "{got:?}");
    let got = call("demo.connectrpc.com:443", &eliza, "connectrpc.eliza.v1.ElizaService/Introduce", r#"{"name": "Ana"}"#);
    assert!(got.status == 0 && got.body.as_array().unwrap().len() > 1, "{got:?}");
    let got = call("grpcs://grpc-test.sandbox.googleapis.com", &google, "grpc.testing.TestService/EmptyCall", "{}");
    assert_eq!((got.status, &got.body), (0, &json!({})));
}
