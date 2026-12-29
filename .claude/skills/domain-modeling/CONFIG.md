# Domain modeling config

- **Docs root**: `docs/`
- **Glossary**: `docs/glossary.md`
- **Business documents**: `docs/<concept>.md`, one concept per file, kebab-case (for example `docs/pending-changes.md`, `docs/read-only-mode.md`)

## Decision tree

1. Is it the meaning of a canonical term? Put it in `docs/glossary.md`.
2. Is it a business rule, lifecycle or process? Put it in the `docs/<concept>.md` for that concept. Create the file if it does not exist.
3. Is it about how the code works? It does not belong in `docs/`.
