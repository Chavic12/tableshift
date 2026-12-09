# Contributing to tableshift

Thanks for helping. This guide covers how to report a problem, how to set up the project, and what a
pull request needs to be merged.

## Reporting a bug or asking for a feature

Open an [issue](https://github.com/Chavic12/tableshift/issues) and include:

- What you did, what you expected, and what happened instead.
- Your macOS version, PostgreSQL version, and `tableshift --version`.
- For a visual problem, a screenshot.

Never paste passwords, connection strings with credentials, or private data. Security problems go
through a private [security advisory](https://github.com/Chavic12/tableshift/security/advisories/new).

## Setting up

You need macOS, Rust (stable, via [rustup](https://rustup.rs)), the Xcode Command Line Tools, and a
local PostgreSQL for the tests (for example `brew install postgresql@17`).

```sh
git clone https://github.com/Chavic12/tableshift.git
cd tableshift
cargo test             # unit and database tests
cargo run --release    # the app
```

Database tests read `DATABASE_URL` (default `postgres://localhost/postgres`). Each one creates its
tables inside a transaction and rolls it back, so your database is left untouched.

## How changes are made

1. **Start from an issue** for anything beyond a small fix, so the approach can be agreed first.
2. **Write the test first.** Add a failing test for the behavior, then make it pass. Put pure logic
   in the library (`src/lib.rs` modules) where it can be tested without a window; keep UI code thin.
3. **Test through the public interface**, and check every visible effect: the output, the error
   message, and what ends up in the database.
4. **Keep the user's data safe.** Anything that writes to a database must be all-or-nothing (one
   transaction), and the UI must show what will change before it changes.
5. **Mind the UI.** New features need clear feedback (loading, success, errors), keyboard access, and
   an entry in the shortcuts sheet (⌘/) when they add a shortcut. Check both light and dark themes.
6. **Update the docs** (this README, the shortcuts sheet, help text) when behavior changes.

## Before opening a pull request

```sh
cargo fmt
cargo clippy --all-targets
cargo test
```

All three must pass. CI (`.github/workflows/ci.yml`) runs the same checks on every pull
request, with clippy warnings as errors and the tests against a fresh PostgreSQL. Then:

- One logical change per pull request; split large ones.
- Commit messages follow [Conventional Commits](https://www.conventionalcommits.org):
  `feat: ...`, `fix: ...`, `docs: ...`, `refactor: ...`, `test: ...`, `chore: ...`.
- Describe what changed and why, how you tested it, and add a screenshot for UI changes.

## Code style

- Rust 2024 edition, formatted with `cargo fmt`.
- Names say what things are; comments explain why, not what.
- Errors shown to users say what went wrong and what to do next, in plain words.
- Code, comments, UI text and docs are in English.

## License

By contributing, you agree that your contributions are licensed under the [MIT License](LICENSE).
