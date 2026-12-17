#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use requester::{storage, trf, ui::Window};

fn main() -> eframe::Result {
    let dir = storage::default_dir();
    if std::env::args().nth(1).as_deref() == Some("mcp") {
        requester::mcp::run(dir);
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("test") {
        std::process::exit(requester::terminal::test(&dir, std::env::args().skip(2)));
    }
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/requester.png")).expect("assets/requester.png");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Requester")
            .with_app_id("requester")
            .with_icon(icon)
            .with_inner_size([1240.0, 800.0])
            .with_min_inner_size([820.0, 520.0]),
        ..Default::default()
    };
    eframe::run_native(
        "requester",
        options,
        Box::new(move |_| {
            let app = Window::new(&dir).map_err(|e| trf!("Could not open the data in {}: {e}", "Não foi possível abrir os dados em {}: {e}", dir.display()))?;
            Ok(Box::new(app))
        }),
    )
}
