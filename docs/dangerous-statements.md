# Dangerous statements

hord asks for confirmation before it runs:

- every `DELETE`, `DROP` and `TRUNCATE`, including a `MERGE` that can delete rows
- `ALTER TABLE` that drops something
- `UPDATE` without `WHERE`
- `DO` blocks
- SQL that hord cannot parse

The rule includes statements nested in `WITH`, `EXPLAIN ANALYZE` or `PREPARE`. The default answer is No. A script asks once and lists all its dangerous statements.

Limit: hord cannot detect a write inside a function called from `SELECT`.
