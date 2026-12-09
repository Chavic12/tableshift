# tableshift

A fast, minimal PostgreSQL client for macOS, written in Rust with [GPUI](https://www.gpui.rs).

[![Latest release](https://img.shields.io/github/v/release/Chavic12/tableshift?sort=semver)](https://github.com/Chavic12/tableshift/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Homebrew](https://img.shields.io/badge/homebrew-chavic12%2Ftap-orange.svg)](https://github.com/Chavic12/homebrew-tap)
![Platform](https://img.shields.io/badge/platform-macOS-lightgrey.svg)

Native rendering, keyboard first, and careful with your data: edits are staged, reviewed and
saved in one transaction, and production connections are hard to mistake.

![tableshift in action: searching saved connections, selecting a production connection, connecting to a local database, browsing a table with the Details panel and running a query](docs/demo.gif)

## Contents

- [Screenshots](#screenshots)
- [Features](#features)
- [Install](#install)
- [Releases](#releases)
- [Keyboard shortcuts](#keyboard-shortcuts)
- [Where data is kept](#where-data-is-kept)
- [Build from source](#build-from-source)
- [Project layout](#project-layout)
- [Contributing](#contributing)
- [License](#license)

## Screenshots

**Connection launcher**: search and filter saved connections; production is flagged in red.

![The connection launcher with six saved connections grouped by environment; Shop · Production is selected and its preview shows a red production warning](docs/launcher.png)

**Browse a table**: a virtualized grid with the Details panel for the selected row.

![The products table open in a tab, with row 8 selected and the Details panel showing each field, its type and a JSON inspector](docs/table.png)

**Run SQL**: the editor runs the statement under the cursor and shows the results below.

![A query tab with a JOIN of stock, products and warehouses ordered by quantity, and its 320 result rows in the grid](docs/sql.png)

**Structure**: columns, indexes and foreign keys, all linked.

![The Structure view of the stock table: four columns with primary key and references, the primary key index and two foreign keys](docs/structure.png)

## Features

**Connections**
- A connection launcher to start: search saved connections by name, host, database or user,
  filter by environment, preview the selected one, then double-click, ↵ or ⌘1–9 to connect.
  ⌘N opens the connection form.
- Saved connections; passwords stay in the macOS Keychain.
- Switch connections from the title bar without disconnecting.
- A color per environment (local, development, staging, production), so production is hard to mistake.
- On Staging and Production, writes ask first: saving table changes shows the rows to update,
  insert and delete; SQL that changes data or schema shows the statement; CSV import shows what it will load.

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

**Looks**
- Light and dark themes; follows the macOS appearance until you pick one.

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

Or download the binary yourself from the
[latest release](https://github.com/Chavic12/tableshift/releases/latest): pick
`tableshift-<version>-aarch64-apple-darwin.tar.gz` (Apple Silicon) or
`tableshift-<version>-x86_64-apple-darwin.tar.gz` (Intel), check it against its `.sha256` file,
unpack it and put `tableshift` somewhere on your `PATH`.

## Releases

The current version is **0.3.0**, which added the connection launcher. Every release lists its
changes in [CHANGELOG.md](CHANGELOG.md), and its binaries are on the
[Releases page](https://github.com/Chavic12/tableshift/releases). Check your version with
`tableshift --version`.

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
| `src/connect_form/` | The start screen: connection launcher, connection form and saved connections |
| `tests/` | Integration tests, one file per feature |
| `docs/` | The screenshots and demo used in this README |

## Contributing

Contributions are welcome: bug reports, ideas and pull requests. Read
[CONTRIBUTING.md](CONTRIBUTING.md) for how to set up, the testing rules and how to send a change.

Found a security problem? Please report it privately through
[GitHub security advisories](https://github.com/Chavic12/tableshift/security/advisories/new)
instead of opening a public issue.

## License

[MIT](LICENSE) © Chavic12
