"""`exchequer checks` against a fake server."""

from uuid import UUID

import httpx
import pytest

from exchequer_cli import checks
from exchequer_cli.imports import ApiError, Names, committed_lines
from exchequer_sdk import AuthenticatedClient
from exchequer_sdk.models import Committed

ALEX = "00000000-0000-0000-0000-00000000000a"
CARD = "00000000-0000-0000-0000-0000000000c1"
USD = "00000000-0000-0000-0000-000000000005"


def check(day: str, status: str, **more) -> dict:
    return {
        "id": f"00000000-0000-0000-0000-0000000000{day[-2:]}",
        "account_id": CARD,
        "commodity_id": USD,
        "date": day,
        "amount": "40.00",
        "source": "ofx",
        "created_at": "2026-10-20T12:00:00Z",
        "ledger": "65.00",
        "difference": "25.00",
        "status": status,
        "reconciled": [],
        "window": {"from": day, "to": day, "postings": 0},
        **more,
    }


CHECKS = [
    check("2026-10-20", "too_busy"),
    check("2026-10-12", "open"),
    check("2026-10-08", "resolved", shifted=[]),
]
SPLIT = {"transaction_id": "00000000-0000-0000-0000-0000000000ff", "position": 0}
VERIFIED = ("matches", "resolved")


def server(found: list[dict] = CHECKS) -> tuple[AuthenticatedClient, list[str]]:
    asked: list[str] = []
    party = {"id": ALEX, "name": "Alex", "kind": "person"}
    account = {
        "id": CARD,
        "name": "Card",
        "kind": "credit_card",
        "owner_id": ALEX,
        "liquid": True,
        "archived": False,
        "numbers": [],
        "opening_balances": [],
    }

    usd = {"id": USD, "code": "USD", "name": "Dollar", "kind": "fiat", "precision": 2}
    fixed = {
        "/parties": {"items": [party]},
        "/accounts": {"items": [account]},
        f"/commodities/{USD}": usd,
    }

    def handle(req: httpx.Request) -> httpx.Response:
        path = req.url.path.removeprefix("/x/api/v1")
        key = "key" if "idempotency-key" in req.headers else "no-key"
        asked.append(f"{req.method} {path}?{req.url.query.decode()} {key} {req.content.decode()}")
        if path.endswith("/reconcile"):
            return reconcile(req.method, path)
        if path == "/balance-checks":
            open_only = req.url.params.get("open") == "true"
            items = [c for c in found if not open_only or c["status"] not in VERIFIED]
            return httpx.Response(200, json={"items": items})
        return httpx.Response(200, json=fixed[path]) if path in fixed else httpx.Response(404)

    def reconcile(method: str, path: str) -> httpx.Response:
        c = next(c for c in found if path == f"/balance-checks/{c['id']}/reconcile")
        if method == "DELETE":
            return httpx.Response(200, json={**c, "status": "open"})
        if c["status"] != "open":
            detail = "only an open check can be reconciled"
            problem = {"type": "x", "title": "Conflict", "status": 409, "detail": detail}
            return httpx.Response(409, json=problem)
        return httpx.Response(200, json={**c, "status": "matches", "reconciled": [SPLIT]})

    client = AuthenticatedClient(
        base_url="https://books.example.org/x",
        token="exq_test",
        httpx_args={"transport": httpx.MockTransport(handle)},
    )
    return client, asked


def test_open_checks_by_default():
    client, asked = server()
    lines = checks.table(client)
    assert "open=true" in asked[0]
    assert lines[0].split() == ["ID", "ACCOUNT", "DATE", "BANK", "LEDGER", "DIFFERENCE"]
    assert len(lines) == 3
    assert lines[1].startswith("00000020  Alex · Card  2026-10-20")
    assert lines[1].endswith("open: too many transactions to try every combination")


def test_all_shows_resolved_ones_too():
    client, asked = server()
    lines = checks.table(client, everything=True)
    assert "open=false" in asked[0]
    assert lines[3].endswith("resolved")


def test_nothing_open():
    client, _ = server([check("2026-10-01", "matches")])
    assert checks.table(client) == ["No open checks."]


def test_reconciled_shows_it():
    client, _ = server([check("2026-10-01", "matches", reconciled=[SPLIT])])
    assert checks.table(client, everything=True)[1].endswith("  reconciled")


def test_reconcile_sends_the_difference_shown():
    client, asked = server()
    said = checks.reconcile(client, "0012")
    assert said == "Reconciled Alex · Card to 40.00 USD on 2026-10-12."
    assert asked[1].endswith(' key {"difference":"25.00"}')


def test_undo():
    client, asked = server()
    said = checks.undo(client, "00000012")
    assert said == "Undid the reconciliation of Alex · Card on 2026-10-12."
    assert asked[1].startswith("DELETE /balance-checks/")


def test_refusal_is_an_error():
    client, _ = server()
    with pytest.raises(ApiError, match="reconcile: only an open check"):
        checks.reconcile(client, "0008")


def test_an_import_says_how_each_check_stands():
    found = [check("2026-10-08", "resolved", shifted=[]), check("2026-10-12", "open")]
    done = Committed.from_dict({"added": 2, "transfers": 0, "omitted": 0, "balance_checks": found})
    lines = committed_lines(done, Names(accounts={UUID(CARD): "Alex · Card"}))
    assert lines[1] == "  Alex · Card: balance 40.00 on 2026-10-08, resolved"
    assert lines[2].startswith("  Alex · Card: the bank says 40.00 on 2026-10-12")
