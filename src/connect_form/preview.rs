//! The preview of the selected saved connection.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use tableshift::launcher;
use tableshift::store::Environment;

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
                .bg(theme.danger)
                .text_color(theme.danger_foreground)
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

        let detail = |label: &'static str, value: String| {
            h_flex()
                .gap_3()
                .text_sm()
                .child(div().w(px(96.)).flex_none().text_color(muted).child(label))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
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
        let actions = h_flex()
            .gap_2()
            .pt_2()
            .child(
                Button::new("preview-connect")
                    .flex_1()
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
                    .py_5()
                    .gap_5()
                    .child(
                        v_flex()
                            .gap_1()
                            .child(tag.text_xs().font_weight(FontWeight::SEMIBOLD))
                            .child(
                                div()
                                    .text_2xl()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(saved.name.clone()),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(muted)
                                    .font_family(theme.mono_font_family.clone())
                                    .child(launcher::connection_target(&saved)),
                            ),
                    )
                    .child(
                        v_flex()
                            .gap_2()
                            .child(detail("Host", or_default(&saved.host, "localhost").into()))
                            .child(detail("Port", or_default(&saved.port, "5432").into()))
                            .child(detail("User", saved.user.clone()))
                            .child(detail("Database", saved.database.clone()))
                            .child(detail(
                                "Password",
                                "Only in the macOS Keychain, if one was saved".into(),
                            )),
                    )
                    .children(status)
                    .child(actions),
            )
            .into_any_element()
    }
}
