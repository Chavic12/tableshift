use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, h_flex, v_flex};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use tableshift::db::connection::ConnectionSettings;
use tableshift::db::errors::describe;
use tableshift::store::{Environment, SavedConnection};

use crate::app_store;
use crate::runtime::db_runtime;
use crate::theme_mode;

/// Emitted once the form has opened a working pool.
pub struct Connected {
    pub pool: PgPool,
    pub settings: ConnectionSettings,
}

/// Status line under the form fields.
enum Notice {
    Info(String),
    Error(String),
}

pub struct ConnectForm {
    name: Entity<InputState>,
    host: Entity<InputState>,
    port: Entity<InputState>,
    user: Entity<InputState>,
    password: Entity<InputState>,
    database: Entity<InputState>,
    saved: Vec<SavedConnection>,
    selected: Option<String>,
    /// Environment tag to save with the connection.
    environment: Option<Environment>,
    connecting: bool,
    notice: Option<Notice>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Connected> for ConnectForm {}

impl ConnectForm {
    pub fn new(settings: &ConnectionSettings, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut field = |placeholder: &str, value: &str, masked: bool| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder.to_string())
                    .default_value(value.to_string())
                    .masked(masked)
            })
        };
        let name = field("Name, e.g. Local shop", "", false);
        let host = field("localhost", &settings.host, false);
        let port = field("5432", &settings.port, false);
        let user = field("user", &settings.user, false);
        let password = field("password", &settings.password, true);
        let database = field("database", &settings.database, false);

        // Enter in any connection field submits the form.
        let _subscriptions = [&host, &port, &user, &password, &database]
            .into_iter()
            .map(|input| {
                cx.subscribe_in(input, window, |this, _, event, _, cx| {
                    if let InputEvent::PressEnter { .. } = event {
                        this.connect(cx);
                    }
                })
            })
            .collect();

        let mut this = Self {
            name,
            host,
            port,
            user,
            password,
            database,
            saved: Vec::new(),
            selected: None,
            environment: None,
            connecting: false,
            notice: None,
            _subscriptions,
        };
        this.reload_saved(cx);
        this
    }

    fn reload_saved(&mut self, cx: &mut Context<Self>) {
        let Some(store) = app_store::get(cx) else {
            self.notice = Some(Notice::Error(
                "No config directory: connections cannot be saved".into(),
            ));
            return;
        };
        match store.config() {
            Ok(config) => self.saved = config.connections,
            Err(err) => self.notice = Some(Notice::Error(err)),
        }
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

    fn fill(&mut self, saved: &SavedConnection, window: &mut Window, cx: &mut Context<Self>) {
        let Some(store) = app_store::get(cx) else {
            return;
        };
        let settings = match store.settings_for(saved) {
            Ok(settings) => settings,
            Err(err) => {
                self.notice = Some(Notice::Error(err));
                cx.notify();
                return;
            }
        };
        let set = |input: &Entity<InputState>,
                   value: String,
                   window: &mut Window,
                   cx: &mut Context<Self>| {
            input.update(cx, |input, cx| input.set_value(value, window, cx));
        };
        set(&self.name, saved.name.clone(), window, cx);
        set(&self.host, settings.host, window, cx);
        set(&self.port, settings.port, window, cx);
        set(&self.user, settings.user, window, cx);
        set(&self.password, settings.password, window, cx);
        set(&self.database, settings.database, window, cx);
        self.selected = Some(saved.id.clone());
        self.environment = saved.environment;
        self.notice = None;
        cx.notify();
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
                    Notice::Info(format!("Saved \"{}\"", saved.name))
                }
                Err(err) => Notice::Error(err),
            },
        );
        self.reload_saved(cx);
        cx.notify();
    }

    fn delete(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(store) = app_store::get(cx) else {
            return;
        };
        if let Err(err) = store.delete_connection(&id) {
            self.notice = Some(Notice::Error(err));
        }
        if self.selected.as_deref() == Some(id.as_str()) {
            self.selected = None;
        }
        self.reload_saved(cx);
        cx.notify();
    }

    fn connect(&mut self, cx: &mut Context<Self>) {
        if self.connecting {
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
        self.connecting = true;
        self.notice = None;
        cx.notify();

        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let result = handle.await;
            this.update(cx, |this, cx| {
                this.connecting = false;
                match result {
                    Ok(Ok(pool)) => cx.emit(Connected { pool, settings }),
                    Ok(Err(err)) => this.notice = Some(Notice::Error(describe(&err))),
                    Err(err) => {
                        this.notice = Some(Notice::Error(format!("database task failed: {err}")))
                    }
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
                let dot = choice.map(|environment| {
                    div()
                        .size(px(6.))
                        .rounded_full()
                        .bg(crate::env_style::color(environment, cx))
                });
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

    fn render_saved_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let items = self.saved.iter().enumerate().map(|(ix, saved)| {
            let selected = self.selected.as_deref() == Some(saved.id.as_str());
            let fill_target = saved.clone();
            let delete_id = saved.id.clone();
            h_flex()
                .id(("saved", ix))
                .justify_between()
                .gap_1()
                .px_2()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .when(selected, |el| {
                    el.bg(cx.theme().sidebar_accent)
                        .text_color(cx.theme().sidebar_accent_foreground)
                })
                .when(!selected, |el| {
                    el.hover(|el| el.bg(cx.theme().sidebar_accent))
                })
                .on_click(
                    cx.listener(move |this, _, window, cx| this.fill(&fill_target, window, cx)),
                )
                .child(
                    v_flex()
                        .min_w_0()
                        .child(
                            h_flex()
                                .gap_1p5()
                                .child(Label::new(saved.name.clone()))
                                .children(
                                    saved
                                        .environment
                                        .map(|environment| crate::env_style::tag(environment, cx)),
                                ),
                        )
                        .child(
                            Label::new(format!("{}/{}", saved.host, saved.database))
                                .text_xs()
                                .text_color(cx.theme().muted_foreground),
                        ),
                )
                .child(
                    Button::new(("delete-saved", ix))
                        .ghost()
                        .xsmall()
                        .icon(Icon::new(IconName::Trash))
                        .tooltip("Delete saved connection")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.delete(delete_id.clone(), cx)
                        })),
                )
        });

        v_flex()
            .id("saved-connections")
            .w(px(260.))
            .flex_none()
            .h_full()
            .p_2()
            .gap_1()
            .overflow_y_scroll()
            .border_r_1()
            .border_color(cx.theme().sidebar_border)
            .bg(cx.theme().sidebar)
            .child(
                Label::new("Saved connections")
                    .text_sm()
                    .text_color(cx.theme().muted_foreground),
            )
            .when(self.saved.is_empty(), |el| {
                el.child(
                    Label::new("None yet")
                        .text_sm()
                        .text_color(cx.theme().muted_foreground),
                )
            })
            .children(items)
    }
}

impl Render for ConnectForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let notice = self.notice.as_ref().map(|notice| match notice {
            Notice::Info(text) => Label::new(text.clone()).text_color(cx.theme().muted_foreground),
            Notice::Error(text) => Label::new(text.clone()).text_color(cx.theme().danger),
        });

        let card = v_flex()
            .w(px(420.))
            .p_6()
            .gap_3()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().sidebar)
            .child(Label::new("Connect to PostgreSQL").text_lg())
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
                Button::new("connect")
                    .primary()
                    .w_full()
                    .label(if self.connecting {
                        "Connecting…"
                    } else {
                        "Connect"
                    })
                    .disabled(self.connecting)
                    .on_click(cx.listener(|this, _, _, cx| this.connect(cx))),
            )
            // Saving is optional, so it comes after the main action.
            .child(
                v_flex()
                    .gap_2()
                    .pt_3()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(
                        Label::new("Save this connection")
                            .text_sm()
                            .text_color(cx.theme().muted_foreground),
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

        h_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(self.render_saved_list(cx))
            .child(
                v_flex()
                    .flex_1()
                    .h_full()
                    .child(
                        h_flex().justify_end().p_2().child(
                            Button::new("toggle-theme")
                                .ghost()
                                .small()
                                .icon(Icon::new(if cx.theme().is_dark() {
                                    IconName::Sun
                                } else {
                                    IconName::Moon
                                }))
                                .tooltip(theme_mode::toggle_label(cx))
                                .on_click(|_, window, cx| theme_mode::toggle(window, cx)),
                        ),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .items_center()
                            .justify_center()
                            .child(card),
                    ),
            )
    }
}

/// Open a pool eagerly, so a wrong host or password is reported at once rather than
/// on the first query. Fails before connecting when the settings are invalid.
pub fn spawn_connect(
    settings: &ConnectionSettings,
) -> Result<tokio::task::JoinHandle<Result<PgPool, sqlx::Error>>, String> {
    let options = settings.connect_options()?;
    Ok(db_runtime().spawn(async move {
        PgPoolOptions::new()
            .max_connections(4)
            .connect_with(options)
            .await
    }))
}
