use std::rc::Rc;

use gpui_kit::*;
use tableshift::store::{ConfigFile, KeychainSecrets, Store};

pub type AppStore = Store<KeychainSecrets>;

/// The app-wide store, reachable from any view. `None` when the OS has no config directory.
struct GlobalStore(Option<Rc<AppStore>>);

impl Global for GlobalStore {}

pub fn init(cx: &mut App) {
    let store =
        ConfigFile::default_location().map(|file| Rc::new(Store::new(file, KeychainSecrets)));
    cx.set_global(GlobalStore(store));
}

pub fn get(cx: &App) -> Option<Rc<AppStore>> {
    cx.try_global::<GlobalStore>()
        .and_then(|global| global.0.clone())
}

/// The query history file, reachable from any view. `None` when the OS has no config directory.
struct GlobalHistory(Option<Rc<tableshift::history::HistoryFile>>);

impl Global for GlobalHistory {}

pub fn init_history(cx: &mut App) {
    cx.set_global(GlobalHistory(
        tableshift::history::HistoryFile::default_location().map(Rc::new),
    ));
}

pub fn history(cx: &App) -> Option<Rc<tableshift::history::HistoryFile>> {
    cx.try_global::<GlobalHistory>()
        .and_then(|global| global.0.clone())
}

/// Saved queries, reachable from any view. `None` when the OS has no config directory.
struct GlobalQueries(Option<Rc<tableshift::saved_queries::SavedQueriesFile>>);

impl Global for GlobalQueries {}

pub fn init_queries(cx: &mut App) {
    cx.set_global(GlobalQueries(
        tableshift::saved_queries::SavedQueriesFile::default_location().map(Rc::new),
    ));
}

pub fn queries(cx: &App) -> Option<Rc<tableshift::saved_queries::SavedQueriesFile>> {
    cx.try_global::<GlobalQueries>()
        .and_then(|global| global.0.clone())
}
