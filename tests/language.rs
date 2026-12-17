//! Em um processo próprio: o idioma vale para o processo inteiro.

use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use requester::i18n::Lang;
use requester::model::Workspace;
use requester::ui::App;

fn click(h: &mut Harness<App>, label: &str) {
    h.get_all_by_label(label).next().unwrap().click();
    h.run_steps(5);
}

#[test]
fn english_by_default_and_switches_at_once() {
    let dir = std::env::temp_dir().join(format!("requester-lang-{}", uuid::Uuid::new_v4()));
    let open = || {
        let app = App::new(&dir).unwrap();
        let mut h = Harness::builder().with_size([1240.0, 800.0]).build_state(|ctx, app: &mut App| app.ui(ctx), app);
        h.run_steps(4);
        h
    };
    let mut h = open();
    assert!(h.query_by_label("New request").is_some() && h.query_by_label("Nova request").is_none());
    click(&mut h, "Settings");
    let combo = h.get_all_by_role(Role::ComboBox).find(|n| n.accesskit_node().value().as_deref() == Some("English")).unwrap();
    combo.click();
    h.run_steps(5);
    click(&mut h, "Português (Brasil)");
    assert!(h.query_by_label("Nova request").is_some() && h.query_by_label("Verificar certificados TLS").is_some());
    if let Ok(dir) = std::env::var("REQUESTER_SHOTS") {
        h.render().unwrap().save(format!("{dir}/idioma.png")).unwrap();
    }
    h.state_mut().save_now();
    drop(h);
    // Continua depois de reabrir.
    let saved: Workspace = serde_json::from_slice(&std::fs::read(dir.join("workspace.json")).unwrap()).unwrap();
    assert_eq!(saved.settings.language, Lang::Pt);
    let h = open();
    assert!(h.query_by_label("Importar arquivo…").is_some());
    drop(h);
    std::fs::remove_dir_all(dir).unwrap();
}
