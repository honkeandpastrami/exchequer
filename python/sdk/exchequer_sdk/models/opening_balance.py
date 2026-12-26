from __future__ import annotations

import datetime
from collections.abc import Mapping
from typing import Any, TypeVar
from uuid import UUID

from attrs import define as _attrs_define

T = TypeVar("T", bound="OpeningBalance")


@_attrs_define
class OpeningBalance:
    """What the account held in one commodity when tracking it started.

    Attributes:
        amount (str): As the bank shows it (owed amounts positive on cards and mortgages).
            Never zero. Example: 1234.56.
        commodity_id (UUID):
        date (datetime.date): Not later than the account's first transaction, in any commodity.
    """

    amount: str
    commodity_id: UUID
    date: datetime.date

    def to_dict(self) -> dict[str, Any]:
        amount = self.amount

        commodity_id = str(self.commodity_id)

        date = self.date.isoformat()

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "amount": amount,
                "commodity_id": commodity_id,
                "date": date,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls: type[T], src_dict: Mapping[str, Any]) -> T:
        d = dict(src_dict)
        amount = d.pop("amount")

        commodity_id = UUID(d.pop("commodity_id"))

        date = datetime.date.fromisoformat(d.pop("date"))

        opening_balance = cls(
            amount=amount,
            commodity_id=commodity_id,
            date=date,
        )

        return opening_balance
