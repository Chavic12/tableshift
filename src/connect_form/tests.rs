use std::cell::RefCell;

use std::rc::Rc;

use gpui_kit::test::{TestEventExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, App, AppContext as _, Entity, TestAppContext, Window};
use tableshift::db::connection::ConnectionSettings;
use tableshift::store::{Environment, SavedConnection};

// Not `super::*`: it would bring GPUI's `test` macro over the built-in one.
use super::{ConnectForm, Connecting, RemoveSaved, StartSaved, key_bindings};
use crate::runtime::db_runtime;

fn saved(name: &str, environment: Option<Environment>) -> SavedConnection {
    SavedConnection {
        id: format!("id-{name}"),
        name: name.into(),
        host: "db.internal".into(),
        port: "5432".into(),
        user: "alice".into(),
        database: name.to_lowercase().replace(' ', "_"),
        environment,
    }
}

struct Launcher {
    form: Entity<ConnectForm>,
    window: AnyWindowHandle,
    /// Names of the saved connections a connect was started for.
    requests: Rc<RefCell<Vec<String>>>,
    /// Ids of the saved connections a delete was requested for.
    deletes: Rc<RefCell<Vec<String>>>,
}

impl Launcher {
    fn ui(&self, cx: &mut TestAppContext, f: impl FnOnce(&mut Window, &mut App)) {
        cx.update_window(self.window, |_, window, cx| f(window, cx))
            .unwrap();
    }

    fn read<R>(&self, cx: &mut TestAppContext, f: impl FnOnce(&ConnectForm, &App) -> R) -> R {
        cx.update(|cx| f(self.form.read(cx), cx))
    }

    fn requests(&self) -> Vec<String> {
        self.requests.borrow().clone()
    }

    fn deletes(&self) -> Vec<String> {
        self.deletes.borrow().clone()
    }

    fn armed(&self, cx: &mut TestAppContext) -> Option<String> {
        self.read(cx, |form, _| form.armed.clone())
    }
}

/// A launcher over `connections` whose connects are recorded; `pending` keeps them
/// running forever, otherwise they fail at once with "server refused the test".
fn open(cx: &mut TestAppContext, connections: Vec<SavedConnection>, pending: bool) -> Launcher {
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.bind_keys(key_bindings());
    });
    let requests = Rc::new(RefCell::new(Vec::new()));
    let log = requests.clone();
    let start: StartSaved = Rc::new(move |saved, _| {
        log.borrow_mut().push(saved.name.clone());
        if pending {
            let task = db_runtime().spawn(std::future::pending());
            Ok((ConnectionSettings::default(), task))
        } else {
            Err("server refused the test".into())
        }
    });
    let deletes = Rc::new(RefCell::new(Vec::new()));
    let removed = deletes.clone();
    let remove: RemoveSaved = Rc::new(move |id, _| {
        removed.borrow_mut().push(id.to_string());
        Ok(())
    });
    let initial = ConnectionSettings {
        host: "prefilled.example".into(),
        port: "6543".into(),
        user: "bob".into(),
        password: String::new(),
        database: "inventory".into(),
    };
    let mut form = None;
    let window = cx.add_window(|window, cx| {
        let view = cx.new(|cx| {
            let mut this = ConnectForm::build(&initial, start, window, cx);
            this.remove = remove;
            this.saved = connections;
            this.form_when_empty();
            this.focus_current(window, cx);
            this
        });
        form = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let launcher = Launcher {
        form: form.unwrap(),
        window: window.into(),
        requests,
        deletes,
    };
    launcher.ui(cx, |window, cx| window.render_frame(cx));
    launcher
}

fn three() -> Vec<SavedConnection> {
    vec![
        saved("Local dev", Some(Environment::Local)),
        saved("Shop · Production", Some(Environment::Production)),
        saved("Shop · Staging", Some(Environment::Staging)),
    ]
}

#[gpui_kit::test]
async fn double_click_connects_that_row_and_shows_the_error_in_place(cx: &mut TestAppContext) {
    let launcher = open(cx, three(), false);
    launcher.ui(cx, |window, cx| {
        window.double_click(("launcher-row", 1usize), cx)
    });
    assert_eq!(launcher.requests(), ["Shop · Production"]);
    let (selected, error) = launcher.read(cx, |form, _| {
        (
            form.selected.clone(),
            form.row_error
                .as_ref()
                .map(|e| (e.id.clone(), e.title.clone(), e.message.clone())),
        )
    });
    assert_eq!(selected.as_deref(), Some("id-Shop · Production"));
    assert_eq!(
        error,
        Some((
            "id-Shop · Production".to_string(),
            "Couldn't connect to Shop · Production".to_string(),
            "server refused the test".to_string()
        ))
    );
    // The launcher stays usable: another row can still be opened.
    launcher.ui(cx, |window, cx| {
        window.double_click(("launcher-row", 0usize), cx)
    });
    assert_eq!(launcher.requests(), ["Shop · Production", "Local dev"]);
}

#[gpui_kit::test]
async fn a_single_click_selects_without_connecting(cx: &mut TestAppContext) {
    let launcher = open(cx, three(), false);
    launcher.ui(cx, |window, cx| window.click(("launcher-row", 2usize), cx));
    assert!(launcher.requests().is_empty());
    let selected = launcher.read(cx, |form, _| form.selected.clone());
    assert_eq!(selected.as_deref(), Some("id-Shop · Staging"));
}

#[gpui_kit::test]
async fn arrows_move_the_selection_and_enter_connects_it(cx: &mut TestAppContext) {
    let launcher = open(cx, three(), false);
    launcher.ui(cx, |window, cx| {
        for key in ["down", "down", "down", "up"] {
            window.press(key, cx);
        }
    });
    let selected = launcher.read(cx, |form, _| form.selected.clone());
    assert_eq!(selected.as_deref(), Some("id-Shop · Production"));
    assert!(launcher.requests().is_empty());
    launcher.ui(cx, |window, cx| window.press("enter", cx));
    assert_eq!(launcher.requests(), ["Shop · Production"]);
}

#[gpui_kit::test]
async fn typing_filters_and_cmd_digit_opens_the_nth_visible_row(cx: &mut TestAppContext) {
    let launcher = open(cx, three(), false);
    launcher.ui(cx, |window, cx| window.input("SHOP", cx));
    let visible: Vec<String> = launcher.read(cx, |form, cx| {
        form.visible(cx)
            .into_iter()
            .map(|ix| form.saved[ix].name.clone())
            .collect()
    });
    // Both are prefix matches; the shorter name comes first.
    assert_eq!(visible, ["Shop · Staging", "Shop · Production"]);
    launcher.ui(cx, |window, cx| window.press("cmd-2", cx));
    assert_eq!(launcher.requests(), ["Shop · Production"]);
    launcher.ui(cx, |window, cx| window.press("cmd-3", cx));
    assert_eq!(launcher.requests(), ["Shop · Production"], "no third row");
}

#[gpui_kit::test]
async fn the_environment_chip_filters_the_list(cx: &mut TestAppContext) {
    let launcher = open(cx, three(), false);
    // Chips: All, Local, Development, Staging, Production, No environment.
    launcher.ui(cx, |window, cx| {
        window.click(("environment-filter", 4usize), cx)
    });
    launcher.ui(cx, |window, cx| window.press("cmd-1", cx));
    assert_eq!(launcher.requests(), ["Shop · Production"]);
}

#[gpui_kit::test]
async fn backspace_asks_before_deleting_and_escape_cancels(cx: &mut TestAppContext) {
    let launcher = open(cx, three(), false);
    launcher.ui(cx, |window, cx| window.press("backspace", cx));
    assert_eq!(launcher.armed(cx).as_deref(), Some("id-Local dev"));
    launcher.ui(cx, |window, cx| window.press("escape", cx));
    let (armed, count) = launcher.read(cx, |form, _| (form.armed.clone(), form.saved.len()));
    assert_eq!(armed, None);
    assert_eq!(count, 3);
    assert!(launcher.deletes().is_empty());
    assert!(launcher.requests().is_empty());

    // With text in the search, ⌫ edits the text instead.
    launcher.ui(cx, |window, cx| {
        window.input("lo", cx);
        window.press("backspace", cx);
    });
    let (armed, query) = launcher.read(cx, |form, cx| (form.armed.clone(), form.query(cx)));
    assert_eq!(armed, None);
    assert_eq!(query, "l");
}

#[gpui_kit::test]
async fn while_connecting_other_connects_are_ignored(cx: &mut TestAppContext) {
    let launcher = open(cx, three(), true);
    launcher.ui(cx, |window, cx| {
        window.double_click(("launcher-row", 2usize), cx)
    });
    launcher.ui(cx, |window, cx| {
        window.double_click(("launcher-row", 0usize), cx);
        window.press("cmd-1", cx);
    });
    assert_eq!(launcher.requests(), ["Shop · Staging"]);
    let connecting = launcher.read(cx, |form, _| form.connecting.clone());
    assert_eq!(
        connecting,
        Some(Connecting::Saved("id-Shop · Staging".into()))
    );
}

#[gpui_kit::test]
async fn cmd_n_opens_the_form_with_the_prefilled_values(cx: &mut TestAppContext) {
    let launcher = open(cx, three(), false);
    launcher.ui(cx, |window, cx| window.press("cmd-n", cx));
    let (title, host, database) = launcher.read(cx, |form, cx| {
        (
            form.form_title(),
            form.host.read(cx).value().to_string(),
            form.database.read(cx).value().to_string(),
        )
    });
    assert_eq!(title, Some("New connection"));
    assert_eq!(host, "prefilled.example");
    assert_eq!(database, "inventory");
    // Esc goes back to the list.
    launcher.ui(cx, |window, cx| window.press("escape", cx));
    assert_eq!(launcher.read(cx, |form, _| form.form_title()), None);
}

#[gpui_kit::test]
async fn without_saved_connections_the_prefilled_form_is_shown(cx: &mut TestAppContext) {
    let launcher = open(cx, Vec::new(), false);
    let (title, host) = launcher.read(cx, |form, cx| {
        (form.form_title(), form.host.read(cx).value().to_string())
    });
    assert_eq!(title, Some("New connection"));
    assert_eq!(host, "prefilled.example");
    // Esc has no list to go back to; ⌘1 has nothing to open.
    launcher.ui(cx, |window, cx| {
        window.press("escape", cx);
        window.press("cmd-1", cx);
    });
    assert_eq!(
        launcher.read(cx, |form, _| form.form_title()),
        Some("New connection")
    );
    assert!(launcher.requests().is_empty());
}

/// Opens the New connection form, types a host into it, then focuses the search.
fn form_open_with_search_focused(cx: &mut TestAppContext) -> Launcher {
    let launcher = open(cx, three(), false);
    launcher.ui(cx, |window, cx| window.press("cmd-n", cx));
    let (host, search) = launcher.read(cx, |form, _| (form.host.clone(), form.search.clone()));
    launcher.ui(cx, |window, cx| {
        host.update(cx, |input, cx| input.set_value("typed.example", window, cx));
        search.update(cx, |input, cx| input.focus(window, cx));
        window.render_frame(cx);
    });
    launcher
}

#[gpui_kit::test]
async fn enter_in_the_search_while_the_form_is_open_keeps_the_form(cx: &mut TestAppContext) {
    let launcher = form_open_with_search_focused(cx);
    launcher.ui(cx, |window, cx| {
        window.press("enter", cx);
        window.press("cmd-1", cx);
    });
    assert!(launcher.requests().is_empty());
    let (title, host, connecting) = launcher.read(cx, |form, cx| {
        (
            form.form_title(),
            form.host.read(cx).value().to_string(),
            form.connecting.clone(),
        )
    });
    assert_eq!(title, Some("New connection"));
    assert_eq!(host, "typed.example");
    assert_eq!(connecting, None);
}

#[gpui_kit::test]
async fn backspace_in_the_search_while_the_form_is_open_arms_no_delete(cx: &mut TestAppContext) {
    let launcher = form_open_with_search_focused(cx);
    launcher.ui(cx, |window, cx| window.press("backspace", cx));
    let (armed, title, count) = launcher.read(cx, |form, _| {
        (form.armed.clone(), form.form_title(), form.saved.len())
    });
    assert_eq!(armed, None);
    assert_eq!(title, Some("New connection"));
    assert_eq!(count, 3);
}

fn selected(launcher: &Launcher, cx: &mut TestAppContext) -> Option<String> {
    launcher.read(cx, |form, _| form.selected.clone())
}

#[gpui_kit::test]
async fn after_a_row_click_the_keyboard_still_drives_the_launcher(cx: &mut TestAppContext) {
    let l = open(cx, three(), false);
    l.ui(cx, |w, cx| w.click(("launcher-row", 1usize), cx));
    l.ui(cx, |w, cx| w.press("down", cx));
    assert_eq!(selected(&l, cx).as_deref(), Some("id-Shop · Staging"));
    l.ui(cx, |w, cx| w.press("enter", cx));
    assert_eq!(l.requests(), ["Shop · Staging"]);
    l.ui(cx, |w, cx| w.press("cmd-1", cx));
    assert_eq!(l.requests(), ["Shop · Staging", "Local dev"]);
}

#[gpui_kit::test]
async fn after_a_chip_click_the_keyboard_still_drives_the_launcher(cx: &mut TestAppContext) {
    let l = open(cx, three(), false);
    l.ui(cx, |w, cx| w.click(("environment-filter", 0usize), cx));
    l.ui(cx, |w, cx| {
        w.press("down", cx);
        w.press("down", cx);
    });
    assert_eq!(selected(&l, cx).as_deref(), Some("id-Shop · Staging"));
}

#[gpui_kit::test]
async fn after_a_button_click_the_keyboard_still_drives_the_launcher(cx: &mut TestAppContext) {
    let l = open(cx, three(), false);
    l.ui(cx, |w, cx| w.click("preview-connect", cx));
    assert_eq!(l.requests(), ["Local dev"]);
    l.ui(cx, |w, cx| w.press("down", cx));
    assert_eq!(selected(&l, cx).as_deref(), Some("id-Shop · Production"));
    l.ui(cx, |w, cx| w.press("enter", cx));
    assert_eq!(l.requests(), ["Local dev", "Shop · Production"]);
}

#[gpui_kit::test]
async fn repeated_backspace_keeps_the_question_open_and_deletes_nothing(cx: &mut TestAppContext) {
    let l = open(cx, three(), false);
    l.ui(cx, |w, cx| {
        for _ in 0..3 {
            w.press("backspace", cx);
        }
    });
    assert_eq!(l.armed(cx).as_deref(), Some("id-Local dev"));
    assert!(l.deletes().is_empty());
    assert_eq!(l.read(cx, |f, _| f.saved.len()), 3);
}

#[gpui_kit::test]
async fn backspace_then_enter_deletes_the_selected_connection(cx: &mut TestAppContext) {
    let l = open(cx, three(), false);
    l.ui(cx, |w, cx| {
        w.press("down", cx);
        w.press("backspace", cx);
        w.press("enter", cx);
    });
    assert_eq!(l.deletes(), ["id-Shop · Production"]);
    assert!(
        l.requests().is_empty(),
        "enter confirms, it does not connect"
    );
    let (armed, names, selected) = l.read(cx, |f, _| {
        let names: Vec<String> = f.saved.iter().map(|s| s.name.clone()).collect();
        (f.armed.clone(), names, f.selected.clone())
    });
    assert_eq!(armed, None);
    assert_eq!(names, ["Local dev", "Shop · Staging"]);
    // The row that takes the deleted one's place becomes selected.
    assert_eq!(selected.as_deref(), Some("id-Shop · Staging"));
}

#[gpui_kit::test]
async fn backspace_then_escape_cancels_the_delete(cx: &mut TestAppContext) {
    let l = open(cx, three(), false);
    l.ui(cx, |w, cx| {
        w.press("backspace", cx);
        w.press("escape", cx);
    });
    assert_eq!(l.armed(cx), None);
    // Enter now connects again instead of confirming.
    l.ui(cx, |w, cx| w.press("enter", cx));
    assert!(l.deletes().is_empty());
    assert_eq!(l.requests(), ["Local dev"]);
}

#[gpui_kit::test]
async fn holding_backspace_to_clear_the_search_arms_no_delete(cx: &mut TestAppContext) {
    let l = open(cx, three(), false);
    l.ui(cx, |w, cx| {
        w.input("lo", cx);
        // One physical press held down: auto-repeat key-downs, no key-up between.
        w.key_down("backspace", false, cx);
        for _ in 0..4 {
            w.key_down("backspace", true, cx);
        }
    });
    let query = l.read(cx, |f, cx| f.query(cx));
    assert_eq!(query, "");
    assert_eq!(l.armed(cx), None, "the held key must not arm a delete");
    // The enter that follows connects; it does not delete.
    l.ui(cx, |w, cx| {
        w.key_up("backspace", cx);
        w.press("enter", cx);
    });
    assert!(l.deletes().is_empty());
    assert_eq!(l.requests(), ["Local dev"]);
    // A fresh press after the release asks again.
    l.ui(cx, |w, cx| w.press("backspace", cx));
    assert_eq!(l.armed(cx).as_deref(), Some("id-Local dev"));
}

#[gpui_kit::test]
async fn a_held_backspace_on_an_empty_search_arms_once_and_never_deletes(cx: &mut TestAppContext) {
    let l = open(cx, three(), false);
    l.ui(cx, |w, cx| {
        w.key_down("backspace", false, cx);
        for _ in 0..4 {
            w.key_down("backspace", true, cx);
        }
    });
    assert_eq!(l.armed(cx).as_deref(), Some("id-Local dev"));
    assert!(l.deletes().is_empty());
}

#[gpui_kit::test]
async fn a_clicked_delete_is_confirmed_by_enter_not_by_backspace(cx: &mut TestAppContext) {
    let l = open(cx, three(), false);
    l.ui(cx, |w, cx| w.click("preview-delete", cx));
    assert_eq!(l.armed(cx).as_deref(), Some("id-Local dev"));
    l.ui(cx, |w, cx| w.press("backspace", cx));
    assert_eq!(l.armed(cx).as_deref(), Some("id-Local dev"));
    assert!(l.deletes().is_empty(), "backspace must not confirm");
    l.ui(cx, |w, cx| w.press("enter", cx));
    assert_eq!(l.deletes(), ["id-Local dev"]);
    assert!(l.requests().is_empty());
}

#[gpui_kit::test]
async fn the_inline_buttons_confirm_or_cancel_the_delete(cx: &mut TestAppContext) {
    let l = open(cx, three(), false);
    l.ui(cx, |w, cx| w.press("backspace", cx));
    l.ui(cx, |w, cx| w.click("cancel-delete", cx));
    assert_eq!(l.armed(cx), None);
    assert!(l.deletes().is_empty());
    l.ui(cx, |w, cx| w.press("backspace", cx));
    l.ui(cx, |w, cx| w.click("confirm-delete", cx));
    assert_eq!(l.deletes(), ["id-Local dev"]);
    assert_eq!(l.armed(cx), None);
}

#[gpui_kit::test]
async fn deleting_another_connection_keeps_the_selection(cx: &mut TestAppContext) {
    let l = open(cx, three(), false);
    l.ui(cx, |w, cx| w.click(("launcher-row", 2usize), cx));
    // A delete asked for a row other than the selected one.
    l.form
        .update(cx, |f, _| f.armed = Some("id-Local dev".into()));
    l.ui(cx, |w, cx| w.press("enter", cx));
    assert_eq!(l.deletes(), ["id-Local dev"]);
    assert_eq!(selected(&l, cx).as_deref(), Some("id-Shop · Staging"));
}

#[gpui_kit::test]
async fn while_connecting_new_and_delete_are_ignored(cx: &mut TestAppContext) {
    let l = open(cx, three(), true);
    l.ui(cx, |w, cx| w.press("enter", cx));
    assert_eq!(l.requests(), ["Local dev"]);
    l.ui(cx, |w, cx| {
        w.press("cmd-n", cx);
        w.press("backspace", cx);
    });
    let (title, armed) = l.read(cx, |f, _| (f.form_title(), f.armed.clone()));
    assert_eq!(title, None);
    assert_eq!(armed, None);
}

#[gpui_kit::test]
async fn the_form_reports_an_invalid_port(cx: &mut TestAppContext) {
    let l = open(cx, three(), false);
    l.ui(cx, |w, cx| w.press("cmd-n", cx));
    let port = l.read(cx, |f, _| f.port.clone());
    l.ui(cx, |w, cx| {
        port.update(cx, |i, cx| i.set_value("99999", w, cx))
    });
    l.ui(cx, |w, cx| w.click("connect", cx));
    let msg = l.read(cx, |f, _| match &f.notice {
        Some(super::Notice::Error(t)) => Some(t.clone()),
        _ => None,
    });
    assert_eq!(
        msg.as_deref(),
        Some("Port must be a number between 1 and 65535")
    );
}

#[test]
fn preview_uri_emphasizes_user_host_and_database() {
    use super::preview::uri_emphasis;
    use tableshift::launcher::connection_target;

    let full = saved("Shop", None);
    let target = connection_target(&full);
    let parts: Vec<&str> = uri_emphasis(&target, &full)
        .into_iter()
        .map(|range| &target[range])
        .collect();
    assert_eq!(parts, ["alice", "db.internal", "shop"]);

    let blank = SavedConnection {
        host: " ".into(),
        port: String::new(),
        user: String::new(),
        database: String::new(),
        ..saved("Blank", None)
    };
    let target = connection_target(&blank);
    let parts: Vec<&str> = uri_emphasis(&target, &blank)
        .into_iter()
        .map(|range| &target[range])
        .collect();
    assert_eq!(parts, ["localhost"]);
}
