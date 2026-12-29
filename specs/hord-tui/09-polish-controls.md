---
status: done
completed: 2026-12-29
depends-on: 08-edit-rows.md
---

# polish-controls

**Goal**: make `hord` easy to learn and comfortable to use, with help for each panel and basic mouse support, and prove the speed and memory targets on the finished app.

## Current state
- Specs 01–08 provide all panels, popups and keys. `edtui` is built with `mouse-support`.
- **Unverified:** where keys are handled; look in `src/app/`.

## Requirements
1. `?` shows the shortcuts of the current panel or popup, plus the general ones. `?` or `Esc` closes it, and it scrolls when it does not fit. While typing text, `?` is a normal character.
2. Help text and status bar hints come from the same key definitions that handle input, so they cannot disagree. A test fails if a key has no help text.
3. Hints in the status bar match the focused panel and state, and are shortened on narrow screens.
4. The final keys are:

   | Where | Keys |
   |---|---|
   | Outside typing | `1` `2` `3` panels, `?` help, `q` quit (not while the help, the viewer or another popup is open), `Ctrl-C` cancel, `R` reconnect after a lost connection |
   | Tree | `j`/`k` move, `h`/`l` collapse/expand, `Enter` preview, `/` filter, `r` refresh |
   | Editor | `Enter` run statement (normal) or selection (visual), `F5` run buffer, `Ctrl-Space` autocomplete, `Ctrl-O` history, `Ctrl-F` favorites, `Ctrl-S` save favorite |
   | Grid | `h` `j` `k` `l`, `g`/`G`, `n`/`p` page, `s` sort, `f` filter, `/` search, `t` structure views, `c` exact count, `Enter` viewer |
   | Grid editing | `e` edit, `o` insert, `D` duplicate, `d` delete, `x` NULL, `u` undo, `w` review and commit |
   | Copy | `y` cell, `Y` row, `V` select rows |

5. A click focuses a panel and selects the tree node, editor position or grid cell under the pointer. A click on a tree node's arrow expands or collapses it. The wheel scrolls the panel under the pointer.
6. While a popup is open, the mouse affects only the popup. A click never confirms a dangerous statement or a commit.
7. Mouse capture is turned off on exit and after a panic.
8. In the finished release build, the picker appears in under 100 ms, and a query returning 10 million rows stays under 400 MB.

## Constraints / Non-goals
- No custom keys and no themes. No dragging, resizing or context menus.
- Do not add `Tab` for changing panel: the user removed it.

## References
- **Example to copy**: the popups from specs 04 and 05.
- **Conventions**: the feature README.

## Verification
- **Setup**: `export TEST_DATABASE_URL="postgres://$USER@localhost:5432/postgres"` and `psql -d postgres -v ON_ERROR_STOP=1 -f scripts/seed.sql`
- **Run**:
  ```
  cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
  cargo build --release
  scripts/tui.sh start "postgres://$USER@localhost:5432/hord_dev"
  ```
  Then, with `scripts/tui.sh`, try **every key in the table above** as one full pass over the finished app. For memory, run `select g, repeat('x', 200) from generate_series(1, 10000000) g`, scroll until loading stops, and read `ps -o rss=`.
- **Done when**: all commands pass; mouse tests send `crossterm` mouse events to `App::update` and check focus, selection and scrolling; captured screens show help for each panel; the measured time and memory are reported and meet the targets; every key in the table was tried, and any failure is reported.
- **Manual check**: the user clicks and scrolls once in their own terminal.
