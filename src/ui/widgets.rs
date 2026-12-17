//! Campos com variáveis (cores, dica e autocompletar) e tabela chave/valor.

use super::highlight::{self, Syntax};
use super::theme::{Palette, palette};
use crate::answers::{self, Answer, CALL};
use crate::graphql::Schema;
use crate::graphql::query::{self, Problem};
use crate::model::KeyValue;
use crate::vars::{GENERATORS, Scope, Segment, parse};
use egui::text::{CCursor, CCursorRange};
use egui::{Id, Key, Modifiers, Response, RichText, TextEdit, Ui, vec2};

pub fn pal(ui: &Ui) -> &'static Palette {
    palette(ui.visuals().dark_mode)
}

#[derive(Clone, Default)]
struct Suggest {
    items: Vec<Suggestion>,
    selected: usize,
    /// Trecho do texto (em bytes) que será substituído.
    start: usize,
    end: usize,
    dismissed: Option<String>,
    /// Aberta com Ctrl+Espaço, onde ela não abriria sozinha.
    asked: bool,
}

/// O que o editor sabe de uma query GraphQL.
#[derive(Clone, Copy)]
pub struct Assist<'a> {
    pub schema: Option<&'a Schema>,
    pub problems: &'a [Problem],
}

#[derive(Clone)]
struct Suggestion {
    insert: String,
    label: String,
    detail: String,
}

pub struct VarEdit<'a> {
    pub text: &'a mut String,
    pub scope: &'a Scope,
    pub id: Id,
    pub hint: &'a str,
    pub syntax: Syntax,
    /// `Some(linhas)` para texto de várias linhas.
    pub rows: Option<usize>,
    pub width: f32,
    pub label: &'a str,
    pub assist: Option<Assist<'a>>,
}

impl<'a> VarEdit<'a> {
    pub fn line(text: &'a mut String, scope: &'a Scope, id: Id, hint: &'a str) -> Self {
        Self { text, scope, id, hint, syntax: Syntax::Plain, rows: None, width: f32::INFINITY, label: hint, assist: None }
    }

    pub fn code(text: &'a mut String, scope: &'a Scope, id: Id, syntax: Syntax, rows: usize) -> Self {
        Self { text, scope, id, hint: "", syntax, rows: Some(rows), width: f32::INFINITY, label: tr!("Body", "Corpo"), assist: None }
    }

    pub fn syntax(mut self, syntax: Syntax) -> Self {
        self.syntax = syntax;
        self
    }

    pub fn assist(mut self, assist: Assist<'a>) -> Self {
        self.assist = Some(assist);
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    pub fn label(mut self, label: &'a str) -> Self {
        self.label = label;
        self
    }

    pub fn show(self, ui: &mut Ui) -> Response {
        let Self { text, scope, id, hint, syntax, rows, width, label, assist } = self;
        let sid = id.with("sugestoes");
        let mut st: Suggest = ui.data(|d| d.get_temp(sid)).unwrap_or_default();
        let mut accept = None;
        // As teclas da lista precisam ser consumidas antes de o campo vê-las.
        if !st.items.is_empty() && ui.memory(|m| m.has_focus(id)) {
            let n = st.items.len();
            ui.input_mut(|i| {
                if i.consume_key(Modifiers::NONE, Key::ArrowDown) {
                    st.selected = (st.selected + 1) % n;
                }
                if i.consume_key(Modifiers::NONE, Key::ArrowUp) {
                    st.selected = (st.selected + n - 1) % n;
                }
                if i.consume_key(Modifiers::NONE, Key::Enter) || i.consume_key(Modifiers::NONE, Key::Tab) {
                    accept = Some(st.selected);
                }
                if i.consume_key(Modifiers::NONE, Key::Escape) {
                    st.dismissed = Some(text.clone());
                    st.items.clear();
                }
            });
        }

        if assist.is_some_and(|a| a.schema.is_some()) && ui.memory(|m| m.has_focus(id)) && ui.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::Space)) {
            (st.asked, st.dismissed) = (true, None);
        }

        let dark = ui.visuals().dark_mode;
        let mut layouter = |ui: &Ui, buf: &dyn egui::TextBuffer, wrap: f32| {
            let mut job =
                highlight::editor(ui.ctx(), highlight::Key { text: buf.as_str(), syntax, scope, dark, size: 13.0 });
            if let Some(a) = assist {
                let p = palette(dark);
                highlight::underline(&mut job, a.problems.iter().map(|e| (e.span.clone(), if e.warning { p.orange } else { p.red })));
            }
            job.wrap.max_width = if rows.is_some() { wrap } else { f32::INFINITY };
            ui.fonts_mut(|f| f.layout_job(job))
        };
        let edit = match rows {
            Some(n) => TextEdit::multiline(text).desired_rows(n).lock_focus(true),
            None => TextEdit::singleline(text),
        };
        let out = edit
            .id(id)
            .hint_text(self::hint(ui, hint))
            .desired_width(width)
            .margin(vec2(8.0, 6.0))
            .font(egui::TextStyle::Monospace)
            .layouter(&mut layouter)
            .show(ui);
        let mut response = out.response;
        response.widget_info(|| {
            let mut info = egui::WidgetInfo::text_edit(true, "", text.as_str(), hint);
            info.label = Some(label.to_owned());
            info
        });

        if response.has_focus()
            && accept.is_none()
            && let Some(range) = out.cursor_range
        {
            let cursor = byte_index(text, range.primary.index);
            let found = (range.primary == range.secondary && st.dismissed.as_deref() != Some(text.as_str()))
                .then(|| {
                    let field = || query_suggestions(text, cursor, assist?.schema?, st.asked);
                    suggestions(text, cursor, scope, syntax).or_else(field)
                })
                .flatten();
            match found {
                Some((start, items)) => {
                    let same = st.items.len() == items.len()
                        && st.items.iter().zip(&items).all(|(a, b)| a.insert == b.insert);
                    if !same {
                        st.selected = 0;
                    }
                    (st.items, st.start, st.end) = (items, start, cursor);
                }
                None => {
                    st.items.clear();
                    st.asked = false;
                }
            }
        }

        if !st.items.is_empty() {
            let at = out.galley.pos_from_cursor(CCursor::new(text[..st.start.min(text.len())].chars().count()));
            let pos = out.galley_pos + at.left_bottom().to_vec2() + vec2(-6.0, 8.0);
            let area = egui::Area::new(id.with("popup")).order(egui::Order::Tooltip).fixed_pos(pos).constrain(true);
            let shown = area.show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_max_width(460.0);
                    egui::ScrollArea::vertical().max_height(210.0).min_scrolled_height(210.0).show(ui, |ui| {
                        let p = pal(ui);
                        for (i, s) in st.items.iter().enumerate() {
                            let mut job = egui::text::LayoutJob::default();
                            let mono = super::theme::mono(13.0);
                            job.append(&s.label, 0.0, egui::TextFormat::simple(mono, p.known));
                            let detail: String = s.detail.chars().take(48).collect();
                            let small = egui::FontId::proportional(12.0);
                            job.append(&detail, 12.0, egui::TextFormat::simple(small, p.muted));
                            job.wrap.max_rows = 1;
                            let row = ui.add(
                                egui::Button::selectable(i == st.selected, job).min_size(vec2(ui.available_width(), 24.0)),
                            );
                            if row.is_pointer_button_down_on() {
                                accept = Some(i);
                            }
                            if i == st.selected {
                                row.scroll_to_me(None);
                            }
                        }
                    });
                });
            });
            if !response.has_focus() && accept.is_none() && !shown.response.contains_pointer() {
                st.items.clear();
            }
        }

        if let Some(item) = accept.and_then(|i| st.items.get(i)).cloned()
            && st.end <= text.len()
        {
            // Aproveita o `}}` que já estiver depois do cursor.
            let tail = &text[st.end..];
            let repeated = [")}}", "}}", ")"].iter().find(|t| item.insert.ends_with(**t) && tail.starts_with(**t));
            let end = st.end + repeated.map_or(0, |t| t.len());
            text.replace_range(st.start..end, &item.insert);
            let cursor = CCursor::new(text[..st.start].chars().count() + item.insert.chars().count());
            let mut state = out.state;
            state.cursor.set_char_range(Some(CCursorRange::one(cursor)));
            state.store(ui.ctx(), id);
            ui.memory_mut(|m| m.request_focus(id));
            // `$response(` continua: depois do nome vem o campo.
            let finished = item.insert.ends_with("}}") || item.insert.ends_with(')') || !(item.insert.contains(CALL) || item.insert.ends_with(' '));
            st = Suggest { dismissed: finished.then(|| text.clone()), ..Default::default() };
            ui.ctx().request_repaint();
            response.mark_changed();
        }
        ui.data_mut(|d| d.insert_temp(sid, st));

        if let Some(pos) = response.hover_pos()
            && let Some(a) = assist
        {
            let at = byte_index(text, out.galley.cursor_from_pos(pos - out.galley_pos).index);
            if let Some(e) = a.problems.iter().find(|e| e.span.contains(&at)) {
                return response.on_hover_text_at_pointer(&e.text);
            }
        }
        if response.hovered() && !response.has_focus() && syntax != Syntax::Js {
            let bare = scope.bare && syntax != Syntax::GraphQl;
            let names: Vec<String> = parse(text, bare)
                .into_iter()
                .filter_map(|s| match s {
                    Segment::Expr { inner, .. } => Some(inner.to_owned()),
                    Segment::Literal(_) => None,
                })
                .take(12)
                .collect();
            if !names.is_empty() {
                return response.on_hover_ui(|ui| names.iter().for_each(|n| describe(ui, n, scope)));
            }
        }
        response
    }
}

fn describe(ui: &mut Ui, inner: &str, scope: &Scope) {
    let p = pal(ui);
    ui.horizontal(|ui| {
        ui.label(RichText::new(inner).monospace().color(if scope.is_known(inner) { p.known } else { p.red }));
        if answers::arguments(inner).is_some() {
            match scope.response(inner, &mut Default::default()) {
                Ok(v) => ui.label(RichText::new(v.chars().take(80).collect::<String>()).monospace()),
                Err(e) => ui.label(RichText::new(e).color(p.muted)),
            };
        } else if let Some(call) = inner.strip_prefix('$') {
            let name = call.split(|c: char| !c.is_alphanumeric()).next().unwrap_or_default();
            let help = GENERATORS.iter().find(|g| g.name == name).map_or(tr!("unknown generator", "gerador desconhecido"), |g| g.help());
            ui.label(RichText::new(help).color(p.muted));
        } else if let Some((value, origin)) = scope.get(inner) {
            let short: String = value.chars().take(80).collect();
            ui.label(RichText::new(short).monospace());
            ui.label(RichText::new(origin).small().color(p.muted));
        } else {
            ui.label(RichText::new(tr!("no value in this environment", "sem valor neste ambiente")).color(p.red));
        }
    });
}

fn byte_index(text: &str, chars: usize) -> usize {
    text.char_indices().nth(chars).map_or(text.len(), |(i, _)| i)
}

fn query_suggestions(text: &str, cursor: usize, schema: &Schema, asked: bool) -> Option<(usize, Vec<Suggestion>)> {
    if !asked && !query::eager(text, cursor) {
        return None;
    }
    let (start, items) = query::complete(text, cursor, schema)?;
    // Há servidores com milhares de campos na raiz.
    Some((start, items.into_iter().take(100).map(|i| Suggestion { insert: i.insert, label: i.label, detail: i.detail }).collect()))
}

/// Sugestões para o que está sendo digitado antes do cursor.
fn suggestions(text: &str, cursor: usize, scope: &Scope, syntax: Syntax) -> Option<(usize, Vec<Suggestion>)> {
    let before = &text[..cursor];
    let line_start = before.rfind('\n').map_or(0, |i| i + 1);
    let line = &before[line_start..];
    if syntax == Syntax::Js {
        return script_suggestions(line).map(|(i, items)| (line_start + i, items));
    }
    if let Some((i, items)) = (syntax != Syntax::GraphQl || line.contains("{{")).then(|| response_suggestions(line, scope)).flatten() {
        return (!items.is_empty()).then_some((line_start + i, items));
    }
    let braces = line.rfind("{{").filter(|i| !line[*i..].contains("}}"));
    let (start, typed) = match braces {
        Some(i) => (line_start + i, line[i + 2..].trim_start()),
        None => {
            let i = line.rfind('$')?;
            let word = &line[i..];
            let boundary = !line[..i].ends_with(|c: char| c.is_alphanumeric() || c == '$' || c == '\\');
            let plain = word[1..].chars().all(char::is_alphanumeric);
            if syntax == Syntax::GraphQl || !scope.bare || !boundary || !plain || word.len() < 3 {
                return None;
            }
            (line_start + i, word)
        }
    };
    let needle = typed.to_lowercase();
    let mut items: Vec<(bool, Suggestion)> = vec![];
    if braces.is_some() {
        for name in scope.names() {
            let lower = name.to_lowercase();
            if lower.contains(&needle) {
                let detail = scope.get(name).map(|(v, _)| v.to_owned()).unwrap_or_default();
                let s = Suggestion { insert: format!("{{{{{name}}}}}"), label: name.to_owned(), detail };
                items.push((!lower.starts_with(&needle), s));
            }
        }
    }
    let gen_needle = needle.trim_start_matches('$');
    for g in GENERATORS {
        let lower = g.name.to_lowercase();
        if lower.contains(gen_needle) {
            let insert = if braces.is_some() || !g.bare { format!("{{{{${}}}}}", g.name) } else { format!("${}", g.name) };
            let s = Suggestion { insert, label: format!("${}{}", g.name, g.args()), detail: g.help().to_owned() };
            items.push((!lower.starts_with(gen_needle), s));
        }
    }
    if answers::NAME.contains(gen_needle) {
        let insert = format!("{}{CALL}", if braces.is_some() { "{{" } else { "" });
        let s = Suggestion { insert, label: tr!("$response(request, $.field)", "$response(request, $.campo)").into(), detail: tr!("From another request's response", "Da resposta de outra request").into() };
        items.push((!answers::NAME.starts_with(gen_needle), s));
    }
    items.sort_by_key(|(inner_match, _)| *inner_match);
    // Nada a sugerir quando já está escrito por completo.
    if let [(_, only)] = items.as_slice()
        && only.insert == text[start..cursor]
    {
        return None;
    }
    (!items.is_empty()).then(|| (start, items.into_iter().map(|(_, s)| s).collect()))
}

/// Dentro de `$response(`: primeiro as requests, depois o que a última resposta tem.
fn response_suggestions(line: &str, scope: &Scope) -> Option<(usize, Vec<Suggestion>)> {
    let at = line.rfind(CALL)?;
    let (args, end) = answers::scan(&line[at + CALL.len()..]);
    let before = line[..at].trim_end();
    let braces = before.ends_with("{{");
    if end.is_some() || args.len() > 2 || !(braces || scope.bare) {
        return None;
    }
    let (start, open, close) = if braces { (before.len() - 2, "{{", ")}}") } else { (at, "", ")") };
    let needle = answers::unquote(args[args.len() - 1]).trim_start_matches(['"', '\'']).to_lowercase();
    if args.len() == 1 {
        let names = scope.references().into_iter().filter(|n| n.to_lowercase().contains(&needle)).take(60);
        let items = names.map(|n| {
            let status = scope.find_request(n).ok().and_then(|id| scope.answer(id)).map(|a| a.status.to_string()).unwrap_or_default();
            Suggestion { insert: format!("{open}{CALL}{}, ", answers::quoted(n)), label: n.to_owned(), detail: status }
        });
        return Some((start, items.collect()));
    }
    let answer = scope.find_request(answers::unquote(args[0])).ok().and_then(|id| scope.answer(id));
    let mut fields = answer.map(Answer::paths).unwrap_or_default();
    let mut items = vec![];
    if fields.is_empty() {
        let found = scope.find_request(answers::unquote(args[0]));
        let typed = args[1].trim();
        let detail = match (found, answer) {
            (Err(e), _) => e,
            (Ok(_), None) => tr!("Send that request once to see its fields here", "Envie essa request uma vez para ver os campos dela aqui").into(),
            (Ok(_), Some(_)) => tr!("The last response is not JSON", "A última resposta não é JSON").into(),
        };
        let typed = if typed.is_empty() { "$." } else { typed };
        items.push(Suggestion { insert: format!("{open}{CALL}{}, {typed}", args[0]), label: typed.into(), detail });
    }
    fields.push(("status".into(), answer.map(|a| a.status.to_string()).unwrap_or_default()));
    for (k, v) in answer.map(|a| a.headers.as_slice()).unwrap_or_default() {
        fields.push((format!("header.{k}"), v.clone()));
    }
    items.extend(fields.into_iter().filter(|(f, _)| f.to_lowercase().contains(&needle)).map(|(f, v)| Suggestion {
        insert: format!("{open}{CALL}{}, {f}{close}", args[0]),
        label: f,
        detail: v,
    }));
    Some((start, items))
}

/// `(texto inserido, inglês, português)`
const SCRIPT_API: &[(&str, &str, &str)] = &[
    ("pm.environment.get(\"\")", "Read from the active environment", "Lê do ambiente ativo"),
    ("pm.environment.set(\"\", )", "Save to the active environment", "Grava no ambiente ativo"),
    ("pm.environment.unset(\"\")", "Remove from the active environment", "Apaga do ambiente ativo"),
    ("pm.collectionVariables.get(\"\")", "Read from the outermost folder", "Lê da pasta mais externa"),
    ("pm.collectionVariables.set(\"\", )", "Save to the outermost folder", "Grava na pasta mais externa"),
    ("pm.globals.get(\"\")", "Read from globals", "Lê das globais"),
    ("pm.globals.set(\"\", )", "Save to globals", "Grava nas globais"),
    ("pm.variables.get(\"\")", "Read from any scope", "Lê de qualquer escopo"),
    ("pm.variables.set(\"\", )", "Only for this request", "Só para esta request"),
    ("pm.variables.replaceIn(\"\")", "Resolve {{variables}} in a text", "Resolve {{variáveis}} em um texto"),
    ("pm.request.headers.upsert({ key: \"\", value: \"\" })", "Set a header", "Define um cabeçalho"),
    ("pm.request.url", "Request URL", "URL da request"),
    ("pm.request.body", "Request body", "Corpo da request"),
    ("pm.response.json()", "Response body as JSON", "Corpo da resposta como JSON"),
    ("pm.response.text()", "Response body as text", "Corpo da resposta como texto"),
    ("pm.response.code", "Status code", "Código de status"),
    ("pm.response.responseTime", "Time in ms", "Tempo em ms"),
    ("pm.response.headers.get(\"\")", "Read a response header", "Lê um cabeçalho da resposta"),
    ("pm.response.to.have.status(200)", "Check the status", "Confere o status"),
    ("pm.cookies.get(\"\")", "Read a cookie", "Lê um cookie"),
    ("pm.test(\"\", () => {  })", "Declare a test", "Declara um teste"),
    ("pm.expect()", "Check a value", "Confere um valor"),
    ("pm.sendRequest(\"\")", "Send another request", "Envia outra request"),
    ("pm.execution.skipRequest()", "Do not send this request", "Não envia esta request"),
    ("pm.info.requestName", "Name of this request", "Nome desta request"),
    ("console.log()", "Write to the console", "Escreve no console"),
];

fn script_suggestions(line: &str) -> Option<(usize, Vec<Suggestion>)> {
    let word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.' | '$');
    let start = line.rfind(|c| !word(c)).map_or(0, |i| i + line[i..].chars().next().map_or(1, char::len_utf8));
    let typed = &line[start..];
    if !["pm.", "cons"].iter().any(|p| typed.starts_with(p)) {
        return None;
    }
    let items: Vec<_> = SCRIPT_API
        .iter()
        .filter(|(code, ..)| code.starts_with(typed) && *code != typed)
        .map(|(code, en, pt)| Suggestion {
            insert: (*code).to_owned(),
            label: (*code).to_owned(),
            detail: tr!(*en, *pt).to_owned(),
        })
        .collect();
    (!items.is_empty()).then_some((start, items))
}

/// Dica de campo vazio, distinguível de texto digitado.
pub fn hint(ui: &Ui, text: &str) -> RichText {
    RichText::new(text).color(pal(ui).muted.gamma_multiply(0.8))
}

/// Nome acessível para campos sem rótulo visível.
pub fn named(r: &Response, label: &str) {
    r.ctx.accesskit_node_builder(r.id, |n| n.set_label(label));
}

pub fn icon_button(ui: &mut Ui, icon: &str, tip: &str) -> Response {
    let r = ui.add(egui::Button::new(icon).frame(false).min_size(vec2(26.0, 26.0))).on_hover_text(tip);
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, tip));
    r
}

/// Alterna entre a resposta embaixo e ao lado. O desenho mostra como vai ficar.
pub fn split_button(ui: &mut Ui, side: bool) -> Response {
    let tip = if side { tr!("Response below the request", "Resposta embaixo da request") } else { tr!("Response beside the request", "Resposta ao lado da request") };
    let r = ui.add(egui::Button::new("").frame(false).min_size(vec2(26.0, 26.0))).on_hover_text(tip);
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, tip));
    let stroke = egui::Stroke::new(1.5_f32, if r.hovered() { pal(ui).text } else { pal(ui).muted });
    let rect = egui::Rect::from_center_size(r.rect.center(), vec2(16.0, 13.0));
    ui.painter().rect_stroke(rect, 2.0, stroke, egui::StrokeKind::Middle);
    if side {
        ui.painter().hline(rect.x_range(), rect.center().y, stroke);
    } else {
        ui.painter().vline(rect.center().x, rect.y_range(), stroke);
    }
    r
}

/// Mostra ou oculta um segredo. O olho riscado diz que o texto está oculto.
pub fn eye_button(ui: &mut Ui, visible: bool) -> Response {
    let tip = if visible { tr!("Hide", "Ocultar") } else { tr!("Show", "Mostrar") };
    let r = ui.add(egui::Button::new("").frame(false).min_size(vec2(26.0, 26.0))).on_hover_text(tip);
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, tip));
    let color = if r.hovered() { pal(ui).text } else { pal(ui).muted };
    let stroke = egui::Stroke::new(1.5_f32, color);
    let c = r.rect.center();
    let lid = |side: f32| (-8..=8).map(move |x| x as f32).map(move |x| c + vec2(x, side * 5.0 * (1.0 - (x / 8.0).powi(2))));
    let outline = lid(-1.0).chain(lid(1.0).rev().skip(1).take(15)).collect();
    ui.painter().add(egui::Shape::closed_line(outline, stroke));
    ui.painter().circle_filled(c, 2.4, color);
    if !visible {
        let reach = vec2(7.0, -7.0);
        // A faixa da cor do fundo separa o risco do desenho.
        ui.painter().line_segment([c - reach, c + reach], egui::Stroke::new(5.0_f32, pal(ui).bg));
        ui.painter().line_segment([c - reach, c + reach], stroke);
    }
    r
}

pub fn primary_button(ui: &mut Ui, text: &str, width: f32) -> Response {
    let p = pal(ui);
    ui.add(
        egui::Button::new(RichText::new(text).color(p.on_accent).strong()).fill(p.accent).min_size(vec2(width, 30.0)),
    )
}

/// Texto livre com uma alça embaixo para mudar a altura. Sem `default`, começa ocupando o espaço que há.
pub fn notes(ui: &mut Ui, id: Id, text: &mut String, default: Option<f32>, tip: &str) -> bool {
    const GRIP: f32 = 12.0;
    let saved: Option<f32> = ui.data(|d| d.get_temp(id));
    let height = saved.or(default).unwrap_or(ui.available_height() - GRIP - 8.0).max(50.0);
    let top = ui.cursor().top();
    let mut changed = false;
    egui::ScrollArea::vertical().id_salt(id).max_height(height).min_scrolled_height(height).auto_shrink([false, false]).show(ui, |ui| {
        let field = egui::TextEdit::multiline(text)
            .desired_width(f32::INFINITY)
            .min_size(vec2(0.0, height - 2.0))
            .margin(vec2(8.0, 6.0))
            .hint_text(hint(ui, tip));
        let r = ui.add(field);
        named(&r, tr!("Notes text", "Texto das notas"));
        changed = r.changed();
    });
    let (rect, grip) = ui.allocate_exact_size(vec2(ui.available_width(), GRIP), egui::Sense::drag());
    let grip = grip.on_hover_and_drag_cursor(egui::CursorIcon::ResizeVertical);
    named(&grip, tr!("Resize notes", "Redimensionar notas"));
    if let Some(pos) = grip.interact_pointer_pos().filter(|_| grip.dragged()) {
        // Pela posição, e não pelo deslocamento: a alça acompanha o cursor mesmo se um quadro se perder.
        let new = (pos.y - top - GRIP).clamp(50.0, 2000.0);
        ui.data_mut(|d| d.insert_temp(id, new));
    }
    let color = if grip.hovered() || grip.dragged() { pal(ui).accent } else { pal(ui).muted };
    for dy in [-2.0, 2.0] {
        let c = rect.center();
        ui.painter().hline(c.x - 14.0..=c.x + 14.0, c.y + dy, egui::Stroke::new(1.5_f32, color));
    }
    changed
}

/// Tabela editável com uma linha em branco sempre disponível no fim.
pub fn kv_table(ui: &mut Ui, id: Id, rows: &mut Vec<KeyValue>, scope: &Scope, hints: (&str, &str)) -> bool {
    table(ui, id, rows, scope, hints, false)
}

/// Como a anterior, com a escolha de quais valores ficam fora da sincronização.
pub fn variable_table(ui: &mut Ui, id: Id, rows: &mut Vec<KeyValue>, scope: &Scope, hints: (&str, &str)) -> bool {
    table(ui, id, rows, scope, hints, true)
}

fn table(ui: &mut Ui, id: Id, rows: &mut Vec<KeyValue>, scope: &Scope, hints: (&str, &str), lock: bool) -> bool {
    let mut changed = false;
    let mut remove = None;
    let mut blank = KeyValue::default();
    let count = rows.len();
    let key_width = ((ui.available_width() - 80.0) * 0.36).max(80.0);
    for i in 0..=count {
        let is_blank = i == count;
        let row = if is_blank { &mut blank } else { &mut rows[i] };
        ui.horizontal(|ui| {
            ui.scope(|ui| {
                if is_blank {
                    ui.set_invisible();
                }
                changed |= ui.checkbox(&mut row.enabled, "").on_hover_text(tr!("Use this line", "Usar esta linha")).changed();
            });
            if !row.enabled {
                ui.set_opacity(0.5);
            }
            let key_label = format!("{} {}", hints.0, i + 1);
            let value_label = format!("{} {}", hints.1, i + 1);
            let mut edited = VarEdit::line(&mut row.key, scope, id.with((i, "k")), hints.0)
                .width(key_width)
                .label(&key_label)
                .show(ui)
                .changed();
            let value_width = ui.available_width() - if lock { 68.0 } else { 34.0 };
            edited |= VarEdit::line(&mut row.value, scope, id.with((i, "v")), hints.1)
                .width(value_width - 16.0)
                .label(&value_label)
                .show(ui)
                .changed();
            changed |= edited;
            if lock && !is_blank {
                let secret = crate::sync::is_secret(row);
                let (icon, tip) = if secret {
                    ("🔒", tr!("Secret: the value is not synced. Click to sync it", "Secreta: o valor não é sincronizado. Clique para sincronizar"))
                } else {
                    ("🔓", tr!("Synced. Click to keep the value on this computer", "Sincronizada. Clique para manter o valor neste computador"))
                };
                if icon_button(ui, icon, tip).clicked() {
                    row.secret = Some(!secret);
                    changed = true;
                }
            }
            if !is_blank && icon_button(ui, "✖", tr!("Remove line", "Remover linha")).clicked() {
                remove = Some(i);
            }
        });
    }
    if !blank.is_blank() {
        rows.push(blank);
    }
    if let Some(i) = remove {
        rows.remove(i);
        changed = true;
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggestions_follow_the_cursor() {
        let mut s = Scope { bare: true, ..Default::default() };
        s.add("t", &[KeyValue::new("baseUrl", "h"), KeyValue::new("token", "x")]);
        let labels = |t: &str, syn| suggestions(t, t.len(), &s, syn).map(|(i, v)| (i, v[0].insert.clone()));
        assert_eq!(labels("a/{{ba", Syntax::Plain), Some((2, "{{baseUrl}}".into())));
        assert_eq!(labels("x $futureDa", Syntax::Json), Some((2, "$futureDate".into())));
        assert_eq!(labels("{{$uu", Syntax::Plain), Some((0, "{{$uuid}}".into())));
        assert_eq!(labels("$uuid", Syntax::GraphQl), None);
        assert_eq!(labels("x = pm.globals.g", Syntax::Js), Some((4, "pm.globals.get(\"\")".into())));
        assert_eq!(labels("é pm.zz", Syntax::Js), None);
        for none in ["{{a}}", "a$uu", "$", "{{zzz", ""] {
            assert_eq!(labels(none, Syntax::Plain), None, "{none}");
        }
    }
}
