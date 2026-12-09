//! How a connection's environment looks everywhere it appears: one color per
//! environment, from calm (local) to alarming (production).

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;
use tableshift::store::Environment;

pub fn color(environment: Environment, cx: &App) -> Hsla {
    let theme = cx.theme();
    match environment {
        Environment::Local => theme.success,
        Environment::Development => theme.info,
        Environment::Staging => theme.warning,
        Environment::Production => theme.danger,
    }
}

/// Two or three letters for the launcher's row tile, e.g. "PRD".
pub fn short_label(environment: Environment) -> &'static str {
    match environment {
        Environment::Local => "LO",
        Environment::Development => "DEV",
        Environment::Staging => "STG",
        Environment::Production => "PRD",
    }
}

/// A small tinted tag, e.g. "PRODUCTION".
pub fn tag(environment: Environment, cx: &App) -> Div {
    let color = color(environment, cx);
    div()
        .flex_none()
        .px_1p5()
        .rounded_sm()
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(color)
        .bg(color.opacity(0.14))
        .child(environment.label().to_uppercase())
}
