//! A chamada como sai para a rede, com os valores no lugar das variáveis.

use super::kit;
use super::highlight::{self, Colored, Syntax, format_json};
use super::theme::mono;
use super::widgets::pal;
use crate::curl;
use crate::model::Protocol;
use crate::prepare::{Payload, Prepared};
use egui::{Label, RichText, Ui};

/// Corpos maiores aparecem cortados; o envio não muda.
const SHOWN: usize = 100_000;

pub struct Call {
    pub curl: String,
    method: String,
    url: String,
    /// Já decodificados.
    query: Vec<(String, String)>,
    headers: Vec<(String, String)>,
    /// Os que o app acrescenta sozinho.
    automatic: Vec<(String, String)>,
    body: Body,
}

enum Body {
    Empty,
    Text { text: Colored, cut: bool },
    Parts(Vec<(String, String)>),
    File(String),
}

impl Call {
    pub fn new(p: &Prepared, automatic: Vec<(String, String)>) -> Self {
        let kind = p.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("content-type")).map(|(_, v)| v.to_lowercase()).unwrap_or_default();
        let mut url = p.url.to_string();
        let json = |t: &str| Body::Text { text: Colored::new(if serde_json::from_str::<serde::de::IgnoredAny>(t).is_ok() { format_json(t) } else { t.to_owned() }, Syntax::Json), cut: false };
        let body = match &p.payload {
            Payload::Grpc(g) => {
                url = format!("{}/{}", url.trim_end_matches('/'), g.method);
                json(&g.text)
            }
            Payload::Empty => Body::Empty,
            Payload::Text(t) if kind.contains("x-www-form-urlencoded") => Body::Parts(url::form_urlencoded::parse(t.as_bytes()).into_owned().collect()),
            Payload::Text(t) | Payload::Protobuf { text: t, .. } => {
                let syntax = if kind.contains("protobuf") || kind.contains("json") {
                    Syntax::Json
                } else if kind.contains("xml") {
                    Syntax::Xml
                } else {
                    Syntax::Plain
                };
                let valid = syntax == Syntax::Json && serde_json::from_str::<serde::de::IgnoredAny>(t).is_ok();
                let mut text = if valid { format_json(t) } else { t.clone() };
                let cut = text.len() > SHOWN;
                if cut {
                    text.truncate(text.floor_char_boundary(SHOWN));
                }
                Body::Text { text: Colored::new(text, syntax), cut }
            }
            Payload::Multipart(parts) => Body::Parts(parts.iter().map(|p| (p.key.clone(), if p.is_file { trf!("file {}", "arquivo {}", p.value) } else { p.value.clone() })).collect()),
            Payload::File(path) => Body::File(path.clone()),
        };
        Self {
            curl: curl::generate(p),
            method: if p.protocol == Protocol::Grpc { "gRPC".into() } else { p.method.clone() },
            url,
            query: p.url.query_pairs().into_owned().collect(),
            headers: p.headers.clone(),
            automatic,
            body,
        }
    }

    pub fn show(&self, ui: &mut Ui) {
        let p = pal(ui);
        let section = |ui: &mut Ui, text: &str| {
            ui.add_space(6.0);
            kit::section(ui, text);
        };
        // Um texto só por bloco: linhas juntas, e dá para selecionar e copiar tudo.
        let pairs = |ui: &mut Ui, list: &[(String, String)], faded: &[(String, String)]| {
            let mut job = egui::text::LayoutJob::default();
            let lines = list.iter().map(|l| (l, p.blue, p.text)).chain(faded.iter().map(|l| (l, p.muted, p.muted)));
            for (i, ((k, v), name, value)) in lines.enumerate() {
                let start = if i > 0 { "\n" } else { "" };
                job.append(&format!("{start}{k}: "), 0.0, egui::TextFormat::simple(mono(13.0), name));
                job.append(v, 0.0, egui::TextFormat::simple(mono(13.0), value));
            }
            ui.add(Label::new(job).wrap());
        };
        ui.horizontal_top(|ui| {
            ui.label(RichText::new(&self.method).monospace().strong().color(p.method(&self.method)));
            ui.add(Label::new(highlight::url(&self.url, mono(13.0), p)).wrap());
        });
        if !self.query.is_empty() {
            section(ui, tr!("Query", "Query"));
            pairs(ui, &self.query, &[]);
        }
        section(ui, tr!("Headers", "Cabeçalhos"));
        pairs(ui, &self.headers, &self.automatic);
        section(ui, tr!("Body", "Corpo"));
        match &self.body {
            Body::Empty => {
                ui.label(RichText::new(tr!("This request has no body.", "Esta request não envia corpo.")).color(p.muted));
            }
            Body::Text { text, cut } => {
                text.show(ui);
                if *cut {
                    ui.label(RichText::new(tr!("Only the beginning is shown; everything is sent.", "Só o começo aparece aqui; tudo é enviado.")).small().color(p.muted));
                }
            }
            Body::Parts(list) => pairs(ui, list, &[]),
            Body::File(path) => {
                ui.label(RichText::new(trf!("file {}", "arquivo {}", path)).monospace());
            }
        }
    }
}
