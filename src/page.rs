//! Lê uma resposta como página: HTML, Markdown, CSV ou texto viram blocos simples.
//! Nada é executado nem baixado; o visual do CSS fica para o navegador.

use html5gum::emitters::default::DefaultEmitter;
use html5gum::{StartTag, Token, Tokenizer};
use std::ops::Range;

const MAX_INPUT: usize = 5 * 1024 * 1024;
const MAX_NODES: usize = 50_000;
const MAX_COLUMNS: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Format {
    Html,
    Markdown,
    Csv,
    Text,
}

/// `None` se não há nada a ganhar mostrando como página.
pub fn format(content_type: &str, body: &str) -> Option<Format> {
    let kind = content_type.split(';').next().unwrap_or_default().trim().to_lowercase();
    match kind.as_str() {
        "text/html" | "application/xhtml+xml" => Some(Format::Html),
        "text/markdown" | "text/x-markdown" => Some(Format::Markdown),
        "text/csv" => Some(Format::Csv),
        "text/plain" => Some(Format::Text),
        "" => {
            let start: String = body.trim_start().chars().take(14).collect::<String>().to_lowercase();
            (start.starts_with("<!doctype html") || start.starts_with("<html")).then_some(Format::Html)
        }
        _ => None,
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub strike: bool,
    /// Posição em `Page::links`.
    pub link: Option<usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    pub text: String,
    pub style: Style,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Normal,
    /// De 1 a 6.
    Heading(u8),
    /// Espaços e quebras como no original.
    Code,
    Plain,
}

#[derive(Debug, PartialEq)]
pub enum Node {
    Text { kind: Kind, indent: u8, quote: u8, marker: String, spans: Vec<Span> },
    Image { src: String, alt: String, link: Option<usize> },
    /// `table` diz de qual tabela é a linha, em `Page::tables`.
    Row { table: usize, head: bool, cells: Vec<Vec<Span>> },
    Rule,
}

#[derive(Debug, Default)]
pub struct Page {
    pub title: String,
    pub nodes: Vec<Node>,
    pub links: Vec<String>,
    /// Letras na maior célula de cada coluna.
    pub tables: Vec<Vec<usize>>,
    pub cut: bool,
}

pub fn read(format: Format, text: &str) -> Page {
    let mut end = text.len().min(MAX_INPUT);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let (text, cut) = (&text[..end], end < text.len());
    let mut page = match format {
        Format::Html => html(text),
        Format::Markdown => {
            use pulldown_cmark::{Options, Parser, html::push_html};
            let mut out = String::new();
            push_html(&mut out, Parser::new_ext(text, Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS));
            html(&out)
        }
        Format::Csv => csv(text),
        Format::Text => {
            let line = |l: &str| Node::Text { kind: Kind::Plain, indent: 0, quote: 0, marker: String::new(), spans: vec![Span { text: l.to_owned(), style: Style::default() }] };
            let mut lines = text.lines();
            let nodes = lines.by_ref().take(MAX_NODES).map(line).collect();
            Page { nodes, cut: lines.next().is_some(), ..Page::default() }
        }
    };
    page.cut |= cut;
    page
}

fn html(text: &str) -> Page {
    let mut r = Reader::default();
    r.feed(text);
    r.flush();
    r.page
}

#[derive(Default)]
struct Reader {
    page: Page,
    spans: Vec<Span>,
    bold: u32,
    italic: u32,
    code: u32,
    strike: u32,
    link: Option<usize>,
    heading: Option<u8>,
    pre: u32,
    quote: u32,
    /// Listas abertas; as numeradas, com o próximo número.
    lists: Vec<Option<u32>>,
    marker: String,
    table: Option<usize>,
    /// Células da linha aberta, e se alguma é dado em vez de título.
    row: Option<(Vec<Vec<Span>>, bool)>,
    /// Elemento escondido e quantos iguais estão abertos dentro dele.
    skip: Option<(String, u32)>,
    title: bool,
    noscript: bool,
}

fn attribute(t: &StartTag<()>, name: &str) -> Option<String> {
    t.attributes.get(name.as_bytes()).map(|v| String::from_utf8_lossy(v).trim().to_owned())
}

const VOID: [&str; 13] = ["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track", "wbr"];

fn block(name: &str) -> bool {
    matches!(
        name,
        "p" | "div" | "section" | "article" | "header" | "footer" | "main" | "nav" | "aside" | "ul" | "ol" | "menu" | "dl" | "dt" | "dd" | "figure" | "figcaption" | "form" | "fieldset" | "legend" | "address" | "details" | "summary" | "center" | "body" | "html" | "caption"
    )
}

impl Reader {
    fn feed(&mut self, text: &str) {
        let mut emitter = DefaultEmitter::default();
        // Sem isto, o conteúdo de um script seria lido como página.
        emitter.naively_switch_states(true);
        for token in Tokenizer::new_with_emitter(text, emitter) {
            let Ok(token) = token;
            if self.page.nodes.len() >= MAX_NODES {
                self.page.cut = true;
                return;
            }
            match token {
                Token::StartTag(t) => {
                    let name = String::from_utf8_lossy(&t.name).into_owned();
                    self.open(&name, &t);
                }
                Token::EndTag(t) => self.close(&String::from_utf8_lossy(&t.name)),
                Token::String(s) => {
                    let text = String::from_utf8_lossy(&s).into_owned();
                    if self.noscript {
                        // Aqui nada roda, então vale o que a página mostra sem scripts.
                        self.noscript = false;
                        self.feed(&text);
                        self.noscript = true;
                    } else {
                        self.text(&text);
                    }
                }
                _ => {}
            }
        }
    }

    fn open(&mut self, name: &str, t: &StartTag<()>) {
        let void = VOID.contains(&name) || t.self_closing;
        if let Some((hidden, depth)) = &mut self.skip {
            *depth += u32::from(hidden == name && !void);
            return;
        }
        let style = attribute(t, "style").unwrap_or_default().replace(' ', "").to_lowercase();
        if !void && (t.attributes.contains_key(&b"hidden"[..]) || style.contains("display:none") || matches!(name, "script" | "style" | "template" | "svg" | "iframe" | "object" | "canvas" | "video" | "audio" | "math")) {
            self.skip = Some((name.to_owned(), 1));
            return;
        }
        match name {
            "title" => self.title = true,
            "noscript" => self.noscript = true,
            "b" | "strong" => self.bold += 1,
            "i" | "em" | "cite" | "var" => self.italic += 1,
            "code" | "kbd" | "samp" | "tt" => self.code += 1,
            "s" | "del" | "strike" => self.strike += 1,
            "a" => {
                self.link = attribute(t, "href").filter(|h| !h.is_empty()).map(|h| {
                    self.page.links.push(h);
                    self.page.links.len() - 1
                });
            }
            "br" => self.push("\n"),
            "hr" => {
                self.flush();
                self.page.nodes.push(Node::Rule);
            }
            "img" => self.image(t),
            "input" => {
                let shown = ["value", "placeholder"].iter().find_map(|k| attribute(t, k).filter(|v| !v.is_empty()));
                match attribute(t, "type").unwrap_or_default().to_lowercase().as_str() {
                    "hidden" | "password" => {}
                    "checkbox" | "radio" => self.push(if t.attributes.contains_key(&b"checked"[..]) { "[x] " } else { "[ ] " }),
                    _ => self.push(&shown.map_or("[      ] ".into(), |v| format!("[{v}] "))),
                }
            }
            "option" | "button" | "label" => self.push(" "),
            "blockquote" => {
                self.flush();
                self.quote += 1;
            }
            "pre" | "textarea" => {
                self.flush();
                self.pre += 1;
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.flush();
                self.heading = Some(name.as_bytes()[1] - b'0');
            }
            "li" => {
                self.flush();
                self.marker = match self.lists.last_mut() {
                    Some(Some(n)) => {
                        *n += 1;
                        format!("{}.", *n - 1)
                    }
                    _ => "•".into(),
                };
            }
            "ul" | "ol" | "menu" => {
                self.flush();
                let start = attribute(t, "start").and_then(|s| s.parse().ok()).unwrap_or(1);
                self.lists.push((name == "ol").then_some(start));
            }
            "table" => {
                // Uma tabela dentro de outra: a de fora só posicionava o conteúdo.
                self.unwrap_row();
                self.flush();
                self.table = None;
                if !attribute(t, "role").is_some_and(|r| r == "presentation" || r == "none") {
                    self.page.tables.push(vec![]);
                    self.table = Some(self.page.tables.len() - 1);
                }
            }
            "tr" => {
                self.end_row();
                self.flush();
                if self.table.is_some() {
                    self.row = Some((vec![], false));
                }
            }
            "td" | "th" => {
                self.end_cell();
                if self.table.is_some() {
                    let row = self.row.get_or_insert_default();
                    row.1 |= name == "td";
                    row.0.push(vec![]);
                } else {
                    self.flush();
                }
            }
            _ if block(name) => self.flush(),
            _ => {}
        }
    }

    fn close(&mut self, name: &str) {
        if let Some((hidden, depth)) = &mut self.skip {
            if hidden == name {
                *depth -= 1;
                if *depth == 0 {
                    self.skip = None;
                }
            }
            return;
        }
        let less = |n: &mut u32| *n = n.saturating_sub(1);
        match name {
            "title" => self.title = false,
            "noscript" => self.noscript = false,
            "b" | "strong" => less(&mut self.bold),
            "i" | "em" | "cite" | "var" => less(&mut self.italic),
            "code" | "kbd" | "samp" | "tt" => less(&mut self.code),
            "s" | "del" | "strike" => less(&mut self.strike),
            "a" => self.link = None,
            "option" | "button" | "label" => self.push(" "),
            "blockquote" => {
                self.flush();
                less(&mut self.quote);
            }
            "pre" | "textarea" => {
                self.flush();
                less(&mut self.pre);
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.flush();
                self.heading = None;
            }
            "li" => {
                self.flush();
                self.marker.clear();
            }
            "ul" | "ol" | "menu" => {
                self.flush();
                self.lists.pop();
                self.marker.clear();
            }
            "td" | "th" => {
                self.end_cell();
                if self.table.is_none() {
                    self.flush();
                }
            }
            "tr" => {
                self.end_row();
                self.flush();
            }
            "table" => {
                self.end_row();
                self.flush();
                self.table = None;
            }
            _ if block(name) => self.flush(),
            _ => {}
        }
    }

    fn text(&mut self, text: &str) {
        if self.skip.is_some() {
        } else if self.title {
            self.page.title.push_str(text.trim());
        } else if self.pre > 0 {
            let text = text.replace('\r', "");
            // A quebra logo depois de <pre> não conta.
            let text = if self.spans.is_empty() { text.strip_prefix('\n').unwrap_or(&text) } else { &text };
            self.push(text);
        } else {
            let mut out = String::with_capacity(text.len());
            for c in text.chars() {
                match c {
                    ' ' | '\n' | '\t' | '\r' | '\u{c}' => {
                        if !out.ends_with(' ') {
                            out.push(' ');
                        }
                    }
                    '\u{200b}' | '\u{ad}' | '\u{feff}' => {}
                    c => out.push(c),
                }
            }
            self.push(&out);
        }
    }

    fn push(&mut self, text: &str) {
        let style = Style { bold: self.bold > 0, italic: self.italic > 0, code: self.code > 0 && self.pre == 0, strike: self.strike > 0, link: self.link };
        let (pre, table) = (self.pre > 0, self.table.is_some());
        let spans = match &mut self.row {
            Some((cells, _)) => match cells.last_mut() {
                Some(cell) => cell,
                None => return,
            },
            // Só espaços, entre as linhas.
            None if table && text.trim().is_empty() => return,
            None => &mut self.spans,
        };
        let mut text = text;
        if !pre {
            let before = spans.last().and_then(|s| s.text.chars().last());
            if matches!(before, None | Some(' ' | '\n')) {
                text = text.strip_prefix(' ').unwrap_or(text);
            }
            if before.is_none() {
                text = text.trim_start_matches('\n');
            }
        }
        if text.is_empty() {
            return;
        }
        match spans.last_mut() {
            Some(last) if last.style == style => last.text.push_str(text),
            _ => spans.push(Span { text: text.to_owned(), style }),
        }
    }

    fn image(&mut self, t: &StartTag<()>) {
        let src = attribute(t, "src").or_else(|| attribute(t, "data-src")).unwrap_or_default();
        let alt = attribute(t, "alt").unwrap_or_default();
        let dot = |k| attribute(t, k).is_some_and(|v| v == "1" || v == "0");
        // Imagens de um ponto só servem para rastrear.
        if src.is_empty() || dot("width") || dot("height") {
            return;
        }
        if self.row.is_some() {
            self.push(&alt);
            return;
        }
        let link = self.link;
        self.flush();
        self.page.nodes.push(Node::Image { src, alt, link });
    }

    /// Termina o bloco aberto. Dentro de uma célula, vira uma quebra de linha.
    fn flush(&mut self) {
        if let Some((cells, _)) = &self.row {
            if cells.last().is_some_and(|c| c.last().is_some_and(|s| !s.text.ends_with('\n'))) {
                self.push("\n");
            }
            return;
        }
        let spans = tidy(std::mem::take(&mut self.spans), self.pre > 0);
        if spans.is_empty() {
            return;
        }
        let kind = match self.heading {
            _ if self.pre > 0 => Kind::Code,
            Some(n) => Kind::Heading(n),
            None => Kind::Normal,
        };
        let marker = std::mem::take(&mut self.marker);
        self.page.nodes.push(Node::Text { kind, indent: self.lists.len().min(12) as u8, quote: self.quote.min(6) as u8, marker, spans });
    }

    fn end_cell(&mut self) {
        if let Some(cell) = self.row.as_mut().and_then(|(cells, _)| cells.last_mut()) {
            *cell = tidy(std::mem::take(cell), false);
        }
    }

    fn end_row(&mut self) {
        self.end_cell();
        let Some((cells, data)) = self.row.take() else { return };
        if let Some(table) = self.table {
            self.page.row(table, !data, cells);
        }
    }

    fn unwrap_row(&mut self) {
        let Some((cells, _)) = self.row.take() else { return };
        for cell in cells {
            self.spans = cell;
            self.flush();
        }
    }
}

impl Page {
    fn row(&mut self, table: usize, head: bool, mut cells: Vec<Vec<Span>>) {
        cells.truncate(MAX_COLUMNS);
        if cells.iter().all(|c| c.is_empty()) {
            return;
        }
        let widths = &mut self.tables[table];
        for (i, cell) in cells.iter().enumerate() {
            let text: String = cell.iter().map(|s| s.text.as_str()).collect();
            let longest = text.lines().map(|l| l.chars().count()).max().unwrap_or(0);
            match widths.get_mut(i) {
                Some(w) => *w = longest.max(*w),
                None => widths.push(longest),
            }
        }
        self.nodes.push(Node::Row { table, head, cells });
    }
}

/// Tira os espaços do fim, e o bloco inteiro se só havia espaços.
fn tidy(mut spans: Vec<Span>, pre: bool) -> Vec<Span> {
    while let Some(last) = spans.last_mut() {
        let end = if pre { last.text.trim_end_matches('\n').len() } else { last.text.trim_end_matches([' ', '\n']).len() };
        last.text.truncate(end);
        if !last.text.is_empty() {
            break;
        }
        spans.pop();
    }
    spans
}

fn csv(text: &str) -> Page {
    let first = text.lines().next().unwrap_or_default();
    let separator = [',', ';', '\t'].into_iter().max_by_key(|c| (first.matches(*c).count(), *c == ',')).unwrap_or(',');
    let mut page = Page { tables: vec![vec![]], ..Page::default() };
    let (mut cells, mut cell, mut quoted) = (vec![], String::new(), false);
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    let span = |t: String| if t.is_empty() { vec![] } else { vec![Span { text: t, style: Style::default() }] };
    loop {
        let c = chars.next();
        match c {
            Some('"') if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                cell.push('"');
            }
            Some('"') if quoted => quoted = false,
            Some('"') if cell.is_empty() => quoted = true,
            Some('\r') if !quoted => {}
            Some(c) if quoted || (c != separator && c != '\n') => cell.push(c),
            end => {
                cells.push(span(std::mem::take(&mut cell)));
                if end != Some(separator) {
                    let head = page.nodes.is_empty();
                    page.row(0, head, std::mem::take(&mut cells));
                }
                if end.is_none() {
                    return page;
                }
                if page.nodes.len() >= MAX_NODES {
                    page.cut = true;
                    return page;
                }
            }
        }
    }
}

/// Endereço de um link da página. Só os que fazem sentido abrir fora do app.
pub fn resolve(base: &str, link: &str) -> Option<url::Url> {
    let url = match url::Url::parse(base) {
        Ok(base) => base.join(link),
        Err(_) => url::Url::parse(link),
    };
    url.ok().filter(|u| matches!(u.scheme(), "http" | "https" | "mailto"))
}

/// Bytes de uma imagem escrita na própria página.
pub fn data_image(src: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    let (kind, data) = src.strip_prefix("data:image/")?.split_once(',')?;
    let data: String = data.chars().filter(|c| !c.is_whitespace()).collect();
    if !kind.ends_with(";base64") || kind.starts_with("svg") {
        return None;
    }
    base64::engine::general_purpose::STANDARD.decode(data).ok()
}

/// Aponta os endereços relativos para o site de onde a página veio.
pub fn with_base(body: &[u8], base: &str) -> Vec<u8> {
    let lower = body[..body.len().min(64 * 1024)].to_ascii_lowercase();
    let find = |what: &[u8]| lower.windows(what.len()).position(|w| w == what);
    let after = |at: usize| lower[at..].iter().position(|b| *b == b'>').map(|i| at + i + 1);
    if find(b"<base").is_some() {
        return body.to_vec();
    }
    let head = [&b"<head>"[..], b"<head "].iter().filter_map(|t| find(t)).min();
    let at = head.and_then(after).or_else(|| find(b"<html").and_then(after)).or_else(|| find(b"<!doctype").and_then(after)).unwrap_or(0);
    let base = base.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;");
    [&body[..at], format!("<base href=\"{base}\">").as_bytes(), &body[at..]].concat()
}

/// Trechos do texto de um bloco, na ordem, com o estilo de cada um.
pub fn parts(spans: &[Span]) -> Vec<(Range<usize>, &Style)> {
    let mut at = 0;
    spans
        .iter()
        .map(|s| {
            let range = at..at + s.text.len();
            at = range.end;
            (range, &s.style)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Uma linha por bloco: tipo e texto.
    fn outline(p: &Page) -> Vec<String> {
        let text = |s: &[Span]| s.iter().map(|s| s.text.as_str()).collect::<String>();
        p.nodes
            .iter()
            .map(|n| match n {
                Node::Text { kind, indent, quote, marker, spans } => {
                    let k = match kind {
                        Kind::Heading(n) => format!("h{n}"),
                        Kind::Code => "pre".into(),
                        Kind::Plain => "txt".into(),
                        Kind::Normal => "p".into(),
                    };
                    format!("{k}{}{}{marker} {}", ">".repeat(*quote as usize), "-".repeat(*indent as usize), text(spans))
                }
                Node::Image { src, alt, .. } => format!("img {src} {alt}"),
                Node::Row { head, cells, .. } => format!("{}{}", if *head { "th " } else { "td " }, cells.iter().map(|c| text(c)).collect::<Vec<_>>().join("|")),
                Node::Rule => "hr".into(),
            })
            .collect()
    }
    fn html(t: &str) -> Page {
        read(Format::Html, t)
    }

    #[test]
    fn text_lists_and_quotes() {
        let p = html("<!doctype html><html><head><title> Olá </title><style>p{}</style></head><body><h1>T&iacute;tulo</h1>\n <p>Um   <b>dois</b>\n três<br>quatro<p>Outro</p><ol start=3><li>a<li>b<ul><li><p>c</p></ul></ol><blockquote>q</blockquote><hr><pre>\n  x\n y\n</pre></body>");
        assert_eq!(p.title, "Olá");
        assert_eq!(outline(&p), ["h1 Título", "p Um dois três\nquatro", "p Outro", "p-3. a", "p-4. b", "p--• c", "p> q", "hr", "pre   x\n y"]);
        let Node::Text { spans, .. } = &p.nodes[1] else { panic!() };
        assert_eq!(spans.iter().filter(|s| s.style.bold).map(|s| s.text.as_str()).collect::<Vec<_>>(), ["dois"]);
    }

    #[test]
    fn hidden_things_stay_hidden() {
        let p = html("<script>var a = '<p>não</p>';</script><div hidden><div>a</div>b</div><p style='display: none'>c</p><template><p>d</p></template><input type=password value=senha><noscript><p>Ligue o <b>JavaScript</b></p></noscript><svg><text>e</text></svg><p>fim");
        assert_eq!(outline(&p), ["p Ligue o JavaScript", "p fim"]);
        assert!(html("<div id=root></div><script src=a.js></script>").nodes.is_empty());
    }

    #[test]
    fn tables() {
        let p = html("<table><thead><tr><th>Nome<th>Preço</thead><tr><td>Café<td>R$ 10<br>à vista<tr><td><p>Chá</p><td></table><p>fim");
        assert_eq!(outline(&p), ["th Nome|Preço", "td Café|R$ 10\nà vista", "td Chá|", "p fim"]);
        assert_eq!(p.tables, [[4, 7]]);
        // As de e-mail antigo só posicionam.
        let p = html("<table><tr><td>Oi<table><tr><td>a<td>b</table></td><td><p>depois</p></table>");
        assert_eq!(outline(&p), ["p Oi", "td a|b", "p depois"]);
    }

    #[test]
    fn links_and_images() {
        let p = html("<p>Veja <a href='/a?x=1&amp;y=2'>aqui</a>.</p><img src=logo.png alt=Logo><img src=p.gif width=1 height=1>");
        assert_eq!(p.links, ["/a?x=1&y=2"]);
        assert_eq!(outline(&p), ["p Veja aqui.", "img logo.png Logo"]);
        assert_eq!(resolve("https://h.com/b/c", "/a").unwrap().as_str(), "https://h.com/a");
        assert!(resolve("https://h.com", "javascript:alert(1)").is_none() && resolve("https://h.com", "file:///etc/passwd").is_none());
        assert_eq!(data_image("data:image/png;base64,aGk=").unwrap(), b"hi");
        assert!(data_image("https://h/x.png").is_none());
    }

    #[test]
    fn markdown_csv_and_text() {
        let p = read(Format::Markdown, "# T\n\n- [x] a\n- b **c**\n\n| A | B |\n|---|---|\n| 1 | 2 |\n\n```\nx < y\n```");
        assert_eq!(outline(&p), ["h1 T", "p-• [x] a", "p-• b c", "th A|B", "td 1|2", "pre x < y"]);
        let p = read(Format::Csv, "\u{feff}nome;obs\r\n\"a \"\"b\"\"\";\"x;y\nz\"\r\nc;\r\n");
        assert_eq!(outline(&p), ["th nome|obs", "td a \"b\"|x;y\nz", "td c|"]);
        assert_eq!(outline(&read(Format::Text, "a\n\n  b")), ["txt a", "txt ", "txt   b"]);
    }

    #[test]
    fn formats_and_base() {
        assert_eq!(format("text/html; charset=utf-8", ""), Some(Format::Html));
        assert_eq!(format("", "\n<!DOCTYPE html><p>"), Some(Format::Html));
        assert_eq!((format("application/json", "{}"), format("", "oi")), (None, None));
        let based = |t: &str| String::from_utf8(with_base(t.as_bytes(), "https://h/?a=1&b=\"")).unwrap();
        assert_eq!(based("<!DOCTYPE html><html><HEAD lang=x><p>"), "<!DOCTYPE html><html><HEAD lang=x><base href=\"https://h/?a=1&amp;b=&quot;\"><p>");
        assert!(based("<html><header>x").starts_with("<html><base "));
        assert!(based("<p>").starts_with("<base ") && !based("<head><base href=/>").contains("https"));
    }

    #[test]
    fn survives_broken_and_huge_pages() {
        let t = "<table><tr><li><pre><a href=x><b><blockquote><td></table></ul></pre>é<h1><ol><img src=a><noscript><noscript></p>";
        for i in (0..=t.len()).filter(|i| t.is_char_boundary(*i)) {
            html(&t[..i]);
        }
        let p = html(&"<p>é</p>".repeat(700_000));
        assert!(p.cut && p.nodes.len() <= MAX_NODES);
    }
}
