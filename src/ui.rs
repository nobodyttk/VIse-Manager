//! Widgets desenhados à mão para a identidade visual: botões, campos, abas, linhas da
//! biblioteca, selos e caixas de aviso. Nada aqui muda o comportamento do app — o
//! evento é `clicked()` como em qualquer botão do egui.

use eframe::egui::{
    self, Color32, CornerRadius, CursorIcon, Pos2, Rect, Response, RichText, ScrollArea, Sense,
    Stroke, StrokeKind, TextEdit, Ui, UiBuilder, Vec2,
};

use crate::theme::{self, ACCENT, ACCENT_HI, DANGER, HAIRLINE, INK, MUTED, ON_ACCENT, SURFACE, TEXT};

/// `TextFormat` na fonte condensada, com o peso vindo das coordenadas variáveis.
pub fn label_format(size: f32, weight: f32, color: Color32) -> egui::TextFormat {
    egui::TextFormat {
        font_id: theme::label(size),
        color,
        coords: egui::epaint::text::VariationCoords::new([(b"wght", weight)]),
        ..Default::default()
    }
}

/// Peso visual do botão. Cada tela tem um só `Primary`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Primary,
    Default,
    Danger,
}

impl Kind {
    fn colors(self, hovered: bool) -> (Color32, Color32, Stroke) {
        match self {
            Self::Primary => {
                let fill = if hovered { ACCENT_HI } else { ACCENT };
                (fill, ON_ACCENT, Stroke::new(1.0, fill))
            }
            Self::Danger => {
                let fill = if hovered {
                    theme::with_alpha(DANGER, 30)
                } else {
                    SURFACE
                };
                (
                    fill,
                    DANGER,
                    Stroke::new(1.0, theme::with_alpha(DANGER, 130)),
                )
            }
            Self::Default => {
                let fill = if hovered { theme::SURFACE_HI } else { SURFACE };
                let stroke = if hovered {
                    Stroke::new(1.0, theme::with_alpha(ACCENT, 190))
                } else {
                    Stroke::new(1.0, HAIRLINE)
                };
                (fill, TEXT, stroke)
            }
        }
    }
}

fn disabled() -> (Color32, Color32, Stroke) {
    (
        theme::with_alpha(SURFACE, 120),
        theme::with_alpha(MUTED, 150),
        Stroke::new(1.0, theme::with_alpha(HAIRLINE, 120)),
    )
}

/// Botão com altura fixa e rótulo na fonte condensada, em caixa alta. `width` NaN
/// significa "do tamanho do texto".
pub fn button(ui: &mut Ui, label: &str, kind: Kind, enabled: bool, width: f32) -> Response {
    let label = crate::i18n::t(label);
    let galley = ui.painter().layout_no_wrap(
        label.to_owned(),
        theme::label(12.0),
        if enabled { TEXT } else { MUTED },
    );
    let width = if width.is_finite() {
        width
    } else {
        galley.size().x + 26.0
    };
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, theme::CONTROL_H), Sense::hover());
    let response = ui.interact(rect, ui.scope_id().with(("button", label.as_str())), Sense::click());
    let hovered = enabled && response.hovered();
    ui.ctx().set_cursor_icon(if hovered {
        CursorIcon::PointingHand
    } else {
        CursorIcon::Default
    });
    let (fill, text, stroke) = if enabled {
        kind.colors(hovered)
    } else {
        disabled()
    };
    let painter = ui.painter();
    painter.rect(rect, CornerRadius::same(theme::RADIUS), fill, stroke, StrokeKind::Inside);
    if enabled && kind == Kind::Primary && hovered {
        // Um halo discreto para o laranja parecer aceso, como um letreiro de motel.
        painter.rect_stroke(
            rect.expand(2.0),
            CornerRadius::same(theme::RADIUS + 2),
            Stroke::new(1.0, theme::with_alpha(ACCENT, 70)),
            StrokeKind::Outside,
        );
    }
    let galley = painter.layout_no_wrap(label.to_owned(), theme::label(12.0), text);
    painter.galley(rect.center() - galley.size() * 0.5, galley, text);
    response
}

/// Botão de largura inteira e rótulo maior, para a ação principal da coluna.
pub fn big_button(ui: &mut Ui, label: &str, kind: Kind) -> Response {
    let label = crate::i18n::t(label);
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), 46.0),
        Sense::hover(),
    );
    let response = ui.interact(rect, ui.scope_id().with(("big", label.as_str())), Sense::click());
    let hovered = response.hovered();
    ui.ctx().set_cursor_icon(if hovered {
        CursorIcon::PointingHand
    } else {
        CursorIcon::Default
    });
    let (fill, text, stroke) = kind.colors(hovered);
    let painter = ui.painter();
    painter.rect(rect, CornerRadius::same(theme::RADIUS), fill, stroke, StrokeKind::Inside);
    let galley = painter.layout_no_wrap(label.to_owned(), theme::label(15.0), text);
    painter.galley(rect.center() - galley.size() * 0.5, galley, text);
    response
}

/// Campo de busca com a lupa desenhada à esquerda.
pub fn search(ui: &mut Ui, text: &mut String) -> Response {
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), theme::CONTROL_H),
        Sense::hover(),
    );
    let painter = ui.painter();
    painter.rect(
        rect,
        CornerRadius::same(theme::RADIUS),
        INK,
        Stroke::new(1.0, HAIRLINE),
        StrokeKind::Inside,
    );
    let center = Pos2::new(rect.left() + 16.0, rect.center().y - 1.0);
    painter.circle_stroke(center, 4.5, Stroke::new(1.3, MUTED));
    painter.line_segment(
        [center + Vec2::new(3.4, 3.4), center + Vec2::new(7.0, 7.0)],
        Stroke::new(1.3, MUTED),
    );
    let inner = Rect::from_min_max(
        Pos2::new(rect.left() + 31.0, rect.top() + 6.0),
        Pos2::new(rect.right() - 6.0, rect.bottom() - 6.0),
    );
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(inner)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    child.add(
        TextEdit::singleline(text)
            .hint_text(RichText::new(crate::i18n::t("Buscar mod ou arquivo")).color(MUTED))
            .frame(egui::Frame::NONE)
            .margin(egui::Margin::ZERO)
            .desired_width(inner.width()),
    )
}

/// Aba de navegação: caixa alta, com contador em laranja; a ativa fica em branco com
/// um traço laranja embaixo.
pub fn tab(ui: &mut Ui, label: &str, count: usize, active: bool) -> Response {
    let label = crate::i18n::t(label);
    let label = label.as_str();
    let label_width = ui
        .painter()
        .layout_no_wrap(label.to_owned(), theme::label(13.5), TEXT)
        .size()
        .x;
    let width = label_width + if count > 0 { 28.0 } else { 0.0 };
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 44.0), Sense::hover());
    let response = ui.interact(rect, ui.scope_id().with(("tab", label)), Sense::click());
    ui.ctx().set_cursor_icon(if response.hovered() {
        CursorIcon::PointingHand
    } else {
        CursorIcon::Default
    });
    let color = if active {
        TEXT
    } else if response.hovered() {
        theme::with_alpha(TEXT, 200)
    } else {
        MUTED
    };
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), theme::label(13.5), color);
    let height = galley.size().y;
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(Rect::from_min_size(
                Pos2::new(rect.left(), rect.center().y - height * 0.5),
                galley.size(),
            ))
            .layout(egui::Layout::left_to_right(egui::Align::Min)),
    );
    let label_response = child.add(egui::Label::new(galley).selectable(true));
    let mut result = response.union(label_response);
    if count > 0 {
        let counter = ui
            .painter()
            .layout_no_wrap(format!("{count}"), theme::label(11.5), ACCENT);
        let mut child = ui.new_child(
            UiBuilder::new()
                .max_rect(Rect::from_min_size(
                    Pos2::new(rect.left() + label_width + 8.0, rect.center().y - counter.size().y * 0.5),
                    counter.size(),
                ))
                .layout(egui::Layout::left_to_right(egui::Align::Min)),
        );
        let counter_response = child.add(egui::Label::new(counter).selectable(true));
        result = result.union(counter_response);
    }
    if active {
        ui.painter().rect_filled(
            Rect::from_min_size(
                Pos2::new(rect.left(), rect.bottom() - 2.0),
                Vec2::new(label_width + if count > 0 { 28.0 } else { 0.0 }, 2.0),
            ),
            0,
            ACCENT,
        );
    }
    result
}

/// Losango de estado desenhado direto no pintor.
pub fn status_dot(painter: &egui::Painter, center: Pos2, color: Color32) {
    let r = 3.2;
    painter.add(egui::Shape::convex_polygon(
        vec![
            Pos2::new(center.x, center.y - r),
            Pos2::new(center.x + r, center.y),
            Pos2::new(center.x, center.y + r),
            Pos2::new(center.x - r, center.y),
        ],
        color,
        Stroke::NONE,
    ));
}

/// Selo de estado inline: losango + rótulo, usado na ficha do mod.
pub fn status_chip(ui: &mut Ui, text: &str, color: Color32) {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_uppercase(), theme::label(10.0), color);
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(galley.size().x + 16.0, galley.size().y),
        Sense::hover(),
    );
    status_dot(ui.painter(), Pos2::new(rect.left() + 4.0, rect.center().y), color);
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(Rect::from_min_size(
                Pos2::new(rect.left() + 14.0, rect.top()),
                galley.size(),
            ))
            .layout(egui::Layout::left_to_right(egui::Align::Min)),
    );
    child.add(egui::Label::new(galley).selectable(true));
}

/// Linha da biblioteca: título em cima, origem e estado embaixo. A selecionada ganha
/// uma faixa laranja à esquerda.
pub fn library_row(
    ui: &mut Ui,
    id: egui::Id,
    title: &str,
    meta: &str,
    status_color: Color32,
    selected: bool,
) -> Response {
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), 50.0),
        Sense::hover(),
    );
    let response = ui.interact(rect, id, Sense::click());
    ui.ctx().set_cursor_icon(if response.hovered() {
        CursorIcon::PointingHand
    } else {
        CursorIcon::Default
    });
    let painter = ui.painter();
    if selected {
        painter.rect_filled(rect, 0, theme::with_alpha(ACCENT, 34));
        painter.rect_filled(
            Rect::from_min_size(rect.left_top(), Vec2::new(2.0, rect.height())),
            0,
            ACCENT,
        );
    } else if response.hovered() {
        painter.rect_filled(rect, 0, theme::with_alpha(TEXT, 12));
    }
    painter.rect_filled(
        Rect::from_min_size(
            Pos2::new(rect.left() + 12.0, rect.bottom() - 0.5),
            Vec2::new(rect.width() - 12.0, 0.5),
        ),
        0,
        theme::with_alpha(HAIRLINE, 140),
    );
    // Uma linha só: corta com reticências em vez de quebrar a lista.
    let max = rect.width() - 44.0;
    let mut shown = title.to_owned();
    let font = theme::label(13.5);
    let fits = |text: &str| {
        ui.painter().layout_no_wrap(text.to_owned(), font.clone(), TEXT).size().x <= max
    };
    if !fits(&shown) {
        while !shown.is_empty() && !fits(&format!("{shown}…")) {
            shown.pop();
        }
        shown.push('…');
    }
    status_dot(painter, Pos2::new(rect.left() + 16.0, rect.center().y - 7.0), status_color);
    let title_color = if selected { TEXT } else { theme::with_alpha(TEXT, 235) };
    let title_galley = painter.layout_no_wrap(shown, font, title_color);
    let meta_galley = painter.layout_no_wrap(meta.to_owned(), theme::label(10.0), MUTED);
    let _ = painter;
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(Rect::from_min_size(
                Pos2::new(rect.left() + 28.0, rect.center().y - 17.0),
                title_galley.size(),
            ))
            .layout(egui::Layout::left_to_right(egui::Align::Min)),
    );
    let title_response = child.add(egui::Label::new(title_galley).selectable(true));
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(Rect::from_min_size(
                Pos2::new(rect.left() + 28.0, rect.center().y + 2.0),
                meta_galley.size(),
            ))
            .layout(egui::Layout::left_to_right(egui::Align::Min)),
    );
    let meta_response = child.add(egui::Label::new(meta_galley).selectable(true));
    // O texto é selecionável, mas continua servindo para clicar na linha.
    response.union(title_response).union(meta_response)
}

/// Rótulo de seção em caixa alta, o mesmo em toda a interface (selecionável).
pub fn section(ui: &mut Ui, text: &str) {
    ui.add(
        egui::Label::new(
            RichText::new(crate::i18n::t(text))
                .font(theme::label(10.0))
                .color(MUTED),
        )
        .selectable(true),
    );
}

/// Selo retangular com borda fina colorida (texto selecionável).
pub fn badge(ui: &mut Ui, text: &str, color: Color32) {
    let text = crate::i18n::t(text);
    let galley = ui
        .painter()
        .layout_no_wrap(text, theme::label(10.0), color);
    let size = galley.size() + Vec2::new(16.0, 6.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter();
    painter.rect(
        rect,
        CornerRadius::same(2),
        theme::with_alpha(color, 18),
        Stroke::new(1.0, theme::with_alpha(color, 110)),
        StrokeKind::Inside,
    );
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(Rect::from_min_size(rect.min + Vec2::new(8.0, 3.0), galley.size()))
            .layout(egui::Layout::left_to_right(egui::Align::Min)),
    );
    child.add(egui::Label::new(galley).selectable(true));
}

/// Caixa de aviso com faixa à esquerda, usada para erros, conflitos e dicas.
pub fn notice(ui: &mut Ui, text: &str, color: Color32) {
    notice_box(ui, text, color, false);
}

pub fn dismissible_notice(ui: &mut Ui, text: &str, color: Color32) -> bool {
    notice_box(ui, text, color, true)
}

fn notice_box(ui: &mut Ui, text: &str, color: Color32, dismissible: bool) -> bool {
    let text = crate::i18n::t(text);
    let width = ui.available_width();
    let close_size = 24.0;
    let close_inset = 8.0;
    let close_width = if dismissible { close_size + close_inset } else { 0.0 };
    let text_width = (width - 24.0 - close_width).max(1.0);
    let galley =
        ui.painter()
            .layout(text, theme::small(ui.ctx()), color, text_width);
    let text_height = galley.size().y;
    let height = (text_height + 16.0).max(if dismissible { close_size + 12.0 } else { 0.0 });
    let (rect, notice) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 0, theme::with_alpha(color, 16));
    painter.rect_filled(
        Rect::from_min_size(rect.left_top(), Vec2::new(2.0, rect.height())),
        0,
        color,
    );
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(Rect::from_min_size(
                rect.min + Vec2::new(12.0, (height - text_height) * 0.5),
                Vec2::new(text_width, text_height),
            ))
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.add(egui::Label::new(galley).selectable(true));
    if !dismissible {
        return false;
    }
    let center = Pos2::new(rect.right() - close_inset - close_size * 0.5, rect.center().y);
    let close = Rect::from_center_size(center, Vec2::splat(close_size));
    let label = crate::i18n::t("Fechar aviso");
    let response = ui.interact(close, notice.id.with("dismiss"), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), &label));
    let highlighted = response.hovered() || response.has_focus();
    let painter = ui.painter();
    painter.rect(
        close,
        CornerRadius::same(4),
        theme::with_alpha(color, if highlighted { 38 } else { 12 }),
        Stroke::new(1.0, if highlighted { color } else { HAIRLINE }),
        StrokeKind::Inside,
    );
    let stroke = Stroke::new(1.5, if highlighted { TEXT } else { color });
    for diagonal in [Vec2::new(3.5, 3.5), Vec2::new(3.5, -3.5)] {
        painter.line_segment([center - diagonal, center + diagonal], stroke);
    }
    response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(label).clicked()
}

/// Texto pequeno com a cor de apoio (selecionável).
pub fn hint(ui: &mut Ui, text: impl Into<String>) -> Response {
    let text = crate::i18n::t(&text.into());
    ui.add(
        egui::Label::new(RichText::new(text).font(theme::small(ui.ctx())).color(MUTED))
            .selectable(true),
    )
}

/// Remove os códigos de cor ANSI que os logs do carregador gravam no arquivo. Eles não
/// renderizam como cor no egui e só atrapalham a leitura; o texto copiado continua
/// sendo o original.
pub fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for next in chars.by_ref() {
                    if ('\u{40}'..='\u{7e}').contains(&next) {
                        break;
                    }
                }
                continue;
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// Caminho de arquivo em monoespaçado pequeno (selecionável).
pub fn path(ui: &mut Ui, text: impl Into<String>, color: Color32) -> Response {
    let text = crate::i18n::t(&text.into());
    ui.add(
        egui::Label::new(RichText::new(text).font(theme::mono(11.5)).color(color))
            .selectable(true),
    )
}

/// Divisor de 1 px que atravessa a coluna.
pub fn divider(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0, HAIRLINE);
}

/// Área com rolagem vertical que ocupa o resto da coluna.
pub fn scroll(id: &str) -> ScrollArea {
    ScrollArea::vertical().id_salt(id).auto_shrink([false, false])
}

/// Estado vazio centralizado, com um título e uma dica.
pub fn empty_state(ui: &mut Ui, title: &str, hint: &str) {
    let title = crate::i18n::t(title);
    let hint = crate::i18n::t(hint);
    let height = (ui.available_height() - 40.0).max(0.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(rect.shrink(24.0))
            .layout(egui::Layout::top_down(egui::Align::Center)),
    );
    child.add_space((height - 70.0).max(0.0) * 0.5);
    child.add(
        egui::Label::new(
            RichText::new(title)
                .font(theme::display(22.0))
                .color(theme::with_alpha(TEXT, 200)),
        )
        .selectable(true),
    );
    child.add_space(6.0);
    child.add(
        egui::Label::new(RichText::new(hint).font(theme::small(ui.ctx())).color(MUTED))
            .selectable(true),
    );
}

/// Bolinha de estado preenchida, usada no cabeçalho.
pub fn dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(6.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 3.0, color);
}
