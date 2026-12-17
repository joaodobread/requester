//! Suítes de testes: rodar requests em sequência e mostrar o que passou.

use super::kit::{self, icon, icon_button};
use super::response::duration;
use super::widgets::{named, pal};
use super::{Action, App};
use crate::model::*;
use crate::script::{Status, Test};
use egui::{RichText, ScrollArea, Ui, vec2};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::time::{Duration, Instant};
use uuid::Uuid;

/// Uma resposta sem fim não pode prender a suíte.
const STEP_LIMIT: Duration = Duration::from_secs(300);

#[derive(Clone, Debug, Default)]
pub struct Done {
    pub status: Option<u16>,
    pub time: Option<Duration>,
    pub tests: Vec<Test>,
    pub error: Option<String>,
    pub skipped: bool,
}

impl Done {
    pub fn passed(&self) -> bool {
        self.error.is_none() && self.tests.iter().all(|t| t.status != Status::Failed)
    }
}

pub struct Step {
    pub id: Uuid,
    pub path: String,
    /// `None` até terminar.
    pub done: Option<Done>,
}

pub struct Run {
    /// Suíte ou pasta.
    pub source: Uuid,
    pub title: String,
    pub steps: Vec<Step>,
    env: Option<Uuid>,
    stop_on_failure: bool,
    /// Passo atual e quando foi enviado.
    at: usize,
    sent: Option<Instant>,
    started: Instant,
    pub elapsed: Option<Duration>,
}

pub struct Totals {
    pub passed: usize,
    pub failed: usize,
    pub not_run: usize,
}

impl Run {
    pub fn running(&self) -> bool {
        self.elapsed.is_none()
    }

    pub fn totals(&self) -> Totals {
        let count = |f: &dyn Fn(&Done) -> bool| self.steps.iter().filter(|s| s.done.as_ref().is_some_and(f)).count();
        let skipped = count(&|d| d.skipped);
        let (passed, failed) = (count(&|d| !d.skipped && d.passed()), count(&|d| !d.skipped && !d.passed()));
        Totals { passed, failed, not_run: self.steps.len() - passed - failed - skipped }
    }

    pub fn finish(&mut self) {
        self.elapsed.get_or_insert(self.started.elapsed());
    }

    pub fn report(&self) -> Value {
        let t = self.totals();
        json!({
            "name": self.title,
            "result": if t.failed > 0 { "failed" } else if t.passed == 0 { "nothing ran" } else { "passed" },
            "passed": t.passed, "failed": t.failed, "not_run": t.not_run,
            "time_ms": self.elapsed.unwrap_or_else(|| self.started.elapsed()).as_millis() as u64,
            "steps": self.steps.iter().map(|s| match &s.done {
                None => json!({"request": s.path, "result": "not run"}),
                Some(d) => {
                    let mut v = json!({"request": s.path, "result": if d.skipped { "skipped" } else if d.passed() { "passed" } else { "failed" }});
                    if let Some(n) = d.status {
                        v["status"] = n.into();
                    }
                    if let Some(t) = d.time {
                        v["time_ms"] = (t.as_millis() as u64).into();
                    }
                    if let Some(e) = &d.error {
                        v["error"] = e.clone().into();
                    }
                    if !d.tests.is_empty() {
                        v["tests"] = d.tests.iter().map(|t| json!({"name": t.name, "status": format!("{:?}", t.status).to_lowercase(), "error": t.error})).collect();
                    }
                    v
                }
            }).collect::<Value>(),
        })
    }
}

/// As requests HTTP de uma suíte ou pasta, em ordem e sem repetir.
pub fn expand(ws: &Workspace, source: Uuid) -> Vec<Uuid> {
    let folder = [source];
    let steps: &[Uuid] = ws.suites.iter().find(|s| s.id == source).map_or(&folder, |s| &s.steps);
    let mut out = vec![];
    for node in steps.iter().filter_map(|id| ws.node(*id)) {
        node.request_ids(&mut out);
    }
    let mut seen = HashSet::new();
    out.retain(|id| seen.insert(*id) && ws.current(*id).is_some_and(|r| r.protocol != Protocol::WebSocket));
    out
}

impl App {
    pub(super) fn start_run(&mut self, source: Uuid, env: Option<Uuid>) -> Result<(), String> {
        if self.run.as_ref().is_some_and(Run::running) {
            return Err(tr!("Other tests are still running", "Outros testes ainda estão rodando").into());
        }
        let suite = self.ws.suites.iter().find(|s| s.id == source);
        let title = suite.map(|s| s.name.clone()).or_else(|| self.ws.node(source).map(|n| n.name().to_owned())).unwrap_or_default();
        let stop_on_failure = suite.is_some_and(|s| s.stop_on_failure);
        let steps = expand(&self.ws, source);
        self.begin(Run { source, title, steps: self.steps(&steps), env, stop_on_failure, at: 0, sent: None, started: Instant::now(), elapsed: None })
    }

    /// Todas as requests salvas, para quem roda um arquivo exportado inteiro.
    pub(super) fn start_run_all(&mut self, env: Option<Uuid>) -> Result<(), String> {
        let mut ids = vec![];
        self.ws.items.iter().for_each(|n| n.request_ids(&mut ids));
        ids.retain(|id| self.ws.request(*id).is_some_and(|r| r.protocol != Protocol::WebSocket));
        let steps = self.steps(&ids);
        self.begin(Run { source: Uuid::nil(), title: "Requester".into(), steps, env, stop_on_failure: false, at: 0, sent: None, started: Instant::now(), elapsed: None })
    }

    fn steps(&self, ids: &[Uuid]) -> Vec<Step> {
        ids.iter().map(|id| Step { id: *id, path: super::llm::path(&self.ws, *id), done: None }).collect()
    }

    fn begin(&mut self, run: Run) -> Result<(), String> {
        if run.steps.is_empty() {
            return Err(tr!("There are no HTTP requests to test here", "Não há requests HTTP para testar aqui").into());
        }
        self.run = Some(run);
        Ok(())
    }

    pub(super) fn stop_run(&mut self) {
        if let Some(run) = self.run.as_mut().filter(|r| r.running()) {
            if run.sent.is_some()
                && let Some(s) = self.responses.get_mut(&run.steps[run.at].id)
            {
                s.cancel();
            }
            run.finish();
        }
    }

    pub(super) fn advance_run(&mut self, ctx: &egui::Context) {
        let Some(mut run) = self.run.take() else { return };
        while run.running() {
            let Some(step) = run.steps.get_mut(run.at) else {
                run.finish();
                break;
            };
            let id = step.id;
            let busy = self.responses.get(&id).is_some_and(|s| s.busy());
            match run.sent {
                // A pessoa, ou um `$response`, pode estar enviando esta mesma request.
                None if busy => break,
                None => {
                    self.within(run.env, |app| app.send_as(ctx, id, true));
                    run.sent = Some(Instant::now());
                    ctx.request_repaint();
                }
                Some(at) if busy && at.elapsed() < STEP_LIMIT => break,
                Some(_) => {
                    let mut done = match self.responses.get_mut(&id) {
                        Some(s) => {
                            let mut done = s.outcome();
                            if busy {
                                s.cancel();
                                done.error = Some(trf!("did not finish in {}", "não terminou em {}", duration(STEP_LIMIT)));
                            }
                            done
                        }
                        None => Done { error: Some(tr!("the request no longer exists", "a request não existe mais").into()), ..Default::default() },
                    };
                    if let (true, None, Some(status)) = (done.tests.is_empty(), &done.error, done.status) {
                        // No gRPC só o 0 é sucesso.
                        let grpc = status < 100;
                        let ok = if grpc { status == 0 } else { status < 400 };
                        done.tests.push(Test {
                            name: if grpc { tr!("No tests here, so the status must be 0 (OK)", "Sem testes aqui, então o status deve ser 0 (OK)") } else { tr!("No tests here, so the status must be below 400", "Sem testes aqui, então o status deve ser menor que 400") }.into(),
                            status: if ok { Status::Passed } else { Status::Failed },
                            error: if ok { String::new() } else { trf!("got {status}", "veio {status}") },
                        });
                    } else if done.status.is_none() && done.error.is_none() && !done.skipped {
                        done.error = Some(tr!("cancelled", "cancelada").into());
                    }
                    let stop = run.stop_on_failure && !done.passed();
                    step.done = Some(done);
                    (run.at, run.sent) = (run.at + 1, None);
                    if stop {
                        run.finish();
                    }
                    ctx.request_repaint();
                }
            }
        }
        self.run = Some(run);
    }
}

// ---------------------------------------------------------------- tela

/// Lista na barra lateral.
pub fn list(ui: &mut Ui, ws: &Workspace, needle: &str, actions: &mut Vec<Action>) {
    let p = pal(ui);
    if ws.suites.is_empty() {
        let text = tr!(
            "A suite runs several requests in order and shows what passed. Each request says what to expect in its Tests tab. To test a folder, right-click it and choose “Run tests”.",
            "Uma suíte roda várias requests em ordem e mostra o que passou. Cada request diz o que esperar na aba Testes. Para testar uma pasta, clique nela com o botão direito e escolha “Rodar testes”."
        );
        kit::empty(ui, icon::FLASK, tr!("No suites yet", "Nenhuma suíte ainda"), text);
        return;
    }
    ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        for s in ws.suites.iter().filter(|s| s.name.to_lowercase().contains(needle)) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if icon_button(ui, icon::PLAY, &trf!("Run “{}”", "Rodar “{}”", s.name)).clicked() {
                    actions.push(Action::RunTests(s.id));
                }
                let r = kit::row(ui, false, egui::Sense::click(), &s.name);
                kit::cut_text(ui, r.rect.left_center() + vec2(8.0, 0.0), r.rect.right() - 8.0, &s.name, 14.0, p.text);
                if r.clicked() {
                    actions.push(Action::OpenSuite(s.id));
                }
                r.context_menu(|ui| {
                    if ui.button(RichText::new(tr!("Delete suite", "Excluir suíte")).color(p.red)).clicked() {
                        actions.push(Action::DeleteSuite(s.id));
                    }
                });
            });
        }
    });
}

/// Janela de uma suíte, ou dos testes de uma pasta.
pub fn dialog(ui: &mut Ui, ws: &mut Workspace, id: Uuid, search: &mut String, run: Option<&Run>, actions: &mut Vec<Action>, close: &mut bool) -> bool {
    let screen = ui.ctx().content_rect().size();
    let height = (screen.y - 210.0).clamp(240.0, 560.0);
    let mut changed = false;
    let run = run.filter(|r| r.source == id);
    let running = run.is_some_and(Run::running);
    let index = ws.suites.iter().position(|s| s.id == id);
    kit::width(ui, if index.is_some() { kit::Size::L } else { kit::Size::M });
    match index {
        Some(_) => kit::title(ui, tr!("Test suite", "Suíte de testes"), close),
        None => {
            let name = ws.node(id).map(|n| n.name().to_owned()).unwrap_or_default();
            kit::title(ui, &trf!("Tests of “{name}”", "Testes de “{name}”"), close);
        }
    };
    ui.horizontal(|ui| {
        if let Some(i) = index {
            let suite = &mut ws.suites[i];
            let r = ui.add(kit::field(ui, &mut suite.name, tr!("Name", "Nome")).desired_width(300.0));
            named(&r, tr!("Suite name", "Nome da suíte"));
            changed |= r.changed();
            changed |= ui.checkbox(&mut suite.stop_on_failure, tr!("Stop at the first failure", "Parar na primeira falha")).changed();
        } else if ui.button(tr!("Save as a suite", "Salvar como suíte")).clicked() {
            actions.push(Action::SuiteFrom(id));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if running {
                if kit::action(ui, icon::STOP, tr!("Stop", "Parar")).clicked() {
                    actions.push(Action::StopTests);
                }
            } else if kit::primary(ui, tr!("Run tests", "Rodar testes")).clicked() {
                actions.push(Action::RunTests(id));
            }
            let env = ws.active_environment().map_or(tr!("No environment", "Sem ambiente").to_owned(), |e| trf!("Environment: {}", "Ambiente: {}", e.name));
            ui.label(RichText::new(env).small().color(pal(ui).muted));
        });
    });
    ui.add_space(8.0);
    match index {
        Some(i) => {
            ui.horizontal_top(|ui| {
                let width = ui.available_width() * 0.42;
                ui.allocate_ui_with_layout(vec2(width, height), egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.set_width(width);
                    changed |= steps(ui, ws, i, search, height);
                });
                ui.separator();
                ui.vertical(|ui| results(ui, run, height, actions, close));
            });
        }
        None => results(ui, run, height, actions, close),
    }
    changed
}

fn steps(ui: &mut Ui, ws: &mut Workspace, index: usize, search: &mut String, height: f32) -> bool {
    let p = pal(ui);
    let steps = ws.suites[index].steps.clone();
    let mut new = steps.clone();
    kit::section(ui, tr!("Runs in this order", "Roda nesta ordem"));
    ScrollArea::vertical().id_salt("passos").max_height(height * 0.45).min_scrolled_height(height * 0.45).auto_shrink([false, false]).show(ui, |ui| {
        if steps.is_empty() {
            ui.label(RichText::new(tr!("Choose requests or folders below.", "Escolha requests ou pastas abaixo.")).color(p.muted));
        }
        for (i, id) in steps.iter().enumerate() {
            let Some(node) = ws.node(*id) else { continue };
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if icon_button(ui, icon::X, &trf!("Remove “{}”", "Remover “{}”", node.name())).clicked() {
                        new.retain(|s| s != id);
                    }
                    if ui.add_enabled_ui(i + 1 < steps.len(), |ui| icon_button(ui, icon::ARROW_DOWN, tr!("Move down", "Descer"))).inner.clicked() {
                        new.swap(i, i + 1);
                    }
                    if ui.add_enabled_ui(i > 0, |ui| icon_button(ui, icon::ARROW_UP, tr!("Move up", "Subir"))).inner.clicked() {
                        new.swap(i - 1, i);
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| label(ui, ws, node));
                });
            });
        }
    });
    ui.add_space(6.0);
    kit::section(ui, tr!("Add", "Adicionar"));
    kit::search(ui, search, tr!("Filter requests and folders", "Filtrar requests e pastas"), tr!("Filter what to add", "Filtrar o que adicionar"), f32::INFINITY);
    fn all<'a>(items: &'a [Node], out: &mut Vec<&'a Node>) {
        for n in items {
            match n {
                Node::Folder(f) => {
                    out.push(n);
                    all(&f.items, out);
                }
                Node::Request(r) if r.protocol != Protocol::WebSocket => out.push(n),
                Node::Request(_) => {}
            }
        }
    }
    let mut nodes = vec![];
    all(&ws.items, &mut nodes);
    let needle = search.trim().to_lowercase();
    nodes.retain(|n| !steps.contains(&n.id()) && (needle.is_empty() || super::llm::path(ws, n.id()).to_lowercase().contains(&needle)));
    let left = (height - (ui.cursor().top() - ui.min_rect().top())).max(80.0);
    ScrollArea::vertical().id_salt("adicionar").max_height(left).min_scrolled_height(left).auto_shrink([false, false]).show_rows(ui, kit::CONTROL, nodes.len(), |ui, range| {
        for n in &nodes[range] {
            ui.horizontal(|ui| {
                if icon_button(ui, icon::PLUS, &trf!("Add “{}”", "Adicionar “{}”", n.name())).clicked() {
                    new.push(n.id());
                }
                label(ui, ws, n);
            });
        }
    });
    let changed = new != steps;
    ws.suites[index].steps = new;
    changed
}

fn label(ui: &mut Ui, ws: &Workspace, node: &Node) {
    let p = pal(ui);
    let parents: Vec<_> = ws.ancestors(node.id()).iter().map(|f| f.name.as_str()).collect();
    match node {
        Node::Folder(_) => ui.label(RichText::new(icon::FOLDER).size(kit::ICON).color(p.muted)),
        Node::Request(r) => kit::tag(ui, &super::sidebar::tag(r), super::sidebar::tag_color(r, p)),
    };
    ui.add(egui::Label::new(node.name()).truncate()).on_hover_text(parents.join(" / "));
}

fn results(ui: &mut Ui, run: Option<&Run>, height: f32, actions: &mut Vec<Action>, close: &mut bool) {
    let p = pal(ui);
    let Some(run) = run else {
        ui.label(RichText::new(tr!("The results show up here.", "Os resultados aparecem aqui.")).color(p.muted));
        ui.allocate_space(vec2(ui.available_width(), height - 30.0));
        return;
    };
    let t = run.totals();
    ui.horizontal(|ui| {
        ui.label(RichText::new(trf!("{} passed", "{} passaram", t.passed)).strong().color(p.green));
        if t.failed > 0 {
            ui.label(RichText::new(trf!("{} failed", "{} falharam", t.failed)).strong().color(p.red));
        }
        if t.not_run > 0 {
            let text = if run.running() { trf!("{} to go", "faltam {}", t.not_run) } else { trf!("{} not run", "{} não rodaram", t.not_run) };
            ui.label(RichText::new(text).color(p.muted));
        }
        ui.label(RichText::new(duration(run.elapsed.unwrap_or_else(|| run.started.elapsed()))).color(p.muted));
        if run.running() {
            ui.spinner();
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
    });
    ui.add_space(4.0);
    ScrollArea::vertical().id_salt("resultados").max_height(height - 30.0).min_scrolled_height(height - 30.0).auto_shrink([false, false]).show(ui, |ui| {
        for (i, s) in run.steps.iter().enumerate() {
            let (mark, color) = match &s.done {
                Some(d) if d.skipped => (tr!("SKIP", "PULADO"), p.muted),
                Some(d) if d.passed() => (tr!("PASS", "PASSOU"), p.green),
                Some(_) => (tr!("FAIL", "FALHOU"), p.red),
                None if run.running() && run.at == i => ("…", p.accent),
                None => ("", p.muted),
            };
            ui.horizontal(|ui| {
                ui.add_sized([56.0, 20.0], egui::Label::new(RichText::new(mark).small().strong().color(color)));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(d) = &s.done {
                        if let Some(time) = d.time {
                            ui.label(RichText::new(duration(time)).small().color(p.muted));
                        }
                        if let Some(n) = d.status {
                            ui.label(RichText::new(n.to_string()).small().strong().color(p.status(n)));
                        }
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        let r = ui.add(egui::Button::new(&s.path).frame(false).truncate() /* guideline: link */).on_hover_text(tr!("Open the request and its response", "Abrir a request e a sua resposta"));
                        if r.clicked() {
                            actions.push(Action::Open(s.id));
                            *close = true;
                        }
                    });
                });
            });
            let Some(d) = &s.done else { continue };
            let line = |ui: &mut Ui, text: &str, color| {
                ui.horizontal_top(|ui| {
                    ui.add_space(64.0);
                    ui.add(egui::Label::new(RichText::new(text).small().color(color)).wrap());
                });
            };
            if let Some(e) = &d.error {
                line(ui, e, p.red);
            }
            for t in &d.tests {
                match t.status {
                    Status::Passed => line(ui, &format!("{} {}", icon::CHECK, t.name), p.muted),
                    Status::Skipped => line(ui, &format!("– {}", t.name), p.muted),
                    Status::Failed => line(ui, &format!("{} {}: {}", icon::X, t.name, t.error), p.red),
                }
            }
        }
    });
}
