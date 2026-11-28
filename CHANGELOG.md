# Changelog

All notable changes to tableshift. The format follows
[Keep a Changelog](https://keepachangelog.com) and versions follow
[Semantic Versioning](https://semver.org).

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

[0.2.0]: https://github.com/Chavic12/tableshift/releases/tag/v0.2.0
[0.1.0]: https://github.com/Chavic12/tableshift/releases/tag/v0.1.0
