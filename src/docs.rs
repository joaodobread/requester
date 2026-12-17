//! Documentação de uma API a partir das requests salvas e das respostas recebidas.
//! Serve à janela do app, à página HTML e ao OpenAPI. Segredos nunca entram.

use crate::answers::Answer;
use crate::jsonc;
use crate::model::*;
use crate::sync::{is_secret, secret_name};
use crate::urlparts;
use crate::vars::{Problems, Scope, Segment, parse};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashSet};
use uuid::Uuid;

/// Acima disto, as listas do exemplo ficam só com os primeiros itens.
const EXAMPLE_SIZE: usize = 20_000;

/// Resposta guardada junto da request, uma por status.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Example {
    /// O status. Com este nome, a sincronização junta as listas item a item.
    pub key: String,
    pub content_type: String,
    pub body: String,
}

impl Example {
    pub fn new(answer: &Answer) -> Self {
        let content_type = answer.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("content-type")).map(|(_, v)| v.clone()).unwrap_or_default();
        let body = match answer.json() {
            Some(v) => {
                let mut v = v.clone();
                hide(&mut v);
                if v.to_string().len() > EXAMPLE_SIZE {
                    shorten(&mut v);
                }
                cut(serde_json::to_string_pretty(&v).unwrap_or_default())
            }
            None => std::str::from_utf8(&answer.body).map(|t| cut(t.to_owned())).unwrap_or_default(),
        };
        Self { key: answer.status.to_string(), content_type, body }
    }

    pub fn status(&self) -> u16 {
        self.key.parse().unwrap_or_default()
    }

    /// Troca o exemplo do mesmo status.
    pub fn save(self, r: &mut Request) {
        r.examples.retain(|e| e.key != self.key);
        r.examples.push(self);
        r.examples.sort_by(|a, b| a.key.cmp(&b.key));
    }
}

fn cut(mut text: String) -> String {
    if text.len() > EXAMPLE_SIZE * 2 {
        text.truncate(text.floor_char_boundary(EXAMPLE_SIZE * 2));
        text.push_str("\n…");
    }
    text
}

pub const HIDDEN: &str = "[hidden]";

/// Esconde pelo nome do campo, ou por ter cara de JWT.
fn hide(v: &mut Value) {
    match v {
        Value::Object(o) => {
            for (k, v) in o {
                match v {
                    Value::String(s) if !s.is_empty() && !s.contains("{{") && secret_name(k) => *s = HIDDEN.into(),
                    v => hide(v),
                }
            }
        }
        Value::Array(a) => a.iter_mut().for_each(hide),
        Value::String(s) if s.starts_with("eyJ") && s.matches('.').count() == 2 => *s = HIDDEN.into(),
        _ => {}
    }
}

fn shorten(v: &mut Value) {
    match v {
        Value::Object(o) => o.values_mut().for_each(shorten),
        Value::Array(a) => {
            a.truncate(3);
            a.iter_mut().for_each(shorten);
        }
        _ => {}
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Path,
    Query,
    Header,
}

#[derive(Clone, Debug)]
pub struct Param {
    pub place: Place,
    pub name: String,
    pub example: String,
    pub optional: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Content {
    pub kind: String,
    pub text: String,
    pub json: Option<Value>,
    /// Campos de um formulário: nome, exemplo, é arquivo.
    pub form: Vec<(String, String, bool)>,
}

impl Content {
    /// Caminho e tipo de cada campo do JSON.
    pub fn fields(&self) -> Vec<(String, String)> {
        fn go(v: &Value, at: &str, out: &mut Vec<(String, String)>) {
            let Value::Object(o) = v else { return };
            for (k, v) in o {
                let (mut at, mut v) = (if at.is_empty() { k.clone() } else { format!("{at}.{k}") }, v);
                let mut lists = String::new();
                while let Value::Array(a) = v {
                    lists.push_str(tr!("list of ", "lista de "));
                    at.push_str("[]");
                    v = a.first().unwrap_or(&Value::Null);
                }
                out.push((at.clone(), format!("{lists}{}", kind(v))));
                if out.len() < 200 {
                    go(v, &at, out);
                }
            }
        }
        let mut out = vec![];
        let mut v = self.json.as_ref().unwrap_or(&Value::Null);
        let mut at = String::new();
        while let Value::Array(a) = v {
            at.push_str("[]");
            v = a.first().unwrap_or(&Value::Null);
        }
        go(v, &at, &mut out);
        out
    }
}

fn kind(v: &Value) -> &'static str {
    match v {
        Value::Null => tr!("null", "nulo"),
        Value::Bool(_) => tr!("boolean", "booleano"),
        Value::Number(n) if n.is_f64() => tr!("decimal number", "número decimal"),
        Value::Number(_) => tr!("integer", "número inteiro"),
        Value::String(_) => tr!("text", "texto"),
        Value::Array(_) => tr!("list", "lista"),
        Value::Object(_) => tr!("object", "objeto"),
    }
}

#[derive(Clone, Debug)]
pub struct Reply {
    pub status: u16,
    pub content: Content,
    /// Guardada como exemplo, e não só recebida nesta sessão.
    pub saved: bool,
}

#[derive(Clone, Debug)]
pub struct Route {
    pub id: Uuid,
    pub group: String,
    pub name: String,
    pub method: String,
    pub server: String,
    /// `/users/{id}`
    pub path: String,
    pub description: String,
    pub auth: Auth,
    pub params: Vec<Param>,
    pub body: Option<Content>,
    pub replies: Vec<Reply>,
}

#[derive(Clone, Debug, Default)]
pub struct Docs {
    pub title: String,
    pub description: String,
    /// Endereço e de qual ambiente.
    pub servers: Vec<(String, String)>,
    pub routes: Vec<Route>,
}

pub fn reason(status: u16) -> &'static str {
    if status < 100 {
        return crate::proto::code_name(status);
    }
    reqwest::StatusCode::from_u16(status).ok().and_then(|s| s.canonical_reason()).unwrap_or_default()
}

struct Builder<'a> {
    ws: &'a Workspace,
    /// Variáveis marcadas como secretas, ou com nome de segredo.
    secrets: HashSet<&'a str>,
    /// De cada rota, a variável que traz o servidor.
    sources: BTreeMap<String, usize>,
    scopes: Vec<Scope>,
    routes: Vec<Route>,
}

/// `root` vazio documenta tudo.
pub fn build(ws: &Workspace, root: Option<Uuid>) -> Docs {
    let only = if let [Node::Folder(f)] = &ws.items[..] { Some(f.id) } else { None };
    let root = root.or(only);
    let mut b = Builder { ws, secrets: HashSet::new(), sources: BTreeMap::new(), scopes: vec![], routes: vec![] };
    b.secrets_of(&ws.globals);
    ws.environments.iter().for_each(|e| b.secrets_of(&e.variables));
    fn folders<'a>(b: &mut Builder<'a>, items: &'a [Node]) {
        for n in items {
            if let Node::Folder(f) = n {
                b.secrets_of(&f.variables);
                folders(b, &f.items);
            }
        }
    }
    folders(&mut b, &ws.items);

    let mut scope = Scope { bare: ws.settings.bare_generators, ..Default::default() };
    scope.add("", &ws.globals);
    let mut auth = Auth { kind: AuthKind::None, ..Default::default() };
    for f in root.map(|id| ws.ancestors(id)).unwrap_or_default() {
        scope.add("", &f.variables);
        auth = inherit(&f.auth, &auth);
    }
    let node = root.and_then(|id| ws.node(id));
    let mut docs = Docs { title: tr!("My API", "Minha API").into(), ..Default::default() };
    match node {
        Some(Node::Folder(f)) => {
            docs.title = f.name.clone();
            docs.description = f.description.clone();
            b.folder(f, "", &scope, &auth);
        }
        Some(Node::Request(r)) => {
            docs.title = r.name.clone();
            b.items(std::slice::from_ref(node.unwrap_or(&ws.items[0])), "", &scope, &auth);
        }
        None => b.items(&ws.items, "", &scope, &auth),
    }

    // O servidor mais usado, no ambiente ativo e nos outros.
    let mut count: Vec<(&str, usize)> = vec![];
    for r in b.routes.iter().filter(|r| !r.server.is_empty()) {
        match count.iter_mut().find(|(s, _)| *s == r.server) {
            Some((_, n)) => *n += 1,
            None => count.push((&r.server, 1)),
        }
    }
    if let Some((main, _)) = count.iter().rev().max_by_key(|(_, n)| *n) {
        docs.servers.push(((*main).to_owned(), ws.active_environment().map(|e| e.name.clone()).unwrap_or_default()));
        if let Some((variable, _)) = b.sources.iter().max_by_key(|(_, n)| **n)
            && b.scopes.iter().any(|s| b.server(variable, s) == *main)
        {
            for env in ws.environments.iter().filter(|e| Some(e.id) != ws.active_env && e.variables.iter().any(|v| v.enabled && v.key.trim() == variable)) {
                let mut scope = b.scopes[0].clone();
                scope.add("", &env.variables);
                let server = b.server(variable, &scope);
                if !server.is_empty() && docs.servers.iter().all(|(s, _)| *s != server) {
                    docs.servers.push((server, env.name.clone()));
                }
            }
        }
    }
    docs.routes = b.routes;
    docs
}

fn inherit(own: &Auth, parent: &Auth) -> Auth {
    if own.kind == AuthKind::Inherit { parent.clone() } else { own.clone() }
}

impl<'a> Builder<'a> {
    fn secrets_of(&mut self, list: &'a [KeyValue]) {
        self.secrets.extend(list.iter().filter(|kv| is_secret(kv)).map(|kv| kv.key.trim()));
    }

    fn folder(&mut self, f: &'a Folder, group: &str, scope: &Scope, auth: &Auth) {
        let mut scope = scope.clone();
        scope.add("", &f.variables);
        self.items(&f.items, group, &scope, &inherit(&f.auth, auth));
    }

    fn items(&mut self, items: &'a [Node], group: &str, outer: &Scope, auth: &Auth) {
        let mut scope = outer.clone();
        if let Some(env) = self.ws.active_environment() {
            scope.add("", &env.variables);
        }
        // Requests soltas antes das pastas, para cada grupo ficar em um bloco só.
        for r in items.iter().filter_map(|n| if let Node::Request(r) = n { Some(r) } else { None }) {
            let route = self.route(r, group, &scope, auth);
            self.routes.push(route);
        }
        self.scopes.push(scope);
        for f in items.iter().filter_map(|n| if let Node::Folder(f) = n { Some(f) } else { None }) {
            let name = if group.is_empty() { f.name.clone() } else { format!("{group} / {}", f.name) };
            self.folder(f, &name, outer, auth);
        }
    }

    /// Endereço que está na variável, se puder aparecer.
    fn server(&self, variable: &str, scope: &Scope) -> String {
        if self.secrets.contains(variable) {
            return String::new();
        }
        let url = scope.resolve(&format!("{{{{{variable}}}}}"), &mut Problems::default());
        let url = url.trim().trim_end_matches('/');
        match url {
            "" => String::new(),
            u if u.contains("{{") => String::new(),
            u if u.contains("://") => u.to_owned(),
            u => format!("http://{u}"),
        }
    }

    /// Troca as variáveis pelos valores, menos as secretas e os geradores.
    fn fill(&self, text: &str, scope: &Scope) -> String {
        parse(text, scope.bare)
            .into_iter()
            .map(|s| match s {
                Segment::Literal(s) => s,
                Segment::Expr { raw, inner } if self.secrets.contains(inner) => raw,
                Segment::Expr { raw, inner } => scope.get(inner).map(|(v, _)| v).filter(|v| !v.is_empty()).unwrap_or(raw),
            })
            .collect()
    }

    fn param(&self, place: Place, kv: &KeyValue, scope: &Scope) -> Param {
        let example = if is_secret(kv) { String::new() } else { self.fill(&kv.value, scope) };
        Param { place, name: kv.key.trim().to_owned(), example, optional: !kv.enabled }
    }

    fn route(&mut self, r: &Request, group: &str, scope: &Scope, auth: &Auth) -> Route {
        let auth = inherit(&r.auth, auth);
        let mut params = vec![];
        let (server, path) = self.path(&r.url, scope, &mut params);
        for name in urlparts::path_param_names(&r.url) {
            let kv = r.path_params.iter().find(|p| p.key == name).cloned().unwrap_or(KeyValue::new(name, ""));
            params.push(Param { optional: false, ..self.param(Place::Path, &kv, scope) });
        }
        params.extend(r.params.iter().filter(|p| !p.key.trim().is_empty()).map(|p| self.param(Place::Query, p, scope)));
        params.extend(
            r.headers
                .iter()
                .filter(|h| !h.key.trim().is_empty() && !["content-type", "accept", "authorization"].contains(&h.key.trim().to_lowercase().as_str()))
                .map(|h| self.param(Place::Header, h, scope)),
        );
        let mut replies: Vec<Reply> = r.examples.iter().map(|e| reply(e, true)).collect();
        // Sem exemplo salvo para o status, vale a resposta mais recente de qualquer ambiente.
        let mut received: Vec<_> = self.ws.answers.iter().filter(|((id, _), _)| *id == r.id).map(|(_, a)| a).collect();
        received.sort_by_key(|a| std::cmp::Reverse(a.at));
        for a in received {
            if replies.iter().all(|e| e.status != a.status) {
                replies.push(reply(&Example::new(a), false));
            }
        }
        replies.sort_by_key(|r| r.status);
        let ws = r.protocol == Protocol::WebSocket;
        let grpc = r.protocol == Protocol::Grpc;
        let path = if grpc { format!("/{}", r.proto.method) } else { path };
        Route {
            id: r.id,
            group: group.to_owned(),
            name: r.name.clone(),
            method: if ws { "WS".into() } else if grpc { "gRPC".into() } else { r.method.trim().to_uppercase() },
            server,
            path,
            description: r.description.trim().to_owned(),
            auth,
            params,
            body: if ws { None } else { self.body(r, scope) },
            replies,
        }
    }

    /// Servidor e caminho com `{nome}`. Uma variável no meio do caminho também é um parâmetro.
    fn path(&mut self, url: &str, scope: &Scope, params: &mut Vec<Param>) -> (String, String) {
        let base = urlparts::split(url.trim()).0;
        let mut segments = parse(base, scope.bare);
        let mut server = String::new();
        match segments.first().copied() {
            Some(Segment::Expr { inner, .. }) => {
                server = self.server(inner, scope);
                *self.sources.entry(inner.to_owned()).or_default() += 1;
                segments.remove(0);
            }
            Some(Segment::Literal(s)) => {
                let host = s.find("://").map_or(0, |i| i + 3);
                let end = s[host..].find('/').map_or(s.len(), |i| host + i);
                if end < s.len() || segments.len() == 1 {
                    server = if host > 0 || end == 0 { s[..end].to_owned() } else { format!("http://{}", &s[..end]) };
                    segments[0] = Segment::Literal(&s[end..]);
                }
            }
            None => {}
        }
        let mut path = String::new();
        for s in segments {
            match s {
                Segment::Literal(s) => {
                    for (piece, named) in urlparts::path_pieces(s) {
                        if named {
                            path.push_str(&format!("{{{piece}}}"));
                        } else {
                            // O `:` antes do nome fica de fora.
                            path.push_str(piece);
                        }
                    }
                }
                Segment::Expr { inner, .. } => {
                    let name: String = inner.chars().filter(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.')).collect();
                    path.push_str(&format!("{{{name}}}"));
                    if params.iter().all(|p| p.name != name) {
                        let mut kv = KeyValue::new(name, format!("{{{{{inner}}}}}"));
                        kv.secret = Some(self.secrets.contains(inner));
                        params.push(Param { optional: false, ..self.param(Place::Path, &kv, scope) });
                    }
                }
            }
        }
        if !path.starts_with('/') {
            path.insert(0, '/');
        }
        (server, path)
    }

    fn body(&self, r: &Request, scope: &Scope) -> Option<Content> {
        let b = &r.body;
        let written = r.headers.iter().find(|h| h.enabled && h.key.trim().eq_ignore_ascii_case("content-type")).map(|h| h.value.clone());
        let mut c = Content { kind: written.or(b.mode.content_type().map(str::to_owned)).unwrap_or_default(), ..Default::default() };
        let grpc = r.protocol == Protocol::Grpc;
        if grpc {
            c.kind = r.proto.set.and_then(|id| scope.protos.iter().find(|p| p.id == id)).and_then(|p| Some(p.schema().ok()?.method(&r.proto.method)?.input.clone())).unwrap_or_else(|| "application/grpc".into());
        }
        match if grpc { BodyMode::Json } else { b.mode } {
            BodyMode::None => return None,
            BodyMode::Json | BodyMode::Protobuf => match self.sample(&b.text, scope) {
                Some(v) => {
                    c.text = serde_json::to_string_pretty(&v).unwrap_or_default();
                    c.json = Some(v);
                }
                None => c.text = cut(self.fill(&b.text, scope)),
            },
            BodyMode::Xml | BodyMode::Text => c.text = cut(self.fill(&b.text, scope)),
            BodyMode::Form => {
                c.form = b.form.iter().filter(|kv| !kv.key.is_empty()).map(|kv| self.param(Place::Query, kv, scope)).map(|p| (p.name, p.example, false)).collect();
            }
            BodyMode::Multipart => {
                c.kind = "multipart/form-data".into();
                let parts = b.multipart.iter().filter(|p| !p.key.is_empty());
                c.form = parts.map(|p| (p.key.clone(), if p.is_file { String::new() } else { self.param(Place::Query, &KeyValue::new(&p.key, &p.value), scope).example }, p.is_file)).collect();
            }
            BodyMode::GraphQl => {
                let mut v = json!({"query": b.graphql_query});
                if let Some(name) = crate::graphql::query::parse(&b.graphql_query).operation_name(&b.graphql_operation) {
                    v["operationName"] = name.into();
                }
                if let Some(variables) = self.sample(&b.graphql_variables, scope) {
                    v["variables"] = variables;
                }
                c.text = b.graphql_query.clone();
                c.json = Some(v);
            }
            BodyMode::Binary => {}
        }
        Some(c)
    }

    /// O corpo como JSON, mesmo com variáveis fora de aspas.
    fn sample(&self, text: &str, scope: &Scope) -> Option<Value> {
        let text = jsonc::strip(text);
        let mut out = String::with_capacity(text.len());
        let mut inside = false;
        for s in parse(&text, scope.bare) {
            match s {
                Segment::Literal(s) => {
                    let mut escaped = false;
                    for c in s.bytes() {
                        match c {
                            _ if escaped => escaped = false,
                            b'\\' => escaped = inside,
                            b'"' => inside = !inside,
                            _ => {}
                        }
                    }
                    out.push_str(s);
                }
                Segment::Expr { raw, .. } => {
                    let value = self.fill(raw, scope);
                    let quoted = Value::from(value.as_str()).to_string();
                    if inside {
                        out.push_str(&quoted[1..quoted.len() - 1]);
                    } else if serde_json::from_str::<Value>(&value).is_ok() {
                        out.push_str(&value);
                    } else {
                        out.push_str(&quoted);
                    }
                }
            }
        }
        let mut v = serde_json::from_str(&out).ok()?;
        hide(&mut v);
        Some(v)
    }
}

fn reply(e: &Example, saved: bool) -> Reply {
    let json = serde_json::from_str(&e.body).ok();
    Reply { status: e.status(), content: Content { kind: e.content_type.clone(), text: e.body.clone(), json, form: vec![] }, saved }
}

// ---------------------------------------------------------------- OpenAPI

/// Esquema do JSON Schema usado pelo OpenAPI 3.0, deduzido de um exemplo.
fn schema(v: &Value) -> Value {
    match v {
        Value::Null => json!({"nullable": true}),
        Value::Bool(_) => json!({"type": "boolean"}),
        Value::Number(n) => json!({"type": if n.is_f64() { "number" } else { "integer" }}),
        Value::String(_) => json!({"type": "string"}),
        Value::Array(a) => json!({"type": "array", "items": a.first().map_or(json!({}), schema)}),
        Value::Object(o) => json!({"type": "object", "properties": o.iter().map(|(k, v)| (k.clone(), schema(v))).collect::<Map<_, _>>()}),
    }
}

fn media(kind: &str) -> String {
    match kind.split(';').next().unwrap_or_default().trim() {
        "" => "text/plain".into(),
        k => k.to_lowercase(),
    }
}

/// Um conteúdo e o seu exemplo, com nome para caberem vários.
fn put_content(target: &mut Value, c: &Content, name: &str) {
    let slot = &mut target["content"][media(&c.kind)];
    let example = if !c.form.is_empty() {
        let mut properties = Map::new();
        let mut example = Map::new();
        for (k, v, file) in &c.form {
            properties.insert(k.clone(), if *file { json!({"type": "string", "format": "binary"}) } else { json!({"type": "string"}) });
            if !file && !v.is_empty() {
                example.insert(k.clone(), v.clone().into());
            }
        }
        slot["schema"] = json!({"type": "object", "properties": properties});
        Value::Object(example)
    } else if let Some(v) = &c.json {
        if slot["schema"].is_null() {
            slot["schema"] = schema(v);
        }
        v.clone()
    } else if c.text.is_empty() {
        slot["schema"] = json!({"type": "string", "format": "binary"});
        return;
    } else {
        slot["schema"] = json!({"type": "string"});
        c.text.clone().into()
    };
    let mut key = name.to_owned();
    let mut n = 2;
    while !slot["examples"][&key].is_null() {
        key = format!("{name} ({n})");
        n += 1;
    }
    slot["examples"][key] = json!({"value": example});
}

/// O que não cabe no formato vai nos avisos.
pub fn openapi(docs: &Docs) -> (Value, Vec<String>) {
    let mut paths = json!({});
    let mut schemes = Map::new();
    let mut tags: Vec<&str> = vec![];
    let mut skipped = 0;
    let main = docs.servers.first().map(|(s, _)| s.as_str()).unwrap_or_default();
    for r in &docs.routes {
        let method = r.method.to_lowercase();
        if !["get", "put", "post", "delete", "options", "head", "patch", "trace"].contains(&method.as_str()) {
            skipped += 1;
            continue;
        }
        if !r.group.is_empty() && !tags.contains(&r.group.as_str()) {
            tags.push(&r.group);
        }
        // A mesma rota em várias requests vira uma operação com vários exemplos.
        let op = &mut paths[&r.path][method];
        if op.is_null() {
            *op = json!({"summary": r.name});
            if !r.description.is_empty() {
                op["description"] = r.description.clone().into();
            }
            if !r.group.is_empty() {
                op["tags"] = json!([r.group]);
            }
            if !r.server.is_empty() && r.server != main {
                op["servers"] = json!([{"url": r.server}]);
            }
            let scheme = match r.auth.kind {
                AuthKind::Basic => Some(("basic".to_owned(), json!({"type": "http", "scheme": "basic"}))),
                AuthKind::Bearer => Some(("bearer".to_owned(), json!({"type": "http", "scheme": "bearer"}))),
                AuthKind::ApiKey if !r.auth.key.is_empty() => {
                    let name: String = r.auth.key.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')).collect();
                    Some((format!("key-{name}"), json!({"type": "apiKey", "name": r.auth.key, "in": if r.auth.in_query { "query" } else { "header" }})))
                }
                _ => None,
            };
            if let Some((name, scheme)) = scheme {
                op["security"] = json!([{&name: []}]);
                schemes.insert(name, scheme);
            }
            op["responses"] = json!({});
        }
        for p in &r.params {
            let place = match p.place {
                Place::Path => "path",
                Place::Query => "query",
                Place::Header => "header",
            };
            if op["parameters"].as_array().is_some_and(|l| l.iter().any(|o| o["name"] == *p.name && o["in"] == place)) {
                continue;
            }
            let mut v = json!({"name": p.name, "in": place, "required": p.place == Place::Path, "schema": {"type": "string"}});
            if !p.example.is_empty() {
                let typed = serde_json::from_str::<Value>(&p.example).ok().filter(|v| v.is_number() || v.is_boolean());
                let example = typed.unwrap_or_else(|| p.example.clone().into());
                v["schema"] = schema(&example);
                v["example"] = example;
            }
            match op["parameters"].as_array_mut() {
                Some(l) => l.push(v),
                None => op["parameters"] = json!([v]),
            }
        }
        if let Some(c) = &r.body {
            put_content(&mut op["requestBody"], c, &r.name);
        }
        for a in &r.replies {
            let slot = &mut op["responses"][a.status.to_string()];
            slot["description"] = reason(a.status).into();
            if !a.content.text.is_empty() {
                put_content(slot, &a.content, &r.name);
            }
        }
    }
    for item in paths.as_object_mut().into_iter().flat_map(|p| p.values_mut()) {
        for op in item.as_object_mut().into_iter().flat_map(|o| o.values_mut()) {
            // O formato exige ao menos uma resposta.
            if op["responses"].as_object().is_none_or(Map::is_empty) {
                op["responses"] = json!({"default": {"description": tr!("No example saved", "Nenhum exemplo salvo")}});
            }
        }
    }
    let mut v = json!({"openapi": "3.0.3", "info": {"title": docs.title, "version": "1.0.0"}});
    if !docs.description.is_empty() {
        v["info"]["description"] = docs.description.clone().into();
    }
    if !docs.servers.is_empty() {
        v["servers"] = docs.servers.iter().map(|(url, name)| if name.is_empty() { json!({"url": url}) } else { json!({"url": url, "description": name}) }).collect();
    }
    if !tags.is_empty() {
        v["tags"] = tags.iter().map(|t| json!({"name": t})).collect();
    }
    v["paths"] = paths;
    if !schemes.is_empty() {
        v["components"] = json!({"securitySchemes": schemes});
    }
    let warnings = match skipped {
        0 => vec![],
        n => vec![trf!("{n} without an equivalent in OpenAPI (WebSocket, gRPC or custom method) were left out", "{n} sem equivalente no OpenAPI (WebSocket, gRPC ou método próprio) ficaram de fora")],
    };
    (v, warnings)
}

// ---------------------------------------------------------------- HTML

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

pub fn auth_text(a: &Auth) -> String {
    match a.kind {
        AuthKind::Inherit | AuthKind::None => String::new(),
        AuthKind::Basic => tr!("User and password (Basic)", "Usuário e senha (Basic)").into(),
        AuthKind::Bearer => tr!("Token (Bearer)", "Token (Bearer)").into(),
        AuthKind::ApiKey if a.in_query => trf!("API key in the parameter {}", "API key no parâmetro {}", a.key),
        AuthKind::ApiKey => trf!("API key in the header {}", "API key no cabeçalho {}", a.key),
    }
}

pub fn place_text(p: Place) -> &'static str {
    match p {
        Place::Path => tr!("path", "caminho"),
        Place::Query => "query",
        Place::Header => tr!("header", "cabeçalho"),
    }
}

/// Uma página só, sem nada de fora. Cada rota fica fechada até alguém abrir.
pub fn html(docs: &Docs) -> String {
    let content = |c: &Content| {
        let mut out = String::new();
        if !c.form.is_empty() {
            out.push_str("<table>");
            for (k, v, file) in &c.form {
                out.push_str(&format!("<tr><td><code>{}</code></td><td>{}</td></tr>", esc(k), if *file { tr!("file", "arquivo").into() } else { esc(v) }));
            }
            out.push_str("</table>");
        }
        if !c.text.is_empty() {
            out.push_str(&format!("<pre>{}</pre>", esc(&c.text)));
        }
        let fields = c.fields();
        if !fields.is_empty() {
            out.push_str(&format!("<details class=f><summary>{}</summary><table>", tr!("Fields", "Campos")));
            for (k, t) in fields {
                out.push_str(&format!("<tr><td><code>{}</code></td><td>{t}</td></tr>", esc(&k)));
            }
            out.push_str("</table></details>");
        }
        out
    };
    let mut body = format!("<h1>{}</h1>", esc(&docs.title));
    if !docs.description.is_empty() {
        body.push_str(&format!("<p class=t>{}</p>", esc(&docs.description)));
    }
    for (url, name) in &docs.servers {
        body.push_str(&format!("<p><code>{}</code> <small>{}</small></p>", esc(url), esc(name)));
    }
    body.push_str(&format!("<input id=q type=search placeholder=\"{0}\" aria-label=\"{0}\">", tr!("Filter by name or path", "Filtrar por nome ou caminho")));
    let main = docs.servers.first().map(|(s, _)| s.as_str()).unwrap_or_default();
    let mut group = "";
    for (i, r) in docs.routes.iter().enumerate() {
        if i == 0 || r.group != group {
            if i > 0 {
                body.push_str("</section>");
            }
            body.push_str("<section>");
            if !r.group.is_empty() {
                body.push_str(&format!("<h2>{}</h2>", esc(&r.group)));
            }
            group = &r.group;
        }
        let server = if r.server != main { r.server.as_str() } else { "" };
        body.push_str(&format!(
            "<details class=r><summary><b class=\"m {0}\">{0}</b> <code>{1}{2}</code> <span>{3}</span></summary><div>",
            esc(&r.method), esc(server), esc(&r.path), esc(&r.name)
        ));
        if !r.description.is_empty() {
            body.push_str(&format!("<p class=t>{}</p>", esc(&r.description)));
        }
        let auth = auth_text(&r.auth);
        if !auth.is_empty() {
            body.push_str(&format!("<p>{}: {}</p>", tr!("Authentication", "Autenticação"), esc(&auth)));
        }
        if !r.params.is_empty() {
            body.push_str(&format!("<h3>{}</h3><table>", tr!("Parameters", "Parâmetros")));
            for p in &r.params {
                let optional = if p.optional { tr!(", optional", ", opcional") } else { "" };
                body.push_str(&format!("<tr><td><code>{}</code></td><td>{}{optional}</td><td>{}</td></tr>", esc(&p.name), place_text(p.place), esc(&p.example)));
            }
            body.push_str("</table>");
        }
        if let Some(c) = &r.body {
            body.push_str(&format!("<h3>{} <small>{}</small></h3>{}", tr!("Body", "Corpo"), esc(&c.kind), content(c)));
        }
        for a in &r.replies {
            let class = a.status / 100;
            body.push_str(&format!("<h3>{} <b class=s{class}>{} {}</b></h3>{}", tr!("Response", "Resposta"), a.status, reason(a.status), content(&a.content)));
        }
        body.push_str("</div></details>");
    }
    if !docs.routes.is_empty() {
        body.push_str("</section>");
    }
    format!(
        "<!doctype html>\n<html lang=\"{}\"><head><meta charset=utf-8><meta name=viewport content=\"width=device-width\"><title>{}</title><style>{STYLE}</style></head><body><main>{body}</main><script>{SCRIPT}</script></body></html>\n",
        tr!("en", "pt-BR"),
        esc(&docs.title)
    )
}

const STYLE: &str = ":root{color-scheme:light dark;--l:#8884}body{font:16px/1.5 system-ui,sans-serif;margin:0}main{max-width:60rem;margin:auto;padding:1.5rem}\
h1{margin:0}h2{font-size:1.1rem;margin:2rem 0 .5rem}h3{font-size:1rem;margin:1.25rem 0 .4rem}code,pre{font:.875em/1.5 ui-monospace,monospace}small{opacity:.7;font-weight:400}\
input{font:inherit;width:100%;box-sizing:border-box;padding:.5rem .75rem;margin-top:1rem;border:1px solid var(--l);border-radius:6px}\
.r{border-top:1px solid var(--l)}summary{cursor:pointer;padding:.5rem 0;overflow-wrap:anywhere}summary span{opacity:.75}.r>div{padding:0 0 1rem 1.1rem}.t{white-space:pre-wrap}\
pre{overflow:auto;max-height:28rem;padding:.75rem;border:1px solid var(--l);border-radius:6px;margin:.25rem 0}table{border-collapse:collapse}td{padding:.2rem 1.5rem .2rem 0;vertical-align:top;overflow-wrap:anywhere}\
.m{display:inline-block;min-width:4.2rem;font-size:.8rem}.GET,.s2{color:light-dark(#1f7a3a,#7cc88d)}.POST,.s4{color:light-dark(#a85f0c,#e8a657)}.PUT,.PATCH,.s3{color:light-dark(#1d62b5,#73b1f2)}.DELETE,.s5{color:light-dark(#c03434,#f07b7b)}";

const SCRIPT: &str = "q.oninput=()=>{const t=q.value.toLowerCase();document.querySelectorAll('section').forEach(s=>{let n=0;s.querySelectorAll('.r').forEach(r=>{const y=r.firstChild.textContent.toLowerCase().includes(t);r.hidden=!y;n+=y});s.hidden=!n})}";

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn workspace() -> Workspace {
        let mut create = Request {
            name: "Criar <pedido>".into(),
            method: "POST".into(),
            url: "{{base}}/users/:id/orders/{{shop}}?dry=true&token=abc".into(),
            path_params: vec![KeyValue::new("id", "{{userId}}")],
            headers: vec![KeyValue::new("X-Trace", "1"), KeyValue::new("X-Api-Key", "segredo1")],
            body: Body { mode: BodyMode::Json, text: "{\"user\": {{userId}}, // quem\n \"password\": \"segredo2\", \"note\": \"{{tk}} {{$uuid}}\", \"items\": [{\"sku\": \"a\", \"n\": 1.5}]}".into(), ..Default::default() },
            ..Default::default()
        };
        urlparts::params_from_url(&mut create);
        let again = Request { name: "Outro".into(), method: "POST".into(), url: "{{base}}/users/:id/orders/{{shop}}".into(), body: Body { mode: BodyMode::Json, text: "[1]".into(), ..Default::default() }, ..Default::default() };
        let other = Request { name: "Fora".into(), url: "https://x.com".into(), auth: Auth { kind: AuthKind::ApiKey, key: "X-K".into(), value: "segredo3".into(), ..Default::default() }, ..Default::default() };
        let socket = Request { name: "WS".into(), protocol: Protocol::WebSocket, url: "wss://x.com/ws".into(), ..Default::default() };
        let id = create.id;
        let inner = Folder { name: "Pedidos".into(), items: vec![Node::Request(Box::new(create)), Node::Request(Box::new(again))], ..Default::default() };
        let root = Folder {
            name: "Loja".into(),
            auth: Auth { kind: AuthKind::Bearer, token: "segredo4".into(), ..Default::default() },
            items: vec![Node::Folder(inner), Node::Request(Box::new(other)), Node::Request(Box::new(socket))],
            ..Default::default()
        };
        let env = |name: &str, host: &str| Environment { name: name.into(), variables: vec![KeyValue::new("base", host), KeyValue::new("userId", "42"), KeyValue { secret: Some(true), ..KeyValue::new("tk", "segredo5") }], ..Default::default() };
        let mut ws = Workspace { items: vec![Node::Folder(root)], environments: vec![env("dev", "https://dev/v1/"), env("prod", "https://prod/v1")], ..Default::default() };
        ws.active_env = Some(ws.environments[0].id);
        let body = br#"{"id":7,"access_token":"segredo6","any":"eyJhbGciOi.eyJzdWIi.segredo7","list":[{"a":null}]}"#;
        ws.answers.insert((id, ws.active_env), Arc::new(Answer::new(201, vec![("content-type".into(), "application/json; charset=utf-8".into())], body.to_vec())));
        ws
    }

    #[test]
    fn documents_without_secrets() {
        let ws = workspace();
        let docs = build(&ws, Some(ws.items[0].id()));
        assert_eq!(docs.servers, [("https://dev/v1".into(), "dev".into()), ("https://prod/v1".into(), "prod".into())]);
        let r = docs.routes.iter().find(|r| r.name.starts_with("Criar")).unwrap();
        assert_eq!((r.path.as_str(), r.group.as_str(), r.auth.kind), ("/users/{id}/orders/{shop}", "Pedidos", AuthKind::Bearer));
        let param = |n: &str| r.params.iter().find(|p| p.name == n).unwrap().example.as_str();
        assert_eq!((param("id"), param("shop"), param("dry"), param("X-Trace"), param("token")), ("42", "{{shop}}", "true", "1", ""));
        assert_eq!(r.body.as_ref().unwrap().json.as_ref().unwrap()["user"], 42);
        assert!(r.replies[0].content.fields().contains(&("list[].a".into(), "null".into())));

        let (spec, warnings) = openapi(&docs);
        let page = html(&docs);
        assert!(!format!("{spec}{page}").contains("segredo"), "{spec}");
        assert!(warnings.len() == 1 && page.contains("Criar &lt;pedido&gt;") && page.matches("<section>").count() == page.matches("</section>").count());
        let op = &spec["paths"]["/users/{id}/orders/{shop}"]["post"];
        assert_eq!(op["requestBody"]["content"]["application/json"]["examples"].as_object().unwrap().len(), 2);
        assert_eq!(op["responses"]["201"]["content"]["application/json"]["schema"]["properties"]["id"]["type"], "integer");
        assert_eq!(op["parameters"].as_array().unwrap().len(), 6);
        assert_eq!(spec["paths"]["/"]["get"]["servers"][0]["url"], "https://x.com");

        let back = crate::interop::import(&spec.to_string()).unwrap();
        let Node::Folder(f) = &back.items[0] else { panic!() };
        assert_eq!((f.name.as_str(), f.variables[0].value.as_str()), ("Loja", "https://dev/v1"));
    }

    #[test]
    fn big_examples_are_shortened() {
        let body = json!({"list": vec![json!({"text": "x".repeat(100)}); 1000]}).to_string();
        let e = Example::new(&Answer::new(200, vec![], body.into()));
        assert_eq!(serde_json::from_str::<Value>(&e.body).unwrap()["list"].as_array().unwrap().len(), 3);
        let mut r = Request::default();
        e.clone().save(&mut r);
        Example { key: "404".into(), ..e.clone() }.save(&mut r);
        e.save(&mut r);
        assert_eq!(r.examples.iter().map(Example::status).collect::<Vec<_>>(), [200, 404]);
        assert_eq!(build(&Workspace::default(), None).routes.len(), 0);
    }
}
