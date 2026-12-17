//! O servidor conta o que oferece (gRPC Server Reflection).

use super::grpc::{Call, Step, Target};
use super::{Schema, builtin};
use base64::Engine as _;
use prost_reflect::prost::Message;
use prost_reflect::prost_types::FileDescriptorProto;
use prost_reflect::DescriptorPool;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

enum Trouble {
    /// O servidor não tem esta versão da reflexão.
    Absent,
    Other(String),
}

impl From<String> for Trouble {
    fn from(e: String) -> Self {
        Self::Other(e)
    }
}

/// Os arquivos de todos os serviços, como um `FileDescriptorSet`.
pub async fn ask(target: &Target) -> Result<Vec<u8>, String> {
    for version in ["v1", "v1alpha"] {
        match talk(target, version).await {
            Ok(files) => return Ok(files),
            Err(Trouble::Absent) => {}
            Err(Trouble::Other(e)) => return Err(e),
        }
    }
    Err(tr!("This server does not say what it offers (reflection is off). Import its .proto files.", "Este servidor não informa o que oferece (a reflexão está desligada). Importe os arquivos .proto dele.").into())
}

struct Session<'a> {
    target: &'a Target,
    call: Option<Call>,
    version: &'a str,
    schema: &'static Schema,
}

impl Session<'_> {
    async fn ask(&mut self, question: Value) -> Result<Value, Trouble> {
        let package = format!("grpc.reflection.{}", self.version);
        let bytes = self.schema.encode(&format!("{package}.ServerReflectionRequest"), &question.to_string())?;
        match &mut self.call {
            Some(call) => call.send(&bytes),
            None => self.call = Some(self.target.open(&format!("{package}.ServerReflection/ServerReflectionInfo"), vec![bytes])),
        }
        let Some(call) = &mut self.call else { return Err(Trouble::Absent) };
        loop {
            match self.target.within(call.next()).await? {
                Step::Opened => {}
                Step::Message(m) => return Ok(self.schema.decode_message(&format!("{package}.ServerReflectionResponse"), &m)?),
                Step::End(s) if s.code == 12 => return Err(Trouble::Absent),
                Step::End(s) => return Err(Trouble::Other(s.text())),
            }
        }
    }

    /// Guarda os arquivos da resposta. `false` se o servidor não os tem.
    async fn files(&mut self, question: Value, out: &mut BTreeMap<String, (Vec<u8>, Vec<String>)>) -> Result<bool, Trouble> {
        let answer = self.ask(question).await?;
        let Some(list) = answer["file_descriptor_response"]["file_descriptor_proto"].as_array() else { return Ok(false) };
        for f in list {
            let bytes = base64::engine::general_purpose::STANDARD.decode(f.as_str().unwrap_or_default()).unwrap_or_default();
            let file = FileDescriptorProto::decode(bytes.as_slice()).map_err(|e| e.to_string())?;
            out.insert(file.name().to_owned(), (bytes, file.dependency));
        }
        Ok(true)
    }
}

async fn talk(target: &Target, version: &str) -> Result<Vec<u8>, Trouble> {
    let mut session = Session { target, call: None, version, schema: builtin() };
    let answer = session.ask(json!({"list_services": "*"})).await?;
    let error = |a: &Value| a["error_response"]["error_message"].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
    let Some(services) = answer["list_services_response"]["service"].as_array() else {
        return Err(Trouble::Other(error(&answer).unwrap_or_else(|| answer.to_string())));
    };
    let names: Vec<_> = services.iter().filter_map(|s| s["name"].as_str()).filter(|n| !n.starts_with("grpc.reflection.")).collect();
    let mut files = BTreeMap::new();
    for name in &names {
        session.files(json!({"file_containing_symbol": name}), &mut files).await?;
    }
    if files.is_empty() && !names.is_empty() {
        return Err(Trouble::Other(tr!("The server listed its services, but did not describe any of them", "O servidor listou os serviços, mas não descreveu nenhum").into()));
    }
    let mut asked = BTreeSet::new();
    loop {
        let missing: Vec<String> = files.values().flat_map(|(_, deps)| deps).filter(|d| !files.contains_key(*d) && !asked.contains(*d)).cloned().collect();
        if missing.is_empty() {
            break;
        }
        for name in missing {
            if !asked.insert(name.clone()) {
                continue;
            }
            let found = session.files(json!({"file_by_filename": name}), &mut files).await?;
            // Os tipos do próprio Protobuf nem sempre vêm, mas são sempre os mesmos.
            if !found && let Some(f) = DescriptorPool::global().get_file_by_name(&name) {
                files.insert(name, (f.encode_to_vec(), f.file_descriptor_proto().dependency.clone()));
            }
        }
    }
    if let Some(call) = &mut session.call {
        call.finish();
    }
    let mut out = vec![];
    for (bytes, _) in files.values() {
        out.push(0x0a); // campo 1 do FileDescriptorSet
        prost_reflect::prost::encoding::encode_varint(bytes.len() as u64, &mut out);
        out.extend(bytes);
    }
    Ok(out)
}
