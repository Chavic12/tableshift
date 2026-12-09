//! Rendering of the launcher: command bar, list rows, footer and the window layout.

use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Input;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, h_flex, v_flex};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use tableshift::launcher::EnvironmentFilter;
use tableshift::store::{Environment, SavedConnection};

use super::{
    CONTEXT, ConnectForm, ConnectSelected, Connecting, DeleteSelected, DismissLauncher,
    NewConnection, Pane, QuickConnect1, QuickConnect2, QuickConnect3, QuickConnect4, QuickConnect5,
    QuickConnect6, QuickConnect7, QuickConnect8, QuickConnect9, SelectNextConnection,
    SelectPreviousConnection,
};
use crate::env_style;

impl ConnectForm {
    /// Search field with the New connection button, then the environment chips.
    fn render_command_bar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let focused = self.search.read(cx).focus_handle(cx).is_focused(window);
        let field = h_flex()
            .key_context("LauncherSearch")
            .h(px(46.))
            .pl_3()
            .pr_1p5()
            .gap_2()
            .rounded_lg()
            .border_1()
            .border_color(if focused { theme.ring } else { theme.border })
            .bg(theme.background)
            .child(
                Icon::new(IconName::Search)
                    .size_4()
                    .text_color(theme.muted_foreground),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_base()
                    .child(Input::new(&self.search).appearance(false).cleanable(true)),
            )
            .child(
                Button::new("new-connection")
                    .small()
                    .icon(Icon::new(IconName::Plus))
                    .label("New connection")
                    .child(keycap("⌘N", cx))
                    .tooltip("New connection (⌘N)")
                    .disabled(self.connecting.is_some())
                    .on_click(cx.listener(|this, _, window, cx| this.new_connection(window, cx))),
            );

        let chips = EnvironmentFilter::CHOICES
            .into_iter()
            .enumerate()
            .map(|(ix, filter)| {
                let theme = cx.theme();
                let active = self.filter == filter;
                let dot = match filter {
                    EnvironmentFilter::Only(environment) => Some(env_dot(environment, cx)),
                    _ => None,
                };
                h_flex()
                    .id(("environment-filter", ix))
                    .h(px(24.))
                    .px_2()
                    .gap_1p5()
                    .rounded_full()
                    .border_1()
                    .text_xs()
                    .cursor_pointer()
                    .when(active, |el| {
                        el.bg(theme.secondary)
                            .border_color(theme.muted_foreground.opacity(0.5))
                            .text_color(theme.foreground)
                    })
                    .when(!active, |el| {
                        el.border_color(theme.border)
                            .text_color(theme.muted_foreground)
                            .hover(|el| el.text_color(theme.foreground))
                    })
                    .children(dot)
                    .child(filter.label())
                    .child(
                        div()
                            .text_color(theme.muted_foreground)
                            .child(filter.count(&self.saved).to_string()),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.filter = filter;
                        this.armed = None;
                        this.pane = Pane::Preview;
                        this.focus_current(window, cx);
                        this.scroll_to_selection(cx);
                        cx.notify();
                    }))
                    .test_support()
            });

        v_flex()
            .flex_none()
            .px_6()
            .pt_4()
            .pb_3()
            .gap_3()
            .child(field)
            .child(h_flex().gap_1p5().flex_wrap().children(chips))
    }

    fn render_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let list = v_flex()
            .id("launcher-list")
            .w(px(400.))
            .flex_none()
            .h_full()
            .p_2()
            .gap_0p5()
            .overflow_y_scroll()
            .track_scroll(&self.list_scroll)
            .border_r_1()
            .border_color(theme.border);

        let banner = self.load_error.clone().map(|err| {
            v_flex()
                .p_3()
                .mb_2()
                .gap_1()
                .rounded_md()
                .border_1()
                .border_color(theme.danger.opacity(0.5))
                .bg(theme.danger.opacity(0.08))
                .text_sm()
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.danger)
                        .child("Saved connections could not be read"),
                )
                .child(div().text_xs().text_color(muted).child(err))
        });

        if self.saved.is_empty() {
            return list
                .children(banner)
                .child(
                    v_flex()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .p_6()
                        .text_center()
                        .child(Icon::new(IconName::Database).size_8().text_color(muted))
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("No saved connections yet"),
                        )
                        .child(div().text_sm().text_color(muted).child(
                            "Connect to a PostgreSQL server and use \u{201c}Save this connection\u{201d} \
                             to find it here next time. Passwords stay in your Keychain.",
                        ))
                        .when(self.pane != Pane::Form, |el| {
                            el.child(
                                Button::new("empty-new-connection")
                                    .primary()
                                    .small()
                                    .label("New connection  ⌘N")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.new_connection(window, cx)
                                    })),
                            )
                        }),
                )
                .into_any_element();
        }

        let visible = self.visible(cx);
        if visible.is_empty() {
            let query = self.query(cx);
            let mut title = if query.trim().is_empty() {
                "No connections match".to_string()
            } else {
                format!("No connections match \u{201c}{}\u{201d}", query.trim())
            };
            if self.filter != EnvironmentFilter::All {
                title.push_str(&format!(" in {}", self.filter.label()));
            }
            return list
                .children(banner)
                .child(
                    v_flex()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .p_6()
                        .text_center()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                        .child(
                            div()
                                .text_sm()
                                .text_color(muted)
                                .child("Search covers name, host, database and user."),
                        )
                        .child(
                            Button::new("clear-search")
                                .small()
                                .label("Clear search and filters")
                                .on_click(
                                    cx.listener(|this, _, window, cx| {
                                        this.clear_search(window, cx)
                                    }),
                                ),
                        ),
                )
                .into_any_element();
        }

        let selected = self.selected_position(&visible);
        let rows: Vec<AnyElement> = visible
            .iter()
            .enumerate()
            .map(|(position, &ix)| {
                self.render_row(position, &self.saved[ix], selected == Some(position), cx)
            })
            .collect();
        list.children(banner).children(rows).into_any_element()
    }

    fn render_row(
        &self,
        position: usize,
        saved: &SavedConnection,
        is_selected: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let id = saved.id.clone();
        let row = h_flex()
            .id(("launcher-row", position))
            .px_2p5()
            .py(px(9.))
            .gap_3()
            .rounded_lg()
            .border_1()
            .border_color(gpui_kit::transparent_black());

        if self.armed.as_deref() == Some(saved.id.as_str()) {
            return row
                .bg(theme.danger.opacity(0.08))
                .border_color(theme.danger.opacity(0.5))
                .child(div().flex_1().min_w_0().text_xs().child(format!(
                    "Delete \u{201c}{}\u{201d}? Its Keychain password is removed too. \
                             Press ↵ to confirm, esc to cancel.",
                    saved.name
                )))
                .child(
                    Button::new("confirm-delete")
                        .danger()
                        .xsmall()
                        .label("Delete")
                        .on_click(cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            this.confirm_delete(cx);
                            this.focus_current(window, cx);
                        })),
                )
                .child(
                    Button::new("cancel-delete")
                        .xsmall()
                        .label("Cancel")
                        .on_click(cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            this.armed = None;
                            this.focus_current(window, cx);
                            cx.notify();
                        })),
                )
                .test_support()
                .into_any_element();
        }

        let connecting = self.connecting == Some(Connecting::Saved(saved.id.clone()));
        let failed = self
            .row_error
            .as_ref()
            .is_some_and(|error| error.id == saved.id);
        let color = saved
            .environment
            .map_or(muted, |environment| env_style::color(environment, cx));
        let production = saved.environment == Some(Environment::Production);

        let tile = div()
            .flex_none()
            .size(px(34.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_md()
            .border_1()
            .border_color(color.opacity(0.4))
            .bg(color.opacity(if production { 0.28 } else { 0.12 }))
            .text_color(color)
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .font_family(theme.mono_font_family.clone())
            .map(|el| {
                if connecting {
                    el.child(Spinner::new().small().color(color))
                } else if failed {
                    el.child(
                        Icon::new(IconName::CircleAlert)
                            .size_4()
                            .text_color(theme.danger),
                    )
                } else {
                    el.child(saved.environment.map_or("PG", env_style::short_label))
                }
            });

        let subtitle = if connecting {
            div().text_color(muted).child("Connecting…")
        } else if failed {
            div()
                .text_color(theme.danger)
                .child("Couldn't connect — see details")
        } else {
            div().text_color(muted).child(format!(
                "{}:{} / {}",
                or_default(&saved.host, "localhost"),
                or_default(&saved.port, "5432"),
                saved.database
            ))
        };

        let tag = match saved.environment {
            Some(environment) => h_flex()
                .gap_1()
                .text_color(color)
                .child(env_dot(environment, cx))
                .child(environment.label().to_uppercase()),
            None => h_flex().text_color(muted).child("—"),
        };

        let select_id = id.clone();
        row.cursor_pointer()
            .when(is_selected, |el| {
                // Artboard `--sel` plus a `--border-strong` outline, as on the active chip.
                el.bg(theme.secondary)
                    .border_color(theme.muted_foreground.opacity(0.35))
            })
            .when(!is_selected, |el| {
                el.hover(|el| el.bg(theme.secondary.opacity(0.5)))
            })
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if event.click_count() >= 2 {
                    this.connect_saved(select_id.clone(), cx);
                    this.focus_current(window, cx);
                } else {
                    this.select(select_id.clone(), window, cx);
                }
            }))
            .child(tile)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(saved.name.clone()),
                    )
                    .child(
                        subtitle
                            .truncate()
                            .text_xs()
                            .font_family(theme.mono_font_family.clone()),
                    ),
            )
            .child(
                v_flex()
                    .flex_none()
                    .items_end()
                    .gap_0p5()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .child(tag)
                    .when(position < 9 && !connecting, |el| {
                        el.child(
                            div()
                                .text_color(muted)
                                .font_weight(FontWeight::NORMAL)
                                .child(format!("⌘{}", position + 1)),
                        )
                    }),
            )
            .test_support()
            .into_any_element()
    }

    fn render_footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let hint = |keys: &[&'static str], label: &'static str, cx: &App| {
            h_flex()
                .gap_1()
                .children(keys.iter().map(|key| keycap(key, cx)))
                .child(label)
        };
        h_flex()
            .flex_none()
            .h(px(32.))
            .px_4()
            .gap_4()
            .border_t_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().sidebar)
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(hint(&["↑", "↓"], "Move", cx))
            .child(hint(&["↵"], "or double-click Connect", cx))
            .child(hint(&["⌘1–9"], "Quick connect", cx))
            .child(hint(&["⌘N"], "New", cx))
            .child(hint(&["⌫"], "Delete (↵ to confirm, esc to cancel)", cx))
            .child(hint(&["esc"], "Clear / back", cx))
    }
}

impl Render for ConnectForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pane = match self.pane {
            Pane::Form => self.render_form(cx),
            Pane::Preview => self.render_preview(cx),
        };
        v_flex()
            .key_context(CONTEXT)
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .on_action(
                cx.listener(|this, _: &SelectPreviousConnection, _, cx| {
                    this.move_selection(-1, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &SelectNextConnection, _, cx| this.move_selection(1, cx)),
            )
            .on_action(cx.listener(|this, _: &ConnectSelected, _, cx| this.connect_selected(cx)))
            .on_action(cx.listener(|this, _: &DeleteSelected, _, cx| this.delete_selected(cx)))
            .capture_key_up(
                cx.listener(|this, event: &KeyUpEvent, _, _| {
                    this.key_released(&event.keystroke.key)
                }),
            )
            .on_action(
                cx.listener(|this, _: &DismissLauncher, window, cx| this.dismiss(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &NewConnection, window, cx| this.new_connection(window, cx)),
            )
            .on_action(cx.listener(|this, _: &QuickConnect1, _, cx| this.quick_connect(1, cx)))
            .on_action(cx.listener(|this, _: &QuickConnect2, _, cx| this.quick_connect(2, cx)))
            .on_action(cx.listener(|this, _: &QuickConnect3, _, cx| this.quick_connect(3, cx)))
            .on_action(cx.listener(|this, _: &QuickConnect4, _, cx| this.quick_connect(4, cx)))
            .on_action(cx.listener(|this, _: &QuickConnect5, _, cx| this.quick_connect(5, cx)))
            .on_action(cx.listener(|this, _: &QuickConnect6, _, cx| this.quick_connect(6, cx)))
            .on_action(cx.listener(|this, _: &QuickConnect7, _, cx| this.quick_connect(7, cx)))
            .on_action(cx.listener(|this, _: &QuickConnect8, _, cx| this.quick_connect(8, cx)))
            .on_action(cx.listener(|this, _: &QuickConnect9, _, cx| this.quick_connect(9, cx)))
            .child(self.render_command_bar(window, cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(self.render_list(cx))
                    .child(div().flex_1().min_w_0().h_full().child(pane)),
            )
            .child(self.render_footer(cx))
    }
}

/// A small key cap, e.g. "⌘N".
pub(super) fn keycap(keys: &str, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex_none()
        .px_1()
        .rounded_sm()
        .border_1()
        .border_color(theme.border)
        .bg(theme.secondary)
        .text_xs()
        .text_color(theme.foreground)
        .child(keys.to_string())
}

pub(super) fn env_dot(environment: Environment, cx: &App) -> Div {
    div()
        .flex_none()
        .size(px(7.))
        .rounded_full()
        .bg(env_style::color(environment, cx))
}

/// Blank host and port connect to localhost:5432; show what will be used.
pub(super) fn or_default<'a>(value: &'a str, default: &'a str) -> &'a str {
    match value.trim() {
        "" => default,
        value => value,
    }
}
