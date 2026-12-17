//! Insomnia: exportação v4 (JSON, lista plana) e v5 (YAML, aninhada).

use super::{Imported, text};
use crate::answers::{self, CALL};
use crate::model::*;
use crate::urlparts;
use serde_json::Value;
use std::collections::BTreeSet;

type Lost = BTreeSet<String>;

fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

/// `{% response 'body', 'req_1', 'b64::…::46b', 'never', 60 %}` → `{{$response(req_1, $.x)}}`.
/// O id vira o nome da request em `name_responses`.
fn response(tag: &str) -> Option<String> {
    use base64::Engine;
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
            let name = inner.strip_prefix("_.").unwrap_or(inner);
            let name = name.strip_prefix("_['").and_then(|n| n.strip_suffix("']")).unwrap_or(name);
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
            "grpc_request" => {
                lost.insert("gRPC".into());
                None
            }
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
}
