//! Coleções v2.0/v2.1 e ambientes do Postman.

use super::{Imported, text};
use crate::model::*;
use crate::urlparts;
use serde_json::{Value, json};

/// Request no formato do Postman, como os scripts a veem.
pub fn request_to_json(r: &Request) -> Value {
    export_request(r)["request"].take()
}

/// O inverso; falha se usar uma autenticação que o app não envia.
pub fn request_from_json(v: Value) -> Result<Request, String> {
    let mut lost = Lost::default();
    let request = request(&json!({"request": v}), &mut lost);
    match lost.auth.first() {
        Some(kind) => Err(trf!("Unsupported authentication: {kind}", "Autenticação não suportada: {kind}")),
        None => Ok(request),
    }
}

#[derive(Default)]
struct Lost {
    auth: Vec<String>,
}

pub fn import_collection(v: &Value) -> Result<Imported, String> {
    let mut lost = Lost::default();
    let root = folder(v, text(&v["info"]["name"]), &v["info"]["description"], &mut lost);
    let mut warnings = vec![];
    lost.auth.sort();
    lost.auth.dedup();
    if !lost.auth.is_empty() {
        warnings.push(trf!("Unsupported authentication: {}", "Autenticação não suportada: {}", lost.auth.join(", ")));
    }
    Ok(Imported { items: vec![Node::Folder(root)], warnings, ..Default::default() })
}

pub fn import_environment(v: &Value) -> Imported {
    let variables = pairs(&v["values"]);
    if v["_postman_variable_scope"] == "globals" {
        return Imported { globals: variables, ..Default::default() };
    }
    let name = match text(&v["name"]) {
        n if n.is_empty() => tr!("Imported environment", "Ambiente importado").into(),
        n => n,
    };
    Imported { environments: vec![Environment { name, variables, ..Default::default() }], ..Default::default() }
}

fn description(v: &Value) -> String {
    if v.is_object() { text(&v["content"]) } else { text(v) }
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

fn pairs(v: &Value) -> Vec<KeyValue> {
    list(v)
        .iter()
        .map(|p| KeyValue {
            enabled: p["disabled"] != true && p["enabled"] != false,
            key: if p["key"].is_null() { text(&p["id"]) } else { text(&p["key"]) },
            value: text(&p["value"]),
            secret: (p["type"] == "secret").then_some(true),
        })
        .filter(|kv| !kv.is_blank())
        .collect()
}

fn scripts(v: &Value) -> Scripts {
    let mut out = Scripts::default();
    for e in list(&v["event"]) {
        let code = match &e["script"]["exec"] {
            Value::Array(lines) => lines.iter().map(text).collect::<Vec<_>>().join("\n"),
            other => text(other),
        };
        let slot = match e["listen"].as_str() {
            Some("prerequest") => &mut out.pre,
            Some("test") => &mut out.post,
            _ => continue,
        };
        if code.trim().is_empty() {
            continue;
        }
        if !slot.is_empty() {
            slot.push('\n');
        }
        slot.push_str(code.trim_end());
    }
    out
}

fn folder(v: &Value, name: String, desc: &Value, lost: &mut Lost) -> Folder {
    Folder {
        name: if name.is_empty() { tr!("Imported from Postman", "Importado do Postman").into() } else { name },
        description: description(desc),
        variables: pairs(&v["variable"]),
        auth: auth(&v["auth"], lost),
        scripts: scripts(v),
        items: list(&v["item"])
            .iter()
            .map(|i| {
                if i["item"].is_array() {
                    Node::Folder(Folder { open: false, ..folder(i, text(&i["name"]), &i["description"], lost) })
                } else {
                    Node::Request(Box::new(request(i, lost)))
                }
            })
            .collect(),
        ..Default::default()
    }
}

fn auth(v: &Value, lost: &mut Lost) -> Auth {
    let kind = v["type"].as_str().unwrap_or_default();
    // v2.1 usa [{key, value}]; v2.0 usa um objeto.
    let field = |name: &str| match &v[kind] {
        Value::Array(a) => a.iter().find(|p| p["key"] == name).map(|p| text(&p["value"])).unwrap_or_default(),
        o => text(&o[name]),
    };
    let mut out = Auth::default();
    match kind {
        "" => {}
        "noauth" => out.kind = AuthKind::None,
        "basic" => {
            out = Auth { kind: AuthKind::Basic, username: field("username"), password: field("password"), ..out };
        }
        "bearer" => out = Auth { kind: AuthKind::Bearer, token: field("token"), ..out },
        "apikey" => {
            out = Auth {
                kind: AuthKind::ApiKey,
                key: field("key"),
                value: field("value"),
                in_query: field("in") == "query",
                ..out
            };
        }
        "oauth2" if !field("accessToken").is_empty() => {
            out = Auth { kind: AuthKind::Bearer, token: field("accessToken"), ..out };
        }
        other => lost.auth.push(other.to_owned()),
    }
    out
}

fn request(item: &Value, lost: &mut Lost) -> Request {
    let r = &item["request"];
    let mut out = Request { name: text(&item["name"]), scripts: scripts(item), ..Default::default() };
    for e in item["response"].as_array().into_iter().flatten() {
        if let Some(code) = e["code"].as_u64().and_then(|c| u16::try_from(c).ok()) {
            let headers = pairs(&e["header"]).into_iter().map(|kv| (kv.key, kv.value)).collect();
            crate::docs::Example::new(&crate::answers::Answer::new(code, headers, text(&e["body"]).into_bytes())).save(&mut out);
        }
    }
    if let Some(url) = r.as_str() {
        out.url = url.into();
        urlparts::params_from_url(&mut out);
        urlparts::sync_path_params(&mut out);
        return out;
    }
    let method = text(&r["method"]);
    if !method.is_empty() {
        out.method = method;
    }
    out.description = description(&r["description"]);
    out.auth = auth(&r["auth"], lost);
    out.headers = match &r["header"] {
        Value::String(s) => s
            .lines()
            .filter_map(|l| l.split_once(':'))
            .map(|(k, v)| KeyValue::new(k.trim(), v.trim()))
            .collect(),
        h => pairs(h),
    };

    out.url = match &r["url"] {
        Value::String(s) => s.clone(),
        u if u["raw"].is_string() => text(&u["raw"]),
        u => {
            let join = |v: &Value, sep: &str| match v {
                Value::Array(a) => a
                    .iter()
                    .map(|p| if p.is_object() { text(&p["value"]) } else { text(p) })
                    .collect::<Vec<_>>()
                    .join(sep),
                v => text(v),
            };
            let protocol = text(&u["protocol"]);
            format!(
                "{}{}{}{}",
                if protocol.is_empty() { String::new() } else { format!("{protocol}://") },
                join(&u["host"], "."),
                if u["port"].is_null() { String::new() } else { format!(":{}", text(&u["port"])) },
                if u["path"].is_null() { String::new() } else { format!("/{}", join(&u["path"], "/").trim_start_matches('/')) }
            )
        }
    };
    out.path_params = pairs(&r["url"]["variable"]);
    urlparts::params_from_url(&mut out);
    // `raw` omite os parâmetros desabilitados; a lista `query` é a completa.
    let query = pairs(&r["url"]["query"]);
    if !query.is_empty() {
        out.params = query;
        urlparts::url_from_params(&mut out);
    }
    urlparts::sync_path_params(&mut out);
    if out.url.starts_with("ws://") || out.url.starts_with("wss://") {
        out.protocol = Protocol::WebSocket;
    }
    body(&r["body"], &mut out);
    out
}

fn body(b: &Value, out: &mut Request) {
    let mode = b["mode"].as_str().unwrap_or_default();
    if b["disabled"] == true {
        return;
    }
    match mode {
        "raw" => {
            out.body.text = text(&b["raw"]);
            let typed = out.headers.iter().find(|h| h.enabled && h.key.eq_ignore_ascii_case("content-type"));
            let language = b["options"]["raw"]["language"].as_str().unwrap_or_default();
            out.body.mode = match (language, typed.map(|h| h.value.to_lowercase())) {
                ("json", _) => BodyMode::Json,
                ("xml", _) => BodyMode::Xml,
                (_, Some(ct)) if ct.contains("json") => BodyMode::Json,
                (_, Some(ct)) if ct.contains("xml") => BodyMode::Xml,
                _ if out.body.text.is_empty() => BodyMode::None,
                _ => BodyMode::Text,
            };
        }
        "urlencoded" => {
            out.body.mode = BodyMode::Form;
            out.body.form = pairs(&b["urlencoded"]);
        }
        "formdata" => {
            out.body.mode = BodyMode::Multipart;
            for p in list(&b["formdata"]) {
                let is_file = p["type"] == "file";
                let sources = match &p["src"] {
                    Value::Array(a) if is_file => a.iter().map(text).collect(),
                    src if is_file => vec![text(src)],
                    _ => vec![text(&p["value"])],
                };
                out.body.multipart.extend(sources.into_iter().map(|value| Part {
                    enabled: p["disabled"] != true,
                    key: text(&p["key"]),
                    value,
                    is_file,
                    content_type: text(&p["contentType"]),
                }));
            }
        }
        "file" => {
            out.body.mode = BodyMode::Binary;
            out.body.file = if b["file"].is_object() { text(&b["file"]["src"]) } else { text(&b["file"]) };
        }
        "graphql" => {
            out.body.mode = BodyMode::GraphQl;
            out.body.graphql_query = text(&b["graphql"]["query"]);
            out.body.graphql_variables = text(&b["graphql"]["variables"]);
            out.body.graphql_operation = text(&b["graphql"]["operationName"]);
        }
        _ => {}
    }
}

// ---------------------------------------------------------------- exportação

pub fn export_collection(folder: &Folder) -> Value {
    let mut v = json!({
        "info": {
            "_postman_id": folder.id,
            "name": folder.name,
            "description": folder.description,
            "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"
        },
        "item": folder.items.iter().map(export_node).collect::<Vec<_>>(),
        "variable": export_pairs(&folder.variables),
    });
    put_auth(&mut v, &folder.auth);
    put_scripts(&mut v, &folder.scripts);
    v
}

pub fn export_environment(env: &Environment) -> Value {
    let values: Vec<_> = env
        .variables
        .iter()
        .filter(|kv| !kv.is_blank())
        .map(|kv| json!({"key": kv.key, "value": kv.value, "type": "default", "enabled": kv.enabled}))
        .collect();
    json!({"id": env.id, "name": env.name, "values": values, "_postman_variable_scope": "environment"})
}

fn export_pairs(list: &[KeyValue]) -> Vec<Value> {
    list.iter()
        .filter(|kv| !kv.is_blank())
        .map(|kv| {
            let mut v = json!({"key": kv.key, "value": kv.value});
            if !kv.enabled {
                v["disabled"] = true.into();
            }
            v
        })
        .collect()
}

fn put_auth(v: &mut Value, a: &Auth) {
    let kv = |pairs: &[(&str, &str)]| {
        pairs.iter().map(|(k, v)| json!({"key": k, "value": v, "type": "string"})).collect::<Vec<_>>()
    };
    v["auth"] = match a.kind {
        AuthKind::Inherit => {
            if let Some(o) = v.as_object_mut() {
                o.remove("auth");
            }
            return;
        }
        AuthKind::None => json!({"type": "noauth"}),
        AuthKind::Basic => {
            json!({"type": "basic", "basic": kv(&[("username", &a.username), ("password", &a.password)])})
        }
        AuthKind::Bearer => json!({"type": "bearer", "bearer": kv(&[("token", &a.token)])}),
        AuthKind::ApiKey => json!({"type": "apikey", "apikey": kv(&[
            ("key", &a.key), ("value", &a.value), ("in", if a.in_query { "query" } else { "header" })
        ])}),
    };
}

fn put_scripts(v: &mut Value, s: &Scripts) {
    let events: Vec<_> = [("prerequest", &s.pre), ("test", &s.post)]
        .into_iter()
        .filter(|(_, code)| !code.trim().is_empty())
        .map(|(listen, code)| {
            let lines: Vec<_> = code.split('\n').collect();
            json!({"listen": listen, "script": {"type": "text/javascript", "exec": lines}})
        })
        .collect();
    if !events.is_empty() {
        v["event"] = events.into();
    }
}

fn export_node(n: &Node) -> Value {
    match n {
        Node::Folder(f) => {
            let mut v = json!({
                "name": f.name,
                "description": f.description,
                "item": f.items.iter().map(export_node).collect::<Vec<_>>(),
            });
            let vars = export_pairs(&f.variables);
            if !vars.is_empty() {
                v["variable"] = vars.into();
            }
            put_auth(&mut v, &f.auth);
            put_scripts(&mut v, &f.scripts);
            v
        }
        Node::Request(r) if r.protocol == Protocol::Grpc => {
            let url = format!("{}/{}", r.url.trim_end_matches('/'), r.proto.method);
            export_request(&Request { url, method: "POST".into(), ..(**r).clone() })
        }
        Node::Request(r) => export_request(r),
    }
}

fn export_request(r: &Request) -> Value {
    let (base, _, _) = urlparts::split(&r.url);
    let (protocol, rest) = match base.split_once("://") {
        Some((p, rest)) => (Some(p), rest),
        None => (None, base),
    };
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let names = urlparts::path_param_names(&r.url);
    let named: Vec<KeyValue> = r.path_params.iter().filter(|p| names.contains(&p.key)).cloned().collect();
    let mut url = json!({"raw": r.url, "host": [host], "path": path.split('/').collect::<Vec<_>>()});
    if let Some(p) = protocol {
        url["protocol"] = p.into();
    }
    let query = export_pairs(&r.params);
    if !query.is_empty() {
        url["query"] = query.into();
    }
    if !named.is_empty() {
        url["variable"] = named.iter().map(|kv| json!({"key": kv.key, "value": kv.value})).collect();
    }

    let b = &r.body;
    let raw = |language: &str| json!({"mode": "raw", "raw": b.text, "options": {"raw": {"language": language}}});
    let mut headers = export_pairs(&r.headers);
    // O formato do Postman não tem gRPC nem Protobuf: a mensagem vai como JSON.
    let mode = if r.protocol == Protocol::Grpc { BodyMode::Json } else { b.mode };
    let body = match mode {
        BodyMode::None => Value::Null,
        BodyMode::Json | BodyMode::Protobuf => raw("json"),
        BodyMode::Xml => raw("xml"),
        BodyMode::Text => raw("text"),
        BodyMode::Form => json!({"mode": "urlencoded", "urlencoded": export_pairs(&b.form)}),
        BodyMode::Multipart => json!({"mode": "formdata", "formdata": b.multipart.iter().map(|p| {
            let mut v = if p.is_file {
                json!({"key": p.key, "type": "file", "src": p.value})
            } else {
                json!({"key": p.key, "type": "text", "value": p.value})
            };
            if !p.content_type.is_empty() { v["contentType"] = p.content_type.clone().into(); }
            if !p.enabled { v["disabled"] = true.into(); }
            v
        }).collect::<Vec<_>>()}),
        BodyMode::Binary => json!({"mode": "file", "file": {"src": b.file}}),
        BodyMode::GraphQl => {
            let mut v = json!({"mode": "graphql", "graphql": {"query": b.graphql_query, "variables": b.graphql_variables}});
            if !b.graphql_operation.is_empty() {
                v["graphql"]["operationName"] = b.graphql_operation.clone().into();
            }
            v
        }
    };
    if b.mode == BodyMode::Xml && !r.headers.iter().any(|h| h.key.eq_ignore_ascii_case("content-type")) {
        headers.push(json!({"key": "Content-Type", "value": "application/xml"}));
    }
    let mut request = json!({"method": r.method, "header": headers, "url": url, "description": r.description});
    if !body.is_null() {
        request["body"] = body;
    }
    put_auth(&mut request, &r.auth);
    let examples: Vec<_> = r
        .examples
        .iter()
        .map(|e| {
            let header = if e.content_type.is_empty() { json!([]) } else { json!([{"key": "Content-Type", "value": e.content_type}]) };
            json!({"name": format!("{} {}", e.key, crate::docs::reason(e.status())).trim(), "originalRequest": request, "status": crate::docs::reason(e.status()), "code": e.status(), "header": header, "body": e.body})
        })
        .collect();
    let mut v = json!({"name": r.name, "request": request, "response": examples});
    let mut scripts = r.scripts.clone();
    for check in r.checks.iter().filter(|c| c.enabled) {
        scripts.post.push_str(&format!("{}{}", if scripts.post.is_empty() { "" } else { "\n" }, check.script()));
    }
    put_scripts(&mut v, &scripts);
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_real_world_shapes() {
        let v = json!({
            "info": {"name": "API", "schema": "v2.1.0"},
            "auth": {"type": "bearer", "bearer": [{"key": "token", "value": "{{tk}}"}]},
            "variable": [{"key": "base", "value": "https://h"}],
            "event": [{"listen": "test", "script": {"exec": ["a()", "b()"]}}, {"listen": "prerequest", "script": {"exec": [""]}}],
            "item": [
                {"name": "sub", "item": [{"name": "get", "request": {
                    "method": "GET", "header": [{"key": "A", "value": "1", "disabled": true}],
                    "url": {"raw": "{{base}}/u/:id?a=1", "query": [{"key": "a", "value": "1"}, {"key": "b", "value": null, "disabled": true}],
                            "variable": [{"key": "id", "value": "7"}]}}}]},
                {"name": "up", "request": {"method": "POST", "auth": {"type": "awsv4"}, "url": "h",
                    "body": {"mode": "formdata", "formdata": [{"key": "f", "type": "file", "src": ["/a", "/b"]}]}}},
                {"name": "str", "request": "https://x?y=1"}
            ]
        });
        let got = import_collection(&v).unwrap();
        assert_eq!(got.warnings.len(), 1, "{:?}", got.warnings);
        assert!(got.summary().contains("1 script"), "{}", got.summary());
        let Node::Folder(root) = &got.items[0] else { panic!() };
        assert_eq!(root.scripts, Scripts { pre: String::new(), post: "a()\nb()".into() });
        assert_eq!((root.auth.kind, root.auth.token.as_str()), (AuthKind::Bearer, "{{tk}}"));
        let Node::Folder(sub) = &root.items[0] else { panic!() };
        let Node::Request(r) = &sub.items[0] else { panic!() };
        assert_eq!((r.url.as_str(), r.params.len()), ("{{base}}/u/:id?a=1", 2));
        assert!(!r.params[1].enabled && !r.headers[0].enabled);
        assert_eq!(r.path_params, [KeyValue::new("id", "7")]);
        let Node::Request(up) = &root.items[1] else { panic!() };
        assert_eq!(up.body.multipart.len(), 2);
    }

    #[test]
    fn export_then_import_keeps_requests() {
        let modes = BodyMode::ALL.map(|mode| {
            Node::Request(Box::new(Request {
                name: format!("{mode:?}"),
                method: "POST".into(),
                url: "{{b}}/u/:id?a=1".into(),
                params: vec![KeyValue::new("a", "1"), KeyValue { enabled: false, ..KeyValue::new("z", "2") }],
                path_params: vec![KeyValue::new("id", "7")],
                scripts: Scripts { pre: "x;\n\ny;".into(), post: "z".into() },
                auth: Auth { kind: AuthKind::ApiKey, key: "k".into(), value: "v".into(), in_query: true, ..Default::default() },
                body: Body {
                    mode,
                    text: if matches!(mode, BodyMode::Json | BodyMode::Xml | BodyMode::Text) { "x".into() } else { String::new() },
                    form: if mode == BodyMode::Form { vec![KeyValue::new("f", "1")] } else { vec![] },
                    multipart: if mode == BodyMode::Multipart {
                        vec![Part { key: "p".into(), value: "/f".into(), is_file: true, content_type: "a/b".into(), enabled: false }]
                    } else { vec![] },
                    graphql_query: if mode == BodyMode::GraphQl { "{a}".into() } else { String::new() },
                    file: if mode == BodyMode::Binary { "/f".into() } else { String::new() },
                    ..Default::default()
                },
                ..Default::default()
            }))
        });
        let folder = Folder { name: "F".into(), variables: vec![KeyValue::new("b", "h")], items: modes.to_vec(), ..Default::default() };
        let got = import_collection(&export_collection(&folder)).unwrap();
        let Node::Folder(back) = &got.items[0] else { panic!() };
        assert_eq!(back.variables, folder.variables);
        for (a, b) in folder.items.iter().zip(&back.items) {
            let (Node::Request(a), Node::Request(b)) = (a, b) else { panic!() };
            let mut b = b.clone();
            b.id = a.id;
            b.headers.clear();
            if a.body.mode == BodyMode::Protobuf {
                assert_eq!(b.body.mode, BodyMode::Json);
                b.body.mode = BodyMode::Protobuf;
            }
            assert_eq!(a, &b);
        }
    }

    #[test]
    fn environment_roundtrip() {
        let env = Environment { name: "dev".into(), variables: vec![KeyValue::new("a", "1")], ..Default::default() };
        let got = import_environment(&export_environment(&env));
        assert_eq!((&got.environments[0].name, &got.environments[0].variables), (&env.name, &env.variables));
    }
}
