---
status: done
completed: 2026-12-29
depends-on: 04-guard-writes.md
---

# inspect-table-data

**Goal**: find and read data quickly: sort and filter previews, search loaded rows, see a table's structure, and read long text and JSON in a formatted viewer.

## Domain
- **Preview**: the paged rows of one table, which can be sorted and filtered.
- **Result**: the rows of an editor query. It can be searched and viewed, but not sorted or filtered by `hord`.
- **Filter**: an SQL condition typed by the user, without the word `WHERE`.

## Current state
- Spec 02 provides previews, `GridState`, `TableRef` and `ColumnInfo`. Spec 03 provides results with column type names. Spec 04 provides `sql::safety::classify`.
- **Unverified:** where the preview SQL is built; find it in `src/db/`.

## Requirements
1. `s` sorts the preview by the selected column: ascending, then descending, then back to the default order. The header shows the direction. The primary key is added as a tiebreaker so that paging is stable.
2. `f` edits the filter, such as `status = 'paid' AND total > 100`. `Enter` applies it, `Esc` cancels, and applying an empty filter removes it. The active filter stays visible.
3. The filter must parse as exactly one condition. Input that adds another statement or clause, such as `true; DROP TABLE x`, `true ORDER BY 1` or `true --`, is rejected or has no effect outside the condition. The query always runs in a `READ ONLY` transaction.
4. A filter error shows the database message and keeps the typed text for correction and the previous rows on screen.
5. Changing the sort or filter returns to page 1. The exact count (`c`) respects the filter. While a filter is active, the unfiltered estimate is not shown as the total.
6. `/` searches the loaded rows, ignoring case. `n` and `N` move between matches until `Esc`; after that `n` and `p` page again. No match shows a notice.
7. `t` on a preview cycles rows → columns → constraints → foreign keys → indexes. Each view scrolls like the grid, and returning to the rows keeps the position.
   - **Columns**: name, type, nullable, default, primary key, generated or identity
   - **Constraints**: name, kind, definition
   - **Foreign keys**: both directions, with columns, target, and update and delete rules
   - **Indexes**: name, columns or definition, unique, primary, valid
8. `Enter` on a cell opens its full value in a scrollable viewer, for previews and results. `Esc` closes it.
9. JSON (`json` and `jsonb`) shows indented by 2 spaces with syntax highlighting. Formatting keeps key order, duplicate keys and the exact digits of numbers. Other values show as plain text with wrapping, and `NULL` shows as `NULL`.
10. A text column whose value happens to be JSON shows as plain text.
11. A 5 MB JSON value opens and scrolls without a visible freeze.

## Contracts
Provides, in `json`:
- `json::format(&str) -> Result<String, JsonError>` — 2-space indent, changes only whitespace
- `json::tokenize(&str) -> Vec<JsonToken>` — `JsonToken { start: usize, end: usize, kind: JsonTokenKind }` in byte offsets; also works on incomplete JSON
- `json::validate(&str) -> Result<(), JsonError>` — `JsonError { line: usize, column: usize, message: String }`, counted from 1

Uses `GridState`, `TableRef` and `ColumnInfo` from spec 02, and `sql::safety::classify` from spec 04.

## Constraints / Non-goals
- No editing: spec 08 adds it.
- No sorting or filtering of results: the user can change the query.
- `/` does not search rows that are not loaded.

## Architecture decisions
- **JSON is formatted from its tokens, not through parsed values**, because parsing can reorder keys, drop duplicates and change large numbers.
- **The filter is raw SQL**, so the user has the full power of PostgreSQL without a second query language. The parse check and the `READ ONLY` transaction keep it safe.

## References
- `docs/glossary.md`: canonical terms.
- **Example to copy**: the preview commands and grid snapshots from spec 02.
- **Conventions**: the feature README.

## Verification
- **Setup**: `export TEST_DATABASE_URL="postgres://$USER@localhost:5432/postgres"` and `psql -d postgres -v ON_ERROR_STOP=1 -f scripts/seed.sql`
- **Run**:
  ```
  cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
  cargo build --release
  scripts/tui.sh start "postgres://$USER@localhost:5432/hord_dev"
  ```
  Then drive every requirement with `scripts/tui.sh`.
- **Done when**: all commands pass; tests cover filter injection attempts, stable paging with equal sort values, JSON formatting with large numbers and duplicate keys, and the time to format 5 MB of JSON; captured screens show each structure view, a sorted and filtered preview, a filter error, a search and the JSON viewer.
- **Manual check**: the user confirms that the JSON colors are readable in their terminal theme.
