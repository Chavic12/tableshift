//! The start window: a connection launcher (S62). A search field and environment
//! chips over the saved connections, a live preview of the selected one, and the
//! connection form for new or edited connections.
//!
//! Double-click, ↵ or ⌘1–9 connect with the saved connection's Keychain password,
//! the same way the title-bar switcher does; the chosen row shows the progress and
//! any error in place.

use std::rc::Rc;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::*;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use tableshift::db::connection::ConnectionSettings;
use tableshift::db::errors::describe;
use tableshift::launcher::{self, DeletePress, EnvironmentFilter};
use tableshift::store::{Environment, SavedConnection};

use crate::app_store;
use crate::runtime::db_runtime;
mod form;
mod preview;
mod view;

actions!(
    launcher,
    [
        SelectPreviousConnection,
        SelectNextConnection,
        ConnectSelected,
        NewConnection,
        DeleteSelected,
        DismissLauncher,
        QuickConnect1,
        QuickConnect2,
        QuickConnect3,
        QuickConnect4,
        QuickConnect5,
        QuickConnect6,
        QuickConnect7,
        QuickConnect8,
        QuickConnect9,
    ]
);

/// Key context of the whole launcher.
const CONTEXT: &str = "ConnectionLauncher";

/// The launcher's keys. The search field keeps focus, so its keys are bound on it;
/// they are added after gpui-kit's own Input keys and therefore win over them.
pub fn key_bindings() -> Vec<KeyBinding> {
    let search = Some("LauncherSearch > Input");
    vec![
        KeyBinding::new("up", SelectPreviousConnection, search),
        KeyBinding::new("down", SelectNextConnection, search),
        KeyBinding::new("enter", ConnectSelected, search),
        // Only on an empty search; otherwise it edits the text (see `delete_selected`).
        // It only asks: ↵ confirms (see `connect_selected`).
        KeyBinding::new("backspace", DeleteSelected, search),
        KeyBinding::new("escape", DismissLauncher, search),
        KeyBinding::new("escape", DismissLauncher, Some("LauncherForm > Input")),
        KeyBinding::new("cmd-n", NewConnection, Some(CONTEXT)),
        KeyBinding::new("cmd-1", QuickConnect1, Some(CONTEXT)),
        KeyBinding::new("cmd-2", QuickConnect2, Some(CONTEXT)),
        KeyBinding::new("cmd-3", QuickConnect3, Some(CONTEXT)),
        KeyBinding::new("cmd-4", QuickConnect4, Some(CONTEXT)),
        KeyBinding::new("cmd-5", QuickConnect5, Some(CONTEXT)),
        KeyBinding::new("cmd-6", QuickConnect6, Some(CONTEXT)),
        KeyBinding::new("cmd-7", QuickConnect7, Some(CONTEXT)),
        KeyBinding::new("cmd-8", QuickConnect8, Some(CONTEXT)),
        KeyBinding::new("cmd-9", QuickConnect9, Some(CONTEXT)),
    ]
}

/// Emitted once a working pool is open.
pub struct Connected {
    pub pool: PgPool,
    pub settings: ConnectionSettings,
}

/// A pool being opened on the database runtime.
pub type ConnectTask = tokio::task::JoinHandle<Result<PgPool, sqlx::Error>>;

/// Starts connecting to a saved connection (the app uses [`start_saved`]).
type StartSaved =
    Rc<dyn Fn(&SavedConnection, &App) -> Result<(ConnectionSettings, ConnectTask), String>>;

/// Removes a saved connection by id (the app uses [`remove_saved`]).
type RemoveSaved = Rc<dyn Fn(&str, &App) -> Result<(), String>>;

/// Remove a saved connection: its Keychain password first, then the entry (S48).
fn remove_saved(id: &str, cx: &App) -> Result<(), String> {
    let store = app_store::get(cx).ok_or_else(|| "No config directory".to_string())?;
    store.delete_connection(id)
}

/// Start opening `saved` with its password from the Keychain. Shared by the launcher
/// and the title-bar switcher.
pub fn start_saved(
    saved: &SavedConnection,
    cx: &App,
) -> Result<(ConnectionSettings, ConnectTask), String> {
    let store = app_store::get(cx).ok_or_else(|| "No config directory".to_string())?;
    let settings = store.settings_for(saved)?;
    let task = spawn_connect(&settings)?;
    Ok((settings, task))
}

/// A finished connect task as a pool or PostgreSQL's message.
pub fn outcome(
    result: Result<Result<PgPool, sqlx::Error>, tokio::task::JoinError>,
) -> Result<PgPool, String> {
    match result {
        Ok(Ok(pool)) => Ok(pool),
        Ok(Err(err)) => Err(describe(&err)),
        Err(err) => Err(format!("database task failed: {err}")),
    }
}

/// Status line under the form fields.
enum Notice {
    Info(String),
    Error(String),
}

/// What the right-hand pane shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Pane {
    /// Details of the selected saved connection.
    Preview,
    /// The connection form (new connection, or editing a saved one).
    Form,
}

/// The connect in flight; others are ignored until it ends.
#[derive(Clone, PartialEq, Eq, Debug)]
enum Connecting {
    Saved(String),
    Form,
}

/// A failed connect or delete, shown on its row and in its preview.
struct RowError {
    id: String,
    title: String,
    message: String,
}

pub struct ConnectForm {
    search: Entity<InputState>,
    filter: EnvironmentFilter,
    name: Entity<InputState>,
    host: Entity<InputState>,
    port: Entity<InputState>,
    user: Entity<InputState>,
    password: Entity<InputState>,
    database: Entity<InputState>,
    /// Form values for a new connection (`DATABASE_URL` or the local default).
    initial: ConnectionSettings,
    saved: Vec<SavedConnection>,
    /// The selected saved connection, by id, so it survives filtering.
    selected: Option<String>,
    /// The saved connection the form was opened to edit.
    editing: Option<String>,
    /// Environment tag to save with the connection.
    environment: Option<Environment>,
    pane: Pane,
    connecting: Option<Connecting>,
    /// Form messages (save confirmation, form connect errors).
    notice: Option<Notice>,
    row_error: Option<RowError>,
    /// The config could not be read: shown instead of the list being silently empty.
    load_error: Option<String>,
    /// A connection whose delete was asked; ↵ or the inline Delete button confirms.
    armed: Option<String>,
    /// ⌫ went down and has not been released yet: further ⌫ actions are key repeat
    /// (GPUI does not tell actions whether their keystroke is held).
    backspace_down: bool,
    list_scroll: ScrollHandle,
    start: StartSaved,
    remove: RemoveSaved,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Connected> for ConnectForm {}

impl ConnectForm {
    pub fn new(settings: &ConnectionSettings, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self::build(settings, Rc::new(start_saved), window, cx);
        this.reload_saved(cx);
        this.form_when_empty();
        this.focus_current(window, cx);
        this
    }

    fn build(
        settings: &ConnectionSettings,
        start: StartSaved,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut field = |placeholder: &str, value: &str, masked: bool| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder.to_string())
                    .default_value(value.to_string())
                    .masked(masked)
            })
        };
        let search = field("Connect to…  name, host, database or user", "", false);
        let name = field("Name, e.g. Local shop", "", false);
        let host = field("localhost", &settings.host, false);
        let port = field("5432", &settings.port, false);
        let user = field("user", &settings.user, false);
        let password = field("password", &settings.password, true);
        let database = field("database", &settings.database, false);

        // Enter in any connection field submits the form.
        let mut subscriptions: Vec<Subscription> = [&host, &port, &user, &password, &database]
            .into_iter()
            .map(|input| {
                cx.subscribe_in(input, window, |this, _, event, _, cx| {
                    if let InputEvent::PressEnter { .. } = event {
                        this.connect(cx);
                    }
                })
            })
            .collect();
        // Typing filters the list; the selection is kept when still visible.
        subscriptions.push(cx.subscribe(&search, |this, _, event: &InputEvent, cx| {
            if let InputEvent::Change = event {
                this.armed = None;
                this.pane = Pane::Preview;
                this.scroll_to_selection(cx);
                cx.notify();
            }
        }));

        Self {
            search,
            filter: EnvironmentFilter::All,
            name,
            host,
            port,
            user,
            password,
            database,
            initial: settings.clone(),
            saved: Vec::new(),
            selected: None,
            editing: None,
            environment: None,
            pane: Pane::Preview,
            connecting: None,
            notice: None,
            row_error: None,
            load_error: None,
            armed: None,
            backspace_down: false,
            list_scroll: ScrollHandle::new(),
            start,
            remove: Rc::new(remove_saved),
            _subscriptions: subscriptions,
        }
    }

    fn reload_saved(&mut self, cx: &mut Context<Self>) {
        let Some(store) = app_store::get(cx) else {
            self.load_error = Some("No config directory: connections cannot be saved".into());
            return;
        };
        match store.config() {
            Ok(config) => {
                self.saved = config.connections;
                self.load_error = None;
            }
            Err(err) => self.load_error = Some(err),
        }
    }

    /// With no saved connections there is nothing to preview: the form is shown
    /// (with the `DATABASE_URL` prefill) next to the empty list's invitation.
    fn form_when_empty(&mut self) {
        if self.saved.is_empty() {
            self.pane = Pane::Form;
        }
    }

    /// Environment of what the launcher shows, for the title-bar stripe.
    pub fn accent_environment(&self, cx: &App) -> Option<Environment> {
        match self.pane {
            Pane::Form => None,
            Pane::Preview => self.selected_connection(cx)?.environment,
        }
    }

    /// The form's title while it is open instead of the preview.
    pub fn form_title(&self) -> Option<&'static str> {
        (self.pane == Pane::Form).then_some(if self.editing.is_some() {
            "Edit connection"
        } else {
            "New connection"
        })
    }

    fn query(&self, cx: &App) -> String {
        self.search.read(cx).value().to_string()
    }

    /// Indexes into `saved` of the rows the list shows, in order.
    fn visible(&self, cx: &App) -> Vec<usize> {
        launcher::visible_connections(&self.saved, &self.query(cx), self.filter)
    }

    /// Position of the selected row in the visible list (the first row when the
    /// selection is hidden).
    fn selected_position(&self, visible: &[usize]) -> Option<usize> {
        launcher::selected_position(&self.saved, visible, self.selected.as_deref())
    }

    fn selected_connection(&self, cx: &App) -> Option<&SavedConnection> {
        let visible = self.visible(cx);
        let position = self.selected_position(&visible)?;
        self.saved.get(visible[position])
    }

    fn connection(&self, id: &str) -> Option<SavedConnection> {
        self.saved.iter().find(|saved| saved.id == id).cloned()
    }

    fn scroll_to_selection(&self, cx: &App) {
        let visible = self.visible(cx);
        if let Some(position) = self.selected_position(&visible) {
            self.list_scroll.scroll_to_item(position);
        }
    }

    /// Keyboard focus goes to the search field, or to the form's first field.
    fn focus_current(&self, window: &mut Window, cx: &mut Context<Self>) {
        let target = match self.pane {
            Pane::Preview => &self.search,
            Pane::Form => &self.host,
        };
        target.update(cx, |input, cx| input.focus(window, cx));
    }

    fn select(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected.as_deref() != Some(id.as_str()) {
            self.armed = None;
            // A finished error belongs to its row; moving away dismisses it.
            if self.row_error.as_ref().is_some_and(|error| error.id != id) {
                self.row_error = None;
            }
        }
        self.selected = Some(id);
        self.pane = Pane::Preview;
        self.focus_current(window, cx);
        cx.notify();
    }

    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let visible = self.visible(cx);
        let current = self.selected_position(&visible);
        let Some(position) = launcher::move_selection(current, delta, visible.len()) else {
            return;
        };
        let id = self.saved[visible[position]].id.clone();
        if self.selected.as_deref() != Some(id.as_str()) {
            self.armed = None;
            if self.row_error.as_ref().is_some_and(|error| error.id != id) {
                self.row_error = None;
            }
        }
        self.selected = Some(id);
        self.pane = Pane::Preview;
        self.list_scroll.scroll_to_item(position);
        cx.notify();
    }

    /// Connect to a saved connection (double-click, ↵, ⌘1–9, the Connect button).
    fn connect_saved(&mut self, id: String, cx: &mut Context<Self>) {
        if self.connecting.is_some() {
            return;
        }
        let Some(saved) = self.connection(&id) else {
            return;
        };
        self.armed = None;
        self.selected = Some(id.clone());
        self.pane = Pane::Preview;
        self.row_error = None;
        let connect_error = {
            let (id, title) = (id.clone(), format!("Couldn't connect to {}", saved.name));
            move |message: String| RowError {
                id: id.clone(),
                title: title.clone(),
                message,
            }
        };
        let (settings, task) = match (self.start)(&saved, cx) {
            Ok(started) => started,
            Err(err) => {
                self.row_error = Some(connect_error(err));
                cx.notify();
                return;
            }
        };
        self.connecting = Some(Connecting::Saved(id.clone()));
        cx.notify();

        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let result = outcome(task.await);
            this.update(cx, |this, cx| {
                this.connecting = None;
                match result {
                    Ok(pool) => cx.emit(Connected { pool, settings }),
                    Err(err) => this.row_error = Some(connect_error(err)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// ↵ in the search field: confirms an asked delete, otherwise connects. Ignored
    /// while the form is open, so its values are kept.
    fn connect_selected(&mut self, cx: &mut Context<Self>) {
        if self.pane == Pane::Form {
            return;
        }
        if self.armed.is_some() {
            self.confirm_delete(cx);
            return;
        }
        if let Some(id) = self.selected_connection(cx).map(|saved| saved.id.clone()) {
            self.connect_saved(id, cx);
        }
    }

    fn quick_connect(&mut self, n: usize, cx: &mut Context<Self>) {
        if self.pane == Pane::Form {
            return;
        }
        let visible = self.visible(cx);
        if let Some(ix) = launcher::quick_connect(&visible, n) {
            let id = self.saved[ix].id.clone();
            self.connect_saved(id, cx);
        }
    }

    /// The preview's Delete button: the first click asks, the second deletes.
    fn press_delete(&mut self, id: String, cx: &mut Context<Self>) {
        if self.connecting == Some(Connecting::Saved(id.clone())) {
            return;
        }
        match launcher::delete_press(self.armed.as_deref(), &id) {
            DeletePress::Arm => self.armed = Some(id),
            DeletePress::Confirm => self.delete(id, cx),
        }
        cx.notify();
    }

    /// ↵ or the inline Delete button: deletes the connection whose delete was asked.
    fn confirm_delete(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.armed.clone() else {
            return;
        };
        if self.connecting == Some(Connecting::Saved(id.clone())) {
            return;
        }
        self.delete(id, cx);
    }

    /// ⌫ in the search field: deletes text while there is some (or while the form is
    /// open), otherwise asks to delete the selected row. It never confirms, and a
    /// held ⌫ (key repeat, e.g. after clearing the search) does not ask.
    fn delete_selected(&mut self, cx: &mut Context<Self>) {
        let repeat = std::mem::replace(&mut self.backspace_down, true);
        if self.pane == Pane::Form || !self.query(cx).is_empty() {
            cx.propagate();
            return;
        }
        if repeat {
            return;
        }
        let Some(id) = self.selected_connection(cx).map(|saved| saved.id.clone()) else {
            return;
        };
        if self.connecting == Some(Connecting::Saved(id.clone())) {
            return;
        }
        self.armed = Some(id);
        cx.notify();
    }

    /// A key-up: a released ⌫ lets the next one ask again.
    fn key_released(&mut self, key: &str) {
        if key == "backspace" {
            self.backspace_down = false;
        }
    }

    /// Keychain first, then the entry (S48); a failure keeps the entry and says why.
    fn delete(&mut self, id: String, cx: &mut Context<Self>) {
        self.armed = None;
        let visible = self.visible(cx);
        let position = visible.iter().position(|&ix| self.saved[ix].id == id);
        let name = self
            .connection(&id)
            .map(|saved| saved.name)
            .unwrap_or_default();
        let removed = (self.remove)(&id, cx);
        if let Err(err) = &removed {
            self.row_error = Some(RowError {
                id: id.clone(),
                title: format!("Couldn't delete {name}"),
                message: err.clone(),
            });
        }
        if self.editing.as_deref() == Some(id.as_str()) {
            self.editing = None;
        }
        self.reload_saved(cx);
        if removed.is_ok() {
            // Also when the config could not be re-read: the entry is gone.
            self.saved.retain(|saved| saved.id != id);
        }
        // When the deleted row was selected, the row taking its place becomes selected.
        if self.selected.as_deref() == Some(id.as_str()) && self.connection(&id).is_none() {
            let visible = self.visible(cx);
            self.selected = position
                .and_then(|position| visible.get(position.min(visible.len().saturating_sub(1))))
                .map(|&ix| self.saved[ix].id.clone());
        }
        self.form_when_empty();
        cx.notify();
    }

    /// Esc: closes the delete question, then the form, then clears the search and filter.
    fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.armed.take().is_some() {
            cx.notify();
            return;
        }
        if self.pane == Pane::Form {
            if !self.saved.is_empty() {
                self.back_to_list(window, cx);
            } else {
                cx.propagate();
            }
            return;
        }
        if !self.query(cx).is_empty() || self.filter != EnvironmentFilter::All {
            self.clear_search(window, cx);
            return;
        }
        cx.propagate();
    }

    fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.filter = EnvironmentFilter::All;
        self.search
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.focus_current(window, cx);
        cx.notify();
    }

    fn back_to_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pane = Pane::Preview;
        self.notice = None;
        self.focus_current(window, cx);
        cx.notify();
    }
}

/// Open a pool eagerly, so a wrong host or password is reported at once rather than
/// on the first query. Fails before connecting when the settings are invalid.
pub fn spawn_connect(settings: &ConnectionSettings) -> Result<ConnectTask, String> {
    let options = settings.connect_options()?;
    Ok(db_runtime().spawn(async move {
        PgPoolOptions::new()
            .max_connections(4)
            .connect_with(options)
            .await
    }))
}

#[cfg(test)]
mod tests;
