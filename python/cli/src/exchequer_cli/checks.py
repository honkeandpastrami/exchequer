"""`exchequer checks` and `exchequer reconcile`: balance checks (design
§7.1), the bank's figure for an account on a day against the ledger, where
each stands, and an adjustment that settles an open one."""

from __future__ import annotations

from uuid import uuid4

from exchequer_cli.imports import Names, _all, ok
from exchequer_cli.tokens import _columns, by_suffix, short_id
from exchequer_sdk import AuthenticatedClient
from exchequer_sdk.api.balance_checks import (
    balance_checks_list,
    balance_checks_reconcile,
    balance_checks_unreconcile,
)
from exchequer_sdk.api.commodities import commodities_get
from exchequer_sdk.models import BalanceCheck, CheckStatus, Reconcile

STATUS = {
    CheckStatus.MATCHES: "matches",
    CheckStatus.RESOLVED: "resolved",
    CheckStatus.OPEN: "open",
    CheckStatus.AMBIGUOUS: "open: more than one combination explains the difference",
    CheckStatus.TOO_BUSY: "open: too many transactions to try every combination",
}


def _list(client: AuthenticatedClient, *, everything: bool) -> list[BalanceCheck]:
    return list(
        _all(
            lambda c: balance_checks_list.sync_detailed(
                client=client, open_=not everything, limit=500, cursor=c
            )
        )
    )


def _status(b: BalanceCheck) -> str:
    """As the web shows it: a check matching through a reconciliation says so."""
    return "reconciled" if b.status == CheckStatus.MATCHES and b.reconciled else STATUS[b.status]


def table(client: AuthenticatedClient, *, everything: bool = False) -> list[str]:
    """Checks not resolved, newest first (`everything`: resolved ones too)."""
    found = _list(client, everything=everything)
    if not found:
        return ["No checks." if everything else "No open checks."]
    names = Names.load(client)
    rows = [("ID", "ACCOUNT", "DATE", "BANK", "LEDGER", "DIFFERENCE", "")]
    for b in found:
        account = names.accounts.get(b.account_id, "?")
        rows.append(
            (short_id(b.id), account, str(b.date), b.amount, b.ledger, b.difference, _status(b))
        )
    return _columns(rows)


def _said(client: AuthenticatedClient, b: BalanceCheck) -> tuple[str, str]:
    """The check's account, and the bank's figure with its commodity."""
    account = Names.load(client).accounts.get(b.account_id, "?")
    code = ok(commodities_get.sync_detailed(client=client, id=b.commodity_id), "commodity").code
    return account, f"{b.amount} {code}"


def _once(client: AuthenticatedClient) -> AuthenticatedClient:
    """The client with an idempotency key, so a retry gets the first answer
    back (design §5)."""
    return client.with_headers({"Idempotency-Key": str(uuid4())})


def reconcile(client: AuthenticatedClient, which: str) -> str:
    """Books the adjustment that settles an open check; says what it did."""
    b = by_suffix(_list(client, everything=True), which, "check")
    done = ok(
        balance_checks_reconcile.sync_detailed(
            client=_once(client), id=b.id, body=Reconcile(difference=b.difference)
        ),
        "reconcile",
    )
    account, amount = _said(client, done)
    return f"Reconciled {account} to {amount} on {done.date}."


def undo(client: AuthenticatedClient, which: str) -> str:
    """Deletes a check's reconciliation; says what it did."""
    b = by_suffix(_list(client, everything=True), which, "check")
    done = ok(balance_checks_unreconcile.sync_detailed(client=client, id=b.id), "reconcile")
    account, _ = _said(client, done)
    return f"Undid the reconciliation of {account} on {done.date}."
