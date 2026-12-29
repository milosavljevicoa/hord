---
status: done
completed: 2026-12-29
depends-on: 01-connect-to-database.md
---

# browse-table-previews

**Goal**: list the schemas and tables of the active database, and show any table's rows in a scrollable, paged grid.

## Domain
- **Tree**: the sidebar list of schemas and tables in the active database.
- **Preview**: the paged rows of one table. Only previews become editable, in spec 08.

## Current state
- Spec 01 provides the layout, both sessions, `App::update`, `DbCommand`, `DbEvent`, `TestDb`, `scripts/seed.sql` and `scripts/tui.sh`.
- **Unverified:** the exact shape of the `AppEvent`, `DbCommand` and `DbEvent` enums; read them in `src/app/` and `src/db/`.

## Requirements
1. The tree shows the active database as its root, then schemas, then tables. It lists ordinary and partitioned tables only.
2. Individual partitions are hidden, because the parent table shows their rows. `pg_catalog`, `information_schema`, `pg_toast` and temporary schemas are hidden.
3. `j`/`k` move, `h`/`l` collapse and expand, `Enter` opens a preview, `r` refreshes the tree and keeps the expanded nodes and the selection where they still exist.
4. `/` in the tree filters by table or schema name, ignoring case, as the user types. Matching tables show under their schemas. `Enter` keeps the filter and returns to the tree; `Esc` clears it.
5. A preview shows 200 rows per page, with column names, ordered by primary key. A table without a primary key has no guaranteed order.
6. `n` and `p` move between pages. On the first or last page they do nothing and do not raise an error.
7. The page position shows an estimated total, such as `1–200 of ~1.2M`. If PostgreSQL has no estimate, it shows `1–200 of ?`. `c` runs an exact count in the background and then shows it without `~`.
8. In the grid, `h`/`j`/`k`/`l` move the selected cell, `g`/`G` go to the first and last loaded row, and the view scrolls both ways. Column headers stay visible.
9. `NULL` looks different from an empty string. Line breaks inside a cell show as a symbol on one line. Wide characters keep columns aligned. Long values are cut with `…`; the full value stays in memory.
10. Every PostgreSQL type shows as PostgreSQL's own text output, including enums, arrays, ranges and extension types.
11. Previews run in a `READ ONLY` transaction on the `Browse` session. `Ctrl-C` cancels a slow preview or count. If the user opens another table while one loads, the late rows of the first never appear.
12. An empty table shows its columns and `0 rows`. A table that was dropped or that the user may not read shows the database error, and the app keeps working.
13. Schema, table and column names are always quoted correctly in generated SQL.

## Contracts
Provides:
- `db::catalog::TableRef { schema: String, name: String }`
- `db::catalog::ColumnInfo { name, type_name, nullable, has_default, is_primary_key, is_generated, is_identity_always }`
- `ui::grid::GridState` — columns, rows as `Vec<Vec<Option<String>>>` (`None` is `NULL`), selected cell and scroll position. It is shared by previews and editor results, so it must not depend on either.

Uses `App::update`, `DbCommand`, `DbEvent`, `SessionKind::Browse`, `DbError` and `TestDb` from spec 01.

## Constraints / Non-goals
- No views, materialized views, foreign tables, functions or sequences in the tree: the user limited it to tables for now.
- No listing of other databases: a PostgreSQL connection reaches exactly one, and the user chose to show only that one. Changing database means reconnecting.
- Sorting, filtering, row search and structure views belong to spec 05. Editing belongs to spec 08.
- Catalog queries may use only columns that exist in PostgreSQL 14.

## Architecture decisions
- **`LIMIT/OFFSET` paging**: simple, and works with any later sort. Very deep pages are slow, which is accepted.
- **Estimated totals**: `count(*)` is slow on large tables, so an exact count runs only on request.
- **Text protocol** (`simple_query`), so that no type needs its own decoder.

## References
- `docs/glossary.md`: canonical terms.
- **Example to copy**: the panels, commands and tests from spec 01.
- **Conventions**: the feature README.

## Verification
- **Setup**: `export TEST_DATABASE_URL="postgres://$USER@localhost:5432/postgres"` and `psql -d postgres -v ON_ERROR_STOP=1 -f scripts/seed.sql`
- **Run**:
  ```
  cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
  cargo build --release
  scripts/tui.sh start "postgres://$USER@localhost:5432/hord_dev"
  ```
  Then drive every requirement with `scripts/tui.sh keys`, `type` and `screen`.
- **Done when**: all commands pass; captured screens show the tree, its filter, paging and an exact count on `events`, `NULL` beside an empty string, wide characters, the empty table, the partitioned table without its partitions, and a permission or dropped-table error.
- **Manual check**: behaviour on PostgreSQL 14 to 17 cannot be proved here, because only version 18.7 is installed. Report it as not tested.
