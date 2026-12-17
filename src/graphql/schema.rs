//! Schema lido por introspecção.

use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt;

/// Só o que existe desde a primeira versão da especificação, para servidores antigos aceitarem.
pub const INTROSPECTION: &str = "query IntrospectionQuery {
  __schema {
    queryType { name }
    mutationType { name }
    subscriptionType { name }
    types { ...FullType }
    directives { name description locations args { ...InputValue } }
  }
}
fragment FullType on __Type {
  kind name description
  fields(includeDeprecated: true) { name description args { ...InputValue } type { ...TypeRef } isDeprecated deprecationReason }
  inputFields { ...InputValue }
  interfaces { name }
  enumValues(includeDeprecated: true) { name description isDeprecated deprecationReason }
  possibleTypes { name }
}
fragment InputValue on __InputValue { name description type { ...TypeRef } defaultValue }
fragment TypeRef on __Type {
  kind name
  ofType { kind name ofType { kind name ofType { kind name ofType { kind name ofType { kind name ofType { kind name } } } } } }
}";

#[derive(Clone, Debug, PartialEq)]
pub enum TypeRef {
    Named(String),
    List(Box<TypeRef>),
    NonNull(Box<TypeRef>),
}

impl TypeRef {
    pub fn name(&self) -> &str {
        match self {
            TypeRef::Named(n) => n,
            TypeRef::List(t) | TypeRef::NonNull(t) => t.name(),
        }
    }

    pub fn required(&self) -> bool {
        matches!(self, TypeRef::NonNull(_))
    }

    fn read(v: &Value) -> Self {
        match v["kind"].as_str() {
            Some("NON_NULL") => TypeRef::NonNull(Box::new(Self::read(&v["ofType"]))),
            Some("LIST") => TypeRef::List(Box::new(Self::read(&v["ofType"]))),
            _ => TypeRef::Named(v["name"].as_str().unwrap_or("?").to_owned()),
        }
    }

    /// `[ID!]!`
    pub fn parse(text: &str) -> Self {
        let t = text.trim();
        if let Some(t) = t.strip_suffix('!') {
            TypeRef::NonNull(Box::new(Self::parse(t)))
        } else if let Some(t) = t.strip_prefix('[') {
            TypeRef::List(Box::new(Self::parse(t.strip_suffix(']').unwrap_or(t))))
        } else {
            TypeRef::Named(t.to_owned())
        }
    }
}

impl fmt::Display for TypeRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TypeRef::Named(n) => f.write_str(n),
            TypeRef::List(t) => write!(f, "[{t}]"),
            TypeRef::NonNull(t) => write!(f, "{t}!"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Scalar,
    Object,
    Interface,
    Union,
    Enum,
    Input,
}

impl Kind {
    /// Precisa de `{ campos }`.
    pub fn composite(self) -> bool {
        matches!(self, Kind::Object | Kind::Interface | Kind::Union)
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Scalar => tr!("scalar", "escalar"),
            Kind::Object => tr!("object", "objeto"),
            Kind::Interface => "interface",
            Kind::Union => tr!("union", "união"),
            Kind::Enum => "enum",
            Kind::Input => tr!("input", "entrada"),
        }
    }
}

/// Argumento, ou campo de um objeto de entrada.
#[derive(Clone, Debug)]
pub struct Input {
    pub name: String,
    pub description: String,
    pub ty: TypeRef,
    pub default: Option<String>,
}

impl Input {
    pub fn required(&self) -> bool {
        self.ty.required() && self.default.is_none()
    }
}

#[derive(Clone, Debug)]
pub struct Field {
    pub name: String,
    pub description: String,
    pub args: Vec<Input>,
    pub ty: TypeRef,
    /// O motivo, se estiver obsoleto.
    pub deprecated: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Type {
    pub name: String,
    pub kind: Kind,
    pub description: String,
    pub fields: Vec<Field>,
    pub inputs: Vec<Input>,
    /// Valor, descrição e motivo de estar obsoleto.
    pub values: Vec<(String, String, Option<String>)>,
    /// Tipos concretos de uma interface ou união.
    pub possible: Vec<String>,
    pub interfaces: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Schema {
    /// Tipos de query, mutation e subscription.
    pub roots: [Option<String>; 3],
    pub types: BTreeMap<String, Type>,
    pub directives: Vec<(String, String, Vec<Input>)>,
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or_default().trim().to_owned()
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

fn deprecated(v: &Value) -> Option<String> {
    (v["isDeprecated"] == true).then(|| text(&v["deprecationReason"]))
}

fn inputs(v: &Value) -> Vec<Input> {
    list(v)
        .iter()
        .map(|i| Input { name: text(&i["name"]), description: text(&i["description"]), ty: TypeRef::read(&i["type"]), default: i["defaultValue"].as_str().map(str::to_owned) })
        .collect()
}

impl Schema {
    /// Aceita a resposta inteira do servidor ou só o `__schema`.
    pub fn read(v: &Value) -> Result<Self, String> {
        let root = [&v["data"]["__schema"], &v["__schema"]].into_iter().find(|s| s.is_object());
        let Some(root) = root else {
            let errors: Vec<String> = list(&v["errors"]).iter().map(|e| text(&e["message"])).filter(|m| !m.is_empty()).take(3).collect();
            return Err(if errors.is_empty() {
                tr!("The response is not a GraphQL schema", "A resposta não é um schema GraphQL").into()
            } else {
                trf!("The server refused the introspection: {}", "O servidor recusou a introspecção: {}", errors.join("; "))
            });
        };
        let mut out = Schema { roots: ["queryType", "mutationType", "subscriptionType"].map(|k| root[k]["name"].as_str().map(str::to_owned)), ..Default::default() };
        for t in list(&root["types"]) {
            let kind = match t["kind"].as_str().unwrap_or_default() {
                "OBJECT" => Kind::Object,
                "INTERFACE" => Kind::Interface,
                "UNION" => Kind::Union,
                "ENUM" => Kind::Enum,
                "INPUT_OBJECT" => Kind::Input,
                _ => Kind::Scalar,
            };
            let names = |v: &Value| list(v).iter().map(|t| text(&t["name"])).collect();
            let ty = Type {
                name: text(&t["name"]),
                kind,
                description: text(&t["description"]),
                fields: list(&t["fields"])
                    .iter()
                    .map(|f| Field { name: text(&f["name"]), description: text(&f["description"]), args: inputs(&f["args"]), ty: TypeRef::read(&f["type"]), deprecated: deprecated(f) })
                    .collect(),
                inputs: inputs(&t["inputFields"]),
                values: list(&t["enumValues"]).iter().map(|e| (text(&e["name"]), text(&e["description"]), deprecated(e))).collect(),
                possible: names(&t["possibleTypes"]),
                interfaces: names(&t["interfaces"]),
            };
            out.types.insert(ty.name.clone(), ty);
        }
        out.directives = list(&root["directives"]).iter().map(|d| (text(&d["name"]), text(&d["description"]), inputs(&d["args"]))).collect();
        if out.types.is_empty() {
            return Err(tr!("The server sent an empty schema", "O servidor enviou um schema vazio").into());
        }
        Ok(out)
    }

    pub fn ty(&self, name: &str) -> Option<&Type> {
        self.types.get(name)
    }

    pub fn field(&self, parent: &str, name: &str) -> Option<&Field> {
        self.ty(parent)?.fields.iter().find(|f| f.name == name)
    }

    pub fn composite(&self, name: &str) -> bool {
        self.ty(name).is_some_and(|t| t.kind.composite())
    }

    /// Um valor que serve de ponto de partida para preencher.
    pub fn sample(&self, ty: &TypeRef) -> Value {
        self.sample_at(ty, 0)
    }

    fn sample_at(&self, ty: &TypeRef, depth: usize) -> Value {
        match ty {
            TypeRef::NonNull(t) => self.sample_at(t, depth),
            TypeRef::List(_) => Value::Array(vec![]),
            TypeRef::Named(n) => match (n.as_str(), self.ty(n)) {
                ("Int", _) => 0.into(),
                ("Float", _) => Value::from(0.0),
                ("Boolean", _) => false.into(),
                (_, Some(t)) if t.kind == Kind::Enum => t.values.first().map_or(Value::Null, |(v, ..)| v.clone().into()),
                (_, Some(t)) if t.kind == Kind::Input && depth < 5 => {
                    t.inputs.iter().filter(|i| i.required()).map(|i| (i.name.clone(), self.sample_at(&i.ty, depth + 1))).collect::<serde_json::Map<_, _>>().into()
                }
                _ => "".into(),
            },
        }
    }
}
