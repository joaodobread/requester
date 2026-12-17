//! Envio em segundo plano. A interface recebe eventos por canal e nunca bloqueia.

use crate::model::{Protocol, Settings};
use crate::prepare::{Payload, Prepared};
use crate::proto::{self, grpc};
use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use reqwest::cookie::{CookieStore, Jar};
use reqwest::header::{CONTENT_LENGTH, CONTENT_TYPE, HeaderMap};
use reqwest::{Client, Method, StatusCode, redirect};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::{Message, Role};

/// Acima disso a leitura para, para não esgotar a memória.
pub const MAX_BODY: usize = 200 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct Head {
    pub status: u16,
    pub reason: String,
    pub version: String,
    pub headers: Vec<(String, String)>,
    pub url: String,
    pub elapsed: Duration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Sent,
    Received,
}

#[derive(Debug)]
pub enum Event {
    Head(Head),
    Chunk(Vec<u8>),
    Done { elapsed: Duration, truncated: bool },
    WsMessage { direction: Direction, text: String, binary: bool },
    WsClosed(String),
    Failed(String),
    /// Uma chamada gRPC com várias mensagens começou. `true` se ainda aceita outras.
    Opened(bool),
    /// Algo que a pessoa precisa saber e que não encerra a chamada.
    Note(String),
}

pub enum WsCommand {
    Send(String),
    /// Fecha o WebSocket, ou avisa ao gRPC que não há mais mensagens.
    Close,
}

/// Cancela o envio ao ser descartado.
pub struct Job {
    pub events: Receiver<Event>,
    pub ws: UnboundedSender<WsCommand>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.task.abort();
    }
}

type Notify = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone)]
pub(crate) struct Out {
    tx: Sender<Event>,
    notify: Notify,
}

impl Out {
    pub(crate) fn emit(&self, e: Event) {
        let _ = self.tx.send(e);
        (self.notify)();
    }
}

pub struct Engine {
    runtime: tokio::runtime::Runtime,
    jar: Arc<Jar>,
    /// Reaproveita conexões enquanto as configurações não mudam.
    /// Das configurações atuais, um por protocolo.
    cached: Option<(Settings, Vec<(Protocol, Client)>)>,
}

impl Engine {
    pub fn new() -> std::io::Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
        Ok(Self { runtime, jar: Arc::default(), cached: None })
    }

    pub fn clear_cookies(&mut self) {
        self.jar = Arc::default();
        self.cached = None;
    }

    fn client(&mut self, settings: &Settings, protocol: Protocol) -> Result<Client, String> {
        if self.cached.as_ref().is_none_or(|(s, _)| s != settings) {
            self.cached = Some((settings.clone(), vec![]));
        }
        let known = self.cached.iter().flat_map(|(_, list)| list).find(|(p, _)| *p == protocol);
        if let Some((_, client)) = known {
            return Ok(client.clone());
        }
        let mut b = Client::builder()
            .user_agent(concat!("Requester/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(30))
            .danger_accept_invalid_certs(!settings.verify_tls)
            .redirect(if settings.follow_redirects { redirect::Policy::limited(10) } else { redirect::Policy::none() });
        if settings.store_cookies {
            b = b.cookie_provider(self.jar.clone());
        }
        if !settings.proxy.trim().is_empty() {
            let proxy = reqwest::Proxy::all(settings.proxy.trim()).map_err(|e| trf!("Invalid proxy: {}", "Proxy inválido: {}", chain(&e)))?;
            b = b.proxy(proxy);
        }
        if protocol == Protocol::WebSocket {
            b = b.http1_only(); // o upgrade é um mecanismo do HTTP/1.1
        }
        if protocol == Protocol::Grpc {
            // As mensagens têm compressão própria, e um redirecionamento perderia o corpo.
            b = b.http2_prior_knowledge().redirect(redirect::Policy::none()).no_gzip().no_brotli().no_deflate().no_zstd();
        }
        let client = b.build().map_err(|e| chain(&e))?;
        if let Some((_, list)) = &mut self.cached {
            list.push((protocol, client.clone()));
        }
        Ok(client)
    }

    /// Cabeçalhos que entram na chamada sem a pessoa pedir.
    pub fn automatic(&self, p: &Prepared, settings: &Settings) -> Vec<(String, String)> {
        let host = p.url.host_str().unwrap_or_default();
        let mut out = vec![("Host".to_owned(), p.url.port().map_or(host.to_owned(), |port| format!("{host}:{port}")))];
        match &p.payload {
            Payload::Text(t) => out.push(("Content-Length".into(), t.len().to_string())),
            Payload::Protobuf { bytes, .. } => out.push(("Content-Length".into(), bytes.len().to_string())),
            _ => {}
        }
        if p.protocol == Protocol::Grpc {
            out.extend([("Content-Type", "application/grpc"), ("TE", "trailers"), ("User-Agent", concat!("Requester/", env!("CARGO_PKG_VERSION")))].map(|(k, v)| (k.into(), v.into())));
            return out;
        }
        for (k, v) in [("User-Agent", concat!("Requester/", env!("CARGO_PKG_VERSION"))), ("Accept", "*/*"), ("Accept-Encoding", "zstd, gzip, deflate, br")] {
            out.push((k.into(), v.into()));
        }
        let cookies: Vec<String> = self.cookies(&p.url).into_iter().map(|(k, v)| format!("{k}={v}")).collect();
        if settings.store_cookies && !cookies.is_empty() {
            out.push(("Cookie".into(), cookies.join("; ")));
        }
        out.retain(|(k, _)| !crate::prepare::has_header(&p.headers, k));
        out
    }

    pub fn send(&mut self, prepared: Prepared, settings: &Settings, notify: Notify) -> Job {
        let (tx, events) = channel();
        let (ws, commands) = unbounded_channel();
        let out = Out { tx, notify };
        let client = self.client(settings, prepared.protocol);
        let limit = time_limit(settings);
        let task = self.runtime.spawn(async move {
            let result = match client {
                Err(e) => Err(e),
                Ok(c) if prepared.protocol == Protocol::WebSocket => websocket(c, prepared, limit, commands, &out).await,
                Ok(c) if prepared.protocol == Protocol::Grpc => grpc::run(c, prepared, limit, Some(commands), &out).await,
                Ok(c) => http(c, prepared, limit, &out).await,
            };
            if let Err(e) = result {
                out.emit(Event::Failed(e));
            }
        });
        Job { events, ws, task }
    }
}

fn time_limit(settings: &Settings) -> Option<Duration> {
    (settings.timeout_secs > 0).then(|| Duration::from_secs(settings.timeout_secs))
}

pub struct Fetcher {
    client: Result<Client, String>,
    grpc: Result<Client, String>,
    limit: Option<Duration>,
    runtime: tokio::runtime::Handle,
}

pub struct Fetched {
    pub head: Head,
    pub body: Vec<u8>,
    pub elapsed: Duration,
}

impl Fetcher {
    fn client_for(&self, p: &Prepared) -> Result<Client, String> {
        if p.protocol == Protocol::Grpc { self.grpc.clone() } else { self.client.clone() }
    }

    /// Pergunta ao servidor gRPC o que ele oferece e guarda a resposta.
    pub fn reflect(&self, prepared: Prepared, servers: proto::Servers, done: impl FnOnce(Result<(), String>) + Send + 'static) {
        let (client, limit) = (self.grpc.clone(), self.limit);
        self.runtime.spawn(async move {
            let ask = async {
                let target = grpc::Target::new(client?, &prepared, limit);
                servers.put(&proto::address(&prepared.url), &proto::reflection::ask(&target).await?).map(drop)
            };
            done(ask.await);
        });
    }

    pub async fn get(&self, prepared: Prepared) -> Result<Fetched, String> {
        collect(self.client_for(&prepared)?, prepared, self.limit).await
    }

    /// Envia e entrega a resposta inteira a `done`, em outra thread.
    pub fn fetch(
        &self,
        prepared: Prepared,
        done: impl FnOnce(Result<Fetched, String>) + Send + 'static,
    ) -> tokio::task::AbortHandle {
        let (client, limit) = (self.client_for(&prepared), self.limit);
        let task = self.runtime.spawn(async move {
            let result = match client {
                Ok(c) => collect(c, prepared, limit).await,
                Err(e) => Err(e),
            };
            done(result);
        });
        task.abort_handle()
    }
}

async fn collect(client: Client, p: Prepared, limit: Option<Duration>) -> Result<Fetched, String> {
    let (tx, events) = channel();
    let out = Out { tx, notify: Arc::new(|| {}) };
    match p.protocol {
        Protocol::Grpc => grpc::run(client, p, limit, None, &out).await?,
        _ => http(client, p, limit, &out).await?,
    }
    drop(out);
    let mut out = None;
    for event in events {
        match (event, &mut out) {
            (Event::Head(head), _) => out = Some(Fetched { head, body: vec![], elapsed: Duration::ZERO }),
            (Event::Chunk(c), Some(o)) => o.body.extend(c),
            (Event::Done { elapsed, .. }, Some(o)) => o.elapsed = elapsed,
            _ => {}
        }
    }
    out.ok_or_else(String::new)
}

pub(crate) async fn within<T>(limit: Option<Duration>, f: impl Future<Output = T>) -> Result<T, String> {
    match limit {
        None => Ok(f.await),
        Some(d) => {
            tokio::time::timeout(d, f).await.map_err(|_| trf!("Timed out: nothing received in {} s", "Tempo esgotado: nada recebido em {} s", d.as_secs()))
        }
    }
}

/// O erro do reqwest esconde a causa real nas fontes encadeadas.
pub(crate) fn chain(e: &dyn std::error::Error) -> String {
    let mut parts = vec![e.to_string()];
    let mut source = e.source();
    while let Some(s) = source {
        let text = s.to_string();
        if !parts.last().is_some_and(|p| p.contains(&text)) {
            parts.push(text);
        }
        source = s.source();
    }
    parts.join(": ")
}

pub(crate) fn explain(e: reqwest::Error) -> String {
    let detail = chain(&e.without_url());
    let lower = detail.to_lowercase();
    let hint = if lower.contains("certificate") {
        tr!("TLS certificate rejected", "Certificado TLS recusado")
    } else if lower.contains("dns") || lower.contains("lookup") {
        tr!("Host not found", "Host não encontrado")
    } else if lower.contains("connection refused") {
        tr!("Connection refused: is anything listening on that port?", "Conexão recusada: há algo escutando nessa porta?")
    } else if lower.contains("connect") {
        tr!("Could not connect", "Não foi possível conectar")
    } else {
        tr!("Request failed", "Falha na request")
    };
    format!("{hint}\n{detail}")
}

async fn open(path: &str) -> Result<(tokio::fs::File, u64), String> {
    let fail = |e: std::io::Error| trf!("Could not read {path}: {e}", "Não foi possível ler {path}: {e}");
    let file = tokio::fs::File::open(path).await.map_err(fail)?;
    let meta = file.metadata().await.map_err(fail)?;
    if meta.is_dir() {
        return Err(trf!("{path} is a folder", "{path} é uma pasta"));
    }
    Ok((file, meta.len()))
}

fn head(status: StatusCode, version: reqwest::Version, headers: &HeaderMap, url: &url::Url, elapsed: Duration) -> Head {
    Head {
        status: status.as_u16(),
        reason: status.canonical_reason().unwrap_or_default().to_owned(),
        version: format!("{version:?}"),
        headers: headers
            .iter()
            .map(|(k, v)| (k.to_string(), String::from_utf8_lossy(v.as_bytes()).into_owned()))
            .collect(),
        url: url.to_string(),
        elapsed,
    }
}

async fn http(client: Client, p: Prepared, limit: Option<Duration>, out: &Out) -> Result<(), String> {
    let method = Method::from_bytes(p.method.as_bytes()).map_err(|e| e.to_string())?;
    let mut builder = client.request(method, p.url);
    for (k, v) in &p.headers {
        builder = builder.header(k.as_str(), v.as_bytes());
    }
    builder = match p.payload {
        Payload::Empty => builder,
        Payload::Text(t) => builder.body(t),
        Payload::Protobuf { bytes, .. } => builder.body(bytes),
        Payload::Grpc(_) => return Err("gRPC".into()), // vai por `grpc::run`
        Payload::File(path) => {
            let (file, len) = open(&path).await?;
            builder.header(CONTENT_LENGTH, len).body(file)
        }
        Payload::Multipart(parts) => {
            let mut form = reqwest::multipart::Form::new();
            for part in parts {
                let mut item = if part.is_file {
                    let (file, len) = open(&part.value).await?;
                    let name = std::path::Path::new(&part.value).file_name().unwrap_or_default();
                    reqwest::multipart::Part::stream_with_length(file, len).file_name(name.to_string_lossy().into_owned())
                } else {
                    reqwest::multipart::Part::text(part.value)
                };
                if !part.content_type.is_empty() {
                    item = item
                        .mime_str(&part.content_type)
                        .map_err(|_| trf!("Invalid Content-Type in field {}: {}", "Content-Type inválido no campo {}: {}", part.key, part.content_type))?;
                }
                form = form.part(part.key, item);
            }
            builder.multipart(form)
        }
    };

    let start = Instant::now();
    let mut response = within(limit, builder.send()).await?.map_err(explain)?;
    out.emit(Event::Head(head(
        response.status(),
        response.version(),
        response.headers(),
        response.url(),
        start.elapsed(),
    )));
    // Eventos SSE podem demorar indefinidamente; o limite só vale até o cabeçalho.
    let sse = response
        .headers()
        .get(CONTENT_TYPE)
        .is_some_and(|v| v.as_bytes().to_ascii_lowercase().starts_with(b"text/event-stream"));
    let limit = limit.filter(|_| !sse);
    // Um erro costuma vir em texto, mesmo de quem responde em Protobuf.
    let readable = |v: &reqwest::header::HeaderValue| ["json", "text/", "xml"].iter().any(|t| v.to_str().is_ok_and(|v| v.to_lowercase().contains(t)));
    let message = p.response.filter(|_| !response.headers().get(CONTENT_TYPE).is_some_and(readable));
    let mut held = vec![];
    let mut total = 0;
    let mut truncated = false;
    while let Some(chunk) = within(limit, response.chunk()).await?.map_err(explain)? {
        total += chunk.len();
        if total > MAX_BODY {
            truncated = true;
            break;
        }
        match &message {
            Some(_) => held.extend_from_slice(&chunk),
            None => out.emit(Event::Chunk(chunk.to_vec())),
        }
    }
    if let Some((schema, ty)) = message
        && !held.is_empty()
    {
        let body = schema.decode_message(&ty, &held).map(|v| v.to_string().into_bytes()).unwrap_or_else(|e| {
            out.emit(Event::Note(e));
            held
        });
        out.emit(Event::Chunk(body));
    }
    out.emit(Event::Done { elapsed: start.elapsed(), truncated });
    Ok(())
}

async fn websocket(
    client: Client,
    p: Prepared,
    limit: Option<Duration>,
    mut commands: UnboundedReceiver<WsCommand>,
    out: &Out,
) -> Result<(), String> {
    let text = p.url.as_str();
    let url = match text.strip_prefix("ws") {
        Some(rest) => format!("http{rest}"),
        None => text.to_owned(),
    };
    let key = base64::engine::general_purpose::STANDARD.encode(rand::random::<[u8; 16]>());
    let mut builder = client.get(url);
    const RESERVED: [&str; 4] = ["connection", "upgrade", "sec-websocket-key", "sec-websocket-version"];
    for (k, v) in p.headers.iter().filter(|(k, _)| !RESERVED.contains(&k.to_lowercase().as_str())) {
        builder = builder.header(k.as_str(), v.as_bytes());
    }
    builder = builder
        .header("Connection", "Upgrade")
        .header("Upgrade", "websocket")
        .header("Sec-WebSocket-Version", "13")
        .header("Sec-WebSocket-Key", &key);

    let start = Instant::now();
    let response = within(limit, builder.send()).await?.map_err(explain)?;
    let h = head(response.status(), response.version(), response.headers(), response.url(), start.elapsed());
    let accepted = response
        .headers()
        .get("sec-websocket-accept")
        .is_some_and(|v| v.as_bytes() == derive_accept_key(key.as_bytes()).as_bytes());
    let status = response.status();
    out.emit(Event::Head(h));
    if status != StatusCode::SWITCHING_PROTOCOLS {
        return Err(trf!("The server did not accept the WebSocket: it answered {status}", "O servidor não aceitou o WebSocket: respondeu {status}"));
    }
    if !accepted {
        return Err(tr!("The server answered with an invalid Sec-WebSocket-Accept", "O servidor respondeu com um Sec-WebSocket-Accept inválido").into());
    }
    let upgraded = response.upgrade().await.map_err(explain)?;
    let mut socket = WebSocketStream::from_raw_socket(upgraded, Role::Client, None).await;

    let reason = loop {
        tokio::select! {
            command = commands.recv() => match command {
                Some(WsCommand::Send(text)) => {
                    socket.send(Message::text(text.clone())).await.map_err(|e| trf!("Could not send: {e}", "Falha ao enviar: {e}"))?;
                    out.emit(Event::WsMessage { direction: Direction::Sent, text, binary: false });
                }
                Some(WsCommand::Close) | None => {
                    let _ = tokio::time::timeout(Duration::from_secs(2), socket.close(None)).await;
                    break tr!("Connection closed by you", "Conexão encerrada por você").to_owned();
                }
            },
            message = socket.next() => match message {
                Some(Ok(Message::Text(t))) => {
                    out.emit(Event::WsMessage { direction: Direction::Received, text: t.to_string(), binary: false });
                }
                Some(Ok(Message::Binary(b))) => {
                    let text = base64::engine::general_purpose::STANDARD.encode(&b);
                    out.emit(Event::WsMessage { direction: Direction::Received, text, binary: true });
                }
                Some(Ok(Message::Close(frame))) => {
                    // Continuar lendo completa o handshake de fechamento.
                    let _ = tokio::time::timeout(Duration::from_secs(2), socket.next()).await;
                    break match frame {
                        Some(f) if f.reason.is_empty() => trf!("Closed by the server ({})", "Encerrada pelo servidor ({})", f.code),
                        Some(f) => trf!("Closed by the server ({}): {}", "Encerrada pelo servidor ({}): {}", f.code, f.reason),
                        None => tr!("Closed by the server", "Encerrada pelo servidor").into(),
                    };
                }
                Some(Ok(_)) => {}
                Some(Err(e)) => break trf!("Connection lost: {e}", "Conexão perdida: {e}"),
                None => break tr!("Connection closed", "Conexão encerrada").into(),
            },
        }
    };
    out.emit(Event::WsClosed(reason));
    Ok(())
}

impl Engine {
    /// O que os scripts precisam para enviar requests com os mesmos cookies e conexões.
    pub fn fetcher(&mut self, settings: &Settings) -> Fetcher {
        Fetcher {
            client: self.client(settings, Protocol::Http),
            grpc: self.client(settings, Protocol::Grpc),
            limit: time_limit(settings),
            runtime: self.runtime.handle().clone(),
        }
    }

    /// Cookies que iriam para `url`.
    pub fn cookies(&self, url: &url::Url) -> Vec<(String, String)> {
        let header = self.jar.cookies(url);
        let text = header.as_ref().and_then(|h| h.to_str().ok()).unwrap_or_default();
        text.split("; ").filter_map(|c| c.split_once('=')).map(|(k, v)| (k.to_owned(), v.to_owned())).collect()
    }

    /// Roda uma tarefa auxiliar (diálogos de arquivo) no mesmo runtime.
    pub fn spawn(&self, f: impl Future<Output = ()> + Send + 'static) {
        self.runtime.spawn(f);
    }
}

/// Texto do corpo, ou `true` se ele for binário.
pub fn decode(body: &[u8], content_type: &str) -> (String, bool) {
    if let Ok(s) = std::str::from_utf8(body) {
        let text = s.trim_start_matches('\u{feff}');
        return (text.to_owned(), text.contains('\0'));
    }
    if ["iso-8859-1", "windows-1252", "latin1"].iter().any(|c| content_type.contains(c)) {
        return (body.iter().map(|b| *b as char).collect(), false);
    }
    let textual = content_type.starts_with("text/") || content_type.contains("json") || content_type.contains("xml");
    // Um corpo cortado pode terminar no meio de um caractere; isso não o torna binário.
    let cut = std::str::from_utf8(body).is_err_and(|e| e.error_len().is_none());
    if textual || cut { (String::from_utf8_lossy(body).into_owned(), false) } else { (String::new(), true) }
}
