//! NextCue's visual language: a calm dark-first palette with one violet accent,
//! generous spacing, and small reusable building blocks.
use crate::core::model::{Source, ThemePreference};
use gpui_kit::component::{ActiveTheme, Theme, ThemeMode};
use gpui_kit::*;
use gpui_kit::prelude::*;

#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Hsla,
    pub sidebar: Hsla,
    pub panel: Hsla,
    pub panel_raised: Hsla,
    pub border: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub faint: Hsla,
    pub accent: Hsla,
    pub accent_soft: Hsla,
    pub accent_text: Hsla,
    pub success: Hsla,
    pub warning: Hsla,
    pub danger: Hsla,
    pub them: Hsla,
    pub you: Hsla,
}

fn hex(value: u32) -> Hsla {
    rgb(value).into()
}

fn hexa(value: u32, alpha: f32) -> Hsla {
    let mut color: Hsla = rgb(value).into();
    color.a = alpha;
    color
}

pub fn palette(cx: &App) -> Palette {
    if cx.theme().mode.is_dark() {
        Palette {
            bg: hex(0x0f1014),
            sidebar: hex(0x0b0c0f),
            panel: hex(0x16171d),
            panel_raised: hex(0x1d1e26),
            border: hex(0x262833),
            text: hex(0xeceef4),
            muted: hex(0x9a9fb0),
            faint: hex(0x5f6475),
            accent: hex(0x8b7cf6),
            accent_soft: hexa(0x8b7cf6, 0.16),
            accent_text: hex(0xc4bbff),
            success: hex(0x34d399),
            warning: hex(0xfbbf24),
            danger: hex(0xf87171),
            them: hex(0x60a5fa),
            you: hex(0x34d399),
        }
    } else {
        Palette {
            bg: hex(0xf6f6f9),
            sidebar: hex(0xeeeef3),
            panel: hex(0xffffff),
            panel_raised: hex(0xf8f8fb),
            border: hex(0xe3e4ea),
            text: hex(0x16171d),
            muted: hex(0x5d6272),
            faint: hex(0x9a9fb0),
            accent: hex(0x6d5ce7),
            accent_soft: hexa(0x6d5ce7, 0.10),
            accent_text: hex(0x5443d6),
            success: hex(0x059669),
            warning: hex(0xb45309),
            danger: hex(0xdc2626),
            them: hex(0x2563eb),
            you: hex(0x059669),
        }
    }
}

pub fn source_color(source: Source, palette: &Palette) -> Hsla {
    match source {
        Source::System => palette.them,
        Source::Microphone => palette.you,
        Source::Typed => palette.accent_text,
    }
}

/// Apply the preference and tint the component library with NextCue's accent.
pub fn apply(preference: ThemePreference, window: Option<&mut Window>, cx: &mut App) {
    let dark = match preference {
        ThemePreference::Dark => true,
        ThemePreference::Light => false,
        ThemePreference::System => matches!(
            cx.window_appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        ),
    };
    Theme::change(if dark { ThemeMode::Dark } else { ThemeMode::Light }, window, cx);
    let colors = palette(cx);
    let theme = Theme::global_mut(cx);
    theme.primary = colors.accent;
    theme.primary_hover = colors.accent_text;
    theme.primary_active = colors.accent;
    theme.primary_foreground = hex(0xffffff);
    theme.button_primary = colors.accent;
    theme.button_primary_hover = colors.accent_text;
    theme.button_primary_active = colors.accent;
    theme.button_primary_foreground = hex(0xffffff);
    // Components read the token table, not the color fields above.
    let white = hex(0xffffff);
    theme.tokens.primary = colors.accent.into();
    theme.tokens.primary_hover = colors.accent_text.into();
    theme.tokens.primary_active = colors.accent.into();
    theme.tokens.primary_foreground = white.into();
    theme.tokens.button_primary = colors.accent.into();
    theme.tokens.button_primary_hover = colors.accent_text.into();
    theme.tokens.button_primary_active = colors.accent.into();
    theme.tokens.button_primary_foreground = white.into();
    theme.tokens.ring = colors.accent.into();
    theme.switch = colors.border;
    theme.ring = colors.accent;
    theme.switch = colors.border;
    theme.background = colors.bg;
    theme.popover = colors.panel_raised;
    theme.border = colors.border;
    theme.input = colors.border;
    theme.radius = px(8.);
    theme.radius_lg = px(12.);
    cx.refresh_windows();
}

/// A titled card.
pub fn card(palette: &Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .bg(palette.panel)
        .border_1()
        .border_color(palette.border)
        .rounded(px(14.))
        .p(px(20.))
        .gap(px(14.))
}

pub fn section_title(text: impl Into<SharedString>, palette: &Palette) -> Div {
    div()
        .text_size(px(15.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(palette.text)
        .child(text.into())
}

pub fn hint(text: impl Into<SharedString>, palette: &Palette) -> Div {
    div()
        .text_size(px(12.5))
        .line_height(px(18.))
        .text_color(palette.muted)
        .child(text.into())
}

/// A small rounded status label.
pub fn pill(text: impl Into<SharedString>, color: Hsla, palette: &Palette) -> Div {
    let mut background = color;
    background.a = 0.14;
    let _ = palette;
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .px(px(9.))
        .py(px(3.))
        .rounded(px(999.))
        .bg(background)
        .text_size(px(11.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(color)
        .child(div().size(px(6.)).rounded(px(999.)).bg(color))
        .child(text.into())
}

/// A labelled settings row: title and description on the left, control on the right.
pub fn setting_row(
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
    control: impl IntoElement,
    palette: &Palette,
) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(24.))
        .py(px(4.))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(3.))
                .flex_1()
                .min_w(px(0.))
                .child(
                    div()
                        .text_size(px(13.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.text)
                        .child(title.into()),
                )
                .child(hint(description, palette)),
        )
        .child(div().flex_shrink_0().child(control))
}

pub fn field_label(text: impl Into<SharedString>, palette: &Palette) -> Div {
    div()
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(palette.muted)
        .child(text.into())
}

/// A horizontal segmented choice built from plain elements.
pub fn segmented<T: Copy + PartialEq + 'static>(
    id: impl Into<SharedString>,
    options: &[(T, &'static str)],
    selected: T,
    palette: &Palette,
    on_select: impl Fn(T, &mut Window, &mut App) + 'static,
) -> Div {
    let id: SharedString = id.into();
    let on_select = std::rc::Rc::new(on_select);
    let mut row = div()
        .flex()
        .gap(px(2.))
        .p(px(3.))
        .rounded(px(10.))
        .bg(palette.panel_raised)
        .border_1()
        .border_color(palette.border);
    for (index, (value, label)) in options.iter().enumerate() {
        let active = *value == selected;
        let handler = on_select.clone();
        let value = *value;
        row = row.child(
            div()
                .id(ElementId::Name(format!("{id}-{index}").into()))
                .px(px(12.))
                .py(px(6.))
                .rounded(px(8.))
                .text_size(px(12.5))
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .cursor_pointer()
                .when(active, |this| {
                    this.bg(palette.accent_soft).text_color(palette.accent_text)
                })
                .when(!active, |this| {
                    this.text_color(palette.muted)
                        .hover(|style| style.text_color(palette.text))
                })
                .on_click(move |_, window, cx| handler(value, window, cx))
                .child(*label),
        );
    }
    row
}

/// Audio input meter: five bars that light up with level.
pub fn level_meter(level: f32, color: Hsla, palette: &Palette) -> Div {
    let level = (level * 9.0).clamp(0.0, 1.0);
    let mut meter = div().flex().items_end().gap(px(2.)).h(px(14.));
    for bar in 0..5 {
        let threshold = (bar as f32 + 0.5) / 5.0;
        let height = 5.0 + bar as f32 * 2.2;
        meter = meter.child(
            div()
                .w(px(3.))
                .h(px(height))
                .rounded(px(2.))
                .bg(if level >= threshold { color } else { palette.border }),
        );
    }
    meter
}
