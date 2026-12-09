//! The connection form pane: new or edited connections, Connect and the optional
//! "Save this connection".

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use tableshift::db::connection::ConnectionSettings;
use tableshift::store::{Environment, SavedConnection};

use super::view::env_dot;
use super::{ConnectForm, Connected, Connecting, Notice, Pane, RowError, outcome, spawn_connect};
use crate::app_store;

impl ConnectForm {
    /// ⌘N or "New connection": the form with the start values (`DATABASE_URL` prefill).
    pub(super) fn new_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.connecting.is_some() {
            return;
        }
        let initial = self.initial.clone();
        self.set_fields(String::new(), initial, window, cx);
        self.environment = None;
        self.editing = None;
        self.open_form(window, cx);
    }

    /// The form filled with a saved connection, so it can be changed and saved again.
    pub(super) fn edit(
        &mut self,
        saved: SavedConnection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.connecting.is_some() {
            return;
        }
        let Some(store) = app_store::get(cx) else {
            return;
        };
        let settings = match store.settings_for(&saved) {
            Ok(settings) => settings,
            Err(err) => {
                self.row_error = Some(RowError {
                    id: saved.id.clone(),
                    title: format!("Couldn't read {}", saved.name),
                    message: err,
                });
                cx.notify();
                return;
            }
        };
        self.set_fields(saved.name.clone(), settings, window, cx);
        self.environment = saved.environment;
        self.editing = Some(saved.id.clone());
        self.open_form(window, cx);
    }

    fn open_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.armed = None;
        self.notice = None;
        self.pane = Pane::Form;
        self.focus_current(window, cx);
        cx.notify();
    }

    fn set_fields(
        &mut self,
        name: String,
        settings: ConnectionSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let set = |input: &Entity<InputState>,
                   value: String,
                   window: &mut Window,
                   cx: &mut Context<Self>| {
            input.update(cx, |input, cx| input.set_value(value, window, cx));
        };
        set(&self.name, name, window, cx);
        set(&self.host, settings.host, window, cx);
        set(&self.port, settings.port, window, cx);
        set(&self.user, settings.user, window, cx);
        set(&self.password, settings.password, window, cx);
        set(&self.database, settings.database, window, cx);
    }

    fn settings(&self, cx: &App) -> ConnectionSettings {
        let value = |input: &Entity<InputState>| input.read(cx).value().to_string();
        ConnectionSettings {
            host: value(&self.host),
            port: value(&self.port),
            user: value(&self.user),
            password: value(&self.password),
            database: value(&self.database),
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(store) = app_store::get(cx) else {
            return;
        };
        let name = self.name.read(cx).value().to_string();
        let settings = self.settings(cx);
        self.notice = Some(
            match store.save_connection(&name, &settings, self.environment) {
                Ok(saved) => {
                    self.selected = Some(saved.id.clone());
                    self.editing = Some(saved.id.clone());
                    Notice::Info(format!("Saved \"{}\"", saved.name))
                }
                Err(err) => Notice::Error(err),
            },
        );
        self.reload_saved(cx);
        cx.notify();
    }

    /// Connect with the form's values (Connect button or Enter in a field).
    pub(super) fn connect(&mut self, cx: &mut Context<Self>) {
        if self.connecting.is_some() {
            return;
        }
        let settings = self.settings(cx);
        let handle = match spawn_connect(&settings) {
            Ok(handle) => handle,
            Err(err) => {
                self.notice = Some(Notice::Error(err));
                cx.notify();
                return;
            }
        };
        self.connecting = Some(Connecting::Form);
        self.notice = None;
        cx.notify();

        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let result = outcome(handle.await);
            this.update(cx, |this, cx| {
                this.connecting = None;
                match result {
                    Ok(pool) => cx.emit(Connected { pool, settings }),
                    Err(err) => this.notice = Some(Notice::Error(err)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn render_field(&self, label: &str, input: Input, cx: &App) -> impl IntoElement {
        v_flex()
            .gap_1()
            .child(
                Label::new(label.to_string())
                    .text_sm()
                    .text_color(cx.theme().muted_foreground),
            )
            .child(input)
    }

    /// "None" plus one chip per environment, each with its color dot.
    fn render_environment_picker(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let choices = std::iter::once(None).chain(Environment::ALL.into_iter().map(Some));
        h_flex()
            .gap_1()
            .flex_wrap()
            .children(choices.enumerate().map(|(ix, choice)| {
                let selected = self.environment == choice;
                let dot = choice.map(|environment| env_dot(environment, cx));
                h_flex()
                    .id(("environment", ix))
                    .gap_1p5()
                    .px_2()
                    .py_0p5()
                    .rounded_md()
                    .border_1()
                    .text_xs()
                    .cursor_pointer()
                    .border_color(if selected {
                        cx.theme().primary
                    } else {
                        cx.theme().border
                    })
                    .when(selected, |el| el.bg(cx.theme().primary.opacity(0.1)))
                    .when(!selected, |el| {
                        el.text_color(cx.theme().muted_foreground)
                            .hover(|el| el.bg(cx.theme().secondary))
                    })
                    .children(dot)
                    .child(choice.map_or("None", |environment| environment.label()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.environment = choice;
                        cx.notify();
                    }))
            }))
    }

    /// The connection form: fields, Connect, then the optional "Save this connection".
    pub(super) fn render_form(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let notice = self.notice.as_ref().map(|notice| match notice {
            Notice::Info(text) => Label::new(text.clone()).text_color(theme.muted_foreground),
            Notice::Error(text) => Label::new(text.clone()).text_color(theme.danger),
        });
        let connecting = self.connecting == Some(Connecting::Form);
        let title = self.form_title().unwrap_or("New connection");

        let card = v_flex()
            .key_context("LauncherForm")
            .w_full()
            .max_w(px(440.))
            .gap_3()
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_2xl()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child("Connect to PostgreSQL. The password is kept in the Keychain only if you save the connection."),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().child(self.render_field(
                        "Host",
                        Input::new(&self.host),
                        cx,
                    )))
                    .child(div().w(px(100.)).child(self.render_field(
                        "Port",
                        Input::new(&self.port),
                        cx,
                    ))),
            )
            .child(self.render_field("User", Input::new(&self.user), cx))
            .child(self.render_field("Password", Input::new(&self.password).mask_toggle(), cx))
            .child(self.render_field("Database", Input::new(&self.database), cx))
            .children(notice)
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("connect")
                            .primary()
                            .flex_1()
                            .label(if connecting {
                                "Connecting…"
                            } else {
                                "Connect"
                            })
                            .loading(connecting)
                            .disabled(self.connecting.is_some())
                            .on_click(cx.listener(|this, _, _, cx| this.connect(cx))),
                    )
                    .when(!self.saved.is_empty(), |el| {
                        el.child(
                            Button::new("form-cancel")
                                .label("Cancel")
                                .tooltip("Back to the saved connections (Esc)")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.back_to_list(window, cx)
                                })),
                        )
                    }),
            )
            // Saving is optional, so it comes after the main action.
            .child(
                v_flex()
                    .gap_2()
                    .pt_3()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(
                        Label::new("Save this connection")
                            .text_sm()
                            .text_color(theme.muted_foreground),
                    )
                    .child(self.render_environment_picker(cx))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().flex_1().child(Input::new(&self.name).small()))
                            .child(
                                Button::new("save")
                                    .small()
                                    .label("Save")
                                    .disabled(app_store::get(cx).is_none())
                                    .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                            ),
                    ),
            );

        v_flex()
            .id("launcher-form")
            .size_full()
            .overflow_y_scroll()
            .px_6()
            .py_5()
            .child(card)
            .into_any_element()
    }
}
