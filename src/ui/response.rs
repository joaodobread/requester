use super::kit::{self, icon, icon_button};
use super::{Action, page};
use super::call::Call;
use super::highlight::{self, Syntax, format_json};
use super::select::{self, Line, Selection};
use super::theme::{mono, palette};
use super::widgets::{VarEdit, pal};
use crate::answers::Answer;
use crate::browser;
use crate::page::Format;
use crate::engine::{Direction, Event, Head, Job, WsCommand, decode};
use crate::model::{HistoryEntry, Protocol, Request};
use crate::script::{Level, Log, Outcome, Phase, ResponseData, ScriptJob, Session, Status, Test};
use crate::vars::{Problems, Scope};
use egui::{Id, RichText, ScrollArea, Ui, vec2};
use uuid::Uuid;
use std::ops::Range;
use std::sync::mpsc::TryRecvError;
use std::time::{Duration, Instant};

/// Linhas maiores que isso são quebradas na exibição; o conteúdo não muda.
const MAX_LINE: usize = 600;
const MAX_FORMAT: usize = 20 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Body,
    /// De uma chamada gRPC com várias mensagens.
    Messages,
    Headers,
    Sent,
    Tests,
    Console,
}

/// O que aconteceu desde o último quadro.
pub enum Progress {
    Waiting,
    /// A rede terminou.
    Finished,
    Scripted(Phase, Outcome),
}

struct WsLine {
    at: chrono::DateTime<chrono::Local>,
    direction: Direction,
    text: String,
    binary: bool,
}

struct Row {
    /// Número da linha, só no primeiro pedaço dela.
    number: Option<usize>,
    range: Range<usize>,
}

struct View {
    text: String,
    rows: Vec<Row>,
    syntax: Syntax,
    binary: bool,
    can_format: bool,
    page: Option<page::View>,
    picture: Option<egui::TextureHandle>,
    /// Por que o filtro não mostra nada, ou não vale.
    filter_note: Option<String>,
}

#[derive(Default)]
struct Search {
    text: String,
    /// Ocorrências em bytes do texto exibido.
    hits: Vec<Range<usize>>,
    current: usize,
    scroll: bool,
}

/// À espera das respostas de outras requests, citadas com `$response`.
pub struct Waiting {
    pub request: Request,
    pub on: Vec<Uuid>,
    names: String,
}

pub struct ResponseState {
    job: Option<Job>,
    pub waiting: Option<Waiting>,
    /// Quando a pessoa mandou enviar.
    pub asked: Instant,
    script: Option<(Phase, ScriptJob)>,
    pub session: Session,
    /// Como saiu, para o script de depois.
    sent: serde_json::Value,
    logs: Vec<(Phase, Log)>,
    tests: Vec<Test>,
    /// Erro no script de depois: a resposta continua valendo.
    script_error: Option<String>,
    skipped: bool,
    /// Ninguém vai mandar mais mensagens.
    pub alone: bool,
    /// Conversa gRPC em andamento, e se ela ainda aceita mensagens.
    stream: bool,
    sending: bool,
    request: Request,
    call: Option<Call>,
    warning: Option<String>,
    error: Option<String>,
    head: Option<Head>,
    body: Vec<u8>,
    elapsed: Option<Duration>,
    truncated: bool,
    messages: Vec<WsLine>,
    closed: Option<String>,
    started: Instant,
    at: chrono::DateTime<chrono::Local>,
    recorded: bool,
    view: Option<View>,
    raw: bool,
    /// O corpo lido como JSON, para filtrar a cada letra sem ler de novo.
    json: std::sync::OnceLock<Option<serde_json::Value>>,
    tab: Tab,
    search: Search,
    selected: Option<Selection>,
}

pub fn idle(ui: &mut Ui, protocol: Protocol) {
    let text = match protocol {
        Protocol::Http | Protocol::Grpc => trf!("The response shows up here. {} sends.", "A resposta aparece aqui. {} envia.", keys!("Enter")),
        Protocol::WebSocket => trf!("Messages show up here. {} connects.", "As mensagens aparecem aqui. {} conecta.", keys!("Enter")),
    };
    let mark = if protocol == Protocol::WebSocket { icon::PLUGS_CONNECTED } else { icon::PAPER_PLANE_RIGHT };
    kit::empty(ui, mark, "", &text);
}

impl ResponseState {
    pub fn new(request: Request, session: Session) -> Self {
        Self {
            job: None,
            waiting: None,
            asked: Instant::now(),
            script: None,
            session,
            sent: serde_json::Value::Null,
            logs: vec![],
            tests: vec![],
            script_error: None,
            skipped: false,
            alone: false,
            stream: false,
            sending: false,
            request,
            call: None,
            warning: None,
            error: None,
            head: None,
            body: vec![],
            elapsed: None,
            truncated: false,
            messages: vec![],
            closed: None,
            started: Instant::now(),
            at: chrono::Local::now(),
            recorded: true,
            view: None,
            raw: false,
            json: Default::default(),
            tab: Tab::Body,
            search: Search::default(),
            selected: None,
        }
    }

    /// A request saiu. Antes disto ela não entra no histórico.
    pub fn launch(&mut self, job: Job, call: Call, warning: Option<String>, sent: serde_json::Value) {
        self.job = Some(job);
        (self.call, self.warning, self.sent) = (Some(call), warning, sent);
        self.started = Instant::now();
        self.at = chrono::Local::now();
        self.recorded = false;
    }

    pub fn wait(&mut self, request: Request, on: Vec<Uuid>, names: String) {
        self.waiting = Some(Waiting { request, on, names });
    }

    /// O que aconteceu no envio, menos o corpo.
    pub fn report(&self) -> serde_json::Value {
        use serde_json::json;
        let mut out = json!({});
        if let Some(h) = &self.head {
            out["status"] = h.status.into();
            out["reason"] = h.reason.clone().into();
            out["url"] = h.url.clone().into();
        }
        if let Some(e) = self.elapsed {
            out["time_ms"] = (e.as_millis() as u64).into();
        }
        for (k, v) in [("error", &self.error), ("warning", &self.warning), ("script_error", &self.script_error)] {
            if let Some(v) = v {
                out[k] = v.clone().into();
            }
        }
        if self.skipped {
            out["skipped"] = "the pre-request script chose not to send".into();
        }
        if !self.tests.is_empty() {
            out["tests"] = self.tests.iter().map(|t| json!({"name": t.name, "status": format!("{:?}", t.status).to_lowercase(), "error": t.error})).collect();
        }
        if !self.logs.is_empty() {
            out["console"] = self.logs.iter().map(|(_, l)| l.text.clone()).collect();
        }
        out
    }

    pub fn add_tests(&mut self, tests: Vec<Test>) {
        self.tests.extend(tests);
    }

    /// Para uma suíte: o que se sabe desta request depois que tudo terminou.
    pub fn outcome(&self) -> super::suites::Done {
        super::suites::Done {
            status: self.head.as_ref().map(|h| h.status),
            time: self.elapsed,
            tests: self.tests.clone(),
            error: self.error.clone().or_else(|| self.script_error.clone()),
            skipped: self.skipped,
        }
    }

    /// O que chegou até agora de uma resposta que não termina.
    pub fn partial(&self) -> Option<Answer> {
        self.head.as_ref().map(|h| Answer::new(h.status, h.headers.clone(), self.body.clone()))
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn fail(&mut self, error: String) {
        self.error = Some(error);
    }

    pub fn run_script(&mut self, phase: Phase, job: ScriptJob) {
        self.script = Some((phase, job));
        self.started = Instant::now();
    }

    /// Guarda o que o script mostrou. `true` se a request deve seguir.
    pub fn record(&mut self, phase: Phase, outcome: Outcome) -> bool {
        self.logs.extend(outcome.logs.into_iter().map(|l| (phase, l)));
        self.tests.extend(outcome.tests);
        self.skipped = outcome.skip;
        if let Some(e) = outcome.error {
            self.logs.push((phase, Log { level: Level::Error, text: e.clone() }));
            match phase {
                Phase::Pre => {
                    let title = tr!("The pre-request script failed, so nothing was sent", "O script de antes do envio falhou, então nada foi enviado");
                    self.error = Some(format!("{title}\n{e}"));
                }
                Phase::Post => self.script_error = Some(e),
            }
            return false;
        }
        !self.skipped
    }

    pub fn busy(&self) -> bool {
        self.job.is_some() || self.script.is_some() || self.waiting.is_some()
    }

    pub fn request(&self) -> &Request {
        &self.request
    }

    /// Dados para o script de depois, se houve uma resposta completa.
    pub fn response_data(&self) -> Option<(serde_json::Value, ResponseData, &str)> {
        let (head, elapsed) = (self.head.as_ref()?, self.elapsed?);
        let data = ResponseData {
            code: head.status,
            status: head.reason.clone(),
            headers: head.headers.clone(),
            body: self.body.clone(),
            elapsed,
        };
        Some((self.sent.clone(), data, &head.url))
    }

    pub fn poll(&mut self) -> Progress {
        if let Some((phase, outcome)) = self.script.as_ref().and_then(|(phase, job)| Some((*phase, job.poll()?))) {
            self.script = None;
            return Progress::Scripted(phase, outcome);
        }
        let Some(job) = &self.job else { return Progress::Waiting };
        let mut over = false;
        loop {
            match job.events.try_recv() {
                Ok(Event::Head(h)) => {
                    self.head = Some(h);
                    self.view = None;
                }
                Ok(Event::Chunk(c)) => {
                    self.body.extend(c);
                    self.view = None;
                }
                Ok(Event::Done { elapsed, truncated }) => {
                    self.elapsed = Some(elapsed);
                    self.truncated = truncated;
                    self.view = None;
                    over = true;
                }
                Ok(Event::WsMessage { direction, text, binary }) => {
                    self.messages.push(WsLine { at: chrono::Local::now(), direction, text, binary });
                }
                Ok(Event::WsClosed(reason)) => {
                    self.closed = Some(reason);
                    over = true;
                }
                Ok(Event::Opened(sending)) => {
                    (self.stream, self.sending, self.tab) = (true, sending, Tab::Messages);
                }
                Ok(Event::Note(e)) => self.warning = Some(e),
                Ok(Event::Failed(e)) => {
                    self.error = Some(e);
                    over = true;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if !over {
                        self.error = Some(tr!("The request was interrupted by an internal error", "A request foi interrompida por um erro interno").into());
                        over = true;
                    }
                    break;
                }
            }
        }
        if over {
            self.job = None;
            self.sending = false;
            return Progress::Finished;
        }
        Progress::Waiting
    }

    pub fn take_history(&mut self) -> Option<HistoryEntry> {
        if std::mem::replace(&mut self.recorded, true) {
            return None;
        }
        Some(HistoryEntry {
            at: self.at,
            status: self.head.as_ref().map(|h| h.status),
            millis: self.elapsed.unwrap_or_else(|| self.started.elapsed()).as_millis() as u64,
            request: Box::new(self.request.clone()),
        })
    }

    pub fn cancel(&mut self) {
        if self.waiting.take().is_some() {
            self.error = Some(tr!("Cancelled by you", "Cancelada por você").into());
            return;
        }
        if let Some((phase, _)) = self.script.take() {
            let text = tr!("Script cancelled by you", "Script cancelado por você").to_owned();
            match phase {
                Phase::Pre => self.error = Some(text),
                Phase::Post => self.script_error = Some(text),
            }
            return;
        }
        if self.request.protocol == Protocol::WebSocket && self.head.is_some() {
            if let Some(job) = &self.job {
                let _ = job.ws.send(WsCommand::Close);
            }
            return;
        }
        if self.job.take().is_some() {
            self.error = Some(tr!("Cancelled by you", "Cancelada por você").into());
            self.recorded = true;
        }
    }

    /// Manda mais uma mensagem, se há uma conversa aberta.
    pub fn send_message(&mut self, request: &Request, scope: &Scope) {
        let open = self.sending || (self.request.protocol == Protocol::WebSocket && self.head.is_some());
        let stripped = crate::jsonc::strip(&request.body.text);
        let text = if request.protocol == Protocol::Grpc { stripped.as_ref() } else { &request.ws_message };
        if let Some(job) = self.job.as_ref().filter(|_| open && !text.is_empty()) {
            let mut problems = Problems::default();
            let resolved = scope.resolve(text, &mut problems);
            self.warning = (!problems.is_empty()).then(|| problems.message());
            let _ = job.ws.send(WsCommand::Send(resolved));
        }
    }

    fn content_type(&self) -> String {
        self.head
            .iter()
            .flat_map(|h| &h.headers)
            .find(|(k, _)| k == "content-type")
            .map(|(_, v)| v.to_lowercase())
            .unwrap_or_default()
    }

    pub fn download(&self) -> (String, Vec<u8>) {
        let ct = self.content_type();
        let ext = [
            ("json", "json"),
            ("grpc", "json"),
            ("protobuf", "json"),
            ("html", "html"),
            ("xml", "xml"),
            ("csv", "csv"),
            ("pdf", "pdf"),
            ("png", "png"),
            ("jpeg", "jpg"),
            ("gif", "gif"),
            ("webp", "webp"),
            ("zip", "zip"),
            ("text/", "txt"),
        ]
        .iter()
        .find(|(m, _)| ct.contains(m))
        .map_or("bin", |(_, e)| e);
        (trf!("response.{ext}", "resposta.{ext}"), self.body.clone())
    }

    /// Tipo e conteúdo, quando o navegador mostra melhor.
    pub fn for_browser(&self) -> Option<(String, &[u8], &str)> {
        let head = self.head.as_ref()?;
        let mut ct = self.content_type();
        if ct.is_empty() && self.view.as_ref().is_some_and(|v| v.page.as_ref().is_some_and(|p| p.format == Format::Html)) {
            ct = "text/html".into();
        }
        (self.job.is_none() && !self.body.is_empty() && browser::shows(&ct)).then_some((ct, &self.body, &head.url))
    }

    fn build_view(&self, ctx: &egui::Context, filter: &str) -> View {
        let ct = self.content_type();
        let (text, binary) = decode(&self.body, &ct);
        let is_json = !binary
            && (ct.contains("json") || text.trim_start().starts_with(['{', '[']))
            && text.len() <= MAX_FORMAT
            && serde_json::from_str::<serde::de::IgnoredAny>(&text).is_ok();
        let syntax = match () {
            _ if is_json => Syntax::Json,
            _ if ct.contains("xml") || ct.contains("html") => Syntax::Xml,
            _ => Syntax::Plain,
        };
        let mut filter_note = None;
        let filtered = match () {
            _ if !is_json || filter.trim().is_empty() || self.job.is_some() => None,
            _ => match (crate::jsonpath::Path::parse(filter), self.json.get_or_init(|| serde_json::from_str(&text).ok())) {
                (Err(e), _) => {
                    filter_note = Some(e);
                    None
                }
                (Ok(path), Some(json)) => match path.select(json) {
                    Some(v) => {
                        if v.as_array().is_some_and(Vec::is_empty) {
                            filter_note = Some(tr!("Nothing matches this path.", "Nada corresponde a este caminho.").into());
                        }
                        Some(v.to_string())
                    }
                    None => {
                        filter_note = Some(tr!("Nothing at this path.", "Nada neste caminho.").into());
                        Some(String::new())
                    }
                },
                (Ok(_), None) => None,
            },
        };
        let text = filtered.unwrap_or(text);
        let text = if is_json && !self.raw && !text.is_empty() { format_json(&text) } else { text };
        let from = self.head.as_ref().map(|h| h.url.as_str()).unwrap_or_default();
        let format = if binary || is_json || self.job.is_some() { None } else { crate::page::format(&ct, &text) };
        let page = format.map(|f| page::View::new(f, &text, from));
        let picture = if binary { page::texture(ctx, &self.body) } else { None };
        View { rows: split_rows(&text), text, syntax, binary, can_format: is_json, page, picture, filter_note }
    }

    pub fn show(&mut self, ui: &mut Ui, req: &mut Request, scope: &Scope, actions: &mut Vec<Action>) -> bool {
        if self.request.protocol == Protocol::WebSocket {
            return self.show_ws(ui, req, scope);
        }
        let below = self.summary(ui, actions);
        if let Some(w) = &self.warning {
            kit::note(ui, kit::Tone::Warning, w);
        }
        if let Some(e) = &self.error {
            show_error(ui, e);
            if self.head.is_none() && self.messages.is_empty() {
                self.show_console(ui);
                return false;
            }
        }
        if let Some(e) = &self.script_error {
            let text = trf!("Post-response script: {e}", "Script depois da resposta: {e}");
            ui.label(RichText::new(text).small().color(pal(ui).red));
        }
        if self.skipped && self.head.is_none() {
            let text = tr!("The pre-request script chose not to send this request.", "O script de antes do envio decidiu não enviar esta request.");
            ui.label(RichText::new(text).color(pal(ui).muted));
            self.show_console(ui);
            return false;
        }
        if let Some(w) = &self.waiting {
            let text = trf!("Sending {} first, to use the response…", "Enviando {} antes, para usar a resposta…", w.names);
            ui.centered_and_justified(|ui| ui.label(RichText::new(text).color(pal(ui).muted)));
            return false;
        }
        if self.head.is_none() && self.stream {
            kit::line(ui);
            self.show_messages(ui);
            return false;
        }
        if self.head.is_none() {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
            ui.centered_and_justified(|ui| ui.spinner());
            return false;
        }
        kit::line(ui);
        if below {
            ui.horizontal(|ui| self.tools(ui, actions));
        }
        let Some(head) = &self.head else { return false };
        match self.tab {
            Tab::Headers => {
                ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    ui.label(RichText::new(format!("{} · {}", head.version, head.url)).small().color(pal(ui).muted));
                    egui::Grid::new("cabecalhos").num_columns(2).striped(true).spacing(vec2(18.0, 6.0)).show(ui, |ui| {
                        for (k, v) in &head.headers {
                            ui.label(RichText::new(k).monospace().color(pal(ui).blue));
                            ui.add(egui::Label::new(RichText::new(v).monospace()).wrap());
                            ui.end_row();
                        }
                    });
                });
            }
            Tab::Sent => {
                ScrollArea::vertical().id_salt("enviado").auto_shrink([false, false]).show(ui, |ui| {
                    if let Some(call) = &self.call {
                        call.show(ui);
                    }
                    select::follow(ui);
                });
            }
            Tab::Messages => self.show_messages(ui),
            Tab::Tests => self.show_tests(ui),
            Tab::Console => self.show_console(ui),
            Tab::Body => self.show_body(ui, actions),
        }
        false
    }

    fn show_tests(&self, ui: &mut Ui) {
        let p = pal(ui);
        ScrollArea::vertical().id_salt("testes").auto_shrink([false, false]).show(ui, |ui| {
            for t in &self.tests {
                ui.horizontal_top(|ui| {
                    let (mark, color) = match t.status {
                        Status::Passed => (tr!("PASS", "PASSOU"), p.green),
                        Status::Failed => (tr!("FAIL", "FALHOU"), p.red),
                        Status::Skipped => (tr!("SKIP", "PULADO"), p.muted),
                    };
                    ui.add_sized([56.0, 18.0], egui::Label::new(RichText::new(mark).small().strong().color(color)));
                    ui.vertical(|ui| {
                        ui.add(egui::Label::new(&t.name).wrap());
                        if !t.error.is_empty() {
                            ui.add(egui::Label::new(RichText::new(&t.error).monospace().color(p.red)).wrap());
                        }
                    });
                });
            }
        });
    }

    fn show_console(&self, ui: &mut Ui) {
        let p = pal(ui);
        ScrollArea::vertical().id_salt("console").auto_shrink([false, false]).show(ui, |ui| {
            for (phase, log) in &self.logs {
                ui.horizontal_top(|ui| {
                    let origin = match phase {
                        Phase::Pre => tr!("pre", "antes"),
                        Phase::Post => tr!("post", "depois"),
                    };
                    ui.add_sized([44.0, 18.0], egui::Label::new(RichText::new(origin).small().color(p.muted)));
                    let color = match log.level {
                        Level::Log => p.text,
                        Level::Info => p.blue,
                        Level::Warn => p.orange,
                        Level::Error => p.red,
                    };
                    ui.add(egui::Label::new(RichText::new(&log.text).monospace().color(color)).wrap());
                });
            }
            select::follow(ui);
        });
    }

    /// Estado e abas. `true` se os botões não couberam ao lado e vão na linha de baixo.
    fn summary(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) -> bool {
        let p = pal(ui);
        let mut below = false;
        ui.horizontal(|ui| {
            if let Some(h) = &self.head {
                ui.label(RichText::new(format!("{} {}", h.status, h.reason)).strong().color(p.status(h.status)));
                let time = self.elapsed.unwrap_or_else(|| self.started.elapsed());
                let tip = trf!("First response in {}", "Primeira resposta em {}", duration(h.elapsed));
                ui.label(RichText::new(duration(time)).color(p.muted)).on_hover_text(tip);
                ui.label(RichText::new(size(self.body.len())).color(p.muted));
                if self.busy() {
                    ui.spinner();
                    ui.ctx().request_repaint_after(Duration::from_millis(200));
                }
                if self.truncated {
                    ui.label(RichText::new(tr!("Cut at 200 MB", "Cortada em 200 MB")).color(p.orange));
                }
                ui.add_space(8.0);
                ui.spacing_mut().item_spacing.x = 0.0;
                if self.stream {
                    kit::tab_value(ui, &mut self.tab, Tab::Messages, tr!("Messages", "Mensagens"), &kit::count(self.messages.len()));
                }
                kit::tab_value(ui, &mut self.tab, Tab::Body, tr!("Response", "Resposta"), "");
                let headers = if self.request.protocol == Protocol::Grpc { tr!("Metadata", "Metadados") } else { tr!("Headers", "Cabeçalhos") };
                kit::tab_value(ui, &mut self.tab, Tab::Headers, headers, &kit::count(h.headers.len()));
                kit::tab_value(ui, &mut self.tab, Tab::Sent, tr!("Sent", "Enviado"), "").on_hover_text(tr!("What went out, with the variables resolved", "O que saiu, com as variáveis resolvidas"));
                if !self.tests.is_empty() {
                    let total = self.tests.iter().filter(|t| t.status != Status::Skipped).count();
                    let passed = self.tests.iter().filter(|t| t.status == Status::Passed).count();
                    let color = if passed == total { p.green } else { p.red };
                    if kit::tab_in(ui, self.tab == Tab::Tests, tr!("Tests", "Testes"), &format!("{passed}/{total}"), color).clicked() {
                        self.tab = Tab::Tests;
                    }
                }
                if !self.logs.is_empty() {
                    kit::tab_value(ui, &mut self.tab, Tab::Console, "Console", &kit::count(self.logs.len()));
                }
            } else if self.script.is_some() {
                let time = duration(self.started.elapsed());
                ui.label(RichText::new(trf!("Running the script… {time}", "Rodando o script… {time}")).color(p.muted));
            } else if self.job.is_some() && self.stream {
                ui.ctx().request_repaint_after(Duration::from_millis(200));
                ui.label(RichText::new(tr!("Open", "Aberta")).strong().color(p.green));
                ui.label(RichText::new(duration(self.started.elapsed())).color(p.muted));
                ui.label(RichText::new(trf!("{} messages", "{} mensagens", self.messages.len())).color(p.muted));
            } else if self.job.is_some() {
                ui.label(RichText::new(trf!("Sending… {}", "Enviando… {}", duration(self.started.elapsed()))).color(p.muted));
            } else {
                ui.label(RichText::new(tr!("Not sent", "Não enviada")).strong().color(p.red));
            }
            let room = ui.available_width();
            let id = Id::new("largura dos botões da resposta");
            let needed = ui.data(|d| d.get_temp::<f32>(id)).unwrap_or(0.0);
            below = self.head.is_some() && needed > room;
            if !below {
                self.tools(ui, actions);
            }
        });
        below
    }

    /// Os botões à direita. Guarda a largura que ocuparam, para `summary` saber se cabem.
    fn tools(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let width = ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            self.tool_buttons(ui, actions);
            ui.min_rect().width()
        });
        let id = Id::new("largura dos botões da resposta");
        if ui.data(|d| d.get_temp::<f32>(id)) != Some(width.inner) {
            ui.data_mut(|d| d.insert_temp(id, width.inner));
            ui.ctx().request_discard("botões da resposta");
        }
    }

    fn tool_buttons(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        ui.spacing_mut().item_spacing.x = 4.0;
        if self.sending {
            if kit::primary(ui, tr!("Send message", "Enviar mensagem")).on_hover_text(keys!("Enter")).clicked() {
                actions.push(Action::Send(self.request.id));
            }
            let tip = tr!("Tell the server there are no more messages", "Avisar ao servidor que não há mais mensagens");
            if ui.button(tr!("Finish", "Encerrar")).on_hover_text(tip).clicked()
                && let Some(job) = &self.job
            {
                self.sending = false;
                let _ = job.ws.send(WsCommand::Close);
            }
        }
        if self.head.is_none() {
            return;
        }
        if self.tab == Tab::Console {
            if icon_button(ui, icon::COPY, tr!("Copy", "Copiar")).clicked() {
                let text: Vec<_> = self.logs.iter().map(|(_, l)| l.text.as_str()).collect();
                ui.ctx().copy_text(text.join("\n"));
                actions.push(Action::Toast(tr!("Console copied", "Console copiado").into()));
            }
            return;
        }
        if self.tab == Tab::Sent {
            if let Some(call) = &self.call
                && icon_button(ui, icon::TERMINAL_WINDOW, if self.request.protocol == Protocol::Grpc { tr!("Copy as grpcurl", "Copiar como grpcurl") } else { tr!("Copy as cURL", "Copiar como cURL") }).clicked()
            {
                ui.ctx().copy_text(call.curl.clone());
                actions.push(Action::Toast(tr!("Command copied", "Comando copiado").into()));
            }
            return;
        }
        if self.tab != Tab::Body || self.body.is_empty() {
            return;
        }
        if icon_button(ui, icon::DOWNLOAD_SIMPLE, tr!("Save to a file", "Salvar em um arquivo")).clicked() {
            actions.push(Action::SaveBody(self.request.id));
        }
        if self.job.is_none()
            && self.request.protocol != Protocol::WebSocket
            && icon_button(ui, icon::BOOKMARK_SIMPLE, tr!("Keep as example in the documentation, without tokens and passwords", "Guardar como exemplo na documentação, sem tokens nem senhas")).clicked()
        {
            actions.push(Action::KeepExamples(vec![self.request.id]));
        }
        if self.for_browser().is_some() && icon_button(ui, icon::BROWSER, tr!("Open in the browser", "Abrir no navegador")).clicked() {
            actions.push(Action::OpenBody(self.request.id));
        }
        if let Some(v) = self.view.as_ref().filter(|v| !v.binary) {
            if icon_button(ui, icon::COPY, tr!("Copy", "Copiar")).clicked() {
                ui.ctx().copy_text(v.text.clone());
                actions.push(Action::Toast(tr!("Response copied", "Resposta copiada").into()));
            }
            if v.page.is_some() {
                let on = previewing(ui, self.request.id);
                let tip = tr!("Show as a page instead of the original text", "Mostrar como página em vez do texto original");
                if kit::toggle(ui, on, tr!("Preview", "Prévia")).on_hover_text(tip).clicked() {
                    ui.data_mut(|d| d.insert_temp(preview_id(self.request.id), !on));
                }
            }
            if v.can_format && kit::toggle(ui, self.raw, tr!("Raw", "Bruto")).clicked() {
                self.raw = !self.raw;
                self.selected = None;
                self.view = None;
            }
        }
    }

    fn show_body(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let p = pal(ui);
        // Remontar o texto a cada pedaço só compensa em fluxos de eventos, que não terminam.
        if self.job.is_some() && !self.content_type().starts_with("text/event-stream") {
            ui.label(RichText::new(tr!("Receiving…", "Recebendo…")).color(p.muted));
            return;
        }
        if self.view.is_none() {
            let filter = ui.data(|d| d.get_temp::<String>(filter_id(self.request.id))).unwrap_or_default();
            self.view = Some(self.build_view(ui.ctx(), &filter));
            self.find();
        }
        let Some(view) = &self.view else { return };
        if self.body.is_empty() {
            let text = if self.job.is_some() { tr!("Waiting for data…", "Aguardando dados…") } else { tr!("Response without a body.", "Resposta sem corpo.") };
            ui.label(RichText::new(text).color(p.muted));
            return;
        }
        if let (true, Some(t)) = (view.binary, &view.picture) {
            let [w, h] = t.size();
            kit::help(ui, &format!("{w} × {h} · {}", size(self.body.len())));
            ScrollArea::vertical().id_salt(("imagem", self.request.id)).auto_shrink([false, false]).show(ui, |ui| {
                let width = ui.available_width();
                page::picture(ui, t, width);
            });
            return;
        }
        if view.binary {
            ui.label(RichText::new(trf!("Binary content ({}).", "Conteúdo binário ({}).", size(self.body.len()))).color(p.muted));
            if ui.button(tr!("Save to file…", "Salvar em arquivo…")).clicked() {
                actions.push(Action::SaveBody(self.request.id));
            }
            return;
        }

        if previewing(ui, self.request.id)
            && let Some(page) = self.view.as_mut().and_then(|v| v.page.as_mut())
        {
            page.show(ui, Id::new(("previa", self.request.id)));
            return;
        }

        let search_id = Id::new(("busca", self.request.id));
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::F)) {
            ui.memory_mut(|m| m.request_focus(search_id));
        }
        let mut research = false;
        let json = self.view.as_ref().is_some_and(|v| v.can_format);
        let mut filter = ui.data(|d| d.get_temp::<String>(filter_id(self.request.id))).unwrap_or_default();
        let mut refilter = false;
        let s = &mut self.search;
        ui.horizontal(|ui| {
            if json {
                let tip = tr!("Filter: $.items[*].id", "Filtrar: $.itens[*].id");
                let field = kit::field(ui, &mut filter, tip).font(egui::TextStyle::Monospace);
                let label = tr!("Filter the JSON by path", "Filtrar o JSON por caminho");
                let r = kit::search_icon(ui, field, icon::FUNNEL, label, 260.0);
                let help = tr!(
                    "$.items[*].id  every id of the list\n$..id  every id, at any depth\n$.items[0:3]  the first three\n$.items[?(@.price > 10)]  only those that pass the test\n$.items[?(@.email)]  only those that have the field",
                    "$.itens[*].id  todo id da lista\n$..id  todo id, em qualquer nível\n$.itens[0:3]  os três primeiros\n$.itens[?(@.preco > 10)]  só os que passam no teste\n$.itens[?(@.email)]  só os que têm o campo"
                );
                refilter = r.on_hover_text(RichText::new(help).monospace()).changed();
            }
            let field = kit::field(ui, &mut s.text, &trf!("Find ({})", "Buscar ({})", keys!("F"))).id(search_id);
            let r = kit::search_with(ui, field, tr!("Find in response", "Buscar na resposta"), 260.0);
            research = r.changed();
            let mut step = 0isize;
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                step = if ui.input(|i| i.modifiers.shift) { -1 } else { 1 };
                r.request_focus();
            }
            if !s.hits.is_empty() {
                ui.label(RichText::new(trf!("{} of {}", "{} de {}", s.current + 1, s.hits.len())).color(p.muted));
                if icon_button(ui, icon::CARET_UP, tr!("Previous", "Anterior")).clicked() {
                    step = -1;
                }
                if icon_button(ui, icon::CARET_DOWN, tr!("Next", "Próximo")).clicked() {
                    step = 1;
                }
                if step != 0 {
                    s.current = (s.current as isize + step).rem_euclid(s.hits.len() as isize) as usize;
                    s.scroll = true;
                }
            } else if !s.text.is_empty() {
                ui.label(RichText::new(tr!("Nothing found", "Nada encontrado")).color(p.muted));
            }
        });
        if refilter {
            ui.data_mut(|d| d.insert_temp(filter_id(self.request.id), filter));
            self.view = None;
            self.selected = None;
            return;
        }
        if let Some(note) = self.view.as_ref().and_then(|v| v.filter_note.as_ref()) {
            kit::help(ui, note);
        }
        if research {
            self.find();
            self.search.scroll = true;
        }

        let Some(view) = &self.view else { return };
        let font = mono(13.0);
        let height = ui.fonts_mut(|f| f.row_height(&font));
        let digits = view.rows.iter().rev().find_map(|r| r.number).unwrap_or(1).to_string().len();
        let mut area = ScrollArea::both().id_salt(("corpo", self.request.id)).auto_shrink([false, false]);
        if std::mem::take(&mut self.search.scroll)
            && let Some(hit) = self.search.hits.get(self.search.current)
        {
            let row = view.rows.partition_point(|r| r.range.end <= hit.start);
            area = area.vertical_scroll_offset((row as f32 * height - ui.available_height() * 0.4).max(0.0));
        }
        // A rolagem virtual supõe linhas exatamente desta altura.
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.spacing_mut().interact_size.y = 0.0;
        let current = self.search.hits.get(self.search.current);
        let mut selected = self.selected;
        area.show_rows(ui, height, view.rows.len(), |ui, range| {
            let mut lines = vec![];
            for row in &view.rows[range] {
                ui.horizontal(|ui| {
                    let number = row.number.map(|n| n.to_string()).unwrap_or_default();
                    let gutter = RichText::new(format!("{number:>digits$}")).font(font.clone()).color(p.muted.gamma_multiply(0.6));
                    ui.add(egui::Label::new(gutter).selectable(false));
                    let first = self.search.hits.partition_point(|h| h.end <= row.range.start);
                    let marks: Vec<_> = self.search.hits[first..]
                        .iter()
                        .take_while(|h| h.start < row.range.end)
                        .map(|h| {
                            h.start.max(row.range.start) - row.range.start..h.end.min(row.range.end) - row.range.start
                        })
                        .collect();
                    let line = &view.text[row.range.clone()];
                    let job = highlight::line(line, view.syntax, &marks, font.clone(), palette(ui.visuals().dark_mode));
                    let galley = ui.fonts_mut(|f| f.layout_job(job));
                    let behind = ui.painter().add(egui::Shape::Noop);
                    let r = ui.add(egui::Label::new(galley.clone()).selectable(false).extend());
                    let line = Line { range: row.range.clone(), pos: r.rect.min, galley };
                    if let Some(rect) = selected.and_then(|s| line.highlight(&view.text, s, height)) {
                        ui.painter().set(behind, egui::Shape::rect_filled(rect, 0.0, select::color(ui)));
                    }
                    lines.push(line);
                    if current.is_some_and(|h| row.range.contains(&h.start)) {
                        let y = r.rect.bottom();
                        ui.painter().hline(r.rect.x_range(), y, egui::Stroke::new(1.0_f32, p.accent));
                    }
                });
            }
            select::interact(ui, Id::new(("selecao", self.request.id)), &view.text, &lines, height, &mut selected);
        });
        self.selected = selected;
    }

    fn find(&mut self) {
        let s = &mut self.search;
        s.hits.clear();
        let Some(view) = &self.view else { return };
        // Só ASCII ignora maiúsculas: assim as posições em bytes não mudam.
        let needle = s.text.to_ascii_lowercase();
        if !needle.is_empty() && !view.binary {
            let hay = view.text.to_ascii_lowercase();
            s.hits = hay.match_indices(&needle).take(50_000).map(|(i, m)| i..i + m.len()).collect();
        }
        s.current = s.current.min(s.hits.len().saturating_sub(1));
    }

    fn show_ws(&mut self, ui: &mut Ui, req: &mut Request, scope: &Scope) -> bool {
        let p = pal(ui);
        let open = self.job.is_some() && self.head.is_some();
        let mut changed = false;
        ui.horizontal(|ui| {
            let (text, color) = match (&self.job, &self.head) {
                (Some(_), Some(_)) => (tr!("Connected", "Conectado"), p.green),
                (Some(_), None) => (tr!("Connecting…", "Conectando…"), p.orange),
                _ if self.script.is_some() => (tr!("Running the script…", "Rodando o script…"), p.orange),
                _ => (tr!("Disconnected", "Desconectado"), p.muted),
            };
            ui.label(RichText::new(text).strong().color(color));
            if let Some(c) = &self.closed {
                ui.label(RichText::new(c).color(p.muted));
            }
            if !self.messages.is_empty() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(tr!("Clear", "Limpar")).clicked() {
                        self.messages.clear();
                    }
                });
            }
        });
        if let Some(w) = &self.warning {
            kit::note(ui, kit::Tone::Warning, w);
        }
        if let Some(e) = &self.error {
            show_error(ui, e);
        }
        // O script roda antes da conexão: só interessa enquanto não há mensagens.
        if self.messages.is_empty() && !self.logs.is_empty() && !open {
            self.show_console(ui);
            return false;
        }
        if open {
            egui::TopBottomPanel::bottom("mensagem").show_separator_line(false).frame(egui::Frame::new()).show_inside(ui, |ui| {
                ui.horizontal(|ui| {
                    let width = ui.available_width() - 120.0;
                    changed |= VarEdit::code(&mut req.ws_message, scope, Id::new(("ws", req.id)), Syntax::Json, 2)
                        .label(tr!("Message", "Mensagem"))
                        .width(width)
                        .show(ui)
                        .changed();
                    if kit::primary(ui, tr!("Send", "Enviar")).on_hover_text(keys!("Enter")).clicked() {
                        self.send_message(req, scope);
                    }
                });
            });
        }
        self.show_messages(ui);
        changed
    }
}

impl ResponseState {
    fn show_messages(&self, ui: &mut Ui) {
        const SHOWN: usize = 500;
        let p = pal(ui);
        ScrollArea::vertical().auto_shrink([false, false]).stick_to_bottom(true).show(ui, |ui| {
            // Só as últimas: uma conversa pode ter dezenas de milhares.
            let hidden = self.messages.len().saturating_sub(SHOWN);
            if hidden > 0 {
                kit::help(ui, &trf!("{hidden} earlier messages are not shown", "{hidden} mensagens anteriores não aparecem"));
            }
            for m in &self.messages[hidden..] {
                ui.horizontal_top(|ui| {
                    ui.label(RichText::new(m.at.format("%H:%M:%S%.3f").to_string()).small().color(p.muted));
                    let (arrow, color) = match m.direction {
                        Direction::Sent => (icon::ARROW_UP, p.orange),
                        Direction::Received => (icon::ARROW_DOWN, p.green),
                    };
                    ui.label(RichText::new(arrow).color(color));
                    if m.binary {
                        ui.label(RichText::new("base64").small().color(p.muted));
                    }
                    ui.add(egui::Label::new(RichText::new(&m.text).monospace()).wrap());
                });
            }
            select::follow(ui);
        });
    }
}

/// Por request, para continuar valendo ao enviar de novo.
fn filter_id(request: Uuid) -> Id {
    Id::new(("filtro do json", request))
}

fn preview_id(request: Uuid) -> Id {
    Id::new(("ver como página", request))
}

/// Por request, para continuar valendo ao enviar de novo.
fn previewing(ui: &Ui, request: Uuid) -> bool {
    ui.data(|d| d.get_temp(preview_id(request))).unwrap_or(false)
}

fn show_error(ui: &mut Ui, error: &str) {
    let p = pal(ui);
    let (title, detail) = error.split_once('\n').unwrap_or((error, ""));
    kit::note(ui, kit::Tone::Error, title);
    if !detail.is_empty() {
        ui.label(RichText::new(detail).small().color(p.muted));
    }
}

fn split_rows(text: &str) -> Vec<Row> {
    let mut rows = vec![];
    let mut start = 0;
    for (i, line) in text.split('\n').enumerate() {
        let end = start + line.len();
        let shown = end - usize::from(line.ends_with('\r'));
        let mut at = start;
        let mut number = Some(i + 1);
        loop {
            let mut stop = (at + MAX_LINE).min(shown);
            while !text.is_char_boundary(stop) {
                stop += 1;
            }
            rows.push(Row { number: number.take(), range: at..stop });
            at = stop;
            if at >= shown {
                break;
            }
        }
        start = end + 1;
    }
    rows
}

fn size(n: usize) -> String {
    match n {
        0..1024 => format!("{n} B"),
        1024..1_048_576 => format!("{:.1} KB", n as f64 / 1024.0),
        _ => format!("{:.1} MB", n as f64 / 1_048_576.0),
    }
}

pub fn duration(d: Duration) -> String {
    if d.as_millis() < 1000 { format!("{} ms", d.as_millis()) } else { format!("{:.2} s", d.as_secs_f64()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_cover_everything() {
        let long = "é".repeat(1000);
        let text = format!("a\r\n\n{long}\nfim");
        let rows = split_rows(&text);
        let joined: String = rows.iter().map(|r| &text[r.range.clone()]).collect();
        assert_eq!(joined, format!("a{long}fim"));
        assert_eq!(rows.iter().filter_map(|r| r.number).collect::<Vec<_>>(), [1, 2, 3, 4]);
        assert_eq!(split_rows("").len(), 1);
    }

    #[test]
    fn decoding() {
        assert_eq!(decode(b"caf\xe9", "text/plain; charset=iso-8859-1").0, "café");
        assert!(decode(&[0x89, b'P', 0xff, 0], "image/png").1);
        assert!(!decode(&"é".as_bytes()[..1], "").1);
    }
}
