//! Transforma uma `Request` editável no que de fato vai para a rede.

use std::collections::BTreeSet;
use std::sync::Arc;
use uuid::Uuid;
use crate::model::*;
use crate::graphql;
use crate::jsonc;
use crate::proto::{ProtoSet, Schema, grpc::Grpc};
use crate::urlparts;
use crate::vars::{Problems, Scope, Segment, parse};
use base64::Engine as _;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use reqwest::header::{HeaderName, HeaderValue};
use url::Url;

const COMPONENT: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'~');

#[derive(Clone, Debug, PartialEq)]
pub enum Payload {
    Empty,
    Text(String),
    Multipart(Vec<Part>),
    File(String),
    /// O corpo binário e o JSON de onde ele saiu.
    Protobuf { bytes: Vec<u8>, text: String },
    Grpc(Box<Grpc>),
}

#[derive(Clone, Debug)]
pub struct Prepared {
    pub protocol: Protocol,
    pub method: String,
    pub url: Url,
    pub headers: Vec<(String, String)>,
    pub payload: Payload,
    /// Tipo Protobuf da resposta, para mostrá-la em JSON.
    pub response: Option<(Arc<Schema>, String)>,
    /// Problemas que não impedem o envio (variável sem valor no corpo).
    pub warning: Option<String>,
}

pub fn encode(value: &str) -> String {
    utf8_percent_encode(value, COMPONENT).to_string()
}

pub fn has_header(headers: &[(String, String)], name: &str) -> bool {
    headers.iter().any(|(k, _)| k.eq_ignore_ascii_case(name))
}

pub fn prepare(ws: &Workspace, request: &Request) -> Result<Prepared, String> {
    let scope = Scope::for_node(ws, Some(request.id));
    let auth = ws.effective_auth(request);
    prepare_with(&scope, request, &auth)
}

pub fn prepare_with(scope: &Scope, request: &Request, auth: &Auth) -> Result<Prepared, String> {
    let (mut strict, mut lenient) = Default::default();
    let result = build(scope, request, auth, &mut strict, &mut lenient);
    if strict.is_empty() { result } else { Err(strict.message()) }
}

/// Como ficaria a chamada, mesmo que ainda falte algum valor, e o que falta.
pub fn preview(scope: &Scope, request: &Request, auth: &Auth) -> (Result<Prepared, String>, Option<String>) {
    let (mut strict, mut lenient) = Default::default();
    let result = build(scope, request, auth, &mut strict, &mut lenient);
    strict.missing.append(&mut lenient.missing);
    strict.errors.append(&mut lenient.errors);
    (result, (!strict.is_empty()).then(|| strict.message()))
}

/// Requests cuja resposta esta usa e que precisam ser enviadas antes.
pub fn needs(scope: &Scope, request: &Request, auth: &Auth) -> BTreeSet<Uuid> {
    let (mut strict, mut lenient) = Default::default();
    let _ = build(scope, request, auth, &mut strict, &mut lenient);
    strict.needs.append(&mut lenient.needs);
    strict.needs
}

fn build(scope: &Scope, request: &Request, auth: &Auth, strict: &mut Problems, lenient: &mut Problems) -> Result<Prepared, String> {
    let mut url = build_url(scope, request, strict)?;
    let mut headers = vec![];
    for h in request.headers.iter().filter(|h| h.enabled && !h.key.trim().is_empty()) {
        headers.push((scope.resolve(h.key.trim(), strict), scope.resolve(&h.value, strict).trim().to_owned()));
    }

    let bearer_or_basic = match auth.kind {
        AuthKind::Inherit | AuthKind::None => None,
        AuthKind::Basic => {
            let user = scope.resolve(&auth.username, strict);
            let pass = scope.resolve(&auth.password, strict);
            let encoded = base64::engine::general_purpose::STANDARD.encode(format!("{user}:{pass}"));
            Some(format!("Basic {encoded}"))
        }
        AuthKind::Bearer => Some(format!("Bearer {}", scope.resolve(&auth.token, strict).trim())),
        AuthKind::ApiKey => {
            let key = scope.resolve(auth.key.trim(), strict);
            let value = scope.resolve(&auth.value, strict);
            if key.is_empty() {
                return Err(tr!("The API key authentication has no key name", "A autenticação por API key está sem o nome da chave").into());
            }
            // Uma chamada gRPC não tem query: a chave vai nos metadados.
            if auth.in_query && request.protocol != Protocol::Grpc {
                url.query_pairs_mut().append_pair(&key, &value);
            } else if !has_header(&headers, &key) {
                headers.push((key, value));
            }
            None
        }
    };
    // Um cabeçalho escrito à mão tem prioridade sobre a aba de autenticação.
    if let Some(value) = bearer_or_basic
        && !has_header(&headers, "authorization")
    {
        headers.push(("Authorization".into(), value));
    }

    let body = &request.body;
    let mut payload = Payload::Empty;
    let mut response = None;
    if request.protocol == Protocol::Grpc {
        let method = request.proto.method.trim().trim_start_matches('/').to_owned();
        if method.is_empty() {
            return Err(tr!("Choose the method to call", "Escolha o método a chamar").into());
        }
        let schema = request.proto.set.is_some().then(|| proto_set(scope, request)?.schema()).transpose()?;
        if let Some(s) = &schema
            && s.method(&method).is_none()
        {
            return Err(trf!("The .proto files have no method {method}", "Os arquivos .proto não têm o método {method}"));
        }
        let text = scope.resolve(&jsonc::strip(&body.text), lenient);
        payload = Payload::Grpc(Box::new(Grpc { schema, servers: scope.servers.clone(), method, text, once: false }));
    }
    if request.protocol == Protocol::Http {
        payload = match body.mode {
            BodyMode::None => Payload::Empty,
            BodyMode::Json => Payload::Text(scope.resolve(&jsonc::strip(&body.text), lenient)),
            BodyMode::Xml | BodyMode::Text => Payload::Text(scope.resolve(&body.text, lenient)),
            BodyMode::Form => {
                let mut form = url::form_urlencoded::Serializer::new(String::new());
                for kv in body.form.iter().filter(|kv| kv.enabled && !kv.is_blank()) {
                    form.append_pair(&scope.resolve(&kv.key, lenient), &scope.resolve(&kv.value, lenient));
                }
                Payload::Text(form.finish())
            }
            BodyMode::Multipart => Payload::Multipart(
                body.multipart
                    .iter()
                    .filter(|p| p.enabled && !p.key.is_empty())
                    .map(|p| Part {
                        enabled: true,
                        key: scope.resolve(&p.key, lenient),
                        value: scope.resolve(&p.value, lenient),
                        is_file: p.is_file,
                        content_type: scope.resolve(p.content_type.trim(), lenient),
                    })
                    .collect(),
            ),
            BodyMode::GraphQl => {
                let mut doc = serde_json::Map::new();
                let query = scope.resolve_braces(&body.graphql_query, lenient);
                let operation = graphql::query::parse(&query).operation_name(&body.graphql_operation);
                doc.insert("query".into(), query.into());
                if let Some(name) = operation {
                    doc.insert("operationName".into(), name.into());
                }
                let variables = scope.resolve(&jsonc::strip(&body.graphql_variables), strict);
                if !variables.trim().is_empty() && strict.is_empty() {
                    let value: serde_json::Value = serde_json::from_str(&variables)
                        .map_err(|e| trf!("The GraphQL variables are not valid JSON: {e}", "As variáveis do GraphQL não são um JSON válido: {e}"))?;
                    doc.insert("variables".into(), value);
                }
                Payload::Text(serde_json::Value::Object(doc).to_string())
            }
            BodyMode::Protobuf => {
                let (schema, p) = (proto_set(scope, request)?.schema()?, &request.proto);
                if !p.response.is_empty() {
                    schema.message(&p.response).ok_or_else(|| trf!("The .proto files have no message {}", "Os arquivos .proto não têm a mensagem {}", p.response))?;
                    response = Some((schema.clone(), p.response.clone()));
                }
                // Sem tipo de mensagem não há corpo: serve para um GET com resposta em Protobuf.
                if p.request.is_empty() {
                    Payload::Empty
                } else {
                    // Uma variável vazia deixaria o JSON inválido: aqui ela impede o envio.
                    let text = scope.resolve(&jsonc::strip(&body.text), strict);
                    if !strict.is_empty() {
                        return Err(strict.message());
                    }
                    Payload::Protobuf { bytes: schema.encode(&p.request, &text)?, text }
                }
            }
            BodyMode::Binary => {
                if body.file.is_empty() {
                    return Err(tr!("Choose the file to send as the body", "Escolha o arquivo a enviar no corpo").into());
                }
                Payload::File(scope.resolve(&body.file, strict))
            }
        };
        if body.mode == BodyMode::Multipart {
            // O boundary é gerado no envio; um valor manual quebraria o corpo.
            headers.retain(|(k, _)| !k.eq_ignore_ascii_case("content-type"));
        } else if let Some(ct) = body.mode.content_type()
            && !(body.mode == BodyMode::Protobuf && payload == Payload::Empty)
            && !has_header(&headers, "content-type")
        {
            headers.push(("Content-Type".into(), ct.into()));
        }
    }

    if response.is_some() && !has_header(&headers, "accept") {
        headers.push(("Accept".into(), "application/x-protobuf".into()));
    }

    for (k, v) in &headers {
        HeaderName::from_bytes(k.as_bytes()).map_err(|_| trf!("Invalid header name: {k:?}", "Nome de cabeçalho inválido: {k:?}"))?;
        HeaderValue::from_bytes(v.as_bytes()).map_err(|_| trf!("Invalid value in header {k}", "Valor inválido no cabeçalho {k}"))?;
    }
    let method = match request.method.trim() {
        _ if request.protocol == Protocol::Grpc => "POST".to_owned(),
        "" => "GET".to_owned(),
        m => m.to_owned(),
    };
    reqwest::Method::from_bytes(method.as_bytes()).map_err(|_| trf!("Invalid method: {method:?}", "Método inválido: {method:?}"))?;

    Ok(Prepared {
        protocol: request.protocol,
        method,
        url,
        headers,
        payload,
        response,
        warning: (!lenient.is_empty()).then(|| lenient.message()),
    })
}

fn proto_set<'a>(scope: &'a Scope, request: &Request) -> Result<&'a ProtoSet, String> {
    let id = request.proto.set.ok_or(tr!("Choose the .proto files that describe the messages", "Escolha os arquivos .proto que descrevem as mensagens"))?;
    let found = scope.protos.iter().find(|p| p.id == id).map(Arc::as_ref);
    found.ok_or_else(|| tr!("The .proto files of this request are gone. Choose others.", "Os arquivos .proto desta request não existem mais. Escolha outros.").into())
}

/// Endereço do servidor gRPC, com as variáveis no lugar.
pub fn server(scope: &Scope, request: &Request) -> Result<Url, String> {
    build_url(scope, request, &mut Problems::default())
}

/// O que é preciso para perguntar ao servidor gRPC o que ele oferece.
pub fn prepare_reflection(ws: &Workspace, request: &Request) -> Result<Prepared, String> {
    let mut r = request.clone();
    // O método e a mensagem ainda podem estar por escolher.
    (r.proto.set, r.proto.method, r.body.text) = (None, "-".into(), String::new());
    prepare(ws, &r)
}

fn build_url(scope: &Scope, request: &Request, problems: &mut Problems) -> Result<Url, String> {
    let (base, query, _) = urlparts::split(request.url.trim());
    if base.is_empty() {
        return Err(tr!("Enter the URL", "Informe a URL").into());
    }

    let mut text = String::new();
    for seg in parse(base, scope.bare) {
        match seg {
            Segment::Expr { raw, .. } => text.push_str(&scope.resolve(raw, problems)),
            Segment::Literal(s) => {
                for (piece, is_param) in urlparts::path_pieces(s) {
                    if !is_param {
                        text.push_str(piece);
                        continue;
                    }
                    let value = request.path_params.iter().find(|p| p.key == piece).map_or("", |p| &p.value);
                    if value.is_empty() {
                        problems.missing.insert(format!(":{piece}"));
                    }
                    text.push_str(&encode(&scope.resolve(value, problems)));
                }
            }
        }
    }

    let pairs: Vec<String> = urlparts::query_pairs(query.unwrap_or_default())
        .into_iter()
        .map(|(k, v)| {
            let plain = |s: &str| s.to_owned();
            match v {
                // `?{{query}}`: a variável pode conter a query inteira.
                None => scope.resolve(k, problems),
                Some(v) => format!(
                    "{}={}",
                    scope.resolve_with(k, scope.bare, problems, plain, encode),
                    scope.resolve_with(v, scope.bare, problems, plain, encode)
                ),
            }
        })
        .collect();
    if !problems.is_empty() {
        return Err(problems.message());
    }
    if !pairs.is_empty() {
        text.push(if text.contains('?') { '&' } else { '?' });
        text.push_str(&pairs.join("&"));
    }

    let ws = request.protocol == Protocol::WebSocket;
    if request.protocol == Protocol::Grpc {
        // `grpc://` é comum em configurações, e servidores na 443 sempre usam TLS.
        for (from, to) in [("grpcs://", "https://"), ("grpc://", "http://")] {
            if let Some(rest) = text.strip_prefix(from) {
                text = format!("{to}{rest}");
            }
        }
        if !text.contains("://") && text.split('/').next().is_some_and(|host| host.ends_with(":443")) {
            text.insert_str(0, "https://");
        }
    }
    if !text.contains("://") {
        text.insert_str(0, if ws { "ws://" } else { "http://" });
    }
    let url = Url::parse(&text).map_err(|e| trf!("Invalid URL ({e}): {text}", "URL inválida ({e}): {text}"))?;
    let allowed: &[&str] = if ws { &["ws", "wss", "http", "https"] } else { &["http", "https"] };
    if !allowed.contains(&url.scheme()) {
        return Err(match url.scheme() {
            "ws" | "wss" => tr!("For ws:// and wss://, change the request type to WebSocket", "Para ws:// e wss://, troque o tipo da request para WebSocket").into(),
            other => trf!("Unsupported scheme: {other}://", "Esquema não suportado: {other}://"),
        });
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope(vars: &[(&str, &str)]) -> Scope {
        let mut s = Scope { bare: true, ..Default::default() };
        s.add("t", &vars.iter().map(|(k, v)| KeyValue::new(*k, *v)).collect::<Vec<_>>());
        s
    }
    fn go(s: &Scope, r: &Request) -> Result<Prepared, String> {
        prepare_with(s, r, &r.auth)
    }

    #[test]
    fn encodes_values_but_keeps_typed_text() {
        let s = scope(&[("base", "https://h/v1"), ("q", "a&b=+1"), ("id", "x/y")]);
        let r = Request {
            url: "{{base}}/u/:id?q={{q}}&raw=a%20b+c d".into(),
            path_params: vec![KeyValue::new("id", "{{id}}")],
            ..Default::default()
        };
        assert_eq!(go(&s, &r).unwrap().url.as_str(), "https://h/v1/u/x%2Fy?q=a%26b%3D%2B1&raw=a%20b+c%20d");
    }

    #[test]
    fn blocks_missing_in_url_but_only_warns_in_body() {
        let r = Request { url: "{{base}}/x".into(), ..Default::default() };
        assert!(go(&scope(&[]), &r).unwrap_err().contains("base"));
        let r = Request { url: "h/:id".into(), ..Default::default() };
        assert!(go(&scope(&[]), &r).unwrap_err().contains(":id"));
        let mut r = Request { url: "localhost:8080/x".into(), ..Default::default() };
        r.body = Body { mode: BodyMode::Json, text: "{{nope}}".into(), ..Default::default() };
        let p = go(&scope(&[]), &r).unwrap();
        assert_eq!(p.url.as_str(), "http://localhost:8080/x");
        assert!(p.warning.unwrap().contains("nope"));
    }

    #[test]
    fn graphql_keeps_dollar_variables() {
        let mut r = Request { url: "http://h".into(), ..Default::default() };
        r.body = Body {
            mode: BodyMode::GraphQl,
            graphql_query: "query($uuid: ID!) { a(id: $uuid) }".into(),
            graphql_variables: "{\"uuid\": \"$uuid\"}".into(),
            ..Default::default()
        };
        let Payload::Text(t) = go(&scope(&[]), &r).unwrap().payload else { panic!() };
        let v: serde_json::Value = serde_json::from_str(&t).unwrap();
        assert_eq!(v["query"], "query($uuid: ID!) { a(id: $uuid) }");
        assert_eq!(v["variables"]["uuid"].as_str().unwrap().len(), 36);
    }

    #[test]
    fn explicit_header_beats_auth() {
        let mut r = Request { url: "http://h".into(), ..Default::default() };
        r.auth = Auth { kind: AuthKind::Basic, username: "u".into(), password: "p".into(), ..Default::default() };
        assert_eq!(go(&scope(&[]), &r).unwrap().headers, [("Authorization".into(), "Basic dTpw".into())]);
        r.headers = vec![KeyValue::new("authorization", "mine")];
        assert_eq!(go(&scope(&[]), &r).unwrap().headers.len(), 1);
    }
}
