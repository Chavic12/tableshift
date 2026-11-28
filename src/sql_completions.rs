use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::component::input::{CompletionProvider, Rope};
use gpui_kit::*;
use lsp_types::{CompletionContext, CompletionItem, CompletionItemKind, CompletionResponse};
use tableshift::completion::{SchemaIndex, SuggestionKind, suggest};

/// Feeds the SQL editor's completion menu from the connection's schema.
pub struct SqlCompletions {
    /// Shared with the workspace, which fills it once the schema has loaded.
    pub index: Rc<RefCell<SchemaIndex>>,
}

impl CompletionProvider for SqlCompletions {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        _trigger: CompletionContext,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Task<anyhow::Result<CompletionResponse>> {
        let sql = text.to_string();
        let items = suggest(&self.index.borrow(), &sql, offset)
            .into_iter()
            .map(|s| CompletionItem {
                label: s.label,
                kind: Some(match s.kind {
                    SuggestionKind::Column => CompletionItemKind::FIELD,
                    SuggestionKind::Table => CompletionItemKind::CLASS,
                    SuggestionKind::Keyword => CompletionItemKind::KEYWORD,
                }),
                detail: Some(s.detail),
                ..Default::default()
            })
            .collect();
        Task::ready(Ok(CompletionResponse::Array(items)))
    }

    /// Typing identifier characters or a `.` (for `alias.column`) opens or refines the menu.
    fn is_completion_trigger(&self, _offset: usize, new_text: &str, _cx: &mut App) -> bool {
        !new_text.is_empty()
            && new_text
                .chars()
                .all(|c| c.is_alphanumeric() || c == '_' || c == '.')
    }
}
