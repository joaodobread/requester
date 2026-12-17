//! Sincronização na interface: quando rodar, o que mostrar e como resolver conflitos.

use super::kit::{self, icon};
use super::widgets::{named, pal};
use super::{Action, App};
use crate::model::Workspace;
use crate::sync::merge::{self, Conflict, Side};
use crate::sync::{self, Choices, Done, Failure, Snapshot, SyncConfig, git};
use egui::{RichText, ScrollArea, Ui};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

/// Espera depois da última mudança, para juntar várias em um envio só.
const AFTER_CHANGE: Duration = Duration::from_secs(5);
const CHECK_EVERY: Duration = Duration::from_secs(300);

#[derive(Default)]
pub struct State {
    job: Option<(Snapshot, Receiver<Result<Done, Failure>>)>,
    /// Como o repositório estava na última sincronização desta sessão.
    synced: Option<Snapshot>,
    due: Option<Instant>,
    checked: Option<Instant>,
    pub problem: Option<Failure>,
}

impl State {
    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    pub fn changed(&mut self) {
        self.due = Some(Instant::now() + AFTER_CHANGE);
    }

    pub fn forget(&mut self) {
        *self = Self::default();
    }
}

impl App {
    pub(super) fn start_sync(&mut self, ctx: &egui::Context, choices: Choices) {
        let Some(config) = self.ws.sync.clone().filter(|_| !self.sync.busy() && self.storage.writable()) else { return };
        let mine = sync::export(&self.ws);
        let dir = self.storage.path().with_file_name("sync.git");
        let (tx, rx) = channel();
        self.sync.job = Some((mine.clone(), rx));
        self.sync.problem = None;
        self.sync.due = None;
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(git::sync(&dir, &config, &mine, &choices));
            ctx.request_repaint();
        });
    }

    pub(super) fn poll_sync(&mut self, ctx: &egui::Context) {
        if self.ws.sync.is_none() {
            return;
        }
        let result = match &self.sync.job {
            Some((_, rx)) => match rx.try_recv() {
                Ok(r) => Some(r),
                Err(std::sync::mpsc::TryRecvError::Empty) => None,
                Err(_) => Some(Err(Failure::Error(tr!("The sync stopped unexpectedly", "A sincronização parou de repente").into()))),
            },
            None => None,
        };
        if let Some(result) = result
            && let Some((sent, _)) = self.sync.job.take()
        {
            self.sync.checked = Some(Instant::now());
            let outcome = result.and_then(|done| self.finish_sync(&sent, done).map_err(Failure::Error));
            if let Err(e) = outcome {
                if matches!(e, Failure::Conflicts(_)) {
                    self.toast(tr!("The same thing changed on two computers. Click “Conflicts” to choose.", "A mesma coisa mudou em dois computadores. Clique em “Conflitos” para escolher."), true);
                }
                self.sync.problem = Some(e);
            }
        }
        self.auto_sync(ctx);
    }

    /// Só muda os dados se tudo deu certo, e grava no disco na mesma hora.
    fn finish_sync(&mut self, sent: &Snapshot, done: Done) -> Result<(), String> {
        let first = self.ws.sync.as_ref().is_some_and(|c| c.base.is_none());
        let now = sync::export(&self.ws);
        // Algo pode ter sido salvo enquanto o git trabalhava: vale o daqui, e vai no próximo envio.
        let all_mine: Choices = now.keys().map(|p| (p.clone(), Side::Mine)).collect();
        let files = if now == *sent { done.files.clone() } else { merge::files(sent, &now, &done.files, &all_mine).files };
        if files != now {
            if first {
                self.storage.backup(&self.ws, "workspace.before-sync.json").map_err(|e| e.to_string())?;
            }
            sync::apply(&mut self.ws, &files)?;
            self.toast(tr!("Changes from the repository received", "Mudanças do repositório recebidas"), false);
        }
        if let Some(c) = &mut self.ws.sync {
            c.base = Some(done.commit);
            c.last = Some(chrono::Local::now());
        }
        self.sync.synced = Some(done.files);
        self.dirty_since.get_or_insert_with(Instant::now);
        self.save_now();
        if files != *self.sync.synced.get_or_insert_default() {
            self.sync.changed();
        }
        if first {
            let missing = sync::missing_secrets(&self.ws);
            if !missing.is_empty() {
                self.toast(trf!("Secret variables to fill in on this computer: {}. See the list in “Sync”.", "Variáveis secretas a preencher neste computador: {}. Veja a lista em “Sync”.", missing.len()), false);
            }
        }
        Ok(())
    }

    fn auto_sync(&mut self, ctx: &egui::Context) {
        if !self.ws.sync.as_ref().is_some_and(|c| c.auto && c.base.is_some()) {
            return;
        }
        // Um conflito espera a pessoa; erro de rede, só a próxima hora marcada.
        if self.sync.busy() || matches!(self.sync.problem, Some(Failure::Conflicts(_) | Failure::Public)) {
            return;
        }
        let periodic = self.sync.checked.map_or(Duration::ZERO, |c| CHECK_EVERY.saturating_sub(c.elapsed()));
        if periodic.is_zero() {
            return self.start_sync(ctx, Choices::new());
        }
        ctx.request_repaint_after(periodic);
        if let Some(due) = self.sync.due {
            let left = due.saturating_duration_since(Instant::now());
            if !left.is_zero() {
                ctx.request_repaint_after(left);
                return;
            }
            self.sync.due = None;
            // Rascunhos, abas e histórico também gravam no disco, mas não são sincronizados.
            if self.sync.synced.as_ref() != Some(&sync::export(&self.ws)) {
                self.start_sync(ctx, Choices::new());
            }
        }
    }
}

pub fn button(ui: &mut Ui, ws: &Workspace, state: &State) -> bool {
    let p = pal(ui);
    let (text, color, tip) = match (&ws.sync, &state.problem) {
        (None, _) => ("Sync", p.text, tr!("Use the same data on another computer, through a git repository", "Usar os mesmos dados em outro computador, por um repositório git").to_owned()),
        _ if state.busy() => (tr!("Syncing…", "Sincronizando…"), p.muted, String::new()),
        (_, Some(Failure::Conflicts(_))) => (tr!("Conflicts", "Conflitos"), p.red, tr!("The same thing changed on two computers", "A mesma coisa mudou em dois computadores").into()),
        (_, Some(Failure::Public)) => (tr!("Sync paused", "Sync pausado"), p.orange, tr!("The repository is public", "O repositório é público").into()),
        (_, Some(Failure::Error(e))) => (tr!("Sync failed", "Sync falhou"), p.orange, e.clone()),
        (Some(c), None) => (tr!("Synced", "Sincronizado"), p.green, last(c)),
    };
    // Só um problema merece texto; o resto o ícone conta.
    let quiet = ws.sync.is_none() || state.busy() || state.problem.is_none();
    if quiet {
        let mark = if ws.sync.is_some() && !state.busy() { icon::CLOUD_CHECK } else { icon::CLOUD_ARROW_UP };
        let r = kit::icon_button_in(ui, mark, text, if ws.sync.is_none() { p.muted } else { color });
        return if tip.is_empty() { r } else { r.on_hover_text(tip) }.clicked();
    }
    let r = kit::action_in(ui, icon::CLOUD_WARNING, text, color);
    r.on_hover_text(tip).clicked()
}

fn last(c: &SyncConfig) -> String {
    match c.last {
        Some(t) => trf!("Last sync: {}", "Última sincronização: {}", t.format(tr!("%b %-d %H:%M", "%d/%m %H:%M"))),
        None => tr!("Not synced yet", "Ainda não sincronizado").into(),
    }
}

#[derive(Default)]
pub struct Form {
    url: String,
    choices: Choices,
}

pub fn dialog(ui: &mut Ui, ws: &mut Workspace, state: &State, form: &mut Form, actions: &mut Vec<Action>, close: &mut bool) -> bool {
    kit::width(ui, kit::Size::M);
    kit::title(ui, tr!("Sync through GitHub", "Sincronizar pelo GitHub"), close);
    match &state.problem {
        Some(Failure::Conflicts(list)) if !state.busy() => {
            conflicts(ui, list, form, actions);
            false
        }
        _ if ws.sync.as_ref().is_some_and(|c| c.base.is_some()) => connected(ui, ws, state, actions),
        _ => connect(ui, ws, state, form, actions),
    }
}

fn problem(ui: &mut Ui, state: &State) {
    if let Some(Failure::Error(e)) = &state.problem {
        ui.label(RichText::new(e).color(pal(ui).red));
    }
}

fn connect(ui: &mut Ui, ws: &mut Workspace, state: &State, form: &mut Form, actions: &mut Vec<Action>) -> bool {
    let p = pal(ui);
    for line in [
        tr!("1. Create an empty private repository, just for this.", "1. Crie um repositório privado e vazio, só para isto."),
        tr!("2. Paste its address here, and do the same on the other computer.", "2. Cole o endereço aqui e faça o mesmo no outro computador."),
    ] {
        ui.label(line);
    }
    ui.hyperlink_to(tr!("Create a repository on GitHub", "Criar um repositório no GitHub"), "https://github.com/new?name=requester-data&visibility=private");
    ui.add_space(6.0);
    if form.url.is_empty()
        && let Some(c) = &ws.sync
    {
        form.url.clone_from(&c.url);
    }
    let r = ui.add_enabled(
        !state.busy(),
        kit::field(ui, &mut form.url, tr!("you/requester-data", "voce/requester-data")),
    );
    named(&r, tr!("Repository", "Repositório"));
    ui.add_space(4.0);
    let about = tr!(
        "Folders, requests, environments and scripts are sent. Passwords, tokens and secret variables stay on this computer: the lock marks them in the variable tables. Bodies and scripts go exactly as they are, so don't write secrets directly in them.",
        "Vão pastas, requests, ambientes e scripts. Senhas, tokens e variáveis secretas ficam neste computador: o cadeado as marca nas tabelas de variáveis. Corpos e scripts vão exatamente como estão, então não escreva segredos direto neles."
    );
    ui.label(RichText::new(about).small().color(p.muted));
    problem(ui, state);
    let public = state.problem == Some(Failure::Public);
    if public {
        ui.label(RichText::new(tr!("This repository is public: anyone can read your requests. Make it private on GitHub and try again.", "Esse repositório é público: qualquer pessoa pode ler suas requests. Torne-o privado no GitHub e tente de novo.")).color(p.red));
    }
    let mut start = None;
    let mut gave_up = false;
    kit::footer(ui, |ui| {
        let ready = !form.url.trim().is_empty() && !state.busy();
        let label = if state.busy() { tr!("Connecting…", "Conectando…") } else { tr!("Connect", "Conectar") };
        if ui.add_enabled_ui(ready, |ui| kit::primary(ui, label).clicked()).inner {
            start = Some(false);
        }
        if public && kit::danger(ui, tr!("Use it even though it is public", "Usar mesmo sendo público")).clicked() {
            start = Some(true);
        }
        if ws.sync.is_some() && !state.busy() && ui.button(tr!("Give up", "Desistir")).clicked() {
            ws.sync = None;
            form.url.clear();
            actions.push(Action::SyncForget);
            gave_up = true;
        }
    });
    if gave_up {
        return true;
    }
    if let Some(allow_public) = start {
        ws.sync = Some(SyncConfig { url: form.url.trim().to_owned(), allow_public, ..Default::default() });
        actions.push(Action::SyncNow(Choices::new()));
        return true;
    }
    false
}

fn connected(ui: &mut Ui, ws: &mut Workspace, state: &State, actions: &mut Vec<Action>) -> bool {
    let p = pal(ui);
    let missing = sync::missing_secrets(ws);
    let Some(config) = &mut ws.sync else { return false };
    let mut changed = false;
    ui.label(RichText::new(&config.url).monospace());
    ui.label(RichText::new(if state.busy() { tr!("Syncing…", "Sincronizando…").to_owned() } else { last(config) }).color(p.muted));
    problem(ui, state);
    ui.add_space(6.0);
    changed |= ui.checkbox(&mut config.auto, tr!("Sync automatically, after saving and every 5 minutes", "Sincronizar sozinho, depois de salvar e a cada 5 minutos")).changed();
    if !missing.is_empty() {
        ui.add_space(6.0);
        ui.label(tr!("Secret variables without a value on this computer:", "Variáveis secretas sem valor neste computador:"));
        ScrollArea::vertical().max_height(120.0).show(ui, |ui| {
            for m in &missing {
                ui.label(RichText::new(format!("{} {m}", icon::LOCK_SIMPLE)).color(p.orange));
            }
        });
    }
    let mut disconnect = false;
    kit::footer(ui, |ui| {
        if ui.add_enabled_ui(!state.busy(), |ui| kit::primary(ui, tr!("Sync now", "Sincronizar agora")).clicked()).inner {
            actions.push(Action::SyncNow(Choices::new()));
        }
        let tip = tr!("Your data stays here and in the repository", "Seus dados continuam aqui e no repositório");
        disconnect = ui.add_enabled(!state.busy(), egui::Button::new(tr!("Disconnect", "Desconectar"))).on_hover_text(tip).clicked();
    });
    if disconnect {
        ws.sync = None;
        actions.push(Action::SyncForget);
        changed = true;
    }
    changed
}

fn conflicts(ui: &mut Ui, list: &[Conflict], form: &mut Form, actions: &mut Vec<Action>) {
    let p = pal(ui);
    ui.label(tr!("These changed here and on another computer. Which version stays?", "Estas mudaram aqui e em outro computador. Qual versão fica?"));
    ui.horizontal(|ui| {
        for (label, side) in [(tr!("All from here", "Todas daqui"), Side::Mine), (tr!("All from the other one", "Todas do outro"), Side::Theirs)] {
            if ui.button(label).clicked() {
                form.choices = list.iter().map(|c| (c.path.clone(), side)).collect();
            }
        }
    });
    let height = (ui.ctx().content_rect().height() - 300.0).clamp(120.0, 460.0);
    ScrollArea::vertical().max_height(height).min_scrolled_height(height).auto_shrink([false, true]).show(ui, |ui| {
        for c in list {
            ui.separator();
            ui.label(RichText::new(&c.name).strong());
            let chosen = form.choices.get(&c.path).copied();
            for (label, side) in [(tr!("This computer", "Este computador"), Side::Mine), (tr!("Other computer", "Outro computador"), Side::Theirs)] {
                if ui.radio(chosen == Some(side), label).clicked() {
                    form.choices.insert(c.path.clone(), side);
                }
                for f in &c.fields {
                    let text = if side == Side::Mine { &f.mine } else { &f.theirs };
                    let mut short: String = text.chars().take(160).collect();
                    if short.len() < text.len() {
                        short.push('…');
                    }
                    ui.horizontal_wrapped(|ui| {
                        ui.add_space(22.0);
                        ui.label(RichText::new(format!("{}:", f.name)).small().color(p.muted));
                        ui.label(RichText::new(short).monospace().small()).on_hover_text(text);
                    });
                }
            }
        }
    });
    let ready = list.iter().all(|c| form.choices.contains_key(&c.path));
    if kit::footer(ui, |ui| ui.add_enabled_ui(ready, |ui| kit::primary(ui, tr!("Apply", "Aplicar")).clicked()).inner) {
        actions.push(Action::SyncNow(std::mem::take(&mut form.choices)));
    }
}
