# tableshift

A fast, minimal PostgreSQL client for macOS, written in Rust with [GPUI](https://www.gpui.rs).

## Features

- **Browse and edit tables**: virtualized grid, sort and filter, inline cell editing, add and delete rows, undo / redo, all saved in one transaction.
- **SQL editor**: autocompletion, run the statement under the cursor (⌘↵) or all of them (⌘⇧↵), format (⌘I), cancel (⌘.), query history and saved queries.
- **EXPLAIN** (⌘E): the plan with time per step and misestimated rows flagged; changes are rolled back.
- **Structure view**: columns, indexes, foreign keys and the tables that reference this one, linked.
- **Import and export**: CSV import with preview in one transaction; export tables, selections or results as CSV or typed JSON.
- **Connections**: saved connections with passwords in the macOS Keychain, switching from the title bar, and a color per environment (local, development, staging, production).
- **Keyboard first**: ⌘P opens a table by name, ⌘/ lists every shortcut.

## Install

```sh
brew install chavic12/tap/tableshift
```

Homebrew builds it from source; the first install takes a few minutes. Then run:

```sh
tableshift
```

## Build from source

Requires Rust (stable) and the Xcode Command Line Tools.

```sh
cargo build --release
./target/release/tableshift
```

Tests that touch the database use `DATABASE_URL` (default `postgres://localhost/postgres`) and roll back everything they create:

```sh
cargo test
```

## Where data is kept

- Saved connections (never passwords): `~/Library/Application Support/tableshift/config.json`
- Passwords: macOS Keychain, service `tableshift`
- Query history and saved queries: next to the config, readable only by you

## License

[MIT](LICENSE)
