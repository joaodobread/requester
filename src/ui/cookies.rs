//! Ver, editar e apagar os cookies um a um.

use super::Action;
use super::kit::{self, Size, icon};
use super::widgets::pal;
use crate::cookies::Entry;
use egui::{RichText, ScrollArea, Ui, vec2};

type Key = (String, String, String);

#[derive(Default)]
pub struct View {
    /// Lida do motor a cada quadro, para mostrar o que acabou de chegar.
    pub list: Vec<Entry>,
    search: String,
    /// O valor sendo editado, até sair do campo.
    editing: Option<(Key, String)>,
}

pub fn dialog(ui: &mut Ui, view: &mut View, enabled: bool, actions: &mut Vec<Action>, close: &mut bool) {
    let window = ui.ctx().content_rect().size();
    kit::width(ui, Size::L);
    kit::title(ui, tr!("Cookies", "Cookies"), close);
    let p = pal(ui);
    if !enabled {
        kit::note(ui, kit::Tone::Warning, tr!("Keeping cookies is off in the settings: requests neither keep nor send them.", "Guardar cookies está desligado nas configurações: as requests não guardam nem enviam cookies."));
    }
    kit::help(ui, tr!("What the servers set, kept until the app closes. A new value goes out on the next request.", "O que os servidores definiram, guardado até fechar o app. Um valor novo vai na próxima request."));
    ui.add_space(4.0);
    kit::search(ui, &mut view.search, tr!("Filter by domain, name or value", "Filtrar por domínio, nome ou valor"), tr!("Filter cookies", "Filtrar cookies"), 320.0);
    ui.add_space(4.0);
    let height = (window.y - 300.0).max(140.0);
    let needle = view.search.trim().to_lowercase();
    let shown: Vec<&Entry> = view.list.iter().filter(|c| needle.is_empty() || [&c.domain, &c.name, &c.value].iter().any(|t| t.to_lowercase().contains(&needle))).collect();
    if view.list.is_empty() {
        ui.allocate_ui(vec2(ui.available_width(), height), |ui| {
            kit::empty(ui, icon::COOKIE, tr!("No cookies", "Nenhum cookie"), tr!("When a server sends Set-Cookie, the cookie shows up here.", "Quando um servidor manda Set-Cookie, o cookie aparece aqui."));
        });
    } else if shown.is_empty() {
        ui.label(RichText::new(tr!("Nothing found", "Nada encontrado")).color(p.muted));
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let mut done: Option<(Key, String)> = None;
    if !shown.is_empty() {
        ScrollArea::vertical().max_height(height).min_scrolled_height(height).auto_shrink([false, true]).show(ui, |ui| {
            egui::Grid::new("cookies").num_columns(5).striped(true).spacing(vec2(14.0, 4.0)).min_row_height(kit::CONTROL).show(ui, |ui| {
                for (i, c) in shown.iter().enumerate() {
                    let key = c.key();
                    let mut place = if c.subdomains { format!(".{}", c.domain) } else { c.domain.clone() };
                    if c.path != "/" {
                        place.push_str(&c.path);
                    }
                    let tip = if c.subdomains { tr!("Also for its subdomains", "Também para os subdomínios") } else { tr!("Only for this host", "Só para este endereço") };
                    ui.label(RichText::new(place).color(p.muted)).on_hover_text(tip);
                    ui.label(RichText::new(&c.name).monospace().color(p.blue));

                    let editing = view.editing.as_ref().is_some_and(|(k, _)| *k == key);
                    let mut text = if editing { view.editing.as_ref().map(|(_, v)| v.clone()).unwrap_or_default() } else { c.value.clone() };
                    let field = kit::field(ui, &mut text, "").font(egui::TextStyle::Monospace).id_salt(("valor do cookie", i));
                    // Numa grade, o campo encolheria até a largura da coluna no quadro anterior.
                    let r = ui.add_sized([420.0, kit::CONTROL], field);
                    let r = if c.value.len() > 40 { r.on_hover_text(&c.value) } else { r };
                    if r.changed() || (r.has_focus() && !editing) {
                        view.editing = Some((key.clone(), text.clone()));
                    }
                    if r.lost_focus() && editing {
                        done = view.editing.take();
                    }

                    let mut when = match c.expires {
                        None => tr!("Session", "Sessão").to_owned(),
                        Some(t) => left(t - now),
                    };
                    for (on, flag) in [(c.secure, "Secure"), (c.http_only, "HttpOnly")] {
                        if on {
                            when.push_str(" · ");
                            when.push_str(flag);
                        }
                    }
                    ui.label(RichText::new(when).small().color(p.muted));

                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        if kit::icon_button(ui, icon::COPY, tr!("Copy the value", "Copiar o valor")).clicked() {
                            ui.ctx().copy_text(c.value.clone());
                            actions.push(Action::Toast(trf!("{} copied", "{} copiado", c.name)));
                        }
                        if kit::icon_button(ui, icon::TRASH, &trf!("Delete {}", "Apagar {}", c.name)).clicked() {
                            actions.push(Action::DeleteCookie(key.clone()));
                        }
                    });
                    ui.end_row();
                }
            });
        });
    }
    if let Some((key, value)) = done
        && view.list.iter().any(|c| c.key() == key && c.value != value)
    {
        actions.push(Action::SetCookie(key, value));
    }
    kit::footer(ui, |ui| {
        if !view.list.is_empty() && kit::danger(ui, tr!("Delete all", "Apagar todos")).clicked() {
            actions.push(Action::ClearCookies);
        }
    });
}

/// Quanto falta para expirar.
fn left(secs: i64) -> String {
    match secs {
        ..60 => tr!("Expires in a minute", "Expira em um minuto").into(),
        ..3600 => trf!("Expires in {} min", "Expira em {} min", secs / 60),
        ..172_800 => trf!("Expires in {} h", "Expira em {} h", (secs + 1800) / 3600),
        _ => trf!("Expires in {} days", "Expira em {} dias", secs / 86_400),
    }
}
