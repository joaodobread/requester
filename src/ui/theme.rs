use egui::{Color32, Context, CornerRadius, FontFamily, FontId, Margin, Stroke, TextStyle, Visuals};

#[derive(Clone, Copy, PartialEq)]
pub struct Palette {
    pub bg: Color32,
    pub panel: Color32,
    pub field: Color32,
    pub hover: Color32,
    pub border: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
    pub selection: Color32,
    pub green: Color32,
    pub blue: Color32,
    pub purple: Color32,
    pub orange: Color32,
    pub red: Color32,
    pub known: Color32,
}

const fn c(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

const DARK: Palette = Palette {
    bg: c(0x15171c),
    panel: c(0x1b1e25),
    field: c(0x101216),
    hover: c(0x262a33),
    border: c(0x2d323d),
    text: c(0xd9dde5),
    muted: c(0x8b93a3),
    accent: c(0xe8a657),
    on_accent: c(0x20160a),
    selection: c(0x3d4453),
    green: c(0x7cc88d),
    blue: c(0x73b1f2),
    purple: c(0xc59af0),
    orange: c(0xe8a657),
    red: c(0xf07b7b),
    known: c(0x5fd0c5),
};

const LIGHT: Palette = Palette {
    bg: c(0xffffff),
    panel: c(0xf5f5f3),
    field: c(0xffffff),
    hover: c(0xe9e8e4),
    border: c(0xd8d6d0),
    text: c(0x23262d),
    muted: c(0x666c78),
    accent: c(0xa85f0c),
    on_accent: c(0xffffff),
    selection: c(0xf3dcbd),
    green: c(0x1f7a3a),
    blue: c(0x1d62b5),
    purple: c(0x7b3fb5),
    orange: c(0xa85f0c),
    red: c(0xc03434),
    known: c(0x0c7a70),
};

pub fn palette(dark: bool) -> &'static Palette {
    if dark { &DARK } else { &LIGHT }
}

impl Palette {
    pub fn method(&self, method: &str) -> Color32 {
        match method {
            "GET" => self.green,
            "POST" => self.orange,
            "PUT" | "PATCH" => self.blue,
            "DELETE" => self.red,
            _ => self.purple,
        }
    }

    pub fn status(&self, code: u16) -> Color32 {
        match code {
            0 | 100..=299 => self.green, // 0 é o OK do gRPC
            300..=399 => self.blue,
            400..=499 => self.orange,
            _ => self.red,
        }
    }
}

pub fn mono(size: f32) -> FontId {
    FontId::new(size, FontFamily::Monospace)
}

pub fn apply(ctx: &Context, dark: bool) {
    ctx.add_font(egui::epaint::text::FontInsert::new(
        "phosphor",
        egui_phosphor::Variant::Regular.font_data(),
        vec![egui::epaint::text::InsertFontFamily { family: FontFamily::Proportional, priority: egui::epaint::text::FontPriority::Lowest }],
    ));
    let p = palette(dark);
    let mut v = if dark { Visuals::dark() } else { Visuals::light() };
    v.override_text_color = Some(p.text);
    v.weak_text_color = Some(p.muted);
    v.panel_fill = p.bg;
    v.window_fill = p.panel;
    v.window_stroke = Stroke::new(1.0_f32, p.border);
    v.extreme_bg_color = p.field;
    v.text_edit_bg_color = Some(p.field);
    v.faint_bg_color = p.panel;
    v.hyperlink_color = p.blue;
    v.warn_fg_color = p.orange;
    v.error_fg_color = p.red;
    v.selection.bg_fill = p.selection;
    v.selection.stroke = Stroke::new(1.0_f32, p.accent);
    v.window_corner_radius = CornerRadius::same(10);
    v.menu_corner_radius = CornerRadius::same(8);
    let w = &mut v.widgets;
    w.noninteractive.bg_stroke = Stroke::new(1.0_f32, p.border);
    w.noninteractive.fg_stroke = Stroke::new(1.0_f32, p.text);
    for (state, fill, stroke) in [
        (&mut w.inactive, p.hover, p.border),
        (&mut w.hovered, p.border, p.muted),
        (&mut w.active, p.selection, p.accent),
        (&mut w.open, p.hover, p.border),
    ] {
        state.weak_bg_fill = fill;
        state.bg_fill = fill;
        state.bg_stroke = Stroke::new(1.0_f32, stroke);
        state.fg_stroke = Stroke::new(1.0_f32, p.text);
        state.corner_radius = CornerRadius::same(6);
        state.expansion = 0.0;
    }
    ctx.set_theme(if dark { egui::Theme::Dark } else { egui::Theme::Light });
    // Pinta também a barra da janela, que senão seguiria o tema do sistema.
    ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(if dark { egui::SystemTheme::Dark } else { egui::SystemTheme::Light }));
    ctx.all_styles_mut(|s| {
        s.visuals = v.clone();
        s.spacing.item_spacing = egui::vec2(8.0, 6.0);
        s.spacing.button_padding = egui::vec2(10.0, 5.0);
        s.spacing.interact_size.y = 28.0;
        s.spacing.menu_margin = Margin::same(6);
        s.spacing.window_margin = Margin::same(16);
        s.interaction.tooltip_delay = 0.35;
        for (style, size) in
            [(TextStyle::Body, 14.0), (TextStyle::Button, 14.0), (TextStyle::Small, 12.0), (TextStyle::Heading, 18.0)]
        {
            s.text_styles.insert(style, FontId::new(size, FontFamily::Proportional));
        }
        s.text_styles.insert(TextStyle::Monospace, mono(13.0));
    });
}
