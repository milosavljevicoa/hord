# Glossary

| Term | Meaning |
|---|---|
| **Connection** | A named or URL-based set of details for reaching one PostgreSQL database. |
| **Active database** | The database that the current connection reaches. The tree and the editor both use it. |
| **Preview** | The paged, sortable and filterable rows of one table. A preview is editable. |
| **Result** | The rows returned by a query typed in the editor. A result is read-only. |
| **Paused query** | A query from the editor whose remaining rows are still on the server, waiting for the user to scroll. |
| **Pending change** | A row insert, edit or delete that has not been sent to the database. |
| **Commit** | Sending all pending changes to the database in one transaction. |
| **Favorite** | A query that the user saved under a name. |
| **Tree** | The sidebar list of schemas and tables in the active database. |
| **Read-only mode** | A state of a connection in which hord blocks all writes. |
| **Dangerous statement** | A statement that hord runs only after the user confirms it. |
| **History** | The record of statements that the user ran from the editor. |
