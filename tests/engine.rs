//! Motor contra servidores locais de verdade (TCP, sem mocks).

use futures_util::{SinkExt, StreamExt};
use requester::engine::{Direction, Engine, Event, Job, WsCommand};
use requester::model::*;
use requester::prepare::prepare_with;
use requester::vars::Scope;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::time::Duration;

fn read_request(s: &mut TcpStream) -> String {
    s.set_read_timeout(Some(Duration::from_millis(300))).unwrap();
    let mut all = vec![];
    let mut buf = [0; 8192];
    while let Ok(n) = s.read(&mut buf) {
        if n == 0 {
            break;
        }
        all.extend(&buf[..n]);
    }
    String::from_utf8_lossy(&all).into_owned()
}

/// Devolve no corpo a request recebida, byte a byte.
fn echo_server() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let mut s = s.unwrap();
            std::thread::spawn(move || {
                let text = read_request(&mut s);
                let reply = if text.starts_with("GET /redirect") {
                    "HTTP/1.1 302 Found\r\nLocation: /final\r\nSet-Cookie: sid=42\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into()
                } else if text.starts_with("GET /hang") {
                    std::thread::sleep(Duration::from_secs(20));
                    String::new()
                } else {
                    format!("HTTP/1.1 201 Created\r\nX-A: 1\r\nX-A: 2\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len())
                };
                let _ = s.write_all(reply.as_bytes());
            });
        }
    });
    port
}

fn send(engine: &mut Engine, r: &Request, settings: &Settings) -> Job {
    let p = prepare_with(&Scope { bare: true, ..Default::default() }, r, &r.auth).unwrap();
    engine.send(p, settings, Arc::new(|| ()))
}

fn next(job: &Job) -> Event {
    job.events.recv_timeout(Duration::from_secs(10)).expect("evento")
}

/// (status, corpo) ou erro
fn finish(job: &Job) -> Result<(u16, String), String> {
    let (mut status, mut body) = (0, vec![]);
    loop {
        match next(job) {
            Event::Head(h) => status = h.status,
            Event::Chunk(c) => body.extend(c),
            Event::Done { .. } => return Ok((status, String::from_utf8_lossy(&body).into_owned())),
            Event::Failed(e) => return Err(e),
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn sends_bodies_headers_and_files() {
    let port = echo_server();
    let mut e = Engine::new().unwrap();
    let s = Settings::default();
    let file = std::env::temp_dir().join(format!("requester-{}.txt", uuid::Uuid::new_v4()));
    std::fs::write(&file, "conteúdo").unwrap();
    let file = file.to_string_lossy().into_owned();

    let mut r = Request { method: "PURGE".into(), url: format!("127.0.0.1:{port}/a?x=1"), ..Default::default() };
    r.headers = vec![KeyValue::new("X-Dup", "1"), KeyValue::new("X-Dup", "2"), KeyValue::new("User-Agent", "eu")];
    r.body = Body { mode: BodyMode::Json, text: "{\"a\":1}".into(), ..Default::default() };
    let (status, text) = finish(&send(&mut e, &r, &s)).unwrap();
    assert_eq!(status, 201);
    assert!(text.starts_with("PURGE /a?x=1 HTTP/1.1") && text.ends_with("{\"a\":1}"), "{text}");
    let lower = text.to_lowercase();
    assert!(lower.contains("x-dup: 1") && lower.contains("x-dup: 2") && lower.contains("content-type: application/json"));
    assert_eq!(lower.matches("user-agent").count(), 1);

    r.body.mode = BodyMode::Binary;
    r.body.file = file.clone();
    let (_, text) = finish(&send(&mut e, &r, &s)).unwrap();
    assert!(text.to_lowercase().contains("content-length: 9") && text.ends_with("conteúdo"), "{text}");

    r.body.mode = BodyMode::Multipart;
    r.body.multipart = vec![
        Part { key: "n".into(), value: "v".into(), ..Default::default() },
        Part { key: "f".into(), value: file.clone(), is_file: true, content_type: "text/x".into(), ..Default::default() },
    ];
    let (_, text) = finish(&send(&mut e, &r, &s)).unwrap();
    assert!(text.contains("name=\"n\"") && text.contains("filename=\"requester-") && text.contains("conteúdo"), "{text}");

    r.body.multipart[1].value = "/nao/existe".into();
    assert!(finish(&send(&mut e, &r, &s)).unwrap_err().contains("/nao/existe"));
    std::fs::remove_file(file).unwrap();
}

#[test]
fn redirects_cookies_timeout_and_refused() {
    let port = echo_server();
    let mut e = Engine::new().unwrap();
    let mut s = Settings::default();
    let mut r = Request { url: format!("http://127.0.0.1:{port}/redirect"), ..Default::default() };
    let (status, text) = finish(&send(&mut e, &r, &s)).unwrap();
    assert!(status == 201 && text.contains("/final") && text.to_lowercase().contains("cookie: sid=42"), "{text}");
    e.clear_cookies();
    s.follow_redirects = false;
    assert_eq!(finish(&send(&mut e, &r, &s)).unwrap().0, 302);

    s.timeout_secs = 1;
    r.url = format!("http://127.0.0.1:{port}/hang");
    assert!(finish(&send(&mut e, &r, &s)).unwrap_err().contains("Timed out"));
    // O Windows insiste por uns 2 s antes de dizer que a conexão foi recusada.
    s.timeout_secs = 20;
    r.url = "http://127.0.0.1:1/".into();
    let err = finish(&send(&mut e, &r, &s)).unwrap_err();
    assert!(err.contains("refused"), "{err}");
}

#[test]
fn websocket_echo_and_close() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let listener = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let port = listener.local_addr().unwrap().port();
    rt.spawn(async move {
        while let Ok((s, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut ws = tokio_tungstenite::accept_async(s).await.unwrap();
                while let Some(Ok(m)) = ws.next().await {
                    if m.is_text() {
                        if m.to_text().unwrap() == "tchau" {
                            let _ = ws.close(None).await;
                        } else {
                            ws.send(m).await.unwrap();
                        }
                    }
                }
            });
        }
    });
    let mut e = Engine::new().unwrap();
    let r = Request { protocol: Protocol::WebSocket, url: format!("ws://127.0.0.1:{port}/"), ..Default::default() };
    let job = send(&mut e, &r, &Settings::default());
    let Event::Head(h) = next(&job) else { panic!() };
    assert_eq!(h.status, 101);
    let _ = job.ws.send(WsCommand::Send("olá".into()));
    for want in [Direction::Sent, Direction::Received] {
        let Event::WsMessage { direction, text, .. } = next(&job) else { panic!() };
        assert_eq!((direction, text.as_str()), (want, "olá"));
    }
    let _ = job.ws.send(WsCommand::Send("tchau".into()));
    let _ = next(&job);
    assert!(matches!(next(&job), Event::WsClosed(_)));

    // Servidor HTTP comum: erro claro em vez de travar.
    let r = Request { url: format!("ws://127.0.0.1:{}/", echo_server()), ..r };
    let job = send(&mut e, &r, &Settings::default());
    let _ = next(&job);
    assert!(matches!(next(&job), Event::Failed(m) if m.contains("201")));
}

/// O comando copiado precisa produzir, no curl real, o mesmo corpo que o app envia.
/// Ele é escrito para shells Unix; no Windows, a passagem até o `sh` altera as barras.
#[cfg(unix)]
#[test]
fn exported_command_matches_what_the_app_sends() {
    if std::process::Command::new("curl").arg("--version").output().is_err() {
        return;
    }
    let port = echo_server();
    let mut e = Engine::new().unwrap();
    let file = std::env::temp_dir().join(format!("requester um {}.txt", uuid::Uuid::new_v4()));
    std::fs::write(&file, "dados").unwrap();
    let path = file.to_string_lossy().into_owned();
    let bodies = [
        Body { mode: BodyMode::Json, text: "{\"a\": \"it's $HOME \\\\ `x`\n\"}".into(), ..Default::default() },
        Body { mode: BodyMode::Form, form: vec![KeyValue::new("a b", "é&=")], ..Default::default() },
        Body { mode: BodyMode::Binary, file: path.clone(), ..Default::default() },
        Body {
            mode: BodyMode::Multipart,
            multipart: vec![
                Part { key: "t".into(), value: "@x;type=y".into(), ..Default::default() },
                Part { key: "f".into(), value: path, is_file: true, content_type: "text/x".into(), ..Default::default() },
            ],
            ..Default::default()
        },
    ];
    for body in bodies {
        let r = Request { method: "PUT".into(), url: format!("http://127.0.0.1:{port}/x?q='1"), body, ..Default::default() };
        let p = prepare_with(&Scope::default(), &r, &r.auth).unwrap();
        let command = requester::curl::generate(&p).replacen("curl ", "curl -s ", 1);
        let out = std::process::Command::new("sh").arg("-c").arg(&command).output().unwrap();
        let theirs = String::from_utf8_lossy(&out.stdout).into_owned();
        let (_, ours) = finish(&send(&mut e, &r, &Settings::default())).unwrap();
        // Compara linha de request, Content-Type e corpo, ignorando o boundary sorteado.
        let essence = |t: &str| {
            let (head, body) = t.split_once("\r\n\r\n").unwrap_or_else(|| panic!("{command}\n{t}"));
            let kind = head.lines().find(|l| l.to_lowercase().starts_with("content-type")).unwrap().to_lowercase();
            let (kind, boundary) = kind.split_once("boundary=").unwrap_or((&kind, "\0"));
            let mut lines: Vec<String> = body
                .lines()
                .filter(|l| !l.to_lowercase().contains(boundary))
                .map(|l| if l.starts_with("Content-") { l.to_lowercase() } else { l.to_owned() })
                .collect();
            if boundary != "\0" {
                lines.sort();
            }
            (head.lines().next().unwrap().to_owned(), kind.to_owned(), lines)
        };
        assert_eq!(essence(&ours), essence(&theirs), "{command}");
    }
    std::fs::remove_file(file).unwrap();
}

#[test]
fn server_sent_events_arrive_as_they_happen() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let (mut s, _) = l.accept().unwrap();
        read_request(&mut s);
        s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\ndata: 1\n\n").unwrap();
        // Maior que o tempo limite: um fluxo aberto não pode ser derrubado por silêncio.
        std::thread::sleep(Duration::from_millis(1600));
        s.write_all(b"data: 2\n\n").unwrap();
    });
    let mut e = Engine::new().unwrap();
    let r = Request { url: format!("http://127.0.0.1:{port}/"), ..Default::default() };
    let job = send(&mut e, &r, &Settings { timeout_secs: 1, ..Default::default() });
    let Event::Head(_) = next(&job) else { panic!() };
    assert!(matches!(next(&job), Event::Chunk(c) if c == b"data: 1\n\n"));
    assert!(matches!(next(&job), Event::Chunk(c) if c == b"data: 2\n\n"));
}

/// Usa a internet: `cargo test -- --ignored`.
#[test]
#[ignore]
fn https() {
    let mut e = Engine::new().unwrap();
    let mut r = Request { url: "https://example.com".into(), ..Default::default() };
    assert_eq!(finish(&send(&mut e, &r, &Settings::default())).unwrap().0, 200);
    r.url = "https://self-signed.badssl.com/".into();
    let err = finish(&send(&mut e, &r, &Settings::default())).unwrap_err();
    assert!(err.contains("TLS certificate rejected"), "{err}");
    let lax = Settings { verify_tls: false, ..Default::default() };
    assert_eq!(finish(&send(&mut e, &r, &lax)).unwrap().0, 200);
}
