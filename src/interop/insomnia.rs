//! Insomnia: lê a exportação v4 (JSON, lista plana) e a v5 (YAML, aninhada); escreve a v4.

use super::{Imported, text};
use crate::answers::{self, CALL, Source};
use crate::model::*;
use crate::urlparts;
use crate::vars::{Scope, Segment, parse};
use base64::Engine as _;
use serde_json::{Value, json};
use std::collections::BTreeSet;

type Lost = BTreeSet<String>;

fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

/// `{% response 'body', 'req_1', 'b64::…::46b', 'never', 60 %}` → `{{$response(req_1, $.x)}}`.
/// O id vira o nome da request em `name_responses`.
fn response(tag: &str) -> Option<String> {
    let args: Vec<&str> = tag.strip_prefix("response")?.split(',').map(|a| a.trim().trim_matches(['\'', '"'])).collect();
    let id = args.get(1).filter(|id| !id.is_empty())?;
    let filter = args.get(2).copied().unwrap_or_default();
    let filter = match filter.strip_prefix("b64::").and_then(|f| f.strip_suffix("::46b")) {
        Some(f) => String::from_utf8(base64::engine::general_purpose::STANDARD.decode(f).ok()?).ok()?,
        None => filter.to_owned(),
    };
    let source = match args[0] {
        "body" => filter,
        "raw" => "$".into(),
        "header" => format!("header.{filter}"),
        _ => return None,
    };
    let age = match args.get(3).copied().unwrap_or_default() {
        "always" => ", 0".to_owned(),
        "when-expired" => format!(", {}s", args.get(4)?),
        _ => String::new(),
    };
    let call = format!("{id}, {source}{age}");
    answers::reference(&call).ok().map(|_| format!("{{{{{CALL}{call})}}}}"))
}

fn name_responses(items: &mut Vec<Node>, file: &Value) {
    fn names(v: &Value, out: &mut Vec<(String, String)>) {
        if let (Some(id), Some(name)) = (v["_id"].as_str().or(v["meta"]["id"].as_str()), v["name"].as_str()) {
            out.push((format!("{CALL}{id}, "), format!("{CALL}{}, ", answers::quoted(name))));
        }
        match v {
            Value::Object(o) => o.values().for_each(|v| names(v, out)),
            Value::Array(a) => a.iter().for_each(|v| names(v, out)),
            _ => {}
        }
    }
    fn rename(v: &mut Value, names: &[(String, String)]) {
        match v {
            Value::String(s) if s.contains(CALL) => {
                for (id, name) in names {
                    if s.contains(id) {
                        *s = s.replace(id, name);
                    }
                }
            }
            Value::Object(o) => o.values_mut().for_each(|v| rename(v, names)),
            Value::Array(a) => a.iter_mut().for_each(|v| rename(v, names)),
            _ => {}
        }
    }
    let mut list = vec![];
    names(file, &mut list);
    let Ok(mut v) = serde_json::to_value(&*items) else { return };
    rename(&mut v, &list);
    if let Ok(renamed) = serde_json::from_value(v) {
        *items = renamed;
    }
}

/// `{{ _.a.b }}` → `{{a.b}}`; tags `{% %}` conhecidas viram geradores.
fn template(s: &str, lost: &mut Lost) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let (close, variable) = match rest.get(..2) {
            Some("{{") => ("}}", true),
            Some("{%") => ("%}", false),
            _ => {
                out.push('{');
                rest = &rest[1..];
                continue;
            }
        };
        let Some(end) = rest.find(close) else { break };
        let raw = &rest[..end + 2];
        let inner = rest[2..end].trim();
        if variable {
            let name = match inner.strip_prefix('_') {
                // `_['a-b']` e `_.a['b-c']`
                Some(path) if path.starts_with(['.', '[']) => path.replace("['", ".").replace("']", ""),
                _ => inner.to_owned(),
            };
            let name = name.strip_prefix('.').unwrap_or(&name);
            out.push_str(&format!("{{{{{name}}}}}"));
        } else {
            match inner.split_whitespace().next().unwrap_or_default() {
                "uuid" => out.push_str("{{$uuid}}"),
                "now" | "timestamp" if inner.contains("millis") => out.push_str("{{$timestampMs}}"),
                "now" | "timestamp" if inner.contains("unix") => out.push_str("{{$timestamp}}"),
                "now" | "timestamp" => out.push_str("{{$isoTimestamp}}"),
                "response" if response(inner).is_some() => out.extend(response(inner)),
                tag => {
                    lost.insert(format!("tag {{% {tag} %}}"));
                    out.push_str(raw);
                }
            }
        }
        rest = &rest[end + 2..];
    }
    out.push_str(rest);
    out
}

/// Objetos aninhados viram nomes com ponto, como nas referências `_.a.b`.
fn variables(v: &Value, lost: &mut Lost) -> Vec<KeyValue> {
    fn go(prefix: &str, v: &Value, out: &mut Vec<KeyValue>, lost: &mut Lost) {
        match v {
            Value::Object(o) => {
                for (k, v) in o {
                    go(&if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") }, v, out, lost);
                }
            }
            v if !prefix.is_empty() => out.push(KeyValue::new(prefix, template(&text(v), lost))),
            _ => {}
        }
    }
    let mut out = vec![];
    go("", v, &mut out, lost);
    out
}

fn pairs(v: &Value, lost: &mut Lost) -> Vec<KeyValue> {
    list(v)
        .iter()
        .map(|p| KeyValue {
            enabled: p["disabled"] != true,
            key: template(&text(&p["name"]), lost),
            value: template(&text(&p["value"]), lost),
            secret: None,
        })
        .filter(|kv| !kv.is_blank())
        .collect()
}

fn auth(v: &Value, lost: &mut Lost) -> Auth {
    let mut f = |k: &str| template(&text(&v[k]), lost);
    let mut out = match v["type"].as_str().unwrap_or_default() {
        "basic" => Auth { kind: AuthKind::Basic, username: f("username"), password: f("password"), ..Default::default() },
        "bearer" => Auth { kind: AuthKind::Bearer, token: f("token"), ..Default::default() },
        "apikey" => Auth {
            kind: AuthKind::ApiKey,
            key: f("key"),
            value: f("value"),
            in_query: v["addTo"] == "queryParams",
            ..Default::default()
        },
        "none" => Auth { kind: AuthKind::None, ..Default::default() },
        "" => Auth::default(),
        other => {
            lost.insert(trf!("{other} authentication", "autenticação {other}"));
            Auth::default()
        }
    };
    if v["disabled"] == true {
        out.kind = AuthKind::None;
    }
    out
}

/// v4 guarda os scripts soltos; v5, em `scripts`. A API é quase a do Postman.
fn scripts(v: &Value) -> Scripts {
    let pick = |flat: &str, nested: &str| text(if v[flat].is_string() { &v[flat] } else { &v["scripts"][nested] });
    Scripts { pre: pick("preRequestScript", "preRequest"), post: pick("afterResponseScript", "afterResponse") }
}

/// Os .proto do Insomnia não vêm: sem eles, o servidor diz quais são os tipos.
fn grpc(v: &Value, lost: &mut Lost) -> Request {
    let body = if v["body"]["text"].is_string() { &v["body"]["text"] } else { &v["body"] };
    let mut out = Request {
        name: text(&v["name"]),
        protocol: Protocol::Grpc,
        url: template(&text(&v["url"]), lost),
        description: text(if v["description"].is_string() { &v["description"] } else { &v["meta"]["description"] }),
        headers: pairs(&v["metadata"], lost),
        ..Default::default()
    };
    out.proto.method = text(&v["protoMethodName"]).trim_start_matches('/').to_owned();
    out.body.text = template(body.as_str().unwrap_or_default(), lost);
    if v["protoFileId"].as_str().is_some_and(|id| !id.is_empty()) {
        lost.insert(tr!(".proto files (import them in the gRPC request)", "arquivos .proto (importe-os na request gRPC)").into());
    }
    out
}

fn request(v: &Value, lost: &mut Lost) -> Request {
    let mut out = Request {
        name: text(&v["name"]),
        url: template(&text(&v["url"]), lost),
        description: text(if v["description"].is_string() { &v["description"] } else { &v["meta"]["description"] }),
        headers: pairs(&v["headers"], lost),
        path_params: pairs(&v["pathParameters"], lost),
        auth: auth(&v["authentication"], lost),
        scripts: scripts(v),
        ..Default::default()
    };
    if let Some(m) = v["method"].as_str().filter(|m| !m.is_empty()) {
        out.method = m.into();
    }
    if out.url.starts_with("ws://") || out.url.starts_with("wss://") || v["_type"] == "websocket_request" {
        out.protocol = Protocol::WebSocket;
    }
    // O Insomnia guarda a query fora da URL.
    urlparts::params_from_url(&mut out);
    out.params.extend(pairs(&v["parameters"], lost));
    if out.params.iter().any(|p| p.enabled) {
        urlparts::url_from_params(&mut out);
    }
    urlparts::sync_path_params(&mut out);

    let b = &v["body"];
    let mime = b["mimeType"].as_str().unwrap_or_default();
    let content = || text(&b["text"]);
    match mime {
        "application/x-www-form-urlencoded" if b["params"].is_array() => {
            out.body.mode = BodyMode::Form;
            out.body.form = pairs(&b["params"], lost);
        }
        "multipart/form-data" => {
            out.body.mode = BodyMode::Multipart;
            for p in list(&b["params"]) {
                let is_file = p["type"] == "file";
                out.body.multipart.push(Part {
                    enabled: p["disabled"] != true,
                    key: template(&text(&p["name"]), lost),
                    value: template(&text(if is_file { &p["fileName"] } else { &p["value"] }), lost),
                    is_file,
                    content_type: text(&p["contentType"]),
                });
            }
        }
        "application/graphql" => {
            out.body.mode = BodyMode::GraphQl;
            let doc: Value = serde_json::from_str(&content()).unwrap_or_default();
            out.body.graphql_query = template(&text(&doc["query"]), lost);
            out.body.graphql_operation = text(&doc["operationName"]);
            out.body.graphql_variables = match &doc["variables"] {
                Value::Object(o) => template(&serde_json::to_string_pretty(o).unwrap_or_default(), lost),
                other => template(&text(other), lost),
            };
        }
        "application/octet-stream" => {
            out.body.mode = BodyMode::Binary;
            out.body.file = text(&b["fileName"]);
        }
        _ if b["text"].is_string() && !content().is_empty() => {
            out.body.text = template(&content(), lost);
            out.body.mode = match mime {
                m if m.contains("json") => BodyMode::Json,
                m if m.contains("xml") => BodyMode::Xml,
                _ => BodyMode::Text,
            };
        }
        _ => {}
    }
    // O Content-Type padrão do modo já é enviado automaticamente.
    out.headers.retain(|h| {
        !(h.key.eq_ignore_ascii_case("content-type") && Some(h.value.as_str()) == out.body.mode.content_type())
    });
    out
}

fn warnings(lost: Lost) -> Vec<String> {
    if lost.is_empty() {
        vec![]
    } else {
        vec![trf!("Not supported: {}", "Não suportado: {}", lost.into_iter().collect::<Vec<_>>().join(", "))]
    }
}

pub fn import_v4(v: &Value) -> Result<Imported, String> {
    let mut lost = Lost::new();
    let resources = list(&v["resources"]);
    let mut out = Imported::default();
    for w in resources.iter().filter(|r| r["_type"] == "workspace") {
        let mut root = Folder {
            name: text(&w["name"]),
            description: text(&w["description"]),
            items: v4_children(resources, &w["_id"], &mut lost, 0),
            ..Default::default()
        };
        for base in resources.iter().filter(|r| r["_type"] == "environment" && r["parentId"] == w["_id"]) {
            root.variables = variables(&base["data"], &mut lost);
            for sub in resources.iter().filter(|r| r["_type"] == "environment" && r["parentId"] == base["_id"]) {
                out.environments.push(Environment {
                    name: text(&sub["name"]),
                    variables: variables(&sub["data"], &mut lost),
                    ..Default::default()
                });
            }
        }
        out.items.push(Node::Folder(root));
    }
    if out.items.is_empty() {
        return Err(tr!("The Insomnia file has no workspace", "O arquivo do Insomnia não contém nenhum workspace").into());
    }
    out.warnings = warnings(lost);
    name_responses(&mut out.items, v);
    Ok(out)
}

fn v4_children(all: &[Value], parent: &Value, lost: &mut Lost, depth: usize) -> Vec<Node> {
    if depth > 64 {
        return vec![]; // parentId circular em arquivo adulterado
    }
    let mut items: Vec<&Value> = all.iter().filter(|r| &r["parentId"] == parent).collect();
    items.sort_by(|a, b| {
        let key = |v: &Value| v["metaSortKey"].as_f64().unwrap_or_default();
        key(a).total_cmp(&key(b))
    });
    items
        .into_iter()
        .filter_map(|r| match r["_type"].as_str()? {
            "request_group" => Some(Node::Folder(Folder {
                name: text(&r["name"]),
                open: false,
                description: text(&r["description"]),
                variables: variables(&r["environment"], lost),
                auth: auth(&r["authentication"], lost),
                scripts: scripts(r),
                items: v4_children(all, &r["_id"], lost, depth + 1),
                ..Default::default()
            })),
            "request" | "websocket_request" => Some(Node::Request(Box::new(request(r, lost)))),
            "grpc_request" => Some(Node::Request(Box::new(grpc(r, lost)))),
            _ => None,
        })
        .collect()
}

pub fn import_v5(v: &Value) -> Result<Imported, String> {
    let mut lost = Lost::new();
    let env = &v["environments"];
    let root = Folder {
        name: match text(&v["name"]) {
            n if n.is_empty() => tr!("Imported from Insomnia", "Importado do Insomnia").into(),
            n => n,
        },
        description: text(&v["meta"]["description"]),
        variables: variables(&env["data"], &mut lost),
        items: v5_children(&v["collection"], &mut lost),
        ..Default::default()
    };
    let environments = list(&env["subEnvironments"])
        .iter()
        .map(|e| Environment {
            name: text(&e["name"]),
            variables: variables(&e["data"], &mut lost),
            ..Default::default()
        })
        .collect();
    let mut items = vec![Node::Folder(root)];
    name_responses(&mut items, v);
    Ok(Imported { items, environments, warnings: warnings(lost), ..Default::default() })
}

fn v5_children(v: &Value, lost: &mut Lost) -> Vec<Node> {
    let mut items: Vec<&Value> = list(v).iter().collect();
    items.sort_by(|a, b| {
        let key = |v: &Value| v["meta"]["sortKey"].as_f64().unwrap_or_default();
        key(a).total_cmp(&key(b))
    });
    items
        .into_iter()
        .filter_map(|r| {
            if r["children"].is_array() {
                return Some(Node::Folder(Folder {
                    name: text(&r["name"]),
                    open: false,
                    description: text(&r["meta"]["description"]),
                    variables: variables(&r["environment"], lost),
                    auth: auth(&r["authentication"], lost),
                    scripts: scripts(r),
                    items: v5_children(&r["children"], lost),
                    ..Default::default()
                }));
            }
            if !r["protoFileId"].is_null() || !r["protoMethodName"].is_null() {
                lost.insert("gRPC".into());
                return None;
            }
            Some(Node::Request(Box::new(request(r, lost))))
        })
        .collect()
}

/// O inverso: formato v4, com ids próprios para as respostas citadas.
struct Export<'a> {
    scope: &'a Scope,
    out: Vec<Value>,
    lost: Lost,
}

/// `root` vira o workspace. Com autenticação ou scripts, que o workspace de lá não tem,
/// tudo fica em uma pasta dentro dele.
pub fn export(root: &Folder, globals: &[KeyValue], environments: &[Environment], scope: &Scope) -> (Value, Vec<String>) {
    let mut e = Export { scope, out: vec![], lost: Lost::new() };
    let workspace = id("wrk", root.id);
    let base = id("env", root.id);
    e.out.push(json!({"_id": workspace, "_type": "workspace", "parentId": null, "name": root.name, "description": root.description, "scope": "collection"}));
    let shared: Vec<KeyValue> = globals.iter().chain(&root.variables).cloned().collect();
    let data = e.data(&shared);
    e.out.push(json!({"_id": base, "_type": "environment", "parentId": workspace, "name": "Base Environment", "data": data}));
    for env in environments {
        let data = e.data(&env.variables);
        e.out.push(json!({"_id": id("env", env.id), "_type": "environment", "parentId": base, "name": env.name, "data": data}));
    }
    if root.auth.kind == AuthKind::Inherit && root.scripts.count() == 0 {
        e.nodes(&root.items, &workspace);
    } else {
        e.folder(&Folder { variables: vec![], ..root.clone() }, &workspace, 0);
    }
    let file = json!({
        "_type": "export",
        "__export_format": 4,
        "__export_date": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        "__export_source": concat!("requester:", env!("CARGO_PKG_VERSION")),
        "resources": e.out,
    });
    let warnings = if e.lost.is_empty() { vec![] } else { vec![trf!("No equivalent in Insomnia: {}", "Sem equivalente no Insomnia: {}", e.lost.into_iter().collect::<Vec<_>>().join(", "))] };
    (file, warnings)
}

fn id(kind: &str, id: uuid::Uuid) -> String {
    format!("{kind}_{}", id.simple())
}

impl Export<'_> {
    fn nodes(&mut self, items: &[Node], parent: &str) {
        for (i, n) in items.iter().enumerate() {
            match n {
                Node::Folder(f) => self.folder(f, parent, i),
                Node::Request(r) => self.request(r, parent, i),
            }
        }
    }

    fn folder(&mut self, f: &Folder, parent: &str, at: usize) {
        let group = id("fld", f.id);
        let mut v = json!({
            "_id": group, "_type": "request_group", "parentId": parent, "name": f.name, "description": f.description,
            "environment": self.data(&f.variables), "authentication": self.auth(&f.auth), "metaSortKey": at,
        });
        put_scripts(&mut v, &f.scripts);
        self.out.push(v);
        self.nodes(&f.items, &group);
    }

    fn request(&mut self, r: &Request, parent: &str, at: usize) {
        let ws = r.protocol == Protocol::WebSocket;
        if r.protocol == Protocol::Grpc {
            if r.proto.set.is_some() {
                self.lost.insert(tr!("the .proto files of gRPC requests", "os arquivos .proto das requests gRPC").into());
            }
            if r.scripts.count() > 0 || !r.checks.is_empty() {
                self.lost.insert(tr!("scripts and tests of gRPC requests", "scripts e testes das requests gRPC").into());
            }
            let mut v = json!({
                "_id": id("greq", r.id), "_type": "grpc_request", "parentId": parent, "name": r.name, "description": r.description,
                "url": self.template(&r.url), "metadata": self.pairs(&r.headers), "metaSortKey": at,
                "body": {"text": self.template(&crate::jsonc::strip(&r.body.text))},
            });
            if !r.proto.method.is_empty() {
                v["protoMethodName"] = format!("/{}", r.proto.method).into();
            }
            self.out.push(v);
            return;
        }
        let request = id(if ws { "ws-req" } else { "req" }, r.id);
        let names = urlparts::path_param_names(&r.url);
        let named: Vec<KeyValue> = r.path_params.iter().filter(|p| names.contains(&p.key)).cloned().collect();
        let mut v = json!({
            "_id": request, "_type": if ws { "websocket_request" } else { "request" }, "parentId": parent, "name": r.name, "description": r.description,
            "url": self.template(urlparts::split(&r.url).0), "parameters": self.pairs(&r.params), "pathParameters": self.pairs(&named),
            "headers": self.pairs(&r.headers), "authentication": self.auth(&r.auth), "metaSortKey": at,
        });
        if ws {
            self.out.push(v);
            if !r.ws_message.is_empty() {
                let text = self.template(&r.ws_message);
                self.out.push(json!({"_id": id("ws-payload", r.id), "_type": "websocket_payload", "parentId": request, "name": r.name, "value": text, "mode": "application/json"}));
            }
            return;
        }
        v["method"] = r.method.clone().into();
        v["body"] = self.body(&r.body);
        // Lá o cabeçalho precisa estar escrito.
        if let Some(kind) = r.body.mode.content_type()
            && !r.headers.iter().any(|h| h.enabled && h.key.eq_ignore_ascii_case("content-type"))
            && let Some(list) = v["headers"].as_array_mut()
        {
            list.push(json!({"name": "Content-Type", "value": kind}));
        }
        let mut scripts = r.scripts.clone();
        for check in r.checks.iter().filter(|c| c.enabled) {
            scripts.post.push_str(&format!("{}{}", if scripts.post.is_empty() { "" } else { "\n" }, check.script()));
        }
        put_scripts(&mut v, &scripts);
        self.out.push(v);
    }

    fn body(&mut self, b: &Body) -> Value {
        let mime = b.mode.content_type().unwrap_or_default();
        match b.mode {
            BodyMode::None => json!({}),
            BodyMode::Json => {
                let text = crate::jsonc::strip(&b.text);
                if matches!(text, std::borrow::Cow::Owned(_)) {
                    self.lost.insert(tr!("comments in JSON bodies (removed)", "comentários no corpo JSON (removidos)").into());
                }
                json!({"mimeType": mime, "text": self.template(&text)})
            }
            BodyMode::Xml | BodyMode::Text => json!({"mimeType": mime, "text": self.template(&b.text)}),
            BodyMode::Form => json!({"mimeType": mime, "params": self.pairs(&b.form)}),
            BodyMode::Multipart => {
                let mut params = vec![];
                for p in &b.multipart {
                    let mut v = json!({"name": self.template(&p.key), "type": if p.is_file { "file" } else { "text" }});
                    v[if p.is_file { "fileName" } else { "value" }] = self.template(&p.value).into();
                    if !p.content_type.is_empty() {
                        v["contentType"] = p.content_type.clone().into();
                    }
                    if !p.enabled {
                        v["disabled"] = true.into();
                    }
                    params.push(v);
                }
                json!({"mimeType": "multipart/form-data", "params": params})
            }
            BodyMode::GraphQl => {
                let mut doc = json!({"query": self.template_in(&b.graphql_query, false)});
                let variables = self.template(&crate::jsonc::strip(&b.graphql_variables));
                if !variables.trim().is_empty() {
                    // Com variáveis fora de aspas ainda não é um JSON.
                    doc["variables"] = serde_json::from_str(&variables).unwrap_or(Value::String(variables));
                }
                if !b.graphql_operation.is_empty() {
                    doc["operationName"] = b.graphql_operation.clone().into();
                }
                json!({"mimeType": "application/graphql", "text": doc.to_string()})
            }
            BodyMode::Protobuf => {
                self.lost.insert(tr!("Protobuf bodies (kept as JSON)", "corpos Protobuf (ficaram em JSON)").into());
                json!({"mimeType": "application/json", "text": self.template(&crate::jsonc::strip(&b.text))})
            }
            BodyMode::Binary => json!({"mimeType": mime, "fileName": self.template(&b.file)}),
        }
    }

    fn pairs(&mut self, list: &[KeyValue]) -> Vec<Value> {
        let mut out = vec![];
        for kv in list.iter().filter(|kv| !kv.is_blank()) {
            let mut v = json!({"name": self.template(&kv.key), "value": self.template(&kv.value)});
            if !kv.enabled {
                v["disabled"] = true.into();
            }
            out.push(v);
        }
        out
    }

    fn auth(&mut self, a: &Auth) -> Value {
        match a.kind {
            AuthKind::Inherit => json!({}),
            AuthKind::None => json!({"type": "none"}),
            AuthKind::Basic => json!({"type": "basic", "username": self.template(&a.username), "password": self.template(&a.password)}),
            AuthKind::Bearer => json!({"type": "bearer", "token": self.template(&a.token), "prefix": ""}),
            AuthKind::ApiKey => json!({"type": "apikey", "key": self.template(&a.key), "value": self.template(&a.value), "addTo": if a.in_query { "queryParams" } else { "header" }}),
        }
    }

    /// Lá um nome não pode ter ponto: `api.host` vira um objeto dentro de outro.
    fn data(&mut self, list: &[KeyValue]) -> Value {
        let mut root = json!({});
        for kv in list.iter().filter(|kv| kv.enabled && !kv.key.trim().is_empty()) {
            let value = self.template(&kv.value);
            let mut at = &mut root;
            for part in kv.key.trim().split('.') {
                if !at.is_object() {
                    *at = json!({});
                }
                at = &mut at[part];
            }
            *at = value.into();
        }
        root
    }

    fn template(&mut self, text: &str) -> String {
        self.template_in(text, self.scope.bare)
    }

    fn template_in(&mut self, text: &str, bare: bool) -> String {
        let mut out = String::with_capacity(text.len());
        for s in parse(text, bare) {
            match s {
                Segment::Literal(s) => out.push_str(s),
                Segment::Expr { raw, inner } => match self.expression(inner) {
                    Some(s) => out.push_str(&s),
                    None => {
                        self.lost.insert(format!("{{{{{inner}}}}}"));
                        out.push_str(raw);
                    }
                },
            }
        }
        out
    }

    fn expression(&self, inner: &str) -> Option<String> {
        if let Some(args) = answers::arguments(inner) {
            return self.response(args);
        }
        let Some(generator) = inner.strip_prefix('$') else {
            let plain = |p: &str| !p.is_empty() && !p.starts_with(|c: char| c.is_ascii_digit()) && p.chars().all(|c| c.is_alphanumeric() || c == '_');
            let path: String = inner.split('.').map(|p| if plain(p) { format!(".{p}") } else { format!("['{p}']") }).collect();
            return Some(format!("{{{{ _{path} }}}}"));
        };
        Some(
            match generator {
                "uuid" | "guid" => "{% uuid 'v4' %}",
                "timestamp" => "{% now 'unix', '' %}",
                "timestampMs" => "{% now 'millis', '' %}",
                "isoTimestamp" => "{% now 'iso-8601', '' %}",
                "presentDate" => "{% now 'custom', 'yyyy-MM-dd' %}",
                _ => return None,
            }
            .into(),
        )
    }

    fn response(&self, args: &str) -> Option<String> {
        let r = answers::reference(args).ok()?;
        let request = id("req", self.scope.find_request(&r.request).ok()?);
        let encode = |s: &str| format!("b64::{}::46b", base64::engine::general_purpose::STANDARD.encode(s));
        let (field, filter) = match r.source {
            Source::Body => ("raw", String::new()),
            Source::Path(p) => ("body", encode(&p)),
            Source::Header(h) => ("header", encode(&h)),
            Source::Status => return None,
        };
        let (when, age) = match r.max_age.map(|d| d.as_secs()) {
            None => ("no-history", 60),
            Some(0) => ("always", 60),
            Some(s) => ("when-expired", s),
        };
        Some(format!("{{% response '{field}', '{request}', '{filter}', '{when}', {age} %}}"))
    }
}

/// Lá o objeto se chama `insomnia`, com a mesma API.
fn put_scripts(v: &mut Value, s: &Scripts) {
    for (key, code) in [("preRequestScript", &s.pre), ("afterResponseScript", &s.post)] {
        if !code.trim().is_empty() {
            let mut out = String::with_capacity(code.len());
            for (i, piece) in code.split("pm.").enumerate() {
                if i > 0 {
                    let part_of_a_name = out.ends_with(|c: char| c.is_alphanumeric() || matches!(c, '_' | '$' | '.'));
                    out.push_str(if part_of_a_name { "pm." } else { "insomnia." });
                }
                out.push_str(piece);
            }
            v[key] = out.into();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v4_tree_and_environments() {
        let text = r##"{"_type":"export","__export_format":4,"resources":[
          {"_id":"w","_type":"workspace","parentId":null,"name":"W"},
          {"_id":"e","_type":"environment","parentId":"w","data":{"api":{"host":"https://h"}}},
          {"_id":"s","_type":"environment","parentId":"e","name":"dev","data":{"tk":1}},
          {"_id":"g","_type":"request_group","parentId":"w","name":"G","environment":{}},
          {"_id":"r","_type":"request","parentId":"g","name":"R","method":"POST","url":"{{ _.api.host }}/x/{% uuid 'v4' %}",
           "preRequestScript":"insomnia.environment.set('a', 1)",
           "parameters":[{"name":"a","value":"1"},{"name":"b","value":"2","disabled":true}],
           "headers":[{"name":"Content-Type","value":"application/json"}],
           "body":{"mimeType":"application/json","text":"{\"a\":{\"b\":\"{{ _.tk }}\"}}"},
           "authentication":{"type":"bearer","token":"{{ _.tk }}"}}]}"##;
        let got = super::super::import(text).unwrap();
        let Node::Folder(w) = &got.items[0] else { panic!() };
        assert_eq!(w.variables, [KeyValue::new("api.host", "https://h")]);
        let Node::Folder(g) = &w.items[0] else { panic!() };
        let Node::Request(r) = &g.items[0] else { panic!() };
        assert_eq!(r.url, "{{api.host}}/x/{{$uuid}}?a=1");
        assert_eq!(r.scripts.pre, "insomnia.environment.set('a', 1)");
        assert_eq!(r.body.text, "{\"a\":{\"b\":\"{{tk}}\"}}");
        assert_eq!((r.auth.token.as_str(), r.params.len(), r.headers.len()), ("{{tk}}", 2, 0));
        assert_eq!(got.environments[0].variables, [KeyValue::new("tk", "1")]);
    }

    #[test]
    fn v5_yaml() {
        let text = "type: collection.insomnia.rest/5.0\nname: C\ncollection:\n  - name: F\n    children:\n      - name: R\n        url: \"{{ _.h }}/u/:id\"\n        method: GET\n        scripts:\n          afterResponse: ok()\n        pathParameters:\n          - name: id\n            value: \"9\"\nenvironments:\n  name: Base\n  data:\n    h: https://h\n  subEnvironments:\n    - name: prod\n      data:\n        h: https://p\n";
        let got = super::super::import(text).unwrap();
        let Node::Folder(c) = &got.items[0] else { panic!() };
        let Node::Folder(f) = &c.items[0] else { panic!() };
        let Node::Request(r) = &f.items[0] else { panic!() };
        assert_eq!((r.url.as_str(), r.path_params[0].value.as_str()), ("{{h}}/u/:id", "9"));
        assert_eq!(r.scripts.post, "ok()");
        assert_eq!((c.variables.len(), got.environments.len()), (1, 1));
    }

    #[test]
    fn response_tags_become_references() {
        let text = r#"{"_type":"export","__export_format":4,"resources":[
          {"_id":"w","_type":"workspace","parentId":null,"name":"W"},
          {"_id":"req_1","_type":"request","parentId":"w","name":"Login, v2","method":"POST","url":"https://h"},
          {"_id":"req_2","_type":"request","parentId":"w","name":"Me","method":"GET","url":"https://h/me",
           "authentication":{"type":"bearer","token":"{% response 'body', 'req_1', 'b64::JC50b2tlbg==::46b', 'when-expired', 60 %}"},
           "headers":[{"name":"X","value":"{% response 'header', 'req_1', 'Location', 'never' %}"},{"name":"Y","value":"{% response 'body', 'req_1', '$..x' %}"}]}
        ]}"#;
        let out = crate::interop::import(text).unwrap();
        let mut ws = crate::model::Workspace::default();
        out.merge_into(&mut ws, None);
        let mut ids = vec![];
        ws.items[0].request_ids(&mut ids);
        let r = ids.iter().map(|id| ws.request(*id).unwrap()).find(|r| r.name == "Me").unwrap();
        assert_eq!(r.auth.token, "{{$response('Login, v2', $.token, 60s)}}");
        assert_eq!(r.headers[0].value, "{{$response('Login, v2', header.Location)}}");
        assert!(r.headers[1].value.contains("{% response"));
    }

    #[test]
    fn exports_what_it_imports() {
        let login = Request { name: "Login, v2".into(), method: "POST".into(), url: "{{api.host}}/login".into(), ..Default::default() };
        let mut me = Request {
            name: "Me".into(),
            url: "{{api.host}}/u/:id?a=1&b={{base-x}}".into(),
            path_params: vec![KeyValue::new("id", "{{$uuid}}")],
            description: "d".into(),
            auth: Auth { kind: AuthKind::Bearer, token: "{{$response('Login, v2', $.token, 60s)}}".into(), ..Default::default() },
            body: Body { mode: BodyMode::Json, text: "{\"a\": {{n}}, // x\n \"b\": \"$uuid $randomCPF\"}".into(), ..Default::default() },
            scripts: Scripts { pre: "pm.environment.set('a', 1); rpm.x()".into(), post: String::new() },
            ..Default::default()
        };
        urlparts::params_from_url(&mut me);
        me.params.push(KeyValue { enabled: false, ..KeyValue::new("off", "1") });
        let file = Request { name: "File".into(), body: Body { mode: BodyMode::Multipart, multipart: vec![Part { key: "f".into(), value: "/x".into(), is_file: true, ..Default::default() }], ..Default::default() }, ..Default::default() };
        let gql = Request { name: "G".into(), method: "POST".into(), url: "h".into(), body: Body { mode: BodyMode::GraphQl, graphql_query: "query($id: ID) { a }".into(), graphql_variables: "{\n  \"id\": 1\n}".into(), ..Default::default() }, ..Default::default() };
        let inner = Folder { name: "In".into(), open: false, variables: vec![KeyValue::new("n", "1")], items: [me, file, gql].map(|r| Node::Request(Box::new(r))).into(), ..Default::default() };
        let root = Folder { name: "API".into(), variables: vec![KeyValue::new("api.host", "https://h"), KeyValue::new("base-x", "2")], items: vec![Node::Request(Box::new(login)), Node::Folder(inner)], ..Default::default() };
        let mut ws = Workspace { items: vec![Node::Folder(root.clone())], ..Default::default() };
        ws.environments = vec![Environment { name: "dev".into(), variables: vec![KeyValue::new("tk", "1")], ..Default::default() }];
        let (file, warnings) = export(&root, &[], &ws.environments, &Scope::for_node(&ws, Some(root.id)));
        assert!(warnings[0].contains("{{$randomCPF}}") && warnings[0].contains("JSON"), "{warnings:?}");
        let text = file.to_string();
        assert!(text.contains("{{ _.api.host }}") && text.contains("_['base-x']") && text.contains("insomnia.environment.set('a', 1); rpm.x()"), "{text}");

        let got = super::super::import(&text).unwrap();
        let Node::Folder(back) = &got.items[0] else { panic!() };
        assert_eq!(back.variables, root.variables);
        let (Node::Folder(a), Node::Folder(b)) = (&root.items[1], &back.items[1]) else { panic!() };
        assert_eq!((&a.name, &a.variables), (&b.name, &b.variables));
        for (a, b) in a.items.iter().zip(&b.items) {
            let (Node::Request(a), Node::Request(b)) = (a, b) else { panic!() };
            assert_eq!((&a.url, &a.params, &a.path_params, &a.auth, &a.headers, &a.description), (&b.url, &b.params, &b.path_params, &b.auth, &b.headers, &b.description));
            assert_eq!((&a.body.graphql_query, &a.body.graphql_variables, &a.body.multipart), (&b.body.graphql_query, &b.body.graphql_variables, &b.body.multipart));
        }
        let Node::Request(r) = &b.items[0] else { panic!() };
        assert_eq!(r.body.text, "{\"a\": {{n}},\n \"b\": \"{{$uuid}} $randomCPF\"}");
        assert_eq!(got.environments[0].variables, ws.environments[0].variables);

        let with_auth = Folder { auth: Auth { kind: AuthKind::None, ..Default::default() }, ..root };
        let got = super::super::import(&export(&with_auth, &[], &[], &Scope::default()).0.to_string()).unwrap();
        let Node::Folder(w) = &got.items[0] else { panic!() };
        assert!(w.variables.len() == 2 && matches!(&w.items[..], [Node::Folder(f)] if f.auth.kind == AuthKind::None && f.items.len() == 2));
    }
}
