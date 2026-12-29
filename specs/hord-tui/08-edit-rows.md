---
status: done
completed: 2026-12-29
depends-on: 07-recall-queries.md
---

# edit-rows

**Goal**: change table rows in the grid safely: collect edits, review the exact SQL, and commit it in one transaction. Also edit JSON with highlighting, and copy cells and rows.

## Domain
- **Pending change**: a row insert, edit or delete that has not been sent to the database.
- **Commit**: sending all pending changes in one transaction.
- **Preview** / **Result**: table rows, which are editable / editor query rows, which are not.

## Current state
- Spec 02 provides previews, `GridState` and `ColumnInfo`. Spec 04 provides read-only mode. Spec 05 provides the viewer and `json::{format, tokenize, validate}`. Spec 03 has the `edtui` setup, including modes and key bindings.
- `edtui` takes a custom clipboard through `EditorState::set_clipboard` and `ClipboardTrait` (`src/state.rs:149`, `src/clipboard.rs:54`). Its own `arboard` feature is off.

## Requirements
Editing:
1. In a preview, `e` edits the cell, `o` inserts a row, `D` duplicates the row, `d` deletes it, `x` sets the cell to `NULL`, and `u` undoes the latest pending change. In the cell editor, `Ctrl-S` saves, and `Esc` in normal mode cancels.
2. Editing a result, or anything in read-only mode, shows why it is not possible.
3. Rows can be edited, duplicated or deleted only if the table has a **primary key**. Without one, only `o` works, and the message explains why. Primary keys with several columns work.
4. Generated columns and `GENERATED ALWAYS` identity columns cannot be edited. `x` on a `NOT NULL` column is refused.
5. New, edited and deleted rows are colored and marked `+`, `~` and `-`. New rows stay visible on every page.
6. A duplicated row resets its primary key columns to their default, or leaves them blank if there is none. Blank primary key columns must be filled before the commit.
7. Deleting a new row removes that pending change. Deleting an edited row leaves only the delete. An edit that restores the original value removes the pending change.
8. `NULL`, an empty string and an unset column look different from each other.
9. Pending changes belong to one table and survive paging, sorting, filtering and a lost connection. Opening another table, reconnecting by choice or quitting asks to commit, discard or stay. They are kept in memory only.

Commit:
10. `w` shows the exact SQL that will run, in this form. `y` commits, and `Esc` returns with nothing sent.
    ```sql
    BEGIN;
    UPDATE "public"."users" SET "email" = 'new@x.com' WHERE "id" = '42' AND "email" = 'old@x.com';
    INSERT INTO "public"."users" ("email", "name") VALUES ('a@x.com', NULL);
    DELETE FROM "public"."users" WHERE "id" = '43';
    COMMIT;
    ```
11. Statements follow the order in which the user first made the changes. There is one statement for each row.
12. An `UPDATE` finds the row by its original primary key and also checks the old value of each edited column. An old `NULL` uses `IS NULL`. Types without an equality operator, such as `json`, compare as text: `"payload"::text = '…'`.
13. Unset columns are left out of an `INSERT`. A row with none set uses `DEFAULT VALUES`.
14. If a statement fails, or affects anything other than exactly one row, the whole commit rolls back and all pending changes stay. The message shows the statement, and for zero rows it says that the row was changed or deleted by someone else.
15. If the connection drops while `COMMIT` is being sent, the message says that the outcome is unknown. Pending changes stay, and nothing is retried automatically.
16. A commit runs in the background on the `Browse` session, and `Ctrl-C` cancels and rolls it back. After success, pending changes are cleared, the preview reloads, and the status bar shows the rows affected.
17. Quotes, backslashes, line breaks and names that need quoting are written correctly.

JSON and long text:
18. `e` in the viewer, or on a JSON or multi-line cell, opens the value in the Vim editor. JSON opens indented by 2 spaces and is highlighted while typing.
19. Invalid JSON cannot be saved. The error shows its line and column, and the text is kept.
20. Closing without changing the text creates no pending change, even though the text was reformatted for display. JSON `null` and SQL `NULL` are kept apart.

Clipboard:
21. `y` copies the cell as raw text. `Y` copies the row. `V` selects rows with `j`/`k`, then `y` or `Y` copies them. This works for previews and results.
22. Rows are copied as tab-separated values with a header line. A value with a tab, quote or line break is quoted the way spreadsheets expect. `NULL` is copied as empty.
23. Copying uses the system clipboard. Over SSH, or if the system clipboard fails, it uses the terminal's OSC 52 sequence. The status bar says what was copied. The editors use the same clipboard.

## Contracts
Uses `GridState`, `TableRef` and `ColumnInfo` from spec 02; `json::{format, tokenize, validate}` from spec 05; and `SessionKind::Browse` from spec 01.

## Constraints / Non-goals
- **Primary key only.** The user rejected unique indexes as a way to identify rows. Do not use `ctid`, which changes when a row is updated.
- Pending changes never cover more than one table.
- No second confirmation for deletes here: the review screen is the confirmation.
- No export to files.

## Architecture decisions
- **Checking old values** prevents silently overwriting another person's change, without holding locks while the user edits.
- **The reviewed SQL is the SQL that runs**, generated once, so that the review can be trusted. Values are quoted literals that PostgreSQL converts to the column type. Set `standard_conforming_strings = on` for the session so that backslashes are literal.

## References
- `docs/pending-changes.md`: the business rules.
- **Example to copy**: the prompt from spec 04, and the editor setup from spec 03.
- **Conventions**: the feature README. SQL generation goes in `src/sql/`.

## Verification
- **Setup**: `export TEST_DATABASE_URL="postgres://$USER@localhost:5432/postgres"` and `psql -d postgres -v ON_ERROR_STOP=1 -f scripts/seed.sql`
- **Run**:
  ```
  cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
  cargo build --release
  scripts/tui.sh start "postgres://$USER@localhost:5432/hord_dev"
  ```
  Then drive every requirement with `scripts/tui.sh`, and check the stored rows with `psql -d hord_dev`.
- **Done when**: all commands pass; a snapshot test fixes the SQL format; integration tests cover a conflicting change from a second connection, rollback after a failed statement, two-column keys, `json`, special characters, and a table without a primary key; captured screens show marked rows, the review, a conflict, invalid JSON and a successful commit; `psql` confirms the data.
- **Manual check**: the user pastes copied rows into a spreadsheet, and copies once over SSH in a terminal that supports OSC 52.
