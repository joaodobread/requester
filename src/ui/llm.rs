//! As ferramentas do MCP, sobre o mesmo `App` que a pessoa usa.

use super::{Action, App};
use crate::answers::{self, Answer};
use crate::engine::{Engine, decode};
use crate::mcp::lock;
use crate::model::*;
use crate::sync;
use crate::vars::Scope;
use crate::{curl, interop, urlparts};
use serde_json::{Map, Value, json};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use uuid::Uuid;

/// O que a LLM vê no lugar de um segredo.
pub const HIDDEN: &str = "[hidden]";
const BODY_LIMIT: usize = 20_000;

/// Estado que sobrevive entre chamadas com o app fechado.
pub struct Carry {
    engine: Engine,
    answers: answers::Answers,
}

impl App {
    pub fn writable(&self) -> bool {
        self.storage.writable()
    }

    pub fn resume(&mut self, carry: Option<Carry>) {
        if let Some(c) = carry {
            (self.engine, self.ws.answers) = (c.engine, c.answers);
        }
    }

    pub fn suspend(mut self) -> Carry {
        self.save_now();
        Carry { engine: self.engine, answers: self.ws.answers }
    }

    fn told(&mut self, text: String) {
        self.touch();
        self.save_now();
        self.toast(format!("LLM: {text}"), false);
    }
}

// ---------------------------------------------------------------- definição

pub fn tools() -> Value {
    let request = json!({"type": "string", "description": "Name, path (Folder/Name) or id"});
    let map = |d: &str| json!({"type": "object", "additionalProperties": {"type": ["string", "null"]}, "description": format!("{d}. Only the given names change; null removes one.")});
    let auth = json!({
        "type": "object",
        "description": "inherit uses the folder's authentication",
        "properties": {
            "type": {"type": "string", "enum": ["inherit", "none", "basic", "bearer", "api_key"]},
            "username": {"type": "string"}, "password": {"type": "string"}, "token": {"type": "string"},
            "key": {"type": "string", "description": "api_key: header or parameter name"}, "value": {"type": "string"},
            "in": {"type": "string", "enum": ["header", "query"]}
        }
    });
    let fields = json!({
        "name": {"type": "string"},
        "folder": {"type": "string", "description": "Folder path; missing folders are created. Empty for the top level"},
        "method": {"type": "string"},
        "url": {"type": "string", "description": "May have {{variables}}, :path_params and a query string"},
        "params": map("Query parameters"),
        "path_params": map("Values for :name parts of the URL"),
        "headers": map("Headers"),
        "auth": auth,
        "body": {
            "type": "object",
            "properties": {
                "type": {"type": "string", "enum": ["none", "json", "xml", "text", "form", "multipart", "graphql", "protobuf"]},
                "content": {"description": "json: an object or text with {{variables}}. xml, text: text. gRPC and protobuf: the message as a JSON object"},
                "fields": map("form, multipart: text fields"),
                "query": {"type": "string", "description": "graphql"},
                "variables": {"description": "graphql: an object or text"},
                "operation": {"type": "string", "description": "graphql: which operation to run when the query has more than one"}
            }
        },
        "proto": {
            "type": "object",
            "description": "gRPC and Protobuf types. For a gRPC request set method to gRPC, url to the server (localhost:50051, or https:// for TLS), proto.method, and body.content to the message",
            "properties": {
                "method": {"type": "string", "description": "gRPC: package.Service/Method. Use list_grpc_methods to see them"},
                "files": {"type": "string", "description": "Name of an imported set of .proto files. Empty: gRPC asks the server (reflection)"},
                "request": {"type": "string", "description": "protobuf body over HTTP: full name of the message sent"},
                "response": {"type": "string", "description": "protobuf over HTTP: full name of the message in the response"}
            }
        },
        "checks": {
            "type": "array",
            "description": "What the response must have, checked on every send. Replaces the current list",
            "items": {
                "type": "object",
                "properties": {
                    "target": {"type": "string", "description": "status (gRPC: 0 is OK), time (ms), body, header.Name or a JSON path such as $.user.id"},
                    "op": {"type": "string", "enum": ["equals", "not_equals", "contains", "not_contains", "exists", "missing", "less", "greater"]},
                    "value": {"description": "May have {{variables}}. status also takes 2xx"}
                },
                "required": ["target", "op"]
            }
        },
        "pre_request_script": {"type": "string", "description": "JavaScript with the Postman pm API"},
        "post_response_script": {"type": "string", "description": "JavaScript with the Postman pm API; pm.test results come back from send_request. Prefer checks for simple tests"},
        "description": {"type": "string"}
    });
    let with = |extra: &[(&str, &Value)]| {
        let mut o = fields.clone();
        for (k, v) in extra {
            o[*k] = (*v).clone();
        }
        o
    };
    let tool = |name: &str, description: &str, properties: Value, required: &[&str], hints: [bool; 3]| {
        json!({
            "name": name,
            "description": description,
            "inputSchema": {"type": "object", "properties": properties, "required": required, "additionalProperties": false},
            "annotations": {"readOnlyHint": hints[0], "destructiveHint": hints[1], "openWorldHint": hints[2]},
        })
    };
    let (read, write, delete, send) = ([true, false, false], [false, false, false], [false, true, false], [false, true, true]);
    json!([
        tool("list_requests", "List folders and saved requests: method, path and URL", json!({
            "query": {"type": "string", "description": "Only those whose path, method or URL has this text"},
            "folder": {"type": "string"},
            "offset": {"type": "integer"}
        }), &[], read),
        tool("get_request", "Read one request in full", json!({"request": request}), &["request"], read),
        tool("create_request", "Create a request", fields.clone(), &["name", "url"], write),
        tool("create_from_curl", "Create a request from a cURL command", json!({"curl": {"type": "string"}, "name": {"type": "string"}, "folder": {"type": "string"}}), &["curl"], write),
        tool("update_request", "Change a request. Fields that are not given stay as they are", with(&[("request", &request)]), &["request"], write),
        tool("send_request", "Send a saved request with the active environment and its scripts, and return the response", json!({
            "request": request,
            "timeout_seconds": {"type": "integer", "description": "Default 60, at most 600"}
        }), &["request"], send),
        tool("get_response", "Read the last response of a request again, without sending it", json!({
            "request": request,
            "path": {"type": "string", "description": "Part of the JSON, such as $.items[0]"},
            "offset": {"type": "integer", "description": "Where to continue a long body"}
        }), &["request"], read),
        tool("delete_item", "Delete a request, a test suite, or a folder with everything in it", json!({"item": request}), &["item"], delete),
        tool("update_folder", "Create a folder, or change its settings, which apply to the requests inside", json!({
            "folder": {"type": "string", "description": "Path; created if missing"},
            "name": {"type": "string", "description": "New name"},
            "auth": auth, "variables": map("Variables"),
            "pre_request_script": {"type": "string"}, "post_response_script": {"type": "string"}, "description": {"type": "string"}
        }), &["folder"], write),
        tool("list_suites", "List the test suites: requests and folders that run in order", json!({}), &[], read),
        tool("save_suite", "Create a test suite, or replace the one with this name", json!({
            "name": {"type": "string"},
            "steps": {"type": "array", "items": {"type": "string"}, "description": "Requests and folders, in order"},
            "stop_on_failure": {"type": "boolean"}
        }), &["name", "steps"], write),
        tool("run_tests", "Send the requests of a suite or folder in order, with the active environment, and return what passed. A request passes when its checks and pm.test scripts do or, without any, when the status is below 400", json!({
            "name": {"type": "string", "description": "Suite, or folder path"},
            "timeout_seconds": {"type": "integer", "description": "Default 300, at most 3600"}
        }), &["name"], send),
        tool("list_grpc_methods", "See what a gRPC server offers, through a saved gRPC request: its .proto files or, without them, what the server answers (reflection). With a method, also an example of the message it takes", json!({
            "request": request,
            "method": {"type": "string", "description": "package.Service/Method"}
        }), &["request"], [true, false, true]),
        tool("list_variables", "List environments, globals and folder variables", json!({}), &[], read),
        tool("set_variables", "Set variables in an environment (created if missing), or in the globals when no environment is given", json!({
            "environment": {"type": "string"},
            "variables": map("Variables")
        }), &["variables"], write),
        tool("activate_environment", "Choose the environment used when sending. The user sees the change", json!({"environment": {"type": "string", "description": "Empty for none"}}), &["environment"], write),
        tool("import_collection", "Import an OpenAPI/Swagger, Postman, Insomnia or Requester document, or .proto files", json!({
            "file": {"type": "string", "description": "Path on this computer. For Protobuf, a .proto file or a folder of them"},
            "text": {"type": "string"},
            "folder": {"type": "string"}
        }), &[], write),
    ])
}

/// Um caminho relativo só faz sentido no processo que a LLM iniciou, não no app.
pub fn read_files(tool: &str, arguments: &Value) -> Result<Value, String> {
    let mut arguments = arguments.clone();
    if tool == "import_collection"
        && let Some(path) = arguments["file"].as_str()
    {
        let meta = std::fs::metadata(path).map_err(|e| format!("Could not read {path}: {e}"))?;
        if meta.is_dir() || path.to_lowercase().ends_with(".proto") {
            let (set, _) = crate::proto::files::read(&[path.into()])?;
            let bundle = interop::Bundle { protos: vec![set.into()], ..interop::Bundle::new(vec![], vec![], vec![]) };
            return Ok(json!({"text": serde_json::to_string(&bundle).map_err(|e| e.to_string())?}));
        }
        let size = meta.len();
        if size > 50_000_000 {
            return Err(format!("{path} is too large"));
        }
        let text = std::fs::read_to_string(path).map_err(|e| format!("Could not read {path}: {e}"))?;
        arguments = json!({"text": text, "folder": arguments["folder"].as_str().unwrap_or_default()});
    }
    Ok(arguments)
}

fn check(tool: &str, arguments: &Value) -> Result<(), String> {
    let tools = tools();
    let schema = tools.as_array().into_iter().flatten().find(|t| t["name"] == tool).map(|t| &t["inputSchema"]).ok_or_else(|| format!("Unknown tool: {tool}"))?;
    let given = arguments.as_object().ok_or("The arguments must be an object")?;
    fn object(schema: &Value, given: &Map<String, Value>, at: &str) -> Result<(), String> {
        let Some(known) = schema["properties"].as_object() else { return Ok(()) };
        for (k, v) in given {
            let Some(s) = known.get(k) else {
                return Err(format!("Unknown field {at}{k}. Fields: {}", known.keys().cloned().collect::<Vec<_>>().join(", ")));
            };
            let ok = match s["type"].as_str() {
                Some("string") => v.is_string(),
                Some("integer") => v.is_u64(),
                Some("object") => v.is_object(),
                Some("boolean") => v.is_boolean(),
                Some("array") => v.is_array(),
                _ => true,
            };
            if !ok {
                return Err(format!("{at}{k} must be of type {}", s["type"]));
            }
            if let Some(options) = s["enum"].as_array().filter(|o| !o.contains(v)) {
                return Err(format!("{at}{k} must be one of {}", Value::from(options.clone())));
            }
            if let Some(o) = v.as_object() {
                object(s, o, &format!("{at}{k}."))?;
            }
        }
        Ok(())
    }
    for r in schema["required"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        if !given.contains_key(r) {
            return Err(format!("{r} is required"));
        }
    }
    object(schema, given, "")
}

// ---------------------------------------------------------------- execução

/// `requester test`: a própria pessoa no terminal, então o acesso da LLM não conta.
pub const TERMINAL: &str = "terminal:run_tests";

pub fn call(app: &Mutex<App>, ctx: &egui::Context, tool: &str, arguments: &Value) -> Result<String, String> {
    let result = if tool == TERMINAL { run_tests(app, ctx, arguments) } else { check(tool, arguments).and_then(|()| {
        if !lock(app).ws.settings.mcp {
            return Err("The user turned off LLM access in Requester's settings".into());
        }
        match tool {
            "send_request" => send(app, ctx, arguments),
            "list_grpc_methods" => grpc_methods(app, ctx, arguments),
            "run_tests" => run_tests(app, ctx, arguments),
            _ => run(&mut lock(app), ctx, tool, arguments),
        }
    })};
    ctx.request_repaint();
    // Um valor secreto pode voltar em qualquer texto: URL, erro, console, eco do servidor.
    let mask = Mask::new(&lock(app).ws);
    match result {
        Ok(Value::String(s)) => Ok(mask.text(&s)),
        Ok(mut v) => {
            mask.value(&mut v);
            Ok(v.to_string())
        }
        Err(e) => Err(mask.text(&e)),
    }
}

fn run(app: &mut App, ctx: &egui::Context, tool: &str, a: &Value) -> Result<Value, String> {
    let text = |k: &str| a[k].as_str();
    match tool {
        "list_requests" => list(&app.ws, a),
        "get_request" => {
            let id = find(&app.ws, text("request").unwrap_or_default())?;
            Ok(describe(&app.ws, id))
        }
        "create_request" => {
            let mut r = Request::default();
            fill(&mut r, a, &app.ws.protos)?;
            create(app, r, text("folder"))
        }
        "create_from_curl" => {
            let parsed = curl::parse(text("curl").unwrap_or_default())?;
            let mut r = parsed.request;
            if has_file(&r) {
                return Err(FILES.into());
            }
            if let Some(n) = text("name") {
                r.name = n.to_owned();
            }
            let mut v = create(app, r, text("folder"))?;
            if !parsed.warnings.is_empty() {
                v["warnings"] = parsed.warnings.into();
            }
            Ok(v)
        }
        "update_request" => {
            let id = find(&app.ws, text("request").unwrap_or_default())?;
            let mut saved = app.ws.request(id).cloned().ok_or("This request was not saved by the user yet")?;
            let protos = app.ws.protos.clone();
            fill(&mut saved, a, &protos)?;
            // As edições que a pessoa ainda não salvou continuam lá, com as da LLM por cima.
            let draft = app.ws.drafts.get(&id).cloned().map(|mut d| fill(&mut d, a, &protos).map(|()| d)).transpose()?;
            let name = saved.name.clone();
            if let Some(slot) = app.ws.request_mut(id) {
                *slot = saved;
            }
            if let Some(d) = draft {
                app.ws.edit(d);
            }
            if let Some(path) = text("folder") {
                let to = folder(&mut app.ws, path)?;
                let from = app.ws.ancestors(id).last().map(|f| f.id);
                if to != from
                    && let Some(node) = app.ws.remove(id)
                {
                    app.ws.insert(to, node);
                }
            }
            app.told(trf!("changed “{name}”", "alterou “{name}”"));
            Ok(describe(&app.ws, id))
        }
        "get_response" => {
            let name = text("request").unwrap_or_default();
            let id = find(&app.ws, name)?;
            let answer = app.ws.answers.get(&(id, app.ws.active_env)).ok_or_else(|| format!("“{name}” has no response in the active environment yet; use send_request"))?;
            let mut v = json!({"status": answer.status});
            body(&mut v, &app.ws, answer, text("path"), a["offset"].as_u64().unwrap_or(0) as usize)?;
            Ok(v)
        }
        "delete_item" => {
            let name = text("item").unwrap_or_default();
            if let Some(i) = app.ws.suites.iter().position(|s| s.name == name)
                && find_folder(&app.ws, name).is_none()
                && find(&app.ws, name).is_err()
            {
                app.storage.backup(&app.ws, "workspace.before-llm-delete.json").map_err(|e| e.to_string())?;
                app.ws.suites.remove(i);
                app.told(trf!("deleted the suite “{name}”", "excluiu a suíte “{name}”"));
                return Ok(json!({"deleted_suite": name}));
            }
            let id = find_folder(&app.ws, name).map_or_else(|| find(&app.ws, name), Ok)?;
            let path = path(&app.ws, id);
            let mut ids = vec![];
            if let Some(n) = app.ws.node(id) {
                n.request_ids(&mut ids);
            }
            app.storage.backup(&app.ws, "workspace.before-llm-delete.json").map_err(|e| e.to_string())?;
            app.apply(ctx, Action::Delete(id));
            app.told(trf!("deleted “{path}”", "excluiu “{path}”"));
            Ok(json!({"deleted": path, "requests": ids.len()}))
        }
        "update_folder" => {
            let id = folder(&mut app.ws, text("folder").unwrap_or_default())?.ok_or("Give the folder's path")?;
            let f = app.ws.folder_mut(id).ok_or("Folder not found")?;
            let mut new = Folder { items: vec![], ..f.clone() };
            if let Some(n) = text("name") {
                new.name = n.to_owned();
            }
            if let Some(d) = text("description") {
                new.description = d.to_owned();
            }
            scripts(&mut new.scripts, a);
            authentication(&mut new.auth, &a["auth"])?;
            merge(&mut new.variables, &a["variables"], true)?;
            new.items = std::mem::take(&mut f.items);
            *f = new;
            let path = path(&app.ws, id);
            app.told(trf!("changed the folder “{path}”", "alterou a pasta “{path}”"));
            Ok(json!({"folder": path, "id": id}))
        }
        "list_suites" => Ok(app
            .ws
            .suites
            .iter()
            .map(|s| json!({"name": s.name, "steps": s.steps.iter().filter(|id| app.ws.node(**id).is_some()).map(|id| path(&app.ws, *id)).collect::<Vec<_>>(), "stop_on_failure": s.stop_on_failure}))
            .collect()),
        "save_suite" => {
            let name = text("name").unwrap_or_default().trim();
            if name.is_empty() {
                return Err("name cannot be empty".into());
            }
            let mut steps = vec![];
            for s in a["steps"].as_array().into_iter().flatten() {
                let s = s.as_str().ok_or("steps must be names")?;
                let id = find_folder(&app.ws, s).map_or_else(|| find(&app.ws, s), Ok)?;
                if !steps.contains(&id) {
                    steps.push(id);
                }
            }
            let at = app.ws.suites.iter().position(|s| s.name == name).unwrap_or_else(|| {
                app.ws.suites.push(Suite { name: name.to_owned(), ..Default::default() });
                app.ws.suites.len() - 1
            });
            let suite = &mut app.ws.suites[at];
            suite.steps = steps;
            if let Some(stop) = a["stop_on_failure"].as_bool() {
                suite.stop_on_failure = stop;
            }
            let count = suite.steps.len();
            app.told(trf!("saved the suite “{name}”", "salvou a suíte “{name}”"));
            Ok(json!({"saved": name, "steps": count}))
        }
        "list_variables" => Ok(variables(&app.ws)),
        "set_variables" => {
            let name = text("environment");
            let mut created = false;
            let list = match name {
                None => &mut app.ws.globals,
                Some(name) => {
                    let at = app.ws.environments.iter().position(|e| e.name == name || e.id.to_string() == name);
                    created = at.is_none();
                    let at = at.unwrap_or_else(|| {
                        app.ws.environments.push(Environment { name: name.to_owned(), ..Default::default() });
                        app.ws.environments.len() - 1
                    });
                    &mut app.ws.environments[at].variables
                }
            };
            let mut new = list.clone();
            let result = merge(&mut new, &a["variables"], true);
            if result.is_err() && created {
                app.ws.environments.pop();
            } else if result.is_ok() {
                *list = new;
            }
            result?;
            let place = name.unwrap_or(tr!("globals", "globais"));
            app.told(trf!("changed variables in “{place}”", "alterou variáveis em “{place}”"));
            Ok(json!({"saved_in": name.unwrap_or("globals"), "created_environment": created}))
        }
        "activate_environment" => {
            let name = text("environment").unwrap_or_default();
            app.ws.active_env = match name {
                "" => None,
                _ => Some(environment(&app.ws, name)?),
            };
            let shown = if name.is_empty() { tr!("none", "nenhum") } else { name };
            app.told(trf!("active environment: {shown}", "ambiente ativo: {shown}"));
            Ok(json!({"active": name}))
        }
        "import_collection" => {
            let mut imported = interop::import(text("text").ok_or("Give file or text")?)?;
            let mut removed = 0;
            strip_files(&mut imported.items, &mut removed);
            let summary = imported.summary();
            let mut warnings = imported.warnings.clone();
            if removed > 0 {
                warnings.push(format!("{removed} files to upload were left out: {FILES}"));
            }
            let parent = folder(&mut app.ws, text("folder").unwrap_or_default())?;
            let mut sets = vec![];
            for set in std::mem::take(&mut imported.protos) {
                sets.push(set.name.clone());
                if imported.items.is_empty() {
                    app.add_protos(None, set.as_ref().clone(), None);
                } else {
                    imported.protos.push(set);
                }
            }
            if imported.items.is_empty() && !sets.is_empty() {
                return Ok(json!({"result": summary, "proto_files": sets}));
            }
            let names: Vec<String> = imported.items.iter().map(|n| n.name().to_owned()).collect();
            imported.merge_into(&mut app.ws, parent);
            app.told(summary.clone());
            Ok(json!({"result": summary, "added": names, "warnings": warnings}))
        }
        _ => Err(format!("Unknown tool: {tool}")),
    }
}

/// Espera sem segurar o app: a pessoa continua usando a janela, e quem está com a janela
/// escondida (sem quadros sendo desenhados) também recebe a resposta.
fn send(app: &Mutex<App>, ctx: &egui::Context, a: &Value) -> Result<Value, String> {
    let limit = Duration::from_secs(a["timeout_seconds"].as_u64().unwrap_or(60).clamp(1, 600));
    let id = {
        let mut app = lock(app);
        let name = a["request"].as_str().unwrap_or_default();
        let id = find(&app.ws, name)?;
        let r = app.ws.current(id).ok_or("Request not found")?;
        if r.protocol == Protocol::WebSocket {
            return Err("WebSocket requests can only be used in the app window".into());
        }
        if app.responses.get(&id).is_some_and(|s| s.busy()) {
            return Err(format!("“{name}” is already being sent"));
        }
        let name = r.name.clone();
        app.toast(trf!("LLM: sending “{name}”", "LLM: enviando “{name}”"), false);
        app.send_as(ctx, id, true);
        id
    };
    ctx.request_repaint();
    let start = Instant::now();
    loop {
        {
            let mut app = lock(app);
            app.poll(ctx);
            let late = start.elapsed() > limit;
            let state = app.responses.get_mut(&id).ok_or("The request was deleted while it was being sent")?;
            if !state.busy() || late {
                let mut v = state.report();
                let partial = (late && state.busy()).then(|| state.partial());
                if late && state.busy() {
                    state.cancel();
                    v["timed_out"] = format!("stopped after {} s", limit.as_secs()).into();
                }
                let answer = match partial {
                    Some(p) => p,
                    None => app.ws.answers.get(&(id, app.ws.active_env)).filter(|_| v.get("status").is_some()).map(|a| a.as_ref().clone()),
                };
                if let Some(answer) = answer {
                    body(&mut v, &app.ws, &answer, None, 0)?;
                }
                app.save_now();
                return Ok(v);
            }
        }
        std::thread::sleep(Duration::from_millis(15));
    }
}

/// O que um servidor gRPC oferece. Sem arquivos, pergunta a ele, sem segurar o app.
fn grpc_methods(app: &Mutex<App>, ctx: &egui::Context, a: &Value) -> Result<Value, String> {
    use super::proto;
    let read = |app: &App| -> Result<_, String> {
        let r = app.ws.current(find(&app.ws, a["request"].as_str().unwrap_or_default())?).ok_or("Request not found")?;
        if r.protocol != Protocol::Grpc {
            return Err("This is not a gRPC request".to_owned());
        }
        let scope = crate::vars::Scope::for_node(&app.ws, Some(r.id));
        let address = proto::address(r, &scope)?;
        Ok((r.id, proto::schema(&r.proto, Some(&address), &scope)?, address))
    };
    let (id, found, address) = read(&lock(app))?;
    if found.is_none() {
        lock(app).load_methods(ctx, id);
    }
    let start = Instant::now();
    let schema = loop {
        {
            let mut app = lock(app);
            app.poll(ctx);
            if let (_, Some(schema), _) = read(&app)? {
                break schema;
            }
            if !app.proto.busy(&address) {
                return Err(app.proto.error(&address).unwrap_or("The server did not answer").to_owned());
            }
        }
        if start.elapsed() > Duration::from_secs(60) {
            return Err("The server did not answer in 60 s".into());
        }
        std::thread::sleep(Duration::from_millis(15));
    };
    if let Some(path) = a["method"].as_str() {
        let m = schema.method(path).ok_or_else(|| format!("There is no method {path}"))?;
        let example = |ty: &str| schema.example(ty).and_then(|e| serde_json::from_str::<Value>(&e).ok());
        return Ok(json!({"method": m.path, "kind": m.kind(), "description": m.description, "takes": m.input, "example": example(&m.input), "returns": m.output, "returns_example": example(&m.output)}));
    }
    let lines: Vec<String> = schema.services.iter().flat_map(|s| &s.methods).map(|m| format!("{} ({}) -> {} [{}]", m.path, m.input, m.output, m.kind())).collect();
    Ok(format!("{} methods\n{}", lines.len(), lines.join("\n")).into())
}

/// Sem `name`, roda todas as requests.
fn run_tests(app: &Mutex<App>, ctx: &egui::Context, a: &Value) -> Result<Value, String> {
    let limit = Duration::from_secs(a["timeout_seconds"].as_u64().unwrap_or(300).clamp(1, 3600));
    let started = {
        let mut app = lock(app);
        let env = match a["environment"].as_str() {
            Some(name) => Some(environment(&app.ws, name)?),
            None => app.ws.active_env,
        };
        match a["name"].as_str() {
            None => app.start_run_all(env)?,
            Some(name) => {
                let suite = app.ws.suites.iter().find(|s| s.name == name || s.id.to_string() == name).map(|s| s.id);
                let source = suite.or_else(|| find_folder(&app.ws, name)).or_else(|| find(&app.ws, name).ok());
                let source = source.ok_or_else(|| {
                    let names: Vec<_> = app.ws.suites.iter().map(|s| s.name.as_str()).collect();
                    format!("There is no suite or folder “{name}”. Suites: {}", if names.is_empty() { "none".into() } else { names.join(", ") })
                })?;
                app.start_run(source, env)?;
                app.toast(trf!("Running the tests of “{name}”", "Rodando os testes de “{name}”"), false);
            }
        }
        Instant::now()
    };
    ctx.request_repaint();
    loop {
        {
            let mut app = lock(app);
            app.poll(ctx);
            let late = started.elapsed() > limit;
            if late {
                app.stop_run();
            }
            let run = app.run.as_ref().ok_or("The tests were interrupted")?;
            if !run.running() {
                let mut v = run.report();
                if late {
                    v["timed_out"] = format!("stopped after {} s", limit.as_secs()).into();
                }
                app.save_now();
                return Ok(v);
            }
        }
        std::thread::sleep(Duration::from_millis(15));
    }
}

fn environment(ws: &Workspace, name: &str) -> Result<Uuid, String> {
    ws.environments.iter().find(|e| e.name == name || e.id.to_string() == name).map(|e| e.id).ok_or_else(|| {
        format!("There is no environment “{name}”. There are: {}", ws.environments.iter().map(|e| e.name.as_str()).collect::<Vec<_>>().join(", "))
    })
}

/// Cabeçalhos e corpo, com os campos de nome secreto ocultos e cortado no limite.
fn body(out: &mut Value, ws: &Workspace, answer: &Answer, path: Option<&str>, offset: usize) -> Result<(), String> {
    let open = ws.settings.mcp_secrets;
    let kind = answer.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("content-type")).map(|(_, v)| v.to_lowercase()).unwrap_or_default();
    let mut text = match answer.json() {
        Some(v) => {
            let mut v = v.clone();
            if !open {
                hide_named(&mut v);
            }
            match path {
                Some(p) => Answer::new(answer.status, vec![], v.to_string().into_bytes()).get(&answers::reference(&format!("x, {p}"))?.source)?,
                None => v.to_string(),
            }
        }
        None if path.is_some() => return Err("The response is not JSON".into()),
        None => match decode(&answer.body, &kind) {
            (_, true) => {
                out["body"] = format!("(binary, {} bytes, {kind})", answer.body.len()).into();
                return Ok(());
            }
            (text, false) => text,
        },
    };
    // Antes do corte, para um segredo não escapar partido ao meio.
    text = Mask::new(ws).text(&text);
    let total = text.chars().count();
    if offset > 0 || total > BODY_LIMIT {
        text = text.chars().skip(offset).take(BODY_LIMIT).collect();
        let end = offset + text.chars().count();
        out["shown"] = format!("characters {offset} to {end} of {total}; use get_response with path or offset for the rest").into();
    }
    if path.is_none() && offset == 0 {
        let hide = |k: &str| !open && sync::secret_name(k);
        out["headers"] = answer.headers.iter().map(|(k, v)| json!([k, if hide(k) { HIDDEN } else { v }])).collect();
    }
    out["body"] = text.into();
    Ok(())
}

// ---------------------------------------------------------------- leitura

pub fn path(ws: &Workspace, id: Uuid) -> String {
    let mut parts: Vec<&str> = ws.ancestors(id).iter().map(|f| f.name.as_str()).collect();
    parts.extend(ws.node(id).map(Node::name));
    parts.join("/")
}

fn find(ws: &Workspace, name: &str) -> Result<Uuid, String> {
    if let Some(id) = name.parse().ok().filter(|id| ws.request(*id).is_some()) {
        return Ok(id);
    }
    Scope::for_node(ws, None).find_request(name.trim_matches('/'))
}

fn find_folder(ws: &Workspace, name: &str) -> Option<Uuid> {
    fn go(items: &[Node], at: &str, name: &str) -> Option<Uuid> {
        items.iter().find_map(|n| match n {
            Node::Folder(f) => {
                let path = format!("{at}{}", f.name);
                if path == name || f.id.to_string() == name { Some(f.id) } else { go(&f.items, &format!("{path}/"), name) }
            }
            Node::Request(_) => None,
        })
    }
    go(&ws.items, "", name.trim_matches('/'))
}

/// A pasta do caminho, criando o que faltar. `None` é a raiz.
fn folder(ws: &mut Workspace, path: &str) -> Result<Option<Uuid>, String> {
    let path = path.trim().trim_matches('/');
    if path.is_empty() {
        return Ok(None);
    }
    if let Some(id) = find_folder(ws, path) {
        return Ok(Some(id));
    }
    let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
    if name.trim().is_empty() {
        return Err(format!("Invalid folder path: {path}"));
    }
    let parent = folder(ws, parent)?;
    let f = Folder { name: name.trim().to_owned(), ..Default::default() };
    let id = f.id;
    ws.insert(parent, Node::Folder(f));
    Ok(Some(id))
}

fn list(ws: &Workspace, a: &Value) -> Result<Value, String> {
    const PAGE: usize = 200;
    fn go(items: &[Node], at: &str, out: &mut Vec<String>) {
        for n in items {
            match n {
                Node::Folder(f) => {
                    let path = format!("{at}{}/", f.name);
                    if f.items.is_empty() {
                        out.push(format!("{path}  (empty folder)"));
                    }
                    go(&f.items, &path, out);
                }
                Node::Request(r) => {
                    let mut shown = (**r).clone();
                    sync::redact(&mut shown, HIDDEN);
                    let method = match r.protocol {
                        Protocol::WebSocket => "WS",
                        Protocol::Grpc => "gRPC",
                        Protocol::Http => &r.method,
                    };
                    out.push(format!("{method} {at}{}  →  {}", r.name, shown.url));
                }
            }
        }
    }
    let mut lines = vec![];
    match a["folder"].as_str().filter(|f| !f.is_empty()) {
        Some(name) => {
            let id = find_folder(ws, name).ok_or_else(|| format!("There is no folder “{name}”"))?;
            if let Some(Node::Folder(f)) = ws.node(id) {
                go(&f.items, &format!("{}/", path(ws, id)), &mut lines);
            }
        }
        None => go(&ws.items, "", &mut lines),
    }
    if let Some(q) = a["query"].as_str() {
        let q = q.to_lowercase();
        lines.retain(|l| l.to_lowercase().contains(&q));
    }
    let offset = a["offset"].as_u64().unwrap_or(0) as usize;
    let total = lines.len();
    let page: Vec<String> = lines.into_iter().skip(offset).take(PAGE).collect();
    let mut out = format!("{total} found\n{}", page.join("\n"));
    if offset + page.len() < total {
        out.push_str(&format!("\n… continue with offset {}", offset + page.len()));
    }
    Ok(out.into())
}

fn pairs(list: &[KeyValue]) -> Value {
    list.iter()
        .filter(|kv| !kv.is_blank())
        .map(|kv| if kv.enabled { json!({"name": kv.key, "value": kv.value}) } else { json!({"name": kv.key, "value": kv.value, "disabled": true}) })
        .collect()
}

fn auth_view(a: &Auth) -> Value {
    match a.kind {
        AuthKind::Inherit => json!({"type": "inherit"}),
        AuthKind::None => json!({"type": "none"}),
        AuthKind::Basic => json!({"type": "basic", "username": a.username, "password": a.password}),
        AuthKind::Bearer => json!({"type": "bearer", "token": a.token}),
        AuthKind::ApiKey => json!({"type": "api_key", "key": a.key, "value": a.value, "in": if a.in_query { "query" } else { "header" }}),
    }
}

/// A request como está na aba, com o rascunho da pessoa.
fn describe(ws: &Workspace, id: Uuid) -> Value {
    let Some(mut r) = ws.current(id).cloned() else { return Value::Null };
    let mut inherited = ws.effective_auth(&r);
    if !ws.settings.mcp_secrets {
        sync::redact(&mut r, HIDDEN);
        sync::redact_auth(&mut inherited, HIDDEN);
    }
    let b = &r.body;
    let body = match b.mode {
        BodyMode::None => json!({"type": "none"}),
        BodyMode::Json | BodyMode::Xml | BodyMode::Text => json!({"type": mode_name(b.mode), "content": b.text}),
        BodyMode::Form => json!({"type": "form", "fields": pairs(&b.form)}),
        BodyMode::Multipart => {
            let parts: Value = b.multipart.iter().map(|p| if p.is_file { json!({"name": p.key, "file": p.value}) } else { json!({"name": p.key, "value": p.value}) }).collect();
            json!({"type": "multipart", "fields": parts})
        }
        BodyMode::GraphQl if b.graphql_operation.is_empty() => json!({"type": "graphql", "query": b.graphql_query, "variables": b.graphql_variables}),
        BodyMode::GraphQl => json!({"type": "graphql", "query": b.graphql_query, "variables": b.graphql_variables, "operation": b.graphql_operation}),
        BodyMode::Protobuf => json!({"type": "protobuf", "content": b.text}),
        BodyMode::Binary => json!({"type": "binary", "file": b.file}),
    };
    let mut out = json!({
        "id": id, "path": path(ws, id), "method": r.method, "url": r.url,
        "params": pairs(&r.params), "path_params": pairs(&r.path_params), "headers": pairs(&r.headers),
        "auth": auth_view(&r.auth), "body": body, "checks": crate::checks::to_json(&r.checks),
        "pre_request_script": r.scripts.pre, "post_response_script": r.scripts.post, "description": r.description,
    });
    if r.auth.kind == AuthKind::Inherit {
        out["inherited_auth"] = auth_view(&inherited);
    }
    if r.protocol == Protocol::WebSocket {
        out["method"] = "WebSocket".into();
    }
    if r.protocol == Protocol::Grpc {
        out["method"] = "gRPC".into();
        out["body"] = json!({"type": "json", "content": b.text});
    }
    if !r.proto.is_default() {
        out["proto"] = json!({"method": r.proto.method, "request": r.proto.request, "response": r.proto.response});
        if let Some(set) = r.proto.set.and_then(|id| ws.protos.iter().find(|p| p.id == id)) {
            out["proto"]["files"] = set.name.clone().into();
        }
        if let Some(o) = out["proto"].as_object_mut() {
            o.retain(|_, v| *v != "");
        }
    }
    if ws.unsaved(id) {
        out["note"] = "the user has unsaved changes in this request; they are shown here".into();
    }
    if let Some(o) = out.as_object_mut() {
        o.retain(|_, v| *v != "" && *v != json!([]));
    }
    out
}

fn mode_name(m: BodyMode) -> Value {
    serde_json::to_value(m).unwrap_or_default()
}

fn variables(ws: &Workspace) -> Value {
    let show = |list: &[KeyValue]| -> Value {
        let mut list = list.to_vec();
        if !ws.settings.mcp_secrets {
            sync::redact_list(&mut list, HIDDEN);
        }
        pairs(&list)
    };
    fn folders(ws: &Workspace, items: &[Node], show: &dyn Fn(&[KeyValue]) -> Value, out: &mut Vec<Value>) {
        for n in items {
            if let Node::Folder(f) = n {
                if !f.variables.is_empty() {
                    out.push(json!({"folder": path(ws, f.id), "variables": show(&f.variables)}));
                }
                folders(ws, &f.items, show, out);
            }
        }
    }
    let mut inside = vec![];
    folders(ws, &ws.items, &show, &mut inside);
    json!({
        "active_environment": ws.active_environment().map(|e| &e.name),
        "environments": ws.environments.iter().map(|e| json!({"name": e.name, "variables": show(&e.variables)})).collect::<Value>(),
        "globals": show(&ws.globals),
        "folders": inside,
    })
}

// ---------------------------------------------------------------- escrita

const FILES: &str = "the LLM cannot choose files to upload; the user can, in the request's Body tab";

fn has_file(r: &Request) -> bool {
    !r.body.file.is_empty() || r.body.multipart.iter().any(|p| p.is_file)
}

fn strip_files(items: &mut [Node], removed: &mut usize) {
    for n in items {
        match n {
            Node::Folder(f) => strip_files(&mut f.items, removed),
            Node::Request(r) => {
                for p in r.body.multipart.iter_mut().filter(|p| p.is_file && !p.value.is_empty()) {
                    p.value.clear();
                    *removed += 1;
                }
                if !std::mem::take(&mut r.body.file).is_empty() {
                    *removed += 1;
                }
            }
        }
    }
}

fn create(app: &mut App, r: Request, at: Option<&str>) -> Result<Value, String> {
    if r.name.trim().is_empty() {
        return Err("name cannot be empty".into());
    }
    let parent = folder(&mut app.ws, at.unwrap_or_default())?;
    let (id, name) = (r.id, r.name.clone());
    app.ws.insert(parent, Node::Request(Box::new(r)));
    app.told(trf!("created “{name}”", "criou “{name}”"));
    Ok(describe(&app.ws, id))
}

/// Texto, ou JSON formatado quando a LLM manda o objeto em si.
fn content(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        v => serde_json::to_string_pretty(v).unwrap_or_default(),
    }
}

fn merge(list: &mut Vec<KeyValue>, changes: &Value, case_sensitive: bool) -> Result<(), String> {
    for (k, v) in changes.as_object().into_iter().flatten() {
        if k.trim().is_empty() {
            return Err("Names cannot be empty".into());
        }
        let same = |kv: &KeyValue| if case_sensitive { kv.key == *k } else { kv.key.eq_ignore_ascii_case(k) };
        let at = list.iter().position(|kv| kv.enabled && same(kv)).or_else(|| list.iter().position(same));
        let value = match v {
            Value::Null => {
                list.retain(|kv| !same(kv));
                continue;
            }
            Value::String(s) if s == HIDDEN => match at {
                Some(_) => continue,
                None => return Err(format!("{k} has no stored value to keep; {HIDDEN} is only a placeholder")),
            },
            v => interop::text(v),
        };
        match at {
            Some(i) => {
                list[i].value = value;
                list[i].enabled = true;
            }
            None => list.push(KeyValue::new(k, value)),
        }
    }
    Ok(())
}

fn scripts(s: &mut Scripts, a: &Value) {
    for (slot, k) in [(&mut s.pre, "pre_request_script"), (&mut s.post, "post_response_script")] {
        if let Some(t) = a[k].as_str() {
            *slot = t.to_owned();
        }
    }
}

fn authentication(to: &mut Auth, a: &Value) -> Result<(), String> {
    if a.is_null() {
        return Ok(());
    }
    if !a["type"].is_null() {
        to.kind = serde_json::from_value(a["type"].clone()).map_err(|e| e.to_string())?;
    }
    for (slot, k) in [(&mut to.username, "username"), (&mut to.password, "password"), (&mut to.token, "token"), (&mut to.key, "key"), (&mut to.value, "value")] {
        match a[k].as_str() {
            Some(HIDDEN) if slot.is_empty() => return Err(format!("auth.{k} has no stored value to keep")),
            Some(HIDDEN) | None => {}
            Some(t) => *slot = t.to_owned(),
        }
    }
    if let Some(place) = a["in"].as_str() {
        to.in_query = place == "query";
    }
    Ok(())
}

fn fill(r: &mut Request, a: &Value, sets: &[std::sync::Arc<crate::proto::ProtoSet>]) -> Result<(), String> {
    let p = &a["proto"];
    for (slot, k) in [(&mut r.proto.method, "method"), (&mut r.proto.request, "request"), (&mut r.proto.response, "response")] {
        if let Some(t) = p[k].as_str() {
            *slot = t.trim().trim_start_matches('/').to_owned();
        }
    }
    if let Some(name) = p["files"].as_str() {
        let set = || {
            let names: Vec<_> = sets.iter().map(|s| s.name.as_str()).collect();
            sets.iter().find(|s| s.name == name).map(|s| s.id).ok_or_else(|| format!("There are no .proto files named “{name}”. Imported: {}. Use import_collection to add some", if names.is_empty() { "none".into() } else { names.join(", ") }))
        };
        r.proto.set = if name.is_empty() { None } else { Some(set()?) };
    }
    for (slot, k) in [(&mut r.name, "name"), (&mut r.description, "description")] {
        if let Some(t) = a[k].as_str() {
            *slot = t.to_owned();
        }
    }
    if r.name.trim().is_empty() {
        return Err("name cannot be empty".into());
    }
    if let Some(m) = a["method"].as_str() {
        r.method = m.trim().to_uppercase();
    }
    let grpc = r.method == "GRPC" || (a.get("method").is_none() && r.protocol == Protocol::Grpc);
    if let Some(url) = a["url"].as_str() {
        let old = std::mem::take(&mut r.params);
        r.params = old.iter().filter(|p| !p.enabled).cloned().collect();
        r.url = url.trim().to_owned();
        urlparts::params_from_url(r);
        for p in r.params.iter_mut().filter(|p| p.value == HIDDEN) {
            if let Some(o) = old.iter().find(|o| o.key == p.key) {
                p.value.clone_from(&o.value);
            }
        }
        if url.contains(HIDDEN) {
            urlparts::url_from_params(r);
        }
        if url.starts_with("ws://") || url.starts_with("wss://") {
            r.protocol = Protocol::WebSocket;
        } else if url.starts_with("http") && !grpc {
            r.protocol = Protocol::Http;
        }
    }
    if grpc || r.url.starts_with("grpc") {
        (r.protocol, r.method) = (Protocol::Grpc, "POST".into());
    } else if r.protocol == Protocol::Grpc {
        r.protocol = Protocol::Http;
    }
    if a["params"].is_object() {
        merge(&mut r.params, &a["params"], true)?;
        urlparts::url_from_params(r);
    }
    merge(&mut r.path_params, &a["path_params"], true)?;
    urlparts::sync_path_params(r);
    merge(&mut r.headers, &a["headers"], false)?;
    authentication(&mut r.auth, &a["auth"])?;
    scripts(&mut r.scripts, a);
    if !a["checks"].is_null() {
        r.checks = crate::checks::from_json(&a["checks"])?;
    }
    let b = &a["body"];
    if !b.is_null() {
        if let Some(t) = b["type"].as_str() {
            r.body.mode = if t == "graphql" { BodyMode::GraphQl } else { serde_json::from_value(t.into()).map_err(|e| e.to_string())? };
        }
        let mode = r.body.mode;
        if b.get("content").is_some() {
            if !matches!(mode, BodyMode::Json | BodyMode::Xml | BodyMode::Text | BodyMode::Protobuf) && r.protocol != Protocol::Grpc {
                return Err("body.content needs body.type json, xml, text or protobuf".into());
            }
            r.body.text = content(&b["content"]);
        }
        if b.get("fields").is_some() {
            match mode {
                BodyMode::Form => merge(&mut r.body.form, &b["fields"], true)?,
                BodyMode::Multipart => {
                    let (files, texts): (Vec<Part>, Vec<Part>) = std::mem::take(&mut r.body.multipart).into_iter().partition(|p| p.is_file);
                    let mut list: Vec<KeyValue> = texts.iter().map(|p| KeyValue { enabled: p.enabled, ..KeyValue::new(&p.key, &p.value) }).collect();
                    let merged = merge(&mut list, &b["fields"], true);
                    let kind = |k: &str| texts.iter().find(|p| p.key == k).map(|p| p.content_type.clone()).unwrap_or_default();
                    r.body.multipart = list.into_iter().map(|kv| Part { enabled: kv.enabled, content_type: kind(&kv.key), key: kv.key, value: kv.value, is_file: false }).chain(files).collect();
                    merged?;
                }
                _ => return Err("body.fields needs body.type form or multipart".into()),
            }
        }
        if let Some(q) = b["query"].as_str() {
            r.body.graphql_query = q.to_owned();
        }
        if b.get("variables").is_some() {
            r.body.graphql_variables = content(&b["variables"]);
        }
        if let Some(name) = b["operation"].as_str() {
            r.body.graphql_operation = name.to_owned();
        }
        if mode != BodyMode::None && a.get("method").is_none() && r.method == "GET" {
            r.method = "POST".into();
        }
    }
    if serde_json::to_string(r).is_ok_and(|t| t.contains(HIDDEN)) {
        return Err(format!("{HIDDEN} is a placeholder for a secret, and here there is no stored value to put in its place. Leave out the fields you don't want to change, or use a {{{{variable}}}}"));
    }
    Ok(())
}

// ---------------------------------------------------------------- segredos

/// Os valores secretos conhecidos, para tirá-los de qualquer texto que vá para a LLM.
struct Mask(Vec<String>);

impl Mask {
    fn new(ws: &Workspace) -> Self {
        fn nodes(items: &[Node], out: &mut Vec<String>) {
            for n in items {
                match n {
                    Node::Folder(f) => {
                        out.extend(sync::secrets_in(&f.variables));
                        out.extend(sync::auth_secrets(&f.auth));
                        nodes(&f.items, out);
                    }
                    Node::Request(r) => out.extend(sync::request_secrets(r)),
                }
            }
        }
        fn named(v: &Value, out: &mut Vec<String>) {
            match v {
                Value::Object(o) => {
                    for (k, v) in o {
                        match v {
                            Value::String(s) if sync::secret_name(k) => out.push(s.clone()),
                            v => named(v, out),
                        }
                    }
                }
                Value::Array(a) => a.iter().for_each(|v| named(v, out)),
                _ => {}
            }
        }
        let mut out = vec![];
        if ws.settings.mcp_secrets {
            return Self(out);
        }
        nodes(&ws.items, &mut out);
        ws.drafts.values().for_each(|r| out.extend(sync::request_secrets(r)));
        ws.environments.iter().for_each(|e| out.extend(sync::secrets_in(&e.variables)));
        out.extend(sync::secrets_in(&ws.globals));
        ws.answers.values().filter_map(|a| a.json()).for_each(|v| named(v, &mut out));
        for (k, v) in ws.answers.values().flat_map(|a| &a.headers).filter(|(k, _)| sync::secret_name(k)) {
            match v.split_once('=').filter(|_| k.eq_ignore_ascii_case("set-cookie")) {
                Some((_, value)) => out.push(value.split(';').next().unwrap_or_default().trim().to_owned()),
                None => out.push(v.clone()),
            }
        }
        // Curtos demais apareceriam por acaso no meio de outras palavras.
        out.retain(|s| s.len() >= 6 && s != HIDDEN);
        let encoded: Vec<String> = out.iter().map(|s| url::form_urlencoded::byte_serialize(s.as_bytes()).collect()).collect();
        let escaped: Vec<String> = out.iter().map(|s| serde_json::to_string(s).unwrap_or_default()).map(|s| s[1..s.len().max(2) - 1].to_owned()).collect();
        out.extend(encoded);
        out.extend(escaped);
        out.sort_by_key(|s| std::cmp::Reverse(s.len()));
        out.dedup();
        Self(out)
    }

    fn text(&self, text: &str) -> String {
        let mut text = text.to_owned();
        for s in &self.0 {
            if text.contains(s.as_str()) {
                text = text.replace(s.as_str(), HIDDEN);
            }
        }
        text
    }

    fn value(&self, v: &mut Value) {
        match v {
            Value::String(s) => *s = self.text(s),
            Value::Array(a) => a.iter_mut().for_each(|v| self.value(v)),
            Value::Object(o) => o.values_mut().for_each(|v| self.value(v)),
            _ => {}
        }
    }
}

fn hide_named(v: &mut Value) {
    match v {
        Value::Object(o) => {
            for (k, v) in o {
                match v {
                    Value::String(s) if sync::secret_name(k) && s.len() >= 6 => *v = HIDDEN.into(),
                    v => hide_named(v),
                }
            }
        }
        Value::Array(a) => a.iter_mut().for_each(hide_named),
        _ => {}
    }
}
