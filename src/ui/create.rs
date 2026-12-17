//! Modal “Novo”: o único lugar de onde se cria algo.

use super::kit::{self, CONTROL, Size, icon};
use super::widgets::pal;
use super::{Action, NewKind};
use crate::model::Workspace;
use egui::{Align2, CornerRadius, FontId, Rect, Sense, Stroke, StrokeKind, Ui, WidgetInfo, WidgetType, pos2, vec2};
use uuid::Uuid;

pub fn dialog(ui: &mut Ui, ws: &Workspace, parent: Option<Uuid>, focus: &mut bool, actions: &mut Vec<Action>, close: &mut bool) {
    kit::width(ui, Size::M);
    let title = match parent.and_then(|id| ws.node(id)) {
        Some(n) => trf!("New in “{}”", "Novo em “{}”", n.name()),
        None => tr!("New", "Novo").to_owned(),
    };
    kit::title(ui, &title, close);
    let groups = [
        (
            tr!("Request", "Request"),
            vec![
                (icon::GLOBE, "HTTP", tr!("REST and any HTTP call", "REST e qualquer chamada HTTP"), Action::New(parent, NewKind::Http)),
                (icon::GRAPH, "GraphQL", tr!("Explore and query a schema", "Explorar e consultar"), Action::New(parent, NewKind::GraphQl)),
                (icon::PLUGS_CONNECTED, "WebSocket", tr!("Live messages both ways", "Mensagens ao vivo"), Action::New(parent, NewKind::WebSocket)),
                (icon::SHARE_NETWORK, "gRPC", tr!("Call a Protobuf service", "Chamar um serviço Protobuf"), Action::New(parent, NewKind::Grpc)),
            ],
        ),
        (
            tr!("Organize", "Organizar"),
            vec![
                (icon::FOLDER, tr!("Folder", "Pasta"), tr!("Group requests that share settings", "Juntar requests com as mesmas configurações"), Action::NewFolder(parent, None)),
                (icon::BRACKETS_CURLY, tr!("Environment", "Ambiente"), tr!("Variables for local, staging, production…", "Variáveis para local, homologação, produção…"), Action::NewEnvironment),
                (icon::FLASK, tr!("Test suite", "Suíte de testes"), tr!("Run several requests and check them", "Rodar várias requests e conferir"), Action::NewSuite),
            ],
        ),
        (
            tr!("Import", "Importar"),
            vec![
                (icon::TERMINAL_WINDOW, "cURL", tr!("From a copied command", "De um comando copiado"), Action::ImportCurl),
                (icon::FILE_ARROW_DOWN, tr!("File", "Arquivo"), "Swagger, Postman, Insomnia, .proto", Action::ImportFile),
                (icon::LINK, "Swagger", tr!("From the address of the API", "Do endereço da API"), Action::AskImportUrl),
            ],
        ),
    ];
    for (name, cards) in groups {
        kit::section(ui, name);
        ui.horizontal(|ui| {
            let n = cards.len() as f32;
            let width = (ui.available_width() - (n - 1.0) * ui.spacing().item_spacing.x) / n;
            for (icon, title, about, action) in cards {
                if card(ui, width, icon, title, about, std::mem::take(focus)) {
                    actions.push(action);
                    *close = true;
                }
            }
        });
        ui.add_space(4.0);
    }
}

fn card(ui: &mut Ui, width: f32, icon: &str, title: &str, about: &str, focus: bool) -> bool {
    let p = pal(ui);
    let (rect, r) = ui.allocate_exact_size(vec2(width, CONTROL * 2.0 + 12.0), Sense::click());
    r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, title));
    if focus {
        r.request_focus();
    }
    let round = CornerRadius::same(8);
    let lit = r.hovered() || r.has_focus();
    ui.painter().rect_filled(rect, round, if lit { p.hover } else { p.field });
    ui.painter().rect_stroke(rect, round, Stroke::new(1.0_f32, if r.has_focus() { p.accent } else { p.border }), StrokeKind::Inside);
    let color = kit::kind_color(p, icon);
    let side = Rect::from_min_size(rect.min, vec2(44.0, rect.height()));
    ui.painter().text(side.center(), Align2::CENTER_CENTER, icon, FontId::proportional(24.0), color);
    let text = ui.painter().layout(about.to_owned(), FontId::proportional(12.0), p.muted, width - 54.0);
    let top = rect.center().y - (20.0 + text.size().y) / 2.0;
    kit::cut_text(ui, pos2(side.right(), top + 9.0), rect.right() - 8.0, title, 14.0, p.text);
    ui.painter().galley(pos2(side.right(), top + 20.0), text, p.muted);
    r.clicked()
}
