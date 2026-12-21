"""The SDK's client keys POSTs and retries them with the same key (design §5)."""

import httpx
import pytest

from exchequer_sdk import AuthenticatedClient
from exchequer_sdk import client as sdk_client
from exchequer_sdk.api.parties import parties_create, parties_list
from exchequer_sdk.api.reports import reports_query
from exchequer_sdk.models import NewParty, PartyKind, QueryRequest

PARTY = {"id": "0b9a3b5e-4d7c-4f0e-9c1d-2a6b8e4f1a3c", "name": "Sam", "kind": "person"}


@pytest.fixture(autouse=True)
def no_pause(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(sdk_client, "_pause_ms", lambda _: 0)


def client(*outcomes: int | Exception) -> tuple[AuthenticatedClient, list[str | None]]:
    """A client whose server answers with `outcomes` in turn; and the keys it was sent."""
    keys: list[str | None] = []
    left = list(outcomes)

    def handle(req: httpx.Request) -> httpx.Response:
        keys.append(req.headers.get("idempotency-key"))
        outcome = left.pop(0)
        if isinstance(outcome, Exception):
            raise outcome
        if outcome == 201:
            return httpx.Response(201, json=PARTY)
        return httpx.Response(outcome, json={"type": "x", "title": "No", "status": outcome})

    c = AuthenticatedClient(
        base_url="https://h/x",
        token="t",
        httpx_args={"transport": httpx.MockTransport(handle)},
    )
    return c, keys


def create(c: AuthenticatedClient) -> int:
    body = NewParty(name="Sam", kind=PartyKind.PERSON)
    return parties_create.sync_detailed(client=c, body=body).status_code


def test_a_failed_post_is_retried_with_the_same_key() -> None:
    c, keys = client(httpx.ConnectError("down"), 503, 201)
    assert create(c) == 201
    assert len(keys) == 3
    assert keys[0] is not None and len(set(keys)) == 1


def test_gives_up_after_three_tries() -> None:
    c, keys = client(*[httpx.ReadError("cut")] * 3)
    with pytest.raises(httpx.ReadError):
        create(c)
    assert len(keys) == 3


def test_each_post_gets_its_own_key() -> None:
    c, keys = client(201, 201)
    create(c)
    create(c)
    assert keys[0] != keys[1]


def test_answers_from_the_server_are_not_retried() -> None:
    c, keys = client(422)
    assert create(c) == 422
    assert len(keys) == 1


def test_reads_carry_no_key_and_are_not_retried() -> None:
    c, keys = client(503, 503)
    assert parties_list.sync_detailed(client=c).status_code == 503
    assert reports_query.sync_detailed(client=c, body=QueryRequest()).status_code == 503
    assert keys == [None, None]
