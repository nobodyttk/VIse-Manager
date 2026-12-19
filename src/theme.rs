//! Identidade visual do Vice Mods: o fundo `waves` de activity.wtf sobre a paleta de
//! Grand Theft Auto VI — céu de Miami ao entardecer, tipografia condensada e um único
//! laranja de destaque em cima do azul-petróleo.
//!
//! Este módulo só cuida de aparência: nada aqui lê ou altera a instalação do jogo.

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Painter,
    Rect, Stroke, TextStyle, Vec2, Visuals,
};
use std::sync::Arc;

use eframe::egui::epaint::text::VariationCoords as VarCoords;

use crate::waves;

// ── Paleta ───────────────────────────────────────────────────────────────────

/// Azul-petróleo do fundo, como o do Grady.
pub const INK: Color32 = Color32::from_rgb(8, 14, 26);
/// Cartão principal das colunas.
pub const PANEL: Color32 = Color32::from_rgb(18, 26, 40);
/// Cartões internos, campos e botões.
pub const SURFACE: Color32 = Color32::from_rgb(25, 35, 52);
pub const SURFACE_HI: Color32 = Color32::from_rgb(34, 46, 68);
/// Traço de 1 px que separa camadas.
pub const HAIRLINE: Color32 = Color32::from_rgb(45, 60, 84);
/// O destaque único da interface: o laranja de activity.wtf.
pub const ACCENT: Color32 = Color32::from_rgb(255, 107, 26);
pub const ACCENT_HI: Color32 = Color32::from_rgb(255, 140, 66);
pub const ON_ACCENT: Color32 = Color32::from_rgb(17, 17, 19);
pub const TEXT: Color32 = Color32::from_rgb(238, 243, 251);
pub const MUTED: Color32 = Color32::from_rgb(150, 166, 190);
pub const SUCCESS: Color32 = Color32::from_rgb(61, 220, 132);
pub const WARNING: Color32 = Color32::from_rgb(232, 176, 74);
pub const DANGER: Color32 = Color32::from_rgb(255, 99, 105);

/// Tinta das ondas: o branco-azulado de `--f5-text`, como no site.
const WAVE_INK: Color32 = Color32::from_rgb(230, 238, 250);
/// Opacidade das ondas. O site usa `waves (.14) × :before (.6)`, discreto demais para um
/// app de desktop; aqui a textura fica legível e os cartões escurecem o conteúdo.
const WAVE_ALPHA: f32 = 0.92;
/// Véu sobre o fundo: translúcido o bastante para as ondas aparecerem nos vãos entre
/// as colunas e no cabeçalho, escuro o suficiente para o texto continuar legível.
const VEIL: Color32 = Color32::from_rgba_premultiplied(4, 8, 15, 186);

// ── Medidas ──────────────────────────────────────────────────────────────────

pub const RADIUS: u8 = 4;
/// Altura de botão e campo.
pub const CONTROL_H: f32 = 32.0;
pub const SIDEBAR_W: f32 = 336.0;
pub const DETAIL_W: f32 = 392.0;
pub const PAGE_MARGIN: f32 = 20.0;
/// Distância entre as colunas da biblioteca.
pub const GUTTER: f32 = 12.0;
/// Preenchimento interno dos cartões.
pub const CARD_PAD: f32 = 14.0;

pub fn with_alpha(color: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
}

// ── Fontes ───────────────────────────────────────────────────────────────────

pub const DISPLAY: &str = "Bahnschrift Display";
pub const LABEL: &str = "Bahnschrift Label";

/// Registra a fonte variável do Windows em duas famílias: larga e pesada para títulos,
/// média e um pouco mais estreita para rótulos. O corpo continua na fonte padrão do
/// egui, que é a mais legível em texto pequeno. Pesos extras vão nas `coords` do
/// `TextFormat` (ver `ui::label_format`).
pub fn install_fonts(context: &egui::Context) {
    let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\bahnschrift.ttf") else {
        return;
    };
    let bytes: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(bytes);
    let mut fonts = FontDefinitions::default();
    let mut display = FontData::from_blob(bytes.clone(), 0);
    display.tweak.coords = VarCoords::new([(b"wght", 700.0), (b"wdth", 112.0)]);
    let mut label = FontData::from_blob(bytes, 0);
    label.tweak.coords = VarCoords::new([(b"wght", 600.0), (b"wdth", 96.0)]);
    fonts.font_data.insert(DISPLAY.into(), Arc::new(display));
    fonts.font_data.insert(LABEL.into(), Arc::new(label));
    for name in [DISPLAY, LABEL] {
        fonts
            .families
            .insert(FontFamily::Name(name.into()), vec![name.to_owned()]);
    }
    context.set_fonts(fonts);
}

/// Fonte de título e de rótulo, em caixa alta.
pub fn display(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(DISPLAY.into()))
}

/// Rótulos de navegação, de seção e de botão usam a mesma família do título.
pub fn label(size: f32) -> FontId {
    display(size)
}

pub fn small(context: &egui::Context) -> FontId {
    FontId::new(text_size(context, TextStyle::Small), FontFamily::Proportional)
}

pub fn mono(size: f32) -> FontId {
    FontId::new(size, FontFamily::Monospace)
}

fn text_size(context: &egui::Context, style: TextStyle) -> f32 {
    context
        .style_of(egui::Theme::Dark)
        .text_styles
        .get(&style)
        .map_or(14.0, |font| font.size)
}

// ── Estilo global ────────────────────────────────────────────────────────────

pub fn apply(context: &egui::Context) {
    let mut visuals = Visuals::dark();
    visuals.panel_fill = Color32::TRANSPARENT;
    visuals.window_fill = PANEL;
    visuals.extreme_bg_color = INK;
    visuals.text_edit_bg_color = Some(Color32::from_rgb(10, 18, 32));
    visuals.faint_bg_color = SURFACE;
    visuals.override_text_color = Some(TEXT);
    visuals.hyperlink_color = ACCENT;
    visuals.warn_fg_color = WARNING;
    visuals.error_fg_color = DANGER;
    visuals.window_stroke = Stroke::new(1.0, HAIRLINE);
    visuals.window_corner_radius = CornerRadius::same(RADIUS);
    visuals.window_shadow = egui::Shadow {
        offset: [0, 16],
        blur: 40,
        spread: 4,
        color: Color32::from_black_alpha(150),
    };
    visuals.popup_shadow = visuals.window_shadow;
    visuals.menu_corner_radius = CornerRadius::same(RADIUS);
    visuals.selection.bg_fill = with_alpha(ACCENT, 60);
    visuals.selection.stroke = Stroke::new(1.0, ACCENT);

    let widgets = &mut visuals.widgets;
    for state in [
        &mut widgets.noninteractive,
        &mut widgets.inactive,
    ] {
        state.bg_fill = SURFACE;
        state.weak_bg_fill = SURFACE;
        state.bg_stroke = Stroke::new(1.0, HAIRLINE);
        state.fg_stroke = Stroke::new(1.0, TEXT);
        state.corner_radius = CornerRadius::same(RADIUS);
    }
    for state in [&mut widgets.hovered, &mut widgets.active] {
        state.bg_fill = SURFACE_HI;
        state.weak_bg_fill = SURFACE_HI;
        state.bg_stroke = Stroke::new(1.0, with_alpha(ACCENT, 190));
        state.fg_stroke = Stroke::new(1.0, TEXT);
        state.corner_radius = CornerRadius::same(RADIUS);
    }
    widgets.open = widgets.active.clone();

    context.set_visuals(visuals);
    context.style_mut_of(egui::Theme::Dark, |style| {
        style.spacing.item_spacing = Vec2::new(10.0, 10.0);
        style.spacing.button_padding = Vec2::new(12.0, 5.0);
        style.spacing.interact_size.y = CONTROL_H;
        style.spacing.scroll = egui::style::ScrollStyle::solid();
        style.spacing.scroll.bar_width = 6.0;
        style.text_styles = [
            (TextStyle::Heading, FontId::new(20.0, FontFamily::Proportional)),
            (TextStyle::Body, FontId::new(13.5, FontFamily::Proportional)),
            (TextStyle::Monospace, mono(11.5)),
            (TextStyle::Button, FontId::new(13.0, FontFamily::Proportional)),
            (TextStyle::Small, FontId::new(11.5, FontFamily::Proportional)),
        ]
        .into();
    });
}

// ── Fundo `waves` ────────────────────────────────────────────────────────────

/// Pinta a tela inteira com o fundo `data-f5-bg="waves"`: as 22 curvas de 1,4 px do
/// SVG, com a opacidade progressiva original. Como o site faz com `preserveAspectRatio`
/// `slice` e `mask-repeat`, a textura cobre a janela uma vez e as bordas incompletas
/// ficam escondidas pelo véu.
pub fn paint_backdrop(painter: &Painter, screen: Rect) {
    let screen = screen.intersect(painter.clip_rect());
    if !screen.is_positive() {
        return;
    }
    painter.rect_filled(screen, 0, INK);
    let (tile_w, tile_h) = waves::VIEWPORT;
    // Uma única cópia da textura, ampliada em proporção (as ondas ficam mais espaçadas
    // que no site) e ancorada no canto: as curvas atravessam o cabeçalho de canto a canto
    // em vez de ficarem isoladas atrás de uma coluna.
    let scale = (screen.width() / tile_w).max(screen.height() / tile_h) * 1.35;
    let offset = screen.min - Vec2::new(tile_w * scale * 0.30, tile_h * scale * 0.26);
    let mut points = Vec::with_capacity(85);
    for wave in waves::WAVES {
        let alpha = (wave.opacity * WAVE_ALPHA * 255.0).round() as u8;
        if alpha == 0 {
            continue;
        }
        points.clear();
        points.extend(
            wave
                .points
                .iter()
                .map(|(x, y)| offset + Vec2::new(x * scale, y * scale)),
        );
        painter.add(egui::Shape::line(
            points.clone(),
            Stroke::new(wave.width * scale.max(1.0), with_alpha(WAVE_INK, alpha)),
        ));
    }
    painter.rect_filled(screen, 0, VEIL);
}
