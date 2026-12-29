---
status: done
completed: 2026-12-29
depends-on: 06-assist-sql-editing.md
---

# recall-queries

**Goal**: find and reuse earlier queries through an automatic history and named favorites.

## Domain
- **History**: the record of statements that the user ran from the editor.
- **Favorite**: a query that the user saved under a name.

## Current state
- Spec 03 runs editor statements and knows their status, rows and time. Spec 01 handles the config folder and the `XDG_*` variables.
- **Unverified:** where the config path is built; reuse it from `src/config/`.

## Requirements
1. Each statement that runs from the editor adds one line to `~/.local/state/hord/history.jsonl` (`XDG_STATE_HOME` replaces `~/.local/state` when set). The format is exactly:
   ```json
   {"at":"2026-12-28T16:42:00Z","connection":"prod","database":"app","sql":"SELECT * FROM users","status":"ok","rows":42,"ms":18}
   ```
2. `status` is `ok`, `error` or `cancelled`. `at` is UTC. `rows` is the number affected or loaded when the entry is written. For URL connections, `connection` is `host:port`, never the URL.
3. Statements that were blocked or declined are not recorded. Neither are previews, tree queries or row commits.
4. A statement containing `PASSWORD`, in any case, is not recorded.
5. Only the user can read or write the file (mode `0600`). It keeps the last 5,000 entries.
6. Two `hord` processes running at once do not corrupt the file. A line that cannot be read is skipped.
7. `Ctrl-O` opens the history, newest first, with search. `Enter` loads the entry into the editor **without running it**.
8. `Ctrl-S` in the editor asks for a name and saves the selection, or else the whole buffer, as a favorite. Saving under an existing name asks before overwriting. An empty name or empty query is refused.
9. Favorites are shared by all connections and stored in `~/.config/hord/favorites.toml`:
   ```toml
   [favorites."active users"]
   sql = "SELECT * FROM users WHERE active"
   ```
10. `Ctrl-F` opens the favorites, with search. `Enter` loads one without running it. `d` deletes one after a confirmation. In both lists, `/` starts the search, so that `d` and the movement keys work outside it.
11. Loading an entry replaces the editor text, and the editor's undo brings the old text back.
12. If either file cannot be read or written, `hord` shows an error and queries still work. An invalid favorites file is never overwritten.

## Contracts
Files: the two formats above.

## Constraints / Non-goals
- No history for each connection separately, and no sync.
- Writing history must not delay queries or the interface.

## Architecture decisions
- **JSON Lines for history**: adding a line is cheap, and one bad line does not spoil the rest.
- **TOML for favorites**, so that users can edit them by hand, like the connections file. Keep hand-made comments when saving.

## References
- `docs/glossary.md`: canonical terms.
- **Example to copy**: the connection picker from spec 01 for lists, and the prompt from spec 04 for confirmations.
- **Conventions**: the feature README. The code goes in `src/store/`.

## Verification
- **Setup**: `export TEST_DATABASE_URL="postgres://$USER@localhost:5432/postgres"` and `psql -d postgres -v ON_ERROR_STOP=1 -f scripts/seed.sql`
- **Run**:
  ```
  cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
  cargo build --release
  scripts/tui.sh start "postgres://$USER@localhost:5432/hord_dev"
  ```
  Then drive every requirement with `scripts/tui.sh`, and inspect both files in its temporary folder.
- **Done when**: all commands pass; tests cover the exact line format, all three statuses, the `PASSWORD` rule, the 5,000 limit, file mode, two writers at once, and unreadable files; captured screens show both lists and a loaded entry that did not run; the user's real config and state folders are unchanged.
- **Manual check**: none.
