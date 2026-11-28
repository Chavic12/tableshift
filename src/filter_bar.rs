use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::select::{Select, SelectState};
use gpui_kit::component::table::TableState;
use gpui_kit::component::{ActiveTheme as _, Icon, IndexPath, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use tableshift::db::{Filter, FilterOp};

use crate::rows_table::RowsDelegate;

type Choices = SelectState<Vec<SharedString>>;

/// One "column · operator · value" row.
struct Condition {
    column: Entity<Choices>,
    op: Entity<Choices>,
    value: Entity<InputState>,
    _subscription: Subscription,
}

/// Filter conditions above a table grid, combined with AND.
pub struct FilterBar {
    rows: Entity<TableState<RowsDelegate>>,
    /// Column names, once the first page has loaded.
    names: Vec<SharedString>,
    conditions: Vec<Condition>,
    /// Conditions applied from outside (foreign-key navigation), copied into the rows on render.
    to_show: Option<Vec<Filter>>,
    _subscription: Subscription,
}

impl FilterBar {
    pub fn new(
        rows: Entity<TableState<RowsDelegate>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // Column names arrive with the first page.
        let subscription = cx.observe(&rows, |_, _, cx| cx.notify());
        Self {
            rows,
            names: Vec::new(),
            conditions: Vec::new(),
            to_show: None,
            _subscription: subscription,
        }
    }

    fn make_condition(
        &self,
        filter: Option<&Filter>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Condition {
        let column_ix = filter
            .and_then(|f| self.names.iter().position(|n| n.as_ref() == f.column))
            .unwrap_or(0);
        let op_ix = filter
            .and_then(|f| FilterOp::ALL.iter().position(|op| *op == f.op))
            .unwrap_or(0);
        let names = self.names.clone();
        let column =
            cx.new(|cx| SelectState::new(names, Some(IndexPath::new(column_ix)), window, cx));
        let labels: Vec<SharedString> = FilterOp::ALL.iter().map(|op| op.label().into()).collect();
        let op = cx.new(|cx| SelectState::new(labels, Some(IndexPath::new(op_ix)), window, cx));
        let text = filter.map(|f| f.value.clone()).unwrap_or_default();
        let value = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("value")
                .default_value(text)
        });
        let subscription = cx.subscribe_in(&value, window, |this, _, event, _, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.apply(cx);
            }
        });
        Condition {
            column,
            op,
            value,
            _subscription: subscription,
        }
    }

    fn selected_op(condition: &Condition, cx: &App) -> FilterOp {
        let ix = condition
            .op
            .read(cx)
            .selected_index(cx)
            .map(|ix| ix.row)
            .unwrap_or(0);
        FilterOp::ALL.get(ix).copied().unwrap_or(FilterOp::Equals)
    }

    /// Show `filters` in the bar (used when another view applied them).
    pub fn show_filters(&mut self, filters: Vec<Filter>, cx: &mut Context<Self>) {
        self.to_show = Some(filters);
        cx.notify();
    }

    fn add_condition(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let condition = self.make_condition(None, window, cx);
        self.conditions.push(condition);
        cx.notify();
    }

    fn remove_condition(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix < self.conditions.len() {
            self.conditions.remove(ix);
        }
        cx.notify();
    }

    /// Apply every condition with a value (or a NULL check); blank ones are ignored.
    fn apply(&mut self, cx: &mut Context<Self>) {
        let filters: Vec<Filter> = self
            .conditions
            .iter()
            .filter_map(|c| {
                let column = c.column.read(cx).selected_value().cloned()?;
                let value = c.value.read(cx).value().to_string();
                Filter::from_input(&column, Self::selected_op(c, cx), &value)
            })
            .collect();
        self.rows.update(cx, |state, cx| {
            state.delegate_mut().set_filters(filters, cx)
        });
    }

    fn clear(&mut self, cx: &mut Context<Self>) {
        let cleared = self.rows.update(cx, |state, cx| {
            state.delegate_mut().set_filters(Vec::new(), cx)
        });
        if cleared {
            // Back to a single blank condition, rebuilt on render.
            self.conditions.clear();
        }
        cx.notify();
    }

    fn render_condition(
        &self,
        ix: usize,
        condition: &Condition,
        active: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let takes_value = Self::selected_op(condition, cx).takes_value();
        let many = self.conditions.len() > 1;
        h_flex()
            .gap_2()
            .child(
                div()
                    .w(px(44.))
                    .flex_none()
                    .text_sm()
                    .text_color(muted)
                    .child(if ix == 0 { "Filter" } else { "and" }),
            )
            .child(
                div()
                    .w(px(200.))
                    .child(Select::new(&condition.column).small()),
            )
            .child(div().w(px(130.)).child(Select::new(&condition.op).small()))
            .child(if takes_value {
                div().flex_1().child(Input::new(&condition.value).small())
            } else {
                div().flex_1()
            })
            .when(many, |el| {
                el.child(
                    Button::new(("remove-condition", ix))
                        .ghost()
                        .xsmall()
                        .icon(Icon::new(IconName::X))
                        .tooltip("Remove condition")
                        .on_click(cx.listener(move |this, _, _, cx| this.remove_condition(ix, cx))),
                )
            })
            .when(ix == 0, |el| {
                el.child(
                    Button::new("add-condition")
                        .ghost()
                        .xsmall()
                        .icon(Icon::new(IconName::Plus))
                        .tooltip("Add condition (AND)")
                        .on_click(
                            cx.listener(|this, _, window, cx| this.add_condition(window, cx)),
                        ),
                )
                .when(active > 0, |el| {
                    el.child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().primary)
                            .child(format!("{active} active")),
                    )
                })
                .child(
                    Button::new("apply-filter")
                        .small()
                        .label("Apply")
                        .on_click(cx.listener(|this, _, _, cx| this.apply(cx))),
                )
                .when(active > 0, |el| {
                    el.child(
                        Button::new("clear-filter")
                            .ghost()
                            .small()
                            .label("Clear")
                            .on_click(cx.listener(|this, _, _, cx| this.clear(cx))),
                    )
                })
            })
            .into_any_element()
    }
}

impl Render for FilterBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.names.is_empty() {
            self.names = self
                .rows
                .read(cx)
                .delegate()
                .column_names()
                .iter()
                .map(|n| n.clone().into())
                .collect();
        }
        if !self.names.is_empty() {
            // Conditions applied from elsewhere replace the rows; otherwise keep at least one.
            if let Some(filters) = self.to_show.take() {
                self.conditions = filters
                    .iter()
                    .map(|f| self.make_condition(Some(f), window, cx))
                    .collect();
            }
            if self.conditions.is_empty() {
                let condition = self.make_condition(None, window, cx);
                self.conditions.push(condition);
            }
        }
        let active = self.rows.read(cx).delegate().filters().len();
        let rows: Vec<AnyElement> = self
            .conditions
            .iter()
            .enumerate()
            .map(|(ix, condition)| self.render_condition(ix, condition, active, cx))
            .collect();

        v_flex()
            .gap_1()
            .px_3()
            .py_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .children(rows)
    }
}
