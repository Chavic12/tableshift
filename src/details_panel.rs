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
    /// Muted text shown when the input is empty: "DEFAULT", "NULL" or "EMPTY", like the grid.
    placeholder: &'static str,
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
        let placeholder = Self::placeholder_for(delegate, row_ix, col_ix, value.as_deref());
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
            placeholder,
            json: shown.json,
            input,
            error: None,
            _subscription: subscription,
        })
    }

    /// What an empty field shows: an unset cell of a new row takes its DEFAULT.
    fn placeholder_for(
        delegate: &RowsDelegate,
        row_ix: usize,
        col_ix: usize,
        value: Option<&str>,
    ) -> &'static str {
        if delegate.takes_default(row_ix, col_ix) {
            "DEFAULT"
        } else {
            field_display(value).placeholder
        }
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
                // Same text, so sync does not rebuild (and unfocus) the field; it only
                // updates the placeholder (DEFAULT → NULL when a set field is cleared).
                field.shown = text;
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
        // DEFAULT, NULL and EMPTY all show empty text, so compare the placeholder too.
        let mut stale = Vec::new();
        let mut relabel = Vec::new();
        for f in &self.fields {
            let Some(value) = delegate.cell_value(row_ix, f.col_ix) else {
                continue;
            };
            if Self::input_text(&f.input, cx) != f.shown {
                continue; // The user is editing it.
            }
            if field_display(value.as_deref()).text != f.shown {
                stale.push(f.col_ix);
            } else {
                let placeholder =
                    Self::placeholder_for(delegate, row_ix, f.col_ix, value.as_deref());
                if placeholder != f.placeholder {
                    relabel.push((f.col_ix, placeholder));
                }
            }
        }
        // Only the placeholder changed: update it in place, keeping focus.
        for (col_ix, placeholder) in relabel {
            if let Some(field) = self.fields.iter_mut().find(|f| f.col_ix == col_ix) {
                field.placeholder = placeholder;
                if let FieldInput::Line(input) = &field.input {
                    input.update(cx, |input, cx| {
                        input.set_placeholder(placeholder, window, cx)
                    });
                }
            }
        }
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

#[cfg(test)]
mod tests {
    use super::{DetailsPanel, FieldInput};
    use gpui_kit::{AppContext as _, Entity, Focusable as _, TestAppContext, VisualTestContext};

    fn placeholder(p: &Entity<DetailsPanel>, col: usize, cx: &mut VisualTestContext) -> String {
        cx.update(|_, cx| {
            match &p
                .read(cx)
                .fields
                .iter()
                .find(|f| f.col_ix == col)
                .unwrap()
                .input
            {
                FieldInput::Line(i) => i.read(cx).presentation().placeholder().to_string(),
                FieldInput::Block(_) => unreachable!(),
            }
        })
    }

    fn type_and_commit(
        p: &Entity<DetailsPanel>,
        col: usize,
        text: &str,
        cx: &mut VisualTestContext,
    ) {
        let text = text.to_string();
        cx.update(|window, cx| {
            let FieldInput::Line(input) = &p
                .read(cx)
                .fields
                .iter()
                .find(|f| f.col_ix == col)
                .unwrap()
                .input
            else {
                unreachable!()
            };
            let input = input.clone();
            input.update(cx, |s, cx| s.set_value(text, window, cx));
            p.update(cx, |p, cx| p.commit(col, cx));
        });
        cx.run_until_parked();
    }

    /// S54: DEFAULT until set; a field set to NULL shows NULL, also when cleared in Details.
    #[gpui_kit::test]
    async fn details_field_shows_default_then_null(cx: &mut TestAppContext) {
        let (table, cx) = crate::rows_table::tests::editable_table(cx);
        let panel = cx.update(|w, cx| cx.new(|cx| DetailsPanel::new(table.clone(), w, cx)));
        cx.update(|_, cx| table.update(cx, |s, cx| assert!(s.delegate_mut().add_row(cx))));
        cx.update(|w, cx| panel.update(cx, |p, cx| p.show_row(1, w, cx)));
        assert_eq!(placeholder(&panel, 1, cx), "DEFAULT");
        type_and_commit(&panel, 1, "", cx);
        assert!(
            cx.update(|_, cx| table.read(cx).delegate().takes_default(1, 1)),
            "empty keeps DEFAULT"
        );
        type_and_commit(&panel, 1, "x", cx);
        type_and_commit(&panel, 1, "", cx);
        assert_eq!(
            cx.update(|_, cx| table.read(cx).delegate().cell_value(1, 1)),
            Some(None)
        );
        assert_eq!(
            placeholder(&panel, 1, cx),
            "NULL",
            "a cleared field is a real NULL"
        );
        cx.update(|_, cx| table.update(cx, |s, cx| s.delegate_mut().set_default(Some((1, 1)), cx)));
        cx.run_until_parked();
        assert_eq!(placeholder(&panel, 1, cx), "DEFAULT");
        cx.update(|_, cx| table.update(cx, |s, cx| s.delegate_mut().set_null(Some((1, 1)), cx)));
        cx.run_until_parked();
        assert_eq!(placeholder(&panel, 1, cx), "NULL");
    }

    /// A stored row switched between EMPTY and NULL from the grid updates its placeholder.
    #[gpui_kit::test]
    async fn details_field_follows_empty_and_null(cx: &mut TestAppContext) {
        let (table, cx) = crate::rows_table::tests::editable_table(cx);
        let panel = cx.update(|w, cx| cx.new(|cx| DetailsPanel::new(table.clone(), w, cx)));
        cx.update(|w, cx| panel.update(cx, |p, cx| p.show_row(0, w, cx)));
        let set = |value: Option<&str>, cx: &mut VisualTestContext| {
            let value = value.map(str::to_string);
            cx.update(|_, cx| {
                table.update(cx, |s, cx| {
                    s.delegate_mut().set_cell_value(0, 1, value, cx).unwrap()
                })
            });
            cx.run_until_parked();
        };
        set(Some(""), cx);
        assert_eq!(placeholder(&panel, 1, cx), "EMPTY");
        cx.update(|_, cx| table.update(cx, |s, cx| s.delegate_mut().set_null(Some((0, 1)), cx)));
        cx.run_until_parked();
        assert_eq!(placeholder(&panel, 1, cx), "NULL", "EMPTY → NULL");
        set(Some(""), cx);
        assert_eq!(placeholder(&panel, 1, cx), "EMPTY", "NULL → EMPTY");
    }

    /// S59: a focused Details field keeps its input, focus and the text being typed
    /// while the grid changes its label (DEFAULT → NULL → DEFAULT) or another cell.
    #[gpui_kit::test]
    async fn details_field_keeps_focus_and_typed_text_on_relabel(cx: &mut TestAppContext) {
        let (table, cx) = crate::rows_table::tests::editable_table(cx);
        let panel = cx.update(|w, cx| cx.new(|cx| DetailsPanel::new(table.clone(), w, cx)));
        cx.update(|_, cx| table.update(cx, |s, cx| assert!(s.delegate_mut().add_row(cx))));
        cx.update(|w, cx| panel.update(cx, |p, cx| p.show_row(1, w, cx)));
        let input = cx.update(|_, cx| match &p_field(&panel, 1, cx).input {
            FieldInput::Line(i) => i.clone(),
            FieldInput::Block(_) => unreachable!(),
        });
        cx.update(|w, cx| input.read(cx).focus_handle(cx).focus(w, cx));
        cx.run_until_parked();
        let check = |label: &str, text: &str, cx: &mut VisualTestContext| {
            cx.update(|w, cx| {
                let FieldInput::Line(now) = &p_field(&panel, 1, cx).input else {
                    unreachable!()
                };
                assert_eq!(now.entity_id(), input.entity_id(), "{label}: same input");
                assert_eq!(now.read(cx).value().to_string(), text, "{label}: text kept");
                assert!(
                    now.read(cx).focus_handle(cx).is_focused(w),
                    "{label}: still focused"
                );
            });
        };
        let grid = |null: bool, cell: (usize, usize), cx: &mut VisualTestContext| {
            cx.update(|_, cx| {
                table.update(cx, |s, cx| {
                    if null {
                        s.delegate_mut().set_null(Some(cell), cx)
                    } else {
                        s.delegate_mut().set_default(Some(cell), cx)
                    }
                })
            });
            cx.run_until_parked();
        };

        // Focused but nothing typed yet: the label is updated in place.
        assert_eq!(placeholder(&panel, 1, cx), "DEFAULT");
        grid(true, (1, 1), cx);
        assert_eq!(placeholder(&panel, 1, cx), "NULL");
        check("DEFAULT → NULL", "", cx);

        // Typing (not committed), then the grid changes this cell and another one.
        cx.update(|w, cx| input.update(cx, |s, cx| s.set_value("typing", w, cx)));
        grid(false, (1, 1), cx);
        check("NULL → DEFAULT", "typing", cx);
        grid(true, (1, 0), cx);
        check("other cell → NULL", "typing", cx);
        grid(true, (1, 1), cx);
        check("DEFAULT → NULL while typing", "typing", cx);
    }

    fn p_field<'a>(
        p: &Entity<DetailsPanel>,
        col: usize,
        cx: &'a gpui_kit::App,
    ) -> &'a super::Field {
        p.read(cx).fields.iter().find(|f| f.col_ix == col).unwrap()
    }
}
