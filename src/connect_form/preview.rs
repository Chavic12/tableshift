//! The preview of the selected saved connection.

use std::ops::Range;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use tableshift::launcher;
use tableshift::store::{Environment, SavedConnection};

use super::view::{env_dot, keycap, or_default};
use super::{ConnectForm, Connecting};
use crate::env_style;

impl ConnectForm {
    pub(super) fn render_preview(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let Some(saved) = self.selected_connection(cx).cloned() else {
            return div().into_any_element();
        };
        let production = saved.environment == Some(Environment::Production);
        let connecting = self.connecting == Some(Connecting::Saved(saved.id.clone()));
        let busy = self.connecting.is_some();
        let armed = self.armed.as_deref() == Some(saved.id.as_str());
        let error = self.row_error.as_ref().filter(|error| error.id == saved.id);
        let color = saved
            .environment
            .map_or(muted, |environment| env_style::color(environment, cx));

        let hazard = production.then(|| {
            h_flex()
                .flex_none()
                .px_6()
                .py_2()
                .gap_2()
                // Danger text on a subtle danger tint: `danger_foreground` on a solid
                // `danger` fill is red-on-red in some themes.
                .bg(theme.danger.opacity(0.14))
                .border_b_1()
                .border_color(theme.danger.opacity(0.55))
                .text_color(theme.danger)
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .child(Icon::new(IconName::TriangleAlert).size_3p5())
                .child("PRODUCTION — queries run against live data; writes ask for confirmation")
        });

        let tag = match saved.environment {
            Some(environment) => h_flex()
                .gap_1p5()
                .text_color(color)
                .child(env_dot(environment, cx))
                .child(environment.label().to_uppercase()),
            None => h_flex().text_color(muted).child("NO ENVIRONMENT"),
        };

        // Compact key/value rows: a fixed label column in small muted sans, the value
        // in small monospace (artboard `dl`: 110px column, 8px × 12px gaps).
        let row = |label: &'static str| {
            h_flex().gap_3().items_center().child(
                div()
                    .w(px(110.))
                    .flex_none()
                    .text_size(px(13.))
                    .text_color(muted)
                    .child(label),
            )
        };
        let detail = |label: &'static str, value: String| {
            row(label).child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.5))
                    .font_family(theme.mono_font_family.clone())
                    .child(value),
            )
        };

        let status = if connecting {
            Some(
                h_flex()
                    .gap_2()
                    .p_3()
                    .rounded_lg()
                    .border_1()
                    .border_color(theme.border)
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .child(Spinner::new().small().color(color))
                    .child(format!("Connecting to {}…", saved.name))
                    .into_any_element(),
            )
        } else {
            error.map(|error| {
                let retry = saved.id.clone();
                let edit = saved.clone();
                v_flex()
                    .gap_1()
                    .p_3()
                    .rounded_lg()
                    .border_1()
                    .border_color(theme.danger.opacity(0.55))
                    .bg(theme.danger.opacity(0.08))
                    .text_sm()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.danger)
                            .child(error.title.clone()),
                    )
                    .child(div().child(error.message.clone()))
                    .child(
                        h_flex()
                            .pt_2()
                            .gap_2()
                            .child(
                                Button::new("retry-connect")
                                    .small()
                                    .label("Retry")
                                    .disabled(busy)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.connect_saved(retry.clone(), cx)
                                    })),
                            )
                            .child(
                                Button::new("error-edit")
                                    .small()
                                    .ghost()
                                    .label("Edit connection")
                                    .disabled(busy)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.edit(edit.clone(), window, cx)
                                    })),
                            ),
                    )
                    .into_any_element()
            })
        };

        let connect_id = saved.id.clone();
        let delete_id = saved.id.clone();
        let edit = saved.clone();
        // Pinned to the bottom of the pane, with the pane's own padding.
        let actions = h_flex()
            .flex_none()
            .px_6()
            .pt_2()
            .pb(px(22.))
            .gap_2()
            .items_center()
            .child(
                Button::new("preview-connect")
                    .flex_1()
                    .h(px(44.))
                    .map(|button| {
                        if production {
                            button.danger().label("Connect to production")
                        } else {
                            button.primary().label("Connect")
                        }
                    })
                    .child(keycap("↵", cx))
                    .loading(connecting)
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.connect_saved(connect_id.clone(), cx)
                    })),
            )
            .child(
                Button::new("preview-edit")
                    .label("Edit")
                    .tooltip("Change and save this connection")
                    .disabled(busy)
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.edit(edit.clone(), window, cx)),
                    ),
            )
            .child(
                Button::new("preview-delete")
                    .icon(Icon::new(IconName::Trash))
                    .map(|button| {
                        if armed {
                            button.danger().label("Confirm delete")
                        } else {
                            button.label("Delete")
                        }
                    })
                    .tooltip("Delete (⌫), then ↵ to confirm, esc to cancel")
                    .disabled(connecting)
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.press_delete(delete_id.clone(), cx)),
                    ),
            );

        v_flex()
            .size_full()
            .children(hazard)
            .child(
                v_flex()
                    .id("launcher-preview")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_6()
                    .pt(px(22.))
                    .pb_2()
                    .gap(px(18.))
                    .child(
                        v_flex()
                            .gap_2()
                            .child(tag.text_xs().font_weight(FontWeight::SEMIBOLD))
                            .child(
                                div()
                                    .text_2xl()
                                    .line_height(relative(1.2))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(saved.name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .line_height(relative(1.5))
                                    .text_color(muted)
                                    .font_family(theme.mono_font_family.clone())
                                    .child(connection_uri(&saved, cx)),
                            ),
                    )
                    .child(
                        v_flex()
                            .gap_2()
                            .child(detail("Host", or_default(&saved.host, "localhost").into()))
                            .child(detail("Port", or_default(&saved.port, "5432").into()))
                            .child(detail("User", saved.user.clone()))
                            .child(detail("Database", saved.database.clone()))
                            // The preview never reads the Keychain, so it only says where a
                            // saved password lives.
                            .child(
                                row("Password").child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(13.))
                                        .text_color(muted)
                                        .child("Kept in the macOS Keychain"),
                                ),
                            ),
                    )
                    .children(status),
            )
            .child(actions)
            .into_any_element()
    }
}

/// `postgres://user@host:port/db` in small monospace: scheme, punctuation and port
/// muted; user, host and database in the normal foreground (artboard `.uri b`).
fn connection_uri(saved: &SavedConnection, cx: &App) -> StyledText {
    let theme = cx.theme();
    let target = launcher::connection_target(saved);
    let emphasis = HighlightStyle {
        color: Some(theme.foreground),
        font_weight: Some(FontWeight::MEDIUM),
        ..Default::default()
    };
    let highlights = uri_emphasis(&target, saved)
        .into_iter()
        .map(|range| (range, emphasis))
        .collect::<Vec<_>>();
    StyledText::new(target).with_highlights(highlights)
}

/// Byte ranges of the user, host and database inside `target`, located from the
/// fields that built it; nothing is emphasized if the shape is not the expected one.
pub(super) fn uri_emphasis(target: &str, saved: &SavedConnection) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let Some(rest) = target.strip_prefix("postgres://") else {
        return ranges;
    };
    let mut at = target.len() - rest.len();
    let mut rest = rest;
    let user = saved.user.trim();
    if !user.is_empty() {
        let Some(after) = rest.strip_prefix(user).and_then(|r| r.strip_prefix('@')) else {
            return Vec::new();
        };
        ranges.push(at..at + user.len());
        at += user.len() + 1;
        rest = after;
    }
    let host = or_default(&saved.host, "localhost");
    if !rest.starts_with(host) {
        return Vec::new();
    }
    ranges.push(at..at + host.len());
    let database = saved.database.trim();
    if !database.is_empty() {
        if !rest.ends_with(&format!("/{database}")) {
            return Vec::new();
        }
        ranges.push(target.len() - database.len()..target.len());
    }
    ranges
}
