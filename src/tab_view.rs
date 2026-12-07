use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Editor, EditorState, Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::resizable::{resizable_panel, v_resizable};
use gpui_kit::component::table::{DataTable, TableEvent, TableState};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use sqlx::PgPool;
use tableshift::db::errors::describe;
use tableshift::db::postgres::{
    TableStructure, export_table_csv, export_table_json, run_query_cancellable, table_structure,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum ExportFormat {
    Csv,
    Json,
}

impl ExportFormat {
    fn extension(self) -> &'static str {
        match self {
            ExportFormat::Csv => "csv",
            ExportFormat::Json => "json",
        }
    }
}
use tableshift::db::{QueryOutcome, TableRef};

use std::cell::RefCell;
use std::rc::Rc;

use tableshift::completion::SchemaIndex;

use crate::app_store;
use crate::details_panel::DetailsPanel;
use crate::filter_bar::FilterBar;
use crate::rows_table::{CopyFormat, RowsDelegate};
use crate::runtime::db_runtime;
use crate::sql_completions::SqlCompletions;

actions!(
    tableshift,
    [
        ToggleDeleteRow,
        CancelQuery,
        CancelCellEdit,
        CopyRow,
        CopyRowAsInsert,
        CopyRowAsUpdate,
        UndoChange,
        RedoChange,
        FormatSql,
        RunAllStatements,
        ExplainQuery,
        ExtendSelectionUp,
        ExtendSelectionDown,
        ExtendSelectionToStart,
        ExtendSelectionToEnd
    ]
);

/// Where the error shown in the banner comes from, so dismissing clears the right one.
enum ErrorSource {
    Query,
    Table,
    /// A page failed to load; it stays until the view changes.
    Load,
}

/// What every tab of one connection shares.
#[derive(Clone)]
pub struct TabContext {
    pub pool: PgPool,
    /// Connection label recorded in the query history (never a password).
    pub connection: String,
    /// Tables and columns for autocompletion, filled once the schema loads.
    pub schema: Rc<RefCell<SchemaIndex>>,
    /// Staging or production: saving, writing SQL and imports ask first.
    pub guard: Option<tableshift::store::Environment>,
}

/// A CSV file picked for import, shown as a preview until imported or cancelled.
struct ImportState {
    file_name: String,
    bytes: std::sync::Arc<Vec<u8>>,
    csv: tableshift::import::CsvFile,
    /// Table column for each CSV column; `None` when the table has no such column.
    mapping: Vec<Option<String>>,
    running: bool,
    error: Option<String>,
}

/// Emitted after a query is saved, so the sidebar list refreshes.
pub struct QueriesChanged;

/// Emitted when a foreign-key arrow asks to open the referenced row.
pub struct OpenReference(pub crate::rows_table::Reference);

pub struct QueryRan {
    /// The query succeeded and created, altered or dropped something.
    pub schema_changed: bool,
}

/// Rows read per round trip when exporting a whole table.
const EXPORT_PAGE_SIZE: i64 = 5_000;

/// Rows kept from an editor query; the rest are counted but not stored.
const MAX_QUERY_ROWS: usize = 10_000;

/// Footer text after running editor SQL.
struct QueryMessage {
    text: String,
    is_error: bool,
}

impl QueryMessage {
    fn from_outcome(outcome: &QueryOutcome) -> Self {
        let text = if outcome.page.columns.is_empty() {
            format!("{} rows affected", outcome.rows_affected)
        } else if outcome.truncated {
            format!("Showing first {} rows", outcome.page.rows.len())
        } else {
            format!("{} rows", outcome.page.rows.len())
        };
        Self {
            text,
            is_error: false,
        }
    }

    fn error(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            is_error: true,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Data,
    Structure,
}

/// One tab: a SQL editor plus a grid showing either a browsed table or query results.
pub struct TabView {
    pool: PgPool,
    /// Staging or production connection: writes ask for confirmation first.
    guard: Option<tableshift::store::Environment>,
    /// Connection label recorded in the query history (never a password).
    connection: String,
    title: SharedString,
    /// The browsed table; `None` for query tabs.
    table: Option<TableRef>,
    mode: Mode,
    /// Loaded on first switch to Structure; `Err` holds the load error.
    structure: Option<Result<TableStructure, String>>,
    rows: Option<Entity<TableState<RowsDelegate>>>,
    /// Shown for browsed tables only, not for query results.
    filter_bar: Option<Entity<FilterBar>>,
    editor: Entity<EditorState>,
    running: bool,
    /// Fields of the selected row (or the table's info), beside the grid.
    details: Option<Entity<DetailsPanel>>,
    /// The details panel is shown; on by default, toggled from the toolbar.
    details_open: bool,
    /// The saved query this tab edits: id, name and the SQL as last saved.
    saved_query: Option<tableshift::saved_queries::SavedQuery>,
    /// Name field shown on the first ⌘S of an unsaved query.
    naming: Option<(Entity<InputState>, Subscription)>,
    /// CSV import preview, shown instead of the grid while open.
    import: Option<ImportState>,
    /// EXPLAIN result shown instead of the grid until closed or a query runs.
    plan: Option<Result<tableshift::explain::Explain, String>>,
    explaining: bool,
    /// Whether the filter bar is open (it also shows while conditions apply).
    filters_open: bool,
    /// Whether the SQL editor is expanded; table tabs start collapsed to give the grid room.
    editor_open: bool,
    /// Set while a query runs; sending stops it on the server.
    cancel: Option<tokio::sync::oneshot::Sender<()>>,
    /// What part of the editor is running ("statement 2 of 3", "selection"), for the footer.
    run_scope: Option<String>,
    /// When the running query started, for the elapsed time in the footer.
    started: Option<std::time::Instant>,
    query_message: Option<QueryMessage>,
    _subscriptions: Vec<Subscription>,
    _table_subscriptions: Vec<Subscription>,
}

impl TabView {
    /// An empty tab with just the SQL editor.
    pub fn query(
        ctx: TabContext,
        title: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let TabContext {
            pool,
            connection,
            schema,
            guard,
        } = ctx;
        let editor = cx.new(|cx| {
            let mut editor = EditorState::new(window, cx)
                .language("sql")
                .line_number(true)
                .placeholder("SELECT * FROM …   (⌘↵ to run)");
            editor.lsp_mut().completion_provider = Some(Rc::new(SqlCompletions { index: schema }));
            editor
        });
        let subscription = cx.subscribe_in(&editor, window, |this, _, event, window, cx| {
            // ⌘↵ runs the statement under the cursor (or the selection). ⌘⇧↵ is the
            // RunAllStatements action: the editor has no binding of its own for it.
            if let InputEvent::PressEnter {
                secondary: true, ..
            } = event
            {
                this.run_editor_query(false, window, cx);
            }
        });
        Self {
            pool,
            guard,
            connection,
            title,
            table: None,
            mode: Mode::Data,
            structure: None,
            rows: None,
            filter_bar: None,
            editor,
            running: false,
            editor_open: true,
            filters_open: false,
            plan: None,
            explaining: false,
            import: None,
            saved_query: None,
            naming: None,
            details: None,
            details_open: true,
            cancel: None,
            started: None,
            run_scope: None,
            query_message: None,
            _subscriptions: vec![subscription],
            _table_subscriptions: Vec::new(),
        }
    }

    /// A tab browsing `table`, with paging, sorting, filtering and editing.
    pub fn table(
        ctx: TabContext,
        table: TableRef,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let pool = ctx.pool.clone();
        let mut this = Self::query(ctx, table.name.clone().into(), window, cx);
        this.table = Some(table.clone());
        this.editor_open = false;
        let state = cx.new(|cx| {
            TableState::new(RowsDelegate::new(pool, table), window, cx)
                .cell_selectable(true)
                // The delegate does not reorder data, so dragged headers would mislabel columns.
                .col_movable(false)
        });
        state.update(cx, |state, cx| state.delegate_mut().load_next_page(cx));
        this._table_subscriptions = vec![
            cx.subscribe_in(
                &state,
                window,
                |this, state, event, window, cx| match *event {
                    TableEvent::ColumnWidthsChanged(ref widths) => {
                        state.update(cx, |state, _| {
                            state.delegate_mut().remember_column_widths(widths)
                        });
                    }
                    TableEvent::SelectCell(row_ix, _) | TableEvent::SelectRow(row_ix) => {
                        state.update(cx, |state, cx| {
                            state.delegate_mut().set_highlighted_row(Some(row_ix), cx)
                        });
                        this.show_details(row_ix, window, cx);
                    }
                    TableEvent::DoubleClickedCell(row_ix, col_ix) => {
                        state.update(cx, |state, cx| {
                            state.delegate_mut().start_edit(row_ix, col_ix, window, cx)
                        });
                    }
                    // Clicking a column name sorts, not only the small sort icon.
                    TableEvent::SelectColumn(col_ix) => state.update(cx, |state, cx| {
                        if state.delegate_mut().header_clicked(col_ix, cx) {
                            state.refresh(cx);
                        }
                    }),
                    _ => {}
                },
            ),
            // Re-render (footer, tab title) whenever the table loads rows or edits change.
            cx.observe(&state, |_, state, cx| {
                // A foreign-key arrow was clicked: let the workspace open the target.
                if let Some(reference) =
                    state.update(cx, |state, _| state.delegate_mut().take_reference_request())
                {
                    cx.emit(OpenReference(reference));
                }
                cx.notify();
            }),
        ];
        this.filter_bar = Some(cx.new(|cx| FilterBar::new(state.clone(), window, cx)));
        this.details = Some(cx.new(|cx| DetailsPanel::new(state.clone(), window, cx)));
        this.rows = Some(state);
        this
    }

    fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        self.mode = mode;
        if mode == Mode::Structure && self.structure.is_none() {
            self.load_structure(cx);
        }
        cx.notify();
    }

    fn load_structure(&mut self, cx: &mut Context<Self>) {
        let Some(table) = self.table.clone() else {
            return;
        };
        let pool = self.pool.clone();
        let handle = db_runtime().spawn(async move {
            let mut conn = pool.acquire().await?;
            table_structure(&mut conn, &table).await
        });
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let result = match handle.await {
                Ok(Ok(structure)) => Ok(structure),
                Ok(Err(err)) => Err(describe(&err)),
                Err(err) => Err(format!("database task failed: {err}")),
            };
            this.update(cx, |this, cx| {
                this.structure = Some(result);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Show only rows matching every `(column, value)` pair (foreign-key navigation),
    /// and show the conditions in the filter bar.
    pub fn filter_by(&mut self, conditions: Vec<(String, String)>, cx: &mut Context<Self>) {
        let filters: Vec<tableshift::db::Filter> = conditions
            .into_iter()
            .map(|(column, value)| tableshift::db::Filter {
                column,
                op: tableshift::db::FilterOp::Equals,
                value,
            })
            .collect();
        let applied = match &self.rows {
            Some(rows) => rows.update(cx, |state, cx| {
                state.delegate_mut().set_filters(filters.clone(), cx)
            }),
            None => false,
        };
        // Only mirror the conditions when they took effect (unsaved edits refuse them).
        if applied && let Some(bar) = &self.filter_bar {
            bar.update(cx, |bar, cx| bar.show_filters(filters, cx));
        }
        self.mode = Mode::Data;
        cx.notify();
    }

    /// Reformat the editor's SQL. The text is replaced through the editor's own edit path,
    /// so ⌘Z restores the original.
    fn format_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.editor.read(cx).value().to_string();
        let formatted = tableshift::sql_format::format_sql(&text);
        if formatted == text {
            return;
        }
        let whole = 0..text.encode_utf16().count();
        self.editor.update(cx, |editor, cx| {
            editor.replace_text_in_range(Some(whole), &formatted, window, cx);
            editor.focus(window, cx);
        });
    }

    fn copy_row(&mut self, format: CopyFormat, cx: &mut Context<Self>) {
        let Some(rows) = &self.rows else { return };
        if let Some(text) = rows.update(cx, |state, cx| {
            state.delegate_mut().copy_highlighted_row(format, cx)
        }) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    /// Ask for a CSV file and show its preview.
    fn pick_import_file(&mut self, cx: &mut Context<Self>) {
        // A running import owns the panel until it reports back.
        if self.import.as_ref().is_some_and(|import| import.running) || self.block_on_pending(cx) {
            return;
        }
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import".into()),
        });
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let file_name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let read = db_runtime().spawn(async move {
                let bytes = std::fs::read(&path)
                    .map_err(|err| format!("Cannot read {}: {err}", path.display()))?;
                let csv = tableshift::import::CsvFile::parse(&bytes)?;
                Ok::<_, String>((bytes, csv))
            });
            let result = read
                .await
                .unwrap_or_else(|err| Err(format!("task failed: {err}")));
            this.update(cx, |this, cx| {
                match result {
                    Ok((bytes, csv)) => {
                        let columns = this
                            .rows
                            .as_ref()
                            .map(|r| r.read(cx).delegate().column_names().to_vec())
                            .unwrap_or_default();
                        let mapping = tableshift::import::match_columns(&csv.header, &columns);
                        this.import = Some(ImportState {
                            file_name,
                            bytes: std::sync::Arc::new(bytes),
                            csv,
                            mapping,
                            running: false,
                            error: None,
                        });
                        this.plan = None;
                        this.mode = Mode::Data;
                    }
                    Err(err) => {
                        this.query_message =
                            Some(QueryMessage::error(format!("Import failed\n{err}")))
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// COPY the previewed file into the table, in one transaction.
    /// Import, after a confirmation on a staging or production connection.
    fn confirm_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(import), Some(table)) = (&self.import, &self.table) else {
            return;
        };
        let detail = format!(
            "{} rows from {} into {}, in one transaction.",
            tableshift::db::format_count(import.csv.row_count as u64),
            import.file_name,
            table.name
        );
        self.confirm_guarded("Import", detail, "Import", window, cx, |this, _, cx| {
            this.run_import(cx)
        });
    }

    fn run_import(&mut self, cx: &mut Context<Self>) {
        let (Some(import), Some(table)) = (self.import.as_mut(), self.table.clone()) else {
            return;
        };
        let duplicated = tableshift::import::duplicate_targets(&import.mapping).contains(&true);
        if import.running || duplicated || import.mapping.iter().any(Option::is_none) {
            return;
        }
        import.running = true;
        import.error = None;
        let columns: Vec<String> = import.mapping.iter().flatten().cloned().collect();
        let bytes = import.bytes.clone();
        let (start, end, header_lines) = (
            import.csv.data_offset,
            import.csv.data_end,
            import.csv.header_lines,
        );
        let pool = self.pool.clone();
        cx.notify();
        let handle = db_runtime().spawn(async move {
            let mut conn = pool.acquire().await.map_err(|err| describe(&err))?;
            tableshift::db::postgres::import_csv(&mut conn, &table, &columns, &bytes[start..end])
                .await
                // COPY counts lines from the first data line; point at the file's line instead.
                .map_err(|err| tableshift::import::with_file_lines(&err, header_lines))
        });
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let result = handle
                .await
                .unwrap_or_else(|err| Err(format!("task failed: {err}")));
            this.update(cx, |this, cx| {
                match result {
                    Ok(count) => {
                        let name = this.import.take().map(|i| i.file_name).unwrap_or_default();
                        this.query_message = Some(QueryMessage {
                            text: format!(
                                "Imported {} rows from {name}",
                                tableshift::db::format_count(count)
                            ),
                            is_error: false,
                        });
                        // Reload with the same sort and filter so the new rows show up.
                        if let Some(rows) = &this.rows {
                            rows.update(cx, |state, cx| {
                                let filters = state.delegate().filters().to_vec();
                                state.delegate_mut().set_filters(filters, cx);
                            });
                        }
                    }
                    Err(err) => {
                        if let Some(import) = this.import.as_mut() {
                            import.running = false;
                            import.error = Some(err);
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Preview before importing: where each CSV column goes, a few rows, and one button.
    fn render_import(&self, import: &ImportState, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let unmatched = import.mapping.iter().filter(|m| m.is_none()).count();
        let duplicates = tableshift::import::duplicate_targets(&import.mapping);
        let duplicated = duplicates.contains(&true);
        let mapping = import
            .csv
            .header
            .iter()
            .zip(&import.mapping)
            .zip(&duplicates)
            .map(|((csv_column, target), &duplicate)| {
                h_flex()
                    .gap_2()
                    .text_sm()
                    .child(
                        div()
                            .w(px(200.))
                            .truncate()
                            .font_family(cx.theme().mono_font_family.clone())
                            .child(csv_column.clone()),
                    )
                    .child(div().text_color(muted).child("→"))
                    .child(match target {
                        Some(column) if duplicate => h_flex()
                            .gap_1()
                            .text_color(cx.theme().danger)
                            .child(Icon::new(IconName::X).size_3())
                            .child(format!("{column}, also filled by another column")),
                        Some(column) => h_flex()
                            .gap_1()
                            .child(
                                Icon::new(IconName::Check)
                                    .size_3()
                                    .text_color(cx.theme().success),
                            )
                            .child(column.clone()),
                        None => h_flex()
                            .gap_1()
                            .text_color(cx.theme().danger)
                            .child(Icon::new(IconName::X).size_3())
                            .child("not a column of this table"),
                    })
            });
        let preview_header = h_flex().gap_2().text_xs().text_color(muted).children(
            import
                .csv
                .header
                .iter()
                .map(|h| div().w(px(140.)).flex_none().truncate().child(h.clone())),
        );
        let preview_rows = import.csv.preview.iter().map(|row| {
            h_flex().gap_2().text_sm().children(row.iter().map(|value| {
                div()
                    .w(px(140.))
                    .flex_none()
                    .truncate()
                    .child(value.clone())
            }))
        });
        let count = tableshift::db::format_count(import.csv.row_count as u64);
        v_flex()
            .flex_1()
            .min_h_0()
            .child(
                h_flex()
                    .justify_between()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        h_flex()
                            .gap_3()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(format!("Import {}", import.file_name)),
                            )
                            .child(div().text_xs().text_color(muted).child(format!(
                                "{count} rows · one transaction: a bad row imports nothing"
                            ))),
                    )
                    .child(
                        Button::new("close-import")
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(IconName::X))
                            .tooltip("Cancel import")
                            .disabled(import.running)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.import = None;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                v_flex()
                    .id("import-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_3()
                    .gap_3()
                    .child(div().text_xs().text_color(muted).child("Columns"))
                    .child(v_flex().gap_1().children(mapping))
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child("Table columns not in the file get their default value."),
                    )
                    .child(div().text_xs().text_color(muted).child("Preview"))
                    .child(
                        v_flex()
                            .gap_1()
                            .child(preview_header)
                            .children(preview_rows),
                    )
                    .children(
                        import
                            .error
                            .clone()
                            .map(|err| div().text_sm().text_color(cx.theme().danger).child(err)),
                    ),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .when(duplicated && unmatched == 0, |el| {
                        el.child(div().text_xs().text_color(cx.theme().danger).child(
                            "Two file columns fill the same table column: rename or remove one",
                        ))
                    })
                    .when(unmatched > 0, |el| {
                        el.child(div().text_xs().text_color(cx.theme().danger).child(format!(
                            "{unmatched} column{} not in the table: rename them in the file",
                            if unmatched == 1 { " is" } else { "s are" }
                        )))
                    })
                    .child(
                        Button::new("cancel-import")
                            .ghost()
                            .small()
                            .label("Cancel")
                            .disabled(import.running)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.import = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("run-import")
                            .primary()
                            .small()
                            .label(if import.running {
                                "Importing…".to_string()
                            } else {
                                format!("Import {count} rows")
                            })
                            .disabled(
                                import.running
                                    || unmatched > 0
                                    || duplicated
                                    || import.csv.row_count == 0,
                            )
                            .on_click(
                                cx.listener(|this, _, window, cx| this.confirm_import(window, cx)),
                            ),
                    ),
            )
            .into_any_element()
    }

    /// The query plan: one row per step, indented by depth, with its own time as a bar
    /// (orange from 20 % of the run, red from 50 %) and estimated vs actual rows (flagged
    /// when off by 10× or more).
    fn render_plan(
        &self,
        plan: &Result<tableshift::explain::Explain, String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let close = Button::new("close-plan")
            .ghost()
            .xsmall()
            .icon(Icon::new(IconName::X))
            .tooltip("Close the plan")
            .on_click(cx.listener(|this, _, _, cx| {
                this.plan = None;
                cx.notify();
            }));
        let explain = match plan {
            Ok(explain) => explain,
            Err(err) => {
                return v_flex()
                    .flex_1()
                    .p_3()
                    .gap_2()
                    .child(
                        h_flex()
                            .justify_between()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child("Query plan"),
                            )
                            .child(close),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().danger)
                            .child(err.clone()),
                    )
                    .into_any_element();
            }
        };
        let header = h_flex()
            .justify_between()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .gap_3()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child("Query plan"),
                    )
                    .child(div().text_xs().text_color(muted).child(format!(
                        "Planning {:.2} ms · Execution {:.2} ms",
                        explain.planning_ms, explain.execution_ms
                    )))
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child("ANALYZE ran the query; changes are rolled back"),
                    ),
            )
            .child(close);
        let rows = explain.nodes.iter().enumerate().map(|(ix, node)| {
            let share = node.share(explain.execution_ms);
            let color = if share >= 0.5 {
                cx.theme().danger
            } else if share >= 0.2 {
                cx.theme().warning
            } else {
                cx.theme().primary
            };
            let estimate = format!(
                "{} → {}",
                tableshift::db::format_count(node.estimated_rows.round() as u64),
                tableshift::db::format_count(node.actual_rows.round() as u64)
            );
            let misestimated = node.misestimated();
            let tooltip: SharedString = format!(
                "Estimated {} rows, got {}",
                tableshift::db::format_count(node.estimated_rows.round() as u64),
                tableshift::db::format_count(node.actual_rows.round() as u64)
            )
            .into();
            h_flex()
                .gap_3()
                .px_3()
                .py_1()
                .border_b_1()
                .border_color(cx.theme().border.opacity(0.5))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .pl(px(node.depth as f32 * 16.))
                        .child(div().truncate().text_sm().child(node.label.clone()))
                        .children(node.detail.clone().map(|detail| {
                            div()
                                .truncate()
                                .text_xs()
                                .text_color(muted)
                                .font_family(cx.theme().mono_font_family.clone())
                                .child(detail)
                        })),
                )
                .child(
                    div()
                        .w(px(80.))
                        .flex_none()
                        .text_right()
                        .text_sm()
                        .child(format!("{:.2} ms", node.self_ms)),
                )
                .child(
                    div()
                        .w(px(120.))
                        .h(px(6.))
                        .flex_none()
                        .rounded_full()
                        .bg(cx.theme().border)
                        .child(
                            div()
                                .h_full()
                                .rounded_full()
                                .w(relative(share as f32))
                                .bg(color),
                        ),
                )
                .child(
                    h_flex()
                        .id(("plan-rows", ix))
                        .w(px(150.))
                        .flex_none()
                        .justify_end()
                        .gap_1()
                        .text_xs()
                        .text_color(if misestimated {
                            cx.theme().warning
                        } else {
                            muted
                        })
                        .when(misestimated, |el| {
                            el.child(Icon::new(IconName::TriangleAlert).size_3())
                        })
                        .child(estimate)
                        .tooltip(move |window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(tooltip.clone())
                                .build(window, cx)
                        }),
                )
        });
        v_flex()
            .flex_1()
            .min_h_0()
            .child(header)
            .child(
                h_flex()
                    .px_3()
                    .py_1()
                    .gap_3()
                    .text_xs()
                    .text_color(muted)
                    .child(div().flex_1().child("Step"))
                    .child(div().w(px(80.)).text_right().child("Own time"))
                    .child(div().w(px(120.)).child("Share"))
                    .child(div().w(px(150.)).text_right().child("Rows est. → actual")),
            )
            .child(
                v_flex()
                    .id("plan-steps")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(rows),
            )
            .into_any_element()
    }

    fn show_details(&mut self, row_ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(details) = &self.details {
            details.update(cx, |details, cx| details.show_row(row_ix, window, cx));
        }
    }

    /// "Columns" button with a checkbox per column; stays open while toggling several.
    fn render_columns_picker(
        &self,
        rows: &Entity<TableState<RowsDelegate>>,
        cx: &App,
    ) -> AnyElement {
        let hidden = rows.read(cx).delegate().hidden_column_count();
        let label = (hidden > 0).then(|| format!("{hidden} hidden"));
        let rows = rows.clone();
        Popover::new("columns-picker")
            .anchor(Anchor::TopRight)
            .trigger(
                Button::new("columns")
                    .ghost()
                    .xsmall()
                    .icon(Icon::new(IconName::Columns3))
                    .when_some(label, |b, label| b.label(label))
                    .tooltip("Choose which columns to show"),
            )
            .content(move |_, _, cx| {
                let delegate = rows.read(cx).delegate();
                let names = delegate.column_names().to_vec();
                let visible: Vec<bool> = (0..names.len())
                    .map(|ix| delegate.is_column_visible(ix))
                    .collect();
                let any_hidden = visible.iter().any(|v| !v);
                let show_all = rows.clone();
                let boxes =
                    names
                        .into_iter()
                        .zip(visible)
                        .enumerate()
                        .map(|(ix, (name, checked))| {
                            let rows = rows.clone();
                            Checkbox::new(("show-column", ix))
                                .label(name)
                                .checked(checked)
                                .on_click(move |_, window, cx| {
                                    rows.update(cx, |state, cx| {
                                        state.delegate_mut().toggle_column(ix, cx);
                                        // Headers and widths come from the delegate's columns.
                                        state.refresh(cx);
                                    });
                                    window.refresh();
                                })
                        });
                v_flex()
                    .w(px(240.))
                    .gap_2()
                    .child(
                        h_flex()
                            .justify_between()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child("Columns"),
                            )
                            .when(any_hidden, |el| {
                                el.child(
                                    Button::new("show-all-columns")
                                        .ghost()
                                        .xsmall()
                                        .label("Show all")
                                        .on_click(move |_, window, cx| {
                                            show_all.update(cx, |state, cx| {
                                                state.delegate_mut().show_all_columns(cx);
                                                state.refresh(cx);
                                            });
                                            window.refresh();
                                        }),
                                )
                            }),
                    )
                    .child(
                        v_flex()
                            .id("columns-list")
                            .max_h(px(320.))
                            .overflow_y_scroll()
                            .gap_1()
                            .children(boxes),
                    )
            })
            .into_any_element()
    }

    /// Data / Structure as plain text tabs: the active one in full text color.
    fn render_mode_switch(&self, cx: &mut Context<Self>) -> AnyElement {
        let tab = |id: &'static str, label: &'static str, mode: Mode, cx: &mut Context<Self>| {
            let active = self.mode == mode;
            div()
                .id(id)
                .px_2()
                .py_1()
                .rounded_md()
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
                .on_click(cx.listener(move |this, _, _, cx| this.set_mode(mode, cx)))
                .child(label)
        };
        h_flex()
            .gap_1()
            .child(tab("mode-data", "Data", Mode::Data, cx))
            .child(tab("mode-structure", "Structure", Mode::Structure, cx))
            .into_any_element()
    }

    /// Icon-only toolbar button; the tooltip names it and its shortcut.
    fn tool(id: &'static str, icon: IconName, tooltip: &'static str) -> Button {
        Button::new(id)
            .ghost()
            .xsmall()
            .icon(Icon::new(icon))
            .tooltip(tooltip)
    }

    fn divider(cx: &App) -> Div {
        div().w(px(1.)).h(px(14.)).mx_1().bg(cx.theme().border)
    }

    /// One quiet row above the grid: view switch and toggles on the left, actions on the right.
    fn render_toolbar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let is_table = self.table.is_some() && self.filter_bar.is_some();
        if !is_table && self.rows.is_none() {
            return None;
        }
        let filter_count = self
            .rows
            .as_ref()
            .map_or(0, |rows| rows.read(cx).delegate().filters().len());

        let left = h_flex().gap_1().when(is_table, |el| {
            el.child(self.render_mode_switch(cx))
                .child(Self::divider(cx))
                .child(
                    Self::tool("toggle-sql", IconName::SquareTerminal, "SQL editor")
                        .selected(self.editor_open)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.editor_open = !this.editor_open;
                            if this.editor_open {
                                this.editor
                                    .update(cx, |editor, cx| editor.focus(window, cx));
                            }
                            cx.notify();
                        })),
                )
                .when(self.mode == Mode::Data, |el| {
                    el.child(
                        Self::tool("toggle-filter", IconName::Funnel, "Filter rows")
                            .selected(self.filters_open || filter_count > 0)
                            .when(filter_count > 0, |b| b.label(filter_count.to_string()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.filters_open = !this.filters_open;
                                cx.notify();
                            })),
                    )
                })
        });

        let mut right = h_flex().gap_1();
        if is_table && self.mode == Mode::Structure {
            right = right.child(
                Self::tool("reload-structure", IconName::RefreshCw, "Reload structure")
                    .on_click(cx.listener(|this, _, _, cx| this.load_structure(cx))),
            );
        } else if let Some(rows) = &self.rows {
            let delegate = rows.read(cx).delegate();
            let editable = delegate.read_only_reason().is_none();
            let saving = delegate.is_saving();
            let rows_for_add = rows.clone();
            let rows_for_null = rows.clone();
            let rows_for_default = rows.clone();
            let has_new_rows = delegate.has_new_rows();
            right = right
                .when(editable, |el| {
                    el.child(
                        Self::tool("add-row", IconName::Plus, "Add row")
                            .disabled(saving)
                            .on_click(move |_, _, cx| {
                                rows_for_add.update(cx, |state, cx| {
                                    if state.delegate_mut().add_row(cx) {
                                        let last = state.delegate().loaded_rows().saturating_sub(1);
                                        state.scroll_to_row(last, cx);
                                    }
                                })
                            }),
                    )
                    .child(
                        Self::tool("delete-row", IconName::Trash, "Delete selected row (⌫)")
                            .disabled(saving)
                            .on_click(
                                cx.listener(|this, _, _, cx| this.toggle_delete_selected(cx)),
                            ),
                    )
                    .child(
                        Button::new("set-null")
                            .ghost()
                            .xsmall()
                            .label("NULL")
                            .tooltip("Set the selected cell to NULL")
                            .disabled(saving)
                            .on_click(move |_, _, cx| {
                                rows_for_null.update(cx, |state, cx| {
                                    let cell = state.selected_cell();
                                    state.delegate_mut().set_null(cell, cx)
                                })
                            }),
                    )
                    .when(has_new_rows, |el| {
                        el.child(
                            Button::new("set-default")
                                .ghost()
                                .xsmall()
                                .label("DEFAULT")
                                .tooltip("Put the selected cell of a new row back to its DEFAULT")
                                .disabled(saving)
                                .on_click(move |_, _, cx| {
                                    rows_for_default.update(cx, |state, cx| {
                                        let cell = state.selected_cell();
                                        state.delegate_mut().set_default(cell, cx)
                                    })
                                }),
                        )
                    })
                    .child(Self::divider(cx))
                })
                .child(self.render_columns_picker(rows, cx))
                .child(
                    Self::tool("toggle-details", IconName::PanelRight, "Row details")
                        .selected(self.details_open)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.details_open = !this.details_open;
                            cx.notify();
                        })),
                )
                .when(self.table.is_some() && self.filter_bar.is_some(), |el| {
                    el.child(
                        Self::tool("import-csv", IconName::Upload, "Import CSV into this table")
                            .disabled(self.import.as_ref().is_some_and(|import| import.running))
                            .on_click(cx.listener(|this, _, _, cx| this.pick_import_file(cx))),
                    )
                })
                .child(
                    Self::tool("export", IconName::Download, "Export").dropdown_menu({
                        let this = cx.entity().downgrade();
                        move |menu, _, _| {
                            let csv = this.clone();
                            let json = this.clone();
                            menu.item(PopupMenuItem::new("Export CSV").on_click(move |_, _, cx| {
                                csv.update(cx, |this, cx| this.export(ExportFormat::Csv, cx))
                                    .ok();
                            }))
                            .item(
                                PopupMenuItem::new("Export JSON").on_click(move |_, _, cx| {
                                    json.update(cx, |this, cx| this.export(ExportFormat::Json, cx))
                                        .ok();
                                }),
                            )
                        }
                    }),
                );
        }
        Some(
            h_flex()
                .justify_between()
                .gap_2()
                .px_2()
                .py_1()
                .child(left)
                .child(right)
                .into_any_element(),
        )
    }

    /// A table name as shown in the structure view: bare when it is in this table's schema.
    fn short_table_name(&self, table: &TableRef) -> String {
        match &self.table {
            Some(current) if current.schema == table.schema => table.name.clone(),
            _ => format!("{}.{}", table.schema, table.name),
        }
    }

    /// Text that opens `table` in a tab when clicked.
    fn table_link(
        &self,
        id: (&'static str, usize),
        table: &TableRef,
        label: String,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let target = table.clone();
        div()
            .id(id)
            .truncate()
            .cursor_pointer()
            .text_color(cx.theme().primary)
            .hover(|el| el.underline())
            .child(label)
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(OpenReference(crate::rows_table::Reference {
                    table: target.clone(),
                    conditions: Vec::new(),
                }));
            }))
    }

    fn render_structure(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let muted = theme.muted_foreground;
        let structure = match &self.structure {
            None => {
                return v_flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .child(Label::new("Loading…"))
                    .into_any_element();
            }
            Some(Err(err)) => {
                return v_flex()
                    .flex_1()
                    .p_3()
                    .child(Label::new(err.clone()).text_color(theme.danger))
                    .into_any_element();
            }
            Some(Ok(structure)) => structure,
        };
        let mono = theme.mono_font_family.clone();
        let cell = |width: f32| div().w(px(width)).flex_none().truncate();
        let pill = |text: &'static str, color: Hsla| {
            div()
                .flex_none()
                .px_1()
                .rounded_sm()
                .text_xs()
                .text_color(color)
                .bg(color.opacity(0.12))
                .child(text)
        };
        // Section: a title with a count, then a bordered card with a header row and rows.
        let section = |title: &'static str,
                       count: usize,
                       header: Vec<(&'static str, Option<f32>)>,
                       rows: Vec<AnyElement>| {
            let head = h_flex()
                .gap_1p5()
                .items_baseline()
                .child(div().font_weight(FontWeight::MEDIUM).child(title))
                .child(div().text_xs().text_color(muted).child(count.to_string()));
            let body = if rows.is_empty() {
                div().text_color(muted).child("None").into_any_element()
            } else {
                v_flex()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border)
                    .overflow_hidden()
                    .child(
                        h_flex()
                            .gap_3()
                            .px_3()
                            .py_1p5()
                            .bg(theme.secondary)
                            .text_xs()
                            .text_color(muted)
                            .children(header.into_iter().map(|(label, width)| match width {
                                Some(width) => cell(width).child(label),
                                None => div().flex_1().min_w_0().child(label),
                            })),
                    )
                    .children(rows)
                    .into_any_element()
            };
            v_flex().gap_2().child(head).child(body)
        };
        let row = |cx: &App| {
            h_flex()
                .gap_3()
                .px_3()
                .py_1p5()
                .border_t_1()
                .border_color(cx.theme().border)
                .hover(|el| el.bg(cx.theme().secondary.opacity(0.5)))
        };

        let columns: Vec<AnyElement> = structure
            .columns
            .iter()
            .enumerate()
            .map(|(ix, c)| {
                let references = c.references.as_ref().map(|(table, column)| {
                    self.table_link(
                        ("structure-col-ref", ix),
                        table,
                        format!("→ {}.{column}", self.short_table_name(table)),
                        cx,
                    )
                    .into_any_element()
                });
                row(cx)
                    .child(
                        h_flex()
                            .w(px(220.))
                            .flex_none()
                            .gap_1p5()
                            .child(div().truncate().child(c.name.clone()))
                            .when(c.is_primary_key, |el| el.child(pill("PK", theme.primary)))
                            .when(c.indexed && !c.is_primary_key, |el| {
                                el.child(pill("IDX", muted))
                            }),
                    )
                    .child(
                        cell(180.)
                            .font_family(mono.clone())
                            .text_color(muted)
                            .child(c.data_type.clone()),
                    )
                    .child(
                        cell(80.)
                            .text_color(if c.nullable { muted } else { theme.foreground })
                            .child(if c.nullable { "NULL" } else { "NOT NULL" }),
                    )
                    .child(
                        cell(200.)
                            .font_family(mono.clone())
                            .child(c.default.clone().unwrap_or_default()),
                    )
                    .child(cell(180.).children(references))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(muted)
                            .child(c.comment.clone().unwrap_or_default()),
                    )
                    .into_any_element()
            })
            .collect();

        let indexes: Vec<AnyElement> = structure
            .indexes
            .iter()
            .enumerate()
            .map(|(ix, index)| {
                let definition: SharedString = index.definition.clone().into();
                let kind = if index.is_primary {
                    Some(pill("PRIMARY", theme.primary))
                } else if index.is_unique {
                    Some(pill("UNIQUE", theme.success))
                } else {
                    None
                };
                row(cx)
                    .id(("structure-index", ix))
                    .child(cell(220.).child(index.name.clone()))
                    .child(
                        cell(240.)
                            .font_family(mono.clone())
                            .child(index.columns.join(", ")),
                    )
                    .child(
                        h_flex()
                            .w(px(160.))
                            .flex_none()
                            .gap_1p5()
                            .children(kind)
                            .child(div().text_color(muted).child(index.method.clone())),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(mono.clone())
                            .text_color(muted)
                            .child(
                                index
                                    .predicate
                                    .as_ref()
                                    .map(|p| format!("WHERE {p}"))
                                    .unwrap_or_default(),
                            ),
                    )
                    // The full statement, for anything the columns above leave out.
                    .tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(definition.clone())
                            .build(window, cx)
                    })
                    .into_any_element()
            })
            .collect();

        let action = |label: &'static str, action: &Option<String>| {
            action.as_ref().map(|a| {
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(format!("{label} {a}"))
            })
        };
        let foreign_keys: Vec<AnyElement> = structure
            .foreign_keys
            .iter()
            .enumerate()
            .map(|(ix, fk)| {
                let target = format!(
                    "{}({})",
                    self.short_table_name(&fk.target),
                    fk.target_columns.join(", ")
                );
                row(cx)
                    .child(
                        cell(220.)
                            .font_family(mono.clone())
                            .child(fk.columns.join(", ")),
                    )
                    .child(
                        h_flex()
                            .w(px(240.))
                            .flex_none()
                            .gap_1()
                            .child(div().text_color(muted).child("→"))
                            .child(self.table_link(("structure-fk", ix), &fk.target, target, cx)),
                    )
                    .child(
                        h_flex()
                            .w(px(160.))
                            .flex_none()
                            .gap_2()
                            .children(action("ON DELETE", &fk.on_delete))
                            .children(action("ON UPDATE", &fk.on_update)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(muted)
                            .child(fk.name.clone()),
                    )
                    .into_any_element()
            })
            .collect();

        let referenced_by: Vec<AnyElement> = structure
            .referenced_by
            .iter()
            .enumerate()
            .map(|(ix, incoming)| {
                let label = self.short_table_name(&incoming.table);
                row(cx)
                    .child(cell(220.).child(self.table_link(
                        ("structure-incoming", ix),
                        &incoming.table,
                        label,
                        cx,
                    )))
                    .child(cell(240.).font_family(mono.clone()).child(format!(
                        "{} → {}",
                        incoming.columns.join(", "),
                        incoming.target_columns.join(", ")
                    )))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(muted)
                            .child(incoming.name.clone()),
                    )
                    .into_any_element()
            })
            .collect();

        v_flex()
            .id("structure")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_4()
            .gap_6()
            .text_sm()
            .child(section(
                "Columns",
                structure.columns.len(),
                vec![
                    ("Name", Some(220.)),
                    ("Type", Some(180.)),
                    ("Null", Some(80.)),
                    ("Default", Some(200.)),
                    ("References", Some(180.)),
                    ("Comment", None),
                ],
                columns,
            ))
            .child(section(
                "Indexes",
                structure.indexes.len(),
                vec![
                    ("Name", Some(220.)),
                    ("Columns", Some(240.)),
                    ("Type", Some(160.)),
                    ("Condition", None),
                ],
                indexes,
            ))
            .child(section(
                "Foreign keys",
                structure.foreign_keys.len(),
                vec![
                    ("Columns", Some(220.)),
                    ("References", Some(240.)),
                    ("Actions", Some(160.)),
                    ("Name", None),
                ],
                foreign_keys,
            ))
            .child(section(
                "Referenced by",
                structure.referenced_by.len(),
                vec![
                    ("Table", Some(220.)),
                    ("Columns", Some(240.)),
                    ("Name", None),
                ],
                referenced_by,
            ))
            .into_any_element()
    }

    pub fn title(&self) -> SharedString {
        match &self.saved_query {
            Some(query) => query.name.clone().into(),
            None => self.title.clone(),
        }
    }

    pub fn saved_query_id(&self) -> Option<&str> {
        self.saved_query.as_ref().map(|q| q.id.as_str())
    }

    /// A saved query whose SQL changed since it was saved.
    pub fn has_unsaved_query(&self, cx: &App) -> bool {
        self.saved_query
            .as_ref()
            .is_some_and(|q| q.sql != self.editor.read(cx).value().as_ref())
    }

    /// Load a saved query into this tab.
    pub fn open_saved(
        &mut self,
        query: tableshift::saved_queries::SavedQuery,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sql = query.sql.clone();
        self.saved_query = Some(query);
        self.editor
            .update(cx, |editor, cx| editor.set_value(sql, window, cx));
        cx.notify();
    }

    /// ⌘S in a query tab: update the saved query, or ask for a name the first time.
    fn save_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let sql = self.editor.read(cx).value().to_string();
        match self.saved_query.as_ref().map(|q| q.name.clone()) {
            Some(name) => self.store_query(name, sql, cx),
            None if self.naming.is_none() => {
                let input = cx.new(|cx| InputState::new(window, cx).placeholder("Name this query"));
                let subscription = cx.subscribe_in(&input, window, |this, input, event, _, cx| {
                    if let InputEvent::PressEnter { .. } = event {
                        let name = input.read(cx).value().to_string();
                        let sql = this.editor.read(cx).value().to_string();
                        this.store_query(name, sql, cx);
                    }
                });
                input.update(cx, |input, cx| input.focus(window, cx));
                self.naming = Some((input, subscription));
                cx.notify();
            }
            None => {}
        }
    }

    fn store_query(&mut self, name: String, sql: String, cx: &mut Context<Self>) {
        let Some(file) = app_store::queries(cx) else {
            self.query_message = Some(QueryMessage::error(
                "No config directory: queries cannot be saved",
            ));
            cx.notify();
            return;
        };
        match file.save(&self.connection, &name, &sql) {
            Ok(saved) => {
                self.query_message = Some(QueryMessage {
                    text: format!("Saved \"{}\"", saved.name),
                    is_error: false,
                });
                self.saved_query = Some(saved);
                self.naming = None;
                cx.emit(QueriesChanged);
            }
            Err(err) => self.query_message = Some(QueryMessage::error(err)),
        }
        cx.notify();
    }

    fn cancel_naming(&mut self, cx: &mut Context<Self>) {
        self.naming = None;
        cx.notify();
    }

    pub fn pending_count(&self, cx: &App) -> usize {
        self.rows
            .as_ref()
            .map_or(0, |rows| rows.read(cx).delegate().pending_count())
    }

    /// Refuse an action that would drop unsaved cell edits, explaining why in the footer.
    pub fn block_on_pending(&mut self, cx: &mut Context<Self>) -> bool {
        let pending = self.pending_count(cx);
        if pending > 0 {
            self.query_message = Some(QueryMessage::error(format!(
                "Save (⌘S) or discard {pending} unsaved changes first"
            )));
            cx.notify();
        }
        pending > 0
    }

    /// ⌘S: saves the query in query tabs, the cell edits in table tabs.
    pub fn save_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.table.is_none() {
            self.save_query(window, cx);
            return;
        }
        let (Some(rows), Some(table)) = (self.rows.clone(), self.table.clone()) else {
            return;
        };
        // A cell still being typed into is part of what gets saved, so count it.
        rows.update(cx, |state, cx| state.delegate_mut().commit_active_edit(cx));
        let (updated, inserted, deleted) = rows.read(cx).delegate().pending_breakdown();
        if updated + inserted + deleted == 0 {
            // Nothing to confirm; the delegate reports it as before.
            self.query_message = None;
            rows.update(cx, |state, cx| state.delegate_mut().save(cx));
            return;
        }
        let summary = tableshift::guard::save_summary(updated, inserted, deleted, &table.name);
        self.confirm_guarded("Save", summary, "Save", window, cx, move |this, _, cx| {
            // Let the save result replace any earlier "save or discard first" warning.
            this.query_message = None;
            rows.update(cx, |state, cx| state.delegate_mut().save(cx));
        });
    }

    /// Stop the running query on the server; its result arrives as "Query cancelled.".
    fn cancel_query(&mut self, cx: &mut Context<Self>) {
        if let Some(cancel) = self.cancel.take() {
            let _ = cancel.send(());
            cx.notify();
        }
    }

    pub fn editor(&self) -> Entity<EditorState> {
        self.editor.clone()
    }

    pub fn is_query_tab(&self) -> bool {
        self.table.is_none()
    }

    /// Put `sql` in the editor, replacing what is there.
    pub fn set_sql(&mut self, sql: String, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.update(cx, |editor, cx| {
            editor.set_value(sql, window, cx);
            editor.focus(window, cx);
        });
    }

    /// Add the finished query and its outcome to the history.
    fn record_history(&mut self, sql: String, cx: &mut Context<Self>) {
        let (ok, summary) = match &self.query_message {
            Some(msg) => (
                !msg.is_error,
                msg.text.lines().next().unwrap_or_default().to_string(),
            ),
            None => (true, String::new()),
        };
        let schema_changed = ok && tableshift::completion::changes_schema(&sql);
        let Some(history) = app_store::history(cx) else {
            cx.emit(QueryRan { schema_changed });
            return;
        };
        let ran_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or_default();
        let entry = tableshift::history::HistoryEntry {
            sql,
            connection: self.connection.clone(),
            ran_at,
            ok,
            summary,
        };
        // Losing a history entry is not worth interrupting the user.
        if let Err(err) = history.record(entry) {
            eprintln!("tableshift: could not save query history: {err}");
        }
        cx.emit(QueryRan { schema_changed });
    }

    /// Run the selection, else the statement under the cursor (selected so it is visible),
    /// or with `all` the whole editor.
    /// The SQL to act on: the selection, else the statement under the cursor (selected so
    /// it is visible), with a footer note like "statement 2 of 3".
    fn pick_statement(&mut self, cx: &mut Context<Self>) -> (String, Option<String>) {
        let text = self.editor.read(cx).value().to_string();
        let selection = self.editor.read(cx).selected_range();
        if !selection.is_empty()
            && text.is_char_boundary(selection.start)
            && text.is_char_boundary(selection.end)
        {
            return (text[selection].to_string(), Some("selection".to_string()));
        }
        let cursor = self.editor.read(cx).cursor();
        let count = tableshift::statements::statement_ranges(&text).len();
        match tableshift::statements::statement_at(&text, cursor) {
            Some((ix, range)) => {
                self.editor.update(cx, |editor, cx| {
                    editor.set_selected_range(range.clone(), cx)
                });
                let scope = (count > 1).then(|| format!("statement {} of {count}", ix + 1));
                (text[range].to_string(), scope)
            }
            None => (String::new(), None),
        }
    }

    /// EXPLAIN ANALYZE the picked statement (always rolled back) and show its plan.
    fn explain_statement(&mut self, cx: &mut Context<Self>) {
        let (sql, _) = self.pick_statement(cx);
        if self.running || self.explaining || sql.trim().is_empty() {
            return;
        }
        self.explaining = true;
        cx.notify();
        let pool = self.pool.clone();
        let handle = db_runtime().spawn(async move {
            let mut conn = pool.acquire().await.map_err(|err| describe(&err))?;
            tableshift::db::postgres::explain_query(&mut conn, &sql).await
        });
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let result = match handle.await {
                Ok(result) => result,
                Err(err) => Err(format!("database task failed: {err}")),
            };
            this.update(cx, |this, cx| {
                this.explaining = false;
                this.plan = Some(result);
                this.mode = Mode::Data;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn run_editor_query(&mut self, all: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (sql, scope) = if all {
            (self.editor.read(cx).value().to_string(), None)
        } else {
            self.pick_statement(cx)
        };
        let _ = &window;
        // A new run replaces any plan on screen with its results.
        self.plan = None;
        if self.running || sql.trim().is_empty() || self.block_on_pending(cx) {
            return;
        }
        let needs_confirmation = self
            .guard
            .and_then(|_| tableshift::guard::modifying_statement(&sql));
        match needs_confirmation {
            Some(statement) => self.confirm_guarded(
                "Run",
                statement,
                "Run",
                window,
                cx,
                move |this, window, cx| this.start_query(sql, scope, window, cx),
            ),
            None => self.start_query(sql, scope, window, cx),
        }
    }

    /// On a staging or production connection, show a warning dialog ("<verb> on
    /// PRODUCTION?") and run `then` only when the user confirms; elsewhere run it at once.
    fn confirm_guarded(
        &mut self,
        verb: &str,
        detail: String,
        button: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let Some(environment) = self.guard else {
            then(self, window, cx);
            return;
        };
        let title = format!("{verb} on {}?", environment.label().to_uppercase());
        let answer = window.prompt(
            PromptLevel::Warning,
            &title,
            Some(&detail),
            &[button, "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await == Ok(0) {
                this.update_in(cx, |this, window, cx| then(this, window, cx))
                    .ok();
            }
        })
        .detach();
    }

    /// Run `sql` from the editor; checks and any confirmation are done by the caller.
    fn start_query(
        &mut self,
        sql: String,
        scope: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A confirmation dialog may have been open while another run started.
        if self.running {
            return;
        }
        self.run_scope = scope;
        self.running = true;
        self.query_message = None;
        let (cancel, cancelled) = tokio::sync::oneshot::channel();
        self.cancel = Some(cancel);
        self.started = Some(std::time::Instant::now());
        cx.notify();

        let pool = self.pool.clone();
        let ran_sql = sql.clone();
        let handle = db_runtime().spawn(async move {
            run_query_cancellable(&pool, &sql, MAX_QUERY_ROWS, cancelled).await
        });

        // Redraw the elapsed time while the query runs.
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(100))
                    .await;
                let still_running = this
                    .update(cx, |this, cx| {
                        cx.notify();
                        this.running
                    })
                    .unwrap_or(false);
                if !still_running {
                    break;
                }
            }
        })
        .detach();

        cx.spawn_in(window, async move |this, cx| {
            let result = handle.await;
            this.update_in(cx, |this, window, cx| {
                this.running = false;
                this.cancel = None;
                let elapsed = this.started.take().map(|t| t.elapsed());
                match result {
                    Ok(Ok(outcome)) => {
                        this.query_message = Some(QueryMessage::from_outcome(&outcome));
                        if !outcome.page.columns.is_empty() {
                            let delegate = RowsDelegate::from_page(outcome.page);
                            let state = cx.new(|cx| {
                                TableState::new(delegate, window, cx).cell_selectable(true)
                            });
                            this._table_subscriptions = vec![cx.subscribe_in(
                                &state,
                                window,
                                |this, state, event, window, cx| {
                                    if let TableEvent::ColumnWidthsChanged(widths) = event {
                                        let widths = widths.clone();
                                        state.update(cx, |state, _| {
                                            state.delegate_mut().remember_column_widths(&widths)
                                        });
                                    }
                                    if let TableEvent::SelectCell(row_ix, _)
                                    | TableEvent::SelectRow(row_ix) = *event
                                    {
                                        state.update(cx, |state, cx| {
                                            state
                                                .delegate_mut()
                                                .set_highlighted_row(Some(row_ix), cx)
                                        });
                                        this.show_details(row_ix, window, cx);
                                    }
                                },
                            )];
                            this.details =
                                Some(cx.new(|cx| DetailsPanel::new(state.clone(), window, cx)));
                            this.rows = Some(state);
                            this.filter_bar = None;
                            // Results are shown in the grid, so leave the structure view.
                            this.mode = Mode::Data;
                        }
                    }
                    Ok(Err(err)) => this.query_message = Some(QueryMessage::error(describe(&err))),
                    Err(err) => {
                        this.query_message =
                            Some(QueryMessage::error(format!("database task failed: {err}")))
                    }
                }
                if let (Some(elapsed), Some(msg)) = (elapsed, this.query_message.as_mut())
                    && !msg.is_error
                {
                    msg.text = format!("{} · {}", msg.text, format_elapsed(elapsed));
                    if let Some(scope) = this.run_scope.take() {
                        msg.text = format!("{} · {scope}", msg.text);
                    }
                }
                this.record_history(ran_sql, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Footer actions: Undo/Redo while there is history, Discard/Save while there are
    /// unsaved changes (after undoing everything, Redo must stay reachable).
    fn render_pending_actions(
        &self,
        rows: &Entity<TableState<RowsDelegate>>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let delegate = rows.read(cx).delegate();
        let pending = delegate.pending_count();
        let saving = delegate.is_saving();
        let (can_undo, can_redo) = (delegate.can_undo(), delegate.can_redo());
        let rows_for_discard = rows.clone();
        let rows_for_undo = rows.clone();
        let rows_for_redo = rows.clone();
        h_flex()
            .gap_1()
            .when(pending > 0, |el| {
                el.child(
                    Label::new(format!("{pending} unsaved"))
                        .text_sm()
                        .text_color(cx.theme().warning),
                )
            })
            .when(can_undo || can_redo, |el| {
                el.child(
                    Button::new("undo-change")
                        .ghost()
                        .xsmall()
                        .label("Undo ⌘Z")
                        .disabled(saving || !can_undo)
                        .on_click(move |_, _, cx| {
                            rows_for_undo.update(cx, |state, cx| state.delegate_mut().undo(cx))
                        }),
                )
                .child(
                    Button::new("redo-change")
                        .ghost()
                        .xsmall()
                        .label("Redo ⌘⇧Z")
                        .disabled(saving || !can_redo)
                        .on_click(move |_, _, cx| {
                            rows_for_redo.update(cx, |state, cx| state.delegate_mut().redo(cx))
                        }),
                )
            })
            .when(pending > 0, |el| {
                el.child(
                    Button::new("discard")
                        .ghost()
                        .xsmall()
                        .label("Discard")
                        .disabled(saving)
                        .on_click(move |_, _, cx| {
                            rows_for_discard
                                .update(cx, |state, cx| state.delegate_mut().discard(cx))
                        }),
                )
                .child(
                    Button::new("save")
                        .primary()
                        .xsmall()
                        .label(if saving { "Saving…" } else { "Save ⌘S" })
                        .disabled(saving)
                        .on_click(cx.listener(|this, _, window, cx| this.save_changes(window, cx))),
                )
            })
            .into_any_element()
    }

    fn dismiss_error(&mut self, source: &ErrorSource, cx: &mut Context<Self>) {
        match source {
            ErrorSource::Query => self.query_message = None,
            ErrorSource::Table | ErrorSource::Load => {
                if let Some(rows) = &self.rows {
                    rows.update(cx, |state, cx| state.delegate_mut().clear_notice(cx));
                }
            }
        }
        cx.notify();
    }

    /// Error box: a bold summary, then PostgreSQL's wording, wrapped and dismissible.
    fn render_error_banner(
        &self,
        text: String,
        source: ErrorSource,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut lines = text.lines();
        let summary = lines.next().unwrap_or_default().to_string();
        let detail: Vec<String> = lines.map(str::to_string).collect();
        let danger = cx.theme().danger;
        let dismissable = !matches!(source, ErrorSource::Load);
        h_flex()
            .mx_3()
            .my_2()
            .px_3()
            .py_2()
            .gap_3()
            .items_start()
            .rounded_md()
            .border_1()
            .border_color(danger.opacity(0.5))
            .bg(danger.opacity(0.12))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(
                        div()
                            .text_color(danger)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(summary),
                    )
                    .children(detail.into_iter().map(|line| {
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(line)
                    })),
            )
            .when(dismissable, |el| {
                el.child(
                    Button::new("dismiss-error")
                        .ghost()
                        .xsmall()
                        .icon(Icon::new(IconName::X))
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.dismiss_error(&source, cx)),
                        ),
                )
            })
            .into_any_element()
    }

    /// Ask for a file, then write the grid as CSV: the whole table under the current
    /// filter and sort for browsed tables, or the loaded results for queries.
    /// Export the table (all rows, with its sort and filters), the selected rows, or
    /// a query's loaded rows, as CSV or JSON.
    fn export(&mut self, format: ExportFormat, cx: &mut Context<Self>) {
        let Some(rows) = &self.rows else { return };
        let delegate = rows.read(cx).delegate();
        // Several selected rows export just those rows, as shown.
        let selected = delegate.selected_snapshot();
        let source = if selected.is_some() {
            None
        } else {
            delegate.export_source()
        };
        let snapshot = selected
            .clone()
            .or_else(|| source.is_none().then(|| delegate.loaded_snapshot()));
        let base_name = match &self.table {
            Some(table) if selected.is_some() => format!("{}-selection", table.name),
            Some(table) if source.is_some() => table.name.clone(),
            _ => "query".to_string(),
        };
        let types = delegate.export_types();
        let file_name = format!(
            "{}.{}",
            base_name.replace(['/', ':'], "_"),
            format.extension()
        );
        let directory = dirs::download_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_default();
        let picked = cx.prompt_for_new_path(&directory, Some(&file_name));

        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let Ok(Ok(Some(path))) = picked.await else {
                return;
            };
            let shown_name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            this.update(cx, |this, cx| {
                this.query_message = Some(QueryMessage {
                    text: format!("Exporting to {shown_name}…"),
                    is_error: false,
                });
                cx.notify();
            })
            .ok();

            let handle = db_runtime().spawn(async move {
                let file = std::fs::File::create(&path)
                    .map_err(|err| format!("cannot create the file: {err}"))?;
                let mut out = std::io::BufWriter::new(file);
                match (source, snapshot) {
                    (Some((pool, table, view)), _) => {
                        let mut conn = pool.acquire().await.map_err(|err| describe(&err))?;
                        match format {
                            ExportFormat::Csv => {
                                export_table_csv(
                                    &mut conn,
                                    &table,
                                    &view,
                                    EXPORT_PAGE_SIZE,
                                    &mut out,
                                )
                                .await
                            }
                            ExportFormat::Json => {
                                export_table_json(
                                    &mut conn,
                                    &table,
                                    &view,
                                    EXPORT_PAGE_SIZE,
                                    &mut out,
                                )
                                .await
                            }
                        }
                    }
                    (None, Some((columns, rows))) => match format {
                        ExportFormat::Csv => {
                            tableshift::export::write_csv(&mut out, &columns, &rows)
                        }
                        ExportFormat::Json => {
                            tableshift::export::write_json(&mut out, &columns, &types, &rows)
                        }
                    }
                    .map(|()| rows.len() as u64)
                    .map_err(|err| format!("cannot write the file: {err}")),
                    (None, None) => Ok(0),
                }
            });
            let result = handle.await;
            this.update(cx, |this, cx| {
                this.query_message = Some(match result {
                    Ok(Ok(count)) => QueryMessage {
                        text: format!("Exported {count} rows to {shown_name}"),
                        is_error: false,
                    },
                    Ok(Err(message)) => QueryMessage::error(format!("Export failed\n{message}")),
                    Err(err) => {
                        QueryMessage::error(format!("Export failed\ndatabase task failed: {err}"))
                    }
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// ⇧↑/⇧↓ move the selection's moving end one row; ⌘⇧↑/⌘⇧↓ (isize::MIN / MAX)
    /// to the first or last loaded row. The grid scrolls to keep that end in view.
    fn extend_selection(&mut self, delta: Option<isize>, cx: &mut Context<Self>) {
        let (Some(rows), Some(delta)) = (&self.rows, delta) else {
            return;
        };
        rows.update(cx, |state, cx| {
            let fallback = state
                .selected_row()
                .or_else(|| state.selected_cell().map(|(row, _)| row));
            if let Some(head) = state.delegate_mut().extend_selection(delta, fallback, cx) {
                state.scroll_to_row(head, cx);
            }
        });
    }

    fn toggle_delete_selected(&mut self, cx: &mut Context<Self>) {
        if let Some(rows) = &self.rows {
            rows.update(cx, |state, cx| {
                let several = state.delegate().selected_rows();
                if several.len() > 1 {
                    state.delegate_mut().toggle_delete_rows(&several, cx)
                } else {
                    let row = state
                        .selected_row()
                        .or_else(|| state.selected_cell().map(|(row, _)| row));
                    state.delegate_mut().toggle_delete(row, cx)
                }
            });
        }
    }

    /// "SQL" disclosure toggle plus Run / Cancel; always visible, even when collapsed.
    fn render_editor_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let naming = self.naming.as_ref().map(|(input, _)| {
            h_flex()
                .flex_1()
                .gap_1()
                .mx_2()
                .child(div().w(px(260.)).child(Input::new(input).small()))
                .child(
                    Button::new("save-query-name")
                        .primary()
                        .xsmall()
                        .label("Save")
                        .on_click(cx.listener(|this, _, _, cx| {
                            let Some((input, _)) = &this.naming else {
                                return;
                            };
                            let name = input.read(cx).value().to_string();
                            let sql = this.editor.read(cx).value().to_string();
                            this.store_query(name, sql, cx);
                        })),
                )
                .child(
                    Button::new("cancel-query-name")
                        .ghost()
                        .xsmall()
                        .label("Cancel")
                        .on_click(cx.listener(|this, _, _, cx| this.cancel_naming(cx))),
                )
        });
        h_flex()
            .justify_between()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                Button::new("toggle-editor")
                    .ghost()
                    .xsmall()
                    .icon(Icon::new(if self.editor_open {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    }))
                    .label("SQL")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.editor_open = !this.editor_open;
                        if this.editor_open {
                            this.editor
                                .update(cx, |editor, cx| editor.focus(window, cx));
                        }
                        cx.notify();
                    })),
            )
            .children(naming)
            .child(
                h_flex()
                    .gap_1()
                    .child(
                        Button::new("explain-sql")
                            .ghost()
                            .xsmall()
                            .label(if self.explaining {
                                "Explaining…"
                            } else {
                                "Explain"
                            })
                            .disabled(self.explaining || self.running)
                            .tooltip("Show the query plan with timings (⌘E)")
                            .on_click(cx.listener(|this, _, _, cx| this.explain_statement(cx))),
                    )
                    .child(
                        Button::new("format-sql")
                            .ghost()
                            .xsmall()
                            .label("Format")
                            .tooltip("Format SQL (⌘I)")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.format_editor(window, cx)),
                            ),
                    )
                    .child(if self.running {
                        Button::new("cancel-query")
                            .danger()
                            .small()
                            .label(if self.cancel.is_some() {
                                "Cancel ⌘."
                            } else {
                                "Cancelling…"
                            })
                            .disabled(self.cancel.is_none())
                            .on_click(cx.listener(|this, _, _, cx| this.cancel_query(cx)))
                            .into_any_element()
                    } else {
                        h_flex()
                            .gap_1()
                            .child(
                                Button::new("run-all")
                                    .ghost()
                                    .small()
                                    .label("Run all")
                                    .tooltip("Run every statement (⌘⇧↵)")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.run_editor_query(true, window, cx)
                                    })),
                            )
                            .child(
                                Button::new("run-query")
                                    .primary()
                                    .small()
                                    .label("Run ⌘↵")
                                    .tooltip("Run the selection or the statement under the cursor")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.run_editor_query(false, window, cx)
                                    })),
                            )
                            .into_any_element()
                    }),
            )
            .into_any_element()
    }

    fn render_editor_body(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .size_full()
            .child(
                Editor::new(&self.editor)
                    .bordered(false)
                    .h_full()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(cx.theme().mono_font_size),
            )
            .into_any_element()
    }
}

impl EventEmitter<QueryRan> for TabView {}
impl EventEmitter<QueriesChanged> for TabView {}
impl EventEmitter<OpenReference> for TabView {}

/// "0.4 s", "12.3 s", "2 min 05 s".
fn format_elapsed(elapsed: std::time::Duration) -> String {
    let seconds = elapsed.as_secs_f64();
    if seconds < 60.0 {
        format!("{seconds:.1} s")
    } else {
        format!(
            "{} min {:02} s",
            elapsed.as_secs() / 60,
            elapsed.as_secs() % 60
        )
    }
}

impl Render for TabView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let grid = match (&self.plan, &self.rows) {
            _ if self.import.is_some() => {
                self.render_import(self.import.as_ref().expect("checked"), cx)
            }
            (Some(plan), _) => self.render_plan(plan, cx),
            (None, rows) => match rows {
                Some(rows) => h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(DataTable::new(rows)),
                    )
                    .children(self.details.clone().filter(|_| self.details_open))
                    .into_any_element(),
                None => v_flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .child(
                        Label::new("Write a query and press ⌘↵")
                            .text_color(cx.theme().muted_foreground),
                    )
                    .into_any_element(),
            },
        };

        // Errors get a banner above the footer; the footer keeps the normal status.
        let mut error: Option<(String, ErrorSource)> = None;
        if let Some(msg) = self.query_message.as_ref().filter(|m| m.is_error) {
            error = Some((msg.text.clone(), ErrorSource::Query));
        } else if let Some(rows) = &self.rows {
            let delegate = rows.read(cx).delegate();
            if let Some(err) = delegate.error() {
                error = Some((err.to_string(), ErrorSource::Load));
            } else if let Some((notice, true)) = delegate.notice() {
                error = Some((notice.to_string(), ErrorSource::Table));
            }
        }

        let status = match (&self.query_message, &self.rows) {
            _ if self.running => format!(
                "Running… {}",
                self.started
                    .map(|t| format_elapsed(t.elapsed()))
                    .unwrap_or_default()
            ),
            (Some(msg), _) if !msg.is_error => msg.text.clone(),
            (_, Some(rows)) => {
                let delegate = rows.read(cx).delegate();
                match (delegate.notice(), delegate.read_only_reason()) {
                    (Some((notice, false)), _) => notice.to_string(),
                    (_, _) if delegate.multi_selection_count() > 0 => format!(
                        "{} · {} selected · ⌫ marks for deletion, ⌘C copies",
                        delegate.row_summary(),
                        delegate.multi_selection_count()
                    ),
                    (_, reason) => format!(
                        "{}{}",
                        delegate.row_summary(),
                        reason
                            .map(|r| format!(" · {r}"))
                            .unwrap_or_else(|| " · double-click a cell to edit".into())
                    ),
                }
            }
            _ => String::new(),
        };
        let footer = Label::new(status).text_color(cx.theme().muted_foreground);
        let banner = error.map(|(text, source)| self.render_error_banner(text, source, cx));

        let content = if self.table.is_some() && self.mode == Mode::Structure {
            v_flex()
                .size_full()
                .children(self.render_toolbar(cx))
                .child(self.render_structure(cx))
        } else {
            v_flex()
                .size_full()
                .children(self.render_toolbar(cx))
                .when(
                    self.filters_open
                        || self
                            .rows
                            .as_ref()
                            .is_some_and(|r| !r.read(cx).delegate().filters().is_empty()),
                    |el| el.children(self.filter_bar.clone()),
                )
                .child(grid)
                .children(banner)
                .child(
                    // Fixed height so the status line is never squeezed or pushed off screen.
                    h_flex()
                        .flex_none()
                        .h(px(30.))
                        .justify_between()
                        .px_3()
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .text_sm()
                        .child(footer)
                        .children(
                            self.rows
                                .as_ref()
                                .map(|rows| self.render_pending_actions(rows, cx)),
                        ),
                )
        };

        // Editor and results share the height; the divider can be dragged.
        let body = if self.editor_open {
            v_resizable("editor-split")
                .child(
                    resizable_panel()
                        .size(px(200.))
                        .size_range(px(80.)..px(800.))
                        .child(self.render_editor_body(cx)),
                )
                .child(resizable_panel().child(content))
                .into_any_element()
        } else {
            content.into_any_element()
        };

        v_flex()
            .size_full()
            .overflow_hidden()
            .on_action(
                cx.listener(|this, _: &ToggleDeleteRow, _, cx| this.toggle_delete_selected(cx)),
            )
            .on_action(cx.listener(|this, _: &CancelQuery, _, cx| this.cancel_query(cx)))
            .on_action(cx.listener(|this, _: &UndoChange, _, cx| {
                if let Some(rows) = &this.rows {
                    rows.update(cx, |state, cx| state.delegate_mut().undo(cx));
                }
            }))
            .on_action(cx.listener(|this, _: &RedoChange, _, cx| {
                if let Some(rows) = &this.rows {
                    rows.update(cx, |state, cx| state.delegate_mut().redo(cx));
                }
            }))
            .on_action(
                cx.listener(|this, _: &FormatSql, window, cx| this.format_editor(window, cx)),
            )
            .on_action(cx.listener(|this, _: &RunAllStatements, window, cx| {
                this.run_editor_query(true, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ExplainQuery, _, cx| this.explain_statement(cx)))
            .on_action(cx.listener(|this, _: &CopyRow, _, cx| this.copy_row(CopyFormat::Tsv, cx)))
            .on_action(
                cx.listener(|this, _: &ExtendSelectionUp, _, cx| {
                    this.extend_selection(Some(-1), cx)
                }),
            )
            .on_action(cx.listener(|this, _: &ExtendSelectionDown, _, cx| {
                this.extend_selection(Some(1), cx)
            }))
            .on_action(cx.listener(|this, _: &ExtendSelectionToStart, _, cx| {
                this.extend_selection(Some(isize::MIN), cx)
            }))
            .on_action(cx.listener(|this, _: &ExtendSelectionToEnd, _, cx| {
                this.extend_selection(Some(isize::MAX), cx)
            }))
            .on_action(
                cx.listener(|this, _: &CopyRowAsInsert, _, cx| {
                    this.copy_row(CopyFormat::Insert, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &CopyRowAsUpdate, _, cx| {
                    this.copy_row(CopyFormat::Update, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &CancelCellEdit, _, cx| {
                if let Some(rows) = &this.rows {
                    rows.update(cx, |state, cx| state.delegate_mut().cancel_edit(cx));
                }
            }))
            // Table tabs open the editor from the toolbar; its header (with Run) shows only while open.
            .when(self.table.is_none() || self.editor_open, |el| {
                el.child(self.render_editor_header(cx))
            })
            .child(div().flex_1().min_h_0().child(body))
    }
}
