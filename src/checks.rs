//! Verificações de uma resposta sem escrever código: `status = 200`, `$.user.id existe`.

use crate::answers::{Answer, Source, script_path};
use crate::interop::text;
use crate::script::{Status, Test};
use crate::vars::{Problems, Scope};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Op {
    #[default]
    Equals,
    NotEquals,
    Contains,
    NotContains,
    Exists,
    Missing,
    Less,
    Greater,
}

impl Op {
    pub const ALL: [Op; 8] = [Op::Equals, Op::NotEquals, Op::Contains, Op::NotContains, Op::Exists, Op::Missing, Op::Less, Op::Greater];

    pub fn label(self) -> &'static str {
        match self {
            Op::Equals => tr!("is", "é igual a"),
            Op::NotEquals => tr!("is not", "é diferente de"),
            Op::Contains => tr!("contains", "contém"),
            Op::NotContains => tr!("does not contain", "não contém"),
            Op::Exists => tr!("exists", "existe"),
            Op::Missing => tr!("does not exist", "não existe"),
            Op::Less => tr!("is less than", "é menor que"),
            Op::Greater => tr!("is greater than", "é maior que"),
        }
    }

    pub fn has_value(self) -> bool {
        !matches!(self, Op::Exists | Op::Missing)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Check {
    pub enabled: bool,
    /// `status`, `time` (ms), `body`, `header.Nome` ou `$.campo`, como em `$response`.
    pub key: String,
    pub op: Op,
    /// Aceita variáveis.
    pub value: String,
}

impl Default for Check {
    fn default() -> Self {
        Self { enabled: true, key: "status".into(), op: Op::Equals, value: String::new() }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Status,
    Time,
    Json,
    Header,
    Body,
}

impl Kind {
    pub const ALL: [Kind; 5] = [Kind::Status, Kind::Time, Kind::Json, Kind::Header, Kind::Body];

    pub fn label(self) -> &'static str {
        match self {
            Kind::Status => "Status",
            Kind::Time => tr!("Time (ms)", "Tempo (ms)"),
            Kind::Json => tr!("JSON field", "Campo do JSON"),
            Kind::Header => tr!("Header", "Cabeçalho"),
            Kind::Body => tr!("Body", "Corpo"),
        }
    }

    /// O começo de `key`; o resto, quando há, é o que a pessoa digita.
    pub fn start(self) -> &'static str {
        match self {
            Kind::Status => "status",
            Kind::Time => "time",
            Kind::Json => "$",
            Kind::Header => "header.",
            Kind::Body => "body",
        }
    }
}

impl Check {
    pub fn new(key: &str, op: Op, value: &str) -> Self {
        Self { enabled: true, key: key.into(), op, value: value.into() }
    }

    pub fn kind(&self) -> Kind {
        match self.key.as_str() {
            "time" => Kind::Time,
            "body" => Kind::Body,
            k if k.starts_with('$') => Kind::Json,
            k if k.starts_with("header.") => Kind::Header,
            _ => Kind::Status,
        }
    }

    pub fn valid(&self) -> Result<(), String> {
        match self.key.as_str() {
            "status" | "time" | "body" => Ok(()),
            "header." => Err(tr!("write the header's name", "escreva o nome do cabeçalho").into()),
            k if k.starts_with("header.") => Ok(()),
            k if k.starts_with('$') => script_path(k).map(|_| ()),
            k => Err(trf!("invalid target {k:?}; use status, time, body, header.Name or $.field", "alvo inválido {k:?}; use status, time, body, header.Nome ou $.campo")),
        }
    }

    pub fn label(&self, value: &str) -> String {
        let target = match self.kind() {
            k @ (Kind::Status | Kind::Time | Kind::Body) => k.label(),
            _ => &self.key,
        };
        let value: String = value.chars().take(80).collect();
        if self.op.has_value() { format!("{target} {} {value}", self.op.label()) } else { format!("{target} {}", self.op.label()) }
    }

    fn actual(&self, answer: &Answer, time: Duration) -> Result<String, String> {
        match self.kind() {
            Kind::Status => Ok(answer.status.to_string()),
            Kind::Time => Ok(time.as_millis().to_string()),
            Kind::Body => answer.get(&Source::Body),
            Kind::Header => answer.get(&Source::Header(self.key["header.".len()..].to_owned())),
            Kind::Json => answer.get(&Source::Path(self.key.clone())),
        }
    }

    fn run(&self, answer: &Answer, time: Duration, scope: &Scope) -> Test {
        let mut problems = Problems::default();
        let value = scope.resolve(self.value.trim(), &mut problems);
        let result = self.valid().and_then(|()| if problems.is_empty() { Ok(()) } else { Err(problems.message()) }).and_then(|()| {
            let actual = self.actual(answer, time);
            match self.op {
                Op::Exists => return actual.map(|_| ()),
                Op::Missing => return actual.map_or(Ok(()), |v| Err(trf!("it exists: {}", "existe: {}", short(&v)))),
                _ => {}
            }
            let actual = actual?;
            if compare(self, &actual, &value)? { Ok(()) } else { Err(trf!("got {}", "veio {}", short(&actual))) }
        });
        Test {
            name: self.label(&value),
            status: if result.is_ok() { Status::Passed } else { Status::Failed },
            error: result.err().unwrap_or_default(),
        }
    }

    /// O mesmo teste em JavaScript, para levar ao Postman.
    pub fn script(&self) -> String {
        let quote = |s: &str| Value::from(s).to_string();
        let value = match self.kind() {
            Kind::Status => "pm.response.code".into(),
            Kind::Time => "pm.response.responseTime".into(),
            Kind::Body => "pm.response.text()".into(),
            Kind::Header => format!("pm.response.headers.get({})", quote(&self.key["header.".len()..])),
            Kind::Json => format!("pm.response.json(){}", script_path(&self.key).unwrap_or_default()),
        };
        let class = self.value.trim().strip_suffix("xx").filter(|_| self.kind() == Kind::Status);
        let (value, expected) = match class {
            Some(c) => (format!("Math.floor({value} / 100)"), c),
            None => (value, self.value.trim()),
        };
        let expect = match self.op {
            Op::Equals => "expect(text).to.equal(expected)",
            Op::NotEquals => "expect(text).to.not.equal(expected)",
            Op::Contains => "expect(text).to.include(expected)",
            Op::NotContains => "expect(text).to.not.include(expected)",
            Op::Exists => "expect(value).to.not.be.oneOf([undefined, null])",
            Op::Missing => "expect(value).to.be.oneOf([undefined, null])",
            Op::Less => "expect(Number(text)).to.be.below(Number(expected))",
            Op::Greater => "expect(Number(text)).to.be.above(Number(expected))",
        };
        format!(
            "pm.test({}, () => {{\n  const value = {value};\n  const text = typeof value === \"object\" ? JSON.stringify(value) : String(value);\n  const expected = pm.variables.replaceIn({});\n  pm.{expect};\n}});",
            quote(&self.label(self.value.trim())),
            quote(expected)
        )
    }
}

fn short(v: &str) -> String {
    let mut out: String = v.chars().take(200).collect();
    if out.len() < v.len() {
        out.push('…');
    }
    if out.is_empty() { tr!("an empty text", "um texto vazio").into() } else { out }
}

fn compare(check: &Check, actual: &str, value: &str) -> Result<bool, String> {
    let equal = || {
        if let Some(class) = value.strip_suffix("xx").filter(|_| check.kind() == Kind::Status) {
            return actual.starts_with(class);
        }
        let same_number = || Some(actual.parse::<f64>().ok()? == value.parse::<f64>().ok()?);
        // `{"a": 1}` e `{"a":1}` são iguais.
        let same_json = || {
            let both = actual.starts_with(['{', '[']) && value.starts_with(['{', '[']);
            both && matches!((serde_json::from_str::<Value>(actual), serde_json::from_str::<Value>(value)), (Ok(a), Ok(b)) if a == b)
        };
        // Textos longos só de dígitos perderiam precisão como número.
        actual == value || (actual.len() < 16 && same_number() == Some(true)) || same_json()
    };
    let number = |s: &str| s.trim().parse::<f64>().map_err(|_| trf!("{} is not a number", "{} não é um número", short(s)));
    Ok(match check.op {
        Op::Equals => equal(),
        Op::NotEquals => !equal(),
        Op::Contains => actual.contains(value),
        Op::NotContains => !actual.contains(value),
        Op::Less => number(actual)? < number(value)?,
        Op::Greater => number(actual)? > number(value)?,
        Op::Exists | Op::Missing => unreachable!("respondidas antes"),
    })
}

pub fn run(checks: &[Check], answer: &Answer, time: Duration, scope: &Scope) -> Vec<Test> {
    checks.iter().filter(|c| c.enabled).map(|c| c.run(answer, time, scope)).collect()
}

/// O que dá para verificar em uma resposta já recebida, com o valor atual.
pub fn suggestions(answer: &Answer) -> Vec<Check> {
    let mut out = vec![Check::new("status", Op::Equals, &answer.status.to_string())];
    out.extend(answer.paths().into_iter().take(60).map(|(path, _)| {
        let value = answer.get(&Source::Path(path.clone())).unwrap_or_default();
        // Um objeto ou lista inteiros raramente voltam iguais.
        if value.starts_with(['{', '[']) || value.len() > 200 { Check::new(&path, Op::Exists, "") } else { Check::new(&path, Op::Equals, &value) }
    }));
    out
}

/// Para quem lê e escreve pelo MCP.
pub fn to_json(checks: &[Check]) -> Value {
    checks.iter().map(|c| serde_json::json!({"target": c.key, "op": c.op, "value": c.value})).collect()
}

pub fn from_json(v: &Value) -> Result<Vec<Check>, String> {
    v.as_array()
        .ok_or("checks must be a list")?
        .iter()
        .map(|v| {
            let op = if v["op"].is_null() { Op::Equals } else { serde_json::from_value(v["op"].clone()).map_err(|e| format!("checks.op: {e}"))? };
            let check = Check::new(v["target"].as_str().unwrap_or("status"), op, &text(&v["value"]));
            check.valid().map(|()| check)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_what_people_write() {
        let a = Answer::new(201, vec![("Content-Type".into(), "application/json".into())], br#"{"id":7,"n":1.50,"t":"oi","o":{"a": 1},"l":[],"nada":null,"big":"12345678901234567891"}"#.to_vec());
        let mut s = Scope::default();
        s.add("t", &[crate::model::KeyValue::new("id", "7")]);
        let ok = |k: &str, op, v: &str| {
            let t = Check::new(k, op, v).run(&a, Duration::from_millis(120), &s);
            (t.status == Status::Passed, t.error)
        };
        for (k, op, v) in [
            ("status", Op::Equals, "201"), ("status", Op::Equals, "2xx"), ("status", Op::Less, "400"), ("time", Op::Less, "500"),
            ("$.id", Op::Equals, "{{id}}"), ("$.n", Op::Equals, "1.5"), ("$.o", Op::Equals, "{\"a\":1}"), ("$.t", Op::NotEquals, "x"),
            ("$.t", Op::Contains, "o"), ("$.l", Op::Exists, ""), ("$.x.y", Op::Missing, ""), ("header.content-type", Op::Contains, "json"),
            ("$.big", Op::NotEquals, "12345678901234567890"), ("body", Op::NotContains, "erro"),
        ] {
            assert_eq!(ok(k, op, v), (true, String::new()), "{k} {op:?} {v}");
        }
        for (k, op, v) in [("status", Op::Equals, "4xx"), ("$.x", Op::Equals, "1"), ("$.t", Op::Less, "3"), ("$.id", Op::Equals, "{{nada}}"), ("header.", Op::Exists, ""), ("$.x", Op::NotEquals, "1")] {
            let (passed, error) = ok(k, op, v);
            assert!(!passed && !error.is_empty(), "{k} {op:?} {v}");
        }
    }
}
