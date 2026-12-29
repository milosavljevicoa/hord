---
status: done
completed: 2026-12-29
depends-on: 05-inspect-table-data.md
---

# assist-sql-editing

**Goal**: make SQL faster to write, with syntax highlighting and autocomplete for keywords, tables and columns.

## Current state
- Spec 03 provides the `edtui` editor and `sql::split_statements`. Spec 02 loads schemas and tables and provides `TableRef` and `ColumnInfo`. Spec 05 has a JSON tokenizer in `json`.
- `edtui` 0.11.11 accepts highlight ranges through `EditorState::set_highlights` (`src/state.rs:215`), with an **inclusive** end position (`src/state/highlight.rs:12`), and gives the popup position through `cursor_screen_position()` (`src/state.rs:175`).

## Requirements
1. The editor highlights keywords, strings, numbers, comments, quoted names and operators, and updates as the user types.
2. Highlighting works on incomplete SQL: an unclosed string or comment colors to the end of the text and causes no error. Dollar quotes, `E''` strings and nested comments are recognised.
3. Highlighting stays correct on lines with wide characters. Typing in a 5,000-line buffer has no visible delay.
4. `Ctrl-Space` in insert mode opens suggestions at the cursor. The popup stays on screen near the edges. With no suggestions, it does not open.
5. Suggestions include keywords, schemas, tables and columns, ranked by context:
   - after `FROM`, `JOIN`, `UPDATE` or `INTO`: tables and schemas first
   - after `schema.`: only tables in that schema
   - after `table.` or an alias and a dot: only that table's columns
   - elsewhere: columns of the tables in the current statement first, then keywords
6. Typing narrows the list, ignoring case. `Ctrl-n`/`Ctrl-p` or the arrow keys move, `Tab` or `Enter` accepts, and `Esc` closes the popup without leaving insert mode.
7. Accepting replaces the partly typed word, and adds quotes when a name needs them, such as `"Odd Name"`.
8. No suggestions appear inside strings or comments.
9. Suggestions never block typing. Names load in the background on the `Browse` session and refresh when the tree refreshes with `r`. If loading fails, keywords still work.

## Contracts
Provides `sql::lexer::tokenize(&str) -> Vec<SqlToken>`, with `SqlToken { start: usize, end: usize, kind: SqlTokenKind }` in byte offsets.

Uses `sql::split_statements` from spec 03, and `TableRef` and `ColumnInfo` from spec 02.

## Constraints / Non-goals
- No suggestions for functions, and no popup that opens by itself: only `Ctrl-Space` opens it.
- No themes: use the terminal's standard 16 colors.

## Architecture decisions
- **Our own lexer, not `pg_query`**: its scanner fails on an unclosed string (tried), and highlighting must handle half-typed SQL.
- **Not `syntect`**, for startup speed. Keep it disabled in `edtui`.

## References
- **Example to copy**: `json::tokenize` from spec 05 for the shape of a tokenizer and its tests.
- **Conventions**: the feature README.

## Verification
- **Setup**: `export TEST_DATABASE_URL="postgres://$USER@localhost:5432/postgres"` and `psql -d postgres -v ON_ERROR_STOP=1 -f scripts/seed.sql`
- **Run**:
  ```
  cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
  cargo build --release
  scripts/tui.sh start "postgres://$USER@localhost:5432/hord_dev"
  ```
  Then drive every requirement with `scripts/tui.sh`. `tmux capture-pane -e` keeps color codes.
- **Done when**: all commands pass; tests cover each context in requirement 5, incomplete SQL, wide characters, and the time to highlight 5,000 lines; captured screens show highlighting and accepted suggestions, including an alias and a quoted name.
- **Manual check**: the user confirms that `Ctrl-Space` reaches `hord` in their terminal, since macOS can reserve it for switching input sources, and that the colors are readable.
