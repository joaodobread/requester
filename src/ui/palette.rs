//! Busca do Ctrl+P: acha uma request, roda um comando do app ou recebe um cURL.

use super::kit::{self, CONTROL, icon};
use super::widgets::{named, pal};
use super::{Action, NewKind, sidebar};
use crate::curl;
use crate::model::*;
use egui::{Align2, Color32, Event, FontId, Key, Modifiers, RichText, ScrollArea, Sense, Ui, pos2, vec2};
use uuid::Uuid;

const REQUESTS: usize = 50;

#[derive(Default)]
pub struct State {
    text: String,
    selected: usize,
    opened: bool,
    /// O campo tem uma linha só; o comando colado fica inteiro aqui.
    pasted: Option<(String, String)>,
}

/// O que os comandos precisam saber da tela.
pub struct Now {
    pub sending: bool,
    pub folder: Option<Uuid>,
}

struct Item {
    group: &'static str,
    /// Ícone, ou a etiqueta da request.
    mark: Mark,
    text: String,
    detail: String,
    actions: Vec<Action>,
}

enum Mark {
    Icon(&'static str),
    Tag(String, Color32),
}

/// Minúsculas e sem acento, para “historico” achar “Histórico”.
pub fn fold(s: &str) -> String {
    let plain = |c: char| match c {
        'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'í' | 'ì' | 'î' | 'ï' => 'i',
        'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
        'ú' | 'ù' | 'û' | 'ü' => 'u',
        'ç' => 'c',
        'ñ' => 'n',
        c => c,
    };
    s.to_lowercase().chars().map(plain).collect()
}

/// Todas as palavras precisam aparecer. Vale mais no nome, e mais ainda no começo dele.
fn score(words: &[&str], name: &str, rest: &str) -> Option<i32> {
    let (name, rest) = (fold(name), fold(rest));
    let mut total = 0;
    for w in words {
        total += match name.find(w) {
            Some(0) => 40,
            Some(i) if !name[..i].ends_with(char::is_alphanumeric) => 30,
            Some(_) => 15,
            None if rest.contains(w) => 5,
            None => return None,
        };
    }
    Some(total * 100 / words.len().max(1) as i32 - name.len().min(99) as i32)
}

type Command = (&'static str, &'static str, &'static str, &'static str, Action);

fn commands(ws: &Workspace, now: &Now) -> Vec<Command> {
    let f = now.folder;
    let mut out: Vec<Command> = vec![
        (icon::GLOBE, "New HTTP request", "Nova request HTTP", "", Action::New(f, NewKind::Http)),
        (icon::GRAPH, "New GraphQL query", "Nova query GraphQL", "", Action::New(f, NewKind::GraphQl)),
        (icon::PLUGS_CONNECTED, "New WebSocket", "Novo WebSocket", "", Action::New(f, NewKind::WebSocket)),
        (icon::SHARE_NETWORK, "New gRPC request", "Nova request gRPC", "", Action::New(f, NewKind::Grpc)),
        (icon::FOLDER, "New folder", "Nova pasta", "", Action::NewFolder(f, None)),
        (icon::BRACKETS_CURLY, "New environment", "Novo ambiente", "", Action::NewEnvironment),
        (icon::FLASK, "New test suite", "Nova suíte de testes", "", Action::NewSuite),
        (icon::PLUS, "New…", "Novo…", keys!("N"), Action::AskNew(f)),
        (icon::PLUS, "New tab", "Nova aba", keys!("T"), Action::NewTab),
    ];
    if let Some(id) = ws.active_tab {
        out.push(if now.sending {
            (icon::STOP, "Cancel the request", "Cancelar a request", "", Action::Cancel(id))
        } else {
            (icon::PAPER_PLANE_RIGHT, "Send the request", "Enviar a request", keys!("Enter"), Action::Send(id))
        });
        if ws.drafts.contains_key(&id) {
            out.push((icon::FLOPPY_DISK, "Save the request", "Salvar a request", keys!("S"), Action::Save(id)));
        }
        out.push((icon::COPY, "Copy as cURL", "Copiar como cURL", "", Action::CopyCurl(id)));
        out.push((icon::X, "Close the tab", "Fechar a aba", keys!("W"), Action::Close(vec![id])));
        out.push((icon::X, "Close all tabs", "Fechar todas as abas", "", Action::Close(ws.open_tabs.clone())));
    }
    out.extend([
        (icon::BRACKETS_CURLY, "Edit environments and variables", "Editar ambientes e variáveis", keys!("E"), Action::Environments),
        (icon::TERMINAL_WINDOW, "Import cURL", "Importar cURL", keys!("I"), Action::ImportCurl),
        (icon::FILE_ARROW_DOWN, "Import a file (Swagger, Postman, Insomnia)", "Importar um arquivo (Swagger, Postman, Insomnia)", "", Action::ImportFile),
        (icon::FILE_CODE, "Import .proto files (gRPC, Protobuf)", "Importar arquivos .proto (gRPC, Protobuf)", "", Action::PickProtos { folder: false, request: None }),
        (icon::FILE_CODE, "Import a folder of .proto files", "Importar uma pasta de arquivos .proto", "", Action::PickProtos { folder: true, request: None }),
        (icon::FILE_CODE, "See the .proto files", "Ver os arquivos .proto", "", Action::Protos),
        (icon::LINK, "Import Swagger from an address", "Importar Swagger de um endereço", "", Action::AskImportUrl),
        (icon::UPLOAD_SIMPLE, "Export everything, Requester format", "Exportar tudo, formato Requester", "", Action::ExportBundle(None)),
        (icon::UPLOAD_SIMPLE, "Export requests, Postman format", "Exportar requests, formato Postman", "", Action::ExportPostman(None)),
        (icon::UPLOAD_SIMPLE, "Export requests, Insomnia format", "Exportar requests, formato Insomnia", "", Action::ExportInsomnia(None)),
        (icon::BOOK_OPEN, "Open the documentation of the requests", "Abrir a documentação das requests", "", Action::OpenDocs(None)),
        (icon::MAGIC_WAND, "See the value generators", "Ver os geradores de valores", "", Action::Variables),
        (icon::ARROWS_CLOCKWISE, "Sync through GitHub", "Sincronizar pelo GitHub", "", Action::AskSync),
        (icon::COLUMNS, "Response beside or below", "Resposta ao lado ou embaixo", "", Action::ToggleSplit),
        (icon::MOON, "Light or dark theme", "Tema claro ou escuro", "", Action::ToggleTheme),
        (icon::GEAR, "Settings", "Configurações", "", Action::Settings),
        (icon::DOWNLOAD_SIMPLE, "Look for a new version", "Procurar versão nova", "", Action::CheckUpdate),
        (icon::COOKIE, "See, edit and delete cookies", "Ver, editar e apagar cookies", "", Action::Cookies),
        (icon::COOKIE, "Clear cookies", "Apagar cookies", "", Action::ClearCookies),
    ]);
    out
}

fn items(ws: &Workspace, text: &str, raw: &str, now: &Now, p: &super::theme::Palette) -> Vec<Item> {
    let text = text.trim();
    if curl::looks_like_curl(raw) {
        return match curl::parse(raw) {
            Ok(parsed) => {
                let what = format!("{} {}", parsed.request.method, parsed.request.url);
                let request = Box::new(parsed.request);
                let open = |send| vec![Action::OpenDraft { request: request.clone(), warnings: parsed.warnings.clone(), send }];
                vec![
                    Item { group: "cURL", mark: Mark::Icon(icon::PAPER_PLANE_RIGHT), text: tr!("Send", "Enviar").into(), detail: what.clone(), actions: open(true) },
                    Item { group: "cURL", mark: Mark::Icon(icon::TERMINAL_WINDOW), text: tr!("Open without sending", "Abrir sem enviar").into(), detail: what, actions: open(false) },
                ]
            }
            Err(e) => vec![Item { group: "cURL", mark: Mark::Icon(icon::WARNING), text: trf!("Could not read the command: {e}", "Não entendi o comando: {e}"), detail: String::new(), actions: vec![] }],
        };
    }
    let request_item = |r: &Request| {
        let path: Vec<_> = ws.ancestors(r.id).iter().map(|f| f.name.as_str()).collect();
        Item {
            group: tr!("Requests", "Requests"),
            mark: Mark::Tag(sidebar::tag(r), sidebar::tag_color(r, p)),
            text: r.name.clone(),
            detail: path.join(" / "),
            actions: vec![Action::Open(r.id)],
        }
    };
    let command_item = |(icon, en, pt, keys, action): Command| Item { group: tr!("Commands", "Comandos"), mark: Mark::Icon(icon), text: tr!(en, pt).into(), detail: keys.into(), actions: vec![action] };
    if text.is_empty() {
        let recent = ws.open_tabs.iter().rev().filter(|id| ws.active_tab != Some(**id)).filter_map(|id| ws.current(*id)).take(5).map(request_item);
        return recent.chain(commands(ws, now).into_iter().map(command_item)).collect();
    }

    let mut out = vec![];
    let lower = text.to_lowercase();
    if ["http://", "https://", "ws://", "wss://", "grpc://", "grpcs://"].iter().any(|s| lower.starts_with(s)) && !text.contains(' ') {
        let mut r = Request { name: curl::suggest_name(text), url: text.to_owned(), ..Default::default() };
        if lower.starts_with("ws") {
            r.protocol = Protocol::WebSocket;
        } else if lower.starts_with("grpc") {
            r.protocol = Protocol::Grpc;
        }
        crate::urlparts::params_from_url(&mut r);
        crate::urlparts::sync_path_params(&mut r);
        let action = Action::OpenDraft { request: Box::new(r), warnings: vec![], send: false };
        out.push(Item { group: tr!("Create", "Criar"), mark: Mark::Icon(icon::PLUS), text: tr!("New request to this address", "Nova request para este endereço").into(), detail: text.to_owned(), actions: vec![action] });
    }

    let (only_commands, query) = match text.strip_prefix('>') {
        Some(rest) => (true, fold(rest)),
        None => (false, fold(text)),
    };
    let words: Vec<&str> = query.split_whitespace().collect();
    let mut found: Vec<(i32, Item)> = vec![];
    if !only_commands {
        let mut ids = vec![];
        ws.items.iter().for_each(|n| n.request_ids(&mut ids));
        ids.extend(ws.open_tabs.iter().filter(|id| ws.request(**id).is_none()));
        for r in ids.into_iter().filter_map(|id| ws.current(id)) {
            let folders: Vec<_> = ws.ancestors(r.id).iter().map(|f| f.name.as_str()).collect();
            if let Some(s) = score(&words, &r.name, &format!("{} {} {}", folders.join(" "), r.url, sidebar::tag(r))) {
                found.push((s, request_item(r)));
            }
        }
        found.sort_by_key(|(s, _)| -s);
        found.truncate(REQUESTS);
    }
    let mut orders: Vec<(i32, Item)> = vec![];
    for c in commands(ws, now) {
        // Nos dois idiomas: quem usa em português também digita “settings”.
        if let Some(s) = score(&words, tr!(c.1, c.2), &format!("{} {}", c.1, c.2)) {
            orders.push((s, command_item(c)));
        }
    }
    for e in ws.environments.iter().map(|e| (Some(e.id), e.name.as_str())).chain([(None, tr!("No environment", "Sem ambiente"))]) {
        let name = trf!("Use environment: {}", "Usar o ambiente: {}", e.1);
        if ws.active_env != e.0
            && let Some(s) = score(&words, &name, "environment ambiente")
        {
            orders.push((s, Item { group: tr!("Commands", "Comandos"), mark: Mark::Icon(icon::BRACKETS_CURLY), text: name, detail: String::new(), actions: vec![Action::SetEnvironment(e.0)] }));
        }
    }
    for s in &ws.suites {
        let name = trf!("Run tests: {}", "Rodar testes: {}", s.name);
        if let Some(points) = score(&words, &name, "suite suites") {
            orders.push((points, Item { group: tr!("Commands", "Comandos"), mark: Mark::Icon(icon::FLASK), text: name, detail: String::new(), actions: vec![Action::RunTests(s.id)] }));
        }
    }
    orders.sort_by_key(|(s, _)| -s);
    let best = |list: &[(i32, Item)]| list.first().map(|(s, _)| *s);
    let (first, second) = if best(&orders) > best(&found) { (orders, found) } else { (found, orders) };
    out.extend(first.into_iter().chain(second).map(|(_, i)| i));
    if !only_commands && out.iter().all(|i| i.group != tr!("Create", "Criar")) {
        let named = Request { name: text.to_owned(), ..Default::default() };
        let create = |mark, label, action| Item { group: tr!("Create", "Criar"), mark: Mark::Icon(mark), text: label, detail: String::new(), actions: vec![action] };
        out.push(create(icon::GLOBE, trf!("New request “{text}”", "Nova request “{text}”"), Action::Create(now.folder, Box::new(named))));
        out.push(create(icon::FOLDER, trf!("New folder “{text}”", "Nova pasta “{text}”"), Action::NewFolder(now.folder, Some(text.to_owned()))));
    }
    out
}

pub fn show(ui: &mut Ui, ws: &Workspace, state: &mut State, now: &Now, actions: &mut Vec<Action>, close: &mut bool) {
    let p = pal(ui);
    kit::width(ui, kit::Size::M);
    let mut step = 0isize;
    let mut enter = false;
    ui.input_mut(|i| {
        for (key, by) in [(Key::ArrowDown, 1), (Key::ArrowUp, -1), (Key::PageDown, 8), (Key::PageUp, -8)] {
            step += i.count_and_consume_key(Modifiers::NONE, key) as isize * by;
        }
        enter = i.consume_key(Modifiers::NONE, Key::Enter);
        i.events.retain(|e| match e {
            Event::Paste(t) if curl::looks_like_curl(t) => {
                let shown = t.replace("\\\r\n", " ").replace("\\\n", " ").split_whitespace().collect::<Vec<_>>().join(" ");
                state.text.clone_from(&shown);
                state.pasted = Some((shown, t.clone()));
                false
            }
            _ => true,
        });
    });
    let tip = tr!("Search a request, run a command or paste a cURL", "Buscar uma request, rodar um comando ou colar um cURL");
    let field = kit::search(ui, &mut state.text, tip, tr!("Search", "Buscar"), f32::INFINITY);
    if !std::mem::replace(&mut state.opened, true) {
        field.request_focus();
    }
    if field.changed() {
        state.selected = 0;
    }
    let raw = match &state.pasted {
        Some((shown, raw)) if *shown == state.text => raw.as_str(),
        _ => state.text.as_str(),
    };
    let list = items(ws, &state.text, raw, now, p);
    state.selected = (state.selected as isize + step).clamp(0, list.len() as isize - 1).max(0) as usize;
    let mut chosen = enter.then_some(state.selected);
    ui.add_space(2.0);
    // Altura fixa: a janela não pula enquanto a pessoa digita.
    let height = (ui.ctx().content_rect().height() - 260.0).clamp(160.0, 400.0);
    ScrollArea::vertical().id_salt("achados").max_height(height).min_scrolled_height(height).auto_shrink([false, false]).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        if list.is_empty() {
            kit::empty(ui, icon::MAGNIFYING_GLASS, tr!("Nothing found", "Nada encontrado"), "");
        }
        let mut group = "";
        for (i, item) in list.iter().enumerate() {
            if item.group != group {
                group = item.group;
                ui.add_space(if i > 0 { 8.0 } else { 0.0 });
                kit::help(ui, group);
                ui.add_space(2.0);
            }
            let on = i == state.selected;
            let r = kit::row(ui, on, Sense::click(), &item.text);
            let rect = r.rect;
            let mid = rect.center().y;
            match &item.mark {
                Mark::Icon(icon) => {
                    ui.painter().text(pos2(rect.left() + 24.0, mid), Align2::CENTER_CENTER, icon, FontId::proportional(kit::ICON), kit::kind_color(p, icon));
                }
                Mark::Tag(tag, color) => {
                    ui.painter().text(pos2(rect.left() + 24.0, mid), Align2::CENTER_CENTER, tag, kit::tag_font(), *color);
                }
            }
            let keys = ui.painter().layout_no_wrap(item.detail.clone(), FontId::proportional(12.0), p.muted);
            let room = (keys.size().x + 20.0).min(rect.width() * 0.45);
            let short = kit::cut_text(ui, pos2(rect.left() + 48.0, mid), rect.right() - room, &item.text, 14.0, p.text);
            if !item.detail.is_empty() {
                let left = (rect.right() - 8.0 - keys.size().x).max(short + 12.0);
                kit::cut_text(ui, pos2(left, mid), rect.right() - 8.0, &item.detail, 12.0, p.muted);
            }
            if r.clicked() {
                chosen = Some(i);
            }
            if on && (step != 0 || field.changed()) {
                r.scroll_to_me(None);
            }
        }
        ui.allocate_space(vec2(0.0, CONTROL * 0.2));
    });
    named(&field, tr!("Search", "Buscar"));
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for (key, what) in [(icon::ARROWS_DOWN_UP, tr!("choose", "escolher")), ("Enter", tr!("run", "abrir ou rodar")), (">", tr!("only commands", "só comandos"))] {
            ui.label(RichText::new(key).small().strong());
            ui.label(RichText::new(what).small().color(p.muted));
            ui.add_space(8.0);
        }
    });
    if let Some(item) = chosen.and_then(|i| list.into_iter().nth(i)).filter(|i| !i.actions.is_empty()) {
        actions.extend(item.actions);
        *close = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn best_match_first() {
        let names = ["Criar pedido", "Histórico de pedidos", "Pedidos", "Login"];
        let find = |q: &str| {
            let q = fold(q);
            let words: Vec<_> = q.split_whitespace().collect();
            let mut v: Vec<_> = names.iter().filter_map(|n| Some((score(&words, n, "api")?, *n))).collect();
            v.sort_by_key(|(s, _)| -s);
            v.into_iter().map(|(_, n)| n).collect::<Vec<_>>()
        };
        assert_eq!(find("pedid"), ["Pedidos", "Criar pedido", "Histórico de pedidos"]);
        assert_eq!(find("historico"), ["Histórico de pedidos"]);
        assert_eq!(find("pedido criar"), ["Criar pedido"]);
        assert_eq!(find("api").len(), 4);
        assert!(find("zzz").is_empty());
    }
}
