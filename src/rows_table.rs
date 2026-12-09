use std::collections::{BTreeMap, BTreeSet};

use gpui_kit::assets::IconName as AssetIcon;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::component::table::{Column, ColumnSort, TableDelegate, TableState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use sqlx::PgPool;
use tableshift::db::errors::describe;
use tableshift::db::postgres::{
    RowEdit, RowInsert, TableChanges, apply_changes, estimated_row_count, fetch_rows,
    foreign_key_links, table_columns,
};
use tableshift::db::{Filter, RowPage, RowView, SortOrder, TableRef, format_count};

use crate::runtime::db_runtime;

/// Rows fetched per request; more pages load as the user scrolls.
const PAGE_SIZE: i64 = 200;

/// Why the grid cannot be edited, shown in the footer.
const READ_ONLY_QUERY: &str = "Query results are read-only";

/// Unsaved state before one change, restored by ⌘Z.
#[derive(Clone, PartialEq)]
struct Snapshot {
    pending: BTreeMap<(usize, usize), Option<String>>,
    deleted: BTreeSet<usize>,
    /// Rows added with "+ Row" (everything from `new_rows_from` on).
    new_rows: Vec<Vec<Option<SharedString>>>,
}

/// A request to open the row a foreign-key value points to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reference {
    pub table: TableRef,
    /// (referenced column, value) for every column of the key.
    pub conditions: Vec<(String, String)>,
}

impl Reference {
    /// Tooltip of the foreign-key arrow: "Open <table> where <column> = <value> and …".
    fn tooltip(&self) -> String {
        let conditions = self
            .conditions
            .iter()
            .map(|(column, value)| format!("{column} = {value}"))
            .collect::<Vec<_>>()
            .join(" and ");
        format!("Open {} where {conditions}", self.table.name)
    }
}

/// Column names and rows as text, for exporting.
pub type RowsSnapshot = (Vec<String>, Vec<Vec<Option<String>>>);

/// Clipboard formats for a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyFormat {
    /// Tab-separated values, for spreadsheets.
    Tsv,
    Insert,
    Update,
}

/// Undo steps kept per grid.
const UNDO_LIMIT: usize = 100;

/// What makes a table editable: its primary key, as positions in the grid's columns.
struct EditTarget {
    key_columns: Vec<usize>,
}

/// What a save writes, and where the stored values go back once it commits.
struct PendingSave {
    changes: TableChanges,
    /// Edited columns of each updated row, in the order of `changes.updates`.
    update_rows: BTreeMap<usize, Vec<usize>>,
    /// Grid rows of `changes.inserts`, in order.
    insert_rows: Vec<usize>,
}

/// The cell currently being typed into.
struct ActiveEdit {
    row_ix: usize,
    col_ix: usize,
    input: Entity<InputState>,
    _subscription: Subscription,
}

/// Feeds one database table into the virtualized `DataTable`.
pub struct RowsDelegate {
    /// Source for paged loading; `None` for a fixed result set (query results).
    source: Option<(PgPool, TableRef)>,
    /// Sort and filter applied when loading pages.
    view: RowView,
    /// Which columns are shown.
    visibility: tableshift::columns::ColumnVisibility,
    /// Real indices of the shown columns (cached from `visibility`; read per cell render).
    visible_cols: Vec<usize>,
    /// Row of the selected cell, tinted as a whole while the cell keeps its outline.
    highlighted_row: Option<usize>,
    /// Rows picked with ⌘-click / ⇧-click; actions apply to all of them when there are several.
    selection: tableshift::row_selection::RowSelection,
    /// Foreign keys by grid column: the referenced table and, for every column of the
    /// key, (local grid column, referenced column). Composite keys appear under each column.
    foreign_keys: BTreeMap<usize, (TableRef, Vec<(usize, String)>)>,
    /// Set by a click on a foreign-key arrow; taken by the tab, which opens the target.
    reference_request: Option<Reference>,
    /// SQL type of each grid column (`format_type`), when known: browsed tables only.
    column_types: Vec<Option<String>>,
    /// Planner estimate of the table's size, for unfiltered views.
    estimated_total: Option<i64>,
    /// Bumped whenever the view changes, so pages requested for an older view are dropped.
    generation: u64,
    /// Set when the sort icon handled a click, which then also bubbles to the header.
    sort_icon_clicked: bool,
    columns: Vec<Column>,
    column_names: Vec<String>,
    rows: Vec<Vec<Option<SharedString>>>,
    loading: bool,
    has_more: bool,
    error: Option<String>,
    /// `Ok` once the primary key is known; `Err` explains why edits are disabled.
    edit_target: Result<EditTarget, String>,
    /// Unsaved values by (row, column); `None` means NULL.
    pending: BTreeMap<(usize, usize), Option<String>>,
    /// Rows from this index on were added with "+ Row" and are not in the database yet.
    /// Cells of a new row without a pending value take the column DEFAULT.
    new_rows_from: Option<usize>,
    /// Rows marked for deletion (existing or new), applied on save.
    deleted: BTreeSet<usize>,
    /// Earlier and undone states of the unsaved changes (⌘Z / ⌘⇧Z).
    history: tableshift::undo::History<Snapshot>,
    active: Option<ActiveEdit>,
    saving: bool,
    /// Footer text and whether it is an error.
    notice: Option<(String, bool)>,
}

impl RowsDelegate {
    pub fn new(pool: PgPool, table: TableRef) -> Self {
        Self {
            source: Some((pool, table)),
            view: RowView::default(),
            generation: 0,
            estimated_total: None,
            column_types: Vec::new(),
            foreign_keys: BTreeMap::new(),
            reference_request: None,
            highlighted_row: None,
            selection: Default::default(),
            visibility: Default::default(),
            visible_cols: Vec::new(),
            sort_icon_clicked: false,
            columns: Vec::new(),
            column_names: Vec::new(),
            rows: Vec::new(),
            loading: false,
            has_more: true,
            error: None,
            edit_target: Err("Loading…".into()),
            pending: BTreeMap::new(),
            new_rows_from: None,
            deleted: BTreeSet::new(),
            history: tableshift::undo::History::new(UNDO_LIMIT),
            active: None,
            saving: false,
            notice: None,
        }
    }

    /// A fixed result set, e.g. the rows returned by the SQL editor.
    pub fn from_page(page: RowPage) -> Self {
        let count = page.columns.len();
        let mut this = Self {
            source: None,
            view: RowView::default(),
            generation: 0,
            estimated_total: None,
            column_types: Vec::new(),
            foreign_keys: BTreeMap::new(),
            reference_request: None,
            highlighted_row: None,
            selection: Default::default(),
            visibility: Default::default(),
            visible_cols: Vec::new(),
            sort_icon_clicked: false,
            columns: build_columns(&page.columns, &page.rows),
            column_names: page.columns,
            rows: into_cells(page.rows),
            loading: false,
            has_more: false,
            error: None,
            edit_target: Err(READ_ONLY_QUERY.into()),
            pending: BTreeMap::new(),
            new_rows_from: None,
            deleted: BTreeSet::new(),
            history: tableshift::undo::History::new(UNDO_LIMIT),
            active: None,
            saving: false,
            notice: None,
        };
        this.reset_columns(count);
        this
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn loaded_rows(&self) -> usize {
        self.rows.len()
    }

    /// Footer count: exact once everything is loaded, "N of ~total" with an estimate,
    /// otherwise "N+".
    pub fn row_summary(&self) -> String {
        let loaded = format_count(self.rows.len() as u64);
        match self.estimated_total {
            _ if !self.has_more => format!("{loaded} rows"),
            Some(total) if total > self.rows.len() as i64 => {
                format!("{loaded} of ~{} rows", format_count(total as u64))
            }
            _ => format!("{loaded}+ rows"),
        }
    }

    /// Rows to update, insert and delete on save.
    pub fn pending_breakdown(&self) -> (usize, usize, usize) {
        let updated: std::collections::BTreeSet<usize> = self
            .pending
            .keys()
            .map(|(row_ix, _)| *row_ix)
            .filter(|row_ix| !self.is_new(*row_ix) && !self.deleted.contains(row_ix))
            .collect();
        let deleted = self
            .deleted
            .iter()
            .filter(|row_ix| !self.is_new(**row_ix))
            .count();
        let inserted = self.new_rows_from.map_or(0, |from| {
            (from..self.rows.len())
                .filter(|row_ix| !self.deleted.contains(row_ix))
                .count()
        });
        (updated.len(), inserted, deleted)
    }

    /// Unsaved changes: edited cells of kept rows, deleted rows, and added rows.
    pub fn pending_count(&self) -> usize {
        let edited = self
            .pending
            .keys()
            .filter(|(row_ix, _)| !self.is_new(*row_ix) && !self.deleted.contains(row_ix))
            .count();
        let deleted = self
            .deleted
            .iter()
            .filter(|row_ix| !self.is_new(**row_ix))
            .count();
        let added = self.new_rows_from.map_or(0, |from| {
            (from..self.rows.len())
                .filter(|row_ix| !self.deleted.contains(row_ix))
                .count()
        });
        edited + deleted + added
    }

    fn snapshot(&self) -> Snapshot {
        let from = self.new_rows_from.unwrap_or(self.rows.len());
        Snapshot {
            pending: self.pending.clone(),
            deleted: self.deleted.clone(),
            new_rows: self.rows[from..].to_vec(),
        }
    }

    /// Remember `before` as an undo step if the unsaved changes moved away from it.
    fn record(&mut self, before: Snapshot) {
        if self.snapshot() != before {
            self.history.record(before);
        }
    }

    pub fn can_undo(&self) -> bool {
        self.history.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    /// Go back one unsaved change (⌘Z): an edit, a NULL, a deletion mark or a new row.
    pub fn undo(&mut self, cx: &mut Context<TableState<Self>>) {
        let current = self.snapshot();
        match self.history.undo(current) {
            Some(previous) => {
                self.restore(previous);
                self.set_notice("Undid the last change", false);
            }
            None => self.set_notice("Nothing to undo", false),
        }
        cx.notify();
    }

    /// Re-apply the last undone change (⌘⇧Z).
    pub fn redo(&mut self, cx: &mut Context<TableState<Self>>) {
        let current = self.snapshot();
        match self.history.redo(current) {
            Some(next) => {
                self.restore(next);
                self.set_notice("Redid the last change", false);
            }
            None => self.set_notice("Nothing to redo", false),
        }
        cx.notify();
    }

    fn restore(&mut self, state: Snapshot) {
        self.active = None;
        // Existing rows do not change while edits are pending (paging stops once rows
        // are added), so new rows always start right after them.
        let existing = self.new_rows_from.unwrap_or(self.rows.len());
        self.rows.truncate(existing);
        self.new_rows_from = (!state.new_rows.is_empty()).then_some(existing);
        self.rows.extend(state.new_rows);
        self.pending = state.pending;
        self.deleted = state.deleted;
    }

    /// Drop an unsaved new row, shifting the pending edits of the new rows after it.
    fn remove_new_row(&mut self, row_ix: usize) {
        self.rows.remove(row_ix);
        self.pending = std::mem::take(&mut self.pending)
            .into_iter()
            .filter(|((row, _), _)| *row != row_ix)
            .map(|((row, col), value)| ((if row > row_ix { row - 1 } else { row }, col), value))
            .collect();
        if self
            .new_rows_from
            .is_some_and(|from| from >= self.rows.len())
        {
            self.new_rows_from = None;
        }
    }

    fn has_changes(&self) -> bool {
        !self.pending.is_empty() || !self.deleted.is_empty() || self.new_rows_from.is_some()
    }

    fn is_new(&self, row_ix: usize) -> bool {
        self.new_rows_from.is_some_and(|from| row_ix >= from)
    }

    /// Whether unsaved new rows exist, whose cells can go back to DEFAULT.
    pub fn has_new_rows(&self) -> bool {
        self.new_rows_from.is_some()
    }

    /// Append an empty row to fill in; it is inserted on save.
    pub fn add_row(&mut self, cx: &mut Context<TableState<Self>>) -> bool {
        if let Err(reason) = &self.edit_target {
            let reason = reason.clone();
            self.set_notice(reason, false);
            cx.notify();
            return false;
        }
        if self.saving || self.columns.is_empty() {
            return false;
        }
        // A page still loading would be appended after the new row and mistaken for one.
        if self.loading {
            self.set_notice("Rows are still loading; try again in a moment", false);
            cx.notify();
            return false;
        }
        self.active = None;
        let before = self.snapshot();
        self.new_rows_from.get_or_insert(self.rows.len());
        self.rows.push(vec![None; self.columns.len()]);
        self.record(before);
        self.set_notice(
            "New row: double-click cells to fill them · empty cells use their DEFAULT",
            false,
        );
        cx.notify();
        true
    }

    /// Mark a row for deletion, or unmark it.
    pub fn toggle_delete(&mut self, row_ix: Option<usize>, cx: &mut Context<TableState<Self>>) {
        if let Err(reason) = &self.edit_target {
            let reason = reason.clone();
            self.set_notice(reason, false);
        } else if let Some(row_ix) = row_ix.filter(|ix| *ix < self.rows.len()) {
            self.active = None;
            let before = self.snapshot();
            if self.is_new(row_ix) {
                self.remove_new_row(row_ix);
            } else if !self.deleted.remove(&row_ix) {
                self.deleted.insert(row_ix);
            }
            self.record(before);
            self.notice = None;
        } else {
            self.set_notice("Select a row first", false);
        }
        cx.notify();
    }

    /// Mark every row in `rows` for deletion as one undo step; if all are marked
    /// already, unmark them. New (unsaved) rows are removed instead.
    pub fn toggle_delete_rows(&mut self, rows: &[usize], cx: &mut Context<TableState<Self>>) {
        if let Err(reason) = &self.edit_target {
            let reason = reason.clone();
            self.set_notice(reason, false);
            cx.notify();
            return;
        }
        let rows: Vec<usize> = rows
            .iter()
            .copied()
            .filter(|ix| *ix < self.rows.len())
            .collect();
        if rows.is_empty() {
            return;
        }
        self.active = None;
        let before = self.snapshot();
        let unmark = rows
            .iter()
            .all(|ix| self.is_new(*ix) || self.deleted.contains(ix));
        let removes_new = rows.iter().any(|ix| self.is_new(*ix));
        // Highest first, so removing a new row does not shift the ones still to visit.
        for &row_ix in rows.iter().rev() {
            if self.is_new(row_ix) {
                self.remove_new_row(row_ix);
            } else if unmark {
                self.deleted.remove(&row_ix);
            } else {
                self.deleted.insert(row_ix);
            }
        }
        self.record(before);
        // Removing a new row moves the ones after it; a stale selection would point at others.
        if removes_new {
            self.selection.clear();
            self.highlighted_row = None;
        }
        self.notice = None;
        cx.notify();
    }

    /// Rows the row actions apply to: the ⌘/⇧ selection when it has several rows,
    /// else the highlighted row.
    pub fn selected_rows(&self) -> Vec<usize> {
        if self.selection.is_multiple() {
            self.selection.rows()
        } else {
            self.highlighted_row.into_iter().collect()
        }
    }

    /// How many rows the ⌘/⇧ selection holds when there are several, else 0.
    pub fn multi_selection_count(&self) -> usize {
        if self.selection.is_multiple() {
            self.selection.len()
        } else {
            0
        }
    }

    /// A ⌘-click or ⇧-click on a row.
    pub fn modified_click(
        &mut self,
        row_ix: usize,
        kind: tableshift::row_selection::ClickKind,
        cx: &mut Context<TableState<Self>>,
    ) {
        // Start from the row picked with a plain click, so ⌘-click adds to it.
        if self.selection.is_empty()
            && let Some(current) = self.highlighted_row
        {
            self.selection
                .click(current, tableshift::row_selection::ClickKind::Plain);
        }
        self.selection.click(row_ix, kind);
        self.highlighted_row = if self.selection.contains(row_ix) {
            Some(row_ix)
        } else {
            self.selection.rows().last().copied()
        };
        cx.notify();
    }

    /// Keyboard extension of the selection by `delta` rows (saturating, so isize::MIN /
    /// MAX reach the first / last loaded row). Starts from the highlighted row, or
    /// `fallback` (the table's own selection). Returns the new moving end.
    pub fn extend_selection(
        &mut self,
        delta: isize,
        fallback: Option<usize>,
        cx: &mut Context<TableState<Self>>,
    ) -> Option<usize> {
        if self.selection.is_empty() {
            let start = self.highlighted_row.or(fallback)?;
            self.selection
                .click(start, tableshift::row_selection::ClickKind::Plain);
        }
        self.selection.extend_by(delta, self.rows.len());
        self.highlighted_row = self.selection.head();
        cx.notify();
        self.highlighted_row
    }

    /// The selected rows as shown (pending edits included), when there are several.
    pub fn selected_snapshot(&self) -> Option<RowsSnapshot> {
        if !self.selection.is_multiple() {
            return None;
        }
        let rows = self
            .selection
            .rows()
            .into_iter()
            .map(|row_ix| {
                (0..self.columns.len())
                    .filter_map(|col_ix| self.cell_value(row_ix, col_ix))
                    .collect()
            })
            .collect();
        Some((self.column_names.clone(), rows))
    }

    pub fn is_saving(&self) -> bool {
        self.saving
    }

    /// Last save result or edit hint for the footer, and whether it is an error.
    pub fn notice(&self) -> Option<(&str, bool)> {
        self.notice
            .as_ref()
            .map(|(text, is_error)| (text.as_str(), *is_error))
    }

    /// Dismiss the current notice or load error.
    pub fn clear_notice(&mut self, cx: &mut Context<TableState<Self>>) {
        self.notice = None;
        cx.notify();
    }

    fn set_notice(&mut self, text: impl Into<String>, is_error: bool) {
        self.notice = Some((text.into(), is_error));
    }

    pub fn read_only_reason(&self) -> Option<&str> {
        self.edit_target.as_ref().err().map(String::as_str)
    }

    /// Fetches the next page in the background and appends it when it arrives.
    /// The first page also loads the primary key, which decides whether editing is allowed.
    pub fn load_next_page(&mut self, cx: &mut Context<TableState<Self>>) {
        let Some((pool, table)) = self.source.clone() else {
            return;
        };
        // A page fetched while a save commits could be offset by the rows it deletes,
        // so no page loads during a save.
        if self.loading || self.saving || !self.has_more {
            return;
        }
        self.loading = true;

        let offset = self.rows.len() as i64;
        let first_page = offset == 0;
        let view = self.view.clone();
        let generation = self.generation;
        let handle = db_runtime().spawn(async move {
            let mut conn = pool.acquire().await?;
            let info = if first_page {
                Some(table_columns(&mut conn, &table).await?)
            } else {
                None
            };
            // Navigation is a convenience: a failure here only hides the arrows.
            let links = if first_page {
                foreign_key_links(&mut conn, &table).await.ok()
            } else {
                None
            };
            // The whole table's estimate says nothing about a filtered view.
            let estimate = if first_page && view.filters.is_empty() {
                estimated_row_count(&mut conn, &table).await.ok().flatten()
            } else {
                None
            };
            let page = fetch_rows(&mut conn, &table, &view, PAGE_SIZE, offset).await?;
            Ok::<_, sqlx::Error>((info, links, estimate, page))
        });

        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let result = handle.await;
            this.update(cx, |state, cx| {
                let delegate = state.delegate_mut();
                if delegate.generation != generation {
                    return;
                }
                delegate.loading = false;
                let mut columns_changed = false;
                match result {
                    Ok(Ok((info, links, estimate, page))) => {
                        if first_page {
                            delegate.estimated_total = estimate;
                        }
                        if delegate.columns.is_empty() {
                            delegate.columns = build_columns(&page.columns, &page.rows);
                            delegate.reset_columns(page.columns.len());
                            delegate.column_names = page.columns.clone();
                            columns_changed = true;
                        }
                        if let Some(links) = links {
                            delegate.foreign_keys.clear();
                            for link in links {
                                let pairs: Option<Vec<(usize, String)>> = link
                                    .columns
                                    .iter()
                                    .zip(&link.referenced_columns)
                                    .map(|(local, remote)| {
                                        let ix = delegate
                                            .column_names
                                            .iter()
                                            .position(|n| n == local)?;
                                        Some((ix, remote.clone()))
                                    })
                                    .collect();
                                // Skip keys whose columns are not all in the grid.
                                let Some(pairs) = pairs else { continue };
                                for &(col_ix, _) in &pairs {
                                    delegate
                                        .foreign_keys
                                        .insert(col_ix, (link.referenced.clone(), pairs.clone()));
                                }
                            }
                        }
                        if let Some(info) = info {
                            delegate.column_types = delegate
                                .column_names
                                .iter()
                                .map(|name| {
                                    info.iter()
                                        .find(|c| c.name == *name)
                                        .map(|c| c.data_type.clone())
                                })
                                .collect();
                            let key_columns: Vec<usize> = info
                                .iter()
                                .filter(|c| c.is_primary_key)
                                .filter_map(|c| {
                                    delegate.column_names.iter().position(|n| *n == c.name)
                                })
                                .collect();
                            delegate.edit_target = if key_columns.is_empty() {
                                Err("Read-only: table has no primary key".into())
                            } else {
                                Ok(EditTarget { key_columns })
                            };
                        }
                        delegate.has_more = page.rows.len() as i64 == PAGE_SIZE;
                        delegate.rows.extend(into_cells(page.rows));
                    }
                    Ok(Err(err)) => {
                        delegate.has_more = false;
                        delegate.error = Some(describe(&err));
                    }
                    Err(err) => {
                        delegate.has_more = false;
                        delegate.error = Some(format!("database task failed: {err}"));
                    }
                }
                if columns_changed {
                    state.refresh(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// What to read for a full export of a browsed table: pool, table and current view.
    pub fn export_source(&self) -> Option<(PgPool, TableRef, RowView)> {
        self.source
            .clone()
            .map(|(pool, table)| (pool, table, self.view.clone()))
    }

    /// The loaded rows as text, for exporting a fixed result set.
    pub fn loaded_snapshot(&self) -> RowsSnapshot {
        let rows = self
            .rows
            .iter()
            .map(|row| {
                row.iter()
                    .map(|v| v.as_ref().map(|v| v.to_string()))
                    .collect()
            })
            .collect();
        (self.column_names.clone(), rows)
    }

    /// The selected rows as text in `format`, one per line (values as shown, pending
    /// edits included). INSERT needs a browsed table; UPDATE also needs its primary key.
    pub fn copy_highlighted_row(
        &mut self,
        format: CopyFormat,
        cx: &mut Context<TableState<Self>>,
    ) -> Option<String> {
        let rows = self.selected_rows();
        if rows.is_empty() {
            return None;
        }
        let table = self.source.as_ref().map(|(_, table)| table.clone());
        let mut lines = Vec::new();
        for &row_ix in &rows {
            let values: Vec<Option<String>> = (0..self.columns.len())
                .filter_map(|col_ix| self.cell_value(row_ix, col_ix))
                .collect();
            let line =
                match (format, &table) {
                    (CopyFormat::Tsv, _) => Some(tableshift::export::row_to_tsv(&values)),
                    (CopyFormat::Insert, Some(table)) => Some(
                        tableshift::export::insert_statement(table, &self.column_names, &values),
                    ),
                    (CopyFormat::Update, Some(table)) => {
                        self.edit_target.as_ref().ok().and_then(|target| {
                            tableshift::export::update_statement(
                                table,
                                &self.column_names,
                                &values,
                                &target.key_columns,
                            )
                        })
                    }
                    (_, None) => None,
                };
            match line {
                Some(line) => lines.push(line),
                None => {
                    match &table {
                        None => {
                            self.set_notice("Query results have no table to write SQL for", false)
                        }
                        Some(_) => {
                            self.set_notice("UPDATE needs a primary key without NULL values", false)
                        }
                    }
                    cx.notify();
                    return None;
                }
            }
        }
        let what = match format {
            CopyFormat::Tsv => "",
            CopyFormat::Insert => " as INSERT",
            CopyFormat::Update => " as UPDATE",
        };
        let which = match rows.as_slice() {
            [row_ix] => format!("row {}", row_ix + 1),
            _ => format!("{} rows", rows.len()),
        };
        self.set_notice(format!("Copied {which}{what}"), false);
        cx.notify();
        Some(lines.join("\n"))
    }

    fn can_copy_as_update(&self) -> bool {
        self.source.is_some() && self.edit_target.is_ok()
    }

    /// A plain selection (click or arrow keys): one row, ending any ⌘/⇧ selection.
    pub fn set_highlighted_row(
        &mut self,
        row_ix: Option<usize>,
        cx: &mut Context<TableState<Self>>,
    ) {
        let had_several = self.selection.is_multiple();
        match row_ix {
            Some(row_ix) => self
                .selection
                .click(row_ix, tableshift::row_selection::ClickKind::Plain),
            None => self.selection.clear(),
        }
        if self.highlighted_row != row_ix || had_several {
            self.highlighted_row = row_ix;
            cx.notify();
        }
    }

    /// Table a foreign-key column points to, e.g. `customers` for `customer_id`.
    pub fn foreign_key_target(&self, col_ix: usize) -> Option<&TableRef> {
        self.foreign_keys.get(&col_ix).map(|(table, _)| table)
    }

    /// The row `(row, column)` points to, if its key has no NULL part.
    fn reference_at(&self, row_ix: usize, col_ix: usize) -> Option<Reference> {
        let (table, pairs) = self.foreign_keys.get(&col_ix)?;
        let conditions = pairs
            .iter()
            .map(|(local, remote)| Some((remote.clone(), self.cell_value(row_ix, *local)??)))
            .collect::<Option<Vec<_>>>()?;
        Some(Reference {
            table: table.clone(),
            conditions,
        })
    }

    /// Ask the tab to open the row that `(row, column)` references.
    pub fn request_reference(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        cx: &mut Context<TableState<Self>>,
    ) {
        if let Some(reference) = self.reference_at(row_ix, col_ix) {
            self.reference_request = Some(reference);
            cx.notify();
        }
    }

    pub fn take_reference_request(&mut self) -> Option<Reference> {
        self.reference_request.take()
    }

    fn reset_columns(&mut self, count: usize) {
        self.visibility = tableshift::columns::ColumnVisibility::new(count);
        self.visible_cols = self.visibility.visible();
    }

    /// Real column at an on-screen position (the table reports on-screen positions).
    fn real_col(&self, display_ix: usize) -> usize {
        self.visible_cols
            .get(display_ix)
            .copied()
            .unwrap_or(display_ix)
    }

    /// Remember widths the user dragged (reported in on-screen order), so a later
    /// refresh (sorting, hiding columns) keeps them instead of resetting.
    pub fn remember_column_widths(&mut self, widths: &[Pixels]) {
        for (display_ix, width) in widths.iter().enumerate() {
            let col_ix = self.real_col(display_ix);
            if let Some(column) = self.columns.get_mut(col_ix) {
                *column = column.clone().width(*width);
            }
        }
    }

    pub fn is_column_visible(&self, col_ix: usize) -> bool {
        self.visibility.is_visible(col_ix)
    }

    pub fn hidden_column_count(&self) -> usize {
        self.visibility.hidden_count()
    }

    /// Show or hide a column; the caller refreshes the table so headers follow.
    /// Hiding the last shown column is refused.
    pub fn toggle_column(&mut self, col_ix: usize, cx: &mut Context<TableState<Self>>) {
        if !self.visibility.toggle(col_ix) {
            self.set_notice("At least one column must stay visible", false);
        }
        self.visible_cols = self.visibility.visible();
        self.active = None;
        cx.notify();
    }

    pub fn show_all_columns(&mut self, cx: &mut Context<TableState<Self>>) {
        self.visibility.show_all();
        self.visible_cols = self.visibility.visible();
        cx.notify();
    }

    /// Column types for typed JSON export; empty when unknown (query results).
    pub fn export_types(&self) -> Vec<Option<String>> {
        self.column_types.clone()
    }

    pub fn column_type(&self, col_ix: usize) -> Option<&str> {
        self.column_types.get(col_ix).and_then(|t| t.as_deref())
    }

    /// The value a cell shows (its pending edit if any). `None` outside the grid;
    /// `Some(None)` for NULL or an unset cell of a new row.
    pub fn cell_value(&self, row_ix: usize, col_ix: usize) -> Option<Option<String>> {
        (row_ix < self.rows.len() && col_ix < self.columns.len())
            .then(|| self.current_value(row_ix, col_ix).map(|v| v.to_string()))
    }

    /// Whether a cell is an unset cell of a new row, which takes its column DEFAULT.
    pub fn takes_default(&self, row_ix: usize, col_ix: usize) -> bool {
        self.is_new(row_ix) && !self.pending.contains_key(&(row_ix, col_ix))
    }

    /// Why a cell in `row_ix` cannot be edited now, if it cannot.
    pub fn edit_blocker(&self, row_ix: usize) -> Option<String> {
        match &self.edit_target {
            Err(reason) => Some(reason.clone()),
            Ok(_) if self.saving => Some("Saving…".into()),
            Ok(_) if self.deleted.contains(&row_ix) => {
                Some("Row is marked for deletion; press Delete again to restore it".into())
            }
            Ok(_) => None,
        }
    }

    /// Set a cell from outside the grid (the inspector); unsaved until ⌘S.
    pub fn set_cell_value(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        value: Option<String>,
        cx: &mut Context<TableState<Self>>,
    ) -> Result<(), String> {
        if let Some(reason) = self.edit_blocker(row_ix) {
            return Err(reason);
        }
        if self.cell_value(row_ix, col_ix).is_none() {
            return Err("Select a cell first".into());
        }
        self.active = None;
        self.set_pending(row_ix, col_ix, value);
        cx.notify();
        Ok(())
    }

    pub fn column_names(&self) -> &[String] {
        &self.column_names
    }

    pub fn filters(&self) -> &[Filter] {
        &self.view.filters
    }

    /// Apply filter conditions (none clears them) and reload from the first page.
    /// Re-applying the same conditions reloads too, so a failed load can be retried.
    /// Returns false when refused because of unsaved changes.
    pub fn set_filters(
        &mut self,
        filters: Vec<Filter>,
        cx: &mut Context<TableState<Self>>,
    ) -> bool {
        let mut view = self.view.clone();
        view.filters = filters;
        self.change_view(view, cx)
    }

    /// Replace the sort/filter and reload. Refused while edits are pending, because
    /// pending edits are tracked by row position and a reload reorders the rows.
    fn change_view(&mut self, view: RowView, cx: &mut Context<TableState<Self>>) -> bool {
        if self.source.is_none() {
            return false;
        }
        if self.has_changes() || self.saving {
            self.set_notice(
                format!(
                    "Save (⌘S) or discard {} unsaved changes first",
                    self.pending_count()
                ),
                true,
            );
            cx.notify();
            return false;
        }
        self.view = view;
        self.highlighted_row = None;
        self.selection.clear();
        self.history.clear();
        self.sync_column_sorts();
        self.generation += 1;
        self.rows.clear();
        self.active = None;
        self.loading = false;
        self.has_more = true;
        self.error = None;
        self.notice = None;
        self.load_next_page(cx);
        cx.notify();
        true
    }

    /// Sort from a click on a column's name, cycling like the sort icon:
    /// none → descending → ascending → none. Returns true when the table must
    /// re-read its columns to update the header indicator.
    pub fn header_clicked(&mut self, col_ix: usize, cx: &mut Context<TableState<Self>>) -> bool {
        if std::mem::take(&mut self.sort_icon_clicked) {
            return false;
        }
        let col_ix = self.real_col(col_ix);
        let Some(name) = self.column_names.get(col_ix).cloned() else {
            return false;
        };
        if self.source.is_none() {
            return false;
        }
        let current = self
            .view
            .sort
            .as_ref()
            .filter(|(col, _)| *col == name)
            .map(|(_, order)| *order);
        let next = match current {
            None => Some(SortOrder::Descending),
            Some(SortOrder::Descending) => Some(SortOrder::Ascending),
            Some(SortOrder::Ascending) => None,
        };
        let mut view = self.view.clone();
        view.sort = next.map(|order| (name, order));
        self.change_view(view, cx);
        self.sync_column_sorts();
        true
    }

    /// Mirror `view.sort` into the columns, which the table reads on `refresh`.
    fn sync_column_sorts(&mut self) {
        let sorted = self.view.sort.as_ref();
        for (column, name) in self.columns.iter_mut().zip(&self.column_names) {
            if column.sort.is_none() {
                continue; // not sortable
            }
            let sort = match sorted {
                Some((col, SortOrder::Ascending)) if col == name => ColumnSort::Ascending,
                Some((col, SortOrder::Descending)) if col == name => ColumnSort::Descending,
                _ => ColumnSort::Default,
            };
            *column = column.clone().sort(sort);
        }
    }

    /// The value a cell shows: its pending edit if any, else the loaded value.
    fn current_value(&self, row_ix: usize, col_ix: usize) -> Option<SharedString> {
        match self.pending.get(&(row_ix, col_ix)) {
            Some(value) => value.clone().map(SharedString::from),
            None => self
                .rows
                .get(row_ix)
                .and_then(|row| row.get(col_ix))
                .cloned()
                .flatten(),
        }
    }

    /// Open the in-cell editor (double-click).
    pub fn start_edit(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        let col_ix = self.real_col(col_ix);
        if let Err(reason) = &self.edit_target {
            let reason = reason.clone();
            self.set_notice(reason, false);
            cx.notify();
            return;
        }
        if self.saving || row_ix >= self.rows.len() || col_ix >= self.columns.len() {
            return;
        }
        if self.deleted.contains(&row_ix) {
            self.set_notice(
                "Row is marked for deletion; press Delete Row again to restore it",
                false,
            );
            cx.notify();
            return;
        }
        let value = self
            .current_value(row_ix, col_ix)
            .map(|v| v.to_string())
            .unwrap_or_default();
        let input = cx.new(|cx| InputState::new(window, cx).default_value(value));
        // Enter or leaving the cell keeps the typed value; Escape is handled by the input itself.
        let subscription = cx.subscribe_in(&input, window, |state, _, event, _, cx| match event {
            InputEvent::PressEnter { .. } | InputEvent::Blur => {
                state.delegate_mut().commit_edit(cx)
            }
            _ => {}
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        self.active = Some(ActiveEdit {
            row_ix,
            col_ix,
            input,
            _subscription: subscription,
        });
        self.set_notice("Enter to keep · Esc to cancel · ⌘S to save", false);
        cx.notify();
    }

    /// Close the cell editor without keeping what was typed (Escape).
    pub fn cancel_edit(&mut self, cx: &mut Context<TableState<Self>>) {
        // Clearing `active` first makes the input's Blur, which follows, a no-op.
        if self.active.take().is_some() {
            self.notice = None;
            cx.notify();
        }
    }

    /// Keep the cell being typed into as a pending change, as Enter does.
    pub fn commit_active_edit(&mut self, cx: &mut Context<TableState<Self>>) {
        self.commit_edit(cx);
    }

    fn commit_edit(&mut self, cx: &mut Context<TableState<Self>>) {
        let Some(active) = self.active.take() else {
            return;
        };
        let typed = active.input.read(cx).value().to_string();
        // A new row's untouched cell left empty keeps its DEFAULT.
        if typed.is_empty() && self.takes_default(active.row_ix, active.col_ix) {
            cx.notify();
            return;
        }
        let was_null = self.current_value(active.row_ix, active.col_ix).is_none();
        // Opening a NULL cell and leaving it empty keeps it NULL rather than turning it into ''.
        let value = if was_null && typed.is_empty() {
            None
        } else {
            Some(typed)
        };
        self.set_pending(active.row_ix, active.col_ix, value);
        cx.notify();
    }

    /// Mark the selected cell as NULL (unsaved until ⌘S).
    /// `cell` is the table's selection, so its column is an on-screen position.
    pub fn set_null(&mut self, cell: Option<(usize, usize)>, cx: &mut Context<TableState<Self>>) {
        let cell = cell.map(|(row_ix, col_ix)| (row_ix, self.real_col(col_ix)));
        if let Err(reason) = &self.edit_target {
            let reason = reason.clone();
            self.set_notice(reason, false);
        } else if cell.is_some_and(|(row_ix, _)| self.deleted.contains(&row_ix)) {
            self.set_notice(
                "Row is marked for deletion; press Delete Row again to restore it",
                false,
            );
        } else if let Some((row_ix, col_ix)) = cell {
            self.active = None;
            self.set_pending(row_ix, col_ix, None);
        } else {
            self.set_notice("Select a cell first", false);
        }
        cx.notify();
    }

    /// Put the selected cell of a new row back to its column DEFAULT (undoable).
    /// `cell` is the table's selection, so its column is an on-screen position.
    pub fn set_default(
        &mut self,
        cell: Option<(usize, usize)>,
        cx: &mut Context<TableState<Self>>,
    ) {
        let cell = cell.map(|(row_ix, col_ix)| (row_ix, self.real_col(col_ix)));
        match cell {
            None => self.set_notice("Select a cell first", false),
            Some((row_ix, _)) if self.deleted.contains(&row_ix) => self.set_notice(
                "Row is marked for deletion; press Delete Row again to restore it",
                false,
            ),
            Some((row_ix, _)) if !self.is_new(row_ix) => self.set_notice(
                "Only new rows take DEFAULT; saved rows keep their stored value",
                false,
            ),
            Some(cell) => {
                self.active = None;
                if self.pending.contains_key(&cell) {
                    let before = self.snapshot();
                    self.pending.remove(&cell);
                    self.record(before);
                    self.notice = None;
                }
            }
        }
        cx.notify();
    }

    /// Record a value; typing the loaded value back removes the pending edit.
    fn set_pending(&mut self, row_ix: usize, col_ix: usize, value: Option<String>) {
        let before = self.snapshot();
        self.apply_pending(row_ix, col_ix, value);
        self.record(before);
    }

    fn apply_pending(&mut self, row_ix: usize, col_ix: usize, value: Option<String>) {
        self.notice = None;
        if self.is_new(row_ix) {
            // New rows have no stored value to compare with.
            self.pending.insert((row_ix, col_ix), value);
            return;
        }
        let original = self
            .rows
            .get(row_ix)
            .and_then(|row| row.get(col_ix))
            .cloned()
            .flatten();
        if original.as_ref().map(|v| v.to_string()) == value {
            self.pending.remove(&(row_ix, col_ix));
        } else {
            self.pending.insert((row_ix, col_ix), value);
        }
        self.notice = None;
    }

    pub fn discard(&mut self, cx: &mut Context<TableState<Self>>) {
        self.active = None;
        self.history.clear();
        self.pending.clear();
        self.deleted.clear();
        if let Some(from) = self.new_rows_from.take() {
            self.rows.truncate(from);
        }
        self.set_notice("Changes discarded", false);
        cx.notify();
    }

    /// Write every pending change (edits, deletions, new rows) in one transaction.
    pub fn save(&mut self, cx: &mut Context<TableState<Self>>) {
        // A cell still being typed into counts as an edit.
        self.commit_edit(cx);
        let (Some((pool, table)), Ok(_)) = (self.source.clone(), &self.edit_target) else {
            return;
        };
        if self.saving || !self.has_changes() {
            return;
        }
        let PendingSave {
            changes,
            update_rows,
            insert_rows,
        } = match self.pending_changes() {
            Ok(save) => save,
            Err(message) => {
                self.set_notice(message, true);
                cx.notify();
                return;
            }
        };
        let change_count = self.pending_count();

        // A page already in flight may read the table after the save commits, at an
        // offset that no longer accounts for the deleted rows: drop it and load it again
        // once the save is done.
        let dropped_page = self.loading;
        if dropped_page {
            self.generation += 1;
            self.loading = false;
        }
        self.saving = true;
        self.set_notice(format!("Saving {change_count} changes…"), false);
        cx.notify();

        let handle = db_runtime().spawn(async move {
            let mut conn = pool.acquire().await.map_err(|err| err.to_string())?;
            apply_changes(&mut conn, &table, &changes)
                .await
                .map_err(|err| err.to_string())
        });

        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let result = handle.await;
            this.update(cx, |state, cx| {
                let delegate = state.delegate_mut();
                delegate.saving = false;
                match result {
                    Ok(Ok(stored)) => {
                        for ((row_ix, cols), values) in update_rows.into_iter().zip(stored.updated)
                        {
                            for (col_ix, value) in cols.into_iter().zip(values) {
                                delegate.rows[row_ix][col_ix] = value.map(SharedString::from);
                            }
                        }
                        let column_count = delegate.columns.len();
                        for (row_ix, row) in insert_rows.into_iter().zip(stored.inserted) {
                            if row.len() == column_count {
                                delegate.rows[row_ix] =
                                    row.into_iter().map(|v| v.map(SharedString::from)).collect();
                            }
                        }
                        // Drop deleted rows (and discarded new ones); indices no longer matter
                        // because every pending change has just been applied.
                        let deleted = std::mem::take(&mut delegate.deleted);
                        let mut ix = 0;
                        delegate.rows.retain(|_| {
                            let keep = !deleted.contains(&ix);
                            ix += 1;
                            keep
                        });
                        let added = delegate.new_rows_from.take().is_some();
                        delegate.pending.clear();
                        delegate.history.clear();
                        delegate.set_notice(format!("Saved {change_count} changes"), false);
                        // New rows sit at the end of what is loaded but may belong to later
                        // pages, so reload when more pages remain.
                        if added && delegate.has_more {
                            let view = delegate.view.clone();
                            delegate.change_view(view, cx);
                            delegate.set_notice(format!("Saved {change_count} changes"), false);
                        }
                    }
                    Ok(Err(message)) => delegate.set_notice(message, true),
                    Err(err) => delegate.set_notice(format!("database task failed: {err}"), true),
                }
                if dropped_page {
                    delegate.load_next_page(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// What a save sends: one UPDATE per kept existing row, the deleted existing rows,
    /// and one INSERT per kept new row listing only the cells that were set (the others
    /// take their DEFAULT). `Err` when the table is read-only or a key value is NULL.
    fn pending_changes(&self) -> Result<PendingSave, String> {
        let target = self.edit_target.as_ref().map_err(Clone::clone)?;
        let key_of = |row: &Vec<Option<SharedString>>| -> Option<Vec<String>> {
            target
                .key_columns
                .iter()
                .map(|&ix| row[ix].as_ref().map(|v| v.to_string()))
                .collect()
        };

        // One UPDATE per kept existing row, so changing several key columns of a row works.
        let mut update_rows: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for &(row_ix, col_ix) in self.pending.keys() {
            if !self.is_new(row_ix) && !self.deleted.contains(&row_ix) {
                update_rows.entry(row_ix).or_default().push(col_ix);
            }
        }
        const NULL_KEY: &str = "A primary key value is NULL; cannot locate the row";
        let mut changes = TableChanges::default();
        for (&row_ix, cols) in &update_rows {
            let key = key_of(&self.rows[row_ix]).ok_or(NULL_KEY)?;
            let values = cols
                .iter()
                .map(|&col_ix| {
                    (
                        self.column_names[col_ix].clone(),
                        self.pending[&(row_ix, col_ix)].clone(),
                    )
                })
                .collect();
            changes.updates.push(RowEdit { key, values });
        }
        for &row_ix in self.deleted.iter().filter(|ix| !self.is_new(**ix)) {
            let key = key_of(&self.rows[row_ix]).ok_or(NULL_KEY)?;
            changes.deletes.push(key);
        }
        let insert_rows: Vec<usize> = self
            .new_rows_from
            .map(|from| {
                (from..self.rows.len())
                    .filter(|ix| !self.deleted.contains(ix))
                    .collect()
            })
            .unwrap_or_default();
        for &row_ix in &insert_rows {
            let values = (0..self.columns.len())
                .filter_map(|col_ix| {
                    let value = self.pending.get(&(row_ix, col_ix))?;
                    Some((self.column_names[col_ix].clone(), value.clone()))
                })
                .collect();
            changes.inserts.push(RowInsert { values });
        }
        Ok(PendingSave {
            changes,
            update_rows,
            insert_rows,
        })
    }
}

/// Columns sized to fit their header and the `sample` rows (the first page).
/// Not "sortable" for the table itself: clicking a name sorts, and render_th draws the arrow.
fn build_columns(names: &[String], sample: &[Vec<Option<String>>]) -> Vec<Column> {
    let widths = tableshift::columns::fit_widths(names, sample);
    names
        .iter()
        .zip(widths)
        .enumerate()
        // Keys must be unique; queries may return duplicate names (e.g. two `id`s).
        .map(|(ix, (name, width))| {
            Column::new(format!("{ix}:{name}"), name.clone()).width(px(width))
        })
        .collect()
}

fn into_cells(rows: Vec<Vec<Option<String>>>) -> Vec<Vec<Option<SharedString>>> {
    rows.into_iter()
        .map(|row| row.into_iter().map(|v| v.map(SharedString::from)).collect())
        .collect()
}

impl TableDelegate for RowsDelegate {
    fn columns_count(&self, _: &App) -> usize {
        self.visible_cols.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, col_ix: usize, _: &App) -> Column {
        self.columns[self.real_col(col_ix)].clone()
    }

    /// Right-click menu: the clicked row becomes the selected one, so it is clear what is
    /// copied. Items are bound to actions, so the menu shows their shortcuts.
    fn context_menu(
        &mut self,
        row_ix: usize,
        menu: PopupMenu,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> PopupMenu {
        self.highlighted_row = Some(row_ix);
        cx.notify();
        let menu = menu.menu("Copy row", Box::new(crate::tab_view::CopyRow));
        if self.source.is_none() {
            return menu;
        }
        let menu = menu.menu("Copy as INSERT", Box::new(crate::tab_view::CopyRowAsInsert));
        if self.can_copy_as_update() {
            menu.menu("Copy as UPDATE", Box::new(crate::tab_view::CopyRowAsUpdate))
        } else {
            menu
        }
    }

    /// Stripes and the selected row's tint, set here rather than by the table's own
    /// `stripe` option, which would paint over the selection on even rows.
    fn render_tr(
        &mut self,
        row_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        let selected = self.highlighted_row == Some(row_ix) || self.selection.contains(row_ix);
        div()
            .id(("row", row_ix))
            .when(row_ix % 2 == 1, |row| row.bg(cx.theme().table_even))
            .when(selected, |row| row.bg(cx.theme().primary.opacity(0.18)))
            // ⌘-click and ⇧-click build a selection of several rows; they are taken here,
            // before the cells, so the table does not turn them into a cell selection.
            .capture_any_mouse_down(cx.listener(
                move |state, event: &MouseDownEvent, window, cx| {
                    use tableshift::row_selection::ClickKind;
                    if event.button != MouseButton::Left {
                        return;
                    }
                    let kind = if event.modifiers.shift {
                        ClickKind::Extend
                    } else if event.modifiers.platform {
                        ClickKind::Toggle
                    } else {
                        return;
                    };
                    cx.stop_propagation();
                    window.focus(&state.focus_handle(cx), cx);
                    state.delegate_mut().modified_click(row_ix, kind, cx);
                },
            ))
    }

    /// Column name plus an arrow showing the active sort direction.
    fn render_th(
        &mut self,
        col_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let col_ix = self.real_col(col_ix);
        let name = self.column_names.get(col_ix).cloned().unwrap_or_default();
        let arrow = match &self.view.sort {
            Some((col, SortOrder::Ascending)) if *col == name => Some(IconName::ArrowUp),
            Some((col, SortOrder::Descending)) if *col == name => Some(IconName::ArrowDown),
            _ => None,
        };
        h_flex()
            .w_full()
            .gap_1()
            .child(
                div()
                    .truncate()
                    .text_color(cx.theme().foreground)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(name),
            )
            .children(arrow.map(|icon| Icon::new(icon).size_4().text_color(cx.theme().primary)))
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let col_ix = self.real_col(col_ix);
        if let Some(active) = self
            .active
            .as_ref()
            .filter(|a| a.row_ix == row_ix && a.col_ix == col_ix)
        {
            return div()
                .size_full()
                .child(Input::new(&active.input).small())
                .into_any_element();
        }
        let is_new = self.is_new(row_ix);
        let edited = self.pending.contains_key(&(row_ix, col_ix));
        let takes_default = self.takes_default(row_ix, col_ix);
        let cell = match self.current_value(row_ix, col_ix) {
            _ if takes_default => div()
                .text_color(cx.theme().muted_foreground)
                .child("DEFAULT"),
            Some(value) => match self.reference_at(row_ix, col_ix).filter(|_| !is_new) {
                // A foreign key gets an arrow that opens the referenced row.
                // The tooltip text is built only when the tooltip opens.
                Some(reference) => {
                    let muted = cx.theme().muted_foreground;
                    let hover = cx.theme().primary;
                    h_flex()
                        .w_full()
                        .gap_1()
                        .child(div().flex_1().min_w_0().truncate().child(value))
                        .child(
                            div()
                                .id(("fk", row_ix * 10_000 + col_ix))
                                .flex_none()
                                .rounded_sm()
                                .cursor_pointer()
                                .text_color(muted)
                                .hover(move |el| el.text_color(hover))
                                .tooltip(move |window, cx| {
                                    Tooltip::new(reference.tooltip()).build(window, cx)
                                })
                                .on_click(cx.listener(move |state, _, _, cx| {
                                    cx.stop_propagation();
                                    state.delegate_mut().request_reference(row_ix, col_ix, cx);
                                }))
                                .child(Icon::new(AssetIcon::ArrowUpRight).size_3()),
                        )
                }
                None => div().truncate().child(value),
            },
            None => div().text_color(cx.theme().muted_foreground).child("NULL"),
        };
        let deleted = self.deleted.contains(&row_ix);
        // Besides color: deleted text is struck through, edited cells are underlined,
        // and the first column carries a row marker (D, +, •) with a bar on its left edge.
        let cell = if deleted {
            cell.size_full()
                .px_1()
                .line_through()
                .bg(cx.theme().danger.opacity(0.25))
        } else if edited {
            cell.size_full()
                .px_1()
                .border_b_2()
                .border_color(cx.theme().warning)
                .bg(cx.theme().warning.opacity(0.25))
        } else if is_new {
            cell.size_full().px_1().bg(cx.theme().success.opacity(0.15))
        } else {
            cell
        };
        let row_edited = || self.pending.keys().any(|(row, _)| *row == row_ix);
        let marker = match () {
            _ if col_ix != 0 => None,
            _ if deleted => Some(("D", cx.theme().danger)),
            _ if is_new => Some(("+", cx.theme().success)),
            _ if row_edited() => Some(("•", cx.theme().warning)),
            _ => None,
        };
        match marker {
            Some((symbol, color)) => h_flex()
                .size_full()
                .border_l_2()
                .border_color(color)
                .child(
                    div()
                        .w(px(14.))
                        .flex_none()
                        .text_xs()
                        .text_color(color)
                        .child(symbol),
                )
                .child(cell.flex_1().min_w_0())
                .into_any_element(),
            None => cell.into_any_element(),
        }
    }

    fn loading(&self, _: &App) -> bool {
        self.loading && self.rows.is_empty()
    }

    fn has_more(&self, _: &App) -> bool {
        // Paging would append real rows after the unsaved new ones.
        self.has_more && !self.loading && self.new_rows_from.is_none()
    }

    fn perform_sort(
        &mut self,
        col_ix: usize,
        sort: ColumnSort,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        self.sort_icon_clicked = true;
        let col_ix = self.real_col(col_ix);
        let Some(name) = self.column_names.get(col_ix).cloned() else {
            return;
        };
        let mut view = self.view.clone();
        view.sort = match sort {
            ColumnSort::Ascending => Some((name, SortOrder::Ascending)),
            ColumnSort::Descending => Some((name, SortOrder::Descending)),
            ColumnSort::Default => None,
        };
        if !self.change_view(view, cx) {
            // The table already flipped its header indicator; put it back after this call returns.
            self.sync_column_sorts();
            let table = cx.entity();
            cx.defer(move |cx| table.update(cx, |table, cx| table.refresh(cx)));
        }
    }

    fn load_more(&mut self, _: &mut Window, cx: &mut Context<TableState<Self>>) {
        self.load_next_page(cx);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{EditTarget, RowsDelegate};
    use gpui_kit::component::table::TableState;
    use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext};
    use tableshift::db::RowPage;
    use tableshift::db::postgres::RowInsert;

    /// A browsed table `id, name` keyed by `id`, with one stored row.
    pub(crate) fn editable_table(
        cx: &mut TestAppContext,
    ) -> (Entity<TableState<RowsDelegate>>, &mut VisualTestContext) {
        cx.update(gpui_kit::init);
        let cx = cx.add_empty_window();
        let mut delegate = RowsDelegate::from_page(RowPage {
            columns: vec!["id".into(), "name".into()],
            rows: vec![vec![Some("1".into()), Some("stored".into())]],
        });
        delegate.edit_target = Ok(EditTarget {
            key_columns: vec![0],
        });
        let table = cx.update(|window, cx| cx.new(|cx| TableState::new(delegate, window, cx)));
        (table, cx)
    }

    fn inserts(
        table: &Entity<TableState<RowsDelegate>>,
        cx: &mut VisualTestContext,
    ) -> Vec<RowInsert> {
        cx.update(|_, cx| {
            table
                .read(cx)
                .delegate()
                .pending_changes()
                .expect("changes build")
                .changes
                .inserts
        })
    }

    /// S61: the foreign-key arrow's tooltip text, built when the tooltip opens.
    #[test]
    fn reference_tooltip_lists_every_condition() {
        let reference = |conditions: &[(&str, &str)]| super::Reference {
            table: tableshift::db::TableRef {
                schema: "public".into(),
                name: "users".into(),
            },
            conditions: conditions
                .iter()
                .map(|(c, v)| (c.to_string(), v.to_string()))
                .collect(),
        };
        assert_eq!(
            reference(&[("id", "7")]).tooltip(),
            "Open users where id = 7"
        );
        assert_eq!(
            reference(&[("org", "1"), ("id", "7")]).tooltip(),
            "Open users where org = 1 and id = 7"
        );
    }

    /// S53: a new row's cell typed with Enter, then put back with Set DEFAULT, is left
    /// out of the INSERT; undo brings the typed value back into it.
    #[gpui_kit::test]
    async fn set_default_leaves_cell_out_of_insert_and_undo_restores_it(cx: &mut TestAppContext) {
        let (table, cx) = editable_table(cx);
        let (new_row, name_col) = (1, 1);

        // "+ Row", then double-click the `name` cell, type and press Enter.
        cx.update(|window, cx| {
            table.update(cx, |state, cx| {
                assert!(state.delegate_mut().add_row(cx));
                state
                    .delegate_mut()
                    .start_edit(new_row, name_col, window, cx);
                let input = state
                    .delegate()
                    .active
                    .as_ref()
                    .expect("cell editor open")
                    .input
                    .clone();
                input.update(cx, |input, cx| input.set_value("typed", window, cx));
                state.delegate_mut().commit_active_edit(cx);
            })
        });
        assert_eq!(
            inserts(&table, cx),
            vec![RowInsert {
                values: vec![("name".into(), Some("typed".into()))],
            }]
        );

        // Set DEFAULT on that cell: the column is omitted, so it takes its DEFAULT.
        cx.update(|_, cx| {
            table.update(cx, |state, cx| {
                state
                    .delegate_mut()
                    .set_default(Some((new_row, name_col)), cx)
            })
        });
        assert_eq!(inserts(&table, cx), vec![RowInsert { values: vec![] }]);

        // ⌘Z: the typed value is back in the INSERT.
        cx.update(|_, cx| table.update(cx, |state, cx| state.delegate_mut().undo(cx)));
        assert_eq!(
            inserts(&table, cx),
            vec![RowInsert {
                values: vec![("name".into(), Some("typed".into()))],
            }]
        );
    }

    /// S54: the Details panel tells a new row's unset field (DEFAULT) from one set to NULL.
    #[gpui_kit::test]
    async fn new_row_field_reports_default_until_set_and_after_set_default(
        cx: &mut TestAppContext,
    ) {
        let (table, cx) = editable_table(cx);
        let (stored_row, new_row, name_col) = (0, 1, 1);
        let field = |table: &Entity<TableState<RowsDelegate>>, cx: &mut VisualTestContext| {
            cx.update(|_, cx| {
                let delegate = table.read(cx).delegate();
                (
                    delegate.takes_default(new_row, name_col),
                    delegate.cell_value(new_row, name_col),
                )
            })
        };

        cx.update(|_, cx| table.update(cx, |state, cx| assert!(state.delegate_mut().add_row(cx))));
        assert_eq!(
            field(&table, cx),
            (true, Some(None)),
            "unset field is DEFAULT"
        );

        // Set NULL: a real NULL, no longer DEFAULT.
        cx.update(|_, cx| {
            table.update(cx, |state, cx| {
                state.delegate_mut().set_null(Some((new_row, name_col)), cx)
            })
        });
        assert_eq!(field(&table, cx), (false, Some(None)), "field set to NULL");

        // Set DEFAULT: DEFAULT again.
        cx.update(|_, cx| {
            table.update(cx, |state, cx| {
                state
                    .delegate_mut()
                    .set_default(Some((new_row, name_col)), cx)
            })
        });
        assert_eq!(field(&table, cx), (true, Some(None)), "back to DEFAULT");

        // Stored rows never take DEFAULT.
        cx.update(|_, cx| {
            assert!(
                !table
                    .read(cx)
                    .delegate()
                    .takes_default(stored_row, name_col)
            );
        });
    }
}
