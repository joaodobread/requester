//! Protobuf: schemas vindos de arquivos `.proto` ou do próprio servidor, e a conversão
//! das mensagens entre JSON, que a pessoa edita, e o formato binário.

pub mod files;
pub mod grpc;
pub mod reflection;

use base64::Engine as _;
use prost_reflect::{
    Cardinality, DescriptorPool, DeserializeOptions, DynamicMessage, EnumDescriptor, FieldDescriptor, FileDescriptor, Kind, MessageDescriptor, SerializeOptions,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use uuid::Uuid;

/// O que uma request usa do Protobuf.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProtoRef {
    /// Conjunto de arquivos. Sem um, o gRPC pergunta ao servidor.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub set: Option<Uuid>,
    /// `pacote.Serviço/Método`, no gRPC.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub method: String,
    /// Tipos do corpo e da resposta, em uma request HTTP.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub request: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub response: String,
}

impl ProtoRef {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProtoFile {
    /// Como os outros arquivos o importam: `pasta/arquivo.proto`.
    pub name: String,
    pub text: String,
}

/// Arquivos `.proto` importados juntos.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ProtoSet {
    pub id: Uuid,
    pub name: String,
    pub files: Vec<ProtoFile>,
    #[serde(skip)]
    pub(crate) compiled: OnceLock<Result<Arc<Schema>, String>>,
}

impl Default for ProtoSet {
    fn default() -> Self {
        Self { id: Uuid::new_v4(), name: String::new(), files: vec![], compiled: OnceLock::new() }
    }
}

impl PartialEq for ProtoSet {
    fn eq(&self, o: &Self) -> bool {
        self.id == o.id && self.name == o.name && self.files == o.files
    }
}

impl ProtoSet {
    /// “2 arquivos · 1 serviço”
    pub fn summary(&self, services: usize) -> String {
        let count = |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        let files = count(self.files.len(), tr!("file", "arquivo"), tr!("files", "arquivos"));
        format!("{files} · {}", count(services, tr!("service", "serviço"), tr!("services", "serviços")))
    }

    pub fn new(name: impl Into<String>, files: Vec<ProtoFile>) -> Self {
        Self { name: name.into(), files, ..Default::default() }
    }

    /// Compila na primeira vez que alguém precisa.
    pub fn schema(&self) -> Result<Arc<Schema>, String> {
        self.compiled.get_or_init(|| files::compile(&self.files).map(Arc::new)).clone()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Method {
    pub name: String,
    /// `pacote.Serviço/Método`, como vai na URL.
    pub path: String,
    pub input: String,
    pub output: String,
    pub client_stream: bool,
    pub server_stream: bool,
    pub description: String,
    pub deprecated: bool,
}

impl Method {
    /// Só uma mensagem para cada lado.
    pub fn unary(&self) -> bool {
        !self.client_stream && !self.server_stream
    }

    pub fn kind(&self) -> &'static str {
        match (self.client_stream, self.server_stream) {
            (false, false) => "unary",
            (false, true) => "server stream",
            (true, false) => "client stream",
            (true, true) => "bidi stream",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Service {
    pub name: String,
    pub description: String,
    pub methods: Vec<Method>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Schema {
    pool: DescriptorPool,
    pub services: Vec<Service>,
}

impl Schema {
    pub fn new(pool: DescriptorPool) -> Self {
        let mut services: Vec<Service> = pool
            .services()
            .filter(|s| !s.full_name().starts_with("grpc.reflection."))
            .map(|s| Service {
                name: s.full_name().to_owned(),
                description: comment(&s.parent_file(), s.path()),
                methods: s
                    .methods()
                    .map(|m| Method {
                        name: m.name().to_owned(),
                        path: format!("{}/{}", s.full_name(), m.name()),
                        input: m.input().full_name().to_owned(),
                        output: m.output().full_name().to_owned(),
                        client_stream: m.is_client_streaming(),
                        server_stream: m.is_server_streaming(),
                        description: comment(&m.parent_file(), m.path()),
                        deprecated: m.method_descriptor_proto().options.as_ref().is_some_and(|o| o.deprecated()),
                    })
                    .collect(),
            })
            .collect();
        services.sort_by(|a, b| a.name.cmp(&b.name));
        Self { pool, services }
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        DescriptorPool::decode(bytes).map(Self::new).map_err(|e| e.to_string())
    }

    pub fn method(&self, path: &str) -> Option<&Method> {
        let path = path.trim().trim_start_matches('/');
        self.services.iter().flat_map(|s| &s.methods).find(|m| m.path == path)
    }

    pub fn message(&self, name: &str) -> Option<MessageDescriptor> {
        self.pool.get_message_by_name(name.trim())
    }

    pub fn enumeration(&self, name: &str) -> Option<EnumDescriptor> {
        self.pool.get_enum_by_name(name)
    }

    /// Mensagens que fazem sentido escolher, em ordem.
    pub fn messages(&self) -> Vec<String> {
        let own = |m: &MessageDescriptor| !m.is_map_entry() && !["google.protobuf.", "grpc.reflection."].iter().any(|p| m.full_name().starts_with(p));
        let mut out: Vec<_> = self.pool.all_messages().filter(own).map(|m| m.full_name().to_owned()).collect();
        out.sort();
        out
    }

    /// De JSON para o formato binário.
    pub fn encode(&self, ty: &str, text: &str) -> Result<Vec<u8>, String> {
        use prost_reflect::prost::Message;
        let desc = self.message(ty).ok_or_else(|| unknown(ty))?;
        Ok(parse(desc, text)?.encode_to_vec())
    }

    pub fn decode_message(&self, ty: &str, bytes: &[u8]) -> Result<Value, String> {
        let desc = self.message(ty).ok_or_else(|| unknown(ty))?;
        let message = DynamicMessage::decode(desc, bytes).map_err(|e| trf!("These bytes are not a {ty}: {e}", "Estes bytes não são {ty}: {e}"))?;
        to_json(&message)
    }

    /// Um exemplo de mensagem, com todos os campos.
    pub fn example(&self, ty: &str) -> Option<String> {
        let desc = self.message(ty)?;
        let value = example(&desc, &mut vec![]);
        serde_json::to_string_pretty(&value).ok()
    }
}

fn unknown(ty: &str) -> String {
    match ty.trim() {
        "" => tr!("Choose the Protobuf message type", "Escolha o tipo da mensagem Protobuf").into(),
        ty => trf!("The .proto files have no message {ty}", "Os arquivos .proto não têm a mensagem {ty}"),
    }
}

fn parse(desc: MessageDescriptor, text: &str) -> Result<DynamicMessage, String> {
    let text = if text.trim().is_empty() { "{}" } else { text };
    let name = desc.full_name().to_owned();
    let mut json = serde_json::Deserializer::from_str(text);
    let message = DynamicMessage::deserialize_with_options(desc, &mut json, &DeserializeOptions::new());
    message.and_then(|m| json.end().map(|()| m)).map_err(|e| trf!("The message is not a valid {name}: {e}", "A mensagem não é um {name} válido: {e}"))
}

fn to_json(message: &DynamicMessage) -> Result<Value, String> {
    // Os nomes ficam como no .proto, e os campos vazios aparecem: é o que se quer ver ao testar.
    let options = SerializeOptions::new().use_proto_field_name(true).skip_default_fields(false);
    message.serialize_with_options(serde_json::value::Serializer, &options).map_err(|e| e.to_string())
}

/// Comentário escrito acima da definição.
pub fn comment(file: &FileDescriptor, path: &[i32]) -> String {
    let Some(info) = &file.file_descriptor_proto().source_code_info else { return String::new() };
    let Some(at) = info.location.iter().find(|l| l.path == path) else { return String::new() };
    let text = [at.leading_comments(), at.trailing_comments()].into_iter().find(|t| !t.trim().is_empty()).unwrap_or_default();
    text.lines().map(|l| l.trim().trim_start_matches("* ").trim_start_matches('*')).collect::<Vec<_>>().join("\n").trim().to_owned()
}

/// Tipo de um campo, como escrito no .proto.
pub fn type_name(kind: &Kind) -> String {
    let text = match kind {
        Kind::Double => "double",
        Kind::Float => "float",
        Kind::Int32 => "int32",
        Kind::Int64 => "int64",
        Kind::Uint32 => "uint32",
        Kind::Uint64 => "uint64",
        Kind::Sint32 => "sint32",
        Kind::Sint64 => "sint64",
        Kind::Fixed32 => "fixed32",
        Kind::Fixed64 => "fixed64",
        Kind::Sfixed32 => "sfixed32",
        Kind::Sfixed64 => "sfixed64",
        Kind::Bool => "bool",
        Kind::String => "string",
        Kind::Bytes => "bytes",
        Kind::Message(m) => return m.full_name().to_owned(),
        Kind::Enum(e) => return e.full_name().to_owned(),
    };
    text.to_owned()
}

/// `repeated x.Y`, `map<string, int32>`, `optional string`…
pub fn field_type(f: &FieldDescriptor) -> String {
    let kind = f.kind();
    if f.is_map()
        && let Kind::Message(entry) = &kind
    {
        return format!("map<{}, {}>", type_name(&entry.map_entry_key_field().kind()), type_name(&entry.map_entry_value_field().kind()));
    }
    let name = type_name(&kind);
    match f.cardinality() {
        Cardinality::Repeated => format!("repeated {name}"),
        Cardinality::Required => format!("required {name}"),
        Cardinality::Optional if f.containing_oneof().is_some_and(|o| o.is_synthetic()) => format!("optional {name}"),
        Cardinality::Optional => name,
    }
}

/// Mensagem ou enum para onde o tipo de um campo leva.
pub fn field_target(f: &FieldDescriptor) -> Option<String> {
    let kind = match f.kind() {
        Kind::Message(m) if f.is_map() => m.map_entry_value_field().kind(),
        k => k,
    };
    matches!(kind, Kind::Message(_) | Kind::Enum(_)).then(|| type_name(&kind))
}

fn example(desc: &MessageDescriptor, open: &mut Vec<String>) -> Value {
    match desc.full_name() {
        "google.protobuf.Timestamp" => return "{{$isoTimestamp}}".into(),
        "google.protobuf.Duration" => return "1s".into(),
        "google.protobuf.FieldMask" => return "".into(),
        "google.protobuf.Struct" | "google.protobuf.Empty" | "google.protobuf.Any" => return json!({}),
        "google.protobuf.ListValue" => return json!([]),
        "google.protobuf.Value" => return Value::Null,
        name if name.starts_with("google.protobuf.") && name.ends_with("Value") => {
            return desc.get_field_by_name("value").map_or(Value::Null, |f| scalar(&f.kind(), open));
        }
        _ => {}
    }
    let mut out = Map::new();
    if open.len() > 6 || open.iter().any(|n| n == desc.full_name()) {
        return out.into();
    }
    open.push(desc.full_name().to_owned());
    // Na ordem em que foram escritos.
    let order = desc.descriptor_proto().field.iter().filter_map(|f| desc.get_field_by_name(f.name()));
    for f in order {
        // De um oneof, só um campo pode ir.
        if let Some(o) = f.containing_oneof()
            && !o.is_synthetic()
            && o.fields().next().is_none_or(|first| first.number() != f.number())
        {
            continue;
        }
        // Um tipo dentro dele mesmo não teria fim.
        if let Some(t) = field_target(&f)
            && open.contains(&t)
        {
            continue;
        }
        let value = match f.kind() {
            Kind::Message(entry) if f.is_map() => {
                let key = match entry.map_entry_key_field().kind() {
                    Kind::String => "key",
                    Kind::Bool => "true",
                    _ => "0",
                };
                let mut map = Map::new();
                map.insert(key.into(), scalar(&entry.map_entry_value_field().kind(), open));
                map.into()
            }
            k if f.is_list() => Value::Array(vec![scalar(&k, open)]),
            k => scalar(&k, open),
        };
        out.insert(f.name().to_owned(), value);
    }
    open.pop();
    out.into()
}

fn scalar(kind: &Kind, open: &mut Vec<String>) -> Value {
    match kind {
        Kind::Message(m) => example(m, open),
        Kind::Enum(e) => e.values().next().map_or(Value::Null, |v| v.name().into()),
        Kind::Bool => false.into(),
        Kind::String | Kind::Bytes => "".into(),
        _ => 0.into(),
    }
}

// ---------------------------------------------------------------- schemas dos servidores

/// Schemas que os servidores informaram, por endereço. Um só para o app inteiro, e
/// guardados em disco para não perguntar a cada abertura.
#[derive(Clone, Debug, Default)]
pub struct Servers(Arc<Shared>);

#[derive(Debug, Default)]
struct Shared {
    dir: OnceLock<PathBuf>,
    known: Mutex<HashMap<String, Option<Arc<Schema>>>>,
}

impl PartialEq for Servers {
    fn eq(&self, _: &Self) -> bool {
        true // é cache, e não conteúdo
    }
}

impl Servers {
    pub fn keep_in(&self, dir: PathBuf) {
        let _ = self.0.dir.set(dir);
    }

    fn path(&self, address: &str) -> Option<PathBuf> {
        let mut h = DefaultHasher::new();
        address.hash(&mut h);
        Some(self.0.dir.get()?.join(format!("{:016x}.pb", h.finish())))
    }

    pub fn get(&self, address: &str) -> Option<Arc<Schema>> {
        let mut known = self.0.known.lock().unwrap_or_else(|e| e.into_inner());
        let load = || Schema::decode(&std::fs::read(self.path(address)?).ok()?).ok().map(Arc::new);
        known.entry(address.to_owned()).or_insert_with(load).clone()
    }

    /// Guarda o que o servidor respondeu.
    pub fn put(&self, address: &str, files: &[u8]) -> Result<Arc<Schema>, String> {
        let schema = Arc::new(Schema::decode(files)?);
        if let Some(path) = self.path(address) {
            // É só um cache: sem ele, o servidor responde de novo.
            let _ = path.parent().map(std::fs::create_dir_all);
            let _ = std::fs::write(path, files);
        }
        self.0.known.lock().unwrap_or_else(|e| e.into_inner()).insert(address.to_owned(), Some(schema.clone()));
        Ok(schema)
    }
}

/// `esquema://servidor:porta`, que identifica um servidor gRPC.
pub fn address(url: &url::Url) -> String {
    format!("{}://{}:{}", url.scheme(), url.host_str().unwrap_or_default(), url.port_or_known_default().unwrap_or_default())
}

// ---------------------------------------------------------------- erros

const NAMES: [&str; 17] = [
    "OK",
    "CANCELLED",
    "UNKNOWN",
    "INVALID_ARGUMENT",
    "DEADLINE_EXCEEDED",
    "NOT_FOUND",
    "ALREADY_EXISTS",
    "PERMISSION_DENIED",
    "RESOURCE_EXHAUSTED",
    "FAILED_PRECONDITION",
    "ABORTED",
    "OUT_OF_RANGE",
    "UNIMPLEMENTED",
    "INTERNAL",
    "UNAVAILABLE",
    "DATA_LOSS",
    "UNAUTHENTICATED",
];

pub fn code_name(code: u16) -> &'static str {
    NAMES.get(code as usize).copied().unwrap_or("UNKNOWN")
}

/// Definições que acompanham o app.
fn builtin() -> &'static Schema {
    static POOL: OnceLock<Schema> = OnceLock::new();
    POOL.get_or_init(|| {
        let file = |name: &str, text: &str| ProtoFile { name: name.into(), text: text.into() };
        let v1 = include_str!("reflection.proto");
        let files = [
            file("grpc/reflection/v1/reflection.proto", v1),
            file("grpc/reflection/v1alpha/reflection.proto", &v1.replace("grpc.reflection.v1;", "grpc.reflection.v1alpha;")),
            file("google/rpc/status.proto", include_str!("status.proto")),
        ];
        files::compile(&files).expect("os .proto do app compilam")
    })
}

/// O erro detalhado que alguns servidores mandam em `grpc-status-details-bin`.
fn details(header: &str, schema: Option<&Schema>) -> Vec<Value> {
    let header = header.trim().trim_end_matches('=');
    let Ok(bytes) = base64::engine::general_purpose::STANDARD_NO_PAD.decode(header) else { return vec![] };
    let desc = builtin().message("google.rpc.Status");
    let Some(status) = desc.and_then(|d| DynamicMessage::decode(d, bytes.as_slice()).ok()) else { return vec![] };
    let field = status.get_field_by_name("details");
    let list = field.as_ref().and_then(|f| f.as_list()).unwrap_or_default();
    let mut out = vec![];
    for any in list.iter().filter_map(|v| v.as_message()) {
        let url = any.get_field_by_name("type_url").and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default();
        let bytes = any.get_field_by_name("value").and_then(|v| v.as_bytes().cloned()).unwrap_or_default();
        let name = url.rsplit('/').next().unwrap_or_default();
        let known = [schema, Some(builtin())].into_iter().flatten().find_map(|s| s.decode_message(name, &bytes).ok());
        let mut item = Map::from_iter([("@type".to_owned(), Value::from(url.clone()))]);
        match known {
            Some(Value::Object(fields)) => item.extend(fields),
            Some(other) => drop(item.insert("value".into(), other)),
            None => drop(item.insert("value".into(), base64::engine::general_purpose::STANDARD.encode(&bytes).into())),
        }
        out.push(item.into());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHOP: &str = r#"
        syntax = "proto3";
        package shop.v1;
        import "google/protobuf/timestamp.proto";
        import "google/protobuf/wrappers.proto";
        // Pedidos da loja.
        service Orders {
          // Cria um pedido.
          rpc Create(Order) returns (Order);
          rpc Watch(Order) returns (stream Order) { option deprecated = true; }
        }
        enum State { STATE_UNSPECIFIED = 0; PAID = 1; }
        message Item { string sku = 1; int64 amount = 2; Item gift = 3; }
        message Order {
          string order_id = 1;
          repeated Item items = 2;
          State state = 3;
          map<string, int32> labels = 4;
          google.protobuf.Timestamp created_at = 5;
          oneof pay { string card = 6; bool cash = 7; }
          optional string note = 8;
          bytes raw = 9;
          google.protobuf.StringValue nick = 10;
        }
    "#;

    fn schema() -> Arc<Schema> {
        ProtoSet::new("t", vec![ProtoFile { name: "shop.proto".into(), text: SHOP.into() }]).schema().unwrap()
    }

    #[test]
    fn lists_services_and_comments() {
        let s = schema();
        let orders = &s.services[0];
        assert_eq!((orders.name.as_str(), orders.description.as_str()), ("shop.v1.Orders", "Pedidos da loja."));
        let create = s.method("/shop.v1.Orders/Create").unwrap();
        assert_eq!((create.description.as_str(), create.unary(), create.kind()), ("Cria um pedido.", true, "unary"));
        assert!(s.method("shop.v1.Orders/Watch").unwrap().server_stream);
        assert!(s.method("shop.v1.Orders/Watch").unwrap().deprecated);
        assert_eq!(s.messages(), ["shop.v1.Item", "shop.v1.Order"]);
        let order = s.message("shop.v1.Order").unwrap();
        let types: Vec<_> = order.fields().map(|f| field_type(&f)).collect();
        assert_eq!(types[..4], ["string", "repeated shop.v1.Item", "shop.v1.State", "map<string, int32>"]);
        assert_eq!(types[7], "optional string");
    }

    #[test]
    fn the_example_round_trips() {
        let s = schema();
        let text = s.example("shop.v1.Order").unwrap();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["items"][0], json!({"sku": "", "amount": 0}), "um tipo dentro dele mesmo fica de fora");
        assert_eq!((&v["state"], &v["labels"]), (&json!("STATE_UNSPECIFIED"), &json!({"key": 0})));
        assert!(v.get("card").is_some() && v.get("cash").is_none());
        let text = text.replace("{{$isoTimestamp}}", "2026-01-02T03:04:05Z");
        let bytes = s.encode("shop.v1.Order", &text).unwrap();
        let back = s.decode_message("shop.v1.Order", &bytes).unwrap();
        assert_eq!(back["created_at"], "2026-01-02T03:04:05Z");
    }

    #[test]
    fn json_and_bytes() {
        let s = schema();
        // Aceita os nomes do .proto e os do JSON padrão.
        for text in [r#"{"order_id":"a","state":"PAID","items":[{"amount":"9007199254740993"}]}"#, r#"{"orderId":"a","state":1,"items":[{"amount":9007199254740993}]}"#] {
            let back = s.decode_message("shop.v1.Order", &s.encode("shop.v1.Order", text).unwrap()).unwrap();
            assert_eq!((&back["order_id"], &back["state"], &back["items"][0]["amount"]), (&json!("a"), &json!("PAID"), &json!("9007199254740993")));
            assert_eq!(back["raw"], "", "campos vazios aparecem");
        }
        assert_eq!(s.encode("shop.v1.Order", " ").unwrap(), [0u8; 0]);
        let e = s.encode("shop.v1.Order", r#"{"orderid":"a"}"#).unwrap_err();
        assert!(e.contains("orderid"), "{e}");
        assert!(s.encode("shop.v1.Nope", "{}").is_err());
        assert!(s.decode_message("shop.v1.Order", b"\xff\xff").is_err());
    }

    #[test]
    fn servers_survive_in_disk() {
        let dir = std::env::temp_dir().join(format!("requester-proto-{}", Uuid::new_v4()));
        let servers = Servers::default();
        servers.keep_in(dir.clone());
        assert!(servers.get("http://h:1").is_none());
        servers.put("http://h:1", &schema().pool.encode_to_vec()).unwrap();
        assert!(servers.get("http://h:1").is_some());
        let again = Servers::default();
        again.keep_in(dir.clone());
        assert_eq!(again.get("http://h:1").unwrap().services[0].methods.len(), 2);
        let _ = std::fs::remove_dir_all(dir);
    }
}
