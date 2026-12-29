# hord

A fast, keyboard-driven terminal client for browsing, querying and editing PostgreSQL databases.

![hord with the table tree on the left, a SQL query in the editor and its result in the grid](docs/images/query.png)

## Features

- **Browse** schemas and tables. Page, sort and filter rows, and view columns, constraints, foreign keys and indexes.
- **Query** in a Vim-style editor with highlighting and autocomplete. Queries run in the background and can be cancelled.
- **Edit** rows as pending changes, then review the SQL and commit it in one transaction.
- **Stay safe** with a read-only mode and a confirmation before dangerous statements.
- **Read and edit JSON** with formatting and highlighting that keep key order and exact numbers.
- **Reuse queries** through a history and named favorites.

## Install

You need Rust and a C compiler. From a clone of this repository, run:

```sh
cargo install --path .
```

`hord` is developed on macOS against PostgreSQL 18. Linux and PostgreSQL 14 to 17 should work but are not tested yet.

## Connect

Open a URL directly, or save it under a name:

```sh
hord "postgres://user@localhost:5432/app"             # open a URL
hord add local "postgres://user@localhost:5432/app"   # save a connection
hord local                                            # open a saved connection
hord                                                  # pick from saved connections
```

Add `--read-only` to open a connection in read-only mode. With `hord add`, the saved connection is always read-only.

If the server needs a password and the URL has none, `hord` asks for it and does not save it.

### Configuration

Saved connections are in `~/.config/hord/config.toml`. Edit this file to change or remove one:

```toml
[connections.local]
url = "postgres://user@localhost:5432/app"

[connections.reporting]
url = "postgres://readonly@db.example.com/app?sslmode=verify-full"
read_only = true
```

- **TLS:** `sslmode` accepts `disable`, `prefer` (the default), `require`, `verify-ca` and `verify-full`. Only the `verify-*` modes check the server's certificate. `sslrootcert` sets the CA file.
- **Locations:** `XDG_CONFIG_HOME` and `XDG_STATE_HOME` are respected.

## Keys

Press `?` to see every key for the current panel.

**General**

| Key | Action |
|---|---|
| `1` `2` `3` | Go to the tree, editor or grid |
| `Ctrl-O` / `Ctrl-F` | Open the history / favorites |
| `Ctrl-C` | Cancel what is running |
| `R` | Reconnect |
| `q` | Quit (when nothing is open on top) |

**Tree**

| Key | Action |
|---|---|
| `j` `k` | Move |
| `h` `l` | Collapse, expand |
| `Enter` | Open the table |
| `/` | Filter the tables |
| `r` | Refresh |

**Editor**

| Key | Action |
|---|---|
| `Enter` | Run the statement or selection (normal mode) |
| `F5` | Run all statements |
| `Ctrl-Space` | Autocomplete (insert mode) |
| `Ctrl-S` | Save as a favorite |

**Grid**

| Key | Action |
|---|---|
| `h` `j` `k` `l` | Move |
| `g` `G` | First, last row |
| `n` `p` | Next, previous page |
| `s` / `f` / `/` | Sort / filter / search |
| `t` | Show the table structure |
| `c` | Count the rows exactly |
| `Enter` | View the cell |
| `y` / `Y` / `V` | Copy the cell / copy the row / select rows |

## Edit rows

Open a table and change it in the grid. Nothing is written until you commit.

| Key | Action |
|---|---|
| `e` | Edit the cell |
| `x` | Set the cell to `NULL` |
| `o` / `D` / `d` | Insert / duplicate / delete a row |
| `u` | Undo |
| `w` | Review and commit |

The review shows the exact SQL:

![The review of three pending changes, with the UPDATE and DELETE statements to commit](docs/images/review.png)

If a statement fails, or someone else changed the same values, the whole commit is rolled back and your changes stay pending. See [pending changes](docs/pending-changes.md) for all the rules.

## View JSON

Press `Enter` on a JSON cell to read it formatted, and `/` to search it. In an open table, press `e` to edit it.

![A JSON value, formatted and highlighted in the cell viewer](docs/images/json.png)

## Safety

**Read-only mode** allows only reads. `hord` checks each statement, and PostgreSQL enforces the mode too. See [read-only mode](docs/read-only-mode.md).

**On other connections**, `hord` asks before it runs a dangerous statement, such as `DELETE`, `DROP`, or `UPDATE` without `WHERE`. See [dangerous statements](docs/dangerous-statements.md).

![hord asks for confirmation before it runs a DELETE statement](docs/images/confirm.png)

Know these limits:

- **Read-only mode is not a full barrier.** It cannot stop functions that act outside the transaction, such as `pg_terminate_backend()`. For full protection, connect with a restricted database role.
- **Writes inside a `SELECT` can be lost.** `hord` cannot tell that a function called from a `SELECT` writes data. If such a query returns more than 500 rows and is closed before they all load, its writes are undone. Run it between `BEGIN` and `COMMIT`.
- **Queries are saved as plain text.** The history is in `~/.local/state/hord/history.jsonl`, which only you can read. It leaves out statements that contain the word `PASSWORD`. Favorites are saved exactly as written.

## Other limits

- Results stop at 100,000 rows or 256 MB.
- You need a primary key to edit or delete existing rows.
- The editor does not support every Vim command. For example, `dG` and counts such as `3dd` do nothing.

## Develop

To try `hord` with sample data, create the `hord_dev` database. This **replaces** any existing database with that name:

```sh
psql -d postgres -v ON_ERROR_STOP=1 -f scripts/seed.sql
cargo run --release -- "postgres://$USER@localhost:5432/hord_dev"
```

The tests need a local PostgreSQL server where your role can create databases, and `initdb`, `pg_ctl` and `openssl` on the `PATH`. They create and drop their own databases.

```sh
export TEST_DATABASE_URL="postgres://$USER@localhost:5432/postgres"
cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
```

- [`scripts/tui.sh`](scripts/tui.sh) runs the release build in tmux and captures its screen.
- [`docs/`](docs/) has the terms and rules.
- [`specs/hord-tui/`](specs/hord-tui/README.md) has the design.

## License

[MIT](LICENSE)
