//! Caminhos JSON como `$.itens[*].id`: o subconjunto de JSONPath que se usa no dia a dia.
//! `.campo`, `['campo']`, `[0]`, `[-1]`, `[1:3]`, `[*]`, `.*`, `..campo`, `['a','b']`
//! e filtros como `[?(@.preco > 10)]`, `[?(@.nome == 'Ana')]` ou `[?(@.email)]`.

use serde_json::Value;

const MAX_RESULTS: usize = 100_000;

#[derive(Debug, PartialEq)]
enum Step {
    Keys(Vec<String>),
    Index(i64),
    Slice(Option<i64>, Option<i64>),
    All,
    /// Este passo em qualquer profundidade.
    Deep(Box<Step>),
    Filter(Vec<Step>, Option<(Op, Value)>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Op {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

pub struct Path {
    steps: Vec<Step>,
}

impl Path {
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim();
        let rest = text.strip_prefix('$').unwrap_or(text);
        let (steps, rest) = steps(rest, false).map_err(|at| error(text, at))?;
        if !rest.is_empty() {
            return Err(error(text, rest));
        }
        Ok(Self { steps })
    }

    /// Aponta para um valor só, sem `*`, `..`, fatias nem filtros.
    pub fn single(&self) -> bool {
        self.steps.iter().all(|s| matches!(s, Step::Index(_)) || matches!(s, Step::Keys(k) if k.len() == 1))
    }

    pub fn find<'a>(&self, root: &'a Value) -> Vec<&'a Value> {
        let mut now = vec![root];
        for step in &self.steps {
            let mut next = vec![];
            for v in now {
                apply(step, v, &mut next);
                if next.len() >= MAX_RESULTS {
                    break;
                }
            }
            now = next;
        }
        now
    }

    /// Um valor, ou a lista do que achou se o caminho pode achar vários.
    pub fn select(&self, root: &Value) -> Option<Value> {
        let found = self.find(root);
        if self.single() { found.first().map(|v| (*v).clone()) } else { Some(Value::Array(found.into_iter().cloned().collect())) }
    }
}

fn error(path: &str, rest: &str) -> String {
    let at = path.len() - rest.len().min(path.len());
    trf!(
        "invalid path at character {}: use $.field, $.list[0], $.list[*].field, $..field or $.list[?(@.price > 10)]",
        "caminho inválido no caractere {}: use $.campo, $.lista[0], $.lista[*].campo, $..campo ou $.lista[?(@.preco > 10)]",
        at + 1
    )
}

/// Lê passos até o fim ou até o que não for passo. Dentro de um filtro, para antes do operador.
fn steps(mut rest: &str, inner: bool) -> Result<(Vec<Step>, &str), &str> {
    let mut out = vec![];
    loop {
        if inner {
            rest = rest.trim_start();
        }
        if let Some(r) = rest.strip_prefix("..") {
            let (step, r) = if r.starts_with('[') { bracket(r)? } else { name(r)? };
            out.push(Step::Deep(Box::new(step)));
            rest = r;
        } else if let Some(r) = rest.strip_prefix('.') {
            let (step, r) = name(r)?;
            out.push(step);
            rest = r;
        } else if rest.starts_with('[') {
            let (step, r) = bracket(rest)?;
            out.push(step);
            rest = r;
        } else if out.is_empty() && !rest.is_empty() && !inner && !rest.starts_with(['$', '@']) {
            // `itens[0]` sem o `$.` também vale.
            let (step, r) = name(rest)?;
            out.push(step);
            rest = r;
        } else {
            return Ok((out, rest));
        }
    }
}

fn name(r: &str) -> Result<(Step, &str), &str> {
    if let Some(r) = r.strip_prefix('*') {
        return Ok((Step::All, r));
    }
    let end = r.find(|c: char| matches!(c, '.' | '[' | ' ' | '=' | '!' | '<' | '>' | ')' | ']' | '&' | '|')).unwrap_or(r.len());
    if end == 0 {
        return Err(r);
    }
    Ok((Step::Keys(vec![r[..end].to_owned()]), &r[end..]))
}

fn bracket(r: &str) -> Result<(Step, &str), &str> {
    let r = r.strip_prefix('[').ok_or(r)?.trim_start();
    if let Some(r) = r.strip_prefix('*') {
        return Ok((Step::All, close(r)?));
    }
    if let Some(r) = r.strip_prefix('?') {
        let r = r.trim_start();
        let (r, wrapped) = match r.strip_prefix('(') {
            Some(r) => (r, true),
            None => (r, false),
        };
        let r = r.trim_start().strip_prefix('@').ok_or(r)?;
        let (path, r) = steps(r, true)?;
        let r = r.trim_start();
        let ops = [("==", Op::Eq), ("!=", Op::Ne), ("<=", Op::Le), (">=", Op::Ge), ("<", Op::Lt), (">", Op::Gt), ("=", Op::Eq)];
        let (test, r) = match ops.iter().find(|(t, _)| r.starts_with(t)) {
            Some((t, op)) => {
                let (value, r) = literal(r[t.len()..].trim_start())?;
                (Some((*op, value)), r)
            }
            None => (None, r),
        };
        let r = r.trim_start();
        let r = if wrapped { r.strip_prefix(')').ok_or(r)? } else { r };
        return Ok((Step::Filter(path, test), close(r)?));
    }
    if r.starts_with(['\'', '"']) {
        let mut keys = vec![];
        let mut r = r;
        loop {
            let q = r.chars().next().ok_or(r)?;
            let end = r[1..].find(q).ok_or(r)? + 1;
            keys.push(r[1..end].to_owned());
            r = r[end + 1..].trim_start();
            match r.strip_prefix(',') {
                Some(more) => r = more.trim_start(),
                None => return Ok((Step::Keys(keys), close(r)?)),
            }
        }
    }
    let end = r.find(']').ok_or(r)?;
    let inside = &r[..end];
    let number = |s: &str| if s.trim().is_empty() { Ok(None) } else { s.trim().parse().map(Some).map_err(|_| r) };
    let step = match inside.split_once(':') {
        Some((a, b)) => Step::Slice(number(a)?, number(b)?),
        None => Step::Index(number(inside)?.ok_or(r)?),
    };
    Ok((step, &r[end + 1..]))
}

fn close(r: &str) -> Result<&str, &str> {
    r.trim_start().strip_prefix(']').ok_or(r)
}

fn literal(r: &str) -> Result<(Value, &str), &str> {
    if let Some(q) = r.chars().next().filter(|c| matches!(c, '\'' | '"')) {
        let end = r[1..].find(q).ok_or(r)? + 1;
        return Ok((Value::from(&r[1..end]), &r[end + 1..]));
    }
    let end = r.find([')', ']', ' ']).unwrap_or(r.len());
    let word = &r[..end];
    let value = match word {
        "true" => Value::Bool(true),
        "false" => Value::Bool(false),
        "null" => Value::Null,
        w => Value::from(w.parse::<f64>().map_err(|_| r)?),
    };
    Ok((value, &r[end..]))
}

fn apply<'a>(step: &Step, v: &'a Value, out: &mut Vec<&'a Value>) {
    match step {
        Step::Keys(keys) => out.extend(keys.iter().filter_map(|k| v.get(k))),
        Step::Index(i) => {
            if let Some(a) = v.as_array()
                && let Some(i) = position(*i, a.len())
            {
                out.extend(a.get(i));
            }
        }
        Step::Slice(start, end) => {
            if let Some(a) = v.as_array() {
                let edge = |i: Option<i64>, default: usize| i.map_or(default, |i| position(i, a.len()).unwrap_or(if i < 0 { 0 } else { a.len() }));
                let (start, end) = (edge(*start, 0), edge(*end, a.len()));
                if start < end {
                    out.extend(&a[start..end]);
                }
            }
        }
        Step::All => children(v, out),
        Step::Deep(step) => {
            let mut stack = vec![v];
            while let Some(v) = stack.pop() {
                apply(step, v, out);
                if out.len() >= MAX_RESULTS {
                    return;
                }
                let mut kids = vec![];
                children(v, &mut kids);
                stack.extend(kids.into_iter().rev());
            }
        }
        Step::Filter(path, test) => {
            let mut items = vec![];
            children(v, &mut items);
            for item in items {
                let path = Path { steps: path.iter().map(copy).collect() };
                let found = path.find(item);
                let pass = match test {
                    None => !found.is_empty(),
                    Some((op, want)) => found.first().is_some_and(|got| compare(got, *op, want)),
                };
                if pass {
                    out.push(item);
                }
            }
        }
    }
}

/// Os filtros reaproveitam os passos a cada item.
fn copy(s: &Step) -> Step {
    match s {
        Step::Keys(k) => Step::Keys(k.clone()),
        Step::Index(i) => Step::Index(*i),
        Step::Slice(a, b) => Step::Slice(*a, *b),
        Step::All => Step::All,
        Step::Deep(s) => Step::Deep(Box::new(copy(s))),
        Step::Filter(p, t) => Step::Filter(p.iter().map(copy).collect(), t.clone()),
    }
}

fn children<'a>(v: &'a Value, out: &mut Vec<&'a Value>) {
    match v {
        Value::Array(a) => out.extend(a),
        Value::Object(o) => out.extend(o.values()),
        _ => {}
    }
}

fn position(i: i64, len: usize) -> Option<usize> {
    let i = if i < 0 { len as i64 + i } else { i };
    usize::try_from(i).ok().filter(|i| *i < len)
}

fn compare(got: &Value, op: Op, want: &Value) -> bool {
    use std::cmp::Ordering;
    let order = match (got, want) {
        (Value::Number(a), Value::Number(b)) => a.as_f64().zip(b.as_f64()).and_then(|(a, b)| a.partial_cmp(&b)),
        (Value::String(a), Value::String(b)) => Some(a.cmp(b)),
        (a, b) => (a == b).then_some(Ordering::Equal),
    };
    match op {
        Op::Eq => order == Some(Ordering::Equal),
        Op::Ne => order != Some(Ordering::Equal),
        Op::Lt => order == Some(Ordering::Less),
        Op::Le => matches!(order, Some(Ordering::Less | Ordering::Equal)),
        Op::Gt => order == Some(Ordering::Greater),
        Op::Ge => matches!(order, Some(Ordering::Greater | Ordering::Equal)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn run(path: &str) -> String {
        let doc = json!({
            "loja": "Bread",
            "itens": [
                {"id": 1, "nome": "Café", "preco": 29.9, "tags": ["grão"], "estoque": {"sp": 3}},
                {"id": 2, "nome": "Filtro", "preco": 7.9, "email": null},
                {"id": 3, "nome": "Caneca", "preco": 45, "tags": []}
            ],
            "a b": {"c.d": true}
        });
        match Path::parse(path) {
            Ok(p) => p.select(&doc).map_or("-".into(), |v| v.to_string()),
            Err(_) => "erro".into(),
        }
    }

    #[test]
    fn single_values() {
        assert_eq!(run("$.loja"), "\"Bread\"");
        assert_eq!(run("$.itens[1].id"), "2");
        assert_eq!(run("$.itens[-1].nome"), "\"Caneca\"");
        assert_eq!(run("$['a b'][\"c.d\"]"), "true");
        assert_eq!(run("itens[0].id"), "1");
        assert_eq!(run("$.nada"), "-");
        assert_eq!(run("$.itens[9]"), "-");
    }

    #[test]
    fn many_values() {
        assert_eq!(run("$.itens[*].id"), "[1,2,3]");
        assert_eq!(run("$.itens.*.id"), "[1,2,3]");
        assert_eq!(run("$..id"), "[1,2,3]");
        assert_eq!(run("$..sp"), "[3]");
        assert_eq!(run("$.itens[0:2].id"), "[1,2]");
        assert_eq!(run("$.itens[-2:].id"), "[2,3]");
        assert_eq!(run("$.itens[:-2].id"), "[1]");
        assert_eq!(run("$.itens[0]['id','nome']"), "[1,\"Café\"]");
        assert_eq!(run("$.itens[*].nada"), "[]");
    }

    #[test]
    fn filters() {
        assert_eq!(run("$.itens[?(@.preco > 10)].id"), "[1,3]");
        assert_eq!(run("$.itens[?(@.preco <= 7.9)].id"), "[2]");
        assert_eq!(run("$.itens[?(@.nome == 'Café')].id"), "[1]");
        assert_eq!(run("$.itens[?@.nome != \"Café\"].id"), "[2,3]");
        assert_eq!(run("$.itens[?(@.tags)].id"), "[1,3]");
        assert_eq!(run("$.itens[?(@.email == null)].id"), "[2]");
        assert_eq!(run("$.itens[?(@.estoque.sp >= 3)].nome"), "[\"Café\"]");
        assert_eq!(run("$..[?(@.id == 3)].preco"), "[45]");
    }

    #[test]
    fn mistakes() {
        for bad in ["$.", "$[", "$.itens[x]", "$.itens[?(@.preco > )]", "$.itens[?(@.preco > 1]", "$['a", "$.a b"] {
            assert_eq!(run(bad), "erro", "{bad}");
        }
        assert!(Path::parse("$.a.b[0]").unwrap().single() && !Path::parse("$.a[*]").unwrap().single());
    }
}
