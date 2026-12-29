# Implementation notes: hord-tui

What each agent learned, for the agents that follow. This is not a spec; never run it as one.
Append entries at the end. Do not rewrite earlier ones.

## Exploration (before spec 01)
Library paths are relative to `~/.cargo/registry/src/index.crates.io-*/`.

**Environment (specs 01-09, Setup)**
- Confirmed: `psql -w "postgres://$USER@localhost:5432/postgres" -Atc 'select 1'` connects over TCP with no password; so do `127.0.0.1` and `[::1]`. `localhost` reached the server on `::1`.
- `pg_hba_file_rules` shows `trust` for all local and loopback connections, and `show ssl` is `off`. So this server never asks for a password and cannot test TLS: password and TLS tests need the temporary cluster (as spec 01 says).
- Confirmed on `PATH` (`whence -a`, `--version`): `/opt/homebrew/bin/initdb` and `/opt/homebrew/bin/pg_ctl` 18.7; `/opt/homebrew/bin/openssl` 4.1.1 (first), `/usr/bin/openssl` LibreSSL 3.3.6 (second).
- Server is 18.7; the current role has CREATEDB and is a superuser (`pg_roles`). A superuser bypasses permission checks, so a permission-error test (spec 02 req 12) needs a separate restricted role, or use the dropped-table case.
- `hord_dev` did not exist at this time (`select exists(select 1 from pg_database where datname='hord_dev')` is false), so the seed script replaces nothing.
- `insta`, a TOML crate and a TLS crate (`rustls`, `native-tls`) are not in the local cargo cache; the first build needs network access.

**Library citations**
- Correct: `tokio-postgres-0.7.19/src/config.rs:46`, `config.rs:585`, `simple_query.rs:19`, `client.rs:97`; `edtui-0.11.11/src/state.rs:149`, `:175`, `:215`, `src/events/key.rs:52-104`, `src/state/highlight.rs:12`, `src/clipboard.rs:54`.
- Wrong order in spec 03, Current state: `cursor` is `state.rs:28` and `highlights` is `state.rs:37`. Both are public, as stated.
- `config.rs:585` starts the `sslmode` match; the arm that rejects `verify-*` is `:590`. `sslrootcert` is also rejected, as an unknown option (`config.rs:716`), so remove it from the URL before the driver parses it.
- No count or digit handling in edtui key events (grep of `src/events`), so `1`-`3` are free.
- edtui binds `Ctrl-F` in Vim insert mode (`src/events/key.rs:248`). Spec 07 uses `Ctrl-F` for favorites, so handle app keys before passing input to edtui, or remove the binding.

**Docs against specs**
- All four referenced docs exist: `docs/glossary.md`, `docs/read-only-mode.md`, `docs/dangerous-statements.md`, `docs/pending-changes.md`. No direct contradictions.
- Specs are more detailed in two places: spec 04 req 8 adds statements nested in `PREPARE` (`docs/dangerous-statements.md:11` names only `WITH` and `EXPLAIN ANALYZE`); spec 08 req 3 also requires a primary key to duplicate a row (`docs/pending-changes.md:4` names only edit and delete).
- Spec 05 provides a `json` module that the layout in spec 01 does not list.

**Deferred: read from the code that the earlier spec creates**
- Spec 02: shape of `AppEvent`, `DbCommand`, `DbEvent` (`src/app/`, `src/db/`, from spec 01).
- Spec 05: where the preview SQL is built (`src/db/`, from spec 02).
- Spec 07: where the config path is built (`src/config/`, from spec 01).
- Spec 09: where keys are handled (`src/app/`, from specs 01-08).

**For spec 04**
- `dml_tables()` returns only table names (`pg_query-18.1.0/src/summary_result.rs:92`), not whether the write is `INSERT`, `UPDATE` or `DELETE`, nor whether it has a `WHERE`. Spec 04 req 7, 8 and 11 need those, so `classify` must inspect the parse tree.

## Spec 01 (connect-to-database): what now exists

**Code**
- Library crate `hord` plus a thin `src/main.rs`, so that `tests/` can import everything. `APP_NAME` is in `src/lib.rs`. `src/cli.rs` parses arguments and builds `app::Launch`; `src/terminal.rs` has `init`, `restore` and the panic hook.
- `src/app/mod.rs`: `App::new(Launch) -> (App, Vec<DbCommand>)`, `App::update(AppEvent) -> Vec<DbCommand>`, `is_animating` (ticks arrive only while it is true), `should_quit`. `AppEvent::{Terminal(crossterm Event), Db(DbEvent), Tick}`.
- State: `Screen::{Picker, Connection}`; `Connection { spec, label, link, workspace }`; `Link::{Connecting, AskingPassword, Up, Down}`; `Workspace { database, focus: Panel }`. Put tree, editor and grid state in `Workspace`: it survives a lost connection and `R`. `App::is_typing` decides whether `q`, `1`-`3` and `R` are text; extend it for the editor and filters.
- `src/app/event_loop.rs`: the UI loop and `TICK` (100 ms).
- `src/db/mod.rs`: `DbCommand::{Connect, CancelConnect}`, `DbEvent::{Connected, PasswordRequired, ConnectFailed, ConnectionLost}`. Every event carries an `AttemptId`; `App` drops events whose id is not the latest. Use the same pattern for late preview rows.
- `src/db/worker.rs`: `Worker::handle` must not wait (spawn a task instead); `next_event` reports results. `Sessions::client(SessionKind) -> &Client` gives the driver client; `Sessions::open` is also handy in tests.
- `src/db/session.rs` spawns the driver's `Connection` directly, which discards server notices. Spec 03 req 15 must poll it with `poll_message` there.
- `db::error::DbError` has `From<tokio_postgres::Error>`; `ui/message.rs::error_lines` renders it. Read-only refusal: `ConnectionSpec::ensure_can_open` with two callers, `cli::resolve` and `App::open`; spec 04 removes it.
- `ui/workspace.rs` draws the three panels, a three-line notice area (shown only when needed) and calls `ui/status_bar.rs`.
- `edtui` and `pg_query` are not in `Cargo.toml` yet; `src/sql/` and `src/store/` do not exist yet.

**Tests and scripts**
- `tests/common/mod.rs`: `TestDb`, `url_spec`, `query_value`, `run_on_server`. `common/driver.rs`: `AppDriver` runs the real app and worker without a terminal (`press`, `type_text`, `wait_for`, `screen`). `common/cluster.rs`: temporary server with TLS and passwords. `common/pty.rs`: `PtyProgram`, a program in a real pseudo-terminal.
- App unit tests and snapshots: `src/app/tests.rs`. Accept changed snapshots with `INSTA_UPDATE=always cargo test --lib`, then read them.
- Picker time: `cargo test --release --test terminal -- --ignored picker --nocapture`.
- `scripts/tui.sh` keeps `$TMPDIR/hord-tui-test-<uid>/{config,state}` between runs. Put `hord/config.toml` in `config` before `start`. It does not wait, so sleep about 0.5 s before `screen`.
- Seed: tables `customers`, `orders`, `documents` (json), `notes` (text, NULL, wide), `settings_without_key`, `order_items` (two-column key), `measurements` (partitioned), `empty_table`, `archive.old_orders`, `"Odd Name"`, `events`. `"Odd Name"` is never analysed, so its `reltuples` is -1 (spec 02 req 7, `?`).

**Traps**
- `rustfmt` and `clippy` were missing; installed with `rustup component add rustfmt clippy`.
- `TEST_DATABASE_URL` must be exported in every new shell call.
- rustls 0.23.49 deprecates the `ring` provider, which fails `-D warnings`; use `aws_lc_rs`.
- The driver reports a missing password only as the text "password missing" (`session.rs`).
- `toml` errors quote the source line in `Display`, and type errors quote values, which leaks passwords. `config/file.rs` uses only `message()` for syntax and checks types by hand.
- macOS checks every newly built file on its first launch (about 270 ms, also for hello world). Launch once before measuring.
- tmux scrolls one line away to print "Pane is dead"; `tui.sh` sets an empty `remain-on-exit-format`.
- Panics in tokio tasks are normally caught. The panic hook exits the process (code 101) so that the interface never runs on a restored terminal.

## Spec 02 (browse-table-previews): what now exists

**Code**
- `src/sql/mod.rs`: `quote_identifier` (always quotes) and `quote_literal` (uses `E'…'` for backslashes, so it is right for either `standard_conforming_strings`).
- `src/db/catalog.rs`: `TableRef` (`new`, `quoted()` for SQL, `Display` for people), `Schema { name, tables }`, `ColumnInfo` (`has_default` includes identity columns and excludes generated ones), `table_columns` -> `TableColumns { columns, primary_key }` (key order, which can differ from column order), `estimated_rows`, `text_rows`, `single_value`.
- `src/db/browse.rs`: `BrowseQuery::{ListTables, LoadPage, CountRows}`, `PreviewPage`, `PAGE_SIZE`, `BrowseQueue` (one request at a time on the browse session). **The preview SQL is built in `page_sql`**; the count SQL in `count_rows`. `PreviewPage.columns` holds the `ColumnInfo`s; `app::Preview` keeps only their names in the grid so far, so specs 05 and 08 must store them.
- To add a request: a `BrowseQuery` variant, an arm in `browse.rs::run`, a `DbEvent` variant with its `RequestId`, a slot in the state that holds the awaited id, and an arm in `Workspace::handle_reply`. A reply whose id matches no slot is ignored; that is how late replies are dropped. Errors travel inside the event as `Result<_, DbError>`.
- `src/db/session.rs`: `Session::query(sql, &mut CancelSignal)` runs one cancellable statement and returns only when the session is free again. `Session::read_only(future)` wraps work in `BEGIN READ ONLY` … `ROLLBACK`. `Sessions::session(kind)` gives a cloneable `Session`; `client(kind)` still works.
- `src/app/workspace.rs`: `Workspace`, `Panel`, and `Task` (a key's request that needs the database). `Connection::handle_key` starts a `Task` only while the link is up. `Workspace::is_typing` decides whether `q`, `1`-`3` and `R` are text; extend it for the editor. `src/app/tree.rs`, `src/app/preview.rs`: their state.
- `ui::grid::GridState::new(columns, rows)`, selection methods, `rows()`, `columns()`, `selected_row()`, `selected_column()`; `ui::grid::render`. Column widths are computed once in `new`, so appending rows (spec 03) needs a method that widens them. `ui/text.rs::fit` cuts and cleans one-line text; `ui/scroll.rs::offset_showing` keeps a selection visible.
- `ui::render` now takes `&mut App`, because scroll offsets are fixed while drawing.

**Tests**
- `tests/browse.rs`: `Browser` talks to the worker directly; `database_with(sql)`; `restricted_url` opens sessions without superuser rights through `options=-c role=pg_monitor`, so tests create no server-wide roles. A slow table without waiting tricks: a row policy that calls `pg_sleep` (superusers bypass it, so use `restricted_url`). By hand: hold `lock table … in access exclusive mode` in psql.
- `src/app/tests.rs`: `connected()` also answers the first table list; `request`, `load`, `open_table`, `previewing` help with previews.

**Traps**
- `CancelToken::cancel_query` in tokio-postgres 0.7.19 returns before the server has handled the request, so a late cancel can hit the next statement. `Session::query` waits 250 ms (an idle session ignores cancels) unless the statement ended with 57014. Spec 03 req 14 has the same problem; `simple_query_raw` streams need the same care.
- `cancel_query` sent before its statement reached the server is lost, so `Session::query` repeats it every 2 seconds.
- A key with `INCLUDE` columns lists them in `pg_index.indkey`; only the first `indnkeyatts` are key columns.
- Clippy rejects `Screen` with a large variant, so `Connection.workspace` is an `Option<Box<Workspace>>`.

## Spec 03 (run-editor-queries): what now exists

**Code**
- `src/sql/lexer.rs`: `tokens(&str)`, a private lexer that never fails (words, quoted text, comments, semicolons, single symbols). Spec 06 can grow it into `tokenize`: it has no numbers, operators or keywords yet.
- `src/sql/split.rs`: `split_statements`, `statement_at(text, offset)`, `StatementSpan`. A span includes the comments in front of the statement (planner hints) and excludes the `;`. It also handles `CREATE RULE … DO (a; b)` and `BEGIN ATOMIC` bodies.
- `src/sql/statement.rs`: `inspect(&str) -> StatementFacts { only_reads, changes_rows, copies_over_connection, transaction }`, from the `pg_query` parse tree. `only_reads` means "may pause"; it is **not** the allowlist of spec 04.
- `src/db/query.rs`: `QueryRunner`, one long task on the editor session. Commands: `DbCommand::{RunQuery { request, statements }, LoadMoreRows, CloseQuery, CancelRequest}`. Events: `DbEvent::Query { request, event: QueryEvent }` and `DbEvent::Notice(ServerNotice)`. Every statement passes through `RunnerTask::run_statement`: spec 04 can wrap it in a `READ ONLY` transaction there. Only the last statement of a script can pause; earlier ones run to the end.
- `CloseQuery` is gentle (inside a transaction it reads the rest); `CancelRequest` cancels.
- `QueryLimits` (rows, memory, pause) with `db::spawn_worker_with(limits)` for tests.
- `src/db/transaction.rs`: `TransactionStatus::{None, Open, Failed}`. The driver hides the status byte of PostgreSQL, so `after` derives it; `transaction_status_matches_the_server` compares it with `pg_stat_activity`.
- `src/db/session.rs`: `Session::{stream, column_types, cancellable, cancel_until_ended}`; `Sessions::next_event` replaces `wait_for_loss`.
- `src/app/editor.rs`: `Editor` (wraps `edtui`), `Script { text, statements }`, `move_cursor_to(offset)`, `paste`. `src/app/query.rs`: `Execution`, `QueryResult` (its `columns` hold `ResultColumn { name, type_name }`, `pg_type` names such as `jsonb`, `_text`).
- `Workspace.preview` became `Workspace.grid: GridContent::{Empty, Preview, Result}`; use `workspace.preview()`. `Workspace.notice` is a one-line answer to the last key. `Workspace::run` sends a script: spec 04 can ask before it, spec 07 can record in it.
- `App.question: Option<Question>` with `App::answer` and `popup::question`: the prompt to copy for spec 04.
- `ui/query_status.rs` writes the query state; the area above the status bar shows errors, notices and server messages (3 to 8 lines).
- Pasting uses bracketed paste (`Event::Paste`), so pasted text is never read as commands. New text inputs must handle it in `Workspace::paste`.

**Tests**
- `tests/queries.rs`: `Editor::run(script) -> Report`. In `src/app/tests.rs`: `write_sql`, `sent_query`, `tell`, `start_result`, `pause`, `finish`, `paused()`, `failed_script()`.

**Traps**
- `edtui` with line wrapping **never returns** when a character is wider than the area. `ui/editor.rs` draws no text below 4 cells. The JSON editor of spec 08 needs the same guard.
- `edtui` does not tell that it waits for another key (`f1`, `dtq`). `KeySequence` in `app/editor.rs` follows this, so that `1` and `q` stay in the editor.
- `edtui` binds `V`, `G`, `I`… with the SHIFT modifier, as terminals report them; tests must send it.
- `edtui` paste overwrites its clipboard and pastes after the cursor; `Editor::paste` inserts characters instead.
- An `EditorState` without text has zero lines, and `V` does nothing there.
- Preparing a wrong statement inside a transaction fails the transaction, and running it then gives only `25P02`; the runner reports the first error.
- `COPY … FROM STDIN` through `simple_query_raw` blocks the session forever, so it is refused before it is sent.
- In tmux, `keys Escape 2` arrives as Alt-2. Send `Escape` alone and sleep 0.1 s.
- macOS `ps` RSS can include freed memory: after several different 256 MB results it showed 443 MB, while `vmmap -summary` showed a footprint of 293 MB. One such result alone stays below 300 MB. Measure in a fresh process.

## Coordinator notes (after spec 03)
- `scripts/tui.sh keys Escape Enter` in one call arrives as `Alt-Enter` and is ignored. Send `Escape` alone, wait about 0.3 s, then send the next key.
- `edtui` has no `dG`. To clear the editor in a tmux run, use `dd` for each line.

## Spec 04 (guard-writes): what now exists

**Code**
- `src/sql/safety.rs`: `sql::safety::classify(&str) -> Safety { read_only_allowed, dangers }`, `Safety::read_only_refusal() -> Option<String>` (the text for the user), `Danger` (an enum; `Display` is the user-facing reason). `sql/statement.rs::only_reads(&NodeEnum)` is shared with `inspect`.
- `Workspace.read_only` (from `ConnectionSpec.read_only`, fixed for the session): spec 08 can use it to refuse row editing. `ConnectionSpec::ensure_can_open` and `ReadOnlyUnavailable` are gone.
- Running a script has two gates. Read-only: `read_only_refusal` in `Workspace::handle_editor_key`, which sets `Workspace.notice`. Confirmation: `App::run_or_ask`, which every `Task::Run` from a key passes. **A new way to run SQL (specs 07, 09) must return `Task::Run` from `Workspace::handle_key` and must pass both gates**; `App::start(Task::Run(..))` directly skips the question.
- `App.question` is now taken and put back (`Question` is not `Copy`). `Question::RunDangerous(DangerousScript)` is drawn by `ui/popup.rs::dangerous_script`, a wide prompt that scrolls with `j`/`k`: copy it for the SQL preview of spec 08.
- `Workspace.notice` is a `Cow<str>`, may have several lines, and hides the error of the last run while it is shown.
- `db::session::Access::{ReadWrite, ReadOnly}`, `Sessions::access()`, `Session::{begin_read_only, end_read_only}`. In read-only mode, `RunnerTask` wraps each statement in `BEGIN READ ONLY` … `ROLLBACK`; `RunnerTask::settle` ends it, also after a pause. It also checks `classify` again, so a `COMMIT` cannot escape whoever sends it. Commits of spec 08 run on the browse session and are not guarded by this.
- `Script::statement_texts()` gives the text of each statement. `ui::text` is `pub(crate)`.
- `ratatui` has the feature `unstable-rendered-line-info`, for `Paragraph::line_count`.

**Tests**
- `src/app/tests.rs`: `connected_read_only()`, `asking_to_run(script)`. `tests/queries.rs`: `Editor::connect(spec, limits)`, `read_only_spec`, `guarded_database`.

**Traps**
- `ParseResult::dml_tables()` misses `with t as (delete from t …)`, because it skips tables that have the name of a CTE. Match statement nodes from `nodes()` instead.
- `nodes()` does not enter `PREPARE`, `DECLARE CURSOR`, `LIMIT` or `VALUES`. PostgreSQL rejects a data-changing `WITH` in all of them except `PREPARE`, which `safety.rs` opens itself.
- With `standard_conforming_strings = off`, the server can split text into more statements than the parser sees. In read-only mode a failed prepare therefore stops the statement, because the server never prepares several statements.
- The protobuf decoder of `pg_query` stops at 100 levels: more than about 45 chained operators (`a || b || …`) or 90 `UNION`s count as SQL that cannot be parsed. `AND`/`OR` chains are flat and unaffected.
- `ROLLBACK`, not `COMMIT`, ends a read-only statement: it also undoes `set_config(…, false)`.

## Spec 05 (inspect-table-data): what now exists

**Code**
- `src/json.rs`: `format`, `tokenize`, `validate`, `JsonToken`, `JsonTokenKind::{Key, String, Number, Literal, Punctuation, Invalid}`, `JsonError` (`Display` gives line, column and message). An unclosed string ends at the end of its line. No recursion, so deep nesting is safe. It accepts what the type `json` accepts; `jsonb` is stricter about `\u0000` and lone surrogates, so spec 08 can still get a server error.
- `src/sql/filter.rs`: `sql::Filter::parse(text) -> Result<Option<Filter>, String>`; a `Filter` exists only if it is exactly one condition. `condition()` gives it in parentheses for SQL.
- `src/db/browse.rs`: `PreviewOptions { filter, sort }`, `Sort`, `SortDirection`. `BrowseQuery::LoadPage` has `options`; `CountRows` is now `{ table, filter }`; `LoadStructure(TableRef)` answers with `DbEvent::StructureLoaded`. `where_clause` and `order_clause` build the SQL.
- `src/db/structure.rs`: `TableStructure`, four `Listing { columns, rows }`. The aliases in its SQL are the headers on the screen.
- `src/app/preview.rs`: `LoadedPage.columns` holds the `ColumnInfo`s and `LoadedPage.options` the filter and order **of the rows on screen**; `Preview::requested_options()` is what the user asked for last. `Preview.loading` and `counting` are structs with a `request`. To load the first page again with the same options (spec 08, after a commit), use `Task::LoadRows(preview.requested_options())`.
- `src/app/input.rs`: `TextInput`, one editable line with a cursor, used by the tree filter, the row filter and the search; drawn by `ui/input.rs::line`. For a new text field, add a `TextField` in `app/workspace.rs`: `edited_field` decides which one takes the keys, and `is_typing`, `paste` and the hints follow from it.
- `Workspace.viewer: Option<ViewerState>` (`ui/viewer.rs`) replaces the panels and takes all keys except `q`, `R` and `Ctrl-C`. `ViewerState::new(title, type_name, value)`; only the type name decides that a value is JSON. `style_of` holds the JSON colors. `/` searches it (`TextField::ViewerSearch`); the search and its current match live in `ViewerState`.
- `GridState`: `selected_value`, `mark_column`, `select_match`. `Workspace.search` lasts until `Esc`, also across pages; `n`, `N` and `p` do not page while it is there.
- `Preview.structure: Option<StructurePanel>` covers the rows; keys that act on rows must check `Workspace::shows_rows`.

**Tests**
- `src/app/tests.rs`: `typing_filter`, `searching`, `showing_structure`, `viewing(json)`, `viewing_type`, `loaded_options`. `tests/browse.rs`: `page_with`, `count_with`, `structure`, `filtered`, `sorted`, `text_of`.
- Times: `cargo test --release --lib five -- --nocapture`. 5 MB: format 35 ms, open and draw 85 ms.

**Traps**
- With `standard_conforming_strings = off` on the server, `'\' <> ' ); COMMIT; DROP TABLE t; --'` is one condition to the parser and several statements to the server. `use_standard_strings` in `browse.rs` sets it `on` for the transaction. **Any other SQL text of the user that goes into a larger statement needs the same.**
- Both parse checks in `Filter::parse` are needed: without parentheses, `true ORDER BY 1` passes; only with them, `true) OR (true` passes.
- A foreign key from or to a partitioned table has one more `pg_constraint` row for each partition; `conparentid = 0` keeps the real one.
- PostgreSQL 18 lists `NOT NULL` as constraints; earlier versions do not. Tests must allow for both.
- In tmux, typing `/orders` in the tree selects `archive.old_orders` first.

## Spec 06 (assist-sql-editing): what now exists

**Code**
- `src/sql/lexer.rs`: `sql::lexer::tokenize(&str) -> Vec<SqlToken>`, `SqlTokenKind::{Keyword, Name, QuotedName { is_closed }, String { is_closed }, Number, LineComment, BlockComment { is_closed }, Operator, Semicolon, Punctuation}`. The only SQL lexer; `split.rs` uses it too. A keyword directly after a dot is a `Name`.
- `src/sql/keywords.rs`: `sql::keywords()` and `is_restricted_keyword`. `name`, `value`, `data`, `text` and other keywords that are mostly column names are left out on purpose, so they are neither colored nor suggested.
- `sql::quote_identifier_if_needed`: for SQL that the user sees in the editor. Keep `quote_identifier` for SQL that `hord` sends.
- `src/sql/completion.rs`: `sql::completion_point(text, offset) -> Option<CompletionPoint { word, typed, qualifier, expects_table, tables }>`, pure and without names from the database.
- `src/app/completion.rs`: `Names` (in `Workspace.names`), `CompletionPopup` (in `Workspace.completion`), `suggestions`. While the popup is open, `Workspace::handle_editor_key` gives it the keys first; keys that `App` takes earlier, such as `Ctrl-C`, leave it open.
- `BrowseQuery::LoadNames` -> `DbEvent::NamesLoaded` with `DatabaseNames { schemas, tables: Vec<TableNames { table, is_in_search_path, columns }> }`. `Workspace::refresh_tree` sends it after `ListTables`, so connecting and `r` give **two** Browse commands.
- `Editor::replace(range, text)` and `Editor::cursor_offset()`, in byte offsets. `replace` needs insert mode.
- `ui/editor.rs::highlights` gives `edtui` only the rows and columns that can be on the screen. `ui/completion.rs` draws the popup.

**Tests**
- `src/app/tests.rs`: `tree_requests(&commands)` for the two requests of a refresh, `load_names`, `sample_names`, `completing(text)`, `suggested(&app)`, `workspace(&app)`. `tests/browse.rs`: `Browser::names`.
- Times: `cargo test --release --lib thousand_lines -- --nocapture`. One key with an open popup and one frame: 7 ms in 5,000 lines, 28 ms in one line of 110 KB.

**Traps**
- `edtui` compares every character of every visible line with every highlight, so highlights for a whole large text would freeze it.
- A popup whose left border falls on the second half of a wide character loses that border, because `ratatui` skips the cell after a wide character. `blank_wide_characters_reaching_into` in `ui/completion.rs` fixes it there; the centered popups in `ui/popup.rs` can have the same problem.
- After a query ran, the status bar no longer says `idle`. In `AppDriver` tests, wait for `Enter open` to know that the browse session is free.
- An unclosed quote in the word at the cursor hides the rest of the statement from the lexer, so `completion_point` removes that word before it looks for tables.
- The names query also uses the browse session, so a preview opened right after connecting waits for it. `Ctrl-C` cancels it.

## Coordinator notes (after spec 06)
- `Cluster::shared_with_tls()` is one server for all tests that run at the same time. A test must never end every session on it. `missing_password_is_asked_for_and_kept_for_reconnecting` did, which made other TLS tests fail in about 1 of 20 runs. It now ends only the sessions with its own `application_name`.

## Spec 07 (recall-queries): what now exists

**Code**
- `src/store/`: `Store::{open(StorePaths), send(StoreCommand), next_event, finish}` does all file work on its own thread. `StoreCommand::{Record, LoadHistory, LoadFavorites, SaveFavorite, DeleteFavorite}`, `StoreEvent`, `StoreError`. `store/files.rs`: `replace` (atomic, follows symbolic links, respects a read-only file), `private_file`, `create_folder_of`.
- `config::Folders::from_environment() -> { config, state }` replaces `config::path`.
- **`App::update` now returns `Commands { db, store }`**, and `AppEvent` has `Store(StoreEvent)`. Inside `App`, push store work to `self.store_commands`; `update` returns it.
- `DbEvent::StatementRan { request, outcome, elapsed }`: once for each statement that was not refused, when it ends or first pauses. `Connection::statement_ran` makes the history entry from it. `App::quit` records a statement that still runs as `cancelled`; a lost connection records it as `error`. Set `should_quit` only through `App::quit`.
- `src/app/recall.rs`: `App.recall: Option<RecallPopup>` (`History`, `Favorites`, `SaveFavorite`), drawn by `ui/recall.rs`. It takes the keys after `Ctrl-C`, `q` and `R`. `App::recall_shortcut` handles `Ctrl-O`, `Ctrl-F` (every panel) and `Ctrl-S` (editor) before the panels and `edtui` see them. Nothing opens over the cell viewer.
- `Editor::load(text)` replaces the text as one undo step; `Editor::take_text_to_save`. `Workspace::load_into_editor` also moves the focus.
- `Question::{OverwriteFavorite, DeleteFavorite}`.

**Tests**
- `src/app/tests/recall.rs`: `showing_history`, `showing_favorites`, `naming(sql)`, `store_commands(&mut app, code)`. `tests/recall.rs` runs the real app and store. `AppDriver` has a `Store` in a temporary folder, and `quit_and_read_history`.
- `press` in `src/app/tests.rs` returns only the database commands.

**Traps**
- `AppDriver::wait_for("1 row loaded")` returns while the query still runs, because the grid shows it first. Wait for `done, 1 row loaded`.
- `Ctrl-C` right after `F5` can arrive before the statement starts; then nothing ran and nothing is recorded.
- `history.lock` beside `history.jsonl` is the lock between processes; the history file itself is replaced when it is cut, so it cannot be the lock.
- `toml_edit` gives comments above a table to that table, so deleting a table would delete the header of the file. `independent_comments` in `store/favorites.rs` keeps them.

## Coordinator notes (after spec 07)
- Start tmux only through `scripts/tui.sh`. A plain `tmux -L <name> new-session` loads the user's tmux config, whose plugins restore the user's saved sessions into the new server and later save over them. If another server is really needed, pass `-f /dev/null`.
- Two `hord` processes writing 40 statements each at the same time gave 80 valid history lines (tried by hand).
- The system clipboard belongs to the user. When a manual run copies something, save the text first (`pbpaste`) and put it back afterwards (`pbcopy`).

## Spec 08 (edit-rows): what now exists

**Code**
- `src/app/changes.rs`: `PendingChanges` (one table, in memory, in order of first change), `RowRef::{New, Stored(key)}`. It lives in `Workspace.changes`, outside the preview, so it survives paging, sorting, filters and a lost connection. `LoadedPage` in `src/app/preview.rs` lays it over the rows; new rows come first on every page.
- `src/sql/changes.rs`: `ChangeScript::new(quoted_table, changes)`. The review shows `text()`, and the commit runs `row_statements()` of the same value. Never build the SQL twice.
- `src/db/commit.rs`: `run(session, &script, cancel) -> Result<u64, CommitError>`. `CommitError::{Cancelled, Statement, WrongRowCount, OutcomeUnknown}`. Sent as `BrowseQuery::Commit`, answered by `DbEvent::Committed`. The worker answers a commit before it reports `ConnectionLost`.
- `ColumnInfo.has_equality` (from the catalog): without it, old values are compared as `::text`. `ColumnInfo::is_writable()`.
- `src/app/row_changes.rs`: keys, review, commit and copying of the grid. `src/app/cell_editor.rs` and `src/ui/cell_editor.rs`: the cell editor.
- `src/clipboard.rs`: `Clipboard::{copy, read}`, the system clipboard or OSC 52. **`App::update` now returns `Commands { db, store, clipboard }`**, and `AppEvent` has `Clipboard(ClipboardEvent)`.
- `Question::{LeaveChanges, ReviewChanges, QuitDuringCommit}`. Anything new that leaves a table must ask through `LeaveChanges`.

**Tests**
- `tests/commit.rs` drives the real app and a real server: `open_table`, `edit`, `commit`, `value`, `slow_table`. `src/app/tests/changes.rs`: `changed()`, `reviewing()`, `editing_json()`.
- `tests/common`: `database_with(sql)` and `execute(&db, sql)`; `AppDriver::{paste, clipboard}` with a clipboard in memory. `PtyProgram::send` can now be called several times.

**Traps**
- **`y`, `d` and `D` in the SQL editor and the cell editor write to the system clipboard**, not only the copy keys of the grid. Save the clipboard before the first key of a manual run, or start `hord` with `SSH_TTY` set, which uses OSC 52.
- `edtui`: `Lines::from(&str)` drops `\r` and gives no line for an empty text; there is no `cc`; linewise `p` on the last line pastes above it. It wants the clipboard at once, so `Editor` holds `p` back until `clipboard_arrived`.
- The cell editor shows `␍` for the carriage returns of a text with mixed line ends, and puts them back when it saves.
- `scripts/tui.sh`: `Escape` and the next key too close together arrive as one key. Wait about 0.2 s.
- `ratatui` sends only changed cells, so a test on a pseudo terminal should wait for a single word, not for a phrase.

## Spec 09 (polish-controls): what now exists

**Code**
- `src/app/keys.rs` is the only definition of the keys. `KeyContext` says where the user is, and `sections()` lists its `Binding`s in the order of their hints. Input (`action_of`), help (`help_text`) and hints (`hints`) read the same list. A binding without an `Action` is text or a Vim command.
- To add a key: a `Binding` in a `Section`, an `Action`, and the match arm that the compiler asks for. The help text is mandatory: an empty one does not compile. New places need a `KeyContext`, also in `every_context()` of the tests.
- `App::key_context` finds the topmost place. `App::perform(action)` does the work, and `App::type_key` handles text. Everything that a panel does passes `App::in_workspace`, and its tasks pass `start_or_ask`, which holds the confirmation and link checks. `Workspace::handle_key`, `RowAction::of_key` and `App::is_typing` are gone.
- `App.help: Option<ViewerState>` is the open help, drawn by `ui/help.rs`.
- `src/app/mouse.rs`: clicks and the wheel. Areas are set while drawing: `Workspace.areas`, and `ListView { area, offset }` (`ui/scroll.rs`) in the tree, the grid, the lists and the suggestions. A new list gets clicks and scrolling from `ListView::{show, item_at, scroll_by}`.
- `ui/hints.rs`: `line` (drops whole hints, keeps `? help`) and `lines`.

**Tests**
- `src/app/tests/help.rs` and `src/app/tests/mouse.rs` (`click(&mut app, "text")`, `wheel`, `place_of`). `keys_outside_the_help_do_nothing` finds keys that bypass `keys.rs`.

**Traps**
- Hints stay visible while the browse session works, with `Ctrl-C cancel` in front. To wait for a free session in `AppDriver` tests, use `wait_for_free_tree()`, not `wait_for("Enter open")`.
- `EnableMouseCapture` of `crossterm` reports every movement of the pointer, and each report would draw a frame. `terminal.rs` asks only for buttons and the wheel.
- `edtui` puts a click behind the end of a line on the last character, also in insert mode. `Editor::click` corrects that.
- Mouse in tmux: `scripts/tui.sh type $'\e[<0;COLUMN;ROWM'` clicks, with `64` and `65` instead of `0` for the wheel up and down. Both count from 1.
- `SSH_TTY=/dev/ttys999 scripts/tui.sh start …` keeps a manual run away from the system clipboard.

**Measured on the finished release build**: picker 10 to 21 ms; 10 million rows of 200 characters: 47 MB RSS at the row limit.

## Softer look (after spec 09)
- `src/ui/theme.rs` holds the shared styles: `block`, `title`, `selected`, `current_row`, `selected_range`, `cursor`, `accent`, `muted`. Take styles from there. Only the terminal's 16 colors, no bright ones, except for the soft grey of `current_row`; cyan is the accent, dim is for minor text, and red, yellow and green only carry meaning.
- `hints::line` and `hints::lines` return styled `Line`s. The status bar has its state on the left and its hints on the right.
- The panels share their borders (`SHARED_BORDER` in `ui/workspace.rs`), so their areas overlap by one cell. The grid is drawn after the editor, and its title is on the shared line, so the editor must have no title at the bottom. `theme::highlight_border` then colors the focused panel.
