//! Mostra uma página lida por `crate::page`.

use super::kit::{self, icon};
use super::select;
use super::theme::mono;
use super::widgets::pal;
use crate::page::{self, Format, Kind, Node, Page, Span, Style};
use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, CursorIcon, FontId, Id, Label, OpenUrl, RichText, ScrollArea, Sense, Stroke, TextureHandle, Ui, pos2, vec2};
use std::collections::HashMap;

const INDENT: f32 = 20.0;

pub struct View {
    pub format: Format,
    page: Page,
    /// Para os links relativos.
    from: String,
    /// Alturas já medidas, para a largura em que foram medidas.
    heights: Vec<f32>,
    width: f32,
    /// Imagens escritas na própria página.
    images: HashMap<usize, Option<TextureHandle>>,
}

impl View {
    pub fn new(format: Format, text: &str, from: &str) -> Self {
        Self { format, page: page::read(format, text), from: from.to_owned(), heights: vec![], width: 0.0, images: HashMap::new() }
    }

    pub fn show(&mut self, ui: &mut Ui, id: Id) {
        if self.page.nodes.is_empty() {
            let text = tr!("It is probably built by scripts, which don't run here. Open it in the browser.", "Ela deve ser montada por scripts, que não rodam aqui. Abra no navegador.");
            kit::empty(ui, icon::BROWSER, tr!("This page has no text", "Esta página não tem texto"), text);
            return;
        }
        if self.format == Format::Html {
            let note = tr!("Simplified: no styles, scripts or images from other addresses.", "Simplificada: sem estilos, scripts ou imagens de outros endereços.");
            let title = if self.page.title.is_empty() { note.to_owned() } else { format!("{} · {note}", self.page.title) };
            kit::help(ui, &title);
        }
        if self.page.cut {
            kit::help(ui, tr!("Too long: only the beginning is shown.", "Longa demais: só o começo aparece."));
        }
        ScrollArea::both().id_salt(id).auto_shrink([false, false]).show(ui, |ui| {
            let width = (ui.available_width() - 8.0).clamp(120.0, 860.0);
            if width != self.width || self.heights.len() != self.page.nodes.len() {
                self.width = width;
                self.heights = self.page.nodes.iter().map(|n| guess(n, width)).collect();
            }
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            let seen = ui.clip_rect().y_range().expand(200.0);
            for i in 0..self.page.nodes.len() {
                let top = ui.cursor().top();
                // O que está fora da tela só ocupa espaço.
                if top > seen.max || top + self.heights[i] < seen.min {
                    ui.add_space(self.heights[i]);
                    continue;
                }
                let r = ui.scope(|ui| self.node(ui, i, width)).response;
                self.heights[i] = r.rect.height();
            }
            ui.add_space(16.0);
            select::follow(ui);
        });
    }

    fn node(&mut self, ui: &mut Ui, i: usize, width: f32) {
        let p = pal(ui);
        match &self.page.nodes[i] {
            Node::Rule => {
                let (rect, _) = ui.allocate_exact_size(vec2(width, 17.0), Sense::hover());
                ui.painter().hline(rect.x_range(), rect.center().y, Stroke::new(1.0_f32, p.border));
            }
            Node::Text { kind, indent, quote, marker, spans } => {
                let (above, below) = match kind {
                    Kind::Heading(n) => (if i == 0 { 2.0 } else { 18.0 - 2.0 * f32::from(*n) }, 6.0),
                    Kind::Plain => (0.0, 0.0),
                    Kind::Code => (4.0, 8.0),
                    Kind::Normal if *indent > 0 => (0.0, 4.0),
                    Kind::Normal => (0.0, 8.0),
                };
                ui.add_space(above);
                let left = INDENT * (f32::from(*indent) + f32::from(*quote));
                let r = ui.horizontal_top(|ui| {
                    ui.add_space(left);
                    if !marker.is_empty() {
                        let at = pos2(ui.cursor().left() - 6.0, ui.cursor().top());
                        ui.painter().text(at, egui::Align2::RIGHT_TOP, marker, FontId::proportional(14.0), p.muted);
                    }
                    let room = (width - left).max(80.0);
                    if *kind == Kind::Code {
                        egui::Frame::new().fill(p.field).corner_radius(6).inner_margin(8).show(ui, |ui| self.words(ui, spans, *kind, room - 16.0));
                    } else {
                        self.words(ui, spans, *kind, room);
                    }
                });
                for q in 0..*quote {
                    let x = r.response.rect.left() + INDENT * f32::from(q) + 4.0;
                    ui.painter().vline(x, r.response.rect.y_range(), Stroke::new(3.0_f32, p.border));
                }
                ui.add_space(below);
            }
            Node::Image { src, alt, link } => {
                let shown = self.images.entry(i).or_insert_with(|| page::data_image(src).and_then(|b| texture(ui.ctx(), &b)));
                let r = match shown {
                    Some(t) => picture(ui, t, width),
                    None => {
                        let name = if alt.is_empty() { src.split(['?', '#']).next().and_then(|s| s.rsplit('/').next()).filter(|s| !s.starts_with("data:")).unwrap_or_default() } else { alt };
                        let text = format!("{}  {}", icon::IMAGE, if name.is_empty() { tr!("Image", "Imagem") } else { name });
                        ui.add(Label::new(RichText::new(text).color(p.muted)).sense(Sense::click()).truncate())
                    }
                };
                let to = link.map_or(src, |l| &self.page.links[l]);
                if let Some(url) = page::resolve(&self.from, to)
                    && r.on_hover_text(url.as_str()).on_hover_cursor(CursorIcon::PointingHand).clicked()
                {
                    ui.ctx().open_url(OpenUrl::new_tab(url));
                }
                ui.add_space(8.0);
            }
            Node::Row { table, head, cells } => {
                let widths = columns(&self.page.tables[*table]);
                let total: f32 = widths.iter().sum();
                let behind = ui.painter().add(egui::Shape::Noop);
                let r = ui.horizontal_top(|ui| {
                    let left = ui.cursor().left();
                    let mut x = left;
                    for (cell, w) in cells.iter().zip(&widths) {
                        ui.add_space((x - ui.cursor().left()).max(0.0) + 8.0);
                        ui.vertical(|ui| {
                            ui.add_space(5.0);
                            self.words(ui, cell, if *head { Kind::Heading(6) } else { Kind::Normal }, w - 16.0);
                            ui.add_space(5.0);
                        });
                        x += w;
                    }
                    ui.add_space((left + total - ui.cursor().left()).max(0.0));
                });
                let rect = r.response.rect;
                if *head {
                    ui.painter().set(behind, egui::Shape::rect_filled(rect, 0.0, p.hover));
                }
                ui.painter().hline(rect.x_range(), rect.bottom(), Stroke::new(1.0_f32, p.border));
                if !matches!(self.page.nodes.get(i + 1), Some(Node::Row { table: next, .. }) if next == table) {
                    ui.add_space(12.0);
                }
            }
        }
    }

    /// Um texto com estilos. Clicar em um link abre o navegador.
    fn words(&self, ui: &mut Ui, spans: &[Span], kind: Kind, width: f32) {
        let p = pal(ui);
        let strongest = ui.visuals().strong_text_color();
        let mut job = LayoutJob::default();
        job.wrap.max_width = width;
        for s in spans {
            job.append(&s.text, 0.0, format(&s.style, kind, p, strongest));
        }
        if spans.is_empty() || (spans.len() == 1 && spans[0].text.is_empty()) {
            job.append(" ", 0.0, format(&Style::default(), kind, p, strongest));
        }
        let galley = ui.fonts_mut(|f| f.layout_job(job));
        let links = spans.iter().any(|s| s.style.link.is_some());
        let mut label = Label::new(galley.clone());
        if links {
            label = label.sense(Sense::click());
        }
        let r = ui.add(label);
        let Some(at) = r.hover_pos().filter(|_| links) else { return };
        let at = at - r.rect.min;
        if !galley.rows.iter().any(|row| row.rect().contains(at.to_pos2())) {
            return;
        }
        let chars = galley.cursor_from_pos(at).index;
        let byte = galley.text().char_indices().nth(chars).map_or(galley.text().len(), |(i, _)| i);
        let hit = page::parts(spans).into_iter().find(|(range, _)| range.contains(&byte)).and_then(|(_, s)| s.link);
        let Some(link) = hit.and_then(|l| self.page.links.get(l)) else { return };
        let url = page::resolve(&self.from, link);
        let r = r.on_hover_text(url.as_ref().map_or(link.as_str(), |u| u.as_str()));
        if let Some(url) = url {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            if r.clicked() {
                ui.ctx().open_url(OpenUrl::new_tab(url));
            }
        }
    }
}

fn format(s: &Style, kind: Kind, p: &super::theme::Palette, strongest: Color32) -> TextFormat {
    let font = match kind {
        _ if s.code => mono(13.0),
        Kind::Code | Kind::Plain => mono(13.0),
        Kind::Heading(n) => FontId::proportional([24.0, 20.0, 17.0, 15.0, 14.0, 14.0][usize::from(n.clamp(1, 6)) - 1]),
        Kind::Normal => FontId::proportional(14.0),
    };
    let strong = s.bold || matches!(kind, Kind::Heading(_));
    // Não há fonte em negrito: como no resto do app, o destaque é a cor mais forte.
    let color = match () {
        _ if s.link.is_some() => p.blue,
        _ if strong => strongest,
        _ => p.text,
    };
    TextFormat {
        font_id: font,
        color,
        italics: s.italic,
        background: if s.code { p.hover } else { Color32::TRANSPARENT },
        underline: if s.link.is_some() { Stroke::new(1.0_f32, p.blue.gamma_multiply(0.5)) } else { Stroke::NONE },
        strikethrough: if s.strike { Stroke::new(1.0_f32, color) } else { Stroke::NONE },
        line_height: (kind == Kind::Normal).then_some(20.0),
        ..Default::default()
    }
}

fn columns(chars: &[usize]) -> Vec<f32> {
    chars.iter().map(|n| (*n as f32 * 7.6 + 22.0).clamp(48.0, 340.0)).collect()
}

/// Altura provável, até o bloco aparecer e ser medido.
fn guess(node: &Node, width: f32) -> f32 {
    let lines = |spans: &[Span], width: f32| {
        let text: String = spans.iter().map(|s| s.text.as_str()).collect();
        text.split('\n').map(|l| (l.chars().count() as f32 * 7.0 / width).ceil().max(1.0)).sum::<f32>()
    };
    match node {
        Node::Text { kind: Kind::Plain, spans, .. } => lines(spans, width) * 15.0,
        Node::Text { spans, .. } => lines(spans, width) * 20.0 + 8.0,
        Node::Image { .. } => 28.0,
        Node::Row { cells, .. } => cells.iter().map(|c| lines(c, 300.0)).fold(1.0, f32::max) * 20.0 + 10.0,
        Node::Rule => 17.0,
    }
}

/// `None` se não é uma imagem que o app saiba ler.
pub fn texture(ctx: &egui::Context, bytes: &[u8]) -> Option<TextureHandle> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    let mut picture = reader.decode().ok()?;
    let most = ctx.input(|i| i.max_texture_side).min(4096) as u32;
    if picture.width() > most || picture.height() > most {
        picture = picture.thumbnail(most, most);
    }
    let picture = picture.to_rgba8();
    let size = [picture.width() as usize, picture.height() as usize];
    let pixels = egui::ColorImage::from_rgba_unmultiplied(size, picture.as_raw());
    Some(ctx.load_texture("imagem", pixels, egui::TextureOptions::LINEAR))
}

pub fn picture(ui: &mut Ui, t: &TextureHandle, width: f32) -> egui::Response {
    let size = t.size_vec2();
    let size = size * (width / size.x).min(1.0);
    ui.add(egui::Image::new((t.id(), size)).sense(Sense::click()))
}
