//! Mudanças na query feitas pelo explorador, e a formatação.

use super::query::{Def, Doc, OpKind, Sel, Set, Span, Tok, What, parse, tokens, variables};
use super::schema::{Field, Input, Schema, TypeRef};
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Step {
    Field(String),
    /// `... on Tipo`
    On(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Edit {
    pub text: String,
    /// Nome da operação que mudou.
    pub operation: String,
}

// ---------------------------------------------------------------- formatação

/// Uma linha por campo, dois espaços por nível. Comentários e linhas em branco ficam.
/// Com erro de escrita, devolve o texto como veio.
pub fn format(text: &str) -> String {
    if !parse(text).problems.is_empty() {
        return text.to_owned();
    }
    let toks = tokens(text);
    let mut out = String::with_capacity(text.len() * 2);
    let mut depth = 0;
    let mut inner: usize = 0;
    let mut comment = false;
    for (i, t) in toks.iter().enumerate() {
        let prev = i.checked_sub(1).map(|i| &toks[i]);
        let word = &text[t.span.clone()];
        let last = prev.map_or("", |p| &text[p.span.clone()]);
        let gap = prev.map_or("", |p| &text[p.span.end..t.span.start]);
        let closing = inner == 0 && word == "}" && t.kind == Tok::Mark(b'}');
        if closing {
            depth -= 1;
        }
        let line = format!("\n{}", "  ".repeat(depth + usize::from(inner > 0)));
        let blank = if gap.matches('\n').count() > 1 && last != "{" && !closing { "\n" } else { "" };
        let after_spread = prev.is_some_and(|p| p.kind == Tok::Spread);
        let after_on = last == "on" && i > 1 && toks[i - 2].kind == Tok::Spread;
        let sep = match prev {
            None => String::new(),
            Some(_) if t.kind == Tok::Comment && !gap.contains('\n') => " ".into(),
            Some(_) if depth == 0 && inner == 0 && last == "}" && !closing => "\n\n".into(),
            Some(_) if t.kind == Tok::Comment || comment => format!("{blank}{line}"),
            Some(_) if inner > 0 => match (last, word) {
                ("(" | "[", _) | (_, ")" | "]" | ":" | "!" | "(") => "",
                ("{", "}") => "",
                ("{" | ":" | "=", _) | (_, "}" | "=") => " ",
                _ if t.kind == Tok::Directive => " ",
                _ => ", ",
            }
            .into(),
            Some(_) if matches!(word, "(" | ":") => String::new(),
            Some(_) if after_spread && t.kind == Tok::Name && word != "on" => String::new(),
            Some(_) if word == "{" || last == ":" || after_spread || after_on || t.kind == Tok::Directive || (depth == 0 && !closing) => " ".into(),
            Some(_) => format!("{blank}{line}"),
        };
        out.push_str(&sep);
        out.push_str(word);
        comment = t.kind == Tok::Comment;
        match t.kind {
            Tok::Mark(b'(') => inner += 1,
            Tok::Mark(b'{' | b'[') if inner > 0 => inner += 1,
            Tok::Mark(b')' | b'}' | b']') if inner > 0 => inner -= 1,
            Tok::Mark(b'{') => depth += 1,
            _ => {}
        }
    }
    // A formatação nunca pode mudar o que é enviado.
    let words = |t: &str| tokens(t).into_iter().map(|k| (k.kind, t[k.span].to_owned())).collect::<Vec<_>>();
    if words(&out) == words(text) { out } else { text.to_owned() }
}

// ---------------------------------------------------------------- explorador

fn find<'a>(set: &'a Set, step: &Step) -> Option<&'a Sel> {
    set.items.iter().find(|s| match (&s.what, step) {
        (What::Field { name, .. }, Step::Field(f)) => name.text == *f,
        (What::Inline(Some(on)), Step::On(t)) => on.text == *t,
        _ => false,
    })
}

/// Onde o explorador mexe: a operação escolhida, se for deste tipo, ou a primeira que for.
pub fn target(doc: &Doc, kind: OpKind, chosen: &str) -> Option<usize> {
    doc.chosen(chosen).filter(|i| doc.defs[*i].kind == kind).or(doc.operations().find(|(_, d)| d.kind == kind).map(|(i, _)| i))
}

pub fn selected<'a>(def: &'a Def, path: &[Step]) -> Option<&'a Sel> {
    let (last, parents) = path.split_last()?;
    let mut set = def.set.as_ref()?;
    for s in parents {
        set = find(set, s)?.set.as_ref()?;
    }
    find(set, last)
}

/// O campo que faz sentido trazer quando só o objeto foi escolhido.
fn leaf(schema: &Schema, ty: &str) -> String {
    let fields = schema.ty(ty).map_or(&[][..], |t| &t.fields);
    let simple = |f: &&Field| !schema.composite(f.ty.name()) && f.deprecated.is_none() && f.args.iter().all(|a| !a.required());
    let id = fields.iter().find(|f| f.name == "id").filter(simple);
    id.or(fields.iter().find(simple)).map_or("__typename".into(), |f| f.name.clone())
}

#[derive(Default)]
struct Vars {
    taken: BTreeSet<String>,
    new: Vec<(String, TypeRef)>,
}

impl Vars {
    fn add(&mut self, field: &str, arg: &Input) -> String {
        let mut name = arg.name.clone();
        if self.taken.contains(&name) {
            let mut c = arg.name.chars();
            name = format!("{field}{}{}", c.next().map(|c| c.to_ascii_uppercase()).unwrap_or_default(), c.as_str());
        }
        let base = name.clone();
        let mut n = 2;
        while !self.taken.insert(name.clone()) {
            name = format!("{base}{n}");
            n += 1;
        }
        self.new.push((name.clone(), arg.ty.clone()));
        name
    }
}

fn snippet(schema: &Schema, parent: &str, steps: &[Step], vars: &mut Vars) -> Option<String> {
    let (first, rest) = steps.split_first()?;
    let (head, ty) = match first {
        Step::On(t) => (format!("... on {t}"), t.as_str()),
        Step::Field(name) => {
            let Some(f) = schema.field(parent, name) else { return (name == "__typename").then(|| name.clone()) };
            let args: Vec<String> = f.args.iter().filter(|a| a.required()).map(|a| format!("{}: ${}", a.name, vars.add(name, a))).collect();
            (if args.is_empty() { name.clone() } else { format!("{name}({})", args.join(", ")) }, f.ty.name())
        }
    };
    if !schema.composite(ty) {
        return Some(head);
    }
    let inner = if rest.is_empty() { leaf(schema, ty) } else { snippet(schema, ty, rest, vars)? };
    Some(format!("{head} {{ {inner} }}"))
}

/// De trás para a frente, para uma troca não deslocar as outras.
fn splice(text: &str, mut changes: Vec<(Span, String)>) -> String {
    changes.sort_by_key(|(s, _)| std::cmp::Reverse((s.start, s.end)));
    let mut out = text.to_owned();
    for (span, new) in changes {
        out.replace_range(span, &new);
    }
    out
}

fn declare(text: &str, d: &Def, new: &[(String, TypeRef)], changes: &mut Vec<(Span, String)>) {
    if new.is_empty() {
        return;
    }
    let list = new.iter().map(|(n, t)| format!("${n}: {t}")).collect::<Vec<_>>().join(", ");
    match (&d.vars_span, &d.name, d.name_at) {
        (Some(s), ..) if text.as_bytes()[s.end - 1] == b')' => changes.push((s.end - 1..s.end - 1, format!(" {list}"))),
        (_, Some(n), _) => changes.push((n.span.end..n.span.end, format!("({list})"))),
        (_, None, Some(at)) => changes.push((at..at, format!(" Query({list})"))),
        (_, None, None) => changes.push((d.span.start..d.span.start, format!("query Query({list}) "))),
    }
}

/// Um documento que não dá para ler não pode ser mudado sem risco. Faltar campo é tolerado.
fn readable(text: &str) -> Option<Doc> {
    let doc = parse(text);
    let empty = |s: &Span| text[s.clone()].starts_with('{') && text[s.clone()].ends_with('}');
    doc.problems.iter().all(|p| empty(&p.span)).then_some(doc)
}

fn unique(doc: &Doc, base: &str) -> String {
    let used = |n: &str| doc.defs.iter().any(|d| d.name.as_ref().is_some_and(|x| x.text == n));
    let numbered = (2..).map(|i| format!("{base}{i}"));
    std::iter::once(base.to_owned()).chain(numbered).find(|n| !used(n)).unwrap_or_default()
}

/// Outra operação no mesmo documento. As que não têm nome ganham um, que passa a ser exigido.
pub fn new_operation(text: &str, schema: &Schema, kind: OpKind, path: &[Step]) -> Option<Edit> {
    let doc = readable(text)?;
    let root = kind.root(schema)?;
    let mut changes = vec![];
    let mut name = unique(&doc, kind.title());
    for (_, d) in doc.operations().filter(|(_, d)| d.name.is_none()) {
        let given = std::mem::replace(&mut name, unique(&doc, &format!("{}2", kind.title())));
        changes.push(match d.name_at {
            Some(at) => (at..at, format!(" {given}")),
            None => (d.span.start..d.span.start, format!("query {given} ")),
        });
        if changes.len() > 1 {
            return None; // Mais de uma sem nome já era inválido.
        }
    }
    let mut vars = Vars::default();
    let inner = if path.is_empty() { leaf(schema, root) } else { snippet(schema, root, path, &mut vars)? };
    let list = vars.new.iter().map(|(n, t)| format!("${n}: {t}")).collect::<Vec<_>>().join(", ");
    let list = if list.is_empty() { list } else { format!("({list})") };
    changes.push((text.len()..text.len(), format!("\n\n{} {name}{list} {{ {inner} }}", kind.word())));
    Some(Edit { text: format(splice(text, changes).trim_start()), operation: name })
}

pub fn add(text: &str, schema: &Schema, kind: OpKind, chosen: &str, path: &[Step]) -> Option<Edit> {
    let doc = readable(text)?;
    let Some(index) = target(&doc, kind, chosen) else { return new_operation(text, schema, kind, path) };
    let d = &doc.defs[index];
    let mut changes = vec![];
    let mut vars = Vars { taken: d.vars.iter().map(|v| v.name.text.clone()).collect(), new: vec![] };
    let mut parent = kind.root(schema)?.to_owned();
    let mut set = d.set.as_ref()?;
    for (i, step) in path.iter().enumerate() {
        let Some(found) = find(set, step) else {
            let new = snippet(schema, &parent, &path[i..], &mut vars)?;
            changes.push((set.span.end - 1..set.span.end - 1, format!(" {new} ")));
            break;
        };
        parent = match step {
            Step::On(t) => t.clone(),
            Step::Field(f) => schema.field(&parent, f)?.ty.name().to_owned(),
        };
        match &found.set {
            Some(s) => set = s,
            None if schema.composite(&parent) => {
                let rest = &path[i + 1..];
                let inner = if rest.is_empty() { leaf(schema, &parent) } else { snippet(schema, &parent, rest, &mut vars)? };
                changes.push((found.span.end..found.span.end, format!(" {{ {inner} }}")));
                break;
            }
            None => break,
        }
    }
    declare(text, d, &vars.new, &mut changes);
    done(splice(text, changes), index)
}

fn done(text: String, index: usize) -> Option<Edit> {
    let text = format(&text);
    let operation = parse(&text).defs.get(index).and_then(|d| d.name.as_ref()).map(|n| n.text.clone()).unwrap_or_default();
    Some(Edit { text, operation })
}

/// Tira as variáveis que só serviam ao que saiu.
fn forget(text: String, index: usize, before: &BTreeSet<String>) -> String {
    let doc = parse(&text);
    let Some(d) = doc.defs.get(index) else { return text };
    let now = used(&doc, d);
    let gone: Vec<_> = d.vars.iter().filter(|v| before.contains(&v.name.text) && !now.contains(&v.name.text)).collect();
    if gone.is_empty() {
        return text;
    }
    let changes = match &d.vars_span {
        Some(s) if gone.len() == d.vars.len() => vec![(s.clone(), String::new())],
        _ => gone.iter().map(|v| (v.span.clone(), String::new())).collect(),
    };
    splice(&text, changes)
}

fn used(doc: &Doc, d: &Def) -> BTreeSet<String> {
    let mut out = vec![];
    variables(doc, d, &mut out, &mut BTreeSet::new());
    out.into_iter().map(|n| n.text.clone()).collect()
}

/// Tira o campo e, se ele era o único, também quem só existia por causa dele.
pub fn remove(text: &str, kind: OpKind, chosen: &str, path: &[Step]) -> Option<Edit> {
    let doc = readable(text)?;
    let index = target(&doc, kind, chosen)?;
    let d = &doc.defs[index];
    let mut set = d.set.as_ref()?;
    let mut cut = d.span.clone();
    for (i, step) in path.iter().enumerate() {
        let found = find(set, step)?;
        if set.items.len() > 1 {
            cut = found.span.clone();
        }
        if i + 1 < path.len() {
            set = found.set.as_ref()?;
        }
    }
    let whole = cut == d.span;
    let before = used(&doc, d);
    let text = splice(text, vec![(cut, String::new())]);
    if whole {
        return Some(Edit { text: format(text.trim()), operation: String::new() });
    }
    done(forget(text, index, &before), index)
}

/// Põe ou tira um argumento de um campo que já está na query.
pub fn toggle_arg(text: &str, schema: &Schema, kind: OpKind, chosen: &str, path: &[Step], arg: &Input) -> Option<Edit> {
    let mut text = text.to_owned();
    let mut chosen = chosen.to_owned();
    let exists = |t: &str, chosen: &str| {
        let doc = parse(t);
        target(&doc, kind, chosen).is_some_and(|i| selected(&doc.defs[i], path).is_some())
    };
    if !exists(&text, &chosen) {
        let e = add(&text, schema, kind, &chosen, path)?;
        (text, chosen) = (e.text, e.operation);
        if arg.required() {
            return Some(Edit { text, operation: chosen }); // Já entrou junto com o campo.
        }
    }
    let doc = readable(&text)?;
    let index = target(&doc, kind, &chosen)?;
    let d = &doc.defs[index];
    let What::Field { name, args, args_span } = &selected(d, path)?.what else { return None };
    if let Some(given) = args.iter().find(|a| a.name.text == arg.name) {
        let cut = if args.len() == 1 { args_span.clone()? } else { given.span.clone() };
        let before = used(&doc, d);
        let text = splice(&text, vec![(cut, String::new())]);
        return done(forget(text, index, &before), index);
    }
    let mut vars = Vars { taken: d.vars.iter().map(|v| v.name.text.clone()).collect(), new: vec![] };
    let new = format!("{}: ${}", arg.name, vars.add(&name.text, arg));
    let mut changes = vec![match args_span {
        Some(s) => (s.end - 1..s.end - 1, format!(" {new}")),
        None => (name.span.end..name.span.end, format!("({new})")),
    }];
    declare(&text, d, &vars.new, &mut changes);
    done(splice(&text, changes), index)
}

/// Acrescenta ao JSON as variáveis declaradas que faltam e tira as que saíram de `before`
/// sem ninguém ter preenchido. `None` se não há o que mudar, ou se o texto tem comentários
/// ou variáveis do app que se perderiam.
pub fn fill_variables(json: &str, before: &str, query: &str, schema: &Schema) -> Option<String> {
    let old: serde_json::Map<String, serde_json::Value> = if json.trim().is_empty() { Default::default() } else { serde_json::from_str(json).ok()? };
    let mut v = old.clone();
    let doc = parse(query);
    let declared = || doc.defs.iter().flat_map(|d| &d.vars);
    for d in parse(before).defs.iter().flat_map(|d| &d.vars) {
        let untouched = v.get(&d.name.text).is_some_and(|v| *v == schema.sample(&TypeRef::parse(&d.ty)));
        if untouched && declared().all(|n| n.name.text != d.name.text) {
            v.shift_remove(&d.name.text);
        }
    }
    for d in declared() {
        if !d.default && !v.contains_key(&d.name.text) {
            v.insert(d.name.text.clone(), schema.sample(&TypeRef::parse(&d.ty)));
        }
    }
    (v != old).then(|| if v.is_empty() { String::new() } else { serde_json::to_string_pretty(&v).unwrap_or_default() })
}

#[cfg(test)]
mod tests {
    use super::super::query::{check, complete};
    use super::*;
    use serde_json::{Value, json};

    /// `campo(arg: Tipo): Tipo` em um JSON de introspecção.
    fn schema() -> Schema {
        let mut kinds = std::collections::HashMap::from([("ID", "SCALAR"), ("String", "SCALAR"), ("Int", "SCALAR"), ("Boolean", "SCALAR")]);
        let types: &[(&str, &str, &[(&str, &[(&str, &str)], &str)])] = &[
            ("Query", "OBJECT", &[("me", &[], "User"), ("user", &[("id", "ID!")], "User"), ("posts", &[("first", "Int"), ("order", "Order"), ("where", "Filter")], "[Post!]!"), ("search", &[("text", "String!")], "[Result!]")]),
            ("Mutation", "OBJECT", &[("createPost", &[("input", "NewPost!")], "Post!")]),
            ("User", "OBJECT", &[("name", &[], "String!"), ("id", &[], "ID!"), ("posts", &[("first", "Int")], "[Post!]!"), ("old", &[], "String")]),
            ("Post", "OBJECT", &[("title", &[], "String!"), ("author", &[], "User!")]),
            ("Result", "UNION", &[]),
            ("Order", "ENUM", &[]),
            ("Filter", "INPUT_OBJECT", &[]),
            ("NewPost", "INPUT_OBJECT", &[]),
        ];
        kinds.extend(types.iter().map(|(n, k, _)| (*n, *k)));
        fn ty(t: &TypeRef, kinds: &std::collections::HashMap<&str, &str>) -> Value {
            match t {
                TypeRef::Named(n) => json!({"kind": kinds[n.as_str()], "name": n}),
                TypeRef::List(t) => json!({"kind": "LIST", "ofType": ty(t, kinds)}),
                TypeRef::NonNull(t) => json!({"kind": "NON_NULL", "ofType": ty(t, kinds)}),
            }
        }
        let input = |n: &str, t: &str| json!({"name": n, "type": ty(&TypeRef::parse(t), &kinds), "defaultValue": null});
        let mut out: Vec<Value> = ["ID", "String", "Int", "Boolean"].iter().map(|n| json!({"kind": "SCALAR", "name": n})).collect();
        for (name, kind, fields) in types {
            let fields: Vec<Value> = fields
                .iter()
                .map(|(n, args, t)| json!({"name": n, "description": null, "args": args.iter().map(|(a, t)| input(a, t)).collect::<Vec<_>>(), "type": ty(&TypeRef::parse(t), &kinds), "isDeprecated": *n == "old", "deprecationReason": "Use name"}))
                .collect();
            let mut t = json!({"kind": kind, "name": name, "fields": fields});
            match *name {
                "Result" => t["possibleTypes"] = json!([{"name": "User"}, {"name": "Post"}]),
                "Order" => t["enumValues"] = json!([{"name": "ASC"}, {"name": "DESC"}]),
                "Filter" => t["inputFields"] = json!([input("title", "String"), input("and", "[Filter!]")]),
                "NewPost" => t["inputFields"] = json!([input("title", "String!"), input("order", "Order!"), input("tags", "[String!]!"), input("note", "String")]),
                _ => {}
            }
            out.push(t);
        }
        Schema::read(&json!({"data": {"__schema": {"queryType": {"name": "Query"}, "mutationType": {"name": "Mutation"}, "types": out, "directives": [{"name": "include", "args": [input("if", "Boolean!")]}]}}})).unwrap()
    }

    fn f(path: &str) -> Vec<Step> {
        path.split('.').map(|s| s.strip_prefix('#').map_or_else(|| Step::Field(s.into()), |t| Step::On(t.into()))).collect()
    }

    #[test]
    fn formats_without_changing_anything() {
        let src = "query A($a:Int=1,$b:[ID!]!@x){me{id,name @include(if:$a)}\n\n# um\nposts(first:1 where:{title:\"a b\",and:[{title:\"c\"} {}]}){...P ...on Post{title}} # dois\n x:user(id:\"1\"){id}}fragment P on Post{title}";
        let out = format(src);
        assert_eq!(
            out,
            "query A($a: Int = 1, $b: [ID!]! @x) {\n  me {\n    id\n    name @include(if: $a)\n  }\n\n  # um\n  posts(first: 1, where: { title: \"a b\", and: [{ title: \"c\" }, {}] }) {\n    ...P\n    ... on Post {\n      title\n    }\n  } # dois\n  x: user(id: \"1\") {\n    id\n  }\n}\n\nfragment P on Post {\n  title\n}"
        );
        assert_eq!(format(&out), out);
        for broken in ["", "{", "{ a(", "query { a { }", "{ a(b: ) }", "é"] {
            assert_eq!(format(broken), broken);
        }
        assert_eq!(format("{ a(b: {{x}}) {{campos}} }"), "{\n  a(b: {{x}})\n  {{campos}}\n}");
    }

    #[test]
    fn finds_what_the_server_would_refuse() {
        let s = schema();
        let problems = |q: &str| check(&super::super::query::parse(q), Some(&s)).into_iter().map(|p| (q[p.span].to_owned(), p.warning)).collect::<Vec<_>>();
        for ok in [
            "{ me { id } }",
            "query($id: ID!) { user(id: $id) { ...U } } fragment U on User { name posts(first: 2) { title } }",
            "{ search(text: \"a\") { __typename ... on User { name } ... on Post { title } } }",
            "{ posts(order: DESC, where: {and: [{title: \"x\"}]}) { title } __schema { types { name } } }",
            "mutation M($i: NewPost!) { createPost(input: $i) { title } }",
            "{ user(id: {{id}}) { {{campos}} } }",
            "",
        ] {
            assert!(problems(ok).iter().all(|(t, _)| t == "types"), "{ok}: {:?}", problems(ok));
        }
        for (q, bad) in [
            ("{ nope }", "nope"),
            ("{ me }", "me"),
            ("{ me { id { x } } }", "{ x }"),
            ("{ user { id } }", "user"),
            ("{ user(id: 1, x: 2) { id } }", "x"),
            ("{ user(id: $id) { id } }", "$id"),
            ("query($a: Int) { me { id } }", "$a"),
            ("query($a: Nope) { posts(first: $a) { title } }", "Nope"),
            ("{ posts(order: UP) { title } }", "UP"),
            ("{ posts(where: {x: 1}) { title } }", "x"),
            ("{ me { ...X } }", "X"),
            ("{ me { ... on Nope { id } } }", "Nope"),
            ("subscription { a }", "subscription"),
            ("{ me { id }", "}"),
            ("{ me { } }", "{ }"),
        ] {
            assert_eq!(problems(q).first().map(|(t, w)| (t.as_str(), *w)), Some((bad, false)), "{q}");
        }
        assert_eq!(problems("{ me { old } }"), [("old".to_owned(), true)]);
        assert_eq!(problems("query A { me { id } } { me { id } }").len(), 1);
    }

    #[test]
    fn completes_what_fits_at_the_cursor() {
        let s = schema();
        let at = |q: &str| {
            let cursor = q.find('|').unwrap();
            let text = q.replacen('|', "", 1);
            complete(&text, cursor, &s).map(|(start, items)| (text[start..cursor].to_owned(), items.into_iter().map(|i| i.insert).collect::<Vec<_>>()))
        };
        for (q, typed, expected) in [
            ("{ m|", "m", "me __typename"),
            ("{ me { na| } }", "na", "name __typename"),
            ("{ me { posts { ti", "", ""),
            ("{ user(| ) { id } }", "", "id: "),
            ("{ user(id: $|) }", "", ""),
            ("query($uid: ID!) { user(id: $u|) { id } }", "u", "uid"),
            ("{ posts(order: |) { title } }", "", "ASC DESC"),
            ("{ posts(order: D|) { title } }", "D", "DESC"),
            ("{ posts(where: {|}) { title } }", "", "title:  and: "),
            ("{ posts(where: {and: [{ti|}]}) { title } }", "ti", "title: "),
            ("{ search(text: \"a\") { ... on | } }", "", "User Post"),
            ("{ me { ...| } } fragment U on User { id }", "", "on  U"),
            ("query($a: Ord|) { me { id } }", "Ord", "Order"),
            ("fragment X on Po|", "Po", "Post"),
            ("mut|", "mut", "mutation"),
            ("{ me { id @inc| } }", "inc", "include"),
            ("{ me { id } po|\n}", "po", "posts"),
        ] {
            if !q.contains('|') {
                continue;
            }
            let got = at(q);
            if expected.is_empty() {
                assert_eq!(got, None, "{q}");
            } else {
                let (word, items) = got.unwrap_or_else(|| panic!("{q}"));
                assert_eq!((word.as_str(), items.join(" ").as_str()), (typed, expected), "{q}");
            }
        }
        for none in ["{ me { name| } }", "{ user(id: \"a|\") }", "{ # m|", "{ zzz| }"] {
            assert_eq!(at(none), None, "{none}");
        }
    }

    #[test]
    fn explorer_adds_and_removes() {
        let s = schema();
        let q = OpKind::Query;
        let a = add("", &s, q, "", &f("user")).unwrap();
        assert_eq!(a, Edit { text: "query Query($id: ID!) {\n  user(id: $id) {\n    id\n  }\n}".into(), operation: "Query".into() });
        let b = add(&a.text, &s, q, "", &f("user.posts.author.name")).unwrap().text;
        assert_eq!(b, "query Query($id: ID!) {\n  user(id: $id) {\n    id\n    posts {\n      author {\n        name\n      }\n    }\n  }\n}");
        // Tirar o único campo leva junto quem só existia por ele.
        assert_eq!(remove(&b, q, "", &f("user.posts.author.name")).unwrap().text, a.text);
        assert_eq!(remove(&a.text, q, "", &f("user")).unwrap().text, "");
        let two = add(&a.text, &s, q, "", &f("me")).unwrap().text;
        assert_eq!(remove(&two, q, "", &f("user")).unwrap().text, "query Query {\n  me {\n    id\n  }\n}");

        let union = add("{ me { id } }", &s, q, "", &f("search.#Post.title")).unwrap().text;
        assert!(union.starts_with("query Query($text: String!) {") && union.contains("search(text: $text) {\n    ... on Post {\n      title"), "{union}");
        // A segunda operação exige nomes nas duas.
        let m = add("{ me { id } }", &s, OpKind::Mutation, "", &f("createPost")).unwrap();
        assert!(check(&parse(&m.text), Some(&s)).is_empty(), "{}", m.text);
        assert_eq!(parse(&m.text).operation_name(&m.operation).as_deref(), Some(m.operation.as_str()));
        assert!(m.text.contains("mutation") && add("{ me {", &s, q, "", &f("me")).is_none());

        let first = &s.field("User", "posts").unwrap().args[0];
        let with = toggle_arg("{ me { posts { title } } }", &s, q, "", &f("me.posts"), first).unwrap().text;
        assert_eq!(with, "query Query($first: Int) {\n  me {\n    posts(first: $first) {\n      title\n    }\n  }\n}");
        assert!(toggle_arg(&with, &s, q, "", &f("me.posts"), first).unwrap().text.starts_with("query Query {\n  me {\n    posts {"));
        let again = toggle_arg(&with, &s, q, "", &f("posts"), &s.field("Query", "posts").unwrap().args[0]).unwrap().text;
        assert!(again.contains("$postsFirst: Int") && check(&parse(&again), Some(&s)).is_empty(), "{again}");
    }

    #[test]
    fn variables_get_a_starting_point() {
        let s = schema();
        let q = "mutation($i: NewPost!, $n: Int, $d: Int = 3) { createPost(input: $i) { title } }";
        let out = fill_variables("{\"n\": 7}", "", q, &s).unwrap();
        assert_eq!(serde_json::from_str::<Value>(&out).unwrap(), json!({"n": 7, "i": {"title": "", "order": "ASC", "tags": []}}));
        for same in [out.as_str(), "{ // nota\n}", "{\"n\": {{x}}}"] {
            assert_eq!(fill_variables(same, "", q, &s), None);
        }
        // O que foi preenchido fica, mesmo sem uso.
        assert_eq!(serde_json::from_str::<Value>(&fill_variables(&out, q, "{ me { id } }", &s).unwrap()).unwrap(), json!({"n": 7}));
    }

    /// Nada que se digite pode derrubar o app.
    #[test]
    fn survives_any_prefix() {
        let s = schema();
        let src = "query A($a: [ID!]! = 1 @x(b: {c: $d})) { é me: user(id: \"\"\"é\"\"\", x: [1 {a: ENUM}]) { ...U ... on User @include(if: {{v}}) { id } # ç\n } } fragment U on User { name }";
        for (i, _) in src.char_indices() {
            for text in [&src[..i], &src[i..]] {
                let doc = parse(text);
                for p in check(&doc, Some(&s)) {
                    assert!(text.get(p.span.clone()).is_some(), "{text}: {p:?}");
                }
                format(text);
                for (c, _) in text.char_indices().step_by(3) {
                    complete(text, c, &s);
                }
                complete(text, text.len(), &s);
                let _ = add(text, &s, OpKind::Query, "", &f("user.posts"));
                let _ = remove(text, OpKind::Query, "", &f("me"));
            }
        }
        parse(&"{a".repeat(5000));
        parse(&format!("{{a(b: {}", "[".repeat(5000)));
    }
}
