# exchequer

Exchequer's command line.

## Install

- Debian 13 or newer: add the [apt repository](https://github.com/honkeandpastrami/debian-repo),
  then `sudo apt install exchequer-cli`.
- macOS: `brew install honkeandpastrami/tap/exchequer-cli`.
- Anywhere else, from a checkout: `uv tool install ./python/cli`.

## Use

```sh
cd python
uv run exchequer login [--days 90]         # sign in through the web app; writes the token file
uv run exchequer sessions list            # who is signed in, with what, from where
uv run exchequer sessions sign-out ID
uv run exchequer tokens list [--all]       # scripts' tokens: whose, created, last used, expires
uv run exchequer tokens create NAME --days N   # a script's token, printed once
uv run exchequer tokens revoke NAME
uv run exchequer revoke-all                # the kill switch: everyone signed out, every token
uv run exchequer import FILE...            # upload, review, commit bank files
uv run exchequer import FILE... --yes      # take every default, no questions
uv run exchequer checks [--all]            # balance checks not resolved (--all: every one)
uv run exchequer reconcile [--undo] ID     # adjust the ledger to an open check's bank figure
uv run exchequer rules edit -m "why"       # edit the rules script in $EDITOR, upload on save
uv run exchequer rules log                 # its versions; also show, upload, diff, rollback
uv run exchequer rules dry-run --month 2026-09 [--file candidate.rhai]
```

It reads the server and token from `EXCHEQUER_URL` and `EXCHEQUER_TOKEN_FILE`, else from
`~/.config/exchequer/config.toml`:

```toml
url = "https://example.com/exchequer"
token_file = "~/.config/exchequer/token"   # a file holding only the token
```

`exchequer login` fills the token file: approve its code in the web app, signed in with your
passkey. The token is the CLI's own, works for `--days`, is revocable on its own, and is
never printed.
