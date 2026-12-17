//! Confere se as telas seguem `docs/ui.md`. Uma exceção leva `// guideline: motivo` na linha.

use std::path::Path;

#[test]
fn screens_use_the_kit() {
    let rules = [
        ("primary_button(", "kit::primary"),
        ("ComboBox::from_id_salt", "kit::combo"),
        ("TextEdit::singleline", "kit::field or kit::search"),
        ("selectable_label(", "kit::tab, kit::toggle or kit::choice"),
        (".frame(false)", "kit::icon_button or kit::row"),
        ("ui.heading(", "kit::title"),
        (".heading()", "kit::title"),
        ("ui.set_width(4", "kit::width"),
        ("ui.set_width(5", "kit::width"),
        ("ui.set_width(6", "kit::width"),
        ("Color32::from_rgb", "theme::Palette"),
    ];
    let mut wrong = vec![];
    for f in std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ui")).unwrap() {
        let path = f.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if ["kit.rs", "theme.rs", "llm.rs"].contains(&name.as_str()) {
            continue;
        }
        for (i, line) in std::fs::read_to_string(&path).unwrap().lines().enumerate() {
            if line.trim_start().starts_with("//") || line.contains("guideline:") {
                continue;
            }
            for (bad, good) in rules {
                if line.contains(bad) {
                    wrong.push(format!("{name}:{}: {bad} -> {good}", i + 1));
                }
            }
            // Setas, formas, sinais e emojis: ícones vêm da Phosphor.
            let glyph = |c: char| matches!(c as u32, 0x2190..=0x21ff | 0x2300..=0x27bf | 0x2b00..=0x2bff | 0x1f000..=0x1faff);
            if let Some(c) = line.chars().find(|c| glyph(*c)) {
                wrong.push(format!("{name}:{}: {c} -> kit::icon", i + 1));
            }
        }
    }
    assert!(wrong.is_empty(), "see docs/ui.md\n{}", wrong.join("\n"));
}
