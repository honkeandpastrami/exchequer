"""A fictional household (design §16.4) and Firefly data built for it."""

from __future__ import annotations

from datetime import date
from typing import Any

import pytest

from firefly_migrate import mapping

RAW: dict[str, Any] = {
    "firefly": {"api_base": "https://firefly.example.com/api/v1", "token_file": "/dev/null"},
    "exchequer": {"url": "http://127.0.0.1:7438", "token_file": "/dev/null"},
    "scope": {"year": 2026, "through": date(2026, 9, 6), "closed_through": "2026-08"},
    "parties": {"household": "Household", "people": ["Alex", "Sam"], "businesses": ["Studio"]},
    "commodities": {
        "USD": {"kind": "fiat", "precision": 2},
        "ACME": {"kind": "security", "precision": 3},
    },
    "accounts": [
        {"name": "Checking", "firefly": [1], "kind": "checking", "owner": "Alex"},
        {"name": "Credit", "firefly": [2], "kind": "credit_card", "owner": "Alex"},
        {
            "name": "Brokerage",
            "firefly": [3, 4],
            "kind": "brokerage",
            "owner": "Alex",
            "category_in": "Invest",
            "category_out": "Divest",
        },
        {"name": "Joint Savings", "firefly": [5], "kind": "savings", "owner": "Household"},
        {
            "name": "Mortgage",
            "firefly": [6],
            "kind": "mortgage",
            "owner": "Household",
            "category_in": "Mortgage principal",
        },
        {"name": "Checking", "firefly": [7], "kind": "checking", "owner": "Sam", "archived": True},
    ],
    "purpose": {
        "default": "owner",
        "budgets": {"Shared": "Household", "Alex's": "Alex", "Studio": "Studio"},
        "tags": {"Shared": "Household"},
    },
    "counterparties": {"cash_account_by_destination": {"Brokerage": "Broker Inc"}},
    "categories": {"drop": ["Card Payment"]},
    "tags": {"retire": ["Shared"], "import_batch_prefix": "batch "},
}


@pytest.fixture
def m() -> mapping.Mapping:
    return mapping.parse(RAW)


def account(
    fid: int,
    kind: str,
    name: str,
    *,
    currency: str = "USD",
    vb: str = "0",
    number: str | None = None,
) -> dict:
    return {
        "id": str(fid),
        "attributes": {
            "type": kind,
            "name": name,
            "currency_code": currency,
            "virtual_balance": vb,
            "account_number": number,
        },
    }


ACCOUNTS = [
    account(1, "asset", "Alex Checking"),
    account(2, "asset", "Alex Credit", vb="2500.00"),
    account(3, "asset", "Brokerage ACME", currency="ACME"),
    account(4, "asset", "Brokerage USD"),
    account(5, "asset", "Joint Savings"),
    account(6, "liabilities", "Mortgage"),
    account(7, "asset", "Old Account"),
]

TYPES = {
    1: "Asset account",
    2: "Asset account",
    3: "Asset account",
    4: "Asset account",
    5: "Asset account",
    6: "Mortgage",
    7: "Asset account",
}


def journal(
    source: int | str,
    destination: int | str,
    amount: str,
    *,
    type: str = "withdrawal",
    currency: str = "USD",
    foreign: tuple[str, str] | None = None,
    budget: str | None = "",
    category: str | None = "",
    tags: list[str] | None = None,
    description: str = "something",
    external_id: str | None = None,
) -> dict:
    """`source`/`destination`: a Firefly account ID (owned), or
    "Expense:<name>", "Revenue:<name>", "Cash", "Initial", "Reconcile". `budget` and
    `category`: by default, Shared and Groceries on income and expenses
    (every one says who it's for and what it was) and none on transfers."""
    if budget == "":
        budget = "Shared" if type in ("withdrawal", "deposit") else None
    if category == "":
        category = "Groceries" if type in ("withdrawal", "deposit") else None

    def side(x: int | str) -> tuple[str, str, str]:
        if isinstance(x, int):
            return str(x), TYPES[x], f"account {x}"
        if x == "Cash":
            return "900", "Cash account", "Cash account"
        if x == "Initial":
            return "901", "Initial balance account", "Initial balance"
        if x == "Reconcile":
            return "902", "Reconciliation account", "Reconciliation"
        kind, name = x.split(":")
        return str(1000 + sum(map(ord, name))), f"{kind} account", name

    sid, stype, sname = side(source)
    did, dtype, dname = side(destination)
    return {
        "transaction_journal_id": "0",
        "type": type,
        "date": "",
        "order": 0,
        "description": description,
        "notes": None,
        "source_id": sid,
        "source_type": stype,
        "source_name": sname,
        "destination_id": did,
        "destination_type": dtype,
        "destination_name": dname,
        "amount": amount,
        "currency_code": currency,
        "foreign_amount": foreign[0] if foreign else None,
        "foreign_currency_code": foreign[1] if foreign else None,
        "budget_name": budget,
        "category_name": category,
        "tags": tags or [],
        "external_id": external_id,
    }


def group(gid: int, day: str, *journals: dict, title: str | None = None) -> dict:
    for j in journals:
        j["date"] = f"{day}T00:00:00-07:00"
    return {
        "id": str(gid),
        "attributes": {"group_title": title, "transactions": list(journals)},
    }
