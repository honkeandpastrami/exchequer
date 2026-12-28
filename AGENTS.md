# Working in this repo

`just --list` has the commands. [`docs/ledger.md`](docs/ledger.md) has the accounting rules
the code must follow, and [`docs/deployment.md`](docs/deployment.md) how to open a pull
request.

## Rules

- Money is never a float, in any layer.
- No account numbers, bank data or request bodies in logs.
- The server calls out only because of a request, never on a timer, and only from
  `external-calls`.
- No real household data in the repo, not even anonymized.
- No GPL dependencies.
- Only `web/src/lib/theme/` sets font sizes: 16px and up for titles, 14px and down for
  everything else.

## Writing

This goes for docs, comments, pull requests and text in the app.

- Most changes need no new text in any doc. If one does, change the sentence that's already
  there instead of adding another.
- Write what the reader needs to do or decide. How it works is in the code.
- No history: delete what no longer applies. Git has it.
- Code cites a `.md` file only as a last resort. Say what matters in the comment.
- `deploy/README.md` has only steps an operator takes.
- In the app, state facts, not who should do or ask what.
