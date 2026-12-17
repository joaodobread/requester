//! OpenAPI 3.x e Swagger 2.0: cada rota vira uma request, agrupada pela primeira tag.

use super::{Imported, text};
use crate::model::*;
use crate::urlparts;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;
use url::Url;

const METHODS: [&str; 8] = ["get", "post", "put", "patch", "delete", "head", "options", "trace"];
/// Limites do exemplo gerado: esquemas reais se referenciam em círculos e se multiplicam.
const MAX_DEPTH: usize = 8;
const MAX_VALUES: usize = 600;

static NULL: Value = Value::Null;

struct Spec<'a> {
    root: &'a Value,
    v2: bool,
    /// Variáveis que a pasta precisa ter, para a pessoa preencher.
    variables: Vec<KeyValue>,
    lost: BTreeSet<String>,
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

fn entries(v: &Value) -> impl Iterator<Item = (&String, &Value)> {
    v.as_object().into_iter().flatten()
}

pub fn import(root: &Value, source: Option<&Url>) -> Result<Imported, String> {
    let mut spec = Spec { root, v2: root["swagger"].is_string(), variables: vec![], lost: BTreeSet::new() };
    let base = spec.base_url(source);
    let mut warnings = vec![];
    if !base.contains("://") {
        warnings.push(tr!("The specification doesn't give the full server address: fill in “baseUrl” in the folder's variables", "A especificação não traz o endereço completo do servidor: preencha “baseUrl” nas variáveis da pasta").into());
    }
    spec.variables.push(KeyValue::new("baseUrl", base));

    let folder_auth = if root["security"].is_array() { spec.security(&root["security"]) } else { Auth { kind: AuthKind::None, ..Default::default() } };
    // As tags declaradas definem a ordem das pastas; as demais vêm como aparecem.
    let mut groups: Vec<Folder> = list(&root["tags"])
        .iter()
        .map(|t| Folder { name: text(&t["name"]), description: text(&t["description"]), open: false, ..Default::default() })
        .collect();
    let mut loose = vec![];
    for (path, item) in entries(&root["paths"]) {
        let item = spec.resolve(item);
        for method in METHODS {
            let op = &item[method];
            if !op.is_object() {
                continue;
            }
            let node = Node::Request(Box::new(spec.request(path, method, item, op)));
            match list(&op["tags"]).first().map(text) {
                None => loose.push(node),
                Some(tag) => match groups.iter_mut().find(|g| g.name == tag) {
                    Some(g) => g.items.push(node),
                    None => groups.push(Folder { name: tag, open: false, items: vec![node], ..Default::default() }),
                },
            }
        }
    }
    groups.retain(|g| !g.items.is_empty());
    let mut items: Vec<Node> = groups.into_iter().map(Node::Folder).collect();
    items.extend(loose);
    if items.is_empty() {
        return Err(tr!("The specification has no routes", "A especificação não tem nenhuma rota").into());
    }
    let title = text(&root["info"]["title"]);
    let folder = Folder {
        name: if title.is_empty() { "API".into() } else { title },
        description: text(&root["info"]["description"]),
        variables: spec.variables,
        auth: folder_auth,
        items,
        ..Default::default()
    };
    if !spec.lost.is_empty() {
        let names = spec.lost.into_iter().collect::<Vec<_>>().join(", ");
        warnings.push(trf!("Not imported: {names}", "Não importado: {names}"));
    }
    Ok(Imported { items: vec![Node::Folder(folder)], warnings, ..Default::default() })
}

impl<'a> Spec<'a> {
    /// Segue `$ref` dentro do próprio documento.
    fn resolve(&mut self, mut v: &'a Value) -> &'a Value {
        for _ in 0..16 {
            let Some(target) = v["$ref"].as_str() else { return v };
            let Some(pointer) = target.strip_prefix('#') else {
                self.lost.insert(trf!("external reference {target}", "referência externa {target}"));
                return &NULL;
            };
            let pointer = percent_encoding::percent_decode_str(pointer).decode_utf8_lossy();
            let Some(found) = self.root.pointer(&pointer) else {
                self.lost.insert(trf!("missing reference {target}", "referência inexistente {target}"));
                return &NULL;
            };
            v = found;
        }
        &NULL
    }

    fn base_url(&self, source: Option<&Url>) -> String {
        let root = self.root;
        let url = if self.v2 {
            let path = text(&root["basePath"]);
            let schemes: Vec<_> = list(&root["schemes"]).iter().map(text).collect();
            let scheme = if schemes.iter().any(|s| s == "https") { Some("https") } else { schemes.first().map(String::as_str) };
            match (root["host"].as_str(), source) {
                (Some(host), _) => format!("{}://{host}{path}", scheme.or(source.map(Url::scheme)).unwrap_or("https")),
                (None, _) => path,
            }
        } else {
            server(&root["servers"][0])
        };
        absolute(&url, source)
    }

    fn request(&mut self, path: &str, method: &str, item: &'a Value, op: &'a Value) -> Request {
        let own_server = [op, item].into_iter().find(|v| v["servers"][0].is_object()).map(|v| server(&v["servers"][0]));
        let base = own_server.filter(|s| s.contains("://")).unwrap_or_else(|| "{{baseUrl}}".into());
        let name = [&op["summary"], &op["operationId"]].into_iter().map(text).find(|s| !s.trim().is_empty());
        let mut description = text(&op["description"]);
        if op["deprecated"] == true {
            description = format!("{}\n{description}", tr!("Deprecated.", "Obsoleta.")).trim().to_owned();
        }
        let mut r = Request {
            name: name.unwrap_or_else(|| format!("{} {path}", method.to_uppercase())),
            method: method.to_uppercase(),
            url: format!("{base}{}", named_params(path)),
            description,
            ..Default::default()
        };
        if op["security"].is_array() {
            let auth = self.security(&op["security"]);
            if op["security"] != self.root["security"] {
                r.auth = auth;
            }
        }

        // Os parâmetros da rota valem para todos os métodos; os do método substituem.
        let mut params: Vec<&'a Value> = vec![];
        for p in list(&item["parameters"]).iter().chain(list(&op["parameters"])) {
            let p = self.resolve(p);
            params.retain(|old| (&old["name"], &old["in"]) != (&p["name"], &p["in"]));
            params.push(p);
        }
        let mut cookies = vec![];
        let mut form = vec![];
        for p in params {
            let key = text(&p["name"]);
            let required = p["required"] == true;
            match p["in"].as_str().unwrap_or_default() {
                "query" => r.params.push(KeyValue { enabled: required, key, value: self.param_value(p), secret: None }),
                "path" => r.path_params.push(KeyValue::new(key, self.param_value(p))),
                "header" if ["accept", "content-type", "authorization"].contains(&key.to_lowercase().as_str()) => {}
                "header" => r.headers.push(KeyValue { enabled: required, key, value: self.param_value(p), secret: None }),
                "cookie" if required => cookies.push(format!("{key}={}", self.param_value(p))),
                "body" => {
                    let sample = self.sample(&p["schema"]);
                    let xml = self.consumes(op).iter().all(|c| c.contains("xml")) && !self.consumes(op).is_empty();
                    set_text(&mut r.body, if xml { BodyMode::Xml } else { BodyMode::Json }, &sample);
                }
                "formData" => form.push(Part {
                    enabled: required,
                    is_file: p["type"] == "file",
                    value: if p["type"] == "file" { String::new() } else { self.param_value(p) },
                    key,
                    ..Default::default()
                }),
                _ => {}
            }
        }
        if !cookies.is_empty() {
            r.headers.push(KeyValue::new("Cookie", cookies.join("; ")));
        }
        if !form.is_empty() {
            let multipart = form.iter().any(|p| p.is_file) || self.consumes(op).iter().any(|c| c.contains("multipart"));
            set_form(&mut r.body, form, multipart);
        }
        let body = self.resolve(&op["requestBody"]);
        self.body(&mut r, &body["content"]);

        if r.params.iter().any(|p| p.enabled) {
            urlparts::url_from_params(&mut r);
        }
        urlparts::sync_path_params(&mut r);
        r
    }

    fn consumes(&self, op: &Value) -> Vec<String> {
        let own = list(&op["consumes"]);
        let all = if own.is_empty() { list(&self.root["consumes"]) } else { own };
        all.iter().map(text).collect()
    }

    /// Corpo do OpenAPI 3: entre os tipos oferecidos, fica o mais prático de editar.
    fn body(&mut self, r: &mut Request, content: &'a Value) {
        let rank = |t: &str| match t.split(';').next().unwrap_or_default().trim() {
            "application/json" => 0,
            t if t.ends_with("+json") => 1,
            "*/*" | "application/*" => 2,
            "multipart/form-data" => 3,
            "application/x-www-form-urlencoded" => 4,
            t if t.ends_with("xml") => 5,
            t if t.starts_with("text/") => 6,
            _ => 7,
        };
        let Some((kind, media)) = entries(content).min_by_key(|(t, _)| rank(t)) else { return };
        let example = explicit(media).cloned().or_else(|| entries(&media["examples"]).next().and_then(|(_, e)| self.resolve(e).get("value").cloned()));
        let rank = rank(kind);
        match rank {
            3 | 4 => {
                let schema = self.resolve(&media["schema"]);
                let required: Vec<_> = list(&schema["required"]).iter().map(text).collect();
                let sample = example.unwrap_or_else(|| self.sample(&media["schema"]));
                let parts = entries(&sample)
                    .map(|(k, v)| {
                        let property = self.resolve(&schema["properties"][k.as_str()]);
                        let item = self.resolve(&property["items"]);
                        let is_file = [property, item].iter().any(|s| s["format"] == "binary" || s["contentMediaType"] == "application/octet-stream");
                        Part {
                            enabled: required.is_empty() || required.contains(k),
                            key: k.clone(),
                            value: if is_file { String::new() } else { text(v) },
                            is_file,
                            ..Default::default()
                        }
                    })
                    .collect();
                set_form(&mut r.body, parts, rank == 3);
            }
            7 => r.body.mode = BodyMode::Binary,
            _ => {
                let mode = match rank {
                    5 => BodyMode::Xml,
                    6 => BodyMode::Text,
                    _ => BodyMode::Json,
                };
                let sample = example.unwrap_or_else(|| self.sample(&media["schema"]));
                set_text(&mut r.body, mode, &sample);
                if rank == 1 {
                    r.headers.push(KeyValue::new("Content-Type", kind.as_str()));
                }
            }
        }
    }

    fn param_value(&mut self, p: &'a Value) -> String {
        if let Some(v) = explicit(p).or_else(|| entries(&p["examples"]).next().and_then(|(_, e)| e.get("value"))) {
            return flat(v);
        }
        // No Swagger 2 o próprio parâmetro é o esquema.
        let schema = if self.v2 { p } else { self.resolve(&p["schema"]) };
        // Um texto inventado passaria por valor de verdade; melhor deixar vazio.
        let invented = (schema["type"] == "string" || schema["type"].is_null())
            && schema["format"].is_null()
            && explicit(schema).is_none()
            && schema["enum"].is_null()
            && schema["allOf"].is_null();
        if invented { String::new() } else { flat(&self.sample(schema)) }
    }

    fn sample(&mut self, schema: &'a Value) -> Value {
        self.build(schema, &mut vec![], &mut 0).unwrap_or(Value::Null)
    }

    /// Valor de exemplo para um esquema. `None` quando ele se repetiria para sempre.
    fn build(&mut self, schema: &'a Value, path: &mut Vec<*const Value>, count: &mut usize) -> Option<Value> {
        let s = self.resolve(schema);
        *count += 1;
        if path.contains(&std::ptr::from_ref(s)) || path.len() > MAX_DEPTH || *count > MAX_VALUES {
            return None;
        }
        if let Some(v) = explicit(s) {
            return Some(v.clone());
        }
        if let Some(v) = s.get("const").or_else(|| list(&s["enum"]).first()).or_else(|| list(&s["examples"]).first()) {
            return Some(v.clone());
        }
        path.push(std::ptr::from_ref(s));
        let out = self.build_inner(s, path, count);
        path.pop();
        out
    }

    fn build_inner(&mut self, s: &'a Value, path: &mut Vec<*const Value>, count: &mut usize) -> Option<Value> {
        let mut object = Map::new();
        for part in list(&s["allOf"]) {
            match self.build(part, path, count) {
                Some(Value::Object(o)) => object.extend(o),
                Some(v) if s["properties"].is_null() => return Some(v),
                _ => {}
            }
        }
        if let Some(first) = list(&s["oneOf"]).first().or_else(|| list(&s["anyOf"]).first()) {
            match self.build(first, path, count) {
                Some(Value::Object(o)) => object.extend(o),
                Some(v) if s["properties"].is_null() => return Some(v),
                _ => {}
            }
        }
        // O 3.1 aceita uma lista de tipos, em geral para permitir nulo.
        let kind = s["type"].as_str().or_else(|| list(&s["type"]).iter().filter_map(Value::as_str).find(|t| *t != "null"));
        if s["properties"].is_object() || kind == Some("object") || !object.is_empty() {
            for (k, p) in entries(&s["properties"]) {
                if self.resolve(p)["readOnly"] == true {
                    continue;
                }
                if let Some(v) = self.build(p, path, count) {
                    object.insert(k.clone(), v);
                }
            }
            return Some(Value::Object(object));
        }
        Some(match kind {
            Some("array") => Value::Array(self.build(&s["items"], path, count).into_iter().collect()),
            Some("integer" | "number") => s.get("minimum").filter(|m| m.is_number()).cloned().unwrap_or(json!(0)),
            Some("boolean") => json!(true),
            Some("string") => json!(match s["format"].as_str().unwrap_or_default() {
                "date" => "{{$presentDate}}",
                "date-time" => "{{$isoTimestamp}}",
                "uuid" => "{{$uuid}}",
                "email" => "user@example.com",
                "uri" | "url" => "https://example.com",
                _ => "string",
            }),
            _ if s["items"].is_object() => Value::Array(self.build(&s["items"], path, count).into_iter().collect()),
            _ => Value::Null,
        })
    }

    /// A primeira alternativa que o app sabe representar. Os segredos viram variáveis vazias da pasta.
    fn security(&mut self, requirements: &'a Value) -> Auth {
        let none = Auth { kind: AuthKind::None, ..Default::default() };
        let root = self.root;
        let schemes = if self.v2 { &root["securityDefinitions"] } else { &root["components"]["securitySchemes"] };
        let mut unknown = vec![];
        for requirement in list(requirements) {
            let Some((name, _)) = entries(requirement).next() else { return none };
            let scheme = self.resolve(&schemes[name.as_str()]);
            let kind = scheme["type"].as_str().unwrap_or_default();
            let http = scheme["scheme"].as_str().unwrap_or_default().to_lowercase();
            match (kind, http.as_str()) {
                ("basic", _) | ("http", "basic") => {
                    return Auth { kind: AuthKind::Basic, username: self.secret("username"), password: self.secret("password"), ..Default::default() };
                }
                ("http", "bearer") | ("oauth2" | "openIdConnect", _) => {
                    return Auth { kind: AuthKind::Bearer, token: self.secret("token"), ..Default::default() };
                }
                ("apiKey", _) if scheme["in"] != "cookie" => {
                    return Auth {
                        kind: AuthKind::ApiKey,
                        key: text(&scheme["name"]),
                        value: self.secret("apiKey"),
                        in_query: scheme["in"] == "query",
                        ..Default::default()
                    };
                }
                _ => unknown.push(name.clone()),
            }
        }
        for name in unknown {
            self.lost.insert(trf!("{name} authentication", "autenticação {name}"));
        }
        none
    }

    fn secret(&mut self, name: &str) -> String {
        if !self.variables.iter().any(|v| v.key == name) {
            self.variables.push(KeyValue::new(name, ""));
        }
        format!("{{{{{name}}}}}")
    }
}

fn explicit(v: &Value) -> Option<&Value> {
    v.get("example").or_else(|| v.get("default")).or_else(|| v.get("x-example"))
}

/// Listas em parâmetros vão separadas por vírgula.
fn flat(v: &Value) -> String {
    match v {
        Value::Array(a) => a.iter().map(text).collect::<Vec<_>>().join(","),
        v => text(v),
    }
}

/// URL do servidor com as variáveis nos valores padrão.
fn server(s: &Value) -> String {
    let mut url = text(&s["url"]);
    for (name, v) in entries(&s["variables"]) {
        url = url.replace(&format!("{{{name}}}"), &text(&v["default"]));
    }
    url
}

fn absolute(url: &str, source: Option<&Url>) -> String {
    let full = match source {
        Some(s) if !url.contains("://") => s.join(if url.is_empty() { "/" } else { url }).map_or_else(|_| url.to_owned(), |u| u.to_string()),
        _ => url.to_owned(),
    };
    full.trim_end_matches('/').to_owned()
}

/// `/users/{id}` → `/users/:id`; no meio de um trecho, vira variável.
fn named_params(path: &str) -> String {
    let mut out = String::new();
    let mut rest = path;
    while let Some(start) = rest.find('{') {
        let Some(len) = rest[start..].find('}') else { break };
        out.push_str(&rest[..start]);
        let name = &rest[start + 1..start + len];
        rest = &rest[start + len + 1..];
        let word = |c: char| c.is_alphanumeric() || c == '_' || c == '-';
        if out.ends_with('/') && !name.is_empty() && name.chars().all(word) && !rest.starts_with(word) {
            out.push(':');
            out.push_str(name);
        } else {
            out.push_str(&format!("{{{{{name}}}}}"));
        }
    }
    out + rest
}

fn set_text(body: &mut Body, mode: BodyMode, sample: &Value) {
    body.mode = mode;
    body.text = match sample {
        Value::Null => String::new(),
        // Um XML gerado a partir do esquema sairia errado; só um exemplo pronto serve.
        v if mode == BodyMode::Json => serde_json::to_string_pretty(v).unwrap_or_default(),
        Value::String(s) if s != "string" => s.clone(),
        _ => String::new(),
    };
}

fn set_form(body: &mut Body, parts: Vec<Part>, multipart: bool) {
    if multipart {
        body.mode = BodyMode::Multipart;
        body.multipart = parts;
    } else {
        body.mode = BodyMode::Form;
        body.form = parts.into_iter().map(|p| KeyValue { enabled: p.enabled, key: p.key, value: p.value, secret: None }).collect();
    }
}

/// Onde as ferramentas comuns publicam a especificação, a partir da página de documentação.
pub fn candidates(page: &Url) -> Vec<Url> {
    let mut clean = page.clone();
    clean.set_query(None);
    clean.set_fragment(None);
    let path = clean.path().trim_end_matches("index.html").trim_end_matches('/').to_owned();
    let mut paths = vec![format!("{path}-json"), format!("{path}/openapi.json"), format!("{path}/swagger.json"), format!("{path}/v1/swagger.json")];
    if let Some((parent, _)) = path.rsplit_once('/') {
        paths.extend([format!("{parent}/openapi.json"), format!("{parent}/swagger.json"), format!("{parent}/v3/api-docs")]);
    }
    paths.extend(["/openapi.json", "/swagger.json", "/v3/api-docs", "/v2/api-docs", "/api-docs", "/swagger/v1/swagger.json"].map(String::from));
    let mut out: Vec<Url> = vec![page.clone()];
    for p in paths {
        let mut u = clean.clone();
        u.set_path(&p);
        if !out.contains(&u) {
            out.push(u);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interop;

    const V3: &str = r##"
openapi: 3.0.3
info: {title: Loja, description: API da loja}
servers: [{url: "/{v}", variables: {v: {default: v1}}}]
security: [{jwt: []}]
tags: [{name: Pedidos}, {name: Vazia}]
paths:
  /pedidos/{id}:
    parameters:
      - {name: id, in: path, required: true, schema: {type: integer, minimum: 1}}
    get:
      tags: [Pedidos]
      summary: Ver pedido
      parameters:
        - {name: campos, in: query, required: true, schema: {type: array, items: {type: string, enum: [nome]}}}
        - {name: debug, in: query, schema: {type: boolean}}
        - {name: X-Loja, in: header, required: true, example: 7}
      responses: {200: {description: ok}}
    put:
      tags: [Pedidos]
      operationId: trocarPedido
      requestBody: {$ref: "#/components/requestBodies/Pedido"}
      responses: {200: {description: ok}}
  /saude:
    get: {security: [], responses: {200: {description: ok}}}
  /fotos:
    post:
      tags: [Fotos]
      security: [{chave: []}]
      requestBody:
        content:
          multipart/form-data:
            schema: {type: object, required: [foto], properties: {foto: {type: string, format: binary}, nota: {type: string}}}
components:
  securitySchemes:
    jwt: {type: http, scheme: bearer}
    chave: {type: apiKey, in: header, name: X-Key}
  requestBodies:
    Pedido: {content: {application/json: {schema: {$ref: "#/components/schemas/Pedido"}}}}
  schemas:
    Base: {type: object, properties: {criado: {type: string, readOnly: true}, dia: {type: string, format: date}}}
    Pedido:
      allOf: [{$ref: "#/components/schemas/Base"}]
      properties:
        cliente: {type: string, example: Ana}
        total: {type: [number, "null"]}
        itens: {type: array, items: {type: object, properties: {qtd: {type: integer, minimum: 2}}}}
        pai: {$ref: "#/components/schemas/Pedido"}
"##;

    fn folder(n: &Node) -> &Folder {
        let Node::Folder(f) = n else { panic!("{n:?}") };
        f
    }
    fn request(n: &Node) -> &Request {
        let Node::Request(r) = n else { panic!("{n:?}") };
        r
    }

    #[test]
    fn openapi_3_yaml() {
        let source = Url::parse("http://localhost:3000/docs-json").unwrap();
        let out = interop::import_from(V3, Some(&source)).unwrap();
        assert!(out.warnings.is_empty(), "{:?}", out.warnings);
        let api = folder(&out.items[0]);
        assert_eq!((api.name.as_str(), api.auth.kind, api.auth.token.as_str()), ("Loja", AuthKind::Bearer, "{{token}}"));
        assert_eq!(api.variables[0], KeyValue::new("baseUrl", "http://localhost:3000/v1"));
        assert_eq!(api.items.iter().map(Node::name).collect::<Vec<_>>(), ["Pedidos", "Fotos", "GET /saude"]);

        let orders = folder(&api.items[0]);
        let get = request(&orders.items[0]);
        assert_eq!((get.name.as_str(), get.url.as_str()), ("Ver pedido", "{{baseUrl}}/pedidos/:id?campos=nome"));
        assert_eq!(get.path_params, [KeyValue::new("id", "1")]);
        assert_eq!(get.params[1], KeyValue { enabled: false, ..KeyValue::new("debug", "true") });
        assert_eq!(get.headers, [KeyValue::new("X-Loja", "7")]);
        assert_eq!(get.auth.kind, AuthKind::Inherit);

        let put = request(&orders.items[1]);
        assert_eq!((put.name.as_str(), put.method.as_str(), put.body.mode), ("trocarPedido", "PUT", BodyMode::Json));
        let body: Value = serde_json::from_str(&put.body.text).unwrap();
        assert_eq!(body, json!({"dia": "{{$presentDate}}", "cliente": "Ana", "total": 0, "itens": [{"qtd": 2}]}));

        let photo = request(&folder(&api.items[1]).items[0]);
        assert_eq!((photo.auth.kind, photo.auth.key.as_str()), (AuthKind::ApiKey, "X-Key"));
        assert!(photo.body.multipart[0].is_file && photo.body.multipart[0].enabled && !photo.body.multipart[1].enabled);
        assert_eq!(request(&api.items[2]).auth.kind, AuthKind::None);
    }

    #[test]
    fn swagger_2_json() {
        let doc = json!({
            "swagger": "2.0", "info": {"title": "Velha"}, "host": "api.exemplo.com", "basePath": "/v2", "schemes": ["http", "https"],
            "securityDefinitions": {"o": {"type": "oauth2"}, "b": {"type": "basic"}},
            "paths": {
                "/itens": {"post": {"security": [{"b": []}], "parameters": [{"in": "body", "name": "x", "schema": {"$ref": "#/definitions/I"}}]}},
                "/login": {"post": {"consumes": ["application/x-www-form-urlencoded"], "parameters": [{"in": "formData", "name": "u", "type": "string", "required": true}]}},
                "/f/{a}-{b}.{ext}": {"get": {"parameters": [{"$ref": "outro.json#/x"}]}}
            },
            "definitions": {"I": {"type": "object", "properties": {"n": {"type": "integer"}}}}
        });
        let out = interop::import(&doc.to_string()).unwrap();
        assert_eq!(out.warnings.len(), 1);
        let api = folder(&out.items[0]);
        assert_eq!(api.variables[0].value, "https://api.exemplo.com/v2");
        let post = request(&api.items[0]);
        assert_eq!((post.auth.kind, post.body.text.as_str()), (AuthKind::Basic, "{\n  \"n\": 0\n}"));
        assert_eq!(request(&api.items[1]).body.form, [KeyValue::new("u", "")]);
        assert_eq!(request(&api.items[2]).url, "{{baseUrl}}/f/{{a}}-{{b}}.{{ext}}");
    }

    #[test]
    fn finds_the_document_behind_the_docs_page() {
        let all: Vec<_> = candidates(&Url::parse("http://h/api/docs/#/Pedidos").unwrap()).iter().map(Url::to_string).collect();
        for expected in ["http://h/api/docs-json", "http://h/api/openapi.json", "http://h/openapi.json", "http://h/v3/api-docs"] {
            assert!(all.iter().any(|u| u == expected), "{expected}: {all:?}");
        }
    }
}
