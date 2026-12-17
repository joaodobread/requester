//! `$response(Login, $.token)`: usa em uma request o que outra respondeu.

use serde_json::Value;
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use uuid::Uuid;

pub const NAME: &str = "response";
pub const CALL: &str = "$response(";

/// Última resposta de uma request. Só na memória: costuma ter tokens.
#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    pub at: Instant,
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    json: OnceLock<Option<Value>>,
}

/// Por request e ambiente: o token de um ambiente não serve, nem deve ir, para outro.
pub type Answers = HashMap<(Uuid, Option<Uuid>), Arc<Answer>>;

impl Answer {
    pub fn new(status: u16, headers: Vec<(String, String)>, body: Vec<u8>) -> Self {
        Self { at: Instant::now(), status, headers, body, json: OnceLock::new() }
    }

    pub fn json(&self) -> Option<&Value> {
        self.json.get_or_init(|| serde_json::from_slice(&self.body).ok()).as_ref()
    }

    pub fn get(&self, source: &Source) -> Result<String, String> {
        let status = self.status;
        match source {
            Source::Status => Ok(status.to_string()),
            Source::Body => Ok(String::from_utf8_lossy(&self.body).into_owned()),
            Source::Header(name) => {
                let found = self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name));
                found.map(|(_, v)| v.clone()).ok_or_else(|| trf!("the response (status {status}) has no header {name}", "a resposta (status {status}) não tem o cabeçalho {name}"))
            }
            Source::Path(path) => {
                let steps = steps(path)?;
                let mut v = self.json().ok_or_else(|| trf!("the response (status {status}) is not JSON", "a resposta (status {status}) não é JSON"))?;
                for s in &steps {
                    let next = match s {
                        Step::Key(k) => v.get(k.as_ref()),
                        Step::Index(i) => v.as_array().and_then(|a| a.get(usize::try_from(if *i < 0 { a.len() as i64 + i } else { *i }).ok()?)),
                    };
                    v = next.ok_or_else(|| trf!("{path} does not exist in the response (status {status})", "{path} não existe na resposta (status {status})"))?;
                }
                Ok(crate::interop::text(v))
            }
        }
    }

    /// Caminhos dos valores do corpo, para sugerir. De cada lista, só o primeiro item.
    pub fn paths(&self) -> Vec<(String, String)> {
        fn go(v: &Value, at: String, depth: usize, out: &mut Vec<(String, String)>) {
            if out.len() >= 300 || depth > 8 {
                return;
            }
            match v {
                Value::Object(o) => {
                    for (k, v) in o {
                        let plain = !k.is_empty() && k.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-'));
                        let quote = if k.contains('\'') { '"' } else { '\'' };
                        go(v, if plain { format!("{at}.{k}") } else { format!("{at}[{quote}{k}{quote}]") }, depth + 1, out);
                    }
                }
                Value::Array(a) => {
                    if let Some(v) = a.first() {
                        go(v, format!("{at}[0]"), depth + 1, out);
                    }
                }
                v => out.push((at, crate::interop::text(v))),
            }
        }
        let mut out = vec![];
        if let Some(v) = self.json() {
            go(v, "$".into(), 0, &mut out);
        }
        out
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    Body,
    Path(String),
    Header(String),
    Status,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Reference {
    pub request: String,
    pub source: Source,
    /// Mais velha que isto, a request é enviada de novo antes.
    pub max_age: Option<Duration>,
}

/// O que está entre os parênteses, se a expressão for esta.
pub fn arguments(inner: &str) -> Option<&str> {
    inner.strip_prefix('$')?.strip_prefix(NAME)?.trim_start().strip_prefix('(')?.trim_end().strip_suffix(')')
}

/// Separa nas vírgulas e acha o `)` que fecha, ignorando o que está entre aspas ou em
/// outros parênteses. Aspas só valem no começo de um argumento ou depois de `[`, para
/// não tropeçar no apóstrofo de um nome.
pub fn scan(text: &str) -> (Vec<&str>, Option<usize>) {
    let (mut args, mut start, mut depth, mut fresh) = (vec![], 0, 0, true);
    let mut quote = None;
    for (i, c) in text.char_indices() {
        if let Some(q) = quote {
            if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '"' | '\'' if fresh => quote = Some(c),
            '(' => depth += 1,
            ')' if depth == 0 => {
                args.push(text[start..i].trim());
                return (args, Some(i));
            }
            ')' => depth -= 1,
            ',' if depth == 0 => {
                args.push(text[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
        fresh = matches!(c, ',' | '[') || (fresh && c == ' ');
    }
    args.push(text[start..].trim());
    (args, None)
}

pub fn unquote(s: &str) -> &str {
    ['"', '\''].iter().find_map(|q| s.strip_prefix(*q)?.strip_suffix(*q)).unwrap_or(s)
}

/// O nome como deve ser escrito na expressão.
pub fn quoted(name: &str) -> Cow<'_, str> {
    if scan(name) == (vec![name], None) && !name.starts_with(['"', '\'']) && !name.contains(['(', ')', '{', '}']) {
        name.into()
    } else {
        let quote = if name.contains('\'') { '"' } else { '\'' };
        format!("{quote}{name}{quote}").into()
    }
}

pub fn reference(arguments: &str) -> Result<Reference, String> {
    let args = scan(arguments).0;
    let request = unquote(args[0]).to_owned();
    if request.is_empty() || args.len() > 3 {
        return Err(tr!("use $response(Request name, $.field)", "use $response(Nome da request, $.campo)").into());
    }
    let source = match args.get(1).copied().unwrap_or_default() {
        "" | "$" => Source::Body,
        "status" => Source::Status,
        s if s.starts_with('$') => {
            steps(s)?;
            Source::Path(s.to_owned())
        }
        s => match s.strip_prefix("header.") {
            Some(h) => Source::Header(h.to_owned()),
            None => return Err(trf!("write $.{s}, header.{s} or status", "escreva $.{s}, header.{s} ou status")),
        },
    };
    let max_age = match args.get(2) {
        None => None,
        Some(a) => Some(crate::vars::duration(a).ok_or_else(|| trf!("invalid age {a:?}; use 30s, 15min, 1h or 0", "idade inválida {a:?}; use 30s, 15min, 1h ou 0"))?),
    };
    Ok(Reference { request, source, max_age })
}

enum Step<'a> {
    Key(Cow<'a, str>),
    Index(i64),
}

/// O caminho como se escreve em JavaScript, sem falhar no meio quando algo não existe.
pub fn script_path(path: &str) -> Result<String, String> {
    let part = |s: Step| match s {
        Step::Key(k) => format!("?.[{}]", Value::from(k.as_ref())),
        Step::Index(i) => format!("?.at?.({i})"),
    };
    Ok(steps(path)?.into_iter().map(part).collect())
}

/// `$.a.b[0]['c d'][-1]`
fn steps(path: &str) -> Result<Vec<Step<'_>>, String> {
    let bad = || trf!("invalid path {path}; use $.field, $.list[0] or $['field']", "caminho inválido {path}; use $.campo, $.lista[0] ou $['campo']");
    let mut rest = path.strip_prefix('$').ok_or_else(bad)?;
    let mut out = vec![];
    while !rest.is_empty() {
        if let Some(r) = rest.strip_prefix('.') {
            let end = r.find(['.', '[']).unwrap_or(r.len());
            if end == 0 {
                return Err(bad());
            }
            out.push(Step::Key(r[..end].into()));
            rest = &r[end..];
        } else {
            let r = rest.strip_prefix('[').ok_or_else(bad)?;
            if let Some(q) = r.chars().next().filter(|c| matches!(c, '"' | '\'')) {
                let end = r[1..].find(q).ok_or_else(bad)? + 1;
                out.push(Step::Key(r[1..end].into()));
                rest = r[end + 1..].strip_prefix(']').ok_or_else(bad)?;
            } else {
                let end = r.find(']').ok_or_else(bad)?;
                out.push(Step::Index(r[..end].trim().parse().map_err(|_| bad())?));
                rest = &r[end + 1..];
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_values() {
        let body = r#"{"token":"abc","n":7,"a b":{"c.d":true},"l":[{"id":1},{"id":2}]}"#;
        let a = Answer::new(201, vec![("Location".into(), "/x".into())], body.into());
        let get = |args: &str| reference(args).and_then(|r| a.get(&r.source));
        for (args, value) in [
            ("Login, $.token", "abc"),
            ("Login, $.n", "7"),
            ("Login, $['a b'][\"c.d\"]", "true"),
            ("Login, $.l[1].id", "2"),
            ("Login, $.l[-1].id", "2"),
            ("Login, $.l[0]", "{\"id\":1}"),
            ("Login, status", "201"),
            ("Login, header.location", "/x"),
            ("Login", body),
            ("'Login, (v2)', $.token, 15min", "abc"),
        ] {
            assert_eq!(get(args).as_deref(), Ok(value), "{args}");
        }
        for bad in ["", "Login, token", "Login, $.nope", "Login, $.l[9]", "Login, $.l[-9]", "Login, $.token, xx", "Login, $..x", "Login, $[", "Login, header.no"] {
            assert!(get(bad).is_err(), "{bad}");
        }
        assert_eq!(a.paths()[2], ("$['a b']['c.d']".into(), "true".into()));
        for (path, value) in a.paths() {
            assert_eq!(a.get(&Source::Path(path)), Ok(value));
        }
    }

    #[test]
    fn names_survive_quoting() {
        for name in ["Login", "Get user's list", "A, b", "Login (v2)", "'x'", "GET /users/{id}", "a)"] {
            let text = format!("{}, status)", quoted(name));
            let (args, end) = scan(&text);
            assert_eq!((unquote(args[0]), end), (name, Some(text.len() - 1)), "{text}");
        }
    }
}
