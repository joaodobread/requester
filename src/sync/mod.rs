//! Sincronização por um repositório git: um arquivo por request, pasta e ambiente.
//!
//! Os dados continuam no `workspace.json`. Aqui eles viram um `Snapshot` sem segredos, que é
//! comparado com o do repositório e com o da última sincronização, campo a campo.

pub mod git;
pub mod merge;

use crate::proto::ProtoSet;
use crate::model::*;
use crate::urlparts;
use merge::{Conflict, Side};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use uuid::Uuid;

/// Caminho no repositório → conteúdo.
pub type Snapshot = BTreeMap<String, Value>;
pub type Choices = BTreeMap<String, Side>;

pub const MARKER: &str = "requester.json";
pub const ROOT: &str = "root.json";
const GLOBALS: &str = "globals.json";
const FORMAT: &str = "requester-sync";
const VERSION: u64 = 1;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SyncConfig {
    pub url: String,
    /// Commit da última sincronização aplicada aqui. Mora junto com os dados para
    /// nunca dizer que algo foi aplicado quando não foi.
    pub base: Option<String>,
    pub auto: bool,
    /// A pessoa confirmou que o repositório pode ser público.
    pub allow_public: bool,
    pub last: Option<chrono::DateTime<chrono::Local>>,
}

impl Default for SyncConfig {
    fn default() -> Self {
        Self { url: String::new(), base: None, auto: true, allow_public: false, last: None }
    }
}

#[derive(Debug)]
pub struct Done {
    pub files: Snapshot,
    pub commit: String,
    /// Enviou algo novo ao repositório.
    pub pushed: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Failure {
    Conflicts(Vec<Conflict>),
    /// Qualquer pessoa consegue ler o repositório.
    Public,
    Error(String),
}

pub fn file(kind: &str, id: Uuid) -> String {
    format!("{kind}/{id}.json")
}

// ---------------------------------------------------------------- segredos

/// Pelo nome, o valor parece ser segredo?
pub fn secret_name(name: &str) -> bool {
    let n: String = name.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
    ["token", "secret", "segredo", "password", "passwd", "senha", "credential", "authorization", "cookie", "jwt", "session"].iter().any(|w| n.contains(w))
        || ["key", "pwd", "auth"].iter().any(|w| n.ends_with(w))
}

/// Uma referência como `{{token}}` não revela nada.
fn literal(value: &str) -> bool {
    !value.trim().is_empty() && !value.contains("{{") && !value.contains(crate::answers::CALL)
}

pub fn is_secret(kv: &KeyValue) -> bool {
    kv.secret.unwrap_or_else(|| secret_name(&kv.key))
}

fn hidden(kv: &KeyValue) -> bool {
    is_secret(kv) && literal(&kv.value)
}

/// `to` fica no lugar de cada segredo.
pub fn redact_list(list: &mut [KeyValue], to: &str) -> bool {
    let mut any = false;
    for kv in list.iter_mut().filter(|kv| hidden(kv)) {
        kv.value = to.to_owned();
        any = true;
    }
    any
}

pub fn redact_auth(a: &mut Auth, to: &str) {
    for field in [&mut a.password, &mut a.token, &mut a.value] {
        if literal(field) {
            *field = to.to_owned();
        }
    }
}

pub fn redact(r: &mut Request, to: &str) {
    redact_auth(&mut r.auth, to);
    redact_list(&mut r.headers, to);
    redact_list(&mut r.path_params, to);
    redact_list(&mut r.body.form, to);
    for p in r.body.multipart.iter_mut().filter(|p| !p.is_file && secret_name(&p.key) && literal(&p.value)) {
        p.value = to.to_owned();
    }
    if redact_list(&mut r.params, to) {
        urlparts::url_from_params(r);
    }
}

pub fn secrets_in(list: &[KeyValue]) -> impl Iterator<Item = String> + '_ {
    list.iter().filter(|kv| hidden(kv)).map(|kv| kv.value.clone())
}

pub fn auth_secrets(a: &Auth) -> Vec<String> {
    use base64::Engine;
    let mut out: Vec<String> = [&a.password, &a.token, &a.value].into_iter().filter(|v| literal(v)).cloned().collect();
    if literal(&a.password) {
        out.push(base64::engine::general_purpose::STANDARD.encode(format!("{}:{}", a.username, a.password)));
    }
    out
}

pub fn request_secrets(r: &Request) -> Vec<String> {
    let mut out = auth_secrets(&r.auth);
    for list in [&r.headers, &r.path_params, &r.body.form, &r.params] {
        out.extend(secrets_in(list));
    }
    out.extend(r.body.multipart.iter().filter(|p| !p.is_file && secret_name(&p.key) && literal(&p.value)).map(|p| p.value.clone()));
    out
}

/// Devolve aos campos vazios os segredos que só existem neste computador.
fn restore_list(incoming: &mut [KeyValue], local: &[KeyValue]) -> bool {
    let mut any = false;
    for kv in incoming.iter_mut().filter(|kv| kv.value.is_empty()) {
        if let Some(mine) = local.iter().find(|l| l.key == kv.key && hidden(l)) {
            kv.value = mine.value.clone();
            any = true;
        }
    }
    any
}

fn restore_auth(incoming: &mut Auth, local: &Auth) {
    for (to, from) in [
        (&mut incoming.password, &local.password),
        (&mut incoming.token, &local.token),
        (&mut incoming.value, &local.value),
    ] {
        if to.is_empty() && literal(from) {
            to.clone_from(from);
        }
    }
}

fn restore(r: &mut Request, local: &Request) {
    restore_auth(&mut r.auth, &local.auth);
    restore_list(&mut r.headers, &local.headers);
    restore_list(&mut r.path_params, &local.path_params);
    restore_list(&mut r.body.form, &local.body.form);
    for p in r.body.multipart.iter_mut().filter(|p| !p.is_file && p.value.is_empty()) {
        if let Some(mine) = local.body.multipart.iter().find(|l| l.key == p.key && !l.is_file && secret_name(&l.key)) {
            p.value = mine.value.clone();
        }
    }
    let mut public = local.clone();
    redact(&mut public, "");
    if (&r.url, &r.params) == (&public.url, &public.params) {
        r.url.clone_from(&local.url);
        r.params.clone_from(&local.params);
    } else if restore_list(&mut r.params, &local.params) {
        urlparts::url_from_params(r);
    }
}

/// Segredos sem valor neste computador, para a pessoa preencher.
pub fn missing_secrets(ws: &Workspace) -> Vec<String> {
    fn folders(items: &[Node], out: &mut Vec<String>) {
        for n in items {
            if let Node::Folder(f) = n {
                collect(&f.name, &f.variables, out);
                folders(&f.items, out);
            }
        }
    }
    fn collect(origin: &str, list: &[KeyValue], out: &mut Vec<String>) {
        out.extend(list.iter().filter(|kv| is_secret(kv) && kv.value.is_empty() && !kv.key.is_empty()).map(|kv| format!("{origin}: {}", kv.key)));
    }
    let mut out = vec![];
    for e in &ws.environments {
        collect(&e.name, &e.variables, &mut out);
    }
    collect(tr!("Globals", "Globais"), &ws.globals, &mut out);
    folders(&ws.items, &mut out);
    out
}

// ---------------------------------------------------------------- ida e volta

pub fn marker() -> Value {
    json!({"format": FORMAT, "version": VERSION})
}

pub fn check_marker(v: &Value) -> Result<(), String> {
    if v["format"] != FORMAT {
        return Err(tr!("This repository has other content. Use an empty repository just for Requester.", "Esse repositório já tem outro conteúdo. Use um repositório vazio, só para o Requester.").into());
    }
    if v["version"].as_u64().is_none_or(|n| n > VERSION) {
        return Err(tr!("The repository was written by a newer version of Requester. Update this one first.", "O repositório foi gravado por uma versão mais nova do Requester. Atualize esta antes.").into());
    }
    Ok(())
}

/// O que vai para o repositório: só o que está salvo, e sem os segredos.
pub fn export(ws: &Workspace) -> Snapshot {
    fn value(v: impl Serialize) -> Value {
        serde_json::to_value(v).unwrap_or_default()
    }
    fn ids(items: &[Node]) -> Value {
        items.iter().map(|n| n.id().to_string()).collect()
    }
    fn go(items: &[Node], out: &mut Snapshot) {
        for n in items {
            match n {
                Node::Request(r) => {
                    let mut r = (**r).clone();
                    redact(&mut r, "");
                    out.insert(file("requests", r.id), value(&r));
                }
                Node::Folder(f) => {
                    let mut copy = Folder { items: vec![], variables: f.variables.clone(), auth: f.auth.clone(), scripts: f.scripts.clone(), name: f.name.clone(), description: f.description.clone(), ..*f };
                    redact_list(&mut copy.variables, "");
                    redact_auth(&mut copy.auth, "");
                    let mut v = value(&copy);
                    if let Some(o) = v.as_object_mut() {
                        // Aberta ou fechada é assunto de cada computador.
                        o.shift_remove("open");
                    }
                    v["items"] = ids(&f.items);
                    out.insert(file("folders", f.id), v);
                    go(&f.items, out);
                }
            }
        }
    }
    let mut out = Snapshot::new();
    go(&ws.items, &mut out);
    for e in &ws.environments {
        let mut e = e.clone();
        redact_list(&mut e.variables, "");
        out.insert(file("environments", e.id), value(&e));
    }
    for s in &ws.suites {
        out.insert(file("suites", s.id), value(s));
    }
    for p in &ws.protos {
        out.insert(file("protos", p.id), value(p.as_ref()));
    }
    let mut globals = ws.globals.clone();
    redact_list(&mut globals, "");
    out.insert(GLOBALS.into(), json!({"variables": value(globals)}));
    let environments: Value = ws.environments.iter().map(|e| e.id.to_string()).collect();
    let mut root = json!({"items": ids(&ws.items), "environments": environments});
    if !ws.suites.is_empty() {
        root["suites"] = ws.suites.iter().map(|s| s.id.to_string()).collect();
    }
    if !ws.protos.is_empty() {
        root["protos"] = ws.protos.iter().map(|p| p.id.to_string()).collect();
    }
    out.insert(ROOT.into(), root);
    out.insert(MARKER.into(), marker());
    out
}

fn parse<T: for<'a> Deserialize<'a>>(files: &Snapshot, path: &str) -> Result<T, String> {
    let v = files.get(path).cloned().unwrap_or_default();
    serde_json::from_value(v).map_err(|e| trf!("Invalid file in the repository ({path}): {e}", "Arquivo inválido no repositório ({path}): {e}"))
}

pub fn id_list(v: &Value) -> Vec<Uuid> {
    v.as_array().into_iter().flatten().filter_map(|v| v.as_str()?.parse().ok()).collect()
}

/// Troca os dados salvos pelos do snapshot, mantendo segredos, abas e rascunhos daqui.
/// Em caso de erro nada muda.
pub fn apply(ws: &mut Workspace, files: &Snapshot) -> Result<(), String> {
    fn build(ws: &Workspace, files: &Snapshot, ids: &[Uuid], seen: &mut HashSet<Uuid>) -> Result<Vec<Node>, String> {
        let mut out = vec![];
        for &id in ids {
            let (request, folder) = (file("requests", id), file("folders", id));
            if files.contains_key(&request) && seen.insert(id) {
                let mut r: Request = parse(files, &request)?;
                r.id = id;
                if let Some(mine) = ws.request(id) {
                    restore(&mut r, mine);
                }
                out.push(Node::Request(Box::new(r)));
            } else if let Some(v) = files.get(&folder).filter(|_| seen.insert(id)) {
                let items = build(ws, files, &id_list(&v["items"]), seen)?;
                let mut v = v.clone();
                v["items"] = json!([]);
                let mut f: Folder = serde_json::from_value(v).map_err(|e| trf!("Invalid file in the repository ({folder}): {e}", "Arquivo inválido no repositório ({folder}): {e}"))?;
                (f.id, f.items, f.open) = (id, items, false);
                if let Some(Node::Folder(mine)) = ws.node(id) {
                    f.open = mine.open;
                    restore_list(&mut f.variables, &mine.variables);
                    restore_auth(&mut f.auth, &mine.auth);
                }
                out.push(Node::Folder(f));
            }
        }
        Ok(out)
    }
    let root = files.get(ROOT).cloned().unwrap_or_default();
    let items = build(ws, files, &id_list(&root["items"]), &mut HashSet::new())?;
    let mut environments = vec![];
    for id in id_list(&root["environments"]) {
        let path = file("environments", id);
        if files.contains_key(&path) {
            let mut e: Environment = parse(files, &path)?;
            e.id = id;
            if let Some(mine) = ws.environments.iter().find(|m| m.id == id) {
                restore_list(&mut e.variables, &mine.variables);
            }
            environments.push(e);
        }
    }
    let mut suites = vec![];
    for id in id_list(&root["suites"]) {
        let path = file("suites", id);
        if files.contains_key(&path) {
            suites.push(Suite { id, ..parse(files, &path)? });
        }
    }
    let mut protos = vec![];
    for id in id_list(&root["protos"]) {
        let path = file("protos", id);
        if files.contains_key(&path) {
            let set = ProtoSet { id, ..parse(files, &path)? };
            // O mesmo conteúdo continua compilado.
            let mine = ws.protos.iter().find(|p| p.as_ref() == &set);
            protos.push(mine.cloned().unwrap_or_else(|| set.into()));
        }
    }
    let mut globals: Vec<KeyValue> = match files.get(GLOBALS) {
        Some(v) => serde_json::from_value(v["variables"].clone()).map_err(|e| trf!("Invalid file in the repository ({GLOBALS}): {e}", "Arquivo inválido no repositório ({GLOBALS}): {e}"))?,
        None => vec![],
    };
    restore_list(&mut globals, &ws.globals);

    let before: BTreeMap<Uuid, Request> = ws.drafts.keys().filter_map(|id| Some((*id, ws.request(*id)?.clone()))).collect();
    if ws.active_env.is_none() && ws.environments.is_empty() {
        ws.active_env = environments.first().map(|e: &Environment| e.id);
    }
    ws.active_env = ws.active_env.filter(|id| environments.iter().any(|e| e.id == *id));
    (ws.items, ws.environments, ws.globals, ws.suites, ws.protos) = (items, environments, globals, suites, protos);

    // Um rascunho foi feito sobre a versão antiga: leva junto o que mudou por baixo dele,
    // senão o próximo Ctrl+S desfaria a mudança do outro computador.
    for (id, old) in before {
        let (Some(draft), Some(new)) = (ws.drafts.get(&id), ws.request(id)) else { continue };
        if old == *new {
            continue;
        }
        let side = |r: &Request| serde_json::to_value(r).unwrap_or_default();
        let merged = merge::request(&side(&old), &side(draft), &side(new), Side::Mine);
        if let Ok(r) = serde_json::from_value::<Request>(merged) {
            ws.edit(r);
        }
    }
    ws.open_tabs = std::mem::take(&mut ws.open_tabs).into_iter().filter(|id| ws.current(*id).is_some()).collect();
    ws.active_tab = ws.active_tab.filter(|id| ws.open_tabs.contains(id)).or(ws.open_tabs.first().copied());
    Ok(())
}
