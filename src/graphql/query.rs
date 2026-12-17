//! Leitura tolerante de uma query: aceita o texto pela metade, como fica enquanto se digita.

use super::schema::{Field, Input, Kind, Schema, TypeRef};
use crate::vars::{self, Segment};
use std::collections::BTreeSet;
use std::ops::Range;

pub type Span = Range<usize>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tok {
    Name,
    /// `$nome`
    Var,
    /// `@nome`
    Directive,
    Number,
    Text,
    /// `{{variável}}` do app, que pode valer por qualquer coisa.
    Template,
    Comment,
    Spread,
    Mark(u8),
    Bad,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Token {
    pub kind: Tok,
    pub span: Span,
}

/// Espaços e vírgulas não contam.
pub fn tokens(text: &str) -> Vec<Token> {
    let mut templates = vec![];
    let mut at = 0;
    for s in vars::parse(text, false) {
        match s {
            Segment::Literal(s) => at += s.len(),
            Segment::Expr { raw, .. } => {
                templates.push(at..at + raw.len());
                at += raw.len();
            }
        }
    }
    let mut templates = templates.into_iter().peekable();
    let b = text.as_bytes();
    let word = |c: &u8| c.is_ascii_alphanumeric() || *c == b'_';
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        let start = i;
        while templates.next_if(|t| t.start < i).is_some() {}
        let kind = match b[i] {
            c if c.is_ascii_whitespace() || c == b',' => {
                i += 1;
                continue;
            }
            _ if templates.peek().is_some_and(|t| t.start == i) => {
                i = templates.next().map_or(i + 1, |t| t.end);
                Tok::Template
            }
            b'#' => {
                i = text[i..].find('\n').map_or(b.len(), |n| i + n);
                Tok::Comment
            }
            b'"' if text[i..].starts_with("\"\"\"") => {
                i = text[i + 3..].find("\"\"\"").map_or(b.len(), |n| i + n + 6);
                Tok::Text
            }
            b'"' => {
                i += 1;
                while i < b.len() && b[i] != b'"' && b[i] != b'\n' {
                    i += if b[i] == b'\\' && b.get(i + 1).is_some_and(|c| *c != b'\n') { 2 } else { 1 };
                }
                i = (i + usize::from(b.get(i) == Some(&b'"'))).min(b.len());
                while !text.is_char_boundary(i) {
                    i += 1;
                }
                Tok::Text
            }
            b'.' if text[i..].starts_with("...") => {
                i += 3;
                Tok::Spread
            }
            c @ (b'$' | b'@') => {
                i += 1 + b[i + 1..].iter().take_while(|c| word(c)).count();
                if c == b'$' { Tok::Var } else { Tok::Directive }
            }
            c if c.is_ascii_digit() || c == b'-' => {
                i += 1 + b[i + 1..].iter().take_while(|c| word(c) || matches!(c, b'.' | b'+' | b'-')).count();
                Tok::Number
            }
            c if word(&c) => {
                i += b[i..].iter().take_while(|c| word(c)).count();
                Tok::Name
            }
            c @ (b'{' | b'}' | b'(' | b')' | b'[' | b']' | b':' | b'=' | b'!' | b'|' | b'&') => {
                i += 1;
                Tok::Mark(c)
            }
            _ => {
                i += text[i..].chars().next().map_or(1, char::len_utf8);
                Tok::Bad
            }
        };
        out.push(Token { kind, span: start..i });
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpKind {
    Query,
    Mutation,
    Subscription,
    Fragment,
}

impl OpKind {
    pub const ROOTS: [OpKind; 3] = [OpKind::Query, OpKind::Mutation, OpKind::Subscription];

    pub fn word(self) -> &'static str {
        match self {
            OpKind::Query => "query",
            OpKind::Mutation => "mutation",
            OpKind::Subscription => "subscription",
            OpKind::Fragment => "fragment",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            OpKind::Query => "Query",
            OpKind::Mutation => "Mutation",
            OpKind::Subscription => "Subscription",
            OpKind::Fragment => "Fragment",
        }
    }

    pub fn root(self, schema: &Schema) -> Option<&str> {
        schema.roots.get(self as usize)?.as_deref()
    }
}

#[derive(Clone, Debug)]
pub struct Name {
    pub text: String,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct VarDef {
    /// Sem o `$`.
    pub name: Name,
    pub ty: String,
    pub ty_span: Span,
    pub default: bool,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum Value {
    Var(Name),
    Name(Name),
    /// Texto, número, ou um `{{template}}`, que não dá para conferir.
    Other,
    List(Vec<Value>, Span),
    Object(Vec<Arg>, Span),
    Missing,
}

#[derive(Clone, Debug)]
pub struct Arg {
    pub name: Name,
    /// Do nome ao fim do valor; até a próxima coisa, se falta o valor.
    pub span: Span,
    pub value: Value,
}

#[derive(Clone, Debug, Default)]
pub struct Set {
    /// Inclui as chaves. Sem a de fechar, vai até onde deu.
    pub span: Span,
    pub closed: bool,
    pub items: Vec<Sel>,
}

#[derive(Clone, Debug)]
pub struct Directive {
    pub name: Name,
    pub args: Vec<Arg>,
    pub args_span: Option<Span>,
}

#[derive(Clone, Debug)]
pub enum What {
    Field { name: Name, args: Vec<Arg>, args_span: Option<Span> },
    /// `...Nome`
    Spread(Name),
    /// `... on Tipo`
    Inline(Option<Name>),
    /// `{{template}}`
    Template,
}

#[derive(Clone, Debug)]
pub struct Sel {
    pub what: What,
    pub directives: Vec<Directive>,
    pub set: Option<Set>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Def {
    pub kind: OpKind,
    pub name: Option<Name>,
    /// Onde o nome entraria: depois da palavra, ou `None` na forma curta `{ … }`.
    pub name_at: Option<usize>,
    /// De um fragmento.
    pub on: Option<Name>,
    pub vars: Vec<VarDef>,
    pub vars_span: Option<Span>,
    pub directives: Vec<Directive>,
    pub set: Option<Set>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    pub span: Span,
    pub text: String,
    /// Não impede o envio.
    pub warning: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Doc {
    pub defs: Vec<Def>,
    pub problems: Vec<Problem>,
}

impl Doc {
    pub fn operations(&self) -> impl Iterator<Item = (usize, &Def)> {
        self.defs.iter().enumerate().filter(|(_, d)| d.kind != OpKind::Fragment)
    }

    /// A operação escolhida pelo nome ou, sem ela, a primeira.
    pub fn chosen(&self, name: &str) -> Option<usize> {
        let found = self.operations().find(|(_, d)| !name.is_empty() && d.name.as_ref().is_some_and(|n| n.text == name));
        found.or(self.operations().next()).map(|(i, _)| i)
    }

    /// O `operationName` a enviar: só é preciso quando há mais de uma.
    pub fn operation_name(&self, chosen: &str) -> Option<String> {
        if self.operations().count() < 2 {
            return None;
        }
        self.chosen(chosen).and_then(|i| self.defs[i].name.as_ref()).map(|n| n.text.clone())
    }
}

struct Parser<'a> {
    text: &'a str,
    toks: Vec<Token>,
    at: usize,
    depth: usize,
    problems: Vec<Problem>,
}

pub fn parse(text: &str) -> Doc {
    let toks = tokens(text).into_iter().filter(|t| t.kind != Tok::Comment).collect();
    let mut p = Parser { text, toks, at: 0, depth: 0, problems: vec![] };
    let mut defs = vec![];
    while p.at < p.toks.len() {
        let before = p.at;
        if let Some(d) = p.def() {
            defs.push(d);
        }
        if p.at == before {
            p.at += 1;
        }
    }
    Doc { defs, problems: p.problems }
}

impl Parser<'_> {
    fn peek(&self) -> Option<Tok> {
        self.toks.get(self.at).map(|t| t.kind)
    }

    fn is(&self, c: u8) -> bool {
        self.peek() == Some(Tok::Mark(c))
    }

    fn word(&self) -> &str {
        self.toks.get(self.at).map_or("", |t| &self.text[t.span.clone()])
    }

    fn eat(&mut self, c: u8) -> bool {
        let hit = self.is(c);
        self.at += usize::from(hit);
        hit
    }

    /// Onde a próxima coisa começa.
    fn next_start(&self) -> usize {
        self.toks.get(self.at).map_or(self.text.len(), |t| t.span.start)
    }

    fn last_end(&self) -> usize {
        self.at.checked_sub(1).and_then(|i| self.toks.get(i)).map_or(0, |t| t.span.end)
    }

    fn fail(&mut self, text: impl Into<String>) {
        // Um erro de escrita costuma causar outros; só o primeiro ajuda.
        if self.problems.is_empty() {
            let span = self.toks.get(self.at).map_or(self.last_end().saturating_sub(1)..self.last_end(), |t| t.span.clone());
            self.problems.push(Problem { span, text: text.into(), warning: false });
        }
    }

    fn name(&mut self) -> Option<Name> {
        let t = self.toks.get(self.at).filter(|t| t.kind == Tok::Name)?;
        let n = Name { text: self.text[t.span.clone()].to_owned(), span: t.span.clone() };
        self.at += 1;
        Some(n)
    }

    /// `$nome` ou `@nome`, sem o sinal.
    fn signed(&mut self, kind: Tok) -> Option<Name> {
        let t = self.toks.get(self.at).filter(|t| t.kind == kind)?;
        let n = Name { text: self.text[t.span.start + 1..t.span.end].to_owned(), span: t.span.clone() };
        self.at += 1;
        Some(n)
    }

    fn def(&mut self) -> Option<Def> {
        let start = self.next_start();
        let mut d = Def { kind: OpKind::Query, name: None, name_at: None, on: None, vars: vec![], vars_span: None, directives: vec![], set: None, span: start..start };
        if !self.is(b'{') {
            d.kind = match self.word() {
                "query" => OpKind::Query,
                "mutation" => OpKind::Mutation,
                "subscription" => OpKind::Subscription,
                "fragment" => OpKind::Fragment,
                // Um documento inteiro pode vir de uma variável.
                _ if self.peek() == Some(Tok::Template) => {
                    self.at += 1;
                    return None;
                }
                w => {
                    let text = trf!("Expected query, mutation, subscription or fragment, not “{w}”", "Esperava query, mutation, subscription ou fragment, não “{w}”");
                    self.fail(text);
                    return None;
                }
            };
            self.at += 1;
            d.name_at = Some(self.last_end());
            d.name = self.name().filter(|n| d.kind != OpKind::Fragment || n.text != "on");
            if d.kind == OpKind::Fragment && self.word() == "on" {
                self.at += 1;
                d.on = self.name();
            }
            if self.is(b'(') {
                self.var_defs(&mut d);
            }
            d.directives = self.directives();
        }
        if self.is(b'{') {
            d.set = Some(self.set());
        } else {
            self.fail(tr!("Expected “{”", "Esperava “{”"));
        }
        d.span = start..self.last_end().max(start);
        Some(d)
    }

    fn var_defs(&mut self, d: &mut Def) {
        let start = self.next_start();
        self.at += 1;
        while let Some(name) = self.signed(Tok::Var) {
            let begin = name.span.start;
            let mut ty_span = name.span.end..name.span.end;
            if self.eat(b':') {
                let from = self.next_start();
                while self.eat(b'[') {}
                self.name();
                while self.eat(b']') || self.eat(b'!') {}
                ty_span = from.min(self.last_end())..self.last_end();
            } else {
                self.fail(tr!("The variable needs a type, as in $id: ID!", "A variável precisa de um tipo, como em $id: ID!"));
            }
            let default = self.eat(b'=');
            if default {
                self.value();
            }
            self.directives();
            d.vars.push(VarDef { name, ty: self.text[ty_span.clone()].split_whitespace().collect(), ty_span, default, span: begin..self.last_end() });
        }
        if !self.eat(b')') {
            self.fail(tr!("Expected “)”", "Esperava “)”"));
        }
        let end = if self.last_end() > start && self.text.as_bytes()[self.last_end() - 1] == b')' { self.last_end() } else { self.next_start() };
        d.vars_span = Some(start..end);
    }

    fn directives(&mut self) -> Vec<Directive> {
        let mut out = vec![];
        while let Some(name) = self.signed(Tok::Directive) {
            let (args, args_span) = self.args();
            out.push(Directive { name, args, args_span });
        }
        out
    }

    fn args(&mut self) -> (Vec<Arg>, Option<Span>) {
        if !self.is(b'(') {
            return (vec![], None);
        }
        let start = self.next_start();
        self.at += 1;
        let list = self.arg_list();
        let end = if self.eat(b')') {
            self.last_end()
        } else {
            self.fail(tr!("Expected “)”", "Esperava “)”"));
            self.next_start()
        };
        (list, Some(start..end))
    }

    /// `nome: valor`, dentro de parênteses ou de um objeto.
    fn arg_list(&mut self) -> Vec<Arg> {
        let mut out = vec![];
        loop {
            while self.peek() == Some(Tok::Template) {
                self.at += 1;
            }
            let Some(name) = self.name() else { break };
            let mut value = Value::Missing;
            if self.eat(b':') {
                value = self.value();
            }
            let mut end = self.last_end();
            if matches!(value, Value::Missing) {
                self.fail(trf!("“{}” needs a value", "“{}” precisa de um valor", name.text));
                end = self.next_start();
            }
            out.push(Arg { span: name.span.start..end, name, value });
        }
        out
    }

    fn value(&mut self) -> Value {
        self.depth += 1;
        let start = self.next_start();
        let value = match self.peek() {
            _ if self.depth > 100 => Value::Missing,
            Some(Tok::Var) => self.signed(Tok::Var).map_or(Value::Missing, Value::Var),
            // `a: b: 1` é um valor que falta, e não o valor `b`.
            Some(Tok::Name) if self.toks.get(self.at + 1).is_none_or(|t| t.kind != Tok::Mark(b':')) => self.name().map_or(Value::Missing, Value::Name),
            Some(Tok::Number | Tok::Text | Tok::Template) => {
                self.at += 1;
                Value::Other
            }
            Some(Tok::Mark(b'[')) => {
                self.at += 1;
                let mut items = vec![];
                while !self.is(b']') {
                    match self.value() {
                        Value::Missing => break,
                        v => items.push(v),
                    }
                }
                if !self.eat(b']') {
                    self.fail(tr!("Expected “]”", "Esperava “]”"));
                }
                Value::List(items, start..self.last_end())
            }
            Some(Tok::Mark(b'{')) => {
                self.at += 1;
                let items = self.arg_list();
                let end = if self.eat(b'}') {
                    self.last_end()
                } else {
                    self.fail(tr!("Expected “}”", "Esperava “}”"));
                    self.next_start()
                };
                Value::Object(items, start..end)
            }
            _ => Value::Missing,
        };
        self.depth -= 1;
        value
    }

    fn set(&mut self) -> Set {
        let start = self.next_start();
        self.at += 1;
        self.depth += 1;
        let mut items = vec![];
        while self.depth < 100 {
            let begin = self.next_start();
            let what = match self.peek() {
                Some(Tok::Template) => {
                    self.at += 1;
                    What::Template
                }
                Some(Tok::Spread) => {
                    self.at += 1;
                    if self.word() == "on" {
                        self.at += 1;
                        // Em `... on` sem tipo, o próximo nome pode ser o campo de baixo.
                        What::Inline(self.name())
                    } else if let Some(n) = self.name() {
                        What::Spread(n)
                    } else {
                        What::Inline(None)
                    }
                }
                Some(Tok::Name) => {
                    let Some(mut name) = self.name() else { break };
                    if self.eat(b':') {
                        match self.name() {
                            Some(n) => name = n,
                            None => self.fail(tr!("Expected a field after the alias", "Esperava um campo depois do apelido")),
                        }
                    }
                    let (args, args_span) = self.args();
                    What::Field { name, args, args_span }
                }
                _ => break,
            };
            let directives = self.directives();
            let set = self.is(b'{').then(|| self.set());
            items.push(Sel { what, directives, set, span: begin..self.last_end() });
        }
        self.depth -= 1;
        let closed = self.eat(b'}');
        if !closed {
            let found = self.word().to_owned();
            self.fail(if found.is_empty() { tr!("Expected “}”", "Esperava “}”").to_owned() } else { trf!("Unexpected “{found}”", "“{found}” não deveria estar aqui") });
        } else if items.is_empty() && self.problems.is_empty() {
            let span = start..self.last_end();
            self.problems.push(Problem { span, text: tr!("Choose at least one field", "Escolha ao menos um campo").into(), warning: false });
        }
        Set { span: start..if closed { self.last_end() } else { self.next_start().max(self.last_end()) }, closed, items }
    }
}

// ---------------------------------------------------------------- conferência

struct Check<'a> {
    doc: &'a Doc,
    schema: &'a Schema,
    out: Vec<Problem>,
}

/// Erros de escrita e, com o schema, tudo que o servidor recusaria.
pub fn check(doc: &Doc, schema: Option<&Schema>) -> Vec<Problem> {
    let Some(schema) = schema.filter(|_| doc.problems.is_empty()) else { return doc.problems.clone() };
    let mut c = Check { doc, schema, out: vec![] };
    let several = doc.operations().count() > 1;
    for d in &doc.defs {
        let root = match d.kind {
            OpKind::Fragment => {
                let on = d.on.as_ref();
                if let Some(n) = on.filter(|n| !schema.composite(&n.text)) {
                    c.unknown_type(n);
                }
                on.map(|n| n.text.as_str())
            }
            kind => {
                let root = kind.root(schema);
                if root.is_none() {
                    c.error(d.span.start..d.name_at.unwrap_or(d.span.start + 1), trf!("This server has no {}", "Este servidor não tem {}", kind.word()));
                }
                root
            }
        };
        if several && d.kind != OpKind::Fragment && d.name.is_none() {
            c.error(d.span.start..d.name_at.unwrap_or(d.span.start + 1), tr!("With more than one operation, each needs a name", "Com mais de uma operação, cada uma precisa de um nome").into());
        }
        if let (Some(root), Some(set)) = (root.filter(|r| schema.composite(r)), &d.set) {
            c.set(set, root);
        }
        for v in &d.vars {
            let ty = TypeRef::parse(&v.ty);
            if schema.ty(ty.name()).is_none_or(|t| t.kind.composite()) {
                c.error(v.ty_span.clone(), trf!("There is no input type {}", "Não existe o tipo de entrada {}", ty.name()));
            }
        }
        if d.kind != OpKind::Fragment {
            let mut used = vec![];
            variables(doc, d, &mut used, &mut BTreeSet::new());
            for n in &used {
                if d.vars.iter().all(|v| v.name.text != n.text) {
                    c.error(n.span.clone(), trf!("${} was not declared in the operation", "${} não foi declarada na operação", n.text));
                }
            }
            for v in &d.vars {
                if used.iter().all(|n| n.text != v.name.text) {
                    c.error(v.name.span.clone(), trf!("${} is declared and never used", "${} foi declarada e não é usada", v.name.text));
                }
            }
        }
    }
    c.out.sort_by_key(|p| p.span.start);
    c.out.dedup();
    c.out
}

fn values<'a>(v: &'a Value, out: &mut Vec<&'a Name>) {
    match v {
        Value::Var(n) => out.push(n),
        Value::List(l, _) => l.iter().for_each(|v| values(v, out)),
        Value::Object(l, _) => l.iter().for_each(|a| values(&a.value, out)),
        _ => {}
    }
}

/// Variáveis usadas por uma operação, também pelos fragmentos dela.
pub fn variables<'a>(doc: &'a Doc, def: &'a Def, out: &mut Vec<&'a Name>, seen: &mut BTreeSet<&'a str>) {
    fn directives<'a>(list: &'a [Directive], out: &mut Vec<&'a Name>) {
        list.iter().flat_map(|d| &d.args).for_each(|a| values(&a.value, out));
    }
    fn set<'a>(doc: &'a Doc, s: &'a Set, out: &mut Vec<&'a Name>, seen: &mut BTreeSet<&'a str>) {
        for i in &s.items {
            directives(&i.directives, out);
            match &i.what {
                What::Field { args, .. } => args.iter().for_each(|a| values(&a.value, out)),
                What::Spread(n) if seen.insert(&n.text) => {
                    if let Some(f) = fragment(doc, &n.text) {
                        variables(doc, f, out, seen);
                    }
                }
                _ => {}
            }
            if let Some(s) = &i.set {
                set(doc, s, out, seen);
            }
        }
    }
    directives(&def.directives, out);
    if let Some(s) = &def.set {
        set(doc, s, out, seen);
    }
}

fn fragment<'a>(doc: &'a Doc, name: &str) -> Option<&'a Def> {
    doc.defs.iter().find(|d| d.kind == OpKind::Fragment && d.name.as_ref().is_some_and(|n| n.text == name))
}

impl Check<'_> {
    fn error(&mut self, span: Span, text: String) {
        self.out.push(Problem { span, text, warning: false });
    }

    fn unknown_type(&mut self, n: &Name) {
        self.error(n.span.clone(), trf!("There is no type {} with fields", "Não existe o tipo {} com campos", n.text));
    }

    fn set(&mut self, set: &Set, parent: &str) {
        for i in &set.items {
            match &i.what {
                What::Template => {}
                What::Spread(n) => {
                    if fragment(self.doc, &n.text).is_none() {
                        self.error(n.span.clone(), trf!("There is no fragment {}", "Não existe o fragmento {}", n.text));
                    }
                }
                What::Inline(on) => {
                    let ty = on.as_ref().map_or(parent, |n| n.text.as_str());
                    match (&i.set, self.schema.composite(ty)) {
                        (Some(s), true) => self.set(s, ty),
                        (_, false) => on.iter().for_each(|n| self.unknown_type(n)),
                        (None, true) => self.error(i.span.clone(), tr!("Expected “{” with fields", "Esperava “{” com campos").into()),
                    }
                }
                What::Field { name, .. } if name.text == "__typename" => {}
                What::Field { name, args, .. } => {
                    let schema = self.schema;
                    let Some(field) = meta_or(schema, parent, &name.text) else {
                        self.error(name.span.clone(), trf!("{parent} has no field {}", "{parent} não tem o campo {}", name.text));
                        continue;
                    };
                    if let Some(why) = &field.deprecated {
                        let text = trf!("{} is deprecated. {why}", "{} está obsoleto. {why}", name.text);
                        self.out.push(Problem { span: name.span.clone(), text: text.trim().to_owned(), warning: true });
                    }
                    self.inputs(args, &field.args, &name.span, &name.text);
                    let ty = field.ty.name();
                    match (&i.set, schema.ty(ty).map(|t| t.kind)) {
                        (Some(s), Some(k)) if k.composite() => self.set(s, ty),
                        (Some(s), Some(_)) => self.error(s.span.clone(), trf!("{} is {ty} and has no fields", "{} é {ty} e não tem campos", name.text)),
                        (None, Some(k)) if k.composite() => self.error(name.span.clone(), trf!("{} is {ty}: choose its fields in “{{ }}”", "{} é {ty}: escolha os campos dele em “{{ }}”", name.text)),
                        _ => {}
                    }
                }
            }
        }
    }

    fn inputs(&mut self, given: &[Arg], expected: &[Input], at: &Span, owner: &str) {
        for a in given {
            match expected.iter().find(|e| e.name == a.name.text) {
                None => self.error(a.name.span.clone(), trf!("{owner} has no argument {}", "{owner} não tem o argumento {}", a.name.text)),
                Some(e) => self.value(&a.value, &e.ty),
            }
        }
        let missing: Vec<&str> = expected.iter().filter(|e| e.required() && given.iter().all(|a| a.name.text != e.name)).map(|e| e.name.as_str()).collect();
        if !missing.is_empty() {
            self.error(at.clone(), trf!("{owner} needs {}", "{owner} precisa de {}", missing.join(", ")));
        }
    }

    fn value(&mut self, v: &Value, ty: &TypeRef) {
        let schema = self.schema;
        let Some(t) = schema.ty(ty.name()) else { return };
        match v {
            Value::List(items, _) => items.iter().for_each(|v| self.value(v, ty)),
            Value::Object(fields, span) if t.kind == Kind::Input => self.inputs(fields, &t.inputs, &(span.start..span.start + 1), &t.name),
            Value::Name(n) if t.kind == Kind::Enum && n.text != "null" && t.values.iter().all(|(v, ..)| *v != n.text) => {
                self.error(n.span.clone(), trf!("{} is not a value of {}", "{} não é um valor de {}", n.text, t.name));
            }
            _ => {}
        }
    }
}

/// O campo do tipo ou, na raiz da query, os da própria introspecção.
fn meta_or<'a>(schema: &'a Schema, parent: &str, name: &str) -> Option<std::borrow::Cow<'a, Field>> {
    use std::borrow::Cow;
    if let Some(f) = schema.field(parent, name) {
        return Some(Cow::Borrowed(f));
    }
    let meta = |ty: &str, args| Some(Cow::Owned(Field { name: name.to_owned(), description: String::new(), args, ty: TypeRef::parse(ty), deprecated: None }));
    match name {
        "__schema" if schema.roots[0].as_deref() == Some(parent) => meta("__Schema!", vec![]),
        "__type" if schema.roots[0].as_deref() == Some(parent) => meta("__Type", vec![Input { name: "name".into(), description: String::new(), ty: TypeRef::parse("String!"), default: None }]),
        _ => None,
    }
}

// ---------------------------------------------------------------- sugestões

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub insert: String,
    pub label: String,
    pub detail: String,
}

/// O que cabe no cursor e onde começa a palavra que será trocada.
pub fn complete(text: &str, cursor: usize, schema: &Schema) -> Option<(usize, Vec<Item>)> {
    if tokens(text).iter().any(|t| matches!(t.kind, Tok::Comment | Tok::Text | Tok::Template) && t.span.start < cursor && (cursor < t.span.end || (t.kind == Tok::Comment && cursor == t.span.end))) {
        return None;
    }
    let before = &text[..cursor];
    let start = before.rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).map_or(0, |i| i + before[i..].chars().next().map_or(1, char::len_utf8));
    let typed = &before[start..];
    let sign = before[..start].chars().next_back();
    let doc = parse(text);
    let mut items = vec![];
    if sign == Some('@') {
        items.extend(schema.directives.iter().map(|(n, d, args)| Item { insert: n.clone(), label: format!("@{n}"), detail: if args.is_empty() { d.clone() } else { signature(args) } }));
    } else {
        // Um trecho sem fechar vai até o fim do texto, então o último que contém o cursor vale.
        match doc.defs.iter().rev().find(|d| d.span.start < start && (cursor <= d.span.end || d.set.as_ref().is_none_or(|s| !s.closed))) {
            Some(d) => inside_def(&doc, d, text, start, schema, sign == Some('$'), &mut items),
            None if sign != Some('$') => {
                for k in [OpKind::Query, OpKind::Mutation, OpKind::Subscription, OpKind::Fragment] {
                    if k == OpKind::Fragment || k.root(schema).is_some() {
                        items.push(Item { insert: k.word().into(), label: k.word().into(), detail: String::new() });
                    }
                }
            }
            None => {}
        }
    }
    let needle = typed.to_lowercase();
    // Escrito por inteiro: não há o que completar, e o Enter volta a ser uma linha nova.
    if items.iter().any(|i| i.insert == typed) {
        return None;
    }
    items.retain(|i| i.insert.to_lowercase().contains(&needle));
    if text[cursor..].trim_start_matches(|c: char| c.is_ascii_alphanumeric() || c == '_').starts_with(':') {
        items.iter_mut().for_each(|i| i.insert.truncate(i.insert.trim_end_matches(": ").len()));
    }
    items.sort_by_key(|i| !i.insert.to_lowercase().starts_with(&needle));
    (!items.is_empty()).then_some((start, items))
}

/// Se a lista deve abrir sozinha: com algo digitado, ou onde só cabe uma escolha.
/// No meio de uma seleção ela roubaria o Enter e as setas.
pub fn eager(text: &str, cursor: usize) -> bool {
    let before = text[..cursor].trim_end_matches(' ');
    before.ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_') && before.len() == cursor
        || before.ends_with(['(', ':', '$', '@'])
        || before.ends_with("... on")
}

pub fn signature(args: &[Input]) -> String {
    format!("({})", args.iter().map(|a| format!("{}: {}", a.name, a.ty)).collect::<Vec<_>>().join(", "))
}

fn types(schema: &Schema, test: impl Fn(Kind) -> bool) -> impl Iterator<Item = Item> {
    schema.types.values().filter(move |t| test(t.kind) && !t.name.starts_with("__")).map(|t| Item { insert: t.name.clone(), label: t.name.clone(), detail: t.description.clone() })
}

/// Contém o ponto, sem contar as pontas. Sem fechar, o fim também é dentro.
fn holds(text: &str, s: &Span, at: usize, close: u8) -> bool {
    let closed = s.end > s.start + 1 && text.as_bytes()[s.end - 1] == close;
    s.start < at && (at < s.end || (!closed && at <= s.end))
}

fn inside_def(doc: &Doc, d: &Def, text: &str, at: usize, schema: &Schema, variable: bool, out: &mut Vec<Item>) {
    if d.vars_span.as_ref().is_some_and(|s| holds(text, s, at, b')')) {
        if !variable && text[..at].trim_end().ends_with([':', '[']) {
            out.extend(types(schema, |k| !k.composite()));
        }
        return;
    }
    let Some(set) = d.set.as_ref().filter(|s| holds(text, &s.span, at, b'}')) else {
        if d.kind == OpKind::Fragment && text[d.span.start..at].trim_end().ends_with(" on") {
            out.extend(types(schema, Kind::composite));
        }
        return;
    };
    let root = match d.kind {
        OpKind::Fragment => d.on.as_ref().map(|n| n.text.as_str()),
        k => k.root(schema),
    };
    let place = Place { doc, def: d, text, at, schema, variable };
    place.set(set, root, out);
}

struct Place<'a> {
    doc: &'a Doc,
    def: &'a Def,
    text: &'a str,
    at: usize,
    schema: &'a Schema,
    variable: bool,
}

impl Place<'_> {
    fn set(&self, set: &Set, parent: Option<&str>, out: &mut Vec<Item>) {
        for i in &set.items {
            for d in &i.directives {
                if let Some(s) = d.args_span.as_ref().filter(|s| holds(self.text, s, self.at, b')')) {
                    let args = self.schema.directives.iter().find(|(n, ..)| *n == d.name.text).map_or(&[][..], |(_, _, a)| a);
                    return self.args(&d.args, args, s, out);
                }
            }
            let mut inner = parent;
            match &i.what {
                What::Field { name, args, args_span } => {
                    let field = parent.and_then(|p| meta_or(self.schema, p, &name.text));
                    if let Some(s) = args_span.as_ref().filter(|s| holds(self.text, s, self.at, b')')) {
                        if let Some(f) = field {
                            self.args(args, &f.args, s, out);
                        }
                        return;
                    }
                    if let Some(s) = i.set.as_ref().filter(|s| holds(self.text, &s.span, self.at, b'}')) {
                        if let Some(f) = field {
                            self.set(s, Some(f.ty.name()), out);
                        }
                        return;
                    }
                }
                What::Inline(Some(on)) => inner = Some(&on.text),
                _ => {}
            }
            if let Some(s) = i.set.as_ref().filter(|s| holds(self.text, &s.span, self.at, b'}')) {
                return self.set(s, inner, out);
            }
        }
        if self.variable {
            return;
        }
        let Some(t) = parent.and_then(|p| self.schema.ty(p)) else { return };
        let before = self.text[..self.at].trim_end();
        if before.ends_with(" on") && before[..before.len() - 3].trim_end().ends_with("...") || before.ends_with("...on") {
            // Só os tipos que podem aparecer aqui.
            let names = if t.possible.is_empty() { vec![t.name.clone()] } else { t.possible.clone() };
            out.extend(names.into_iter().map(|n| Item { detail: self.schema.ty(&n).map(|t| t.description.clone()).unwrap_or_default(), label: n.clone(), insert: n }));
            return;
        }
        if before.ends_with("...") {
            out.push(Item { insert: "on ".into(), label: "on".into(), detail: tr!("Fields of one type", "Campos de um dos tipos").into() });
            out.extend(self.doc.defs.iter().filter(|d| d.kind == OpKind::Fragment).filter_map(|d| {
                let n = d.name.as_ref()?.text.clone();
                Some(Item { insert: n.clone(), label: n, detail: d.on.as_ref().map(|o| format!("on {}", o.text)).unwrap_or_default() })
            }));
            return;
        }
        out.extend(t.fields.iter().map(|f| {
            let mut detail = f.ty.to_string();
            if f.deprecated.is_some() {
                detail = trf!("{detail}, deprecated", "{detail}, obsoleto");
            } else if !f.description.is_empty() {
                detail = format!("{detail}  {}", f.description.lines().next().unwrap_or_default());
            }
            Item { insert: f.name.clone(), label: f.name.clone(), detail }
        }));
        out.push(Item { insert: "__typename".into(), label: "__typename".into(), detail: "String!".into() });
    }

    fn args(&self, given: &[Arg], expected: &[Input], span: &Span, out: &mut Vec<Item>) {
        for a in given.iter().filter(|a| a.span.start < self.at && self.at <= a.span.end) {
            let Some(e) = expected.iter().find(|e| e.name == a.name.text) else { break };
            if self.at > a.name.span.end {
                return self.value(&a.value, e, out);
            }
        }
        // Depois dos dois-pontos, ainda sem valor.
        let before = self.text[span.start..self.at].trim_end();
        if let Some(name) = before.strip_suffix(':') {
            let name = name.trim_end();
            let name = &name[name.rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).map_or(0, |i| i + 1)..];
            if let Some(e) = expected.iter().find(|e| e.name == name) {
                return self.value(&Value::Missing, e, out);
            }
        }
        if self.variable {
            return;
        }
        out.extend(expected.iter().filter(|e| given.iter().all(|a| a.name.text != e.name || a.name.span.start == self.at)).map(|e| Item {
            insert: format!("{}: ", e.name),
            label: e.name.clone(),
            detail: format!("{}  {}", e.ty, e.description.lines().next().unwrap_or_default()).trim_end().to_owned(),
        }));
    }

    fn value(&self, v: &Value, e: &Input, out: &mut Vec<Item>) {
        let ty = self.schema.ty(e.ty.name());
        match v {
            Value::Object(fields, span) if holds(self.text, span, self.at, b'}') => {
                if let Some(t) = ty {
                    self.args(fields, &t.inputs, span, out);
                }
                return;
            }
            Value::List(items, span) if holds(self.text, span, self.at, b']') => {
                for v in items {
                    if let Value::Object(_, s) = v
                        && holds(self.text, s, self.at, b'}')
                    {
                        return self.value(v, e, out);
                    }
                }
            }
            _ => {}
        }
        let sign = if self.variable { "" } else { "$" };
        out.extend(self.def.vars.iter().map(|v| Item { insert: format!("{sign}{}", v.name.text), label: format!("${}", v.name.text), detail: v.ty.clone() }));
        if self.variable {
            return;
        }
        match ty {
            Some(t) if t.kind == Kind::Enum => out.extend(t.values.iter().map(|(n, d, _)| Item { insert: n.clone(), label: n.clone(), detail: d.clone() })),
            Some(t) if t.name == "Boolean" => out.extend(["true", "false"].map(|n| Item { insert: n.into(), label: n.into(), detail: String::new() })),
            _ => {}
        }
    }
}
