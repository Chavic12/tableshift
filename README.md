# tableshift

[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Homebrew](https://img.shields.io/badge/homebrew-chavic12%2Ftap-orange.svg)](https://github.com/Chavic12/homebrew-tap)
![Platform](https://img.shields.io/badge/platform-macOS-lightgrey.svg)

A fast, minimal PostgreSQL client for macOS, written in Rust with [GPUI](https://www.gpui.rs).
Native rendering, keyboard first, and careful with your data: edits are staged, reviewed and
saved in one transaction.

![tableshift showing the stock table of a local database, with the details panel open](docs/screenshot.png)

## Contents

- [Features](#features)
- [Install](#install)
- [Keyboard shortcuts](#keyboard-shortcuts)
- [Where data is kept](#where-data-is-kept)
- [Build from source](#build-from-source)
- [Project layout](#project-layout)
- [Contributing](#contributing)
- [License](#license)

## Features

**Browse and edit**
- Virtualized grid that loads rows page by page, with sort, filters and column visibility.
- Inline cell editing, new rows, deletions, Set NULL / back to DEFAULT, undo / redo, all saved in one transaction.
- Select several rows (⌘-click, ⇧-click, ⇧↑/⇧↓) to delete, copy or export them together.
- Details panel with every field of the selected row, a JSON inspector, and foreign keys you can follow.

**Query**
- SQL editor with schema-aware autocompletion.
- Run the statement under the cursor (⌘↵) or all of them (⌘⇧↵), format (⌘I), cancel (⌘.).
- Query history and saved queries per connection.
- EXPLAIN (⌘E): the plan with time per step and misestimated rows flagged; changes are rolled back.

**Understand the schema**
- Structure view: columns, indexes, foreign keys and the tables that reference this one, all linked.
- ⌘P opens any table by name.

**Move data**
- CSV import with a column mapping preview, in one transaction: a bad row imports nothing and the error names the file line.
- Export tables, selections or query results as CSV or typed JSON.

**Connections**
- A connection launcher to start: search saved connections by name, host, database or user, filter by environment, preview the selected one, then double-click, ↵ or ⌘1–9 to connect. ⌘N opens the connection form.
- Saved connections; passwords stay in the macOS Keychain.
- Switch connections from the title bar without disconnecting.
- A color per environment (local, development, staging, production), so production is hard to mistake.

## Install

With [Homebrew](https://brew.sh):

```sh
brew install chavic12/tap/tableshift
```

Homebrew downloads a prebuilt binary for Apple Silicon or Intel. Then run:

```sh
tableshift
```

To update later: `brew upgrade tableshift`.

## Keyboard shortcuts

Press **⌘/** in the app to see all of them. The most used:

| Keys | Action |
|---|---|
| ↵ / double-click, ⌘1–9 | Start screen: connect to the selected / Nth connection |
| ⌘N | Start screen: new connection |
| ⌫, then ↵ | Start screen: delete the selected connection and its Keychain password (esc cancels) |
| ⌘P | Open a table by name |
| ⌘T / ⌘W | New query tab / close tab |
| ⌘↵ / ⌘⇧↵ | Run the statement under the cursor / run all |
| ⌘E | Explain the statement |
| ⌘S | Save table changes, or save the query |
| ⌘Z / ⌘⇧Z | Undo / redo an unsaved change |
| ⌫ | Mark the selected rows for deletion |
| ⌘C / ⌘⇧C | Copy the selected rows / copy them as INSERT |

## Where data is kept

| What | Where |
|---|---|
| Saved connections (never passwords) | `~/Library/Application Support/tableshift/config.json` |
| Passwords | macOS Keychain, service `tableshift` |
| Query history and saved queries | Next to the config, readable only by you (0600) |

Nothing is sent anywhere except to the databases you connect to.

## Build from source

Requirements: macOS, Rust (stable) and the Xcode Command Line Tools.

```sh
git clone https://github.com/Chavic12/tableshift.git
cd tableshift
cargo run --release
```

Tests that touch a database use `DATABASE_URL` (default `postgres://localhost/postgres`). They run
inside transactions that are rolled back, so they leave nothing behind:

```sh
cargo test
```

## Project layout

The code is split so that everything that can be tested without a window lives in the library.

| Path | What it holds |
|---|---|
| `src/lib.rs` and its modules | Pure logic, no UI: SQL splitting and formatting, autocompletion, CSV import, CSV and JSON export, EXPLAIN parsing, row selection, table and connection search, undo history, saved state |
| `src/db/` | PostgreSQL access: reading pages, applying edits, structure, COPY import, exports |
| `src/main.rs` | The app window, title bar, sidebar, tabs and the shortcuts sheet |
| `src/tab_view.rs`, `src/rows_table.rs` | A tab: SQL editor, grid, toolbar, structure view, import panel |
| `src/connect_form.rs` | The start screen: connection launcher, connection form and saved connections |
| `tests/` | Integration tests, one file per feature |

## Contributing

Contributions are welcome: bug reports, ideas and pull requests. Read
[CONTRIBUTING.md](CONTRIBUTING.md) for how to set up, the testing rules and how to send a change.

Found a security problem? Please report it privately through
[GitHub security advisories](https://github.com/Chavic12/tableshift/security/advisories/new)
instead of opening a public issue.

## License

[MIT](LICENSE) © Chavic12
