# hord

A fast, keyboard-driven terminal client for browsing, querying and editing PostgreSQL databases.

```
┌ 1 Tree ──────────────┐┌ 2 Editor ─────────────────────────── NORMAL ┐
│▾ app                 ││select * from orders where status = 'paid';  │
│  ▾ public            ││                                             │
│      customers       │└─────────────────────────────────────────────┘
│      orders          │┏ 3 Grid ━ Result ━━━━━━━━━━━━━━━━━━━━━━━━━━━━┓
│                      │┃id │ customer_id │ status │ total            ┃
│                      │┃17 │ 18          │ paid   │ 161.91           ┃
└──────────────────────┘┗━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━┛
```

## Features

- **Browse** schemas and tables, with paging, sorting, SQL filters and views of columns, constraints, foreign keys and indexes.
- **Query** in a Vim-style editor with highlighting and autocomplete. Queries run in the background, can be cancelled, and load large results in parts.
- **Edit** rows as pending changes. You review the exact SQL, then commit it in one transaction. A commit is refused if someone else changed the same values.
- **Stay safe** with a read-only mode and a confirmation before statements that can destroy data.
- **Read and edit JSON** with formatting and highlighting that keep key order and exact numbers.
- **Reuse queries** through a history and named favorites.

## Install

You need Rust and a C compiler. `hord` is developed on macOS against PostgreSQL 18. Linux and PostgreSQL 14 to 17 are meant to work but are not tested yet.

```sh
cargo install --path .
```

## Use

```
hord                      pick from saved connections
hord prod                 open a saved connection
hord postgres://…         open a URL (also postgresql://)
hord prod --read-only     force read-only
hord add prod <url>       save a connection
```

`hord add` saves a connection without connecting to it. With `--read-only`, the connection is always read-only. Quote a URL that has `?` or `&` in it. You can also edit `~/.config/hord/config.toml` yourself, for example to change or remove a connection:

```toml
[connections.local]
url = "postgres://user@localhost:5432/app"

[connections.prod]
url = "postgres://readonly@db.example.com/app?sslmode=verify-full"
read_only = true
```

- If the server needs a password and the URL has none, `hord` asks for it and does not save it.
- `sslmode` accepts `disable`, `prefer` (the default), `require`, `verify-ca` and `verify-full`. Only the `verify-*` modes check the server's certificate. `sslrootcert` sets the CA file.
- `XDG_CONFIG_HOME` and `XDG_STATE_HOME` are respected.

## Keys

Press `?` to see every key for the current panel.

| Where | Keys |
|---|---|
| General | `1` `2` `3` go to tree, editor, grid · `?` help · `q` quit (when nothing is open on top) · `Ctrl-C` cancel · `R` reconnect |
| Tree | `j` `k` move · `h` `l` collapse, expand · `Enter` open · `/` filter · `r` refresh |
| Editor | `Enter` run statement or selection · `F5` run all · `Ctrl-Space` autocomplete (insert mode) · `Ctrl-O` history · `Ctrl-F` favorites · `Ctrl-S` save favorite |
| Grid | `h` `j` `k` `l` move · `g` `G` first, last row · `n` `p` page · `s` sort · `f` filter · `/` search · `t` structure · `c` exact count · `Enter` view cell |
| Edit rows | `e` edit · `o` insert · `D` duplicate · `d` delete · `x` set `NULL` · `u` undo · `w` review and commit |
| Copy | `y` cell · `Y` row · `V` select rows |

## Safety

[Read-only mode](docs/read-only-mode.md) allows only reads, checked by `hord` and enforced by PostgreSQL. On other connections, `hord` asks before running [dangerous statements](docs/dangerous-statements.md), such as `DELETE`, `DROP`, or `UPDATE` without `WHERE`.

Know these limits:

- Read-only mode cannot stop functions that act outside the transaction, such as `pg_terminate_backend()`. For full protection, connect with a restricted database role.
- `hord` cannot tell that a function called from a `SELECT` writes data. If such a query returns more than 500 rows and is closed before they all load, its writes are undone. Run it between `BEGIN` and `COMMIT`.
- The query history is a plain text file, `~/.local/state/hord/history.jsonl`, that only you can read. Statements containing the word `PASSWORD` are left out. Favorites are saved exactly as written.

Other limits: results stop at 100,000 rows or 256 MB, editing or deleting existing rows needs a primary key, and the editor does not support every Vim command (`dG` and counts such as `3dd` do nothing).

## Develop

The tests need a local PostgreSQL server where your role can create databases, plus `initdb`, `pg_ctl` and `openssl` on the `PATH`. They create and drop their own databases.

```sh
export TEST_DATABASE_URL="postgres://$USER@localhost:5432/postgres"
cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
```

To try the app with sample data, create the `hord_dev` database. This **replaces** any existing database with that name:

```sh
psql -d postgres -v ON_ERROR_STOP=1 -f scripts/seed.sql
cargo run --release -- "postgres://$USER@localhost:5432/hord_dev"
```

`scripts/tui.sh` runs the release build in tmux and captures its screen. Terms and rules are in [`docs/`](docs/), and the design is in [`specs/hord-tui/`](specs/hord-tui/README.md).

## License

[MIT](LICENSE)
