# Pull requests, releases and migrations

## Pull requests

- One pull request, one change.
- Run `just check` for the server and `just web-check` for the web app: CI runs the same.
- After changing the API or the MCP tools, run `just spec` and, in `web/`, `npm run gen`.
  After changing a query or a migration, run `just prepare`. Commit what they generate.
- Label it with its [area](issues.md#labels-where-it-is) and its [release](#releases).
- If it fixes an issue, say `Fixes #N`.
- To merge it, press *Merge when ready*.

## Releases

Every merge to `main` is a release, `X.Y`. The pull request's label picks the number:

| Label | For | Example |
|---|---|---|
| `release:major` or none | A new feature, or a change to how the app, the API or the MCP tools are meant to work | 8.1 → 9.0 |
| `release:patch` | Anything else: internal changes, CI, docs, and fixes that restore the intended behavior | 8.1 → 8.2 |

## Going back a release

1. In `exchequer-server.container`, set `Image=` to the release, such as
   `ghcr.io/honkeandpastrami/exchequer-server:9.1`, and run
   `systemctl --user daemon-reload`.
2. Run `git fetch --tags && deploy/versions`. Each line is a database version, and the first
   and last releases that work with it.
3. If both releases are on the same line, run
   `systemctl --user restart exchequer-server.service`. If not, [restore](../deploy/README.md#restore)
   a backup with the older release's database version in its name (`v0044`).

If an update failed because of the data, go back, fix the data in the web app, and update
again: set `Image=` back to `latest`, reload and restart.

## Migrations

A migration that touches existing data declares it, before doing it, with functions from
[`0034_migration_audit.sql`](../server/migrations/0034_migration_audit.sql):

```sql
SELECT migration_changes('split', '{category_id}');       -- changes this column
SELECT migration_changes('balance_check', adds => true);  -- adds rows (or deletes => true)
SELECT migration_drops('party', 'note');                  -- before dropping or retyping it
SELECT migration_expects('balances', 'why they change');  -- skips that check
```

- Declare what goes along too: cascades, and the `deleted_row` a delete leaves.
- To cancel the upgrade when the data isn't as expected, `RAISE EXCEPTION`.
- Test it on made-up data through `store::upgrade::run`, as in
  [`tests/it/upgrade.rs`](../server/crates/store/tests/it/upgrade.rs): other ways skip the
  record and the checks.
