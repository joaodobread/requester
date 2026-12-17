//! Importação e exportação de arquivos.

pub mod insomnia;
pub mod openapi;
pub mod postman;

use crate::model::{Environment, KeyValue, Node, Workspace, Suite};
use crate::proto::ProtoSet;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;
use uuid::Uuid;

/// Formato próprio: preserva tudo que o app sabe representar.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Bundle {
    pub format: String,
    pub version: u32,
    #[serde(default)]
    pub items: Vec<Node>,
    #[serde(default)]
    pub environments: Vec<Environment>,
    #[serde(default)]
    pub globals: Vec<KeyValue>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub suites: Vec<Suite>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub protos: Vec<Arc<ProtoSet>>,
}

const FORMAT: &str = "requester";

impl Bundle {
    pub fn new(items: Vec<Node>, environments: Vec<Environment>, globals: Vec<KeyValue>) -> Self {
        Self { format: FORMAT.into(), version: crate::model::WORKSPACE_VERSION, items, environments, globals, suites: vec![], protos: vec![] }
    }
}

#[derive(Debug, Default)]
pub struct Imported {
    pub items: Vec<Node>,
    pub environments: Vec<Environment>,
    pub globals: Vec<KeyValue>,
    pub suites: Vec<Suite>,
    pub protos: Vec<Arc<ProtoSet>>,
    pub warnings: Vec<String>,
}

impl Imported {
    pub fn summary(&self) -> String {
        let mut ids = vec![];
        self.items.iter().for_each(|n| n.request_ids(&mut ids));
        let plural = |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        let mut parts = vec![plural(ids.len(), "request", "requests")];
        if !self.environments.is_empty() {
            parts.push(plural(self.environments.len(), tr!("environment", "ambiente"), tr!("environments", "ambientes")));
        }
        if !self.suites.is_empty() {
            parts.push(plural(self.suites.len(), tr!("test suite", "suíte de testes"), tr!("test suites", "suítes de testes")));
        }
        if !self.protos.is_empty() {
            parts.push(plural(self.protos.len(), tr!("set of .proto files", "conjunto de arquivos .proto"), tr!("sets of .proto files", "conjuntos de arquivos .proto")));
        }
        let mut out = trf!("Imported: {}", "Importado: {}", parts.join(tr!(" and ", " e ")));
        // Quem importa uma coleção de terceiros precisa saber que ela traz código.
        match self.items.iter().map(count_scripts).sum() {
            0 => {}
            1 => out.push_str(tr!(". It has 1 script that runs when you send", ". Há 1 script, que roda quando você envia")),
            n => out.push_str(&trf!(". It has {n} scripts that run when you send", ". Há {n} scripts, que rodam quando você envia")),
        }
        out
    }

    /// Acrescenta ao workspace sem substituir nada que já exista.
    pub fn merge_into(mut self, ws: &mut Workspace, parent: Option<Uuid>) {
        let mut ids = HashMap::new();
        let mut sets = HashMap::new();
        for set in self.protos {
            match ws.protos.iter().find(|p| p.id == set.id) {
                Some(mine) if mine.files == set.files => {}
                // Mesmo id e outro conteúdo: os dois ficam, cada request com o seu.
                Some(_) => {
                    let id = Uuid::new_v4();
                    sets.insert(set.id, id);
                    ws.protos.push(Arc::new(ProtoSet { id, ..(*set).clone() }));
                }
                None => ws.protos.push(set),
            }
        }
        for mut node in self.items {
            node.each_request(&mut |r| {
                if let Some(id) = r.proto.set.as_mut()
                    && let Some(new) = sets.get(id)
                {
                    *id = *new;
                }
            });
            let (mut old, mut new) = (vec![], vec![]);
            node.ids(&mut old);
            node.refresh_ids();
            node.ids(&mut new);
            ids.extend(old.into_iter().zip(new));
            ws.insert(parent, node);
        }
        for suite in self.suites {
            let steps = suite.steps.iter().filter_map(|s| ids.get(s).copied()).collect();
            ws.suites.push(Suite { id: Uuid::new_v4(), steps, ..suite });
        }
        for env in &mut self.environments {
            env.id = Uuid::new_v4();
        }
        if ws.active_env.is_none() {
            ws.active_env = self.environments.first().map(|e| e.id);
        }
        ws.environments.extend(self.environments);
        for g in self.globals {
            if !ws.globals.iter().any(|x| x.key == g.key) {
                ws.globals.push(g);
            }
        }
    }
}

fn count_scripts(node: &Node) -> usize {
    match node {
        Node::Folder(f) => f.scripts.count() + f.items.iter().map(count_scripts).sum::<usize>(),
        Node::Request(r) => r.scripts.count(),
    }
}

/// O YAML aceita chaves que não são texto, comuns em OpenAPI (`200:`).
fn yaml_to_json(v: serde_yaml_ng::Value) -> Value {
    use serde_yaml_ng::Value as Yaml;
    match v {
        Yaml::Sequence(s) => s.into_iter().map(yaml_to_json).collect(),
        Yaml::Mapping(m) => Value::Object(m.into_iter().map(|(k, v)| (text(&yaml_to_json(k)), yaml_to_json(v))).collect()),
        Yaml::Tagged(t) => yaml_to_json(t.value),
        scalar => serde_json::to_value(scalar).unwrap_or_default(),
    }
}

/// Descobre o formato pelo conteúdo.
pub fn import(text: &str) -> Result<Imported, String> {
    import_from(text, None)
}

/// `source` é o endereço de onde o texto veio, para completar URLs relativas.
pub fn import_from(text: &str, source: Option<&url::Url>) -> Result<Imported, String> {
    let text = text.trim_start_matches('\u{feff}');
    if crate::curl::looks_like_curl(text) {
        let parsed = crate::curl::parse(text)?;
        return Ok(Imported {
            items: vec![Node::Request(Box::new(parsed.request))],
            warnings: parsed.warnings,
            ..Default::default()
        });
    }
    let value: Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(json_error) if text.trim_start().starts_with(['{', '[']) => return Err(trf!("Invalid JSON: {json_error}", "JSON inválido: {json_error}")),
        Err(_) => serde_yaml_ng::from_str(text).map(yaml_to_json).map_err(|e| trf!("The file is not valid JSON or YAML: {e}", "O arquivo não é JSON nem YAML válido: {e}"))?,
    };
    // A API do Postman embrulha a coleção em {"collection": {...}}.
    let value = match value {
        Value::Object(mut o) if o.get("collection").is_some_and(|c| c.get("info").is_some()) => o["collection"].take(),
        v => v,
    };

    if value["format"] == FORMAT {
        let bundle: Bundle = serde_json::from_value(value).map_err(|e| trf!("Invalid Requester file: {e}", "Arquivo do Requester inválido: {e}"))?;
        if bundle.version > crate::model::WORKSPACE_VERSION {
            return Err(tr!("The file was created by a newer version of Requester", "O arquivo foi criado por uma versão mais nova do Requester").into());
        }
        return Ok(Imported {
            items: bundle.items,
            environments: bundle.environments,
            globals: bundle.globals,
            suites: bundle.suites,
            protos: bundle.protos,
            warnings: vec![],
        });
    }
    if value["info"].is_object() && value["item"].is_array() {
        return postman::import_collection(&value);
    }
    if value["values"].is_array() {
        return Ok(postman::import_environment(&value));
    }
    if value["_type"] == "export" && value["resources"].is_array() {
        return insomnia::import_v4(&value);
    }
    if value["type"].as_str().is_some_and(|t| t.contains("insomnia")) {
        return insomnia::import_v5(&value);
    }
    if value["openapi"].is_string() || value["swagger"].is_string() {
        return openapi::import(&value, source);
    }
    Err(tr!("Unrecognized format. Accepted: Requester, Postman v2.x, Insomnia v4/v5, OpenAPI/Swagger and cURL", "Formato não reconhecido. Aceitos: Requester, Postman v2.x, Insomnia v4/v5, OpenAPI/Swagger e cURL").into())
}

pub(crate) fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::*;

    #[test]
    fn own_format_roundtrips_with_new_ids() {
        let req = Request { url: "h/:id".into(), path_params: vec![KeyValue::new("id", "1")], ..Default::default() };
        let folder = Folder { name: "f".into(), items: vec![Node::Request(Box::new(req))], ..Default::default() };
        let old = folder.id;
        let bundle = Bundle::new(vec![Node::Folder(folder)], vec![Environment::default()], vec![KeyValue::new("g", "1")]);
        let mut ws = Workspace { globals: vec![KeyValue::new("g", "mine")], ..Default::default() };
        import(&serde_json::to_string(&bundle).unwrap()).unwrap().merge_into(&mut ws, None);
        let Node::Folder(f) = &ws.items[0] else { panic!() };
        let Node::Request(r) = &f.items[0] else { panic!() };
        assert_eq!((r.url.as_str(), r.path_params[0].value.as_str()), ("h/:id", "1"));
        assert_ne!(f.id, old);
        assert_eq!(ws.globals, [KeyValue::new("g", "mine")]);
        assert!(ws.active_env.is_some());
    }

    #[test]
    fn rejects_unknown_content() {
        for bad in ["", "oi", "{", "{}", "[]", "{\"openapi\":\"3.0.0\"}"] {
            assert!(import(bad).is_err(), "{bad}");
        }
    }
}
