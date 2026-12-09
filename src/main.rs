extern crate gpui_kit as gpui;

mod app_store;
mod connect_form;
mod details_panel;
mod env_style;
mod filter_bar;
mod history_panel;
mod rows_table;
mod runtime;
mod sql_completions;
mod tab_view;
mod theme_mode;

use gpui_kit::assets::IconName;
use gpui_kit::component::TitleBar;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::component::{Icon, Selectable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use sqlx::PgPool;
use tableshift::completion::SchemaIndex;
use tableshift::db::connection::ConnectionSettings;
use tableshift::db::{
    TableRef, group_tables,
    postgres::{list_tables, schema_columns},
};
use tableshift::tabs::TabList;

use connect_form::{ConnectForm, Connected};
use history_panel::{HistoryPanel, OpenSql};
use runtime::db_runtime;
use tab_view::{OpenReference, QueriesChanged, QueryRan, TabContext, TabView};
use tableshift::store::SavedConnection;

actions!(
    tableshift,
    [
        SaveChanges,
        NewQueryTab,
        CloseTab,
        RefreshSchema,
        ToggleShortcuts,
        QuickOpen
    ]
);

/// Every keyboard shortcut, for the ⌘/ sheet, grouped by where it applies.
const SHORTCUTS: &[(&str, &[(&str, &str)])] = &[
    (
        "Query editor",
        &[
            ("⌘↵", "Run the selection or the statement under the cursor"),
            ("⌘⇧↵", "Run every statement"),
            ("⌘.", "Cancel the running query"),
            ("⌘I", "Format SQL"),
            ("⌘E", "Explain: plan with timings, changes rolled back"),
            ("⌘S", "Save the query"),
        ],
    ),
    (
        "Table",
        &[
            ("Double-click", "Edit a cell"),
            ("↵", "Keep the cell edit"),
            ("Esc", "Cancel the cell edit"),
            ("⌘-click / ⇧-click", "Select several rows"),
            ("⇧↑ / ⇧↓", "Extend the selection one row"),
            ("⌘⇧↑ / ⌘⇧↓", "Extend the selection to the first / last row"),
            ("⌘↑ / ⌘↓", "Go to the first / last row"),
            ("⌫", "Mark or unmark the selected rows for deletion"),
            ("⌘S", "Save changes"),
            ("⌘Z", "Undo the last unsaved change"),
            ("⌘⇧Z", "Redo"),
            ("⌘C", "Copy the selected rows, tab-separated"),
            ("⌘⇧C", "Copy the selected rows as INSERT"),
            ("Right-click", "Copy as INSERT or UPDATE"),
            ("↗", "Open the row a foreign key points to"),
        ],
    ),
    (
        "Window",
        &[
            ("⌘P", "Open a table by name"),
            ("⌘T", "New query tab"),
            ("⌘W", "Close tab"),
            ("⌘R", "Refresh tables and schema"),
            ("⌘/", "Show or hide this list"),
        ],
    ),
];

/// Shortest time the refresh spinner stays visible.
const MIN_SPINNER_TIME: std::time::Duration = std::time::Duration::from_millis(400);
/// How long "✓ Updated" stays after a refresh.
const CONFIRMATION_TIME: std::time::Duration = std::time::Duration::from_secs(2);

enum Status {
    Connecting,
    Connected(Vec<TableRef>),
    Failed(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SidebarSection {
    Tables,
    Queries,
}

/// Emitted when the user asks to leave the current connection.
struct Disconnect;

/// The connected workspace: table list on the left, tabs on the right.
struct TableShift {
    label: String,
    /// Staging or production: tabs ask before writing.
    guard: Option<tableshift::store::Environment>,
    pool: PgPool,
    status: Status,
    /// Table tabs are keyed by table so a table opens at most once; query tabs have no key.
    tabs: TabList<TableRef, Entity<TabView>>,
    /// Numbers new query tabs ("Query 1", "Query 2", …).
    query_counter: usize,
    /// Open while the history side panel is shown.
    history: Option<Entity<HistoryPanel>>,
    _history_subscription: Option<Subscription>,
    /// Which list the sidebar shows.
    sidebar_section: SidebarSection,
    /// Saved queries of this connection, for the Queries section.
    saved_queries: Vec<tableshift::saved_queries::SavedQuery>,
    /// A query whose delete button was clicked once; a second click deletes it.
    query_to_delete: Option<String>,
    /// Shared by every tab's SQL editor for autocompletion.
    schema: std::rc::Rc<std::cell::RefCell<SchemaIndex>>,
    /// Filters the sidebar's table list.
    table_filter: Entity<InputState>,
    _table_filter_subscription: Subscription,
    /// The ⌘/ keyboard shortcuts sheet is open.
    show_shortcuts: bool,
    /// The ⌘P palette while it is open.
    quick_open: Option<Entity<gpui_kit::component::command::CommandState>>,
    /// A table list / schema reload is in flight.
    refreshing: bool,
    /// Shows "✓ Updated" briefly after a refresh.
    refreshed: bool,
    /// Identifies the latest refresh, so an older one's timer does not hide a newer confirmation.
    refresh_generation: u64,
}

impl TableShift {
    fn new(
        pool: PgPool,
        label: String,
        guard: Option<tableshift::store::Environment>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let table_filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter"));
        let table_filter_subscription =
            cx.subscribe(&table_filter, |_, _, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    cx.notify();
                }
            });
        let mut this = Self {
            table_filter,
            _table_filter_subscription: table_filter_subscription,
            label,
            guard,
            pool,
            status: Status::Connecting,
            tabs: TabList::new(),
            query_counter: 0,
            history: None,
            _history_subscription: None,
            sidebar_section: SidebarSection::Tables,
            saved_queries: Vec::new(),
            query_to_delete: None,
            schema: Default::default(),
            show_shortcuts: false,
            quick_open: None,
            refreshing: false,
            refreshed: false,
            refresh_generation: 0,
        };
        this.load_tables(cx);
        this.load_saved_queries(cx);
        this.new_query_tab(window, cx);
        this
    }

    fn load_saved_queries(&mut self, cx: &mut Context<Self>) {
        if let Some(file) = app_store::queries(cx) {
            // A corrupt file shows as an empty list; saving reports the error in the tab.
            self.saved_queries = file.list(&self.label).unwrap_or_default();
        }
        cx.notify();
    }

    /// Open a saved query, or focus the tab that already has it.
    fn open_saved_query(
        &mut self,
        query: tableshift::saved_queries::SavedQuery,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let open = self
            .tabs
            .iter()
            .position(|tab| tab.read(cx).saved_query_id() == Some(query.id.as_str()));
        if let Some(ix) = open {
            self.tabs.activate(ix);
            cx.notify();
            return;
        }
        let ctx = self.tab_context();
        let title: SharedString = query.name.clone().into();
        let tab = cx.new(|cx| {
            let mut tab = TabView::query(ctx, title, window, cx);
            tab.open_saved(query, window, cx);
            tab
        });
        self.watch_tab(&tab, window, cx);
        self.tabs.open(None, || tab);
        cx.notify();
    }

    /// First click arms the delete, second click deletes.
    fn delete_saved_query(&mut self, id: String, cx: &mut Context<Self>) {
        if self.query_to_delete.as_deref() != Some(id.as_str()) {
            self.query_to_delete = Some(id);
            cx.notify();
            return;
        }
        self.query_to_delete = None;
        if let Some(file) = app_store::queries(cx)
            && let Err(err) = file.delete(&id)
        {
            eprintln!("tableshift: could not delete query: {err}");
        }
        self.load_saved_queries(cx);
    }

    fn render_saved_queries(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let filter = self.table_filter.read(cx).value().to_lowercase();
        let active_id = self
            .tabs
            .active()
            .and_then(|tab| tab.read(cx).saved_query_id().map(str::to_string));
        let queries: Vec<_> = self
            .saved_queries
            .iter()
            .filter(|q| {
                filter.is_empty()
                    || q.name.to_lowercase().contains(&filter)
                    || q.sql.to_lowercase().contains(&filter)
            })
            .cloned()
            .collect();
        if queries.is_empty() {
            let hint = if self.saved_queries.is_empty() {
                "No saved queries yet. Press ⌘S in a query tab to save one."
            } else {
                "No matching queries"
            };
            return div()
                .px_2()
                .text_sm()
                .text_color(muted)
                .child(hint)
                .into_any_element();
        }
        v_flex()
            .gap_0p5()
            .children(queries.into_iter().enumerate().map(|(ix, query)| {
                let selected = active_id.as_deref() == Some(query.id.as_str());
                let armed = self.query_to_delete.as_deref() == Some(query.id.as_str());
                let group: SharedString = format!("query-{ix}").into();
                let first_line = query
                    .sql
                    .trim()
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .to_string();
                let delete_id = query.id.clone();
                let open = query.clone();
                h_flex()
                    .id(("saved-query", ix))
                    .group(group.clone())
                    .gap_2()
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
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_saved_query(open.clone(), window, cx)
                    }))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().text_sm().child(query.name.clone()))
                            .child(
                                div()
                                    .truncate()
                                    .text_xs()
                                    .text_color(muted)
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .child(first_line),
                            ),
                    )
                    .child(
                        Button::new(("delete-query", ix))
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(IconName::Trash))
                            .when(armed, |b| b.danger().label("Delete?"))
                            .when(!armed, |b| {
                                b.invisible().group_hover(group, |s| s.visible())
                            })
                            .tooltip(if armed {
                                "Click again to delete"
                            } else {
                                "Delete query"
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.delete_saved_query(delete_id.clone(), cx);
                            })),
                    )
            }))
            .into_any_element()
    }

    fn render_section_tabs(&self, cx: &mut Context<Self>) -> AnyElement {
        let tab = |id: &'static str,
                   label: &'static str,
                   section: SidebarSection,
                   cx: &mut Context<Self>| {
            let active = self.sidebar_section == section;
            div()
                .id(id)
                .px_1()
                .cursor_pointer()
                .text_sm()
                .when(active, |el| {
                    el.text_color(cx.theme().foreground)
                        .font_weight(FontWeight::MEDIUM)
                })
                .when(!active, |el| {
                    el.text_color(cx.theme().muted_foreground)
                        .hover(|el| el.text_color(cx.theme().foreground))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.sidebar_section = section;
                    this.query_to_delete = None;
                    cx.notify();
                }))
                .child(label)
        };
        h_flex()
            .gap_2()
            .child(tab("section-tables", "Tables", SidebarSection::Tables, cx))
            .child(tab(
                "section-queries",
                "Queries",
                SidebarSection::Queries,
                cx,
            ))
            .into_any_element()
    }

    /// Connection label and active table (if a table tab is active), for the title bar.
    fn title_parts(&self, cx: &App) -> (String, Option<String>) {
        let table = self
            .tabs
            .active()
            .map(|tab| tab.read(cx).title().to_string());
        (self.label.clone(), table)
    }

    fn tab_context(&self) -> TabContext {
        TabContext {
            pool: self.pool.clone(),
            connection: self.label.clone(),
            schema: self.schema.clone(),
            guard: self.guard,
        }
    }

    /// Read the table list and the schema for autocompletion (on connect, ⌘R, or after DDL).
    /// The current list stays visible until the new one arrives.
    fn load_tables(&mut self, cx: &mut Context<Self>) {
        if self.refreshing {
            return;
        }
        // The first load is the connection itself; later ones are refreshes worth confirming.
        let is_refresh = !matches!(self.status, Status::Connecting);
        self.refreshing = true;
        self.refresh_generation += 1;
        let generation = self.refresh_generation;
        cx.notify();

        let pool = self.pool.clone();
        let tables = db_runtime().spawn(async move {
            let mut conn = pool.acquire().await?;
            list_tables(&mut conn).await
        });
        let pool = self.pool.clone();
        let columns = db_runtime().spawn(async move {
            let mut conn = pool.acquire().await?;
            schema_columns(&mut conn).await
        });
        // Keep the spinner up long enough to be seen; a refresh usually takes milliseconds.
        let min_visible = cx.background_executor().timer(MIN_SPINNER_TIME);

        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let status = match tables.await {
                Ok(Ok(tables)) => Status::Connected(tables),
                Ok(Err(err)) => Status::Failed(tableshift::db::errors::describe(&err)),
                Err(err) => Status::Failed(format!("database task failed: {err}")),
            };
            // Autocompletion works without it, so a failure here only leaves suggestions as they were.
            let columns = columns.await.ok().and_then(Result::ok);
            min_visible.await;

            let succeeded = matches!(status, Status::Connected(_));
            this.update(cx, |this, cx| {
                this.status = status;
                if let Some(columns) = columns {
                    *this.schema.borrow_mut() = SchemaIndex::new(columns);
                }
                this.refreshing = false;
                this.refreshed = is_refresh && succeeded;
                cx.notify();
            })
            .ok();

            // Hide the confirmation after a moment, unless a newer refresh started meanwhile.
            cx.background_executor().timer(CONFIRMATION_TIME).await;
            this.update(cx, |this, cx| {
                if this.refresh_generation == generation {
                    this.refreshed = false;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Open the table in its own tab, or focus the tab where it is already open.
    fn open_table(&mut self, table: TableRef, window: &mut Window, cx: &mut Context<Self>) {
        let ctx = self.tab_context();
        let key = table.clone();
        let mut created = None;
        self.tabs.open(Some(key), || {
            let tab = cx.new(|cx| TabView::table(ctx, table, window, cx));
            created = Some(tab.clone());
            tab
        });
        if let Some(tab) = created {
            self.watch_tab(&tab, window, cx);
        }
        cx.notify();
    }

    /// Re-render when a tab changes (titles show unsaved edits) and refresh the history
    /// panel when a tab runs a query.
    fn watch_tab(&self, tab: &Entity<TabView>, window: &mut Window, cx: &mut Context<Self>) {
        cx.observe(tab, |_, _, cx| cx.notify()).detach();
        // Foreign-key arrow: open (or focus) the referenced table, filtered to the value.
        cx.subscribe(tab, |this, _, _: &QueriesChanged, cx| {
            this.load_saved_queries(cx)
        })
        .detach();
        cx.subscribe_in(tab, window, |this, _, event: &OpenReference, window, cx| {
            let reference = event.0.clone();
            this.open_table(reference.table.clone(), window, cx);
            if let Some(target) = this.tabs.active().cloned() {
                target.update(cx, |tab, cx| tab.filter_by(reference.conditions, cx));
            }
        })
        .detach();
        cx.subscribe(tab, |this, _, event: &QueryRan, cx| {
            if let Some(history) = &this.history {
                history.update(cx, |history, cx| history.reload(cx));
            }
            // A new or dropped table should show up in the list and in autocompletion at once.
            if event.schema_changed {
                this.load_tables(cx);
            }
        })
        .detach();
    }

    fn toggle_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.history.take().is_some() {
            self._history_subscription = None;
        } else {
            let panel = cx.new(|cx| HistoryPanel::new(window, cx));
            self._history_subscription =
                Some(
                    cx.subscribe_in(&panel, window, |this, _, event: &OpenSql, window, cx| {
                        this.open_sql(event.0.clone(), window, cx);
                    }),
                );
            self.history = Some(panel);
        }
        cx.notify();
    }

    /// Reopen past SQL: in the active query tab, or in a new query tab when a table is active.
    fn open_sql(&mut self, sql: String, window: &mut Window, cx: &mut Context<Self>) {
        let target = match self.tabs.active().filter(|tab| tab.read(cx).is_query_tab()) {
            Some(tab) => tab.clone(),
            None => {
                self.new_query_tab(window, cx);
                let Some(tab) = self.tabs.active().cloned() else {
                    return;
                };
                tab
            }
        };
        target.update(cx, |tab, cx| tab.set_sql(sql, window, cx));
        cx.notify();
    }

    fn new_query_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.query_counter += 1;
        let title: SharedString = format!("Query {}", self.query_counter).into();
        let ctx = self.tab_context();
        let tab = cx.new(|cx| TabView::query(ctx, title, window, cx));
        self.watch_tab(&tab, window, cx);
        let editor = tab.read(cx).editor();
        editor.update(cx, |editor, cx| editor.focus(window, cx));
        self.tabs.open(None, || tab);
        cx.notify();
    }

    /// Close a tab unless it holds unsaved edits; then it is focused to show why.
    fn close_tab(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(ix).cloned() else {
            return;
        };
        if tab.update(cx, |tab, cx| tab.block_on_pending(cx)) {
            self.tabs.activate(ix);
        } else {
            self.tabs.close(ix);
        }
        cx.notify();
    }

    fn save_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.active().cloned() {
            tab.update(cx, |tab, cx| tab.save_changes(window, cx));
        }
    }

    /// Minimal tab strip: icon + title; the active tab in full text color with an accent
    /// underline, others muted; the close button shows on the active or hovered tab.
    fn render_tab_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.tabs.active_index();
        let muted = cx.theme().muted_foreground;
        let accent = cx.theme().primary;
        let tabs: Vec<AnyElement> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(ix, tab)| {
                let tab = tab.read(cx);
                let is_active = active == Some(ix);
                let pending = tab.pending_count(cx) > 0 || tab.has_unsaved_query(cx);
                let group: SharedString = format!("tab-{ix}").into();
                h_flex()
                    .id(("tab", ix))
                    .group(group.clone())
                    .h(px(34.))
                    .px_3()
                    .gap_2()
                    .border_b_2()
                    .cursor_pointer()
                    .text_sm()
                    .when(is_active, |el| {
                        el.border_color(accent).text_color(cx.theme().foreground)
                    })
                    .when(!is_active, |el| {
                        el.border_color(gpui_kit::transparent_black())
                            .text_color(muted)
                            .hover(|el| el.text_color(cx.theme().foreground))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.tabs.activate(ix);
                        cx.notify();
                    }))
                    .child(
                        Icon::new(if tab.is_query_tab() {
                            IconName::SquareTerminal
                        } else {
                            IconName::Table2
                        })
                        .size_3p5(),
                    )
                    .child(tab.title())
                    .when(pending, |el| {
                        el.child(div().size(px(6.)).rounded_full().bg(cx.theme().warning))
                    })
                    .child(
                        div()
                            .id(("close-tab", ix))
                            .rounded_sm()
                            .when(!is_active, |el| {
                                el.invisible().group_hover(group, |el| el.visible())
                            })
                            .hover(|el| el.bg(cx.theme().secondary))
                            .tooltip(|window, cx| {
                                gpui_kit::component::tooltip::Tooltip::new("Close tab (⌘W)")
                                    .build(window, cx)
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.close_tab(ix, cx);
                            }))
                            .child(Icon::new(IconName::X).size_3()),
                    )
                    .into_any_element()
            })
            .collect();
        h_flex()
            .id("tab-strip")
            .px_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .overflow_x_scroll()
            .children(tabs)
    }

    /// Open the ⌘P palette (or close it if open). Only once the tables are loaded.
    fn toggle_quick_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.quick_open.take().is_none() && matches!(self.status, Status::Connected(_)) {
            let state = cx.new(|cx| gpui_kit::component::command::CommandState::new(window, cx));
            state.update(cx, |state, cx| state.focus(window, cx));
            self.quick_open = Some(state);
        }
        cx.notify();
    }

    /// Tables matching the palette's query, best first; Enter or a click opens one.
    fn render_quick_open(
        &self,
        state: &Entity<gpui_kit::component::command::CommandState>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        use gpui_kit::component::command::{Command, CommandItem};
        let tables = match &self.status {
            Status::Connected(tables) => tables.as_slice(),
            _ => &[],
        };
        let query = state.read(cx).query(cx);
        let ranked: std::rc::Rc<Vec<TableRef>> = std::rc::Rc::new(
            tableshift::table_search::rank_tables(tables, &query)
                .into_iter()
                .map(|ix| tables[ix].clone())
                .collect(),
        );
        let items = ranked.iter().map(|table| {
            let full = format!("{}.{}", table.schema, table.name);
            // Tables outside public show their schema, so same-named tables stay apart.
            let label = if table.schema == "public" {
                table.name.clone()
            } else {
                full.clone()
            };
            CommandItem::new()
                .icon(IconName::Table2)
                .label(label)
                .keywords([full])
        });
        let this = cx.entity().downgrade();
        let close = this.clone();
        v_flex()
            .id("quick-open-backdrop")
            .absolute()
            .inset_0()
            .items_center()
            .pt(px(96.))
            .bg(gpui_kit::black().opacity(0.25))
            .on_click(cx.listener(|this, _, _, cx| {
                this.quick_open = None;
                cx.notify();
            }))
            .child(
                div()
                    .id("quick-open-card")
                    .w(px(520.))
                    .rounded_lg()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().background)
                    .shadow_lg()
                    .overflow_hidden()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        Command::new(state)
                            .placeholder("Open table…")
                            .highlight_matches(true)
                            .max_h(px(360.))
                            .items(items)
                            .empty(|_, _, cx| {
                                div()
                                    .p_4()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("No table matches")
                            })
                            .on_confirm(move |path, window, cx| {
                                let Some(table) = ranked.get(path.row).cloned() else {
                                    return;
                                };
                                this.update(cx, |this, cx| {
                                    this.quick_open = None;
                                    this.open_table(table, window, cx);
                                })
                                .ok();
                            })
                            .on_cancel(move |_, cx| {
                                close
                                    .update(cx, |this, cx| {
                                        this.quick_open = None;
                                        cx.notify();
                                    })
                                    .ok();
                            }),
                    ),
            )
    }

    /// Tabs with edits or a query not saved yet.
    fn unsaved_tab_count(&self, cx: &App) -> usize {
        self.tabs
            .iter()
            .filter(|tab| {
                let tab = tab.read(cx);
                tab.pending_count(cx) > 0 || tab.has_unsaved_query(cx)
            })
            .count()
    }

    fn toggle_shortcuts(&mut self, cx: &mut Context<Self>) {
        self.show_shortcuts = !self.show_shortcuts;
        cx.notify();
    }

    /// Centered list of shortcuts over a dimmed window; a click outside closes it.
    fn render_shortcuts(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let keycap = |keys: &'static str| {
            div()
                .flex_none()
                .px_1p5()
                .py_0p5()
                .rounded_sm()
                .border_1()
                .border_color(theme.border)
                .bg(theme.secondary)
                .text_xs()
                .text_color(theme.foreground)
                .child(keys)
        };
        let sections = SHORTCUTS.iter().map(|(title, items)| {
            v_flex()
                .gap_0p5()
                .child(
                    div()
                        .pb_1()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.muted_foreground)
                        .child(title.to_uppercase()),
                )
                .children(items.iter().map(|(keys, action)| {
                    h_flex()
                        .gap_4()
                        .py_1()
                        .justify_between()
                        // min_w_0 lets the description wrap instead of spilling out of the card.
                        .child(div().flex_1().min_w_0().text_sm().child(*action))
                        .child(keycap(keys))
                }))
        });
        div()
            .id("shortcuts-backdrop")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui_kit::black().opacity(0.4))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_shortcuts(cx)))
            .child(
                v_flex()
                    .id("shortcuts-card")
                    .w(px(440.))
                    .max_h(px(620.))
                    .rounded_lg()
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.background)
                    .shadow_lg()
                    .overflow_hidden()
                    // Clicks inside the card do not close it.
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        h_flex()
                            .px_5()
                            .py_3()
                            .justify_between()
                            .border_b_1()
                            .border_color(theme.border)
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child("Keyboard shortcuts"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child("⌘/ or click outside to close"),
                            ),
                    )
                    .child(
                        v_flex()
                            .id("shortcuts-list")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .px_5()
                            .py_4()
                            .gap_4()
                            .children(sections),
                    ),
            )
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let active_table = self.tabs.active_key();
        let body = match &self.status {
            Status::Connecting => v_flex().child(Label::new("Connecting…")),
            Status::Failed(err) => v_flex()
                .gap_1()
                .child(Label::new("Connection failed").text_color(cx.theme().danger))
                .child(Label::new(err.clone()).text_color(cx.theme().muted_foreground)),
            Status::Connected(tables) if tables.is_empty() => {
                v_flex().child(Label::new("No tables").text_color(cx.theme().muted_foreground))
            }
            Status::Connected(tables) => {
                let filter = self.table_filter.read(cx).value().to_string();
                let groups = group_tables(tables, &filter);
                if groups.is_empty() {
                    v_flex().child(
                        Label::new("No matching tables")
                            .text_sm()
                            .text_color(cx.theme().muted_foreground),
                    )
                } else {
                    let mut ix: usize = 0;
                    v_flex()
                        .gap_2()
                        .children(groups.into_iter().map(|(schema, members)| {
                            let rows = members.into_iter().map(|table| {
                                ix += 1;
                                let selected = active_table == Some(table);
                                let target = table.clone();
                                div()
                                    .id(("table", ix))
                                    .px_2()
                                    .py_1()
                                    .rounded_md()
                                    .truncate()
                                    .text_sm()
                                    .cursor_pointer()
                                    .when(selected, |el| {
                                        el.bg(cx.theme().sidebar_accent)
                                            .text_color(cx.theme().sidebar_accent_foreground)
                                    })
                                    .when(!selected, |el| {
                                        el.hover(|el| el.bg(cx.theme().sidebar_accent))
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.open_table(target.clone(), window, cx)
                                    }))
                                    .child(table.name.clone())
                            });
                            v_flex()
                                .child(
                                    div()
                                        .px_2()
                                        .pb_1()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(schema.to_uppercase()),
                                )
                                .children(rows.collect::<Vec<_>>())
                        }))
                }
            }
        };

        let body = match self.sidebar_section {
            SidebarSection::Tables => body.into_any_element(),
            SidebarSection::Queries => self.render_saved_queries(cx),
        };

        // Fixed header (connection, title, filter) over a scrolling list; padding lives on
        // the inner blocks so every row lines up with the same left edge.
        v_flex()
            .w(px(280.))
            .flex_none()
            .h_full()
            .border_r_1()
            .border_color(cx.theme().sidebar_border)
            .bg(cx.theme().sidebar)
            // The connection is in the title bar; the sidebar starts with its own subject.
            .child({
                let workspace = cx.entity().downgrade();
                h_flex()
                    .px_3()
                    .pt_3()
                    .pb_1()
                    .justify_between()
                    .child(self.render_section_tabs(cx))
                    .child(
                        h_flex()
                            .gap_1()
                            .when(self.refreshed, |el| {
                                el.child(
                                    h_flex()
                                        .gap_1()
                                        .text_xs()
                                        .text_color(cx.theme().success)
                                        .child(Icon::new(IconName::Check).size_3())
                                        .child("Updated"),
                                )
                            })
                            .child(
                                Button::new("refresh-schema")
                                    .ghost()
                                    .xsmall()
                                    .loading(self.refreshing)
                                    .icon(Icon::new(IconName::RefreshCw))
                                    .tooltip("Refresh tables and schema (⌘R)")
                                    .on_click(cx.listener(|this, _, _, cx| this.load_tables(cx))),
                            )
                            .child(
                                Button::new("connection-menu")
                                    .ghost()
                                    .xsmall()
                                    .icon(Icon::new(IconName::Ellipsis))
                                    .tooltip("Connection")
                                    .dropdown_menu(move |menu, _, cx| {
                                        let dark = cx.theme().is_dark();
                                        let workspace = workspace.clone();
                                        menu.item(
                                            PopupMenuItem::new(theme_mode::toggle_label(cx))
                                                .icon(Icon::new(if dark {
                                                    IconName::Sun
                                                } else {
                                                    IconName::Moon
                                                }))
                                                .on_click(|_, window, cx| {
                                                    theme_mode::toggle(window, cx)
                                                }),
                                        )
                                        .item({
                                            let workspace = workspace.clone();
                                            PopupMenuItem::new("Keyboard shortcuts  ⌘/").on_click(
                                                move |_, _, cx| {
                                                    workspace
                                                        .update(cx, |this, cx| {
                                                            this.toggle_shortcuts(cx)
                                                        })
                                                        .ok();
                                                },
                                            )
                                        })
                                        .separator()
                                        .item(
                                            PopupMenuItem::new("Disconnect")
                                                .icon(Icon::new(IconName::LogOut))
                                                .on_click(move |_, _, cx| {
                                                    workspace
                                                        .update(cx, |_, cx| cx.emit(Disconnect))
                                                        .ok();
                                                }),
                                        )
                                    }),
                            ),
                    )
            })
            .when(matches!(self.status, Status::Connected(_)), |el| {
                el.child(
                    div()
                        .px_3()
                        .pb_2()
                        .child(Input::new(&self.table_filter).small().cleanable(true)),
                )
            })
            .child(
                v_flex()
                    .id("sidebar-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_2()
                    .pb_3()
                    .child(body),
            )
    }
}

impl EventEmitter<Disconnect> for TableShift {}

impl Render for TableShift {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match self.tabs.active() {
            Some(tab) => div()
                .flex_1()
                .min_h_0()
                .child(tab.clone())
                .into_any_element(),
            None => v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .child(
                    Label::new("Open a table from the list or press ⌘T for a new query")
                        .text_color(cx.theme().muted_foreground),
                )
                .into_any_element(),
        };

        let workspace = h_flex()
            .size_full()
            .items_start()
            .on_action(
                cx.listener(|this, _: &SaveChanges, window, cx| this.save_active(window, cx)),
            )
            .on_action(cx.listener(|this, _: &ToggleShortcuts, _, cx| this.toggle_shortcuts(cx)))
            .on_action(
                cx.listener(|this, _: &QuickOpen, window, cx| this.toggle_quick_open(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &NewQueryTab, window, cx| this.new_query_tab(window, cx)),
            )
            .on_action(cx.listener(|this, _: &RefreshSchema, _, cx| this.load_tables(cx)))
            .on_action(cx.listener(|this, _: &CloseTab, _, cx| {
                if let Some(ix) = this.tabs.active_index() {
                    this.close_tab(ix, cx);
                }
            }))
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(self.render_sidebar(cx))
            .child(
                v_flex()
                    .flex_1()
                    .h_full()
                    .min_w_0()
                    .child(self.render_tab_bar(cx))
                    .child(content),
            )
            .children(self.history.clone());

        div()
            .relative()
            .size_full()
            .child(workspace)
            .when(self.show_shortcuts, |el| {
                el.child(self.render_shortcuts(cx))
            })
            .when_some(self.quick_open.clone(), |el, state| {
                el.child(self.render_quick_open(&state, cx))
            })
    }
}

enum Screen {
    Form(Entity<ConnectForm>),
    Workspace(Entity<TableShift>),
}

/// Root view: the connection form until a pool is open, then the workspace.
struct Root {
    settings: ConnectionSettings,
    screen: Screen,
    _subscription: Option<Subscription>,
    /// Re-renders the title bar when the workspace's active tab changes.
    _workspace_observer: Option<Subscription>,
    _appearance: Subscription,
    /// Name of the saved connection being opened from the title bar menu.
    switching: Option<String>,
    /// Environment of the open connection, from the saved connection it matches.
    environment: Option<tableshift::store::Environment>,
}

impl Root {
    fn new(settings: ConnectionSettings, window: &mut Window, cx: &mut Context<Self>) -> Self {
        theme_mode::init(window, cx);
        let appearance = cx.observe_window_appearance(window, |_, window, cx| {
            theme_mode::follow_system(window, cx);
        });
        let (screen, subscription, observer) = Self::form_screen(&settings, window, cx);
        Self {
            settings,
            screen,
            _subscription: Some(subscription),
            _workspace_observer: Some(observer),
            _appearance: appearance,
            switching: None,
            environment: None,
        }
    }

    fn form_screen(
        settings: &ConnectionSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Screen, Subscription, Subscription) {
        let form = cx.new(|cx| ConnectForm::new(settings, window, cx));
        let subscription =
            cx.subscribe_in(&form, window, |this, _, event: &Connected, window, cx| {
                this.show_workspace(event.pool.clone(), event.settings.clone(), window, cx);
            });
        // The title bar follows the launcher (selected connection's stripe, form title).
        let observer = cx.observe(&form, |_, _, cx| cx.notify());
        (Screen::Form(form), subscription, observer)
    }

    fn show_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (screen, subscription, observer) = Self::form_screen(&self.settings, window, cx);
        self.screen = screen;
        self._subscription = Some(subscription);
        self._workspace_observer = Some(observer);
        cx.notify();
    }

    fn show_workspace(
        &mut self,
        pool: PgPool,
        settings: ConnectionSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let label = settings.label();
        // Tag the workspace with the environment of the saved connection it matches.
        self.environment = app_store::get(cx)
            .and_then(|store| store.config().ok())
            .and_then(|config| {
                config
                    .connections
                    .into_iter()
                    .find(|saved| saved.matches(&settings))
            })
            .and_then(|saved| saved.environment);
        self.settings = settings;
        let guard = self
            .environment
            .filter(|environment| environment.is_risky());
        let workspace = cx.new(|cx| TableShift::new(pool, label, guard, window, cx));
        self._subscription =
            Some(
                cx.subscribe_in(&workspace, window, |this, _, _: &Disconnect, window, cx| {
                    this.show_form(window, cx);
                }),
            );
        self._workspace_observer = Some(cx.observe(&workspace, |_, _, cx| cx.notify()));
        self.screen = Screen::Workspace(workspace);
        cx.notify();
    }

    /// Switch to a saved connection from the title bar, asking first when tabs have
    /// unsaved changes, since switching closes them.
    fn switch_to(&mut self, saved: SavedConnection, window: &mut Window, cx: &mut Context<Self>) {
        let Screen::Workspace(workspace) = &self.screen else {
            return;
        };
        if self.switching.is_some() || saved.matches(&self.settings) {
            return;
        }
        let unsaved = workspace.read(cx).unsaved_tab_count(cx);
        if unsaved == 0 {
            self.connect_saved(saved, window, cx);
            return;
        }
        let detail = format!(
            "{unsaved} tab{} unsaved changes. Switching to \"{}\" closes {} and discards them.",
            if unsaved == 1 { " has" } else { "s have" },
            saved.name,
            if unsaved == 1 { "it" } else { "them" },
        );
        let answer = window.prompt(
            PromptLevel::Warning,
            "Discard unsaved changes?",
            Some(&detail),
            &["Switch", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await == Ok(0) {
                this.update_in(cx, |this, window, cx| this.connect_saved(saved, window, cx))
                    .ok();
            }
        })
        .detach();
    }

    /// Open `saved` (password from the Keychain); the current workspace stays until it
    /// connects, and stays if it fails.
    fn connect_saved(
        &mut self,
        saved: SavedConnection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (settings, handle) = match connect_form::start_saved(&saved, cx) {
            Ok(started) => started,
            Err(err) => {
                let message = format!("Could not connect to \"{}\"", saved.name);
                let _answer =
                    window.prompt(PromptLevel::Critical, &message, Some(&err), &["OK"], cx);
                return;
            }
        };
        self.switching = Some(saved.name.clone());
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = connect_form::outcome(handle.await);
            this.update_in(cx, |this, window, cx| {
                this.switching = None;
                match result {
                    Ok(pool) => this.show_workspace(pool, settings, window, cx),
                    Err(err) => {
                        let message = format!("Could not connect to \"{}\"", saved.name);
                        let _answer =
                            window.prompt(PromptLevel::Critical, &message, Some(&err), &["OK"], cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Minimal title: a green "connected" dot, database, host and active table, centered;
    /// new-query and history as icon buttons on the right.
    fn render_title_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let workspace = match &self.screen {
            Screen::Workspace(workspace) => workspace,
            Screen::Form(form) => return Self::render_launcher_title_bar(form, cx),
        };
        let (connection, table, history_open) = {
            let workspace = workspace.read(cx);
            let (connection, table) = workspace.title_parts(cx);
            (connection, table, workspace.history.is_some())
        };
        // "user@host:port/db" → "db" and "host".
        let database = connection
            .rsplit('/')
            .next()
            .unwrap_or(&connection)
            .to_string();
        let host = connection
            .split('@')
            .nth(1)
            .and_then(|rest| rest.split([':', '/']).next())
            .unwrap_or("")
            .to_string();
        let on_new = workspace.downgrade();
        let on_history = workspace.downgrade();
        let on_manage = workspace.downgrade();
        let root = cx.entity().downgrade();
        let current = self.settings.clone();

        // The connection is a menu: saved connections to switch to, and the manager.
        let connection_button = Button::new("connection-switcher")
            .ghost()
            .xsmall()
            .tooltip("Switch connection")
            .child(
                h_flex()
                    .gap_2()
                    .text_xs()
                    .child(div().size(px(6.)).rounded_full().bg(
                        match (&self.switching, self.environment) {
                            (Some(_), _) => cx.theme().muted_foreground,
                            (None, Some(environment)) => env_style::color(environment, cx),
                            (None, None) => cx.theme().success,
                        },
                    ))
                    .child(match &self.switching {
                        Some(name) => div()
                            .text_color(muted)
                            .child(format!("Connecting to {name}…")),
                        None => div().child(
                            h_flex()
                                .gap_2()
                                .child(div().font_weight(FontWeight::MEDIUM).child(database))
                                .child(div().text_color(muted).child(host)),
                        ),
                    })
                    .when_some(
                        self.environment.filter(|_| self.switching.is_none()),
                        |el, environment| el.child(env_style::tag(environment, cx)),
                    )
                    .child(Icon::new(IconName::ChevronDown).size_3().text_color(muted)),
            )
            .dropdown_menu(move |menu, _, cx| {
                let saved = app_store::get(cx)
                    .and_then(|store| store.config().ok())
                    .map(|c| c.connections)
                    .unwrap_or_default();
                let mut menu = menu.label("Connections");
                if saved.is_empty() {
                    menu = menu.item(PopupMenuItem::new("No saved connections").disabled(true));
                }
                for connection in saved {
                    let is_current = connection.matches(&current);
                    let environment = connection
                        .environment
                        .map(|environment| format!("  ·  {}", environment.label().to_uppercase()))
                        .unwrap_or_default();
                    let label = format!(
                        "{}  ·  {}/{}{environment}",
                        connection.name, connection.host, connection.database
                    );
                    let root = root.clone();
                    menu = menu.item(PopupMenuItem::new(label).checked(is_current).on_click(
                        move |_, window, cx| {
                            root.update(cx, |root, cx| {
                                root.switch_to(connection.clone(), window, cx)
                            })
                            .ok();
                        },
                    ));
                }
                let on_manage = on_manage.clone();
                menu.separator().item(
                    PopupMenuItem::new("Connection manager…")
                        .icon(Icon::new(IconName::LogOut))
                        .on_click(move |_, _, cx| {
                            on_manage.update(cx, |_, cx| cx.emit(Disconnect)).ok();
                        }),
                )
            });

        let center = h_flex()
            .gap_2()
            .text_xs()
            .child(connection_button)
            .children(table.map(|table| {
                h_flex()
                    .gap_2()
                    .child(div().text_color(muted).child("/"))
                    .child(div().font_weight(FontWeight::MEDIUM).child(table))
            }));
        let actions = h_flex()
            .gap_1()
            .child(
                Button::new("title-new-query")
                    .ghost()
                    .xsmall()
                    .icon(Icon::new(IconName::Plus))
                    .tooltip("New query (⌘T)")
                    .on_click(move |_, window, cx| {
                        on_new
                            .update(cx, |this, cx| this.new_query_tab(window, cx))
                            .ok();
                    }),
            )
            .child(
                Button::new("title-history")
                    .ghost()
                    .xsmall()
                    .icon(Icon::new(IconName::Clock))
                    .selected(history_open)
                    .tooltip("Query history")
                    .on_click(move |_, window, cx| {
                        on_history
                            .update(cx, |this, cx| this.toggle_history(window, cx))
                            .ok();
                    }),
            );
        // A thin stripe in the environment's color along the top edge of the window.
        let stripe = self.environment.map(|environment| {
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .h(px(2.))
                .bg(env_style::color(environment, cx))
        });
        TitleBar::new()
            .children(stripe)
            .child(
                h_flex()
                    .flex_1()
                    .pr_2()
                    .child(div().flex_1())
                    .child(center)
                    .child(h_flex().flex_1().justify_end().child(actions)),
            )
            .into_any_element()
    }
}

impl Root {
    /// The start window's title: "tableshift — Connect", the theme toggle on the right and
    /// a stripe in the selected connection's environment color.
    fn render_launcher_title_bar(form: &Entity<ConnectForm>, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let (form_title, environment) = {
            let form = form.read(cx);
            (form.form_title(), form.accent_environment(cx))
        };
        // Laid over the bar's bottom border across the whole window width; inside the
        // TitleBar it would start after the traffic-light padding.
        let stripe = environment.map(|environment| {
            div()
                .absolute()
                .bottom_0()
                .left_0()
                .right_0()
                .h(px(2.))
                .bg(env_style::color(environment, cx))
        });
        let bar = TitleBar::new().child(
            h_flex()
                .flex_1()
                .pr_2()
                .child(div().flex_1())
                .child(
                    h_flex()
                        .gap_1()
                        .text_xs()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child("tableshift"))
                        .child(
                            div()
                                .text_color(muted)
                                .child(format!("— {}", form_title.unwrap_or("Connect"))),
                        ),
                )
                .child(
                    h_flex().flex_1().justify_end().child(
                        Button::new("toggle-theme")
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(if cx.theme().is_dark() {
                                IconName::Sun
                            } else {
                                IconName::Moon
                            }))
                            .tooltip(theme_mode::toggle_label(cx))
                            .on_click(|_, window, cx| theme_mode::toggle(window, cx)),
                    ),
                ),
        );
        div()
            .flex_none()
            .relative()
            .child(bar)
            .children(stripe)
            .into_any_element()
    }
}

impl Render for Root {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let screen = match &self.screen {
            Screen::Form(form) => form.clone().into_any_element(),
            Screen::Workspace(workspace) => workspace.clone().into_any_element(),
        };
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            // The title bar replaces the system one: traffic lights inline with the title.
            .child(self.render_title_bar(cx))
            .child(div().flex_1().min_h_0().overflow_hidden().child(screen))
    }
}

/// Initial form values: `DATABASE_URL` when set, otherwise the local server as the OS user.
fn initial_settings() -> ConnectionSettings {
    match std::env::var("DATABASE_URL") {
        Ok(url) => ConnectionSettings::from_url(&url),
        Err(_) => ConnectionSettings {
            host: "localhost".into(),
            port: "5432".into(),
            user: std::env::var("USER").unwrap_or_default(),
            password: String::new(),
            database: "postgres".into(),
        },
    }
}

fn main() {
    // Answered before any window opens (Homebrew's test runs this).
    if std::env::args()
        .skip(1)
        .any(|arg| arg == "--version" || arg == "-V")
    {
        println!("tableshift {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let settings = initial_settings();

    // Without an asset source SVG icons render empty; `AllAssets` embeds the full catalog
    // (the default `Assets` only has a subset, missing e.g. trash, download and arrow-up-right).
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            app_store::init(cx);
            app_store::init_history(cx);
            app_store::init_queries(cx);
            cx.bind_keys(connect_form::key_bindings());
            cx.bind_keys([
                KeyBinding::new("cmd-s", SaveChanges, None),
                KeyBinding::new("cmd-t", NewQueryTab, None),
                KeyBinding::new("cmd-w", CloseTab, None),
                KeyBinding::new("cmd-r", RefreshSchema, None),
                KeyBinding::new("cmd-/", ToggleShortcuts, None),
                KeyBinding::new("cmd-p", QuickOpen, None),
                KeyBinding::new("cmd-i", tab_view::FormatSql, None),
                KeyBinding::new("cmd-e", tab_view::ExplainQuery, None),
                KeyBinding::new("cmd-shift-enter", tab_view::RunAllStatements, None),
                KeyBinding::new("cmd-.", tab_view::CancelQuery, None),
                // Only for the cell editor inside the grid; other inputs keep their own Escape.
                KeyBinding::new(
                    "escape",
                    tab_view::CancelCellEdit,
                    Some("DataTable > Input"),
                ),
                // The grid copies its selected row; inputs inside it keep their own ⌘C.
                KeyBinding::new("cmd-c", tab_view::CopyRow, Some("DataTable")),
                // macOS list keys: ⇧ extends the selection, ⌘ goes to the first / last row.
                KeyBinding::new("shift-up", tab_view::ExtendSelectionUp, Some("DataTable")),
                KeyBinding::new(
                    "shift-down",
                    tab_view::ExtendSelectionDown,
                    Some("DataTable"),
                ),
                KeyBinding::new(
                    "cmd-shift-up",
                    tab_view::ExtendSelectionToStart,
                    Some("DataTable"),
                ),
                KeyBinding::new(
                    "cmd-shift-down",
                    tab_view::ExtendSelectionToEnd,
                    Some("DataTable"),
                ),
                KeyBinding::new(
                    "cmd-up",
                    gpui_kit::base::actions::SelectFirst,
                    Some("DataTable"),
                ),
                KeyBinding::new(
                    "cmd-down",
                    gpui_kit::base::actions::SelectLast,
                    Some("DataTable"),
                ),
                KeyBinding::new("cmd-shift-c", tab_view::CopyRowAsInsert, Some("DataTable")),
                // Undo unsaved grid changes; inputs inside the grid keep their own text undo.
                KeyBinding::new("cmd-z", tab_view::UndoChange, Some("DataTable")),
                KeyBinding::new("cmd-shift-z", tab_view::RedoChange, Some("DataTable")),
                // Only when the grid itself is focused; a cell editor's input handles these keys first.
                KeyBinding::new("backspace", tab_view::ToggleDeleteRow, Some("DataTable")),
                KeyBinding::new("delete", tab_view::ToggleDeleteRow, Some("DataTable")),
            ]);
            let options = WindowOptions {
                titlebar: Some(TitleBar::title_bar_options()),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| Root::new(settings, window, cx))
            })
            .expect("Failed to open window");
        });
}
