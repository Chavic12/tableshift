/// Ordered tabs with one active tab. Tabs with a key (e.g. a table) are unique;
/// tabs without one (query tabs) can repeat.
pub struct TabList<K, T> {
    items: Vec<(Option<K>, T)>,
    active: Option<usize>,
}

impl<K: PartialEq, T> Default for TabList<K, T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: PartialEq, T> TabList<K, T> {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            active: None,
        }
    }

    /// Focus the tab with `key` if it is open; otherwise append `make()` and focus it.
    /// Returns the index of the focused tab.
    pub fn open(&mut self, key: Option<K>, make: impl FnOnce() -> T) -> usize {
        let existing = key
            .as_ref()
            .and_then(|key| self.items.iter().position(|(k, _)| k.as_ref() == Some(key)));
        let ix = existing.unwrap_or_else(|| {
            self.items.push((key, make()));
            self.items.len() - 1
        });
        self.active = Some(ix);
        ix
    }

    pub fn activate(&mut self, ix: usize) {
        if ix < self.items.len() {
            self.active = Some(ix);
        }
    }

    /// Remove a tab. Closing the active tab focuses its right neighbour, or the left
    /// one when it was last; closing another tab keeps the same tab active.
    pub fn close(&mut self, ix: usize) -> Option<T> {
        if ix >= self.items.len() {
            return None;
        }
        let (_, tab) = self.items.remove(ix);
        self.active = match self.active {
            _ if self.items.is_empty() => None,
            Some(active) if active > ix => Some(active - 1),
            Some(active) if active == ix => Some(ix.min(self.items.len() - 1)),
            other => other,
        };
        Some(tab)
    }

    pub fn active_index(&self) -> Option<usize> {
        self.active
    }

    pub fn active(&self) -> Option<&T> {
        self.active.and_then(|ix| self.get(ix))
    }

    pub fn active_mut(&mut self) -> Option<&mut T> {
        self.active
            .and_then(|ix| self.items.get_mut(ix))
            .map(|(_, tab)| tab)
    }

    pub fn active_key(&self) -> Option<&K> {
        self.active
            .and_then(|ix| self.items.get(ix))
            .and_then(|(key, _)| key.as_ref())
    }

    pub fn get(&self, ix: usize) -> Option<&T> {
        self.items.get(ix).map(|(_, tab)| tab)
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.items.iter().map(|(_, tab)| tab)
    }
}
