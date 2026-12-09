# Changelog

All notable changes to tableshift. The format follows
[Keep a Changelog](https://keepachangelog.com) and versions follow
[Semantic Versioning](https://semver.org).

## [0.3.0] - 2026-12-09

### Added
- Connection launcher on the start screen: search saved connections by name, host,
  database or user, filter by environment, see a live preview, and connect with a
  double-click, Enter or ⌘1–9. Connecting shows in place on the row and errors show
  inline. ⌘N opens the new-connection form; Delete asks first and Enter confirms.
  Production connections are flagged in red.
- "DEFAULT" button to put a new row's cell back to its column default (undoable).
- The Details panel shows DEFAULT for unset fields of a new row.
- CI: formatting, clippy and the full test suite against PostgreSQL on every pull request.

### Fixed
- Saving `char(n)` values kept only the first character; `bit(n)` columns could not be
  saved. Values too long for their column are now errors, never cut.
- One save can delete a row and give its key to another row (deletes run first).
- Rows could go missing when a page loaded while a save deleted rows.
- Filters and sorting on `bit(n)`, `bit(n)[]`, `char(n)`, `json` (also holding
  `\u0000`) and nested domains.
- Deleting a saved connection never leaves its password in the Keychain.
- A cascading delete that removes a row edited in the same save now says so.
- Production confirmations: nested comments, `$` in identifiers (also after non-ASCII
  letters) and Unicode whitespace no longer hide or crash statement detection;
  `COPY … TO STDOUT`, `LISTEN`, `FETCH`, `PREPARE` of a read and similar no longer ask.

## [0.2.0] - 2026-11-28

### Added
- Confirmation before writing on connections tagged Staging or Production: saving
  table changes shows a summary of the rows to update, insert and delete; SQL that
  changes data or schema shows the statement; CSV import shows what it will load.
- Prebuilt binaries for Apple Silicon and Intel, so `brew install` no longer compiles.
- `tableshift --version`.
- README with screenshot, contributing guide and this changelog.

### Fixed
- Statements after an `E'…'` string with an escaped quote (`E'O\'Brien'`) were not
  split correctly, so "run the statement under the cursor" could run more than one.
- EXPLAIN (⌘E) refuses more than one statement, so a `COMMIT` in the selection can no
  longer escape its rollback.

## [0.1.0] - 2026-11-28

First release: browse and edit tables, SQL editor with autocompletion, EXPLAIN,
structure view, CSV import, CSV and JSON export, saved connections with the macOS
Keychain, connection switching and environment colors.

[0.3.0]: https://github.com/Chavic12/tableshift/releases/tag/v0.3.0
[0.2.0]: https://github.com/Chavic12/tableshift/releases/tag/v0.2.0
[0.1.0]: https://github.com/Chavic12/tableshift/releases/tag/v0.1.0
