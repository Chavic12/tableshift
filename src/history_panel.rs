use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use tableshift::history::{HistoryEntry, format_age, search};

use crate::app_store;

/// Emitted when the user picks a query to reopen.
pub struct OpenSql(pub String);

/// Side panel listing past editor queries, newest first, with a search box.
pub struct HistoryPanel {
    search: Entity<InputState>,
    entries: Vec<HistoryEntry>,
    error: Option<String>,
    _subscription: Subscription,
}

impl EventEmitter<OpenSql> for HistoryPanel {}

impl HistoryPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search history"));
        // Filtering happens in render, so any keystroke just re-renders.
        let subscription = cx.subscribe_in(&search, window, |_, _, event, _, cx| {
            if let InputEvent::Change = event {
                cx.notify();
            }
        });
        let mut this = Self {
            search,
            entries: Vec::new(),
            error: None,
            _subscription: subscription,
        };
        this.reload(cx);
        this
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        match app_store::history(cx).map(|history| history.load()) {
            Some(Ok(entries)) => {
                self.entries = entries;
                self.error = None;
            }
            Some(Err(err)) => self.error = Some(err),
            None => self.error = Some("No config directory: history is not saved".into()),
        }
        cx.notify();
    }
}

impl Render for HistoryPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or_default();
        let query = self.search.read(cx).value().to_string();
        let matches = search(&self.entries, &query);
        let muted = cx.theme().muted_foreground;
        let mono = cx.theme().mono_font_family.clone();

        let items = matches.into_iter().enumerate().map(|(ix, entry)| {
            let sql = entry.sql.clone();
            // First line only; the full SQL opens in the editor.
            let first_line = entry
                .sql
                .trim()
                .lines()
                .next()
                .unwrap_or_default()
                .to_string();
            let status_color = if entry.ok {
                cx.theme().success
            } else {
                cx.theme().danger
            };
            v_flex()
                .id(("history", ix))
                .gap_1()
                .px_2()
                .py_2()
                .rounded_md()
                .cursor_pointer()
                .hover(|el| el.bg(cx.theme().sidebar_accent))
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenSql(sql.clone()))))
                .child(
                    div()
                        .truncate()
                        .text_sm()
                        .font_family(mono.clone())
                        .child(first_line),
                )
                .child(
                    h_flex()
                        .gap_1()
                        .text_xs()
                        .text_color(muted)
                        .child(
                            Icon::new(if entry.ok {
                                IconName::CircleCheck
                            } else {
                                IconName::CircleX
                            })
                            .size_3()
                            .text_color(status_color),
                        )
                        .child(div().truncate().child(format!(
                            "{} · {} · {}",
                            format_age(now, entry.ran_at),
                            entry.summary,
                            entry.connection
                        ))),
                )
        });

        v_flex()
            .w(px(360.))
            .flex_none()
            .h_full()
            .border_l_1()
            .border_color(cx.theme().sidebar_border)
            .bg(cx.theme().sidebar)
            .child(
                v_flex()
                    .gap_2()
                    .p_2()
                    .child(
                        h_flex()
                            .justify_between()
                            .child(Label::new("History").text_sm().text_color(muted))
                            .child(
                                Button::new("reload-history")
                                    .ghost()
                                    .xsmall()
                                    .label("Reload")
                                    .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                            ),
                    )
                    .child(Input::new(&self.search).small()),
            )
            .children(self.error.clone().map(|err| {
                div()
                    .px_2()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(err)
            }))
            .when(self.entries.is_empty() && self.error.is_none(), |el| {
                el.child(
                    div()
                        .px_2()
                        .text_sm()
                        .text_color(muted)
                        .child("Queries you run appear here"),
                )
            })
            .child(
                v_flex()
                    .id("history-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_1()
                    .children(items),
            )
    }
}
