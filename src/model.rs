//! Estruturas persistidas: árvore de pastas/requests, ambientes e configurações.

use crate::checks::Check;
use crate::i18n::Lang;
use crate::proto::{ProtoRef, ProtoSet, Servers};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;
use uuid::Uuid;

pub const WORKSPACE_VERSION: u32 = 1;

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeyValue {
    pub enabled: bool,
    pub key: String,
    pub value: String,
    /// O valor fica fora da sincronização. Sem escolha, decide o nome (`token`, `senha`…).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secret: Option<bool>,
}

impl Default for KeyValue {
    fn default() -> Self {
        Self { enabled: true, key: String::new(), value: String::new(), secret: None }
    }
}

impl KeyValue {
    pub fn new(key: impl Into<String>, value: impl Into<String>) -> Self {
        Self { enabled: true, key: key.into(), value: value.into(), secret: None }
    }

    pub fn is_blank(&self) -> bool {
        self.key.is_empty() && self.value.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Part {
    pub enabled: bool,
    pub key: String,
    /// Texto, ou caminho do arquivo quando `is_file`.
    pub value: String,
    pub is_file: bool,
    pub content_type: String,
}

impl Default for Part {
    fn default() -> Self {
        Self { enabled: true, key: String::new(), value: String::new(), is_file: false, content_type: String::new() }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthKind {
    #[default]
    Inherit,
    None,
    Basic,
    Bearer,
    ApiKey,
}

/// Todos os campos convivem para que trocar de tipo não apague o que foi digitado.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Auth {
    pub kind: AuthKind,
    pub username: String,
    pub password: String,
    pub token: String,
    pub key: String,
    pub value: String,
    pub in_query: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BodyMode {
    #[default]
    None,
    Json,
    Xml,
    Text,
    Form,
    Multipart,
    GraphQl,
    Protobuf,
    Binary,
}

impl BodyMode {
    pub const ALL: [BodyMode; 9] = [
        Self::None,
        Self::Json,
        Self::Xml,
        Self::Text,
        Self::Form,
        Self::Multipart,
        Self::GraphQl,
        Self::Protobuf,
        Self::Binary,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::None => tr!("None", "Nenhum"),
            Self::Json => "JSON",
            Self::Xml => "XML",
            Self::Text => tr!("Text", "Texto"),
            Self::Form => "Form URL-encoded",
            Self::Multipart => "Multipart",
            Self::GraphQl => "GraphQL",
            Self::Protobuf => "Protobuf",
            Self::Binary => tr!("Binary file", "Arquivo binário"),
        }
    }

    /// Content-Type enviado quando o usuário não define um próprio.
    pub fn content_type(self) -> Option<&'static str> {
        match self {
            Self::Json | Self::GraphQl => Some("application/json"),
            Self::Xml => Some("application/xml"),
            Self::Text => Some("text/plain"),
            Self::Form => Some("application/x-www-form-urlencoded"),
            Self::Protobuf => Some("application/x-protobuf"),
            Self::Binary => Some("application/octet-stream"),
            Self::None | Self::Multipart => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Body {
    pub mode: BodyMode,
    /// Conteúdo de JSON, XML e Texto, e a mensagem do Protobuf em JSON.
    pub text: String,
    pub form: Vec<KeyValue>,
    pub multipart: Vec<Part>,
    pub graphql_query: String,
    pub graphql_variables: String,
    /// Operação enviada quando a query tem mais de uma.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub graphql_operation: String,
    pub file: String,
}

/// JavaScript executado em volta do envio.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Scripts {
    /// Antes do envio.
    pub pre: String,
    /// Depois da resposta.
    pub post: String,
}

impl Scripts {
    pub fn count(&self) -> usize {
        [&self.pre, &self.post].iter().filter(|s| !s.trim().is_empty()).count()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Protocol {
    #[default]
    Http,
    WebSocket,
    Grpc,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Request {
    pub id: Uuid,
    pub name: String,
    pub protocol: Protocol,
    pub method: String,
    /// URL como digitada, com a query habilitada. É a fonte da verdade no envio.
    pub url: String,
    /// Espelho editável da query; também guarda as linhas desabilitadas.
    pub params: Vec<KeyValue>,
    /// Valores dos parâmetros nomeados (`/users/:id`).
    pub path_params: Vec<KeyValue>,
    pub headers: Vec<KeyValue>,
    pub auth: Auth,
    pub body: Body,
    #[serde(skip_serializing_if = "ProtoRef::is_default")]
    pub proto: ProtoRef,
    /// Rascunho de mensagem do WebSocket.
    pub ws_message: String,
    pub description: String,
    pub scripts: Scripts,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<Check>,
    /// Respostas guardadas para a documentação.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub examples: Vec<crate::docs::Example>,
}

pub const DEFAULT_NAMES: [&str; 2] = ["New request", "Nova request"];

impl Default for Request {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4(),
            name: tr!(DEFAULT_NAMES[0], DEFAULT_NAMES[1]).into(),
            protocol: Protocol::Http,
            method: "GET".into(),
            url: String::new(),
            params: vec![],
            path_params: vec![],
            headers: vec![],
            auth: Auth::default(),
            body: Body::default(),
            proto: ProtoRef::default(),
            ws_message: String::new(),
            description: String::new(),
            checks: vec![],
            examples: vec![],
            scripts: Scripts::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Folder {
    pub id: Uuid,
    pub name: String,
    pub open: bool,
    pub description: String,
    pub variables: Vec<KeyValue>,
    pub auth: Auth,
    pub scripts: Scripts,
    pub items: Vec<Node>,
}

impl Request {
    /// Ainda como nasceu: fechar não perde nada.
    pub fn is_untouched(&self) -> bool {
        let fresh = Request { id: self.id, name: self.name.clone(), ..Default::default() };
        DEFAULT_NAMES.contains(&self.name.as_str()) && *self == fresh
    }
}

impl Default for Folder {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4(),
            name: tr!("New folder", "Nova pasta").into(),
            open: true,
            description: String::new(),
            variables: vec![],
            auth: Auth::default(),
            scripts: Scripts::default(),
            items: vec![],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Node {
    Folder(Folder),
    Request(Box<Request>),
}

impl Node {
    pub fn id(&self) -> Uuid {
        match self {
            Node::Folder(f) => f.id,
            Node::Request(r) => r.id,
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Node::Folder(f) => &f.name,
            Node::Request(r) => &r.name,
        }
    }

    pub fn name_mut(&mut self) -> &mut String {
        match self {
            Node::Folder(f) => &mut f.name,
            Node::Request(r) => &mut r.name,
        }
    }

    /// Novos ids em toda a subárvore, para duplicar ou importar sem colisão.
    pub fn refresh_ids(&mut self) {
        match self {
            Node::Folder(f) => {
                f.id = Uuid::new_v4();
                f.items.iter_mut().for_each(Node::refresh_ids);
            }
            Node::Request(r) => r.id = Uuid::new_v4(),
        }
    }

    pub fn contains(&self, id: Uuid) -> bool {
        self.id() == id || matches!(self, Node::Folder(f) if f.items.iter().any(|n| n.contains(id)))
    }

    /// Deste nó e de tudo dentro dele, em ordem.
    pub fn ids(&self, out: &mut Vec<Uuid>) {
        out.push(self.id());
        if let Node::Folder(f) = self {
            f.items.iter().for_each(|n| n.ids(out));
        }
    }

    pub fn each_request(&mut self, f: &mut impl FnMut(&mut Request)) {
        match self {
            Node::Folder(folder) => folder.items.iter_mut().for_each(|n| n.each_request(f)),
            Node::Request(r) => f(r),
        }
    }

    pub fn request_ids(&self, out: &mut Vec<Uuid>) {
        match self {
            Node::Folder(f) => f.items.iter().for_each(|n| n.request_ids(out)),
            Node::Request(r) => out.push(r.id),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Environment {
    pub id: Uuid,
    pub name: String,
    pub variables: Vec<KeyValue>,
}

impl Default for Environment {
    fn default() -> Self {
        Self { id: Uuid::new_v4(), name: tr!("New environment", "Novo ambiente").into(), variables: vec![] }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// 0 = sem limite.
    pub timeout_secs: u64,
    pub follow_redirects: bool,
    pub verify_tls: bool,
    pub store_cookies: bool,
    /// Vazio = usa o proxy do sistema.
    pub proxy: String,
    /// Aceita `$uuid` além de `{{$uuid}}`.
    #[serde(default = "yes")]
    pub bare_generators: bool,
    pub dark: bool,
    /// Resposta à direita da request, em vez de embaixo.
    pub side_by_side: bool,
    pub language: Lang,
    /// Scripts de antes e depois do envio.
    pub run_scripts: bool,
    /// Aceita as chamadas de `requester mcp`.
    pub mcp: bool,
    /// A LLM recebe os valores secretos em vez de `[hidden]`.
    pub mcp_secrets: bool,
    /// Procura versão nova uma vez por dia.
    pub check_updates: bool,
    /// A versão que a pessoa não quer ver de novo.
    pub skipped_version: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            timeout_secs: 60,
            follow_redirects: true,
            verify_tls: true,
            store_cookies: true,
            proxy: String::new(),
            bare_generators: true,
            dark: true,
            side_by_side: false,
            language: Lang::default(),
            run_scripts: true,
            mcp: true,
            mcp_secrets: false,
            check_updates: true,
            skipped_version: String::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub at: chrono::DateTime<chrono::Local>,
    pub status: Option<u16>,
    pub millis: u64,
    pub request: Box<Request>,
}

pub const HISTORY_LIMIT: usize = 100;

/// Requests para rodar em sequência, com as suas verificações.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Suite {
    pub id: Uuid,
    pub name: String,
    /// Requests e pastas. Uma pasta vale pelo que tiver dentro na hora de rodar.
    pub steps: Vec<Uuid>,
    pub stop_on_failure: bool,
}

impl Default for Suite {
    fn default() -> Self {
        Self { id: Uuid::new_v4(), name: tr!("New suite", "Nova suíte").into(), steps: vec![], stop_on_failure: false }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Workspace {
    pub version: u32,
    pub items: Vec<Node>,
    pub environments: Vec<Environment>,
    pub active_env: Option<Uuid>,
    pub globals: Vec<KeyValue>,
    pub suites: Vec<Suite>,
    /// Arquivos `.proto`, para gRPC e Protobuf.
    pub protos: Vec<Arc<ProtoSet>>,
    pub settings: Settings,
    pub sync: Option<crate::sync::SyncConfig>,
    pub open_tabs: Vec<Uuid>,
    pub active_tab: Option<Uuid>,
    /// Edições ainda não salvas das abas abertas, pelo id da request. Uma que não
    /// está em `items` é uma aba nova, que ainda não tem lugar na árvore.
    pub drafts: BTreeMap<Uuid, Request>,
    /// Mais recente primeiro.
    pub history: Vec<HistoryEntry>,
    #[serde(skip)]
    pub answers: crate::answers::Answers,
    #[serde(skip)]
    pub servers: Servers,
}

impl Default for Workspace {
    fn default() -> Self {
        Self {
            version: WORKSPACE_VERSION,
            items: vec![],
            environments: vec![],
            active_env: None,
            globals: vec![],
            suites: vec![],
            protos: vec![],
            servers: Default::default(),
            settings: Settings::default(),
            sync: None,
            answers: Default::default(),
            open_tabs: vec![],
            active_tab: None,
            drafts: BTreeMap::new(),
            history: vec![],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropPos {
    Before,
    After,
    Inside,
}

impl Workspace {
    pub fn node(&self, id: Uuid) -> Option<&Node> {
        fn go(items: &[Node], id: Uuid) -> Option<&Node> {
            items.iter().find_map(|n| match n {
                _ if n.id() == id => Some(n),
                Node::Folder(f) => go(&f.items, id),
                _ => None,
            })
        }
        go(&self.items, id)
    }

    pub fn node_mut(&mut self, id: Uuid) -> Option<&mut Node> {
        fn go(items: &mut [Node], id: Uuid) -> Option<&mut Node> {
            for n in items {
                if n.id() == id {
                    return Some(n);
                }
                if let Node::Folder(f) = n
                    && let Some(found) = go(&mut f.items, id)
                {
                    return Some(found);
                }
            }
            None
        }
        go(&mut self.items, id)
    }

    pub fn request(&self, id: Uuid) -> Option<&Request> {
        match self.node(id)? {
            Node::Request(r) => Some(r),
            Node::Folder(_) => None,
        }
    }

    pub fn request_mut(&mut self, id: Uuid) -> Option<&mut Request> {
        match self.node_mut(id)? {
            Node::Request(r) => Some(r),
            Node::Folder(_) => None,
        }
    }

    /// A request como está na aba: o rascunho, se houver, ou a salva.
    pub fn current(&self, id: Uuid) -> Option<&Request> {
        self.drafts.get(&id).or_else(|| self.request(id))
    }

    /// Guarda uma edição como rascunho, sem tocar na request salva.
    pub fn edit(&mut self, request: Request) {
        let id = request.id;
        if self.request(id) == Some(&request) {
            self.drafts.remove(&id);
        } else if self.open_tabs.contains(&id) {
            self.drafts.insert(id, request);
        }
    }

    /// Há algo que se perderia ao fechar a aba?
    pub fn unsaved(&self, id: Uuid) -> bool {
        self.drafts.get(&id).is_some_and(|d| self.request(id).is_some() || !d.is_untouched())
    }

    /// Passa o rascunho para a request salva. `false` se não havia o que salvar, ou onde.
    pub fn commit(&mut self, id: Uuid) -> bool {
        if self.request(id).is_none() {
            return false;
        }
        let Some(draft) = self.drafts.remove(&id) else { return false };
        if let Some(slot) = self.request_mut(id) {
            *slot = draft;
        }
        true
    }

    pub fn folder_mut(&mut self, id: Uuid) -> Option<&mut Folder> {
        match self.node_mut(id)? {
            Node::Folder(f) => Some(f),
            Node::Request(_) => None,
        }
    }

    /// Pastas que contêm `id`, da raiz para a mais próxima.
    pub fn ancestors(&self, id: Uuid) -> Vec<&Folder> {
        fn go<'a>(items: &'a [Node], id: Uuid, path: &mut Vec<&'a Folder>) -> bool {
            for n in items {
                if n.id() == id {
                    return true;
                }
                if let Node::Folder(f) = n {
                    path.push(f);
                    if go(&f.items, id, path) {
                        return true;
                    }
                    path.pop();
                }
            }
            false
        }
        let mut path = vec![];
        go(&self.items, id, &mut path);
        path
    }

    /// Insere na pasta `parent`, ou na raiz se ela não existir.
    pub fn insert(&mut self, parent: Option<Uuid>, node: Node) {
        match parent.and_then(|p| self.folder_mut(p)) {
            Some(f) => {
                f.open = true;
                f.items.push(node);
            }
            None => self.items.push(node),
        }
    }

    pub fn remove(&mut self, id: Uuid) -> Option<Node> {
        fn go(items: &mut Vec<Node>, id: Uuid) -> Option<Node> {
            if let Some(i) = items.iter().position(|n| n.id() == id) {
                return Some(items.remove(i));
            }
            items.iter_mut().find_map(|n| match n {
                Node::Folder(f) => go(&mut f.items, id),
                _ => None,
            })
        }
        go(&mut self.items, id)
    }

    fn insert_beside(&mut self, target: Uuid, node: Node, after: bool) {
        fn go(items: &mut Vec<Node>, target: Uuid, node: Node, after: bool) -> Option<Node> {
            if let Some(i) = items.iter().position(|n| n.id() == target) {
                items.insert(i + usize::from(after), node);
                return None;
            }
            let mut pending = Some(node);
            for n in items {
                if let Node::Folder(f) = n {
                    pending = go(&mut f.items, target, pending.take()?, after);
                    pending.as_ref()?;
                }
            }
            pending
        }
        if let Some(orphan) = go(&mut self.items, target, node, after) {
            self.items.push(orphan);
        }
    }

    /// Move um nó. Devolve `false` se o movimento criaria um ciclo.
    pub fn move_node(&mut self, id: Uuid, target: Uuid, pos: DropPos) -> bool {
        if self.node(id).is_none_or(|n| n.contains(target)) || self.node(target).is_none() {
            return false;
        }
        let Some(node) = self.remove(id) else { return false };
        match pos {
            DropPos::Inside => self.insert(Some(target), node),
            DropPos::Before => self.insert_beside(target, node, false),
            DropPos::After => self.insert_beside(target, node, true),
        }
        true
    }

    pub fn duplicate(&mut self, id: Uuid) -> Option<Uuid> {
        let mut copy = self.node(id)?.clone();
        copy.refresh_ids();
        copy.name_mut().push_str(tr!(" (copy)", " (cópia)"));
        let new_id = copy.id();
        self.insert_beside(id, copy, true);
        Some(new_id)
    }

    /// Os arquivos `.proto` que estas requests usam.
    pub fn protos_of(&self, node: &Node) -> Vec<Arc<ProtoSet>> {
        let mut used = vec![];
        node.clone().each_request(&mut |r| used.extend(r.proto.set));
        self.protos.iter().filter(|p| used.contains(&p.id)).cloned().collect()
    }

    pub fn active_environment(&self) -> Option<&Environment> {
        let id = self.active_env?;
        self.environments.iter().find(|e| e.id == id)
    }

    /// Autenticação efetiva, subindo pelas pastas enquanto for "herdar".
    pub fn effective_auth(&self, request: &Request) -> Auth {
        if request.auth.kind != AuthKind::Inherit {
            return request.auth.clone();
        }
        self.ancestors(request.id)
            .iter()
            .rev()
            .find(|f| f.auth.kind != AuthKind::Inherit)
            .map(|f| f.auth.clone())
            .unwrap_or(Auth { kind: AuthKind::None, ..Default::default() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str, items: Vec<Node>) -> Node {
        Node::Folder(Folder { name: name.into(), items, ..Default::default() })
    }
    fn req(name: &str) -> Node {
        Node::Request(Box::new(Request { name: name.into(), ..Default::default() }))
    }

    #[test]
    fn moves_and_refuses_cycles() {
        let (inner, r) = (folder("b", vec![]), req("r"));
        let (b, rid) = (inner.id(), r.id());
        let outer = folder("a", vec![inner]);
        let a = outer.id();
        let mut ws = Workspace { items: vec![outer, r], ..Default::default() };
        assert!(!ws.move_node(a, b, DropPos::Inside));
        assert!(!ws.move_node(a, a, DropPos::After));
        assert!(ws.move_node(rid, b, DropPos::Inside));
        assert_eq!(ws.ancestors(rid).iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert!(ws.move_node(rid, a, DropPos::Before));
        assert_eq!(ws.items[0].id(), rid);
        assert_eq!(ws.items.len(), 2);
    }

    #[test]
    fn moves_into_second_folder_subtree() {
        let (t, r) = (req("t"), req("r"));
        let (tid, rid) = (t.id(), r.id());
        let mut ws = Workspace { items: vec![folder("a", vec![r]), folder("b", vec![t])], ..Default::default() };
        assert!(ws.move_node(rid, tid, DropPos::Before));
        let Node::Folder(b) = &ws.items[1] else { panic!() };
        assert_eq!(b.items.iter().map(Node::id).collect::<Vec<_>>(), [rid, tid]);
    }

    #[test]
    fn auth_is_inherited_from_nearest_folder() {
        let r = req("r");
        let id = r.id();
        let mut inner = Folder { items: vec![r], ..Default::default() };
        inner.auth.kind = AuthKind::Inherit;
        let mut outer = Folder { items: vec![Node::Folder(inner)], ..Default::default() };
        outer.auth = Auth { kind: AuthKind::Bearer, token: "t".into(), ..Default::default() };
        let ws = Workspace { items: vec![Node::Folder(outer)], ..Default::default() };
        assert_eq!(ws.effective_auth(ws.request(id).unwrap()).token, "t");
    }
}
