# hord: terminal PostgreSQL client

`hord` is a fast, keyboard-driven terminal client for browsing, querying and editing PostgreSQL databases, for developers who do not want to leave the terminal. It is a personal tool built to open-source quality, with no ticket or deadline. It differs from existing terminal clients through safe editing (pending changes, read-only mode, confirmations) and strong JSON support. The name is provisional.

## Specs (run in order)
1. [01-connect-to-database.md](01-connect-to-database.md) — app skeleton, config, connection picker, TLS, two sessions, seed and terminal test scripts
2. [02-browse-table-previews.md](02-browse-table-previews.md) — tree with filter, grid, paged table previews
3. [03-run-editor-queries.md](03-run-editor-queries.md) — Vim editor, background queries, cancel, streamed results, errors
4. [04-guard-writes.md](04-guard-writes.md) — read-only mode and dangerous-statement confirmation
5. [05-inspect-table-data.md](05-inspect-table-data.md) — sort, filter, row search, structure views, text and JSON viewer
6. [06-assist-sql-editing.md](06-assist-sql-editing.md) — SQL highlighting and autocomplete
7. [07-recall-queries.md](07-recall-queries.md) — history and favorites
8. [08-edit-rows.md](08-edit-rows.md) — pending changes, review and commit, JSON editing, clipboard
9. [09-polish-controls.md](09-polish-controls.md) — mouse, `?` help, final speed and memory checks

## Feature-wide constraints
- **Stack**: Rust, `ratatui` 0.30, `crossterm` 0.29, `edtui` 0.11 with `default-features = false` and `mouse-support`, `tokio`, `tokio-postgres` 0.7, `pg_query` 18.1. No `syntect`: highlighting uses our own lexers, for startup speed and control.
- **One UI loop owns all state.** It never waits for the database. `App::update` does no I/O: it returns commands, and results come back as events.
- **PostgreSQL only**, version 14 or later. No multi-database abstraction. PostgreSQL code stays in `src/db/` and `src/sql/`.
- **Platforms**: macOS and Linux.
- **Errors never crash the app.** A panic restores the terminal before it prints.
- **Never show or store a password**: not in the status bar, errors, logs, history or `Debug` output.
- **Out of scope**: other databases, Windows, SSH tunnels, OS keychain, `~/.pgpass`, views and functions in the tree, creating or altering tables through the interface, file import and export, several connections or editor tabs at once, themes, custom keys, publishing releases.
- **Tests**: unit tests beside the code, `insta` snapshots with ratatui's `TestBackend` for screens, integration tests in `tests/`. Integration tests read `TEST_DATABASE_URL` and fail with a clear message if it is missing; they never skip silently.
- **Test data**: touch only the `hord_dev` database, databases that the tests create, and temporary clusters that the tests start. The server also holds the user's own databases.
- **A spec is done only when** format, lint and tests pass **and** the implementer has run the release build with `scripts/tui.sh` against `hord_dev`, tried every requirement that can be tried there, and reported the captured screens. Passing tests alone is not enough.
- **Do not commit or push** unless the user asks.
