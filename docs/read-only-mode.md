# Read-only mode

- A saved connection or the command line can turn on read-only mode. Nothing turns it off during a session.
- Only `SELECT`, `VALUES`, `TABLE`, `SHOW`, and `EXPLAIN` of those can run. Everything else is blocked, including SQL that hord cannot parse.
- PostgreSQL also enforces the mode, so writes hidden in functions are rejected.
- Row editing is not available.
- Limit: a function with effects outside the transaction, such as `pg_terminate_backend()`, can still run. Only a restricted database role prevents this.
