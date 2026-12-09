use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Editor, EditorState, Input, InputEvent, InputState};
use gpui_kit::component::table::TableState;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use tableshift::db::errors::describe;
use tableshift::db::postgres::{TableDetails, table_details};
use tableshift::json_view::{compact_json, field_display, is_json_type, validate_json};

use crate::rows_table::RowsDelegate;
use crate::runtime::db_runtime;

/// Line height used to size multi-line value editors.
const LINE_HEIGHT: f32 = 18.;
const BLOCK_MIN_HEIGHT: f32 = 60.;
const BLOCK_MAX_HEIGHT: f32 = 320.;

enum FieldInput {
    Line(Entity<InputState>),
    Block(Entity<EditorState>),
}

/// One column of the selected row.
struct Field {
    col_ix: usize,
    name: String,
    data_type: Option<String>,
    /// Text the input was filled with, to tell real edits from untouched fields.
    shown: String,
    was_null: bool,
    /// An unset field of a new row: shows "DEFAULT", like the grid.
    takes_default: bool,
    json: bool,
    input: FieldInput,
    error: Option<String>,
    _subscription: Subscription,
}

/// Right-hand panel like TablePlus's Details: every field of the selected row with its
/// type, editable in place; with no row selected, the table's sizes and comment.
pub struct DetailsPanel {
    rows: Entity<TableState<RowsDelegate>>,
    search: Entity<InputState>,
    row: Option<usize>,
    fields: Vec<Field>,
    /// Loaded on first show for browsed tables; `Err` holds the load error.
    table_details: Option<Result<TableDetails, String>>,
    _subscriptions: Vec<Subscription>,
}

impl DetailsPanel {
    pub fn new(
        rows: Entity<TableState<RowsDelegate>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search for field"));
        let subscriptions = vec![
            cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    cx.notify();
                }
            }),
            // Saves and grid edits change values; keep untouched fields in step.
            cx.observe_in(&rows, window, |this, _, window, cx| this.sync(window, cx)),
        ];
        let mut this = Self {
            rows,
            search,
            row: None,
            fields: Vec::new(),
            table_details: None,
            _subscriptions: subscriptions,
        };
        this.load_table_details(cx);
        this
    }

    fn load_table_details(&mut self, cx: &mut Context<Self>) {
        let Some((pool, table, _)) = self.rows.read(cx).delegate().export_source() else {
            return;
        };
        let handle = db_runtime().spawn(async move {
            let mut conn = pool.acquire().await?;
            table_details(&mut conn, &table).await
        });
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let result = match handle.await {
                Ok(Ok(details)) => Ok(details),
                Ok(Err(err)) => Err(describe(&err)),
                Err(err) => Err(format!("database task failed: {err}")),
            };
            this.update(cx, |this, cx| {
                this.table_details = Some(result);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Show every field of `row_ix`.
    pub fn show_row(&mut self, row_ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.row == Some(row_ix) {
            return;
        }
        self.row = Some(row_ix);
        let column_count = self.rows.read(cx).delegate().column_names().len();
        self.fields = (0..column_count)
            .filter_map(|col_ix| self.make_field(row_ix, col_ix, window, cx))
            .collect();
        cx.notify();
    }

    fn make_field(
        &self,
        row_ix: usize,
        col_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Field> {
        let delegate = self.rows.read(cx).delegate();
        let value = delegate.cell_value(row_ix, col_ix)?;
        let name = delegate.column_names().get(col_ix)?.clone();
        let data_type = delegate.column_type(col_ix).map(str::to_string);
        let read_only = delegate.edit_blocker(row_ix).is_some();
        let takes_default = delegate.takes_default(row_ix, col_ix);
        let shown = field_display(value.as_deref());

        let (input, subscription) = if shown.multiline {
            let text = shown.text.clone();
            let json = shown.json;
            let editor = cx.new(|cx| {
                let editor = EditorState::new(window, cx)
                    .line_number(false)
                    .default_value(text);
                if json {
                    editor.language("json")
                } else {
                    editor
                }
            });
            editor.update(cx, |editor, cx| editor.set_readonly(read_only, cx));
            let subscription = cx.subscribe_in(
                &editor,
                window,
                move |this, _, event: &InputEvent, _, cx| {
                    if let InputEvent::Blur = event {
                        this.commit(col_ix, cx);
                    }
                },
            );
            (FieldInput::Block(editor), subscription)
        } else {
            let text = shown.text.clone();
            // The placeholder is muted, as "DEFAULT" is in the grid.
            let placeholder = if takes_default {
                "DEFAULT"
            } else {
                shown.placeholder
            };
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .default_value(text)
            });
            let subscription =
                cx.subscribe_in(&input, window, move |this, _, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                        this.commit(col_ix, cx);
                    }
                });
            (FieldInput::Line(input), subscription)
        };
        Some(Field {
            col_ix,
            name,
            data_type,
            shown: shown.text,
            was_null: value.is_none(),
            takes_default,
            json: shown.json,
            input,
            error: None,
            _subscription: subscription,
        })
    }

    fn input_text(input: &FieldInput, cx: &App) -> String {
        match input {
            FieldInput::Line(input) => input.read(cx).value().to_string(),
            FieldInput::Block(editor) => editor.read(cx).value().to_string(),
        }
    }

    /// Turn an edited field into a pending cell edit (saved with ⌘S).
    fn commit(&mut self, col_ix: usize, cx: &mut Context<Self>) {
        let Some(row_ix) = self.row else { return };
        let Some(field) = self.fields.iter_mut().find(|f| f.col_ix == col_ix) else {
            return;
        };
        let text = Self::input_text(&field.input, cx);
        if text == field.shown {
            return;
        }
        let is_json_column = field.data_type.as_deref().is_some_and(is_json_type);
        if is_json_column && let Err(err) = validate_json(&text) {
            field.error = Some(err);
            cx.notify();
            return;
        }
        // Indented JSON goes back compact, the way it was stored.
        let value = if field.json || is_json_column {
            compact_json(&text).unwrap_or(text.clone())
        } else {
            text.clone()
        };
        // Leaving a NULL field empty keeps it NULL (and a DEFAULT field never gets here
        // empty: its text starts empty, so an untouched empty field keeps DEFAULT).
        let value = if field.was_null && text.is_empty() {
            None
        } else {
            Some(value)
        };
        let result = self.rows.update(cx, |state, cx| {
            state
                .delegate_mut()
                .set_cell_value(row_ix, col_ix, value, cx)
        });
        let field = self
            .fields
            .iter_mut()
            .find(|f| f.col_ix == col_ix)
            .expect("field exists");
        match result {
            Ok(()) => {
                field.shown = text;
                // The value is now set, so sync does not rebuild (and unfocus) the field.
                field.takes_default = false;
                field.error = None;
            }
            Err(err) => field.error = Some(err),
        }
        cx.notify();
    }

    /// Refill fields whose stored value changed elsewhere and that the user has not edited.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row_ix) = self.row else { return };
        let delegate = self.rows.read(cx).delegate();
        if delegate.cell_value(row_ix, 0).is_none() {
            // The row is gone (reloaded, sorted or filtered): show the table info again.
            self.row = None;
            self.fields.clear();
            cx.notify();
            return;
        }
        let stale: Vec<usize> = self
            .fields
            .iter()
            .filter(|f| {
                let Some(value) = delegate.cell_value(row_ix, f.col_ix) else {
                    return false;
                };
                let untouched = Self::input_text(&f.input, cx) == f.shown;
                // NULL and DEFAULT both show empty text: compare the DEFAULT state too.
                let default_changed = delegate.takes_default(row_ix, f.col_ix) != f.takes_default;
                untouched && (field_display(value.as_deref()).text != f.shown || default_changed)
            })
            .map(|f| f.col_ix)
            .collect();
        for col_ix in stale {
            if let Some(new_field) = self.make_field(row_ix, col_ix, window, cx)
                && let Some(slot) = self.fields.iter_mut().find(|f| f.col_ix == col_ix)
            {
                *slot = new_field;
            }
        }
        cx.notify();
    }

    fn render_field(&self, field: &Field, cx: &App) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let mono = cx.theme().mono_font_family.clone();
        let read_only = self
            .row
            .and_then(|row| self.rows.read(cx).delegate().edit_blocker(row))
            .is_some();
        let value = match &field.input {
            FieldInput::Line(input) => Input::new(input)
                .small()
                .disabled(read_only)
                .into_any_element(),
            FieldInput::Block(editor) => {
                let lines = field.shown.lines().count().max(1) as f32;
                let height = (lines * LINE_HEIGHT + 16.).clamp(BLOCK_MIN_HEIGHT, BLOCK_MAX_HEIGHT);
                div()
                    .h(px(height))
                    .rounded_md()
                    .border_1()
                    .border_color(cx.theme().border)
                    .child(
                        Editor::new(editor)
                            .bordered(false)
                            .h_full()
                            .font_family(mono.clone())
                            .text_sm(),
                    )
                    .into_any_element()
            }
        };
        // Foreign key: a link to the referenced row, like the arrow in the grid.
        let link = self.row.zip(
            self.rows
                .read(cx)
                .delegate()
                .foreign_key_target(field.col_ix)
                .map(|t| t.name.clone()),
        );
        let link = link.filter(|_| !field.was_null).map(|(row_ix, target)| {
            // (A composite key with a NULL part does nothing on click: there is no target row.)
            let rows = self.rows.clone();
            let col_ix = field.col_ix;
            let hover = cx.theme().primary;
            h_flex()
                .id(("fk-link", col_ix))
                .gap_1()
                .text_xs()
                .text_color(muted)
                .cursor_pointer()
                .hover(move |el| el.text_color(hover))
                .on_click(move |_, _, cx| {
                    rows.update(cx, |state, cx| {
                        state.delegate_mut().request_reference(row_ix, col_ix, cx)
                    })
                })
                .child(Icon::new(IconName::ArrowUpRight).size_3())
                .child(format!("Open in {target}"))
        });
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .justify_between()
                    .items_end()
                    .gap_2()
                    .child(
                        div()
                            .truncate()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(cx.theme().foreground)
                            .child(field.name.clone()),
                    )
                    .children(field.data_type.clone().map(|t| {
                        div()
                            .text_xs()
                            .text_color(muted)
                            .font_family(mono.clone())
                            .child(t)
                    })),
            )
            .child(value)
            .children(link)
            .children(
                field
                    .error
                    .clone()
                    .map(|err| div().text_xs().text_color(cx.theme().danger).child(err)),
            )
    }

    fn render_table_info(&self, cx: &App) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let item = |label: &str, value: Option<String>| {
            v_flex()
                .gap_1()
                .child(div().text_xs().text_color(muted).child(label.to_string()))
                .child(
                    div()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .border_1()
                        .border_color(cx.theme().border)
                        .text_sm()
                        .when(value.is_none(), |el| el.text_color(muted))
                        .child(value.unwrap_or_else(|| "NULL".into())),
                )
        };
        let hint = div()
            .text_xs()
            .text_color(muted)
            .child("Select a row to see its fields");
        match &self.table_details {
            None if self.rows.read(cx).delegate().export_source().is_none() => {
                hint.into_any_element()
            }
            None => v_flex()
                .gap_3()
                .child(hint)
                .child(div().text_sm().text_color(muted).child("Loading…"))
                .into_any_element(),
            Some(Err(err)) => v_flex()
                .gap_3()
                .child(hint)
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().danger)
                        .child(err.clone()),
                )
                .into_any_element(),
            Some(Ok(details)) => v_flex()
                .gap_3()
                .child(item("total_size", Some(details.total_size.clone())))
                .child(item("data_size", Some(details.data_size.clone())))
                .child(item("index_size", Some(details.index_size.clone())))
                .child(item("comment", details.comment.clone()))
                .child(hint)
                .into_any_element(),
        }
    }
}

impl Render for DetailsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.search.read(cx).value().to_lowercase();
        let body = if self.row.is_none() {
            self.render_table_info(cx)
        } else {
            let fields: Vec<AnyElement> = self
                .fields
                .iter()
                .filter(|f| query.is_empty() || f.name.to_lowercase().contains(&query))
                .map(|f| self.render_field(f, cx).into_any_element())
                .collect();
            v_flex().gap_3().children(fields).into_any_element()
        };

        v_flex()
            .w(px(360.))
            .flex_none()
            .h_full()
            .border_l_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().sidebar)
            .child(
                div()
                    .p_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(Input::new(&self.search).small().cleanable(true)),
            )
            .child(
                v_flex()
                    .id("details-fields")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_3()
                    .child(body),
            )
    }
}
