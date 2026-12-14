"""`exchequer`: the command line (design §16.2)."""

from __future__ import annotations

import argparse
import datetime
import os
import socket
import sys
import webbrowser
from collections.abc import Callable, Sequence
from importlib.metadata import version
from pathlib import Path
from typing import Any

from exchequer_cli import checks, config, tokens
from exchequer_cli.imports import ApiError, Importer
from exchequer_cli.login import login as sign_in
from exchequer_cli.prices import refresh
from exchequer_cli.rules import Rules, error_lines, month_range
from exchequer_sdk import AuthenticatedClient, Client
from exchequer_sdk.models import RefreshRequest, RuleScript
from exchequer_sdk.types import UNSET

# What the server's sessions show this CLI as (`exchequer sessions list`);
# the SDK adds the host.
AGENT = {"User-Agent": f"exchequer-cli/{version('exchequer-cli')}"}


def _client(cfg: config.Config, **more: Any) -> AuthenticatedClient:
    return AuthenticatedClient(base_url=cfg.url, token=cfg.token(), headers=AGENT, **more)


def _err(text: str) -> None:
    print(text, file=sys.stderr)


def _ask(prompt: str, default: str | None = None) -> str:
    """A line from the terminal; `default` if it's empty. Ctrl-D or Ctrl-C
    ends the command (main)."""
    shown = f"{prompt} [{default}]: " if default else f"{prompt}: "
    while True:
        answer = input(shown)
        if answer:
            return answer
        if default is not None:
            return default


def confirm(prompt: str, default: bool = False) -> bool:
    while True:
        answer = _ask(f"{prompt} [{'Y/n' if default else 'y/N'}]", "").strip().lower()
        if not answer:
            return default
        if answer in ("y", "yes"):
            return True
        if answer in ("n", "no"):
            return False
        _err("Error: answer y or n.")


class TerminalUi:
    def say(self, text: str) -> None:
        print(text)

    def choose(self, prompt: str, options: list[str]) -> int | None:
        print(prompt)
        for i, o in enumerate(options, 1):
            print(f"    {i:>2}. {o}")
        print("     0. none of these (leave it staged)")
        while True:
            answer = _ask("  Number")
            try:
                n = int(answer)
            except ValueError:
                _err(f"Error: {answer!r} is not a number.")
                continue
            if n == 0:
                return None
            if 1 <= n <= len(options):
                return n - 1

    def confirm(self, prompt: str, default: bool) -> bool:
        return confirm(prompt, default)

    def key(self, prompt: str, keys: str, default: str) -> str:
        while True:
            k = _ask(prompt, default).strip().lower()
            if len(k) == 1 and k in keys:
                return k


def _file(text: str) -> Path:
    """An argument that must name a readable file."""
    p = Path(text)
    if not p.is_file():
        raise argparse.ArgumentTypeError(f"{text!r} is not a file")
    if not os.access(p, os.R_OK):
        raise argparse.ArgumentTypeError(f"{text!r} is not readable")
    return p


def _calling(run: Callable[[], int]) -> int:
    """`run`'s exit code; 2 for a configuration or server error."""
    try:
        return run()
    except (config.ConfigError, ApiError) as e:
        _err(f"error: {e}")
        return 2


def login(a: argparse.Namespace) -> int:
    def run() -> int:
        cfg = config.load()
        with Client(base_url=cfg.url, headers=AGENT) as client:
            return sign_in(
                client,
                cfg.url,
                cfg.token_file,
                name=a.name or f"cli on {socket.gethostname().split('.')[0]}",
                days=a.days,
                say=print,
                open_url=webbrowser.open,
            )

    return _calling(run)


def import_(a: argparse.Namespace) -> int:
    def run() -> int:
        cfg = config.load()
        with _client(cfg, timeout=None) as client:
            return Importer(client, TerminalUi(), yes=a.yes).run(a.files, a.account)

    return _calling(run)


def _rules(run: Callable[[Rules], int]) -> int:
    def call() -> int:
        cfg = config.load()
        with _client(cfg, timeout=None) as client:
            return run(Rules(client, print))

    return _calling(call)


def _print(lines: list[str]) -> int:
    for line in lines:
        print(line)
    return 0


def rules_upload(a: argparse.Namespace) -> int:
    def run(r: Rules) -> int:
        _, expected = r.active()
        result = r.upload(a.file.read_text(), a.note, expected)
        if isinstance(result, RuleScript):
            print(f"v{result.version} is active")
            return 0
        _print(["refused:", *error_lines(result)])
        return 1

    return _rules(run)


def rules_dry_run(a: argparse.Namespace) -> int:
    def run(r: Rules) -> int:
        if a.month:
            first, last = month_range(a.month)
        elif a.start and a.end:
            first = datetime.date.fromisoformat(a.start)
            last = datetime.date.fromisoformat(a.end)
        else:
            raise ApiError(0, "give --month, or --from and --to")
        code, lines = r.dry_run(first, last, a.file.read_text() if a.file else None)
        _print(lines)
        return code

    return _rules(run)


def prices_refresh(a: argparse.Namespace) -> int:
    try:
        cfg = config.load()
        body = RefreshRequest(
            value_in=a.value_in,
            from_=datetime.date.fromisoformat(a.start) if a.start else UNSET,
            to=datetime.date.fromisoformat(a.end) if a.end else UNSET,
        )
        with _client(cfg, timeout=None) as client:
            r = refresh(client, body)
    except (config.ConfigError, ApiError, ValueError) as e:
        _err(f"error: {e}")
        return 2
    sources = ", ".join(r.sources) or "none configured"
    print(f"{r.stored} prices stored (sources: {sources})")
    for e in r.errors:
        print(f"  {e}")
    return 1 if r.errors and not r.stored else 0


def _signed_in(run: Callable[[AuthenticatedClient], int]) -> int:
    def call() -> int:
        cfg = config.load()
        with _client(cfg) as client:
            return run(client)

    return _calling(call)


def tokens_create(a: argparse.Namespace) -> int:
    def run(c: AuthenticatedClient) -> int:
        t = tokens.create(c, a.name, a.days)
        _err(f"Expires {t.expires_at.astimezone():%Y-%m-%d %H:%M}; shown once:")
        print(t.token)
        return 0

    return _signed_in(run)


def tokens_revoke(a: argparse.Namespace) -> int:
    def run(c: AuthenticatedClient) -> int:
        print(f"Revoked {tokens.revoke(c, a.token).name}.")
        return 0

    return _signed_in(run)


def sessions_sign_out(a: argparse.Namespace) -> int:
    def run(c: AuthenticatedClient) -> int:
        s = tokens.find_session(c, a.session)
        others = tokens.others_on_token(c, s)
        if others and not a.yes:
            also = ", ".join(tokens.short(o) for o in others)
            if not confirm(f"Its token is shared: {also} sign out too. Go on?"):
                return 1
        tokens.sign_out(c, s)
        print(f"Signed out {tokens.short(s)}.")
        return 0

    return _signed_in(run)


def revoke_all(a: argparse.Namespace) -> int:
    if not a.yes and not confirm(
        "Sign everyone out and revoke all tokens? Every browser, CLI and script "
        "stops working, this one too; passkeys still sign in."
    ):
        return 1

    def run(c: AuthenticatedClient) -> int:
        n = tokens.revoke_all(c)
        print(f"Revoked {n} tokens. Run exchequer login to sign this CLI in again.")
        return 0

    return _signed_in(run)


def _group(parent: Any, name: str, help: str) -> Any:
    """A command with subcommands of its own; alone, it prints its help."""
    p = parent.add_parser(name, help=help, description=help)
    p.set_defaults(run=lambda _: _usage(p))
    return p.add_subparsers(title="commands", metavar="COMMAND")


def _command(
    parent: Any, name: str, run: Callable[[argparse.Namespace], int], help: str
) -> argparse.ArgumentParser:
    p = parent.add_parser(name, help=help, description=help)
    p.set_defaults(run=run)
    return p


def _usage(p: argparse.ArgumentParser) -> int:
    p.print_help()
    return 2


def parser() -> argparse.ArgumentParser:
    app = argparse.ArgumentParser(prog="exchequer", description="Exchequer, from the command line.")
    app.add_argument("--version", action="version", version=version("exchequer-cli"))
    app.set_defaults(run=lambda _: _usage(app))
    commands = app.add_subparsers(title="commands", metavar="COMMAND")

    p = _command(
        commands,
        "login",
        login,
        "Sign in through the web app: approve a code, and the token file is written.",
    )
    p.add_argument("--name", help="What the approver sees; default `cli on <host>`.")
    p.add_argument("--days", type=int, default=90, help="How many days the token works, 1-365.")

    p = _command(
        commands,
        "import",
        import_,
        "Upload bank files (OFX, QFX, QBO, CSV), review them, and commit.",
    )
    p.add_argument("files", nargs="+", type=_file, metavar="FILE")
    p.add_argument(
        "--account", help="The account the files are for, as `Owner · Name`, if they don't say."
    )
    p.add_argument("--yes", "-y", action="store_true", help="Take every default; ask nothing.")

    rules = _group(commands, "rules", "The rules script: suggestions you write (docs/ai.md).")

    def note(p: argparse.ArgumentParser) -> None:
        p.add_argument("--note", "-m", help="Why, like a commit message.")

    p = _command(
        rules, "show", lambda a: _rules(lambda r: _print([r.show(a.version)])), "Print the script."
    )
    p.add_argument("version", nargs="?", type=int, help="A version; the active one if omitted.")
    p = _command(
        rules,
        "edit",
        lambda a: _rules(lambda r: r.edit(a.note)),
        "Edit the active script in $EDITOR; upload it on save. A refused script "
        "is reopened at its first error.",
    )
    note(p)
    p = _command(rules, "upload", rules_upload, "Upload a file as the new version.")
    p.add_argument("file", type=_file)
    note(p)
    _command(
        rules,
        "log",
        lambda _: _rules(lambda r: _print(r.log())),
        "List the versions, newest (the active one) first.",
    )
    p = _command(
        rules,
        "diff",
        lambda a: _rules(lambda r: _print(r.diff(a.a, a.b))),
        "Show what changed between two versions.",
    )
    p.add_argument("a", type=int, help="The older version.")
    p.add_argument("b", nargs="?", type=int, help="The newer one; the active one if omitted.")
    p = _command(
        rules,
        "rollback",
        lambda a: _rules(lambda r: r.rollback(a.version, a.note)),
        "Make an old version's script active again, as a new version.",
    )
    p.add_argument("version", type=int, help="The version to go back to.")
    note(p)
    p = _command(
        rules,
        "dry-run",
        rules_dry_run,
        "Show what a script would label differently in the ledger's past.",
    )
    p.add_argument("--month", help="A month, YYYY-MM (instead of --from and --to).")
    p.add_argument("--from", dest="start", help="First day, YYYY-MM-DD.")
    p.add_argument("--to", dest="end", help="Last day, YYYY-MM-DD.")
    p.add_argument("--file", type=_file, help="A candidate script; the active one if omitted.")

    prices = _group(commands, "prices", "Prices (design §3.4).")
    p = _command(
        prices,
        "refresh",
        prices_refresh,
        "Fetch every commodity's prices again, from the configured sources in order.",
    )
    p.add_argument("--from", dest="start", help="First day, YYYY-MM-DD.")
    p.add_argument("--to", dest="end", help="Last day, YYYY-MM-DD; default today.")
    p.add_argument("--value-in", default="USD", help="Prices in this commodity.")

    p = _command(
        commands,
        "checks",
        lambda a: _signed_in(lambda c: _print(checks.table(c, everything=a.everything))),
        "List balance checks that aren't resolved: the bank's figure against the ledger.",
    )
    p.add_argument("--all", dest="everything", action="store_true", help="Resolved ones too.")

    p = _command(
        commands,
        "reconcile",
        lambda a: _signed_in(
            lambda c: _print([(checks.undo if a.undo else checks.reconcile)(c, a.check)])
        ),
        "Adjust the ledger to an open check's bank figure, on its day.",
    )
    p.add_argument("check", help="Its ID, as `checks` shows it.")
    p.add_argument("--undo", action="store_true", help="Delete the check's reconciliation.")

    toks = _group(
        commands, "tokens", "Scripts' tokens (design §10). Browsers and CLIs are sessions."
    )
    p = _command(
        toks,
        "list",
        lambda a: _signed_in(lambda c: _print(tokens.table(c, everything=a.everything))),
        "List scripts' tokens still working: whose, created, last used, expires.",
    )
    p.add_argument(
        "--all", dest="everything", action="store_true", help="Revoked and expired ones too."
    )
    p = _command(
        toks,
        "create",
        tokens_create,
        "Make a token for a script; it's yours. Prints it, once, on stdout.",
    )
    p.add_argument("name", help="What uses it, e.g. `backup script`.")
    p.add_argument("--days", type=int, required=True, help="How many days it works, 1-365.")
    p = _command(
        toks,
        "revoke",
        tokens_revoke,
        "Revoke a script's token: it stops working at once, and its sessions end.",
    )
    p.add_argument("token", help="Its name (or ID).")

    sessions = _group(
        commands, "sessions", "Sessions: browsers, CLIs and scripts using tokens (design §10)."
    )
    _command(
        sessions,
        "list",
        lambda _: _signed_in(lambda c: _print(tokens.sessions(c))),
        "List sessions: whose, signed in with what, when, and from where.",
    )
    p = _command(
        sessions, "sign-out", sessions_sign_out, "Sign a session out: its token is revoked."
    )
    p.add_argument("session", help="Its ID, as `sessions list` shows it.")
    p.add_argument("--yes", "-y", action="store_true", help="Don't ask.")

    p = _command(
        commands,
        "revoke-all",
        revoke_all,
        "The kill switch: sign everyone out and revoke all tokens, this CLI's too.",
    )
    p.add_argument("--yes", "-y", action="store_true", help="Don't ask.")
    return app


def main(argv: Sequence[str] | None = None) -> int:
    args = parser().parse_args(argv)
    try:
        return args.run(args)
    except (EOFError, KeyboardInterrupt):
        _err("\nAborted!")
        return 1
