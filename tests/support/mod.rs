#![allow(dead_code)]
//! Um servidor gRPC de verdade, com HTTP/2 e reflexão, só para os testes.

use bytes::{Bytes, BytesMut};
use prost_reflect::prost::Message;
use prost_reflect::{DescriptorPool, DynamicMessage, SerializeOptions};
use requester::proto::{ProtoFile, ProtoSet};
use serde_json::{Value, json};
use std::collections::HashMap;

pub const LOJA: &str = include_str!("loja.proto");
pub const DINHEIRO: &str = "syntax = \"proto3\";\npackage comum;\nmessage Dinheiro { string moeda = 1; int64 centavos = 2; }\n";

pub fn set() -> ProtoSet {
    let file = |name: &str, text: &str| ProtoFile { name: name.into(), text: text.into() };
    ProtoSet::new("loja", vec![file("loja.proto", LOJA), file("comum/dinheiro.proto", DINHEIRO)])
}

#[derive(Clone, Copy, PartialEq)]
pub enum Reflection {
    V1,
    OnlyAlpha,
    Off,
}

struct Files(HashMap<&'static str, String>);
impl protox::file::FileResolver for Files {
    fn open_file(&self, name: &str) -> Result<protox::file::File, protox::Error> {
        match self.0.get(name) {
            Some(text) => protox::file::File::from_source(name, text),
            None => protox::file::GoogleFileResolver::new().open_file(name),
        }
    }
}

fn pool() -> DescriptorPool {
    let reflection = include_str!("../../src/proto/reflection.proto");
    let files = HashMap::from([
        ("loja.proto", LOJA.to_owned()),
        ("comum/dinheiro.proto", DINHEIRO.to_owned()),
        ("v1.proto", reflection.to_owned()),
        ("alpha.proto", reflection.replace("reflection.v1;", "reflection.v1alpha;")),
    ]);
    let names: Vec<_> = files.keys().copied().collect();
    let mut c = protox::Compiler::with_file_resolver(Files(files));
    c.include_imports(true);
    for n in names {
        c.open_file(n).unwrap();
    }
    c.descriptor_pool()
}

/// Endereço `127.0.0.1:porta`.
pub fn server(reflection: Reflection) -> String {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(async move {
            let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            tx.send(l.local_addr().unwrap().to_string()).unwrap();
            let pool = pool();
            loop {
                let (socket, _) = l.accept().await.unwrap();
                let pool = pool.clone();
                tokio::spawn(async move {
                    let Ok(mut h2) = h2::server::handshake(socket).await else { return };
                    while let Some(Ok((request, respond))) = h2.accept().await {
                        tokio::spawn(call(pool.clone(), request, respond, reflection));
                    }
                });
            }
        });
    });
    rx.recv().unwrap()
}

type Stream = h2::SendStream<Bytes>;

fn frame(message: &DynamicMessage) -> Bytes {
    let body = message.encode_to_vec();
    let mut out = vec![0];
    out.extend((body.len() as u32).to_be_bytes());
    out.extend(body);
    out.into()
}

fn end(stream: &mut Stream, code: &str, message: &str, extra: &[(&'static str, String)]) {
    let mut t = http::HeaderMap::new();
    t.insert("grpc-status", code.parse().unwrap());
    t.insert("grpc-message", message.parse().unwrap());
    for (k, v) in extra {
        t.insert(*k, v.parse().unwrap());
    }
    let _ = stream.send_trailers(t);
}

async fn call(pool: DescriptorPool, request: http::Request<h2::RecvStream>, mut respond: h2::server::SendResponse<Bytes>, reflection: Reflection) {
    let path = request.uri().path().trim_start_matches('/').to_owned();
    let (service, name) = path.split_once('/').unwrap();
    let off = match reflection {
        Reflection::V1 => false,
        Reflection::OnlyAlpha => service == "grpc.reflection.v1.ServerReflection",
        Reflection::Off => service.starts_with("grpc.reflection"),
    };
    let method = pool.get_service_by_name(service).filter(|_| !off).and_then(|s| s.methods().find(|m| m.name() == name));
    let head = http::Response::builder().status(200).header("content-type", "application/grpc").header("x-servidor", "teste");
    let Some(method) = method else {
        // Só os cabeçalhos, como fazem os servidores de verdade.
        let _ = respond.send_response(head.header("grpc-status", "12").header("grpc-message", "unknown%20service").body(()).unwrap(), true);
        return;
    };
    let token = request.headers().get("authorization").map(|v| v.to_str().unwrap().to_owned()).unwrap_or_default();
    let who = request.headers().get("x-quem").map(|v| v.to_str().unwrap().to_owned()).unwrap_or_default();
    let mut stream = respond.send_response(head.body(()).unwrap(), false).unwrap();
    let reply = |v: Value| frame(&DynamicMessage::deserialize(method.output(), v).unwrap());
    let order = |code: &str| json!({"codigo": code, "situacao": "PAGO", "itens": [{"nome": "Café", "quantidade": "2"}], "total": {"moeda": "BRL", "centavos": "1990"}, "criado_em": "2026-01-02T03:04:05Z", "etiquetas": {"quem": who, "token": token}});

    let mut body = request.into_body();
    let mut buffer = BytesMut::new();
    let mut received = vec![];
    loop {
        while buffer.len() >= 5 {
            let len = u32::from_be_bytes(buffer[1..5].try_into().unwrap()) as usize;
            if buffer.len() < len + 5 {
                break;
            }
            let bytes = buffer.split_to(len + 5).freeze().slice(5..);
            let message = DynamicMessage::decode(method.input(), bytes).unwrap();
            let v = message.serialize_with_options(serde_json::value::Serializer, &SerializeOptions::new().use_proto_field_name(true)).unwrap();
            match name {
                "Conversar" => {
                    let text = v["texto"].as_str().unwrap_or_default().to_uppercase();
                    let _ = stream.send_data(reply(json!({"texto": text})), false);
                }
                "ServerReflectionInfo" => {
                    let _ = stream.send_data(reply(reflect(&pool, &v)), false);
                }
                _ => {}
            }
            received.push(v);
        }
        match body.data().await {
            Some(Ok(d)) => {
                let _ = body.flow_control().release_capacity(d.len());
                buffer.extend_from_slice(&d);
            }
            _ => break,
        }
    }
    match name {
        "Buscar" => match received[0]["codigo"].as_str().unwrap_or_default() {
            "some" => {
                use base64::Engine;
                // google.rpc.Status com um BadRequest{field: "codigo", description: "não existe"}
                let violation = [&[0x0a, 6][..], b"codigo", &[0x12, 11], "não existe".as_bytes()].concat();
                let bad = [&[0x0a, violation.len() as u8][..], &violation].concat();
                let url = b"type.googleapis.com/google.rpc.BadRequest";
                let any = [&[0x0a, url.len() as u8][..], url, &[0x12, bad.len() as u8], &bad].concat();
                let status = [&[0x08, 5, 0x1a, any.len() as u8][..], &any].concat();
                end(&mut stream, "5", "pedido n%C3%A3o existe", &[("grpc-status-details-bin", base64::engine::general_purpose::STANDARD_NO_PAD.encode(status))]);
                return;
            }
            "nunca" => std::future::pending().await,
            code => drop(stream.send_data(reply(order(code)), false)),
        },
        "Acompanhar" => {
            for i in 0..received[0]["quantos"].as_u64().unwrap_or(3) {
                let _ = stream.send_data(reply(order(&format!("p{i}"))), false);
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        }
        "Importar" => {
            let codes: Vec<_> = received.iter().map(|v| v["codigo"].clone()).collect();
            let _ = stream.send_data(reply(json!({"recebidos": codes.len(), "codigos": codes})), false);
        }
        _ => {}
    }
    end(&mut stream, "0", "", &[("x-fim", "ok".into())]);
}

fn reflect(pool: &DescriptorPool, q: &Value) -> Value {
    use base64::Engine;
    // Só o arquivo pedido, sem as dependências: é o caso mais trabalhoso para quem pergunta.
    let file = |f: prost_reflect::FileDescriptor| json!({"file_descriptor_response": {"file_descriptor_proto": [base64::engine::general_purpose::STANDARD.encode(f.encode_to_vec())]}});
    let missing = json!({"error_response": {"error_code": 5, "error_message": "not found"}});
    if q.get("list_services").is_some() {
        return json!({"list_services_response": {"service": pool.services().map(|s| json!({"name": s.full_name()})).collect::<Vec<_>>()}});
    }
    if let Some(s) = q["file_containing_symbol"].as_str() {
        return pool.get_service_by_name(s).map_or(missing, |s| file(s.parent_file()));
    }
    let name = q["file_by_filename"].as_str().unwrap_or_default();
    // Os tipos do Google nem sempre são oferecidos.
    pool.get_file_by_name(name).filter(|_| !name.starts_with("google/")).map_or(missing, file)
}
