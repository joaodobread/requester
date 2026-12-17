//! Interpolação de `{{variavel}}` e geradores dinâmicos (`{{$uuid}}`, `$futureDate(7d)`).

use crate::answers::{self, Answer, Answers};
use crate::model::{KeyValue, Node, Workspace};
use crate::proto::{ProtoSet, Servers};
use chrono::{DateTime, Duration, Local, Months, SecondsFormat, Utc};
use rand::Rng;
use rand::seq::IndexedRandom;
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;
use uuid::Uuid;

pub struct Generator {
    pub name: &'static str,
    /// Inglês, português.
    args: Both,
    help: Both,
    /// Pode ser usado sem chaves. Nomes que colidem com sintaxes comuns
    /// (`$timestamp` do MongoDB, por exemplo) exigem `{{ }}`.
    pub bare: bool,
}

type Both = (&'static str, &'static str);

const fn g(name: &'static str, args: Both, help: Both, bare: bool) -> Generator {
    Generator { name, args, help, bare }
}

impl Generator {
    pub fn args(&self) -> &'static str {
        tr!(self.args.0, self.args.1)
    }

    pub fn help(&self) -> &'static str {
        tr!(self.help.0, self.help.1)
    }
}

pub const GENERATORS: &[Generator] = &[
    g("uuid", ("", ""), ("Random UUID v4", "UUID v4 aleatório"), true),
    g("guid", ("", ""), ("Same as $uuid", "O mesmo que $uuid"), true),
    g("uuidv7", ("", ""), ("UUID v7, sortable by time", "UUID v7, ordenável por tempo"), true),
    g("presentDate", ("(format)", "(formato)"), ("Today's date", "Data de hoje"), true),
    g("presentDateTime", ("(format)", "(formato)"), ("Current date and time, with offset", "Data e hora atuais, com fuso"), true),
    g("futureDate", ("(offset, format)", "(prazo, formato)"), ("Future date; without an offset, up to 1 year ahead", "Data futura; sem prazo, até 1 ano à frente"), true),
    g("futureDateTime", ("(offset, format)", "(prazo, formato)"), ("Future date and time", "Data e hora futuras"), true),
    g("pastDate", ("(offset, format)", "(prazo, formato)"), ("Past date; without an offset, up to 1 year ago", "Data passada; sem prazo, até 1 ano atrás"), true),
    g("pastDateTime", ("(offset, format)", "(prazo, formato)"), ("Past date and time", "Data e hora passadas"), true),
    g("isoTimestamp", ("", ""), ("Current date and time in UTC (ISO 8601)", "Data e hora atuais em UTC (ISO 8601)"), true),
    g("timestamp", ("", ""), ("Seconds since 1970", "Segundos desde 1970"), false),
    g("timestampMs", ("", ""), ("Milliseconds since 1970", "Milissegundos desde 1970"), false),
    g("randomInt", ("(min, max)", "(min, max)"), ("Random integer; 0 to 1000 by default", "Inteiro aleatório; padrão 0 a 1000"), true),
    g("randomFloat", ("(min, max)", "(min, max)"), ("2 decimal places; 0 to 1000 by default", "Decimal com 2 casas; padrão 0 a 1000"), true),
    g("randomBoolean", ("", ""), ("true or false", "true ou false"), true),
    g("randomString", ("(length)", "(tamanho)"), ("Letters and digits; 16 by default", "Letras e números; padrão 16"), true),
    g("randomHex", ("(length)", "(tamanho)"), ("Hexadecimal; 16 by default", "Hexadecimal; padrão 16"), true),
    g("randomFirstName", ("", ""), ("First name", "Primeiro nome"), true),
    g("randomLastName", ("", ""), ("Last name", "Sobrenome"), true),
    g("randomFullName", ("", ""), ("Full name", "Nome completo"), true),
    g("randomEmail", ("", ""), ("Email at example.com", "E-mail em example.com"), true),
    g("randomUserName", ("", ""), ("Username", "Nome de usuário"), true),
    g("randomPassword", ("(length)", "(tamanho)"), ("Password; 16 by default", "Senha; padrão 16"), true),
    g("randomPhoneNumber", ("", ""), ("Brazilian mobile number", "Celular brasileiro"), true),
    g("randomCPF", ("", ""), ("CPF with valid check digits, digits only", "CPF com dígitos válidos, só números"), true),
    g("randomCNPJ", ("", ""), ("CNPJ with valid check digits, digits only", "CNPJ com dígitos válidos, só números"), true),
    g("randomIP", ("", ""), ("IPv4 address", "Endereço IPv4"), true),
    g("randomUrl", ("", ""), ("URL at example.com", "URL em example.com"), true),
    g("randomColor", ("", ""), ("Hexadecimal color", "Cor hexadecimal"), true),
    g("randomWord", ("", ""), ("Word", "Palavra"), true),
    g("randomWords", ("(amount)", "(quantidade)"), ("Several words; 3 by default", "Várias palavras; padrão 3"), true),
    g("randomLoremSentence", ("", ""), ("Filler sentence", "Frase de preenchimento"), true),
    g("randomCity", ("", ""), ("City", "Cidade"), true),
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Segment<'a> {
    Literal(&'a str),
    /// `raw` inclui as chaves; `inner` é a expressão limpa.
    Expr { raw: &'a str, inner: &'a str },
}

/// Divide o texto em trechos literais e expressões.
pub fn parse(text: &str, bare: bool) -> Vec<Segment<'_>> {
    let mut out = vec![];
    let mut literal = 0;
    let mut i = 0;
    let bytes = text.as_bytes();
    while i < bytes.len() {
        let end = if text[i..].starts_with("{{") {
            text[i + 2..].find("}}").and_then(|n| {
                let inner = &text[i + 2..i + 2 + n];
                // `{{{"a":1}}` em JSON não é uma variável.
                let ok = !inner.trim().is_empty() && !inner.contains(['{', '\n']);
                ok.then(|| (i + 4 + n, inner.trim()))
            })
        } else if bare && bytes[i] == b'$' {
            bare_generator(text, i)
        } else {
            None
        };
        match end {
            Some((end, inner)) => {
                if literal < i {
                    out.push(Segment::Literal(&text[literal..i]));
                }
                out.push(Segment::Expr { raw: &text[i..end], inner });
                i = end;
                literal = end;
            }
            None => i += text[i..].chars().next().map_or(1, char::len_utf8),
        }
    }
    if literal < text.len() {
        out.push(Segment::Literal(&text[literal..]));
    }
    out
}

fn bare_generator(text: &str, at: usize) -> Option<(usize, &str)> {
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let bytes = text.as_bytes();
    if at > 0 && (word(bytes[at - 1]) || matches!(bytes[at - 1], b'$' | b'\\')) {
        return None;
    }
    let mut end = at + 1 + bytes[at + 1..].iter().take_while(|b| word(**b)).count();
    if &text[at + 1..end] == answers::NAME {
        let args = text[end..].strip_prefix('(')?;
        let close = end + 2 + answers::scan(args).1?;
        return (!text[at..close].contains('\n')).then(|| (close, &text[at..close]));
    }
    GENERATORS.iter().find(|g| g.bare && g.name == &text[at + 1..end])?;
    if bytes.get(end) == Some(&b'(')
        && let Some(close) = text[end..].find(')')
        && !text[end..end + close].contains('\n')
    {
        end += close + 1;
    }
    Some((end, &text[at..end]))
}

#[derive(Clone, Debug, Default)]
pub struct Scope {
    pub vars: HashMap<String, (String, String)>,
    pub bare: bool,
    /// Requests que `$response` pode citar: id, caminho com as pastas e tamanho do nome no fim.
    pub requests: Vec<(Uuid, String, usize)>,
    pub answers: Answers,
    pub protos: Vec<Arc<ProtoSet>>,
    pub servers: Servers,
    pub environment: Option<Uuid>,
    pub request: Option<Uuid>,
    /// Início do envio: respostas velhas demais em relação a ele não servem.
    pub sending: Option<Instant>,
}

/// O que sobrou sem valor e o que falhou ao gerar.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Problems {
    pub missing: BTreeSet<String>,
    pub errors: BTreeSet<String>,
    /// Requests que precisam ser enviadas antes, por causa de `$response`.
    pub needs: BTreeSet<Uuid>,
}

impl Problems {
    pub fn is_empty(&self) -> bool {
        self.missing.is_empty() && self.errors.is_empty()
    }

    pub fn message(&self) -> String {
        let mut parts = vec![];
        if !self.missing.is_empty() {
            parts.push(trf!("No value: {}", "Sem valor: {}", self.missing.iter().cloned().collect::<Vec<_>>().join(", ")));
        }
        parts.extend(self.errors.iter().cloned());
        parts.join(" · ")
    }
}

impl Scope {
    /// Precedência: ambiente ativo > pasta mais próxima > pastas acima > globais.
    pub fn for_node(ws: &Workspace, id: Option<Uuid>) -> Self {
        let mut scope = Scope { bare: ws.settings.bare_generators, ..Default::default() };
        scope.add(tr!("Globals", "Globais"), &ws.globals);
        if let Some(id) = id {
            for f in ws.ancestors(id) {
                scope.add(&f.name, &f.variables);
            }
        }
        if let Some(env) = ws.active_environment() {
            scope.add(&env.name, &env.variables);
            scope.environment = Some(env.id);
        }
        fn list(items: &[Node], path: &str, out: &mut Vec<(Uuid, String, usize)>) {
            for n in items {
                let full = format!("{path}{}", n.name());
                match n {
                    Node::Request(r) => out.push((r.id, full, r.name.len())),
                    Node::Folder(f) => list(&f.items, &format!("{full}/"), out),
                }
            }
        }
        list(&ws.items, "", &mut scope.requests);
        scope.answers = ws.answers.clone();
        scope.protos = ws.protos.clone();
        scope.servers = ws.servers.clone();
        scope.request = id;
        scope
    }

    /// Como citar cada request: o nome, ou o caminho se ele se repete.
    pub fn references(&self) -> Vec<&str> {
        let name = |(_, path, n): &(Uuid, String, usize)| path[path.len() - n..].to_owned();
        let mut count: HashMap<String, usize> = HashMap::new();
        for r in &self.requests {
            *count.entry(name(r)).or_default() += 1;
        }
        self.requests.iter().map(|r| if count[&name(r)] == 1 { &r.1[r.1.len() - r.2..] } else { r.1.as_str() }).collect()
    }

    pub fn find_request(&self, name: &str) -> Result<Uuid, String> {
        let matching = |test: &dyn Fn(&str, &str) -> bool| -> Vec<&(Uuid, String, usize)> {
            self.requests.iter().filter(|(_, path, n)| test(path, &path[path.len() - n..])).collect()
        };
        let mut found = matching(&|path, _| path == name);
        if found.is_empty() {
            found = matching(&|_, leaf| leaf == name);
        }
        if found.is_empty() {
            let end = format!("/{name}");
            found = matching(&|path, _| path.ends_with(&end));
        }
        match found[..] {
            [(id, ..)] => Ok(*id),
            [] => Err(trf!("there is no saved request called “{name}”", "não há request salva chamada “{name}”")),
            [(_, a, _), (_, b, _), ..] => Err(trf!("more than one request is called “{name}”; write the folder too, as in “{a}” or “{b}”", "mais de uma request se chama “{name}”; escreva também a pasta, como em “{a}” ou “{b}”")),
        }
    }

    pub fn answer(&self, id: Uuid) -> Option<&Answer> {
        self.answers.get(&(id, self.environment)).map(|a| a.as_ref())
    }

    /// Valor de `$response(…)`. Sem uma resposta que sirva, diz em `needs` o que enviar antes.
    pub fn response(&self, inner: &str, needs: &mut BTreeSet<Uuid>) -> Result<String, String> {
        let r = answers::reference(answers::arguments(inner).unwrap_or_default())?;
        let id = self.find_request(&r.request)?;
        let answer = self.answer(id);
        // Citar a si mesma é usar a resposta anterior, como o cursor da próxima página.
        let usable = answer.filter(|a| {
            let Some(start) = self.sending.filter(|_| self.request != Some(id)) else { return true };
            let age = start.saturating_duration_since(a.at);
            let failed_before = a.status >= 400 && a.at < start;
            !failed_before && r.max_age.is_none_or(|max| age <= max && (a.at >= start || !max.is_zero()))
        });
        match usable {
            Some(a) => a.get(&r.source).map_err(|e| format!("“{}”: {e}", r.request)),
            None => {
                if self.request != Some(id) {
                    needs.insert(id);
                }
                Err(trf!("“{}” has no response yet", "“{}” ainda não tem resposta", r.request))
            }
        }
    }

    pub fn add(&mut self, origin: &str, vars: &[KeyValue]) {
        for v in vars.iter().filter(|v| v.enabled && !v.key.trim().is_empty()) {
            self.vars.insert(v.key.trim().to_owned(), (v.value.clone(), origin.to_owned()));
        }
    }

    /// Valor bruto e de onde ele vem.
    pub fn get(&self, name: &str) -> Option<(&str, &str)> {
        self.vars.get(name).map(|(v, o)| (v.as_str(), o.as_str()))
    }

    pub fn names(&self) -> Vec<&str> {
        let mut names: Vec<_> = self.vars.keys().map(String::as_str).collect();
        names.sort_unstable();
        names
    }

    pub fn is_known(&self, inner: &str) -> bool {
        match inner.strip_prefix('$') {
            Some(call) => {
                let (name, _) = split_call(call);
                if name == answers::NAME {
                    return answers::arguments(inner).and_then(|a| answers::reference(a).ok()).is_some_and(|r| self.find_request(&r.request).is_ok());
                }
                GENERATORS.iter().any(|g| g.name == name)
            }
            None => self.vars.contains_key(inner),
        }
    }

    pub fn resolve(&self, text: &str, problems: &mut Problems) -> String {
        self.resolve_with(text, self.bare, problems, |s| s.to_owned(), |s| s.to_owned())
    }

    /// Só `{{ }}`: em GraphQL, `$nome` já é sintaxe da linguagem.
    pub fn resolve_braces(&self, text: &str, problems: &mut Problems) -> String {
        self.resolve_with(text, false, problems, |s| s.to_owned(), |s| s.to_owned())
    }

    /// Permite codificar de forma diferente o texto digitado e os valores inseridos.
    pub fn resolve_with(
        &self,
        text: &str,
        bare: bool,
        problems: &mut Problems,
        literal: impl Fn(&str) -> String,
        value: impl Fn(&str) -> String,
    ) -> String {
        let mut out = String::with_capacity(text.len());
        for seg in parse(text, bare) {
            match seg {
                Segment::Literal(s) => out.push_str(&literal(s)),
                Segment::Expr { raw, inner } => match self.eval(inner, &mut vec![], problems) {
                    Some(v) => out.push_str(&value(&v)),
                    None => out.push_str(raw),
                },
            }
        }
        out
    }

    fn eval(&self, inner: &str, stack: &mut Vec<String>, problems: &mut Problems) -> Option<String> {
        if let Some(call) = inner.strip_prefix('$') {
            let (name, args) = split_call(call);
            if name == answers::NAME {
                return self.response(inner, &mut problems.needs).map_err(|e| problems.errors.insert(format!("$response: {e}"))).ok();
            }
            return match generate(name, &args) {
                Some(Ok(v)) => Some(v),
                Some(Err(e)) => {
                    problems.errors.insert(format!("${name}: {e}"));
                    None
                }
                None => {
                    problems.missing.insert(inner.to_owned());
                    None
                }
            };
        }
        let Some((value, _)) = self.vars.get(inner) else {
            problems.missing.insert(inner.to_owned());
            return None;
        };
        if stack.iter().any(|s| s == inner) {
            problems.errors.insert(trf!("circular reference in {{{{{inner}}}}}", "referência circular em {{{{{inner}}}}}"));
            return None;
        }
        stack.push(inner.to_owned());
        let mut out = String::new();
        for seg in parse(value, self.bare) {
            match seg {
                Segment::Literal(s) => out.push_str(s),
                Segment::Expr { raw, inner } => match self.eval(inner, stack, problems) {
                    Some(v) => out.push_str(&v),
                    None => out.push_str(raw),
                },
            }
        }
        stack.pop();
        Some(out)
    }
}

/// Aceita `futureDate(7d, %d/%m/%Y)` e `futureDate 7d %d/%m/%Y`.
fn split_call(call: &str) -> (&str, Vec<&str>) {
    let end = call.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(call.len());
    let (name, rest) = call.split_at(end);
    let rest = rest.trim();
    let args: Vec<&str> = match rest.strip_prefix('(').and_then(|r| r.strip_suffix(')')) {
        Some(inner) => inner.split(',').map(str::trim).collect(),
        None => rest.split_whitespace().collect(),
    };
    (name, args.into_iter().filter(|a| !a.is_empty()).collect())
}

#[derive(Clone, Copy)]
enum Span {
    Fixed(Duration),
    Months(u32),
}

/// `7d`, `12h`, `30min`, `2w`, `3M` (meses), `1y`; número puro = dias.
fn parse_span(s: &str) -> Option<Span> {
    let split = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let n: i64 = s[..split].parse().ok()?;
    Some(match &s[split..] {
        "s" => Span::Fixed(Duration::try_seconds(n)?),
        "min" => Span::Fixed(Duration::try_minutes(n)?),
        "h" => Span::Fixed(Duration::try_hours(n)?),
        "" | "d" => Span::Fixed(Duration::try_days(n)?),
        "w" => Span::Fixed(Duration::try_weeks(n)?),
        "M" => Span::Months(n.try_into().ok()?),
        "y" => Span::Months(u32::try_from(n).ok()?.checked_mul(12)?),
        _ => return None,
    })
}

pub fn duration(s: &str) -> Option<std::time::Duration> {
    match parse_span(s)? {
        Span::Fixed(d) => d.to_std().ok(),
        Span::Months(n) => std::time::Duration::from_secs(60 * 60 * 24 * 30).checked_mul(n),
    }
}

fn format_date(at: DateTime<Local>, format: &str) -> Result<String, String> {
    use std::fmt::Write;
    let mut out = String::new();
    write!(out, "{}", at.format(format)).map_err(|_| trf!("invalid date format: {format}", "formato de data inválido: {format}"))?;
    Ok(out)
}

fn date(args: &[&str], direction: i32, with_time: bool) -> Result<String, String> {
    let mut at = Local::now();
    let mut format_args = args;
    if direction != 0 {
        // O primeiro argumento é prazo, a menos que já seja um formato.
        let span = match args.first() {
            Some(a) if !a.contains('%') => {
                format_args = &args[1..];
                parse_span(a).ok_or_else(|| trf!("invalid offset: {a} (use 7d, 12h, 30min, 2w, 3M or 1y)", "prazo inválido: {a} (use 7d, 12h, 30min, 2w, 3M ou 1y)"))?
            }
            _ => Span::Fixed(Duration::days(rand::rng().random_range(1..=365))),
        };
        at = match (span, direction > 0) {
            (Span::Fixed(d), true) => at.checked_add_signed(d),
            (Span::Fixed(d), false) => at.checked_sub_signed(d),
            (Span::Months(m), true) => at.checked_add_months(Months::new(m)),
            (Span::Months(m), false) => at.checked_sub_months(Months::new(m)),
        }
        .ok_or(tr!("date out of the supported range", "data fora do intervalo suportado"))?;
    }
    match format_args {
        [] if with_time => Ok(at.to_rfc3339_opts(SecondsFormat::Secs, false)),
        [] => format_date(at, "%Y-%m-%d"),
        parts => format_date(at, &parts.join(" ")),
    }
}

const FIRST: &[&str] = &[
    "Ana", "Bruno", "Camila", "Diego", "Eduarda", "Felipe", "Gabriela", "Heitor", "Isabela", "Lucas", "Mariana",
    "Nicolas", "Olivia", "Pedro", "Rafaela", "Sofia", "Thiago", "Valentina",
];
const LAST: &[&str] = &[
    "Almeida", "Barbosa", "Cardoso", "Costa", "Ferreira", "Gomes", "Lima", "Martins", "Oliveira", "Pereira", "Ribeiro",
    "Rocha", "Santos", "Silva", "Souza",
];
const WORDS: &[&str] = &[
    "lorem", "ipsum", "dolor", "sit", "amet", "consectetur", "adipiscing", "elit", "sed", "tempor", "incididunt",
    "labore", "magna", "aliqua", "veniam", "nostrud", "ullamco", "laboris", "nisi", "commodo",
];
const CITIES: &[&str] =
    &["São Paulo", "Rio de Janeiro", "Belo Horizonte", "Curitiba", "Recife", "Salvador", "Fortaleza", "Porto Alegre"];

fn pick(list: &[&'static str]) -> &'static str {
    list.choose(&mut rand::rng()).copied().unwrap_or_default()
}

fn chars(args: &[&str], alphabet: &[u8]) -> Result<String, String> {
    let n = match args.first() {
        Some(a) => a.parse().ok().filter(|n| (1..=100_000).contains(n)).ok_or(tr!("the length must be between 1 and 100000", "o tamanho deve ir de 1 a 100000"))?,
        None => 16,
    };
    let mut rng = rand::rng();
    Ok((0..n).map(|_| alphabet[rng.random_range(0..alphabet.len())] as char).collect())
}

fn range<T: std::str::FromStr + PartialOrd + Copy>(args: &[&str], default: (T, T)) -> Result<(T, T), String> {
    let num = |s: &str| s.parse::<T>().map_err(|_| trf!("invalid number: {s}", "número inválido: {s}"));
    let (min, max) = match args {
        [] => default,
        [max] => (default.0, num(max)?),
        [min, max, ..] => (num(min)?, num(max)?),
    };
    if min <= max { Ok((min, max)) } else { Err(tr!("the minimum is greater than the maximum", "o mínimo é maior que o máximo").into()) }
}

/// Dígito verificador módulo 11 usado por CPF e CNPJ; pesos crescem da direita até `max_weight`.
fn check_digit(digits: &[u32], max_weight: u32) -> u32 {
    let sum: u32 = digits.iter().rev().enumerate().map(|(i, d)| d * (i as u32 % (max_weight - 1) + 2)).sum();
    match sum % 11 {
        0 | 1 => 0,
        r => 11 - r,
    }
}

fn document(random: usize, suffix: &[u32], max_weight: u32) -> String {
    let mut rng = rand::rng();
    let mut digits: Vec<u32> = (0..random).map(|_| rng.random_range(0..10)).collect();
    if digits.iter().all(|d| *d == digits[0]) {
        digits[0] = (digits[0] + 1) % 10; // sequências repetidas são rejeitadas por validadores
    }
    digits.extend(suffix);
    for _ in 0..2 {
        digits.push(check_digit(&digits, max_weight));
    }
    digits.iter().map(u32::to_string).collect()
}

/// `None` se o gerador não existe.
pub fn generate(name: &str, args: &[&str]) -> Option<Result<String, String>> {
    const ALNUM: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut rng = rand::rng();
    Some(Ok(match name {
        "uuid" | "guid" => Uuid::new_v4().to_string(),
        "uuidv7" => Uuid::now_v7().to_string(),
        "presentDate" => return Some(date(args, 0, false)),
        "presentDateTime" => return Some(date(args, 0, true)),
        "futureDate" => return Some(date(args, 1, false)),
        "futureDateTime" => return Some(date(args, 1, true)),
        "pastDate" => return Some(date(args, -1, false)),
        "pastDateTime" => return Some(date(args, -1, true)),
        "isoTimestamp" => Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
        "timestamp" => Utc::now().timestamp().to_string(),
        "timestampMs" => Utc::now().timestamp_millis().to_string(),
        "randomInt" => return Some(range(args, (0i64, 1000)).map(|(a, b)| rng.random_range(a..=b).to_string())),
        "randomFloat" => {
            return Some(range(args, (0f64, 1000.0)).and_then(|(a, b)| {
                let v = a + (b - a) * rng.random::<f64>();
                if v.is_finite() { Ok(format!("{v:.2}")) } else { Err(tr!("invalid range", "intervalo inválido").into()) }
            }));
        }
        "randomBoolean" => rng.random::<bool>().to_string(),
        "randomString" => return Some(chars(args, ALNUM)),
        "randomHex" => return Some(chars(args, b"0123456789abcdef")),
        "randomPassword" => {
            return Some(chars(args, b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnpqrstuvwxyz23456789!@#*-_"));
        }
        "randomFirstName" => pick(FIRST).into(),
        "randomLastName" => pick(LAST).into(),
        "randomFullName" => format!("{} {}", pick(FIRST), pick(LAST)),
        "randomEmail" => {
            format!("{}.{}{}@example.com", pick(FIRST), pick(LAST), rng.random_range(1..10000)).to_lowercase()
        }
        "randomUserName" => format!("{}_{}", pick(FIRST), rng.random_range(1..10000)).to_lowercase(),
        "randomPhoneNumber" => format!("+55119{:08}", rng.random_range(0..100_000_000)),
        "randomCPF" => document(9, &[], 12),
        "randomCNPJ" => document(8, &[0, 0, 0, 1], 9),
        "randomIP" => {
            (0..4).map(|_| rng.random_range(1..255).to_string()).collect::<Vec<_>>().join(".")
        }
        "randomUrl" => format!("https://{}.example.com/{}", pick(WORDS), pick(WORDS)),
        "randomColor" => format!("#{:06x}", rng.random_range(0..0x100_0000)),
        "randomWord" => pick(WORDS).into(),
        "randomWords" => {
            let n = match args.first().map(|a| a.parse::<usize>()) {
                None => 3,
                Some(Ok(n)) if (1..=10_000).contains(&n) => n,
                _ => return Some(Err(tr!("the amount must be between 1 and 10000", "a quantidade deve ir de 1 a 10000").into())),
            };
            (0..n).map(|_| pick(WORDS)).collect::<Vec<_>>().join(" ")
        }
        "randomLoremSentence" => {
            let s = (0..8).map(|_| pick(WORDS)).collect::<Vec<_>>().join(" ");
            format!("{}{}.", s[..1].to_uppercase(), &s[1..])
        }
        "randomCity" => pick(CITIES).into(),
        _ => return None,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope(vars: &[(&str, &str)]) -> Scope {
        let mut s = Scope { bare: true, ..Default::default() };
        s.add("t", &vars.iter().map(|(k, v)| KeyValue::new(*k, *v)).collect::<Vec<_>>());
        s
    }
    fn run(s: &Scope, t: &str) -> (String, Problems) {
        let mut p = Problems::default();
        (s.resolve(t, &mut p), p)
    }

    #[test]
    fn resolves_nested_and_reports_missing() {
        let s = scope(&[("host", "{{proto}}://x"), ("proto", "https")]);
        let (out, p) = run(&s, "{{ host }}/é/{{nope}}");
        assert_eq!(out, "https://x/é/{{nope}}");
        assert!(p.missing.contains("nope"));
    }

    #[test]
    fn cycle_does_not_hang() {
        let (_, p) = run(&scope(&[("a", "{{b}}"), ("b", "{{a}}")]), "{{a}}");
        assert!(!p.errors.is_empty());
    }

    #[test]
    fn every_generator_works() {
        for gen_ in GENERATORS {
            let v = generate(gen_.name, &[]).expect(gen_.name).expect(gen_.name);
            assert!(!v.is_empty() && !v.contains('$'), "{}", gen_.name);
        }
    }

    #[test]
    fn bare_generators_respect_boundaries() {
        let s = scope(&[]);
        let (out, p) = run(&s, "$uuid");
        assert!(Uuid::parse_str(&out).is_ok() && p.is_empty());
        for same in ["a$uuid", "$uuidx", "$$uuid", "\\$uuid", "{\"$date\": 1}", "{\"$timestamp\": 1}", "R$ 10", "$"] {
            assert_eq!(run(&s, same).0, same);
        }
        assert_eq!(run(&s, "{\"a\":{\"b\":{}}}").0, "{\"a\":{\"b\":{}}}");
        let off = Scope::default();
        assert_eq!(run(&off, "$uuid").0, "$uuid");
        assert_ne!(run(&off, "{{$uuid}}").0, "{{$uuid}}");
    }

    #[test]
    fn date_arguments() {
        let s = scope(&[]);
        let expected = (Local::now() + Duration::days(7)).format("%d/%m/%Y").to_string();
        assert_eq!(run(&s, "$futureDate(7d, %d/%m/%Y)").0, expected);
        assert_eq!(run(&s, "{{$futureDate 7d %d/%m/%Y}}").0, expected);
        let today = Local::now().format("%Y-%m-%d").to_string();
        assert!(run(&s, "$futureDate").0 > today && run(&s, "$pastDate").0 < today);
        assert_eq!(run(&s, "$presentDate").0, today);
        for bad in ["$futureDate(xx)", "$futureDate(99999999999y)", "$presentDate(%Q)", "$futureDate(999999999999999999d)"] {
            assert!(!run(&s, bad).1.errors.is_empty(), "{bad}");
        }
    }

    #[test]
    fn known_check_digits() {
        assert_eq!(check_digit(&[5, 2, 9, 9, 8, 2, 2, 4, 7], 12), 2);
        assert_eq!(check_digit(&[5, 2, 9, 9, 8, 2, 2, 4, 7, 2], 12), 5);
        assert_eq!(check_digit(&[1, 1, 2, 2, 2, 3, 3, 3, 0, 0, 0, 1], 9), 8);
        assert_eq!(check_digit(&[1, 1, 2, 2, 2, 3, 3, 3, 0, 0, 0, 1, 8], 9), 1);
        assert_eq!(generate("randomCPF", &[]).unwrap().unwrap().len(), 11);
        assert_eq!(generate("randomCNPJ", &[]).unwrap().unwrap().len(), 14);
    }

    #[test]
    fn environment_beats_folder_beats_globals() {
        use crate::model::*;
        let r = Request::default();
        let id = r.id;
        let f = Folder {
            variables: vec![KeyValue::new("a", "folder"), KeyValue::new("b", "folder")],
            items: vec![Node::Request(Box::new(r))],
            ..Default::default()
        };
        let env = Environment { variables: vec![KeyValue::new("a", "env")], ..Default::default() };
        let ws = Workspace {
            items: vec![Node::Folder(f)],
            globals: vec![KeyValue::new("b", "global"), KeyValue::new("c", "global")],
            active_env: Some(env.id),
            environments: vec![env],
            ..Default::default()
        };
        assert_eq!(run(&Scope::for_node(&ws, Some(id)), "{{a}} {{b}} {{c}}").0, "env folder global");
    }

    #[test]
    fn response_is_reused_only_when_it_fits() {
        use crate::model::*;
        use std::sync::Arc;
        use std::time::Duration as Wait;
        let node = |name: &str| Node::Request(Box::new(Request { name: name.into(), ..Default::default() }));
        let (dev, prod) = (Environment::default(), Environment::default());
        let items = vec![node("Login"), Node::Folder(Folder { name: "A".into(), items: vec![node("Me"), node("List")], ..Default::default() }), node("Me")];
        let (login, me) = (items[0].id(), items[2].id());
        let mut ws = Workspace { items, active_env: Some(dev.id), environments: vec![dev.clone(), prod.clone()], ..Default::default() };
        // Dez segundos depois da resposta, a pessoa envia outra request.
        let mut check = |text: &str, status: u16, env: Uuid, from: Uuid| {
            let answer = Answer::new(status, vec![], r#"{"t":"{{x}}"}"#.into());
            let start = answer.at + Wait::from_secs(10);
            ws.answers = Answers::from([((login, Some(dev.id)), Arc::new(answer))]);
            ws.active_env = Some(env);
            let scope = Scope { sending: Some(start), bare: true, ..Scope::for_node(&ws, Some(from)) };
            let (out, p) = run(&scope, text);
            (out, p.needs.into_iter().collect::<Vec<_>>(), p.errors.len())
        };
        let ok = |v: &str| (v.to_owned(), vec![], 0);
        // O valor entra como veio: o que o servidor mandou não é expandido.
        assert_eq!(check("a $response(Login, $.t) b", 200, dev.id, me), ok("a {{x}} b"));
        assert_eq!(check("{{$response(Login, $.t, 1min)}}", 200, dev.id, me), ok("{{x}}"));
        for (text, status, env) in [("$response(Login, $.t)", 401, dev.id), ("$response(Login, $.t)", 200, prod.id), ("$response(Login, $.t, 5s)", 200, dev.id), ("$response(Login, $.t, 0)", 200, dev.id)] {
            assert_eq!(check(text, status, env, me).1, [login], "{text} {status}");
        }
        // A si mesma, só a resposta anterior: nunca pede um envio.
        assert_eq!(check("$response(Login, $.t, 0)", 200, dev.id, login), ok("{{x}}"));
        assert_eq!(check("$response(Login, $.t)", 200, prod.id, login).1.len(), 0);
        // Nome que não existe ou que se repete é erro, não um envio.
        for text in ["$response(Nope, $.t)", "$response(Me, $.t)", "$response(Login, t)"] {
            let (_, needs, errors) = check(text, 200, dev.id, me);
            assert_eq!((needs.len(), errors), (0, 1), "{text}");
        }
        assert_eq!(check("$response(A/Me, $.t)", 200, dev.id, login).1.len(), 1);
        assert_eq!(Scope::for_node(&ws, None).references(), ["Login", "A/Me", "List", "Me"]);
    }
}
