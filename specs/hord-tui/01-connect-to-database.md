---
status: done
completed: 2026-12-29
---

# connect-to-database

**Goal**: start `hord`, connect to PostgreSQL from a URL or a saved connection, and show the empty three-panel layout. This spec also creates the test tools that every later spec uses.

## Domain
- **Connection**: a named or URL-based set of details for reaching one PostgreSQL database.
- **Active database**: the one database that the current connection reaches.
- **Session**: one PostgreSQL backend connection. `hord` opens two for each connection.

## Current state
- The repo has no code. It holds only `docs/`, `.claude/` and `specs/`, and is not a git repository (checked by listing the folder).
- Rust 1.100.1, tmux 3.8a, and PostgreSQL 18.7 from Homebrew (`psql`, `pg_ctl`, `postgres`) are installed. The server accepts connections on port 5432, and the local role can create databases (checked by running them).
- **Unverified:** `postgres://$USER@localhost:5432/postgres` connects over TCP without a password. Only the local socket was tried.
- **Unverified:** `initdb` and `openssl` are on the `PATH`.

## Requirements
1. The folder is a git repository with a Rust `.gitignore`. The crate and the binary are named `hord`.
2. The command line works as follows:
   ```
   hord                      pick from saved connections
   hord prod                 open a saved connection
   hord postgres://…         open a URL (also postgresql://)
   hord prod --read-only     force read-only
   ```
3. Saved connections come from `~/.config/hord/config.toml`, on macOS too. `XDG_CONFIG_HOME` replaces `~/.config` when it is set. An entry has only `url` and an optional `read_only`:
   ```toml
   [connections.local]
   url = "postgres://aleksandar@localhost:5432/app"

   [connections.prod]
   url = "postgres://readonly:secret@db.example.com/app?sslmode=verify-full"
   read_only = true
   ```
4. With no config file or no connections, bare `hord` prints usage and a sample config, then exits with a non-zero code.
5. An unknown connection name lists the known names. Invalid TOML, an unknown key or an invalid URL gives an error that names the file and the problem. All of these exit non-zero without opening the TUI.
6. If the config contains a password and other users can read the file, `hord` shows a warning and continues.
7. The picker lists connections by name, moves with `j`/`k`, opens with `Enter` and quits with `q`. It marks read-only connections.
8. If the server wants a password and the URL has none, `hord` shows a masked prompt. The answer is kept in memory for this run (so reconnecting works) and is never saved. A wrong password shows the error and asks again.
9. `sslmode` accepts `disable`, `prefer` (default), `require`, `verify-ca` and `verify-full`. `sslrootcert` in the URL sets the CA file; without it, the system roots are used. `prefer` and `require` do not check the certificate. `verify-ca` checks the chain, and `verify-full` also checks the host name.
10. Connecting does not freeze the interface and can be cancelled with `Ctrl-C`. A failure shows the reason and returns to the picker, or offers to retry when opened from a URL.
11. After connecting, the screen shows the tree panel on the left, the editor top right, the grid bottom right, and a status bar. The status bar shows the connection name (or `host:port`), the active database, the query state and key hints.
12. `1`, `2` and `3` focus the tree, editor and grid when the user is not typing text. `Tab` does **not** change panel. `q` quits when not typing and nothing is open on top. `Ctrl-C` cancels work and never quits.
13. A lost connection shows an error and offers to reconnect with `R`. Reconnecting never reruns a query.
14. Until spec `04-guard-writes.md` is done, `hord` refuses to open a read-only connection (from the config or the flag) and explains that read-only mode is not available yet. It must never ignore the setting silently.
15. A panic or an error exit restores the terminal: raw mode off, normal screen, cursor visible. Any terminal size, however small, renders without a panic.
16. The picker appears in under 100 ms in a release build.
17. `scripts/seed.sql` creates the `hord_dev` database, replacing any existing one. It is repeatable and contains at least:
    - `customers` and `orders`, linked by a foreign key, with a unique constraint, a check constraint and an extra index
    - a table with `json` and `jsonb` columns, including nested values, key order that `jsonb` would change, and a number with more than 20 digits
    - long multi-line text, `NULL`s, empty strings, and wide characters such as CJK and emoji
    - an enum, an array, a numeric, a timestamptz, a generated column and an identity column
    - a table without a primary key, and one with a two-column primary key
    - a partitioned table with at least two partitions
    - a second schema, a name that needs quoting (such as `"Odd Name"`), and an empty table
    - `events`, with 1,000,000 rows
18. `scripts/tui.sh` runs the release build in tmux (see Contracts).

## Contracts
Provides, for all later specs:
- `APP_NAME: &str` — the only place in the code that holds the name `hord`, so that renaming is cheap. Paths and usage text derive from it.
- `config::ConnectionSpec { name: Option<String>, url: String, read_only: bool }` — its `Debug` output hides the password.
- `App::update(&mut self, event: AppEvent) -> Vec<DbCommand>` — `AppEvent` covers terminal input, `DbEvent` and ticks.
- `db::DbCommand`, `db::DbEvent` — enums that later specs extend.
- `db::SessionKind::{Editor, Browse}` — `Editor` runs what the user types; `Browse` runs the tree, previews and commits.
- `db::DbError { message, detail, hint, sqlstate, position }` — all but `message` optional.
- `tests/common/mod.rs`: `TestDb::create().await -> TestDb` creates a uniquely named database on the `TEST_DATABASE_URL` server; `TestDb::url(&self) -> &str`; the database is dropped when the value is dropped, also after a failed test.
- `scripts/tui.sh`:
  ```
  scripts/tui.sh start [hord args…]   start the release build, 120x40
  scripts/tui.sh keys Enter C-c j     send named keys
  scripts/tui.sh type 'select 1;'     send literal text
  scripts/tui.sh screen               print the current screen
  scripts/tui.sh stop                 end the session
  ```
  It uses its own tmux socket (`tmux -L hord-test`), and sets `XDG_CONFIG_HOME` and `XDG_STATE_HOME` to a temporary folder so that it never touches the user's real config or history.

Project layout:
```
src/main.rs   arguments, terminal setup and restore, panic hook
src/app/      state, event loop, focus, keys, commands
src/ui/       tree, editor, grid, status bar, popups, viewer
src/db/       connection, worker, catalog queries, paging, cancel
src/sql/      lexer, statement splitting, safety, SQL generation
src/config/   saved connections
src/store/    history and favorites (added in spec 07)
tests/        integration tests
```

## Constraints / Non-goals
- No separate host, port or user fields, no `password_env`, no `~/.pgpass`: the user chose URL-only configuration.
- No command-line option turns off a saved `read_only = true`.
- Do not start on tree contents, queries or previews.

## Architecture decisions
- **Two sessions per connection**, so that a slow editor query does not block browsing.
- **`tokio-postgres`, not `sqlx`**: it offers query cancellation and the text protocol, so every PostgreSQL type displays as PostgreSQL prints it. Compile-time checked queries do not help when the user types the SQL.
- **`sslmode` needs our own parsing.** The driver's `SslMode` has only `Disable`, `Prefer` and `Require` (`tokio-postgres-0.7.19/src/config.rs:46`) and rejects the `verify-*` values (`config.rs:585`). Handle `sslmode` and `sslrootcert` before the URL reaches the driver, and do the certificate checks in the TLS connector.
- **`TEST_DATABASE_URL`, not Docker containers**: the Docker daemon is not running on this machine, and a local server is available.

## References
- `docs/glossary.md`: canonical terms. Use them in the interface and in code.
- **Example to copy**: none, this is the first code.
- **Conventions**: the layout above and the feature README.

## Verification
- **Setup**:
  ```
  export TEST_DATABASE_URL="postgres://$USER@localhost:5432/postgres"
  psql -d postgres -v ON_ERROR_STOP=1 -f scripts/seed.sql
  ```
  TLS and password tests start a temporary PostgreSQL cluster (`initdb`, `pg_ctl`) in a temporary folder on a free port, with a self-signed CA and password authentication, and remove it afterwards.
- **Run**:
  ```
  cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
  cargo build --release
  scripts/tui.sh start "postgres://$USER@localhost:5432/hord_dev"
  scripts/tui.sh screen
  scripts/tui.sh stop
  ```
- **Done when**: all commands pass; tests cover each `sslmode`, a wrong host name, missing and wrong passwords, and every config error; the seed script succeeds twice in a row; captured screens show the picker, the connected layout, panel focus, a failed connection and a refused read-only connection; the measured picker time is reported and is under 100 ms.
- **Manual check**: none. tmux note: a trailing `;` in `send-keys` is read as a tmux command separator, even with `-l`, so `tui.sh type` must escape it as `\;`.
