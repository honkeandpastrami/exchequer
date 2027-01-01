# Working in this repo

`just --list` has the commands. [`docs/ledger.md`](docs/ledger.md) has the accounting rules
the code must follow.

## Rules

- Money is never a float, in any layer.
- No account numbers, bank data or request bodies in logs.
- The server calls out only because of a request, never on a timer, and only from
  `external-calls`.
- No real household data in the repo, not even anonymized.
- No GPL dependencies.
- Only `web/src/lib/theme/` sets font sizes: 16px and up for titles, 14px and down for
  everything else.
- Every button is `web/src/lib/components/Button.svelte`. If a button needs something it
  can't do, change it there, for all of them.
- Every merge to `main` is a release. Every pull request needs a label: `release:major` if
  it adds a feature or changes how the app, the API or the MCP tools are meant to work, else
  `release:patch`.
- A migration declares what it changes in existing data, with the functions in
  `0034_migration_audit.sql`. Test it through `store::upgrade::run`.

## Writing

- A doc says only what someone must do or decide, and can't learn from the app or the code.
- No history, in docs or comments: delete what no longer applies. Git has it.
- Code cites a `.md` file only as a last resort. Say what matters in the comment.
- In the app, state facts, not who should do or ask what.
