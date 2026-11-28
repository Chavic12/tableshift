//! Undo history for unsaved grid changes.

use tableshift::undo::UndoStack;

#[test]
fn undo_returns_the_most_recent_state_first() {
    let mut stack = UndoStack::new(10);
    stack.push("a");
    stack.push("b");
    assert_eq!(stack.pop(), Some("b"));
    assert_eq!(stack.pop(), Some("a"));
    assert_eq!(stack.pop(), None);
}

#[test]
fn oldest_steps_are_dropped_past_the_limit() {
    let mut stack = UndoStack::new(3);
    for step in 1..=5 {
        stack.push(step);
    }
    assert_eq!(stack.len(), 3);
    assert_eq!(
        (stack.pop(), stack.pop(), stack.pop(), stack.pop()),
        (Some(5), Some(4), Some(3), None)
    );
}

#[test]
fn clear_forgets_everything() {
    let mut stack = UndoStack::new(3);
    stack.push(1);
    stack.clear();
    assert!(stack.is_empty());
    assert_eq!(stack.pop(), None);
}

mod history {
    use tableshift::undo::History;

    #[test]
    fn undo_then_redo_walks_back_and_forth() {
        let mut history = History::new(10);
        // State goes 0 → 1 → 2; each change records the state before it.
        history.record(0);
        history.record(1);
        let current = 2;
        let back = history.undo(current).unwrap();
        assert_eq!(back, 1);
        let back = history.undo(back).unwrap();
        assert_eq!(back, 0);
        assert_eq!(history.undo(back), None);
        let forward = history.redo(back).unwrap();
        assert_eq!(forward, 1);
        assert_eq!(history.redo(forward), Some(2));
        assert_eq!(history.redo(2), None);
    }

    #[test]
    fn a_new_change_drops_the_redo_steps() {
        let mut history = History::new(10);
        history.record(0);
        let back = history.undo(1).unwrap();
        assert!(history.can_redo());
        history.record(back);
        assert!(!history.can_redo());
        assert!(history.can_undo());
    }

    #[test]
    fn clear_forgets_both_directions() {
        let mut history = History::new(10);
        history.record(0);
        history.undo(1);
        history.clear();
        assert!(!history.can_undo() && !history.can_redo());
    }
}
