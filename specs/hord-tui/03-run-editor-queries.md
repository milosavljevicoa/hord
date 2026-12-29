---
status: done
completed: 2026-12-29
depends-on: 02-browse-table-previews.md
---

# run-editor-queries

**Goal**: write SQL in a Vim-style editor, run it without freezing the interface, cancel it, and scroll through results of any size in limited memory.

## Domain
- **Result**: the rows returned by a query typed in the editor. A result is never editable, because a query with joins or expressions has no reliable row to write back to.
- **Paused query**: a query whose remaining rows are still on the server, waiting for the user to scroll.

## Current state
- Specs 01 and 02 provide the `Editor` session, `App::update`, `DbError`, and `ui::grid::GridState`.
- `edtui` 0.11.11 offers public `highlights` and `cursor` (`src/state.rs:28`, `:37`), `cursor_screen_position()` (`:175`), `set_clipboard()` (`:149`), and changeable key bindings (`src/events/key.rs:52`–`104`). It has no Vim counts, so `1`, `2` and `3` are free for panel focus, and `3dd` does not work.
- A trial against the local server paused a 10-million-row query after 500 rows using `simple_query_raw`. Client memory stayed at 6 MB, reading resumed, cancelling took 5 ms with SQLSTATE `57014`, and the session was reusable.
- `SimpleColumn` exposes only a column name (`tokio-postgres-0.7.19/src/simple_query.rs:19`). `Client::prepare` does return column types; this was tried and works.

## Requirements
1. The editor has Vim normal, insert and visual modes, and shows the current mode. `1`, `2`, `3`, `q` and `?` act as app keys only in normal mode.
2. `Enter` in normal mode runs the statement under the cursor. In visual mode it runs the selection. `F5` runs the whole buffer in any mode.
3. Running an empty buffer or only comments shows a notice and sends nothing.
4. Statements are split correctly around quotes, dollar quotes, nested comments and semicolons inside them. If a quote or comment is never closed, everything after its statement's start is the last statement, and the server reports the error.
5. A script runs one statement at a time and stops at the first error. Earlier statements stay committed, unless the user typed `BEGIN`. The status names the failed statement, such as `statement 3 of 5`.
6. The grid shows the last statement that returned rows. The status bar shows running, done, error or cancelled, the elapsed time, and the rows affected or loaded.
7. Only one editor query runs at a time. Starting another while one is running (not paused) shows a notice.
8. `Ctrl-C` cancels the running query and the rest of its script. The interface stays responsive throughout, and the tree and previews still work.
9. Rows load 500 at a time. More load when the user nears the end of the loaded rows. The status shows that more rows exist. A result with no more rows finishes instead of pausing.
10. Loading stops at 100,000 rows or 256 MB, whichever comes first, with a clear notice. Loaded rows stay visible.
11. A paused query closes after 5 minutes without loading, or when a new query starts. Loaded rows stay visible, with a notice that the query must run again to load more.
12. **Inside an open transaction, closing a paused query must not cancel it**, because cancelling would abort the user's transaction. Instead, read and discard the remaining rows; `Ctrl-C` can still cancel. The 5-minute limit does not apply inside a transaction.
13. Statements that write, such as `INSERT … RETURNING`, are never paused, because pausing would delay their commit. They run to the end, and rows over the limit are dropped from display with a notice.
14. After closing or cancelling, wait for the old query to end before sending the next one, so that a late cancel cannot hit the wrong query.
15. Errors show the message, detail, hint and SQLSTATE, and the editor cursor moves to the error position, also for a later statement in a script. The status bar also shows notices and warnings from the server.
16. Typed `BEGIN`, `COMMIT` and `ROLLBACK` work. The status bar shows `IN TRANSACTION` or `TRANSACTION FAILED`. Quitting or reconnecting with an open transaction asks first, and the default is No.
17. `COPY … FROM STDIN` and `COPY … TO STDOUT` are refused with a message, and the session stays usable.
18. The editor keeps its text after running, after errors and after reconnecting.
19. A query returning 10 million rows keeps the whole process under 400 MB.

## Contracts
Provides:
- `sql::split_statements(&str) -> Vec<StatementSpan>`, with `StatementSpan { start: usize, end: usize }` as byte offsets into the input.
- Results carry the PostgreSQL type name of each column, so that spec 05 can recognise JSON. If `prepare` fails, run the statement anyway and report its own error.

Uses `ui::grid::GridState` from spec 02, and `SessionKind::Editor`, `DbError` and `App::update` from spec 01.

## Constraints / Non-goals
- Nothing confirms dangerous statements yet; spec 04 adds that. Until then, run the app only against `hord_dev`.
- Highlighting and autocomplete belong to spec 06, history and favorites to spec 07.
- `Ctrl-Enter` is not used, because many terminals cannot report it.
- One editor only, with no tabs.

## Architecture decisions
- **Streaming, not a server cursor**: `DECLARE CURSOR` rejects `SHOW` and data-changing `WITH` queries, so it would need a second path. Streaming works for every statement. The driver holds back the server through a bounded channel (`tokio-postgres-0.7.19/src/client.rs:97`).
- **`edtui`** gives Vim modes, custom highlights and the cursor position for a popup. The JSON editor in spec 08 uses it too.
- **`pg_query` splitting fails on unclosed quotes** (tried), so it cannot be the only splitter.

## References
- `docs/glossary.md`: canonical terms.
- **Example to copy**: the background commands and late-reply handling of the previews from spec 02.
- **Conventions**: the feature README.

## Verification
- **Setup**: `export TEST_DATABASE_URL="postgres://$USER@localhost:5432/postgres"` and `psql -d postgres -v ON_ERROR_STOP=1 -f scripts/seed.sql`
- **Run**:
  ```
  cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
  cargo build --release
  scripts/tui.sh start "postgres://$USER@localhost:5432/hord_dev"
  ```
  Then drive every requirement with `scripts/tui.sh`. For memory, run `select g, repeat('x', 200) from generate_series(1, 10000000) g`, scroll until loading stops, and read the process's resident memory with `ps -o rss=`.
- **Done when**: all commands pass; tests cover requirements 4, 5 and 9–17, with a shortened idle limit instead of a 5-minute wait; captured screens show a result, a cancelled `select pg_sleep(60)`, browsing while it runs, an error with its position, and the transaction states; the measured memory is reported and is under 400 MB.
- **Manual check**: none.
