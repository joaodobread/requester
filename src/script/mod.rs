//! Scripts de antes e depois do envio, em JavaScript (QuickJS), com a API `pm` do Postman.
//!
//! Cada execução roda em uma thread própria, sem acesso a arquivos nem ao
//! sistema. O resultado volta como dados (`Outcome`); quem chama decide o que gravar.

use crate::engine::{Fetched, Fetcher, decode};
use crate::i18n::{Lang, lang};
use crate::interop::postman::request_from_json;
use crate::model::{Auth, AuthKind, KeyValue, Protocol, Request, Workspace};
use crate::prepare::{Payload, prepare_with};
use crate::vars::{Problems, Scope};
use rquickjs::context::EvalOptions;
use rquickjs::prelude::Func;
use rquickjs::{CatchResultExt, Context, Ctx, Exception, Function, Object, Runtime, Value};
use serde::Deserialize;
use serde_json::{Map, json};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};
use uuid::Uuid;

/// Tempo seguido de processamento. Esperas de rede e timers não contam.
const CPU_LIMIT: Duration = Duration::from_secs(10);
const MEMORY_LIMIT: usize = 1024 * 1024 * 1024;
const LOG_LIMIT: usize = 5_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Pre,
    Post,
}

#[derive(Clone, Debug)]
pub struct Source {
    /// Pasta ou request de onde veio.
    pub origin: String,
    pub code: String,
}

/// Scripts que valem para a request, da pasta de fora para a própria request.
pub fn sources(ws: &Workspace, request: &Request, phase: Phase) -> Vec<Source> {
    if !ws.settings.run_scripts || (phase == Phase::Post && request.protocol == Protocol::WebSocket) {
        return vec![];
    }
    let folders = ws.ancestors(request.id).into_iter().map(|f| (&f.name, &f.scripts));
    folders
        .chain([(&request.name, &request.scripts)])
        .map(|(name, s)| (name, if phase == Phase::Pre { &s.pre } else { &s.post }))
        .filter(|(_, code)| !code.trim().is_empty())
        .map(|(name, code)| Source { origin: name.clone(), code: code.clone() })
        .collect()
}

type Vars = Map<String, serde_json::Value>;

fn values(list: &[KeyValue]) -> Vars {
    list.iter()
        .filter(|v| v.enabled && !v.key.trim().is_empty())
        .map(|v| (v.key.trim().to_owned(), v.value.clone().into()))
        .collect()
}

/// Variáveis de um envio: onde gravar e o que só vale enquanto ele dura.
#[derive(Clone, Debug, Default)]
pub struct Session {
    environment: Option<Uuid>,
    /// Pasta mais externa: faz o papel da coleção do Postman.
    collection: Option<Uuid>,
    locals: Vars,
    /// Gravações sem destino, por não haver ambiente ativo ou pasta.
    loose_environment: Vec<KeyValue>,
    loose_collection: Vec<KeyValue>,
}

impl Session {
    pub fn new(ws: &Workspace, request: Uuid) -> Self {
        Self {
            environment: ws.active_environment().map(|e| e.id),
            collection: ws.ancestors(request).first().map(|f| f.id),
            ..Default::default()
        }
    }

    pub fn environment(&self) -> Option<Uuid> {
        self.environment
    }

    /// O escopo normal da request mais o que os scripts definiram.
    pub fn scope(&self, ws: &Workspace, request: Uuid) -> Scope {
        let mut scope = Scope::for_node(ws, Some(request));
        scope.add("script", &self.loose_collection);
        scope.add("script", &self.loose_environment);
        let locals: Vec<_> = self.locals.iter().map(|(k, v)| KeyValue::new(k, crate::interop::text(v))).collect();
        scope.add("script", &locals);
        scope
    }

    /// Aplica o que os scripts gravaram. `true` se algo do workspace mudou.
    pub fn apply(&mut self, ws: &mut Workspace, outcome: &mut Outcome) -> bool {
        let mut changed = false;
        let mut lost = false;
        for op in std::mem::take(&mut outcome.ops) {
            let saved = match op.scope {
                Target::Global => Some(&mut ws.globals),
                Target::Env => {
                    let id = self.environment;
                    ws.environments.iter_mut().find(|e| Some(e.id) == id).map(|e| &mut e.variables)
                }
                Target::Collection => {
                    self.collection.and_then(|id| ws.folder_mut(id)).map(|f| &mut f.variables)
                }
            };
            match saved {
                Some(list) => changed |= op.run(list),
                None => {
                    lost |= op.scope == Target::Env && op.value.is_some();
                    let env = op.scope == Target::Env;
                    op.run(if env { &mut self.loose_environment } else { &mut self.loose_collection });
                }
            }
        }
        if lost {
            let text = tr!(
                "No active environment: the variables set with pm.environment only last for this request",
                "Nenhum ambiente ativo: as variáveis de pm.environment só valem para esta request"
            );
            outcome.logs.push(Log { level: Level::Warn, text: text.into() });
        }
        self.locals = std::mem::take(&mut outcome.locals);
        changed
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Target {
    Env,
    Global,
    Collection,
}

/// `[escopo, chave, valor]`. Sem chave: apaga tudo. Sem valor: apaga a chave.
#[derive(Clone, Debug, Deserialize)]
#[serde(from = "(Target, Option<String>, Option<String>)")]
struct Op {
    scope: Target,
    key: Option<String>,
    value: Option<String>,
}

impl From<(Target, Option<String>, Option<String>)> for Op {
    fn from((scope, key, value): (Target, Option<String>, Option<String>)) -> Self {
        Self { scope, key, value }
    }
}

impl Op {
    fn run(self, list: &mut Vec<KeyValue>) -> bool {
        let before = list.len();
        match (self.key, self.value) {
            (None, _) => list.clear(),
            (Some(key), None) => list.retain(|v| !v.enabled || v.key.trim() != key),
            // Com nomes repetidos vale a última linha habilitada.
            (Some(key), Some(value)) => match list.iter_mut().rfind(|v| v.enabled && v.key.trim() == key) {
                Some(v) if v.value == value => return false,
                Some(v) => {
                    v.value = value;
                    return true;
                }
                None => list.push(KeyValue::new(key, value)),
            },
        }
        list.len() != before
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Log,
    Info,
    Warn,
    Error,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Log {
    pub level: Level,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Passed,
    Failed,
    Skipped,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Test {
    pub name: String,
    pub status: Status,
    pub error: String,
}

#[derive(Debug, Default)]
pub struct Outcome {
    pub logs: Vec<Log>,
    pub tests: Vec<Test>,
    /// O script parou por um erro.
    pub error: Option<String>,
    /// `pm.execution.skipRequest()`.
    pub skip: bool,
    /// Request alterada pelo script, sem id nem nome.
    pub request: Option<Request>,
    ops: Vec<Op>,
    locals: Vars,
}

pub struct ResponseData {
    pub code: u16,
    pub status: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub elapsed: Duration,
}

impl From<Fetched> for ResponseData {
    fn from(f: Fetched) -> Self {
        Self { code: f.head.status, status: f.head.reason, headers: f.head.headers, body: f.body, elapsed: f.elapsed }
    }
}

impl ResponseData {
    /// Cookies que esta resposta definiu.
    pub fn cookies(&self) -> BTreeMap<String, String> {
        let lines = self.headers.iter().filter(|(k, _)| k.eq_ignore_ascii_case("set-cookie"));
        let pairs = lines.filter_map(|(_, v)| v.split(';').next()?.split_once('='));
        pairs.map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned())).collect()
    }

    fn parts(&self) -> (serde_json::Value, String) {
        let ct = self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("content-type"));
        let (text, binary) = decode(&self.body, &ct.map(|(_, v)| v.to_lowercase()).unwrap_or_default());
        let text = if binary { String::from_utf8_lossy(&self.body).into_owned() } else { text };
        let meta = json!({
            "code": self.code, "status": self.status, "headers": self.headers,
            "time": self.elapsed.as_millis() as u64, "size": self.body.len(),
        });
        (meta, text)
    }
}

pub struct Input {
    pub phase: Phase,
    pub sources: Vec<Source>,
    /// Formato do Postman: como foi escrita (antes) ou como saiu (depois).
    pub request: serde_json::Value,
    pub response: Option<ResponseData>,
    pub cookies: BTreeMap<String, String>,
    vars: serde_json::Value,
    bare: bool,
    /// Arquivos que a request original já enviava.
    files: Vec<String>,
}

fn files(r: &Request) -> Vec<String> {
    let parts = r.body.multipart.iter().filter(|p| p.is_file).map(|p| p.value.clone());
    parts.chain((!r.body.file.is_empty()).then(|| r.body.file.clone())).collect()
}

impl Input {
    pub fn new(ws: &Workspace, session: &Session, request: &Request, phase: Phase, sources: Vec<Source>) -> Self {
        let environment = session.environment.and_then(|id| ws.environments.iter().find(|e| e.id == id));
        let folders = ws.ancestors(request.id);
        let (collection, inner) = match folders.split_first() {
            Some((root, inner)) => (values(&root.variables), inner),
            None => (values(&session.loose_collection), &[][..]),
        };
        let folder: Vars = inner.iter().flat_map(|f| values(&f.variables)).collect();
        let vars = json!({
            "pt": lang() == Lang::Pt,
            "phase": if phase == Phase::Pre { "pre" } else { "post" },
            "name": request.name, "id": request.id,
            "environment": values(environment.map_or(&session.loose_environment, |e| &e.variables)),
            "environmentName": environment.map(|e| &e.name),
            "folder": folder, "collection": collection,
            "globals": values(&ws.globals), "locals": session.locals,
        });
        Self {
            phase,
            sources,
            request: crate::interop::postman::request_to_json(request),
            response: None,
            cookies: BTreeMap::new(),
            vars,
            bare: ws.settings.bare_generators,
            files: files(request),
        }
    }
}

/// Script em execução. Descartar cancela.
pub struct ScriptJob {
    outcome: Receiver<Outcome>,
    cancel: Arc<AtomicBool>,
}

impl Drop for ScriptJob {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl ScriptJob {
    pub fn start(input: Input, fetcher: Fetcher, notify: Arc<dyn Fn() + Send + Sync>) -> Self {
        let (tx, outcome) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let thread = std::thread::Builder::new().name("script".into()).stack_size(8 * 1024 * 1024);
        let spawned = thread.spawn(move || {
            let _ = tx.send(run(input, fetcher, flag));
            notify();
        });
        if let Err(e) = spawned {
            // O canal fechado é relatado em `poll`.
            eprintln!("script: {e}");
        }
        Self { outcome, cancel }
    }

    pub fn poll(&self) -> Option<Outcome> {
        match self.outcome.try_recv() {
            Ok(o) => Some(o),
            Err(std::sync::mpsc::TryRecvError::Empty) => None,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Some(Outcome {
                error: Some(tr!("The script was interrupted by an internal error", "O script foi interrompido por um erro interno").into()),
                ..Default::default()
            }),
        }
    }
}

type Reply = (u32, Result<ResponseData, String>);

/// O que as funções nativas compartilham com o laço de eventos.
struct Host {
    logs: RefCell<Vec<Log>>,
    tests: RefCell<Vec<(String, Option<(Status, String)>)>>,
    timers: RefCell<Vec<(Instant, u32)>>,
    /// Promessas rejeitadas que ninguém tratou.
    rejections: RefCell<BTreeMap<u32, String>>,
    requests: RefCell<HashMap<u32, tokio::task::AbortHandle>>,
    replies: Sender<Reply>,
    fetcher: Fetcher,
    bare: bool,
    cancel: Arc<AtomicBool>,
    deadline: Cell<Instant>,
    stopped: Cell<bool>,
}

impl Host {
    fn log(&self, level: Level, text: String) {
        let mut logs = self.logs.borrow_mut();
        match logs.len() {
            LOG_LIMIT => logs.push(Log {
                level: Level::Warn,
                text: tr!("Too many messages: the rest was left out", "Mensagens demais: o resto foi omitido").into(),
            }),
            n if n > LOG_LIMIT => {}
            _ => logs.push(Log { level, text }),
        }
    }

    fn scope(&self, vars: &str) -> Scope {
        let map: BTreeMap<String, String> = serde_json::from_str(vars).unwrap_or_default();
        let mut scope = Scope { bare: self.bare, ..Default::default() };
        scope.add("script", &map.into_iter().map(|(k, v)| KeyValue::new(k, v)).collect::<Vec<_>>());
        scope
    }

    fn send(&self, id: u32, request: &str, vars: &str) -> Result<(), String> {
        let mut request = request_from_json(serde_json::from_str(request).map_err(|e| e.to_string())?)?;
        if request.auth.kind == AuthKind::Inherit {
            request.auth = Auth { kind: AuthKind::None, ..Default::default() };
        }
        // Uma coleção importada não deve conseguir ler arquivos sem que se perceba.
        if !files(&request).is_empty() {
            return Err(tr!("Scripts cannot send files", "Scripts não podem enviar arquivos").into());
        }
        let prepared = prepare_with(&self.scope(vars), &request, &request.auth)?;
        debug_assert!(!matches!(prepared.payload, Payload::File(_)));
        if prepared.protocol != Protocol::Http {
            return Err(tr!("pm.sendRequest only sends HTTP requests", "pm.sendRequest só envia requests HTTP").into());
        }
        let replies = self.replies.clone();
        let task = self.fetcher.fetch(prepared, move |r| {
            let _ = replies.send((id, r.map(ResponseData::from)));
        });
        self.requests.borrow_mut().insert(id, task);
        Ok(())
    }

    /// O motor chama isto o tempo todo; `true` interrompe o script.
    fn interrupt(&self) -> bool {
        let stop = self.cancel.load(Ordering::Relaxed) || Instant::now() > self.deadline.get();
        if stop {
            self.stopped.set(true);
        }
        stop
    }

    fn rearm(&self) {
        self.deadline.set(Instant::now() + CPU_LIMIT);
    }
}

fn run(input: Input, fetcher: Fetcher, cancel: Arc<AtomicBool>) -> Outcome {
    let (replies, inbox) = channel();
    let host = Rc::new(Host {
        logs: RefCell::default(),
        tests: RefCell::default(),
        timers: RefCell::default(),
        rejections: RefCell::default(),
        requests: RefCell::default(),
        replies,
        fetcher,
        bare: input.bare,
        cancel,
        deadline: Cell::new(Instant::now() + CPU_LIMIT),
        stopped: Cell::new(false),
    });
    let mut out = Outcome::default();
    match execute(&input, &host, &inbox, &mut out) {
        Ok(()) => {}
        Err(e) => out.error = Some(e),
    }
    for task in host.requests.borrow().values() {
        task.abort();
    }
    out.logs = host.logs.take();
    out.tests = host
        .tests
        .take()
        .into_iter()
        .map(|(name, end)| {
            let (status, error) = end.unwrap_or_else(|| {
                (Status::Failed, tr!("The test never finished", "O teste não terminou").to_owned())
            });
            Test { name, status, error }
        })
        .collect();
    out
}

#[derive(Deserialize)]
struct Finish {
    ops: Vec<Op>,
    locals: Vars,
    request: Option<serde_json::Value>,
    skip: bool,
}

fn execute(input: &Input, host: &Rc<Host>, inbox: &Receiver<Reply>, out: &mut Outcome) -> Result<(), String> {
    let plain = |e: rquickjs::Error| e.to_string();
    let runtime = Runtime::new().map_err(plain)?;
    runtime.set_memory_limit(MEMORY_LIMIT);
    runtime.set_max_stack_size(2 * 1024 * 1024);
    let h = host.clone();
    runtime.set_interrupt_handler(Some(Box::new(move || h.interrupt())));
    track_rejections(&runtime, host);
    let context = Context::full(&runtime).map_err(plain)?;

    let (meta, body) = input.response.as_ref().map(ResponseData::parts).unwrap_or_default();
    let mut data = input.vars.clone();
    data["request"] = input.request.clone();
    data["response"] = meta;
    data["cookies"] = json!(input.cookies);

    context.with(|ctx| {
        let fail = |e: rquickjs::CaughtError| e.to_string();
        let mut options = EvalOptions::default();
        options.filename = Some("requester".into());
        let build: Function =
            ctx.eval_with_options(include_str!("prelude.js"), options).catch(&ctx).map_err(fail)?;
        let native = native(&ctx, host).catch(&ctx).map_err(fail)?;
        let api: Object = build.call((native, data.to_string(), body)).catch(&ctx).map_err(fail)?;
        let explain: Function = api.get("explain").map_err(plain)?;

        let mut result = Ok(());
        for source in &input.sources {
            result = run_one(&ctx, &api, &explain, host, inbox, &source.code)
                .map_err(|e| format!("{}: {e}", source.origin));
            let skipped: Function = api.get("skipped").map_err(plain)?;
            if result.is_err() || skipped.call(()).unwrap_or(false) {
                break;
            }
        }
        // O que foi definido antes de um erro continua valendo, como no Postman.
        host.rearm();
        host.stopped.set(false);
        let finish: Function = api.get("finish").map_err(plain)?;
        let text: String = finish.call(()).catch(&ctx).map_err(|e| result.clone().err().unwrap_or(e.to_string()))?;
        let end: Finish = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        (out.ops, out.locals, out.skip) = (end.ops, end.locals, end.skip);
        if let Some(v) = end.request {
            let request = request_from_json(v)?;
            if files(&request).iter().any(|f| !input.files.contains(f)) {
                return Err(tr!("Scripts cannot choose files to send", "Scripts não podem escolher arquivos para enviar").into());
            }
            out.request = Some(request);
        }
        result
    })
}

/// Roda um script até ele e tudo que iniciou (testes, timers, requests) terminar.
fn run_one<'js>(
    ctx: &Ctx<'js>,
    api: &Object<'js>,
    explain: &Function<'js>,
    host: &Rc<Host>,
    inbox: &Receiver<Reply>,
    code: &str,
) -> Result<(), String> {
    let plain = |e: rquickjs::Error| e.to_string();
    let describe = |e: rquickjs::Error| {
        if host.stopped.get() {
            return stop_message(host);
        }
        if !e.is_exception() {
            return e.to_string();
        }
        explain.call::<_, String>((ctx.catch(),)).unwrap_or_else(|_| e.to_string())
    };
    host.rearm();
    let mut options = EvalOptions::default();
    options.strict = false; // scripts do Postman costumam criar variáveis sem declarar
    options.filename = Some("script".into());
    // Na mesma linha, para os números de linha dos erros baterem com o editor.
    let wrapped = format!("(async function () {{{code}\n}})");
    let function: Function = ctx.eval_with_options(wrapped, options).map_err(describe)?;

    // `None` enquanto roda; depois, o erro ou `Some(None)`.
    let settled: Rc<RefCell<Option<Option<String>>>> = Rc::default();
    let slot = settled.clone();
    let on_settled = Function::new(ctx.clone(), move |error: Option<String>| {
        *slot.borrow_mut() = Some(error);
    });
    let start: Function = api.get("start").map_err(plain)?;
    start.call::<_, ()>((function, on_settled.map_err(plain)?)).map_err(describe)?;

    loop {
        let drained = ctx.drain_jobs();
        if host.stopped.get() {
            return Err(stop_message(host));
        }
        if let Err(e) = drained {
            return Err(e.to_string());
        }
        if let Some(Some(error)) = &*settled.borrow() {
            return Err(error.clone());
        }
        if let Some((_, error)) = host.rejections.borrow_mut().pop_first()
            && !error.is_empty()
        {
            return Err(error);
        }

        // Nada a executar: espera o próximo timer ou resposta.
        let next = host.timers.borrow().iter().min().copied();
        if next.is_none() && host.requests.borrow().is_empty() {
            break;
        }
        let tick = Duration::from_millis(50); // para perceber o cancelamento
        let wait = next.map_or(tick, |(at, _)| at.saturating_duration_since(Instant::now()).min(tick));
        let reply = inbox.recv_timeout(wait);
        if host.cancel.load(Ordering::Relaxed) {
            return Err(stop_message(host));
        }
        host.rearm();
        match reply {
            Ok((id, result)) => {
                host.requests.borrow_mut().remove(&id);
                let settle: Function = api.get("settle").map_err(plain)?;
                let called = match result {
                    Ok(r) => {
                        let (meta, text) = r.parts();
                        settle.call::<_, ()>((id, rquickjs::Null, meta.to_string(), text))
                    }
                    Err(e) => settle.call::<_, ()>((id, e.replace('\n', ": "))),
                };
                called.map_err(describe)?;
            }
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                if let Some(timer) = next.filter(|(at, _)| *at <= Instant::now()) {
                    host.timers.borrow_mut().retain(|t| *t != timer);
                    let fire: Function = api.get("fire").map_err(plain)?;
                    fire.call::<_, ()>((timer.1,)).map_err(describe)?;
                }
            }
        }
    }
    if settled.borrow().is_none() {
        let text = tr!(
            "The script is waiting for a promise that never resolves",
            "O script ficou esperando uma promessa que nunca se resolve"
        );
        host.log(Level::Warn, text.into());
    }
    Ok(())
}

fn stop_message(host: &Host) -> String {
    if host.cancel.load(Ordering::Relaxed) {
        return tr!("Cancelled by you", "Cancelada por você").into();
    }
    let s = CPU_LIMIT.as_secs();
    trf!("Stopped: the script ran for {s} s without pausing", "Interrompido: o script rodou {s} s sem pausa")
}

fn track_rejections(runtime: &Runtime, host: &Rc<Host>) {
    let host = host.clone();
    let count = Cell::new(0u32);
    runtime.set_host_promise_rejection_tracker(Some(Box::new(move |_ctx, promise, reason, handled| {
        const MARK: &str = "__rejection";
        let Some(promise) = promise.as_object() else { return };
        if handled {
            if let Ok(Some(id)) = promise.get::<_, Option<u32>>(MARK) {
                host.rejections.borrow_mut().remove(&id);
            }
            return;
        }
        count.set(count.get() + 1);
        let _ = promise.set(MARK, count.get());
        host.rejections.borrow_mut().insert(count.get(), describe_reason(&reason));
    })));
}

/// `erro` de uma promessa sem `catch`. Vazio quando é só o `skipRequest`.
fn describe_reason(reason: &Value) -> String {
    if let Some(text) = reason.as_string().and_then(|s| s.to_string().ok()) {
        return text;
    }
    let Some(object) = reason.as_object() else { return format!("{reason:?}") };
    let field = |k: &str| object.get::<_, Option<String>>(k).ok().flatten().unwrap_or_default();
    let (name, message) = (field("name"), field("message"));
    let line = field("stack").split("script:").nth(1).map(|s| s.chars().take_while(char::is_ascii_digit).collect::<String>());
    match line.filter(|l| !l.is_empty()) {
        _ if name.is_empty() && message.is_empty() => String::new(),
        Some(l) => format!("{name}: {message} ({} {l})", tr!("line", "linha")),
        None => format!("{name}: {message}"),
    }
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    let digits: Option<Vec<u8>> = text.chars().map(|c| c.to_digit(16).map(|d| d as u8)).collect();
    digits.filter(|d| d.len() % 2 == 0).map(|d| d.chunks(2).map(|p| p[0] << 4 | p[1]).collect())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn digest(name: &str, data: &[u8]) -> Option<String> {
    use sha2::Digest;
    Some(match name {
        "MD5" => hex(&md5::Md5::digest(data)),
        "SHA1" => hex(&sha1::Sha1::digest(data)),
        "SHA256" => hex(&sha2::Sha256::digest(data)),
        "SHA384" => hex(&sha2::Sha384::digest(data)),
        "SHA512" => hex(&sha2::Sha512::digest(data)),
        _ => return None,
    })
}

fn hmac(name: &str, key: &[u8], data: &[u8]) -> Option<String> {
    use hmac::{Hmac, KeyInit, Mac};
    macro_rules! mac {
        ($hash:ty) => {{
            let mut m = Hmac::<$hash>::new_from_slice(key).ok()?;
            m.update(data);
            hex(&m.finalize().into_bytes())
        }};
    }
    Some(match name {
        "MD5" => mac!(md5::Md5),
        "SHA1" => mac!(sha1::Sha1),
        "SHA256" => mac!(sha2::Sha256),
        "SHA384" => mac!(sha2::Sha384),
        "SHA512" => mac!(sha2::Sha512),
        _ => return None,
    })
}

/// As únicas portas de saída do JavaScript.
fn native<'js>(ctx: &Ctx<'js>, host: &Rc<Host>) -> rquickjs::Result<Object<'js>> {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;

    let o = Object::new(ctx.clone())?;
    let h = host.clone();
    o.set(
        "log",
        Func::from(move |level: String, text: String| {
            let level = match level.as_str() {
                "info" => Level::Info,
                "warn" => Level::Warn,
                "error" => Level::Error,
                _ => Level::Log,
            };
            h.log(level, text);
        }),
    )?;
    let h = host.clone();
    o.set("clearLog", Func::from(move || h.logs.borrow_mut().clear()))?;
    let h = host.clone();
    o.set(
        "testStart",
        Func::from(move |name: String| {
            let mut tests = h.tests.borrow_mut();
            tests.push((name, None));
            tests.len() - 1
        }),
    )?;
    let h = host.clone();
    o.set(
        "testEnd",
        Func::from(move |id: usize, status: String, error: String| {
            let status = match status.as_str() {
                "passed" => Status::Passed,
                "skipped" => Status::Skipped,
                _ => Status::Failed,
            };
            if let Some(t) = h.tests.borrow_mut().get_mut(id) {
                t.1 = Some((status, error));
            }
        }),
    )?;
    let h = host.clone();
    o.set(
        "send",
        Func::from(move |id: u32, request: String, vars: String| h.send(id, &request, &vars).err()),
    )?;
    let h = host.clone();
    o.set(
        "timer",
        Func::from(move |id: u32, ms: f64| {
            let at = Instant::now() + Duration::from_millis(ms.clamp(0.0, 86_400_000.0) as u64);
            h.timers.borrow_mut().push((at, id));
        }),
    )?;
    let h = host.clone();
    o.set("cancelTimer", Func::from(move |id: u32| h.timers.borrow_mut().retain(|t| t.1 != id)))?;
    let h = host.clone();
    o.set(
        "resolve",
        Func::from(move |text: String, vars: String| h.scope(&vars).resolve(&text, &mut Problems::default())),
    )?;

    fn bytes(ctx: &Ctx, text: &str) -> rquickjs::Result<Vec<u8>> {
        unhex(text).ok_or_else(|| Exception::throw_type(ctx, "invalid hexadecimal"))
    }
    fn known(ctx: &Ctx, value: Option<String>) -> rquickjs::Result<String> {
        value.ok_or_else(|| Exception::throw_type(ctx, "unknown algorithm"))
    }
    o.set(
        "hash",
        Func::from(|ctx: Ctx<'js>, name: String, data: String| known(&ctx, digest(&name, &bytes(&ctx, &data)?))),
    )?;
    o.set(
        "hmac",
        Func::from(|ctx: Ctx<'js>, name: String, key: String, data: String| {
            known(&ctx, hmac(&name, &bytes(&ctx, &key)?, &bytes(&ctx, &data)?))
        }),
    )?;
    o.set("utf8ToHex", Func::from(|text: String| hex(text.as_bytes())))?;
    o.set(
        "hexToUtf8",
        Func::from(|ctx: Ctx<'js>, data: String| {
            String::from_utf8(bytes(&ctx, &data)?).map_err(|_| Exception::throw_message(&ctx, "Malformed UTF-8 data"))
        }),
    )?;
    o.set("hexToBase64", Func::from(|ctx: Ctx<'js>, data: String| bytes(&ctx, &data).map(|b| STANDARD.encode(b))))?;
    o.set(
        "base64ToHex",
        Func::from(|ctx: Ctx<'js>, text: String| {
            let clean: String = text.chars().filter(|c| !c.is_whitespace() && *c != '=').collect();
            let lenient = base64::engine::general_purpose::STANDARD_NO_PAD;
            lenient.decode(clean).map(|b| hex(&b)).map_err(|_| Exception::throw_message(&ctx, "invalid base64"))
        }),
    )?;
    Ok(o)
}
