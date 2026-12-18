//! Interface. Cada painel devolve `Action`s, aplicadas depois de desenhar o quadro.

mod call;
mod cookies;
mod create;
mod dialogs;
mod docs;
mod graphql;
mod page;
mod proto;
mod highlight;
mod kit;
pub mod llm;
mod palette;
mod request;
mod response;
mod select;
mod sidebar;
mod suites;
mod sync;
mod theme;
mod widgets;

use crate::mcp::lock;
use call::Call;
pub use llm::Carry;
use crate::curl;
use crate::engine::Engine;
use crate::i18n::set_lang;
use crate::graphql::Schema;
use crate::interop::{self, Bundle, insomnia, postman};
use crate::model::*;
use crate::answers::Answer;
use crate::proto::{ProtoSet, files};
use crate::update;
use crate::prepare::{Payload, Prepared, needs, prepare, prepare_with};
use crate::script::{self, Input, Outcome, Phase, ScriptJob, Session};
use crate::storage::{Storage, write_private};
use crate::vars::Scope;
use dialogs::Dialog;
use egui::{Align, Key, KeyboardShortcut, Layout, Modifiers, RichText, Ui, vec2};
use response::{Progress, ResponseState};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};
use uuid::Uuid;
use kit::{icon, icon_button};
use widgets::{pal, split_button};

const SAVE_DELAY: Duration = Duration::from_millis(700);

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum NewKind {
    Http,
    GraphQl,
    WebSocket,
    Grpc,
}

/// Nome de uma request gRPC antes de escolher o método.
pub(crate) fn grpc_name() -> &'static str {
    tr!("New gRPC request", "Nova request gRPC")
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum PickTarget {
    Body(Uuid),
    Part(Uuid, usize),
}

#[derive(Clone, Debug)]
pub(crate) enum Action {
    New(Option<Uuid>, NewKind),
    /// Aba nova, fora da árvore até ser salva.
    NewTab,
    Save(Uuid),
    /// Coloca uma aba nova na árvore. Com `close`, fecha a aba e segue para as outras.
    SaveAs { id: Uuid, name: String, parent: Option<Uuid>, close: Option<Vec<Uuid>> },
    Discard(Uuid),
    /// Com nome, já sai pronta; sem, abre para digitar.
    NewFolder(Option<Uuid>, Option<String>),
    /// Abre o modal “Novo”, para criar dentro da pasta.
    AskNew(Option<Uuid>),
    Palette,
    Create(Option<Uuid>, Box<Request>),
    /// Aba nova, ainda fora da árvore.
    OpenDraft { request: Box<Request>, warnings: Vec<String>, send: bool },
    NewEnvironment,
    SetEnvironment(Option<Uuid>),
    ToggleTheme,
    ToggleSplit,
    Open(Uuid),
    /// Pergunta antes se houver algo não salvo.
    Close(Vec<Uuid>),
    CloseWithoutSaving(Vec<Uuid>),
    SaveAndClose(Vec<Uuid>),
    Toggle(Uuid),
    Rename(Uuid, String),
    Duplicate(Uuid),
    AskDelete(Uuid),
    Delete(Uuid),
    Move(Uuid, Uuid, DropPos),
    FolderSettings(Uuid),
    CopyCurl(Uuid),
    Send(Uuid),
    Cancel(Uuid),
    ImportFile,
    AskImportUrl,
    ImportUrl(String),
    ImportCurl,
    AddImported(Box<Request>, Vec<String>),
    ReplaceFromCurl(Uuid, String),
    ExportBundle(Option<Uuid>),
    ExportPostman(Option<Uuid>),
    ExportInsomnia(Option<Uuid>),
    OpenDocs(Option<Uuid>),
    ExportDocs { html: bool },
    /// Guarda a última resposta de cada uma como exemplo.
    KeepExamples(Vec<Uuid>),
    RemoveExample(Uuid, String),
    ExportEnvironment(Uuid),
    PickFile(PickTarget),
    SaveBody(Uuid),
    /// A resposta, no navegador.
    OpenBody(Uuid),
    Environments,
    Variables,
    Settings,
    ClearCookies,
    Cookies,
    /// Domínio, caminho e nome; e o valor novo.
    SetCookie((String, String, String), String),
    DeleteCookie((String, String, String)),
    CheckUpdate,
    ShowUpdate,
    SkipUpdate(String),
    AskSync,
    SyncNow(crate::sync::Choices),
    SyncForget,
    ClearHistory,
    Restore(usize),
    Toast(String),
    NewSuite,
    OpenSuite(Uuid),
    DeleteSuite(Uuid),
    /// Guarda como suíte os testes de uma pasta.
    SuiteFrom(Uuid),
    RunTests(Uuid),
    StopTests,
    /// Gera de novo os valores da prévia.
    RefreshPreview,
    LoadSchema(Uuid),
    /// Pergunta ao servidor gRPC o que ele oferece.
    LoadMethods(Uuid),
    /// Com uma request, ela passa a usar os arquivos.
    PickProtos { folder: bool, request: Option<Uuid> },
    Protos,
    DeleteProto(Uuid),
}

enum FileEvent {
    Import(Result<String, String>),
    /// Baixado de um endereço.
    Downloaded(Result<interop::Imported, String>),
    Written(PathBuf, Result<(), String>),
    Picked(PickTarget, PathBuf),
    /// Schema de um endereço, do servidor ou guardado.
    Schema(String, Result<Schema, String>),
    Methods(String, Result<(), String>),
    /// `true`: a pessoa pediu, então a resposta aparece mesmo sem novidade.
    Update(bool, Result<Option<String>, String>),
    Protos(Option<Uuid>, Result<(ProtoSet, Option<String>), String>),
}

struct Toast {
    text: String,
    error: bool,
    until: Instant,
}

struct Preview {
    key: (Request, Auth, HashMap<String, (String, String)>, Option<Instant>),
    call: Result<Call, String>,
    problem: Option<String>,
}

pub struct App {
    pub ws: Workspace,
    storage: Storage,
    engine: Engine,
    responses: HashMap<Uuid, ResponseState>,
    dialog: Dialog,
    toasts: Vec<Toast>,
    dirty_since: Option<Instant>,
    sidebar: sidebar::State,
    request_tab: request::Tab,
    files: (Sender<FileEvent>, Receiver<FileEvent>),
    applied_theme: Option<bool>,
    /// Última aba trazida para a parte visível da barra.
    revealed_tab: Option<Uuid>,
    /// Sugestão de pasta ao salvar uma aba nova.
    last_folder: Option<Uuid>,
    sync: sync::State,
    /// Algo mudou aqui sem poder ser gravado.
    lost_edits: bool,
    run: Option<suites::Run>,
    preview: Option<Preview>,
    graphql: graphql::State,
    proto: proto::State,
    shelf: crate::browser::Shelf,
    /// Última versão publicada, e quando se perguntou por ela.
    pub latest: Option<String>,
    update_asked: Option<Instant>,
}

impl App {
    pub fn new(dir: &Path) -> std::io::Result<Self> {
        let storage = Storage::open(dir)?;
        let loaded = storage.load()?;
        let mut app = Self {
            ws: loaded.workspace.unwrap_or_default(),
            storage,
            engine: Engine::new()?,
            responses: HashMap::new(),
            dialog: Dialog::None,
            toasts: vec![],
            dirty_since: None,
            sidebar: Default::default(),
            request_tab: request::Tab::Params,
            files: channel(),
            applied_theme: None,
            revealed_tab: None,
            last_folder: None,
            sync: Default::default(),
            lost_edits: false,
            run: None,
            preview: None,
            graphql: Default::default(),
            proto: Default::default(),
            shelf: Default::default(),
            latest: None,
            update_asked: None,
        };
        app.ws.servers.keep_in(dir.join("schemas"));
        set_lang(app.ws.settings.language);
        if let Some(notice) = loaded.notice {
            app.toast(notice, true);
        }
        if !app.storage.writable() {
            app.toast(tr!("Requester is already open in another window: nothing you change here will be saved", "O Requester já está aberto em outra janela: nada do que você mudar aqui será salvo"), true);
        }
        let ws = &mut app.ws;
        let tabs = std::mem::take(&mut ws.open_tabs);
        ws.open_tabs = tabs.into_iter().filter(|id| ws.current(*id).is_some()).collect();
        let open = &ws.open_tabs;
        ws.drafts.retain(|id, _| open.contains(id));
        ws.active_tab = ws.active_tab.filter(|id| ws.open_tabs.contains(id)).or(ws.open_tabs.first().copied());
        Ok(app)
    }

    /// Quem abriu sem poder gravar assume os dados quando o outro os solta, se nada foi
    /// editado aqui enquanto isso.
    fn take_over(&mut self, ctx: &egui::Context, dir: &Path) {
        if self.storage.writable() || self.lost_edits {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(500));
        let free = Storage::open(dir).is_ok_and(|s| s.writable());
        if let (true, Ok(app)) = (free, Self::new(dir))
            && app.writable()
        {
            *self = app;
            self.toast(tr!("Your data is available again: changes will be saved", "Seus dados estão disponíveis de novo: as mudanças serão salvas"), false);
        }
    }

    fn toast(&mut self, text: impl Into<String>, error: bool) {
        let until = Instant::now() + Duration::from_secs(if error { 9 } else { 4 });
        self.toasts.push(Toast { text: text.into(), error, until });
    }

    fn touch(&mut self) {
        self.lost_edits |= !self.storage.writable();
        self.dirty_since.get_or_insert_with(Instant::now);
        self.sync.changed();
    }

    pub fn save_now(&mut self) {
        if self.dirty_since.take().is_some()
            && let Err(e) = self.storage.save(&self.ws)
        {
            self.toast(trf!("Could not save: {e}", "Não foi possível salvar: {e}"), true);
        }
    }

    pub fn ui(&mut self, ctx: &egui::Context) {
        if self.applied_theme != Some(self.ws.settings.dark) {
            theme::apply(ctx, self.ws.settings.dark);
            self.applied_theme = Some(self.ws.settings.dark);
        }
        set_lang(self.ws.settings.language);
        let mut actions = vec![];
        self.poll(ctx);
        self.poll_sync(ctx);
        self.shortcuts(ctx, &mut actions);

        let p = theme::palette(self.ws.settings.dark);
        let bar = egui::Frame::new().fill(p.panel).inner_margin(egui::Margin::symmetric(12, 8));
        egui::TopBottomPanel::top("barra").frame(bar).show(ctx, |ui| self.top_bar(ui, &mut actions));
        let side = egui::Frame::new().fill(p.panel).inner_margin(egui::Margin::same(8));
        egui::SidePanel::left("lateral").frame(side).default_width(270.0).width_range(200.0..=520.0).show(ctx, |ui| {
            if sidebar::show(ui, &mut self.ws, &mut self.sidebar, &mut actions) {
                self.touch();
            }
        });
        let center = egui::Frame::new().fill(p.bg);
        egui::CentralPanel::default().frame(center).show(ctx, |ui| self.center(ui, &mut actions));

        let now = palette::Now { sending: self.ws.active_tab.and_then(|id| self.responses.get(&id)).is_some_and(ResponseState::busy), folder: self.current_folder() };
        if let Dialog::Cookies(view) = &mut self.dialog {
            view.list = self.engine.jar().list();
        }
        if dialogs::show(ctx, &mut self.dialog, &mut self.ws, &self.sync, self.run.as_ref(), &now, &mut actions) {
            self.touch();
        }
        self.show_toasts(ctx);
        self.drop_files(ctx);
        for a in actions {
            self.apply(ctx, a);
        }

        if let Some(since) = self.dirty_since {
            match SAVE_DELAY.checked_sub(since.elapsed()) {
                Some(left) => ctx.request_repaint_after(left),
                None => self.save_now(),
            }
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let progress: Vec<_> = self.responses.iter_mut().map(|(id, state)| (*id, state.poll())).collect();
        for (id, progress) in progress {
            match progress {
                Progress::Waiting => {}
                Progress::Finished => {
                    if let Some(entry) = self.responses.get_mut(&id).and_then(ResponseState::take_history) {
                        self.ws.history.insert(0, entry);
                        self.ws.history.truncate(HISTORY_LIMIT);
                        self.touch();
                    }
                    if let Some((env, answer)) = self.responses.get(&id).and_then(|s| Some((s.session.environment(), s.response_data()?.1))) {
                        self.ws.answers.insert((id, env), Arc::new(Answer::new(answer.code, answer.headers, answer.body)));
                    }
                    self.run_checks(id);
                    self.start_post_script(ctx, id);
                }
                Progress::Scripted(phase, outcome) => self.script_done(ctx, id, phase, outcome),
            }
        }
        self.resume_waiting(ctx);
        self.advance_run(ctx);
        while let Ok(event) = self.files.1.try_recv() {
            let event = match event {
                FileEvent::Import(text) => FileEvent::Downloaded(text.and_then(|t| interop::import(&t))),
                other => other,
            };
            match event {
                FileEvent::Import(_) => {}
                FileEvent::Schema(address, result) => self.graphql.loaded(address, result),
                FileEvent::Methods(address, result) => self.proto.loaded(address, result),
                FileEvent::Update(asked, result) => self.told_version(asked, result),
                FileEvent::Protos(request, Ok((set, warning))) => self.add_protos(request, set, warning),
                FileEvent::Protos(_, Err(e)) => self.toast(trf!("Could not import the .proto files: {e}", "Não foi possível importar os arquivos .proto: {e}"), true),
                FileEvent::Downloaded(result) => match result {
                    Ok(imported) => {
                        self.toast(imported.summary(), false);
                        for w in imported.warnings.clone() {
                            self.toast(w, true);
                        }
                        imported.merge_into(&mut self.ws, None);
                        self.touch();
                    }
                    Err(e) => self.toast(trf!("Could not import: {e}", "Não foi possível importar: {e}"), true),
                },
                FileEvent::Written(path, Ok(())) => self.toast(trf!("Saved to {}", "Salvo em {}", path.display()), false),
                FileEvent::Written(path, Err(e)) => {
                    self.toast(trf!("Could not write {}: {e}", "Não foi possível gravar {}: {e}", path.display()), true);
                }
                FileEvent::Picked(target, path) => {
                    let path = path.to_string_lossy().into_owned();
                    match target {
                        PickTarget::Body(id) => {
                            if let Some(mut r) = self.ws.current(id).cloned() {
                                r.body.file = path;
                                self.ws.edit(r);
                            }
                        }
                        PickTarget::Part(id, i) => {
                            if let Some(mut r) = self.ws.current(id).cloned()
                                && let Some(part) = r.body.multipart.get_mut(i)
                            {
                                part.value = path;
                                self.ws.edit(r);
                            }
                        }
                    }
                    self.touch();
                }
            }
            ctx.request_repaint();
        }
    }

    fn shortcuts(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        if !matches!(self.dialog, Dialog::None) {
            return;
        }
        let hit = |key| ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, key)));
        if hit(Key::P) {
            actions.push(Action::Palette);
        }
        if hit(Key::N) {
            actions.push(Action::AskNew(self.current_folder()));
        }
        if hit(Key::T) {
            actions.push(Action::NewTab);
        }
        if hit(Key::I) {
            actions.push(Action::ImportCurl);
        }
        if hit(Key::E) {
            actions.push(Action::Environments);
        }
        if let Some(id) = self.ws.active_tab {
            if hit(Key::Enter) {
                actions.push(Action::Send(id));
            }
            if hit(Key::S) {
                actions.push(Action::Save(id));
            }
            if hit(Key::W) {
                actions.push(Action::Close(vec![id]));
            }
        }
    }

    /// Pasta da aba ativa: é onde uma nova request faz mais sentido.
    fn current_folder(&self) -> Option<Uuid> {
        self.ws.ancestors(self.ws.active_tab?).last().map(|f| f.id)
    }

    fn top_bar(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let p = pal(ui);
        ui.horizontal(|ui| {
            kit::logo(ui, 26.0);
            ui.add_space(4.0);
            ui.menu_button(tr!("Import", "Importar"), |ui| {
                if ui.button(tr!("File…", "Arquivo…")).on_hover_text(tr!("Swagger/OpenAPI, Postman v2.x, Insomnia v4/v5 or Requester", "Swagger/OpenAPI, Postman v2.x, Insomnia v4/v5 ou Requester")).clicked() {
                    actions.push(Action::ImportFile);
                }
                if ui.button(tr!("Swagger/OpenAPI from a URL…", "Swagger/OpenAPI de uma URL…")).clicked() {
                    actions.push(Action::AskImportUrl);
                }
                if ui.add(egui::Button::new(tr!("cURL command…", "Comando cURL…")).shortcut_text(keys!("I"))).clicked() {
                    actions.push(Action::ImportCurl);
                }
            });
            ui.menu_button(tr!("Export", "Exportar"), |ui| {
                if ui.button(tr!("Everything, Requester format…", "Tudo, formato Requester…")).clicked() {
                    actions.push(Action::ExportBundle(None));
                }
                if ui.button(tr!("Requests, Postman format…", "Requests, formato Postman…")).clicked() {
                    actions.push(Action::ExportPostman(None));
                }
                if ui.button(tr!("Requests and environments, Insomnia format…", "Requests e ambientes, formato Insomnia…")).clicked() {
                    actions.push(Action::ExportInsomnia(None));
                }
                let env = self.ws.active_environment().map(|e| e.id);
                if ui.add_enabled(env.is_some(), egui::Button::new(tr!("Active environment, Postman format…", "Ambiente ativo, formato Postman…"))).clicked() {
                    actions.extend(env.map(Action::ExportEnvironment));
                }
                ui.separator();
                ui.label(RichText::new(tr!("The files include saved tokens and passwords.", "Os arquivos incluem tokens e senhas salvos.")).small().color(p.muted));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if icon_button(ui, icon::GEAR, tr!("Settings", "Configurações")).clicked() {
                    actions.push(Action::Settings);
                }
                let (mark, tip) = if self.ws.settings.dark { (icon::SUN, tr!("Light theme", "Tema claro")) } else { (icon::MOON, tr!("Dark theme", "Tema escuro")) };
                if icon_button(ui, mark, tip).clicked() {
                    actions.push(Action::ToggleTheme);
                }
                if sync::button(ui, &self.ws, &self.sync) {
                    actions.push(Action::AskSync);
                }
                if icon_button(ui, icon::BOOK_OPEN, tr!("Documentation", "Documentação")).on_hover_text(tr!("Made from the requests and their responses", "Feita a partir das requests e das respostas")).clicked() {
                    actions.push(Action::OpenDocs(None));
                }
                if icon_button(ui, icon::MAGIC_WAND, tr!("Value generators", "Geradores de valores")).on_hover_text(tr!("Dynamic values, such as $uuid and $futureDate", "Valores dinâmicos, como $uuid e $futureDate")).clicked() {
                    actions.push(Action::Variables);
                }
                ui.add_space(6.0);
                if icon_button(ui, icon::BRACKETS_CURLY, tr!("Environments and variables", "Ambientes e variáveis")).on_hover_text(keys!("E")).clicked() {
                    actions.push(Action::Environments);
                }
                let current = self.ws.active_environment().map_or(tr!("No environment", "Sem ambiente").to_owned(), |e| e.name.clone());
                let before = self.ws.active_env;
                kit::combo("ambiente", current, 150.0).show_ui(ui, |ui| {
                    if kit::choice(ui, before.is_none(), tr!("No environment", "Sem ambiente")).clicked() {
                        self.ws.active_env = None;
                    }
                    for e in &self.ws.environments {
                        if kit::choice(ui, before == Some(e.id), &e.name).clicked() {
                            self.ws.active_env = Some(e.id);
                        }
                    }
                });
                ui.add_space(8.0);
                if let Some(v) = self.latest.as_ref().filter(|v| **v != self.ws.settings.skipped_version) {
                    let tip = trf!("Version {v} is available", "A versão {v} está disponível");
                    if kit::action_in(ui, icon::DOWNLOAD_SIMPLE, tr!("Update", "Atualizar"), p.accent).on_hover_text(tip).clicked() {
                        actions.push(Action::ShowUpdate);
                    }
                    ui.add_space(8.0);
                }
                // O resto da barra é a porta de entrada da busca.
                let left = ui.available_width();
                let size = vec2((left - 8.0).clamp(60.0, 460.0), kit::CONTROL);
                ui.add_space((left - size.x) / 2.0);
                let (rect, r) = ui.allocate_exact_size(size, egui::Sense::click());
                let text = tr!("Search or run a command", "Buscar ou rodar um comando");
                r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, text));
                let border = if r.hovered() || r.has_focus() { p.muted } else { p.border };
                ui.painter().rect(rect, 6.0, p.field, egui::Stroke::new(1.0_f32, border), egui::StrokeKind::Inside);
                let keys = ui.painter().text(rect.right_center() - vec2(10.0, 0.0), egui::Align2::RIGHT_CENTER, keys!("P"), egui::FontId::proportional(12.0), p.muted);
                ui.painter().text(rect.left_center() + vec2(15.0, 0.0), egui::Align2::CENTER_CENTER, icon::MAGNIFYING_GLASS, egui::FontId::proportional(14.0), p.muted);
                kit::cut_text(ui, rect.left_center() + vec2(28.0, 0.0), keys.left() - 8.0, text, 14.0, p.muted);
                if r.clicked() {
                    actions.push(Action::Palette);
                }
                if before != self.ws.active_env {
                    self.touch();
                }
            });
        });
    }

    fn center(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        if !self.ws.open_tabs.is_empty() {
            self.tabs(ui, actions);
        }
        let active = self.ws.active_tab.and_then(|id| self.ws.current(id)).cloned();
        let Some(mut req) = active else {
            self.empty(ui, actions);
            return;
        };
        let id = req.id;
        let scope = Scope::for_node(&self.ws, Some(id));
        let busy = self.responses.get(&id).is_some_and(ResponseState::busy);
        let inherited = request::inherited(&self.ws, &req);
        let mut changed = false;

        let frame = egui::Frame::new().inner_margin(egui::Margin::same(12));
        let total = ui.available_size();
        let state = self.responses.get_mut(&id);
        let response = |ui: &mut Ui| {
            // Sem isto o painel encolheria para caber em respostas curtas.
            ui.set_min_size(ui.available_size());
            match state {
                Some(state) => changed |= state.show(ui, &mut req, &scope, actions),
                None => response::idle(ui, req.protocol),
            }
        };
        let panel = frame.fill(pal(ui).panel);
        if self.ws.settings.side_by_side {
            egui::SidePanel::right("resposta-ao-lado")
                .resizable(true)
                .default_width(total.x * 0.45)
                .width_range(220.0..=(total.x - 330.0).max(230.0))
                .frame(panel)
                .show_inside(ui, response);
        } else {
            egui::TopBottomPanel::bottom("resposta")
                .resizable(true)
                .default_height(total.y * 0.48)
                .height_range(110.0..=(total.y - 190.0).max(120.0))
                .frame(panel)
                .show_inside(ui, response);
        }
        if req.body.mode == BodyMode::GraphQl {
            self.recall_schema(ui.ctx(), &graphql::address(&req, &scope));
        }
        egui::CentralPanel::default().frame(frame).show_inside(ui, |ui| {
            if self.request_tab == request::Tab::Preview {
                self.refresh_preview(&req, &scope);
            }
            let preview = self.preview.as_ref().map(|p| (&p.call, p.problem.as_deref()));
            changed |= request::show(ui, &mut req, &scope, &mut self.request_tab, busy, &inherited, preview, &mut self.graphql, &mut self.proto, actions);
        });
        if changed {
            self.ws.edit(req);
            self.touch();
        }
    }

    /// A request salva e o rascunho, se houver.
    fn each_version(&mut self, id: Uuid, mut change: impl FnMut(&mut Request)) {
        if let Some(r) = self.ws.request_mut(id) {
            change(r);
        }
        if let Some(r) = self.ws.drafts.get_mut(&id) {
            change(r);
        }
    }

    fn examples_changed(&mut self) {
        if let Dialog::Docs(view) = &mut self.dialog {
            view.refresh(&self.ws);
        }
        self.touch();
    }

    /// Uma pasta com o que exportar: ela mesma, uma request só, ou tudo.
    fn folder_of(&self, id: Option<Uuid>) -> Folder {
        match id.and_then(|id| self.ws.node(id)) {
            Some(Node::Folder(f)) => f.clone(),
            Some(Node::Request(r)) => Folder { name: r.name.clone(), items: vec![Node::Request(r.clone())], ..Default::default() },
            None => Folder { name: "Requester".into(), items: self.ws.items.clone(), ..Default::default() },
        }
    }

    /// Só refaz quando algo muda: senão os valores gerados trocariam a cada quadro.
    fn refresh_preview(&mut self, req: &Request, scope: &Scope) {
        let auth = self.ws.effective_auth(req);
        let key = (req.clone(), auth, scope.vars.clone(), scope.answers.values().map(|a| a.at).max());
        if self.preview.as_ref().is_some_and(|p| p.key == key) {
            return;
        }
        let (result, problem) = crate::prepare::preview(scope, req, &key.1);
        let call = result.map(|p| Call::new(&p, self.engine.automatic(&p, &self.ws.settings)));
        self.preview = Some(Preview { key, call, problem });
    }

    fn tab_menu(&self, ui: &mut Ui, id: Uuid, actions: &mut Vec<Action>) {
        let tabs = &self.ws.open_tabs;
        let at = tabs.iter().position(|t| *t == id).unwrap_or(0);
        let others: Vec<_> = tabs.iter().copied().filter(|t| *t != id).collect();
        let right = tabs[at + 1..].to_vec();
        let saved: Vec<_> = tabs.iter().copied().filter(|t| !self.ws.unsaved(*t)).collect();
        let unsaved = self.ws.unsaved(id);
        let mut item = |ui: &mut Ui, enabled: bool, text: &str, keys: &str, action: Action| {
            let button = egui::Button::new(text);
            let button = if keys.is_empty() { button } else { button.shortcut_text(keys) };
            if ui.add_enabled(enabled, button).clicked() {
                actions.push(action);
            }
        };
        item(ui, self.ws.drafts.contains_key(&id), tr!("Save", "Salvar"), keys!("S"), Action::Save(id));
        let can_discard = unsaved && self.ws.request(id).is_some();
        item(ui, can_discard, tr!("Discard changes", "Descartar alterações"), "", Action::Discard(id));
        ui.separator();
        item(ui, true, tr!("Close", "Fechar"), keys!("W"), Action::Close(vec![id]));
        item(ui, unsaved, tr!("Close without saving", "Fechar sem salvar"), "", Action::CloseWithoutSaving(vec![id]));
        item(ui, !others.is_empty(), tr!("Close others", "Fechar outras"), "", Action::Close(others));
        item(ui, !right.is_empty(), tr!("Close tabs to the right", "Fechar as da direita"), "", Action::Close(right));
        item(ui, !saved.is_empty(), tr!("Close saved", "Fechar as salvas"), "", Action::Close(saved));
        ui.separator();
        item(ui, true, tr!("Close all", "Fechar todas"), "", Action::Close(tabs.clone()));
        let any = tabs.iter().any(|t| self.ws.unsaved(*t));
        item(ui, any, tr!("Close all without saving", "Fechar todas sem salvar"), "", Action::CloseWithoutSaving(tabs.clone()));
    }

    fn tabs(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let p = pal(ui);
        let mut revealed = self.revealed_tab.filter(|id| self.ws.active_tab == Some(*id));
        egui::Frame::new().fill(p.panel).inner_margin(egui::Margin { left: 6, right: 6, top: 2, bottom: 0 }).show(ui, |ui| {
            ui.horizontal(|ui| {
                // O botão de nova aba fica fora da rolagem, sempre à vista.
                let width = ui.available_width() - 68.0;
                egui::ScrollArea::horizontal().id_salt("abas").max_width(width).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    for id in self.ws.open_tabs.clone() {
                        let Some(r) = self.ws.current(id) else { continue };
                        let active = self.ws.active_tab == Some(id);
                        let tag = sidebar::tag(r);
                        let fill = if active { p.bg } else { p.panel };
                        let tab = egui::Frame::new()
                            .fill(fill)
                            .corner_radius(egui::CornerRadius { nw: 6, ne: 6, sw: 0, se: 0 })
                            .inner_margin(egui::Margin { left: 10, right: 4, top: 2, bottom: 2 })
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    kit::tag(ui, &tag, sidebar::tag_color(r, p));
                                    let name: String = r.name.chars().take(28).collect();
                                    ui.label(RichText::new(name).color(if active { p.text } else { p.muted }));
                                    if self.ws.unsaved(id) {
                                        let (dot, _) = ui.allocate_exact_size(vec2(8.0, 8.0), egui::Sense::hover());
                                        ui.painter().circle_filled(dot.center(), 3.0, p.accent);
                                    }
                                    if icon_button(ui, icon::X, &trf!("Close tab ({})", "Fechar aba ({})", keys!("W"))).clicked() {
                                        actions.push(Action::Close(vec![id]));
                                    }
                                });
                            });
                        // Atrás do botão de fechar, para não roubar o clique dele.
                        let mut rect = tab.response.rect;
                        rect.max.x -= 32.0;
                        let hit = ui.interact(rect, ui.id().with(("aba", id)), egui::Sense::click());
                        if hit.clicked() {
                            actions.push(Action::Open(id));
                        }
                        if hit.middle_clicked() {
                            actions.push(Action::Close(vec![id]));
                        }
                        hit.context_menu(|ui| self.tab_menu(ui, id, actions));
                        if active && self.revealed_tab != Some(id) {
                            tab.response.scroll_to_me(None);
                            revealed = Some(id);
                        }
                    }
                });
                if icon_button(ui, icon::PLUS, &trf!("New tab ({})", "Nova aba ({})", keys!("T"))).clicked() {
                    actions.push(Action::NewTab);
                }
                let side = self.ws.settings.side_by_side;
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if split_button(ui, side).clicked() {
                        actions.push(Action::ToggleSplit);
                    }
                });
            });
        });
        self.revealed_tab = revealed;
    }

    fn empty(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let text = tr!("Create one, paste a cURL command or drop a Swagger, Postman or Insomnia file here.", "Crie uma, cole um comando cURL ou arraste um arquivo do Swagger, Postman ou Insomnia para cá.");
        kit::empty_with(ui, icon::PAPER_PLANE_RIGHT, tr!("No open request", "Nenhuma request aberta"), text, 130.0, |ui| {
            ui.add_space(10.0);
            ui.allocate_ui_with_layout(vec2(220.0, 0.0), Layout::top_down_justified(Align::Center), |ui| {
                if kit::primary(ui, tr!("New request", "Nova request")).clicked() {
                    actions.push(Action::NewTab);
                }
                if ui.button(tr!("Paste cURL…", "Colar cURL…")).clicked() {
                    actions.push(Action::ImportCurl);
                }
                if ui.button(tr!("Import file…", "Importar arquivo…")).clicked() {
                    actions.push(Action::ImportFile);
                }
                ui.add_space(4.0);
                kit::help(ui, &trf!("{} searches everything", "{} busca tudo", keys!("P")));
            });
        });
    }

    fn show_toasts(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        self.toasts.retain(|t| t.until > now);
        if self.toasts.is_empty() {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(500));
        let p = theme::palette(self.ws.settings.dark);
        let mut close = None;
        egui::Area::new("avisos".into())
            .anchor(egui::Align2::RIGHT_BOTTOM, vec2(-16.0, -16.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                for (i, t) in self.toasts.iter().enumerate() {
                    egui::Frame::popup(ui.style())
                        .stroke(egui::Stroke::new(1.0_f32, p.border))
                        .show(ui, |ui| {
                            ui.set_max_width(420.0);
                            ui.horizontal_top(|ui| {
                                let (mark, color) = if t.error { (icon::WARNING_CIRCLE, p.red) } else { (icon::CHECK_CIRCLE, p.green) };
                                ui.label(RichText::new(mark).size(kit::ICON).color(color));
                                if ui.add(egui::Label::new(&t.text).wrap().sense(egui::Sense::click())).clicked() {
                                    close = Some(i);
                                }
                            });
                        });
                }
            });
        if let Some(i) = close {
            self.toasts.remove(i);
        }
    }

    fn drop_files(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect());
        let (protos, others): (Vec<_>, Vec<_>) = dropped.into_iter().partition(|p| p.is_dir() || is_proto(p));
        if !protos.is_empty() {
            self.read_protos(ctx, protos, None);
        }
        for path in others {
            let _ = self.files.0.send(FileEvent::Import(std::fs::read_to_string(&path).map_err(|e| e.to_string())));
            ctx.request_repaint();
        }
    }

    fn open(&mut self, id: Uuid) {
        if self.ws.current(id).is_none() {
            return;
        }
        if !self.ws.open_tabs.contains(&id) {
            self.ws.open_tabs.push(id);
        }
        self.ws.active_tab = Some(id);
        self.touch();
    }

    fn close_tab(&mut self, id: Uuid) {
        let Some(i) = self.ws.open_tabs.iter().position(|t| *t == id) else { return };
        self.ws.open_tabs.remove(i);
        self.ws.drafts.remove(&id);
        if self.ws.active_tab == Some(id) {
            self.ws.active_tab = self.ws.open_tabs.get(i.min(self.ws.open_tabs.len().saturating_sub(1))).copied();
        }
        self.touch();
    }

    /// Abre uma request que ainda não está na árvore.
    fn open_unsaved(&mut self, request: Request) {
        self.last_folder = self.current_folder().or(self.last_folder);
        let id = request.id;
        self.ws.drafts.insert(id, request);
        self.open(id);
    }

    fn ask_where(&mut self, id: Uuid, close: Option<Vec<Uuid>>) {
        let Some(name) = self.ws.current(id).map(|r| r.name.clone()) else { return };
        let parent = self.last_folder.filter(|f| matches!(self.ws.node(*f), Some(Node::Folder(_))));
        self.dialog = Dialog::SaveAs { id, name, parent, close, focus: true };
    }

    /// As abas novas passam, uma a uma, pela escolha da pasta.
    fn save_and_close(&mut self, ids: Vec<Uuid>) {
        let (homeless, rest): (Vec<_>, Vec<_>) =
            ids.into_iter().partition(|id| self.ws.request(*id).is_none() && self.ws.unsaved(*id));
        for id in rest {
            self.ws.commit(id);
            self.close_tab(id);
        }
        if let Some((first, others)) = homeless.split_first() {
            self.ask_where(*first, Some(others.to_vec()));
        }
    }

    fn insert_request(&mut self, parent: Option<Uuid>, request: Request) {
        let id = request.id;
        self.ws.insert(parent, Node::Request(Box::new(request)));
        self.open(id);
    }

    fn apply(&mut self, ctx: &egui::Context, action: Action) {
        match action {
            Action::New(parent, kind) => {
                let mut r = Request::default();
                match kind {
                    NewKind::Http => {}
                    NewKind::GraphQl => {
                        r.name = tr!("New GraphQL query", "Nova query GraphQL").into();
                        r.method = "POST".into();
                        r.body.mode = BodyMode::GraphQl;
                        self.request_tab = request::Tab::Body;
                    }
                    NewKind::WebSocket => {
                        r.name = tr!("New WebSocket", "Novo WebSocket").into();
                        r.protocol = Protocol::WebSocket;
                    }
                    NewKind::Grpc => {
                        r.name = grpc_name().into();
                        r.method = "POST".into();
                        r.protocol = Protocol::Grpc;
                        self.request_tab = request::Tab::Body;
                    }
                }
                self.insert_request(parent, r);
            }
            Action::AskNew(parent) => self.dialog = Dialog::New { parent, focus: true },
            Action::Palette => self.dialog = Dialog::Palette(Default::default()),
            Action::Create(parent, request) => self.insert_request(parent, *request),
            Action::OpenDraft { request, warnings, send } => {
                let id = request.id;
                self.open_unsaved(*request);
                for w in warnings {
                    self.toast(w, true);
                }
                if send {
                    self.send(ctx, id);
                }
            }
            Action::NewEnvironment => {
                let e = Environment::default();
                self.dialog = Dialog::Environments(Some(e.id));
                self.ws.active_env.get_or_insert(e.id);
                self.ws.environments.push(e);
                self.touch();
            }
            Action::SetEnvironment(id) => {
                self.ws.active_env = id;
                self.touch();
            }
            Action::ToggleTheme => {
                self.ws.settings.dark = !self.ws.settings.dark;
                self.touch();
            }
            Action::ToggleSplit => {
                self.ws.settings.side_by_side = !self.ws.settings.side_by_side;
                self.touch();
            }
            Action::NewFolder(parent, name) => {
                let mut folder = Folder::default();
                match name {
                    Some(name) => folder.name = name,
                    None => self.sidebar.start_rename(folder.id, &folder.name),
                }
                self.ws.insert(parent, Node::Folder(folder));
                self.touch();
            }
            Action::Open(id) => self.open(id),
            Action::NewTab => self.open_unsaved(Request::default()),
            Action::Save(id) => {
                if self.ws.request(id).is_none() {
                    self.ask_where(id, None);
                } else if self.ws.commit(id) {
                    self.touch();
                    self.toast(tr!("Saved", "Salvo"), false);
                }
            }
            Action::SaveAs { id, name, parent, close } => {
                if let Some(mut r) = self.ws.drafts.remove(&id) {
                    r.name = name;
                    self.ws.insert(parent, Node::Request(Box::new(r)));
                    self.last_folder = parent;
                    self.touch();
                }
                if let Some(others) = close {
                    self.close_tab(id);
                    self.save_and_close(others);
                }
            }
            Action::Discard(id) => {
                if self.ws.request(id).is_some() && self.ws.drafts.remove(&id).is_some() {
                    self.touch();
                }
            }
            Action::Close(ids) => {
                if ids.iter().any(|id| self.ws.unsaved(*id)) {
                    self.dialog = Dialog::Close(ids);
                } else {
                    ids.into_iter().for_each(|id| self.close_tab(id));
                }
            }
            Action::CloseWithoutSaving(ids) => ids.into_iter().for_each(|id| self.close_tab(id)),
            Action::SaveAndClose(ids) => self.save_and_close(ids),
            Action::Toggle(id) => {
                if let Some(f) = self.ws.folder_mut(id) {
                    f.open = !f.open;
                    self.touch();
                }
            }
            Action::Rename(id, name) => {
                if let Some(n) = self.ws.node_mut(id).filter(|_| !name.trim().is_empty()) {
                    *n.name_mut() = name.trim().to_owned();
                    if let Some(mut draft) = self.ws.drafts.get(&id).cloned() {
                        draft.name = name.trim().to_owned();
                        self.ws.edit(draft);
                    }
                    self.touch();
                }
            }
            Action::Duplicate(id) => {
                if let Some(new) = self.ws.duplicate(id) {
                    self.open(new);
                    self.touch();
                }
            }
            Action::AskDelete(id) => self.dialog = Dialog::Delete(id),
            Action::Delete(id) => {
                if let Some(node) = self.ws.remove(id) {
                    let mut gone = vec![];
                    node.ids(&mut gone);
                    self.ws.suites.iter_mut().for_each(|s| s.steps.retain(|id| !gone.contains(id)));
                    let mut ids = vec![];
                    node.request_ids(&mut ids);
                    for id in ids {
                        self.responses.remove(&id);
                        self.close_tab(id);
                    }
                    self.touch();
                }
            }
            Action::Move(id, target, pos) => {
                if self.ws.move_node(id, target, pos) {
                    self.touch();
                }
            }
            Action::FolderSettings(id) => self.dialog = Dialog::Folder(id),
            Action::CopyCurl(id) => {
                let Some(r) = self.ws.current(id) else { return };
                match prepare(&self.ws, r) {
                    Ok(p) => {
                        ctx.copy_text(curl::generate(&p));
                        let text = match p.protocol {
                            Protocol::Grpc => tr!("grpcurl command copied, with the variables already resolved", "Comando do grpcurl copiado, com as variáveis já resolvidas"),
                            _ => tr!("cURL copied, with the variables already resolved", "cURL copiado, com as variáveis já resolvidas"),
                        };
                        self.toast(text, false);
                    }
                    Err(e) => self.toast(trf!("Could not generate the cURL: {e}", "Não foi possível gerar o cURL: {e}"), true),
                }
            }
            Action::Send(id) => self.send(ctx, id),
            Action::Cancel(id) => {
                if let Some(s) = self.responses.get_mut(&id) {
                    s.cancel();
                }
            }
            Action::ImportFile => {
                let tx = self.files.0.clone();
                let ctx = ctx.clone();
                self.engine.spawn(async move {
                    let dialog = rfd::AsyncFileDialog::new()
                        .set_title(tr!("Import", "Importar"))
                        .add_filter(tr!("Collections and environments", "Coleções e ambientes"), &["json", "yaml", "yml", "txt", "sh", "proto"]);
                    if let Some(f) = dialog.pick_file().await {
                        let event = if is_proto(f.path()) {
                            FileEvent::Protos(None, files::read(&[f.path().to_owned()]))
                        } else {
                            FileEvent::Import(tokio::fs::read_to_string(f.path()).await.map_err(|e| e.to_string()))
                        };
                        let _ = tx.send(event);
                        ctx.request_repaint();
                    }
                });
            }
            Action::AskImportUrl => self.dialog = Dialog::ImportUrl { text: String::new(), focus: true },
            Action::ImportUrl(text) => self.import_url(ctx, text),
            Action::ImportCurl => self.dialog = Dialog::curl(),
            Action::AddImported(request, warnings) => {
                let parent = self.current_folder();
                self.insert_request(parent, *request);
                for w in warnings {
                    self.toast(w, true);
                }
            }
            Action::ReplaceFromCurl(id, text) => match curl::parse(&text) {
                Ok(parsed) => {
                    if let Some(mut r) = self.ws.current(id).cloned() {
                        let name = if DEFAULT_NAMES.contains(&r.name.as_str()) { parsed.request.name.clone() } else { r.name.clone() };
                        let description = std::mem::take(&mut r.description);
                        let scripts = std::mem::take(&mut r.scripts);
                        let checks = std::mem::take(&mut r.checks);
                        let examples = std::mem::take(&mut r.examples);
                        self.ws.edit(Request { id, name, description, scripts, checks, examples, ..parsed.request });
                        self.toast(tr!("Request filled in from the cURL", "Request preenchida a partir do cURL"), false);
                        self.touch();
                    }
                    for w in parsed.warnings {
                        self.toast(w, true);
                    }
                }
                Err(e) => self.toast(trf!("Invalid cURL: {e}", "cURL inválido: {e}"), true),
            },
            Action::ExportBundle(None) => {
                let mut b = Bundle::new(self.ws.items.clone(), self.ws.environments.clone(), self.ws.globals.clone());
                b.suites = self.ws.suites.clone();
                b.protos = self.ws.protos.clone();
                self.save_json(ctx, "requester.json".into(), &b);
            }
            Action::ExportBundle(Some(id)) => {
                if let Some(node) = self.ws.node(id).cloned() {
                    let name = format!("{}.requester.json", file_name(node.name()));
                    let protos = self.ws.protos_of(&node);
                    self.save_json(ctx, name, &Bundle { protos, ..Bundle::new(vec![node], vec![], vec![]) });
                }
            }
            Action::ExportPostman(id) => {
                let folder = self.folder_of(id);
                let name = format!("{}.postman_collection.json", file_name(&folder.name));
                self.save_json(ctx, name, &postman::export_collection(&folder));
            }
            Action::ExportInsomnia(id) => {
                let folder = self.folder_of(id);
                let scope = Scope::for_node(&self.ws, id);
                let (globals, environments): (&[KeyValue], &[Environment]) = if id.is_none() { (&self.ws.globals, &self.ws.environments) } else { (&[], &[]) };
                let (file, warnings) = insomnia::export(&folder, globals, environments, &scope);
                for w in warnings {
                    self.toast(w, true);
                }
                self.save_json(ctx, format!("{}.insomnia.json", file_name(&folder.name)), &file);
            }
            Action::OpenDocs(id) => self.dialog = Dialog::Docs(Box::new(docs::View::new(&self.ws, id))),
            Action::ExportDocs { html } => {
                let Dialog::Docs(view) = &self.dialog else { return };
                let docs = view.docs();
                let name = file_name(&docs.title);
                if html {
                    let page = crate::docs::html(docs);
                    self.save_file(ctx, format!("{name}.html"), page.into_bytes());
                } else {
                    let (spec, warnings) = crate::docs::openapi(docs);
                    for w in warnings {
                        self.toast(w, true);
                    }
                    self.save_json(ctx, format!("{name}.openapi.json"), &spec);
                }
            }
            Action::KeepExamples(ids) => {
                let mut kept = 0;
                for id in ids {
                    let mut answers: Vec<_> = self.ws.answers.iter().filter(|((r, _), _)| *r == id).map(|(_, a)| a.clone()).collect();
                    answers.sort_by_key(|a| a.at);
                    // Não passa pelo rascunho: guardar já é salvar.
                    for a in answers {
                        let example = crate::docs::Example::new(&a);
                        self.each_version(id, |r| example.clone().save(r));
                        kept += 1;
                    }
                }
                let text = if kept == 1 { tr!("Example kept for the documentation", "Exemplo guardado para a documentação").to_owned() } else { trf!("{kept} examples kept", "{kept} exemplos guardados") };
                self.toast(text, false);
                self.examples_changed();
            }
            Action::RemoveExample(id, key) => {
                self.each_version(id, |r| r.examples.retain(|e| e.key != key));
                self.examples_changed();
            }
            Action::ExportEnvironment(id) => {
                if let Some(env) = self.ws.environments.iter().find(|e| e.id == id).cloned() {
                    let name = format!("{}.postman_environment.json", file_name(&env.name));
                    self.save_json(ctx, name, &postman::export_environment(&env));
                }
            }
            Action::PickFile(target) => {
                let tx = self.files.0.clone();
                let ctx = ctx.clone();
                self.engine.spawn(async move {
                    if let Some(f) = rfd::AsyncFileDialog::new().pick_file().await {
                        let _ = tx.send(FileEvent::Picked(target, f.path().to_owned()));
                        ctx.request_repaint();
                    }
                });
            }
            Action::SaveBody(id) => {
                if let Some(s) = self.responses.get(&id) {
                    let (name, bytes) = s.download();
                    self.save_file(ctx, name, bytes);
                }
            }
            Action::OpenBody(id) => {
                let found = self.responses.get(&id).and_then(|s| s.for_browser());
                match found.map(|(kind, body, from)| self.shelf.put(&kind, body, from)) {
                    Some(Ok(url)) => ctx.open_url(egui::OpenUrl::new_tab(url)),
                    Some(Err(e)) => self.toast(trf!("Could not open the browser: {e}", "Não foi possível abrir o navegador: {e}"), true),
                    None => {}
                }
            }
            Action::Environments => self.dialog = Dialog::Environments(self.ws.active_env),
            Action::Variables => self.dialog = Dialog::Generators,
            Action::Settings => self.dialog = Dialog::Settings,
            Action::AskSync => self.dialog = Dialog::Sync(Default::default()),
            Action::SyncNow(choices) => self.start_sync(ctx, choices),
            Action::SyncForget => self.sync.forget(),
            Action::ClearCookies => {
                self.engine.clear_cookies();
                self.toast(tr!("Cookies cleared", "Cookies apagados"), false);
            }
            Action::Cookies => self.dialog = Dialog::Cookies(Default::default()),
            Action::SetCookie(key, value) => {
                if self.engine.jar().set_value(&key, &value) {
                    self.toast(trf!("{} changed", "{} alterado", key.2), false);
                } else {
                    self.toast(trf!("Could not change {}", "Não foi possível alterar {}", key.2), true);
                }
            }
            Action::DeleteCookie(key) => self.engine.jar().remove(&key),
            Action::CheckUpdate => self.ask_version(ctx, true),
            Action::ShowUpdate => {
                if let Some(v) = self.latest.clone() {
                    self.dialog = Dialog::Update(v);
                }
            }
            Action::SkipUpdate(version) => {
                self.ws.settings.skipped_version = version;
                self.touch();
            }
            Action::ClearHistory => {
                self.ws.history.clear();
                self.touch();
            }
            Action::Restore(i) => self.restore(i),
            Action::Toast(t) => self.toast(t, false),
            Action::NewSuite => {
                let suite = Suite::default();
                self.dialog = Dialog::suite(suite.id);
                self.ws.suites.push(suite);
                self.touch();
            }
            Action::OpenSuite(id) => self.dialog = Dialog::suite(id),
            Action::DeleteSuite(id) => {
                self.ws.suites.retain(|s| s.id != id);
                self.touch();
            }
            Action::SuiteFrom(folder) => {
                let Some(name) = self.ws.node(folder).map(|n| n.name().to_owned()) else { return };
                let suite = Suite { name, steps: vec![folder], ..Default::default() };
                if let Some(run) = self.run.as_mut().filter(|r| r.source == folder) {
                    run.source = suite.id;
                }
                self.dialog = Dialog::suite(suite.id);
                self.ws.suites.push(suite);
                self.touch();
            }
            Action::RunTests(id) => {
                self.dialog = Dialog::suite(id);
                if let Err(e) = self.start_run(id, self.ws.active_env) {
                    self.toast(e, true);
                }
                ctx.request_repaint();
            }
            Action::StopTests => self.stop_run(),
            Action::RefreshPreview => self.preview = None,
            Action::LoadSchema(id) => self.load_schema(ctx, id),
            Action::LoadMethods(id) => self.load_methods(ctx, id),
            Action::PickProtos { folder, request } => {
                let (tx, ctx) = (self.files.0.clone(), ctx.clone());
                self.engine.spawn(async move {
                    let dialog = rfd::AsyncFileDialog::new().set_title(tr!("Import .proto files", "Importar arquivos .proto"));
                    let picked = if folder {
                        dialog.pick_folder().await.map(|f| vec![f])
                    } else {
                        dialog.add_filter("Protobuf", &["proto"]).pick_files().await
                    };
                    if let Some(list) = picked {
                        let paths: Vec<_> = list.iter().map(|f| f.path().to_owned()).collect();
                        let _ = tx.send(FileEvent::Protos(request, files::read(&paths)));
                        ctx.request_repaint();
                    }
                });
            }
            Action::Protos => self.dialog = Dialog::Protos,
            Action::DeleteProto(id) => {
                self.ws.protos.retain(|p| p.id != id);
                self.touch();
            }
        }
    }

    /// O schema guardado da última vez, para as sugestões funcionarem sem outra busca.
    fn recall_schema(&mut self, ctx: &egui::Context, address: &str) {
        let Some(dir) = self.storage.path().parent() else { return };
        let path = graphql::cache_path(dir, address);
        if !self.graphql.first_seen(address) || !path.exists() {
            return;
        }
        let (tx, ctx, address) = (self.files.0.clone(), ctx.clone(), address.to_owned());
        self.engine.spawn(async move {
            let saved = std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok());
            if let Some(Ok(schema)) = saved.map(|v| Schema::read(&v)) {
                let _ = tx.send(FileEvent::Schema(address, Ok(schema)));
                ctx.request_repaint();
            }
        });
    }

    /// Só a janela chama isto: no MCP e no terminal não há quem veja o aviso.
    fn watch_version(&mut self, ctx: &egui::Context) {
        if self.ws.settings.check_updates && self.update_asked.is_none_or(|t| t.elapsed() >= update::EVERY) {
            self.ask_version(ctx, false);
            ctx.request_repaint_after(update::EVERY);
        }
    }

    fn ask_version(&mut self, ctx: &egui::Context, asked: bool) {
        self.update_asked = Some(Instant::now());
        let (tx, ctx, proxy) = (self.files.0.clone(), ctx.clone(), self.ws.settings.proxy.clone());
        self.engine.spawn(async move {
            let _ = tx.send(FileEvent::Update(asked, update::latest(proxy).await));
            ctx.request_repaint();
        });
    }

    fn told_version(&mut self, asked: bool, result: Result<Option<String>, String>) {
        match result {
            Ok(found) => {
                self.latest = found.filter(|v| update::newer(v, update::CURRENT));
                match &self.latest {
                    Some(v) if asked => self.dialog = Dialog::Update(v.clone()),
                    None if asked => self.toast(trf!("You have the latest version, {}", "Você tem a última versão, {}", update::CURRENT), false),
                    _ => {}
                }
            }
            Err(e) if asked => self.toast(trf!("Could not look for a new version: {e}", "Não foi possível procurar uma versão nova: {e}"), true),
            Err(_) => {}
        }
    }

    pub(crate) fn load_methods(&mut self, ctx: &egui::Context, id: Uuid) {
        let Some(request) = self.ws.current(id) else { return };
        let prepared = match crate::prepare::prepare_reflection(&self.ws, request) {
            Ok(p) => p,
            Err(e) => return self.toast(e, true),
        };
        let address = crate::proto::address(&prepared.url);
        if !self.proto.start(&address) {
            return;
        }
        let (tx, ctx) = (self.files.0.clone(), ctx.clone());
        self.engine.fetcher(&self.ws.settings).reflect(prepared, self.ws.servers.clone(), move |result| {
            let _ = tx.send(FileEvent::Methods(address, result));
            ctx.request_repaint();
        });
    }

    fn read_protos(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>, request: Option<Uuid>) {
        let (tx, ctx) = (self.files.0.clone(), ctx.clone());
        self.engine.spawn(async move {
            let _ = tx.send(FileEvent::Protos(request, files::read(&paths)));
            ctx.request_repaint();
        });
    }

    /// Com o mesmo nome, os arquivos são trocados e quem os usa continua usando.
    pub(crate) fn add_protos(&mut self, request: Option<Uuid>, mut set: ProtoSet, warning: Option<String>) {
        let services = set.schema().map_or(0, |s| s.services.len());
        let text = trf!("“{}” imported: {}", "“{}” importado: {}", set.name, set.summary(services));
        match self.ws.protos.iter_mut().find(|p| p.name == set.name) {
            Some(old) => {
                set.id = old.id;
                *old = Arc::new(set.clone());
            }
            None => self.ws.protos.push(Arc::new(set.clone())),
        }
        // Importados de outro lugar, servem à request aberta se ela ainda não tem de onde tirar os tipos.
        let waiting = |r: &&Request| r.proto.set.is_none() && (r.protocol == Protocol::Grpc || r.body.mode == BodyMode::Protobuf);
        let target = request.or_else(|| self.ws.active_tab.filter(|id| self.ws.current(*id).filter(waiting).is_some()));
        if let Some(mut r) = target.and_then(|id| self.ws.current(id)).cloned() {
            r.proto.set = Some(set.id);
            self.ws.edit(r);
        }
        self.touch();
        self.toast(text, false);
        if let Some(w) = warning {
            self.toast(w, true);
        }
    }

    fn load_schema(&mut self, ctx: &egui::Context, id: Uuid) {
        let Some(request) = self.ws.current(id) else { return };
        let address = graphql::address(request, &Scope::for_node(&self.ws, Some(id)));
        let prepared = prepare(&self.ws, &graphql::introspection(request));
        if !self.graphql.loading(&address) {
            return;
        }
        let prepared = match prepared {
            Ok(p) => p,
            Err(e) => return self.graphql.loaded(address, Err(e)),
        };
        let path = self.storage.path().parent().map(|dir| graphql::cache_path(dir, &address));
        let fetcher = self.engine.fetcher(&self.ws.settings);
        let (tx, ctx) = (self.files.0.clone(), ctx.clone());
        self.engine.spawn(async move {
            let result = fetcher.get(prepared).await.and_then(|f| {
                let found = serde_json::from_slice(&f.body).map_err(|_| trf!("the server answered {} without a schema", "o servidor respondeu {} sem um schema", f.head.status));
                let schema = Schema::read(&found?)?;
                // Guardar é só uma conveniência: se falhar, o schema ainda serve agora.
                if let Some(path) = path
                    && let Some(dir) = path.parent()
                    && std::fs::create_dir_all(dir).is_ok()
                {
                    let _ = write_private(&path, &f.body);
                }
                Ok(schema)
            });
            let result = result.map_err(|e| trf!("Could not load the schema: {e}", "Não foi possível carregar o schema: {e}"));
            let _ = tx.send(FileEvent::Schema(address, result));
            ctx.request_repaint();
        });
    }

    fn import_url(&mut self, ctx: &egui::Context, text: String) {
        // Passa pelas mesmas regras de uma request, inclusive variáveis.
        let request = Request { url: text, auth: Auth { kind: AuthKind::None, ..Default::default() }, ..Default::default() };
        let prepared = match prepare(&self.ws, &request) {
            Ok(p) => p,
            Err(e) => return self.toast(trf!("Could not import: {e}", "Não foi possível importar: {e}"), true),
        };
        self.toast(tr!("Downloading…", "Baixando…"), false);
        let fetcher = self.engine.fetcher(&self.ws.settings);
        let tx = self.files.0.clone();
        let ctx = ctx.clone();
        self.engine.spawn(async move {
            let mut result = Err(String::new());
            for (i, url) in interop::openapi::candidates(&prepared.url).into_iter().enumerate() {
                let attempt = match fetcher.get(Prepared { url: url.clone(), ..prepared.clone() }).await {
                    Ok(f) if !(200..300).contains(&f.head.status) => Err(trf!("the server answered {}", "o servidor respondeu {}", f.head.status)),
                    Ok(f) => interop::import_from(&String::from_utf8_lossy(&f.body), Some(&url)),
                    // Sem conexão, os outros caminhos também falhariam.
                    Err(e) => {
                        if i == 0 {
                            result = Err(e);
                        }
                        break;
                    }
                };
                if attempt.is_ok() {
                    result = attempt;
                    break;
                }
                if i == 0 {
                    let detail = attempt.err().unwrap_or_default();
                    result = Err(trf!("no specification found at this address or in the usual places ({detail})", "nenhuma especificação encontrada nesse endereço nem nos lugares de costume ({detail})"));
                }
            }
            let _ = tx.send(FileEvent::Downloaded(result));
            ctx.request_repaint();
        });
    }

    /// Abre a request original se nada mudou desde o envio; senão, uma cópia ao lado.
    fn restore(&mut self, index: usize) {
        let Some(entry) = self.ws.history.get(index) else { return };
        let mut request = (*entry.request).clone();
        let id = request.id;
        if self.ws.current(id) == Some(&request) {
            self.open(id);
            return;
        }
        if self.ws.current(id).is_none() {
            self.open_unsaved(request);
            return;
        }
        let parent = self.ws.ancestors(id).last().map(|f| f.id);
        request.id = Uuid::new_v4();
        request.name.push_str(tr!(" (history)", " (histórico)"));
        self.insert_request(parent, request);
    }

    /// Com outro ambiente no lugar do escolhido na tela.
    fn within<T>(&mut self, env: Option<Uuid>, f: impl FnOnce(&mut Self) -> T) -> T {
        let chosen = std::mem::replace(&mut self.ws.active_env, env);
        let out = f(self);
        self.ws.active_env = chosen;
        out
    }

    fn session_env(&self, id: Uuid) -> Option<Uuid> {
        self.responses.get(&id).map_or(self.ws.active_env, |s| s.session.environment())
    }

    fn run_checks(&mut self, id: Uuid) {
        let tests = self.within(self.session_env(id), |app| {
            let state = app.responses.get(&id)?;
            let (_, data, _) = state.response_data()?;
            let answer = Answer::new(data.code, data.headers, data.body);
            Some(crate::checks::run(&state.request().checks, &answer, data.elapsed, &state.session.scope(&app.ws, id)))
        });
        if let (Some(tests), Some(state)) = (tests, self.responses.get_mut(&id)) {
            state.add_tests(tests);
        }
    }

    fn send(&mut self, ctx: &egui::Context, id: Uuid) {
        self.send_as(ctx, id, false);
    }

    /// `alone`: ninguém está olhando, então uma chamada gRPC precisa terminar sozinha.
    fn send_as(&mut self, ctx: &egui::Context, id: Uuid, alone: bool) {
        let Some(request) = self.ws.current(id).cloned() else { return };
        if let Some(state) = self.responses.get_mut(&id).filter(|s| s.busy()) {
            // Com a conversa aberta, "enviar" manda a mensagem.
            state.send_message(&request, &Scope::for_node(&self.ws, Some(id)));
            return;
        }
        let session = Session::new(&self.ws, id);
        let sources = script::sources(&self.ws, &request, Phase::Pre);
        if sources.is_empty() {
            let mut state = ResponseState::new(request.clone(), session);
            state.alone = alone;
            self.responses.insert(id, state);
            self.launch(ctx, id, request);
            return;
        }
        let mut input = Input::new(&self.ws, &session, &request, Phase::Pre, sources);
        // Sem os valores que o script ainda vai definir, a URL pode não estar completa.
        if let Ok(p) = prepare(&self.ws, &request) {
            input.cookies = self.engine.cookies(&p.url).into_iter().collect();
        }
        let mut state = ResponseState::new(request, session);
        state.alone = alone;
        state.run_script(Phase::Pre, self.script_job(ctx, input));
        self.responses.insert(id, state);
    }

    fn script_job(&mut self, ctx: &egui::Context, input: Input) -> ScriptJob {
        let fetcher = self.engine.fetcher(&self.ws.settings);
        let ctx = ctx.clone();
        ScriptJob::start(input, fetcher, Arc::new(move || ctx.request_repaint()))
    }

    /// Resolve as variáveis e manda para a rede. `request` pode ter sido alterada por um script.
    fn launch(&mut self, ctx: &egui::Context, id: Uuid, request: Request) {
        // O ambiente é o de quando a pessoa enviou, mesmo que ela já tenha trocado.
        self.within(self.session_env(id), |app| app.launch_now(ctx, id, request));
    }

    fn launch_now(&mut self, ctx: &egui::Context, id: Uuid, request: Request) {
        let Some(state) = self.responses.get_mut(&id) else { return };
        let mut scope = state.session.scope(&self.ws, id);
        scope.sending = Some(state.asked);
        let auth = self.ws.effective_auth(&request);
        let needs: Vec<Uuid> = needs(&scope, &request, &auth).into_iter().collect();
        if !needs.is_empty() {
            return self.send_first(ctx, id, request, needs);
        }
        match prepare_with(&scope, &request, &auth) {
            Ok(mut prepared) => {
                if let Payload::Grpc(g) = &mut prepared.payload {
                    g.once = state.alone;
                }
                let call = Call::new(&prepared, self.engine.automatic(&prepared, &self.ws.settings));
                let warning = prepared.warning.clone();
                let sent = as_sent(&request, &prepared);
                let ctx = ctx.clone();
                let job = self.engine.send(prepared, &self.ws.settings, Arc::new(move || ctx.request_repaint()));
                state.launch(job, call, warning, sent);
            }
            Err(e) => state.fail(e),
        }
    }

    /// Envia as requests de que esta precisa; `resume_waiting` continua quando responderem.
    fn send_first(&mut self, ctx: &egui::Context, id: Uuid, request: Request, needs: Vec<Uuid>) {
        let name = |id: &Uuid| format!("“{}”", self.ws.request(*id).map_or("?", |r| &r.name));
        let names = needs.iter().map(name).collect::<Vec<_>>().join(", ");
        let mut chain = needs.clone();
        let mut at = 0;
        while let Some(next) = chain.get(at).copied() {
            let on = self.responses.get(&next).and_then(|s| s.waiting.as_ref()).map(|w| w.on.clone()).unwrap_or_default();
            chain.extend(on.into_iter().filter(|n| !chain.contains(n)).collect::<Vec<_>>());
            at += 1;
        }
        let circular = chain.contains(&id);
        let socket = needs.iter().any(|n| self.ws.request(*n).is_some_and(|r| r.protocol == Protocol::WebSocket));
        let Some(state) = self.responses.get_mut(&id) else { return };
        if circular {
            return state.fail(trf!("This request and {names} use each other's response, so neither can go first.", "Esta request e {names} usam a resposta uma da outra, então nenhuma pode ir antes."));
        }
        if socket {
            return state.fail(trf!("{names}: a WebSocket has no response to use.", "{names}: um WebSocket não tem resposta para usar."));
        }
        state.wait(request, needs.clone(), names);
        for need in needs {
            if !self.responses.get(&need).is_some_and(ResponseState::busy) {
                self.send_as(ctx, need, true);
            }
        }
        ctx.request_repaint();
    }

    fn resume_waiting(&mut self, ctx: &egui::Context) {
        let busy = |id: &Uuid| self.responses.get(id).is_some_and(ResponseState::busy);
        let ready: Vec<Uuid> = self.responses.iter().filter(|(_, s)| s.waiting.as_ref().is_some_and(|w| !w.on.iter().any(busy))).map(|(id, _)| *id).collect();
        for id in ready {
            let Some(state) = self.responses.get_mut(&id) else { continue };
            let Some(waiting) = state.waiting.take() else { continue };
            let (asked, env) = (state.asked, state.session.environment());
            let failed = waiting.on.iter().find(|n| !self.ws.answers.get(&(**n, env)).is_some_and(|a| a.at >= asked));
            if let Some(n) = failed {
                let name = self.ws.request(*n).map_or("?", |r| &r.name);
                let why = self.responses.get(n).and_then(|s| s.error()).unwrap_or_default();
                let text = trf!("This request uses the response of “{name}”, which could not be sent\n{why}", "Esta request usa a resposta de “{name}”, que não pôde ser enviada\n{why}");
                if let Some(s) = self.responses.get_mut(&id) {
                    s.fail(text);
                }
            } else {
                self.launch(ctx, id, waiting.request);
            }
            ctx.request_repaint();
        }
    }

    fn script_done(&mut self, ctx: &egui::Context, id: Uuid, phase: Phase, mut outcome: Outcome) {
        let Some(state) = self.responses.get_mut(&id) else { return };
        let changed = state.session.apply(&mut self.ws, &mut outcome);
        let request = outcome.request.take();
        let proceed = state.record(phase, outcome);
        if proceed && phase == Phase::Pre {
            let original = state.request();
            let request = match request {
                // O script vê a mensagem como JSON, e ela volta para o lugar de onde saiu.
                Some(mut r) => Request {
                    proto: original.proto.clone(),
                    body: if original.protocol == Protocol::Grpc || original.body.mode == BodyMode::Protobuf {
                        let body = std::mem::take(&mut r.body);
                        Body { mode: original.body.mode, text: body.text, ..original.body.clone() }
                    } else {
                        std::mem::take(&mut r.body)
                    },
                    id,
                    name: original.name.clone(),
                    protocol: original.protocol,
                    description: original.description.clone(),
                    checks: original.checks.clone(),
                    examples: original.examples.clone(),
                    ..r
                },
                None => original.clone(),
            };
            self.launch(ctx, id, request);
        }
        if changed {
            self.touch();
        }
    }

    fn start_post_script(&mut self, ctx: &egui::Context, id: Uuid) {
        self.within(self.session_env(id), |app| app.post_script_now(ctx, id));
    }

    fn post_script_now(&mut self, ctx: &egui::Context, id: Uuid) {
        let Some(state) = self.responses.get(&id) else { return };
        let sources = script::sources(&self.ws, state.request(), Phase::Post);
        if sources.is_empty() {
            return;
        }
        let Some((sent, response, url)) = state.response_data() else { return };
        let mut input = Input::new(&self.ws, &state.session, state.request(), Phase::Post, sources);
        input.cookies = response.cookies();
        if let Ok(url) = url.parse() {
            input.cookies.extend(self.engine.cookies(&url));
        }
        input.request = sent;
        input.response = Some(response);
        let job = self.script_job(ctx, input);
        if let Some(state) = self.responses.get_mut(&id) {
            state.run_script(Phase::Post, job);
        }
    }

    fn save_json(&mut self, ctx: &egui::Context, name: String, value: &impl serde::Serialize) {
        match serde_json::to_vec_pretty(value) {
            Ok(bytes) => self.save_file(ctx, name, bytes),
            Err(e) => self.toast(e.to_string(), true),
        }
    }

    fn save_file(&mut self, ctx: &egui::Context, name: String, bytes: Vec<u8>) {
        let tx = self.files.0.clone();
        let ctx = ctx.clone();
        self.engine.spawn(async move {
            if let Some(f) = rfd::AsyncFileDialog::new().set_file_name(name).save_file().await {
                let path = f.path().to_owned();
                let result = write_private(&path, &bytes).map_err(|e| e.to_string());
                let _ = tx.send(FileEvent::Written(path, result));
                ctx.request_repaint();
            }
        });
    }
}

/// A request no formato dos scripts, com os valores que foram para a rede.
fn as_sent(request: &Request, prepared: &Prepared) -> serde_json::Value {
    let mut v = postman::request_to_json(request);
    v["url"] = serde_json::json!({"raw": prepared.url.as_str()});
    v["method"] = prepared.method.clone().into();
    v["header"] = prepared.headers.iter().map(|(k, v)| serde_json::json!({"key": k, "value": v})).collect();
    let text = match &prepared.payload {
        Payload::Text(text) | Payload::Protobuf { text, .. } => Some(text),
        Payload::Grpc(g) => Some(&g.text),
        _ => None,
    };
    if let (Some(text), true) = (text, v["body"]["mode"] == "raw") {
        v["body"]["raw"] = text.clone().into();
    }
    v
}

fn is_proto(path: &Path) -> bool {
    path.extension().is_some_and(|x| x.eq_ignore_ascii_case("proto"))
}

fn file_name(name: &str) -> String {
    let clean: String =
        name.chars().map(|c| if c.is_alphanumeric() || matches!(c, '-' | '_' | ' ' | '.') { c } else { '_' }).collect();
    let clean = clean.trim().trim_start_matches('.').to_owned();
    if clean.is_empty() { "export".into() } else { clean }
}

/// A janela. O app fica atrás de um `Mutex` porque as chamadas da LLM também o usam,
/// mesmo quando a janela está escondida e nada é desenhado.
pub struct Window {
    app: Arc<Mutex<App>>,
    dir: PathBuf,
    serving: bool,
}

impl Window {
    pub fn new(dir: &Path) -> std::io::Result<Self> {
        Ok(Self { app: Arc::new(Mutex::new(App::new(dir)?)), dir: dir.to_owned(), serving: false })
    }
}

impl eframe::App for Window {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        let mut app = lock(&self.app);
        app.take_over(ctx, &self.dir);
        if !self.serving && app.writable() {
            self.serving = true;
            if let Err(e) = crate::mcp::serve(self.app.clone(), ctx.clone(), &self.dir) {
                app.toast(trf!("LLM access is unavailable: {e}", "O acesso da LLM não está disponível: {e}"), true);
            }
        }
        app.watch_version(ctx);
        app.ui(ctx);
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        lock(&self.app).save_now();
    }
}
