//! Turning the filter bar's inputs into a filter.

use tableshift::db::{Filter, FilterOp};

#[test]
fn empty_value_means_no_filter_for_value_operators() {
    for op in [
        FilterOp::Equals,
        FilterOp::NotEquals,
        FilterOp::Contains,
        FilterOp::GreaterThan,
        FilterOp::LessThan,
    ] {
        assert_eq!(Filter::from_input("id", op, ""), None, "{op:?}");
        assert_eq!(Filter::from_input("id", op, "   "), None, "{op:?}");
    }
}

#[test]
fn null_operators_ignore_the_value() {
    assert_eq!(
        Filter::from_input("name", FilterOp::IsNull, ""),
        Some(Filter {
            column: "name".into(),
            op: FilterOp::IsNull,
            value: String::new()
        })
    );
}

#[test]
fn value_is_kept_exactly_as_typed() {
    assert_eq!(
        Filter::from_input("name", FilterOp::Contains, " a b "),
        Some(Filter {
            column: "name".into(),
            op: FilterOp::Contains,
            value: " a b ".into()
        })
    );
}
