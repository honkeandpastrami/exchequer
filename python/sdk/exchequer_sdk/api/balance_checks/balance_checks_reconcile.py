from http import HTTPStatus
from typing import Any
from urllib.parse import quote
from uuid import UUID

import httpx

from ... import errors
from ...client import AuthenticatedClient, Client
from ...models.balance_check import BalanceCheck
from ...models.problem import Problem
from ...models.reconcile import Reconcile
from ...types import Response


def _get_kwargs(
    id: UUID,
    *,
    body: Reconcile,
) -> dict[str, Any]:
    headers: dict[str, Any] = {}

    _kwargs: dict[str, Any] = {
        "method": "post",
        "url": "/api/v1/balance-checks/{id}/reconcile".format(
            id=quote(str(id), safe=""),
        ),
    }

    _kwargs["json"] = body.to_dict()

    headers["Content-Type"] = "application/json"

    _kwargs["headers"] = headers
    return _kwargs


def _parse_response(*, client: AuthenticatedClient | Client, response: httpx.Response) -> BalanceCheck | Problem | None:
    if response.status_code == 200:
        response_200 = BalanceCheck.from_dict(response.json())

        return response_200

    if response.status_code == 404:
        response_404 = Problem.from_dict(response.json())

        return response_404

    if response.status_code == 409:
        response_409 = Problem.from_dict(response.json())

        return response_409

    if client.raise_on_unexpected_status:
        raise errors.UnexpectedStatus(response.status_code, response.content)
    else:
        return None


def _build_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> Response[BalanceCheck | Problem]:
    return Response(
        status_code=HTTPStatus(response.status_code),
        content=response.content,
        headers=response.headers,
        parsed=_parse_response(client=client, response=response),
    )


def sync_detailed(
    id: UUID,
    *,
    client: AuthenticatedClient,
    body: Reconcile,
) -> Response[BalanceCheck | Problem]:
    """Books an adjustment with *Reconciliation* on the check's day (design §3)
    so the ledger equals the bank's figure, and returns the check.

    Args:
        id (UUID):
        body (Reconcile): The difference the user saw, so a ledger that moved since isn't
            adjusted blindly.

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[BalanceCheck | Problem]
    """

    kwargs = _get_kwargs(
        id=id,
        body=body,
    )

    response = client.get_httpx_client().request(
        **kwargs,
    )

    return _build_response(client=client, response=response)


def sync(
    id: UUID,
    *,
    client: AuthenticatedClient,
    body: Reconcile,
) -> BalanceCheck | Problem | None:
    """Books an adjustment with *Reconciliation* on the check's day (design §3)
    so the ledger equals the bank's figure, and returns the check.

    Args:
        id (UUID):
        body (Reconcile): The difference the user saw, so a ledger that moved since isn't
            adjusted blindly.

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        BalanceCheck | Problem
    """

    return sync_detailed(
        id=id,
        client=client,
        body=body,
    ).parsed


async def asyncio_detailed(
    id: UUID,
    *,
    client: AuthenticatedClient,
    body: Reconcile,
) -> Response[BalanceCheck | Problem]:
    """Books an adjustment with *Reconciliation* on the check's day (design §3)
    so the ledger equals the bank's figure, and returns the check.

    Args:
        id (UUID):
        body (Reconcile): The difference the user saw, so a ledger that moved since isn't
            adjusted blindly.

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[BalanceCheck | Problem]
    """

    kwargs = _get_kwargs(
        id=id,
        body=body,
    )

    response = await client.get_async_httpx_client().request(**kwargs)

    return _build_response(client=client, response=response)


async def asyncio(
    id: UUID,
    *,
    client: AuthenticatedClient,
    body: Reconcile,
) -> BalanceCheck | Problem | None:
    """Books an adjustment with *Reconciliation* on the check's day (design §3)
    so the ledger equals the bank's figure, and returns the check.

    Args:
        id (UUID):
        body (Reconcile): The difference the user saw, so a ledger that moved since isn't
            adjusted blindly.

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        BalanceCheck | Problem
    """

    return (
        await asyncio_detailed(
            id=id,
            client=client,
            body=body,
        )
    ).parsed
