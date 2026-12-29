---
status: done
completed: 2026-12-29
depends-on: 03-run-editor-queries.md
---

# guard-writes

**Goal**: block all writes on read-only connections, and ask before running a statement that can destroy data.

## Domain
- **Read-only mode**: a state of a connection in which `hord` blocks all writes.
- **Dangerous statement**: a statement that runs only after the user confirms it.

## Current state
- Spec 01 parses `read_only` and `--read-only`, but refuses to open such connections. This spec replaces that refusal.
- Spec 03 runs editor statements and provides `sql::split_statements`.
- `pg_query::parse(sql, pg_query::ParserOptions::default())` was tried. It finds a `DELETE` inside `WITH` and `EXPLAIN ANALYZE` through `dml_tables()`, although `statement_types()` then shows only the outer statement. It sees nothing inside `DO $$…$$` or a called function, and returns an error for invalid SQL.
- On PostgreSQL 18.7, `BEGIN READ WRITE` worked in a session with `default_transaction_read_only = on`. Inside a `READ ONLY` transaction, switching to read-write failed after the first query, but **worked before it**.

## Requirements
Read-only mode:
1. Read-only connections open, and the status bar always shows `READ-ONLY`.
2. The mode is on if the saved connection or `--read-only` asks for it. Nothing turns it off during a session.
3. Only `SELECT`, `VALUES`, `TABLE`, `SHOW`, and `EXPLAIN` of those may run. Everything else is blocked, including `SELECT … INTO`, writes nested in `WITH` or `EXPLAIN ANALYZE`, `DO`, `SET`, `BEGIN`, `COPY`, `CALL` and SQL that cannot be parsed.
4. If any statement in a script is blocked, none of the script runs. The message names the statement and the reason.
5. Each allowed statement runs in its own `READ ONLY` transaction, sent by `hord` as separate messages. PostgreSQL therefore also rejects writes hidden in functions, and that error is shown like any other.
6. Streaming, pausing and cancelling results still work.

Confirmation, when not read-only:
7. `hord` asks before running:
   - every `DELETE` (with or without `WHERE`), `DROP` and `TRUNCATE`
   - `ALTER TABLE` that drops something
   - `UPDATE` without `WHERE`
   - `DO` blocks
   - SQL that cannot be parsed, showing the parser's error
8. Rule 7 includes statements nested in `WITH`, `EXPLAIN ANALYZE` or `PREPARE`.
9. The prompt shows the statement and the reason. `y` runs it. The default is No: `Enter`, `Esc` and `n` run nothing.
10. A script asks once, listing all of its dangerous statements. Declining runs none of the script.
11. An `UPDATE` with `WHERE`, an `INSERT` and plain reads do not ask.

## Contracts
Provides:
- `sql::safety::classify(&str) -> Safety` for one statement
- `Safety { read_only_allowed: bool, dangers: Vec<Danger> }` — `Danger` has a user-facing reason

Uses `sql::split_statements` from spec 03 and `config::ConnectionSpec.read_only` from spec 01.

## Constraints / Non-goals
- **Known limits, not bugs**: a function with effects outside the transaction, such as `pg_terminate_backend()`, still runs in read-only mode; only a restricted database role prevents that. A write inside a function called from `SELECT` gets no confirmation.
- Do not rely on `default_transaction_read_only` alone, because typed SQL can undo it.

## Architecture decisions
- **An allowlist, not a blocklist**, so that an unknown statement is blocked, not run.
- **Two layers**, because the parser cannot see into functions, and the PostgreSQL mode alone can be switched off by typed SQL.
- **`pg_query`, not `sqlparser`**: it is PostgreSQL's own parser, and a missed `DELETE` is the worst failure here. The cost is a C toolchain and slower builds.

## References
- `docs/read-only-mode.md` and `docs/dangerous-statements.md`: the business rules.
- **Example to copy**: the open-transaction prompt from spec 03.
- **Conventions**: the feature README.

## Verification
- **Setup**: `export TEST_DATABASE_URL="postgres://$USER@localhost:5432/postgres"` and `psql -d postgres -v ON_ERROR_STOP=1 -f scripts/seed.sql`
- **Run**:
  ```
  cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
  cargo build --release
  scripts/tui.sh start "postgres://$USER@localhost:5432/hord_dev" --read-only
  ```
  Then repeat without `--read-only`.
- **Done when**: all commands pass; a table-driven test covers every statement kind named above, including nested ones; an integration test proves that a function that writes is rejected in read-only mode, and that `set_config('transaction_read_only', 'off', false)` does not let a later statement write; captured screens show the `READ-ONLY` mark, a blocked statement, and a prompt declined and accepted, with row counts proving that declining changed nothing.
- **Manual check**: none.
