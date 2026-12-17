//! Chamadas gRPC: HTTP/2, cada mensagem com um prefixo de 5 bytes, e o status nos trailers.

use super::{Schema, Servers, code_name, details, reflection};
use crate::engine::{Direction, Event, Head, MAX_BODY, Out, WsCommand, chain, explain, within};
use crate::prepare::{Payload, Prepared};
use bytes::{Buf, Bytes, BytesMut};
use futures_util::stream;
use http_body_util::BodyExt;
use reqwest::{Body, Client};
use serde_json::{Value, json};
use std::convert::Infallible;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

/// O que `Prepared` leva de uma chamada gRPC.
#[derive(Clone, Debug, PartialEq)]
pub struct Grpc {
    /// Dos arquivos escolhidos. Sem eles, vale o que o servidor informar.
    pub schema: Option<Arc<Schema>>,
    pub servers: Servers,
    pub method: String,
    /// A mensagem em JSON. Uma lista são várias, quando o método as aceita.
    pub text: String,
    /// Encerra o envio depois das mensagens do texto, sem esperar a pessoa mandar outras.
    pub once: bool,
}

pub struct Target {
    client: Client,
    url: url::Url,
    headers: Vec<(String, String)>,
    limit: Option<Duration>,
}

pub struct Status {
    pub code: u16,
    message: String,
    details: Option<String>,
    trailers: Vec<(String, String)>,
}

impl Status {
    pub fn text(&self) -> String {
        format!("{}: {}", code_name(self.code), self.message)
    }
}

pub enum Step {
    Opened,
    Message(Bytes),
    End(Status),
}

/// Uma chamada em andamento.
pub struct Call {
    /// `None` depois que o envio terminou.
    send: Option<UnboundedSender<Bytes>>,
    state: State,
    pub headers: Vec<(String, String)>,
}

enum State {
    Opening(Pin<Box<dyn Future<Output = Result<http::Response<Body>, String>> + Send>>),
    Reading { body: Body, buffer: BytesMut, status: Option<Status> },
}

fn pairs(headers: &http::HeaderMap) -> Vec<(String, String)> {
    headers.iter().map(|(k, v)| (k.to_string(), String::from_utf8_lossy(v.as_bytes()).into_owned())).collect()
}

fn status(headers: &http::HeaderMap) -> Option<Status> {
    let text = |name: &str| headers.get(name).map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned());
    Some(Status {
        code: text("grpc-status")?.trim().parse().unwrap_or(2),
        message: percent_encoding::percent_decode_str(&text("grpc-message").unwrap_or_default()).decode_utf8_lossy().into_owned(),
        details: text("grpc-status-details-bin"),
        trailers: pairs(headers),
    })
}

impl Target {
    pub fn new(client: Client, p: &Prepared, limit: Option<Duration>) -> Self {
        Self { client, url: p.url.clone(), headers: p.headers.clone(), limit }
    }

    /// Abre a chamada já com as primeiras mensagens: há servidores que só respondem depois delas.
    pub fn open(&self, method: &str, first: Vec<Vec<u8>>) -> Call {
        let (tx, rx) = unbounded_channel::<Bytes>();
        let body = stream::unfold(rx, |mut rx| async { rx.recv().await.map(|b| (Ok::<_, Infallible>(b), rx)) });
        let mut url = self.url.clone();
        url.set_path(&format!("{}/{}", self.url.path().trim_end_matches('/'), method));
        url.set_query(None);
        let mut request = self.client.post(url);
        const RESERVED: [&str; 3] = ["content-type", "te", "content-length"];
        for (k, v) in self.headers.iter().filter(|(k, _)| !RESERVED.contains(&k.to_lowercase().as_str())) {
            request = request.header(k.as_str(), v.as_bytes());
        }
        let request = request.header("content-type", "application/grpc").header("te", "trailers").body(Body::wrap_stream(body));
        let opening = async move {
            let response = request.send().await.map_err(|e| {
                let detail = chain(&e).to_lowercase();
                // Textos das bibliotecas: os do sistema mudam com o sistema e o idioma.
                let connected = !["tcp connect error", "dns error", "certificate", "timed out"].iter().any(|t| detail.contains(t));
                let text = explain(e);
                if !connected {
                    return text;
                }
                trf!("This address does not speak gRPC. Check the port and whether it is http:// or https://.\n{text}", "Este endereço não fala gRPC. Confira a porta e se é http:// ou https://.\n{text}")
            })?;
            let response: http::Response<Body> = response.into();
            let kind = response.headers().get("content-type").map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned()).unwrap_or_default();
            if response.headers().contains_key("grpc-status") || (response.status().is_success() && kind.starts_with("application/grpc")) {
                return Ok(response);
            }
            let code = response.status();
            let body = response.into_body().collect().await.map(|b| b.to_bytes()).unwrap_or_default();
            let text: String = String::from_utf8_lossy(&body).trim().chars().take(400).collect();
            Err(trf!("The server answered, but not in gRPC: HTTP {code}\n{text}", "O servidor respondeu, mas não em gRPC: HTTP {code}\n{text}"))
        };
        let mut call = Call { send: Some(tx), state: State::Opening(Box::pin(opening)), headers: vec![] };
        for message in first {
            call.send(&message);
        }
        call
    }

    pub async fn within<T>(&self, f: impl Future<Output = Result<T, String>>) -> Result<T, String> {
        within(self.limit, f).await?
    }
}

impl Call {
    pub fn send(&mut self, message: &[u8]) {
        let mut frame = Vec::with_capacity(message.len() + 5);
        frame.push(0); // sem compressão
        frame.extend((message.len() as u32).to_be_bytes());
        frame.extend(message);
        if let Some(tx) = &self.send {
            let _ = tx.send(frame.into());
        }
    }

    pub fn finish(&mut self) {
        self.send = None;
    }

    /// O próximo acontecimento. Pode ser interrompida sem perder nada.
    pub async fn next(&mut self) -> Result<Step, String> {
        let response = match &mut self.state {
            State::Opening(f) => f.as_mut().await?,
            State::Reading { body, buffer, status: early } => {
                loop {
                    if let Some(message) = take(buffer)? {
                        return Ok(Step::Message(message));
                    }
                    let Some(frame) = body.frame().await else { break };
                    let frame = frame.map_err(|e| trf!("The connection was lost: {}", "A conexão foi perdida: {}", chain(&e)))?;
                    match frame.into_data() {
                        Ok(data) => buffer.extend_from_slice(&data),
                        Err(frame) => {
                            if let Ok(trailers) = frame.into_trailers() {
                                *early = status(&trailers).or(early.take());
                            }
                        }
                    }
                }
                let missing = || trf!("The server ended the call without saying the result", "O servidor encerrou a chamada sem informar o resultado");
                return early.take().map(Step::End).ok_or_else(missing);
            }
        };
        self.headers = pairs(response.headers());
        // Um erro imediato vem só com os cabeçalhos, sem corpo.
        let early = status(response.headers()).map(|s| Status { trailers: vec![], ..s });
        self.state = State::Reading { body: response.into_body(), buffer: BytesMut::new(), status: early };
        Ok(Step::Opened)
    }
}

/// Uma mensagem inteira, se já chegou.
fn take(buffer: &mut BytesMut) -> Result<Option<Bytes>, String> {
    if buffer.len() < 5 {
        return Ok(None);
    }
    let len = u32::from_be_bytes([buffer[1], buffer[2], buffer[3], buffer[4]]) as usize;
    if buffer[0] != 0 {
        return Err(tr!("The server sent a compressed message, which was not requested", "O servidor mandou uma mensagem comprimida, o que não foi pedido").into());
    }
    if len > MAX_BODY {
        return Err(tr!("The server sent a message that is too big", "O servidor mandou uma mensagem grande demais").into());
    }
    if buffer.len() < len + 5 {
        return Ok(None);
    }
    buffer.advance(5);
    Ok(Some(buffer.split_to(len).freeze()))
}

/// Cada item de uma lista é uma mensagem, nos métodos que aceitam várias.
fn split(text: &str, many: bool) -> (Vec<String>, bool) {
    match serde_json::from_str::<Value>(text) {
        Ok(Value::Array(list)) if many => (list.iter().map(Value::to_string).collect(), true),
        _ => (vec![text.to_owned()], false),
    }
}

pub(crate) async fn run(client: Client, mut p: Prepared, limit: Option<Duration>, commands: Option<UnboundedReceiver<WsCommand>>, out: &Out) -> Result<(), String> {
    let Payload::Grpc(g) = std::mem::replace(&mut p.payload, Payload::Empty) else { return Err("gRPC".into()) };
    let target = Target::new(client, &p, limit);
    let address = super::address(&p.url);
    let known = g.schema.or_else(|| g.servers.get(&address).filter(|s| s.method(&g.method).is_some()));
    let schema = match known {
        Some(s) => s,
        None => g.servers.put(&address, &reflection::ask(&target).await?)?,
    };
    let method = schema.method(&g.method).ok_or_else(|| trf!("The method {} does not exist here", "O método {} não existe aqui", g.method))?;
    let (texts, list) = split(&g.text, method.client_stream);
    let messages = texts.iter().map(|t| schema.encode(&method.input, t)).collect::<Result<Vec<_>, _>>()?;

    let start = Instant::now();
    let mut call = target.open(&method.path, messages);
    let unattended = g.once || commands.is_none();
    if !method.client_stream || list || unattended {
        call.finish();
    }
    // Uma conversa aberta pode ficar parada; uma chamada simples, não.
    let limit = limit.filter(|_| method.unary() || unattended);
    let seen = |direction, text: String| out.emit(Event::WsMessage { direction, text, binary: false });
    if !method.unary() {
        out.emit(Event::Opened(call.send.is_some()));
        texts.into_iter().for_each(|t| seen(Direction::Sent, t));
    }
    let (_idle, idle) = unbounded_channel();
    let mut commands = commands.unwrap_or(idle);
    let mut received: Vec<Value> = vec![];
    let mut size = 0;
    let mut truncated = false;
    let status = loop {
        let step = tokio::select! {
            command = commands.recv(), if call.send.is_some() => {
                match command {
                    Some(WsCommand::Send(text)) => match schema.encode(&method.input, &text) {
                        Ok(bytes) => {
                            call.send(&bytes);
                            seen(Direction::Sent, text);
                        }
                        Err(e) => out.emit(Event::Note(e)),
                    },
                    Some(WsCommand::Close) | None => call.finish(),
                }
                continue;
            }
            step = within(limit, call.next()) => step??,
        };
        match step {
            Step::Opened => {}
            Step::Message(bytes) => {
                size += bytes.len();
                let value = schema.decode_message(&method.output, &bytes)?;
                if !method.unary() {
                    seen(Direction::Received, serde_json::to_string_pretty(&value).unwrap_or_default());
                }
                received.push(value);
                if size > MAX_BODY {
                    truncated = true;
                    break Status { code: 0, message: String::new(), details: None, trailers: vec![] };
                }
            }
            Step::End(status) => break status,
        }
    };

    let body = match status.code {
        0 if method.server_stream => Value::Array(received),
        0 => received.pop().ok_or_else(|| tr!("The server said OK, but sent no message", "O servidor disse OK, mas não mandou a mensagem").to_owned())?,
        code => {
            let mut v = json!({"code": code, "status": code_name(code), "message": status.message});
            let details = status.details.map(|d| details(&d, Some(&schema))).unwrap_or_default();
            if !details.is_empty() {
                v["details"] = details.into();
            }
            v
        }
    };
    let elapsed = start.elapsed();
    let mut headers = call.headers;
    headers.extend(status.trailers);
    let mut url = p.url.to_string().trim_end_matches('/').to_owned();
    url.push_str(&format!("/{}", method.path));
    out.emit(Event::Head(Head { status: status.code, reason: code_name(status.code).into(), version: "gRPC".into(), headers, url, elapsed }));
    out.emit(Event::Chunk(body.to_string().into_bytes()));
    out.emit(Event::Done { elapsed, truncated });
    Ok(())
}
