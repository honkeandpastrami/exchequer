# <img src="web/static/logo.png" alt="" width="40" align="top"> Exchequer

A self-hosted accounting app for households that bank in the US: import the CSV and
OFX/QFX/QBO files your banks export, label each transaction by who it was for, and settle up
between each person and the household's shared money every month.

- A Rust REST server over PostgreSQL. It runs no cron jobs and does nothing until a request
  arrives.
- Accounts hold several currencies and securities at once, with exact decimal arithmetic
  everywhere (no floating point).
- A SvelteKit web app, on a client generated from the OpenAPI spec.
- An MCP server, so AI agents can answer questions from the live data and prepare changes for you to commit.

**Docs:** [how the ledger works](docs/ledger.md), [running a server](deploy/README.md), and
the rest in [`docs/`](docs).

## License

BSD-2-Clause. See [LICENSE](LICENSE).
