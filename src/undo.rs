//! Bounded undo history: the most recent snapshots, newest on top.

pub struct UndoStack<T> {
    items: Vec<T>,
    limit: usize,
}

impl<T> UndoStack<T> {
    pub fn new(limit: usize) -> Self {
        Self {
            items: Vec::new(),
            limit,
        }
    }

    /// Record a state to return to; past the limit the oldest one is dropped.
    pub fn push(&mut self, item: T) {
        if self.items.len() == self.limit {
            self.items.remove(0);
        }
        self.items.push(item);
    }

    pub fn pop(&mut self) -> Option<T> {
        self.items.pop()
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

/// Undo and redo: each step stores the state to return to.
pub struct History<T> {
    undo: UndoStack<T>,
    redo: UndoStack<T>,
}

impl<T> History<T> {
    pub fn new(limit: usize) -> Self {
        Self {
            undo: UndoStack::new(limit),
            redo: UndoStack::new(limit),
        }
    }

    /// A new change happened from state `before`; redo steps no longer apply.
    pub fn record(&mut self, before: T) {
        self.undo.push(before);
        self.redo.clear();
    }

    /// The state to restore, keeping `current` for redo.
    pub fn undo(&mut self, current: T) -> Option<T> {
        let previous = self.undo.pop()?;
        self.redo.push(current);
        Some(previous)
    }

    /// The state to restore, keeping `current` for undo.
    pub fn redo(&mut self, current: T) -> Option<T> {
        let next = self.redo.pop()?;
        self.undo.push(current);
        Some(next)
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }
}
