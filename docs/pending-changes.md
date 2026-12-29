# Pending changes

- Only a preview can hold pending changes. A result cannot be edited.
- Rows can be edited or deleted only when the table has a primary key. Rows can be inserted into any table.
- Pending changes belong to one table. They survive paging, sorting and filtering.
- Before the user opens another table, reconnects or quits, hord asks whether to commit, discard or stay.
- Pending changes are kept in memory only. They survive a lost connection, but not a crash.
- A duplicated row resets its primary key to the default, or leaves it blank when there is no default.

## Commit

- The user reviews the generated SQL before a commit.
- A commit is one transaction. An update also checks the old values of the edited columns.
- If a statement fails, or does not affect exactly one row, the whole commit rolls back and the pending changes stay.
