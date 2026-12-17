//! Cores de sintaxe e de variáveis, e a indentação de JSON.

use super::theme::{Palette, palette};
use crate::jsonc;
use crate::urlparts;
use crate::vars::{Scope, Segment, parse};
use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, FontId};
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Syntax {
    Plain,
    Url,
    Json,
    Xml,
    GraphQl,
    Js,
}

type Spans = Vec<(Range<usize>, Color32)>;

fn tokens(text: &str, syntax: Syntax, p: &Palette) -> Spans {
    let b = text.as_bytes();
    let mut out: Spans = vec![];
    let mut i = 0;
    match syntax {
        Syntax::Plain => return out,
        Syntax::Js => return js_tokens(text, p),
        Syntax::Url => return url_tokens(text, p),
        _ => {}
    }
    let mut comments = if syntax == Syntax::Json { jsonc::comments(text) } else { vec![] }.into_iter().peekable();
    while i < b.len() {
        let start = i;
        let c = b[i];
        if let Some(comment) = comments.next_if(|c| c.start == i) {
            i = comment.end;
            out.push((comment, p.muted));
            continue;
        }
        let color = match c {
            b'"' if syntax != Syntax::Xml => {
                i += 1;
                while i < b.len() && b[i] != b'"' && b[i] != b'\n' {
                    i += if b[i] == b'\\' && i + 1 < b.len() && b[i + 1] != b'\n' { 2 } else { 1 };
                }
                i = (i + 1).min(b.len());
                while !text.is_char_boundary(i) {
                    i += 1;
                }
                let is_key = syntax == Syntax::Json
                    && b[i..].iter().find(|c| !c.is_ascii_whitespace()) == Some(&b':');
                if is_key { p.blue } else { p.green }
            }
            b'<' if syntax == Syntax::Xml => {
                i = text[i..].find('>').map_or(b.len(), |n| i + n + 1);
                if text[start..].starts_with("<!--") { p.muted } else { p.blue }
            }
            b'#' if syntax == Syntax::GraphQl => {
                i = text[i..].find('\n').map_or(b.len(), |n| i + n);
                p.muted
            }
            b'$' if syntax == Syntax::GraphQl => {
                i += 1 + b[i + 1..].iter().take_while(|c| c.is_ascii_alphanumeric() || **c == b'_').count();
                p.orange
            }
            c if syntax != Syntax::Xml && (c.is_ascii_digit() || c == b'-') => {
                i += 1 + b[i + 1..]
                    .iter()
                    .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'+' | b'-'))
                    .count();
                p.orange
            }
            c if syntax != Syntax::Xml && c.is_ascii_alphabetic() => {
                i += b[i..].iter().take_while(|c| c.is_ascii_alphanumeric() || **c == b'_').count();
                match (&text[start..i], syntax) {
                    ("true" | "false" | "null", _) => p.purple,
                    ("query" | "mutation" | "subscription" | "fragment" | "on", Syntax::GraphQl) => p.purple,
                    _ => continue,
                }
            }
            b'{' | b'}' | b'[' | b']' | b',' | b':' if syntax != Syntax::Xml => {
                i += 1;
                p.muted
            }
            _ => {
                i += 1;
                continue;
            }
        };
        out.push((start..i, color));
    }
    out
}

/// Nome e valor da query com as cores de chave e texto do JSON; `:id` em destaque.
fn url_tokens(text: &str, p: &Palette) -> Spans {
    // Os trechos abaixo são fatias de `text`.
    let at = |s: &str| s.as_ptr() as usize - text.as_ptr() as usize;
    let mut out: Spans = vec![];
    let (base, query, fragment) = urlparts::split(text);
    if let Some(i) = base.find("://").filter(|i| base[..*i].bytes().all(|b| b.is_ascii_alphanumeric())) {
        out.push((0..i + 3, p.muted));
    }
    for seg in parse(base, true) {
        if let Segment::Literal(s) = seg {
            for (name, _) in urlparts::path_pieces(s).into_iter().filter(|(_, param)| *param) {
                out.push((at(name) - 1..at(name) + name.len(), p.orange));
            }
        }
    }
    if let Some(query) = query {
        out.push((base.len()..base.len() + 1, p.muted));
        for (name, value) in urlparts::query_pairs(query) {
            let start = at(name);
            if start > at(query) {
                out.push((start - 1..start, p.muted));
            }
            let end = start + name.len();
            out.push((start..end, p.blue));
            if let Some(value) = value {
                out.push((end..end + 1, p.muted));
                out.push((end + 1..end + 1 + value.len(), p.green));
            }
        }
    }
    if !fragment.is_empty() {
        out.push((at(fragment)..text.len(), p.muted));
    }
    out
}

const JS_KEYWORDS: &[&str] = &[
    "async", "await", "break", "case", "catch", "class", "const", "continue", "delete", "do", "else", "extends",
    "false", "finally", "for", "function", "if", "in", "instanceof", "let", "new", "null", "of", "return", "super",
    "switch", "this", "throw", "true", "try", "typeof", "undefined", "var", "void", "while", "yield",
];

fn js_tokens(text: &str, p: &Palette) -> Spans {
    let b = text.as_bytes();
    let word = |c: &u8| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'$');
    let mut out: Spans = vec![];
    let mut i = 0;
    while i < b.len() {
        let start = i;
        let color = match b[i] {
            b'/' if b.get(i + 1) == Some(&b'/') => {
                i = text[i..].find('\n').map_or(b.len(), |n| i + n);
                p.muted
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i = text[i + 2..].find("*/").map_or(b.len(), |n| i + n + 4);
                p.muted
            }
            quote @ (b'"' | b'\'' | b'`') => {
                i += 1;
                while i < b.len() && b[i] != quote && (quote == b'`' || b[i] != b'\n') {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                i = (i + usize::from(b.get(i) == Some(&quote))).min(b.len());
                while !text.is_char_boundary(i) {
                    i += 1;
                }
                p.green
            }
            c if c.is_ascii_digit() => {
                i += b[i..].iter().take_while(|c| word(c) || **c == b'.').count();
                p.orange
            }
            c if word(&c) => {
                i += b[i..].iter().take_while(|c| word(c)).count();
                let name = &text[start..i];
                // `x.delete` é uma propriedade, não a palavra reservada.
                let member = start > 0 && b[start - 1] == b'.';
                match name {
                    "pm" | "console" if !member => p.known,
                    _ if !member && JS_KEYWORDS.contains(&name) => p.purple,
                    _ if b.get(i) == Some(&b'(') => p.blue,
                    _ => continue,
                }
            }
            _ => {
                i += 1;
                continue;
            }
        };
        out.push((start..i, color));
    }
    out
}

/// Expressões `{{ }}`: conhecidas em uma cor, sem valor em vermelho.
fn expressions(text: &str, scope: &Scope, bare: bool, p: &Palette) -> Spans {
    let mut at = 0;
    let mut out = vec![];
    for seg in parse(text, bare) {
        match seg {
            Segment::Literal(s) => at += s.len(),
            Segment::Expr { raw, inner } => {
                out.push((at..at + raw.len(), if scope.is_known(inner) { p.known } else { p.red }));
                at += raw.len();
            }
        }
    }
    out
}

/// Monta o texto: `top` prevalece sobre `base`; `marks` pinta o fundo.
fn job(text: &str, base: Spans, top: Spans, marks: &[Range<usize>], font: FontId, p: &Palette) -> LayoutJob {
    let mut cuts: Vec<usize> = vec![0, text.len()];
    for (r, _) in base.iter().chain(&top) {
        cuts.extend([r.start, r.end]);
    }
    for r in marks {
        cuts.extend([r.start, r.end]);
    }
    cuts.sort_unstable();
    cuts.dedup();
    let mut job = LayoutJob::default();
    let (mut bi, mut ti, mut mi) = (0, 0, 0);
    for w in cuts.windows(2) {
        let (s, e) = (w[0], w[1]);
        while base.get(bi).is_some_and(|(r, _)| r.end <= s) {
            bi += 1;
        }
        while top.get(ti).is_some_and(|(r, _)| r.end <= s) {
            ti += 1;
        }
        while marks.get(mi).is_some_and(|r| r.end <= s) {
            mi += 1;
        }
        let hit = |list: &Spans, i: usize| list.get(i).filter(|(r, _)| r.start <= s).map(|(_, c)| *c);
        let mut format = TextFormat::simple(font.clone(), hit(&top, ti).or(hit(&base, bi)).unwrap_or(p.text));
        // O fundo separa a variável dos textos de cor parecida em volta.
        if let Some(c) = hit(&top, ti) {
            format.background = c.gamma_multiply(0.18);
        }
        if marks.get(mi).is_some_and(|r| r.start <= s) {
            format.background = p.accent;
            format.color = p.on_accent;
        }
        job.append(&text[s..e], 0.0, format);
    }
    job
}

/// Linha de resposta, com trechos encontrados na busca destacados.
pub fn line(text: &str, syntax: Syntax, marks: &[Range<usize>], font: FontId, p: &Palette) -> LayoutJob {
    job(text, tokens(text, syntax, p), vec![], marks, font, p)
}

/// URL só para leitura; sem saber de onde veio, nenhuma variável é dada como inexistente.
pub fn url(text: &str, font: FontId, p: &Palette) -> LayoutJob {
    let mut at = 0;
    let mut top = vec![];
    for seg in parse(text, true) {
        let (len, variable) = match seg {
            Segment::Literal(s) => (s.len(), false),
            Segment::Expr { raw, .. } => (raw.len(), true),
        };
        if variable {
            top.push((at..at + len, p.known));
        }
        at += len;
    }
    job(text, url_tokens(text, p), top, &[], font, p)
}

/// Sublinha trechos, que podem ser de uma versão anterior do texto.
pub fn underline(job: &mut LayoutJob, spans: impl Iterator<Item = (Range<usize>, egui::Color32)>) {
    for (span, color) in spans {
        let mut out = Vec::with_capacity(job.sections.len() + 2);
        for s in std::mem::take(&mut job.sections) {
            let r = s.byte_range.clone();
            let (a, b) = (span.start.clamp(r.start, r.end), span.end.clamp(r.start, r.end));
            if a >= b || !job.text.is_char_boundary(a) || !job.text.is_char_boundary(b) {
                out.push(s);
                continue;
            }
            for (range, marked) in [(r.start..a, false), (a..b, true), (b..r.end, false)] {
                if !range.is_empty() {
                    let mut part = s.clone();
                    part.leading_space = if range.start == r.start { s.leading_space } else { 0.0 };
                    part.byte_range = range;
                    if marked {
                        part.format.underline = egui::Stroke::new(1.5_f32, color);
                    }
                    out.push(part);
                }
            }
        }
        job.sections = out;
    }
}

/// Texto só para leitura que não muda: colorido uma vez por tema.
pub struct Colored {
    text: String,
    syntax: Syntax,
    jobs: [std::cell::OnceCell<LayoutJob>; 2],
}

impl Colored {
    pub fn new(text: String, syntax: Syntax) -> Self {
        Self { text, syntax, jobs: Default::default() }
    }

    pub fn show(&self, ui: &mut egui::Ui) {
        if self.text.is_empty() {
            return;
        }
        let dark = ui.visuals().dark_mode;
        let job = self.jobs[usize::from(dark)].get_or_init(|| line(&self.text, self.syntax, &[], super::theme::mono(13.0), palette(dark)));
        ui.add(egui::Label::new(job.clone()).wrap());
    }
}

#[derive(Clone, Copy)]
pub struct Key<'a> {
    pub text: &'a str,
    pub syntax: Syntax,
    pub scope: &'a Scope,
    pub dark: bool,
    pub size: f32,
}

impl std::hash::Hash for Key<'_> {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        (self.text, self.syntax, self.dark, self.size.to_bits(), self.scope.bare, self.scope.names()).hash(h);
        if self.text.contains(crate::answers::CALL) {
            self.scope.references().hash(h);
        }
    }
}

#[derive(Default)]
struct Computer;

impl egui::cache::ComputerMut<Key<'_>, LayoutJob> for Computer {
    fn compute(&mut self, k: Key<'_>) -> LayoutJob {
        let p = palette(k.dark);
        let bare = k.scope.bare && k.syntax != Syntax::GraphQl;
        let font = super::theme::mono(k.size);
        let mut top = if k.syntax == Syntax::Js { vec![] } else { expressions(k.text, k.scope, bare, p) };
        if k.syntax == Syntax::Json {
            // Não vai ser enviado, então não importa se tem valor.
            let comments = jsonc::comments(k.text);
            top.retain(|(r, _)| !comments.iter().any(|c| c.contains(&r.start)));
        }
        job(k.text, tokens(k.text, k.syntax, p), top, &[], font, p)
    }
}

/// Texto editável; o resultado fica em cache enquanto nada muda.
pub fn editor(ctx: &egui::Context, key: Key<'_>) -> LayoutJob {
    ctx.memory_mut(|m| m.caches.cache::<egui::cache::FrameCache<LayoutJob, Computer>>().get(key))
}

/// Reindenta preservando cada valor como veio: números grandes, ordem e chaves
/// repetidas continuam iguais, e `{{variáveis}}` são respeitadas.
pub fn format_json(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 2);
    let mut depth = 0usize;
    let newline = |out: &mut String, depth: usize| {
        out.push('\n');
        out.extend(std::iter::repeat_n("  ", depth));
    };
    let b = text.as_bytes();
    let mut comments = jsonc::comments(text).into_iter().peekable();
    let mut i = 0;
    while i < b.len() {
        if let Some(c) = comments.next_if(|c| c.start == i) {
            let before = text[..c.start].trim_end_matches([' ', '\t']);
            let alone = before.is_empty() || before.ends_with('\n');
            let last = text[c.end..].trim_start_matches([' ', '\t', '\r']).starts_with('\n') || c.end == b.len();
            let fresh = out.trim_end_matches(' ').ends_with('\n') || out.is_empty();
            if !alone && last {
                // Comentário no fim de uma linha continua nela.
                out.truncate(out.trim_end().len());
                out.push(' ');
            } else if alone && !fresh {
                newline(&mut out, depth);
            } else if !fresh {
                out.push(' ');
            }
            out.push_str(&text[c.clone()]);
            if last {
                newline(&mut out, depth);
            } else {
                out.push(' ');
            }
            i = c.end;
            continue;
        }
        match b[i] {
            b'"' => {
                let start = i;
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                i = (i + 1).min(b.len());
                while !text.is_char_boundary(i) {
                    i += 1;
                }
                out.push_str(&text[start..i]);
                continue;
            }
            b'{' if b.get(i + 1) == Some(&b'{') => {
                if let Some(Segment::Expr { raw, .. }) = parse(&text[i..], false).first() {
                    out.push_str(raw);
                    i += raw.len();
                    continue;
                }
                depth += 1;
                out.push('{');
                newline(&mut out, depth);
            }
            c @ (b'{' | b'[') => {
                let next = b[i + 1..].iter().position(|c| !c.is_ascii_whitespace()).map(|n| i + 1 + n);
                if let Some(n) = next
                    && b[n] == c + 2
                {
                    out.push_str(if c == b'{' { "{}" } else { "[]" });
                    i = n + 1;
                    continue;
                }
                depth += 1;
                out.push(c as char);
                newline(&mut out, depth);
            }
            c @ (b'}' | b']') => {
                depth = depth.saturating_sub(1);
                out.truncate(out.trim_end().len());
                newline(&mut out, depth);
                out.push(c as char);
            }
            b',' => {
                out.push(',');
                newline(&mut out, depth);
            }
            b':' => out.push_str(": "),
            c if c.is_ascii_whitespace() => {}
            _ => {
                let len = text[i..].chars().next().map_or(1, char::len_utf8);
                out.push_str(&text[i..i + len]);
                i += len;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// Valida um JSON que pode conter variáveis fora de aspas.
pub fn check_json(text: &str, bare: bool) -> Result<(), String> {
    let text = &jsonc::strip(text);
    let plain: String = parse(text, bare)
        .into_iter()
        .map(|s| match s {
            Segment::Literal(s) => s,
            Segment::Expr { .. } => "0",
        })
        .collect();
    serde_json::from_str::<serde::de::IgnoredAny>(&plain).map(|_| ()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_keeps_values_untouched() {
        let src = r#"{"n":12345678901234567890.10,"a":[],"o":{ },"s":"a,{\"é","v":{{x}},"d":{"k":[1,2]},"n":1}"#;
        let out = format_json(src);
        assert!(out.contains("12345678901234567890.10") && out.contains("\"v\": {{x}}"), "{out}");
        assert!(out.contains("\"a\": [],\n  \"o\": {},\n"));
        assert_eq!(out.matches("\"n\"").count(), 2);
        assert_eq!(format_json(&out), out);
        check_json(src, true).unwrap();
        assert!(check_json("{\"a\":}", true).is_err());
    }

    #[test]
    fn format_keeps_comments() {
        let src = "// topo\n{\"a\":1, // um\n/* dois */\n\"b\":[1,/* x */2],\"u\":\"http://h\"\n//,\"c\":3\n}";
        let out = format_json(src);
        assert_eq!(out, "// topo\n{\n  \"a\": 1, // um\n  /* dois */\n  \"b\": [\n    1,\n    /* x */ 2\n  ],\n  \"u\": \"http://h\"\n  //,\"c\":3\n}");
        assert_eq!(format_json(&out), out);
        check_json(src, true).unwrap();
        let p = palette(true);
        let colored = tokens(src, Syntax::Json, p);
        assert!(colored.iter().any(|(r, c)| &src[r.clone()] == "// um" && *c == p.muted));
        assert!(colored.iter().any(|(r, c)| &src[r.clone()] == "\"http://h\"" && *c == p.green));
    }

    #[test]
    fn colors_the_parts_of_a_url() {
        let p = palette(true);
        let url = "https://h/{{v}}/u/:id?lang=pt-br&d={{x}}&ok#f";
        let parts: Vec<_> = tokens(url, Syntax::Url, p).into_iter().map(|(r, c)| (&url[r], c)).collect();
        let m = p.muted;
        let (n, v) = (p.blue, p.green);
        assert_eq!(
            parts,
            [("https://", m), (":id", p.orange), ("?", m), ("lang", n), ("=", m), ("pt-br", v), ("&", m), ("d", n), ("=", m), ("{{x}}", v), ("&", m), ("ok", n), ("#f", m)]
        );
    }

    #[test]
    fn never_panics_and_covers_the_text() {
        let p = palette(true);
        let s = Scope { bare: true, ..Default::default() };
        for t in ["", "\"", "\"\\", "\"é\\é", "{{a}} é <a", "{\"a\":\"{{b}}\",1}", "$", "#", "-", "<!-- é", "\"\\\n\"", "`a\n\\é`/*é", "'\\", "a.delete(1.5e3)//é\n", "/", "?", "&", "é://é/:é?é=é&&=&x#é", "a?b={{c}}&{{d}}=$uuid&", "//é", "{/*é", "[1,//\n]", "{{a//b}}/**/é", "#?&", "?a&?b=c=d"] {
            for syn in [Syntax::Plain, Syntax::Url, Syntax::Json, Syntax::Xml, Syntax::GraphQl, Syntax::Js] {
                let j = job(t, tokens(t, syn, p), expressions(t, &s, true, p), &[], FontId::default(), p);
                assert_eq!(j.text, t);
            }
            format_json(t);
        }
    }
}
