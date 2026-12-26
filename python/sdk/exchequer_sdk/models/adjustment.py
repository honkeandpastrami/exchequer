from __future__ import annotations

from collections.abc import Mapping
from typing import Any, TypeVar
from uuid import UUID

from attrs import define as _attrs_define
from attrs import field as _attrs_field

from ..models.adjustment_type import AdjustmentType

T = TypeVar("T", bound="Adjustment")


@_attrs_define
class Adjustment:
    """A balance set or corrected: an operation on one account, not money moved
    between two parties.

        Attributes:
            account_id (UUID):
            amount (str): Positive adds to the account, negative takes from it. Example: -20.00.
            commodity_id (UUID):
            type_ (AdjustmentType):
    """

    account_id: UUID
    amount: str
    commodity_id: UUID
    type_: AdjustmentType
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        account_id = str(self.account_id)

        amount = self.amount

        commodity_id = str(self.commodity_id)

        type_ = self.type_.value

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update(
            {
                "account_id": account_id,
                "amount": amount,
                "commodity_id": commodity_id,
                "type": type_,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls: type[T], src_dict: Mapping[str, Any]) -> T:
        d = dict(src_dict)
        account_id = UUID(d.pop("account_id"))

        amount = d.pop("amount")

        commodity_id = UUID(d.pop("commodity_id"))

        type_ = AdjustmentType(d.pop("type"))

        adjustment = cls(
            account_id=account_id,
            amount=amount,
            commodity_id=commodity_id,
            type_=type_,
        )

        adjustment.additional_properties = d
        return adjustment

    @property
    def additional_keys(self) -> list[str]:
        return list(self.additional_properties.keys())

    def __getitem__(self, key: str) -> Any:
        return self.additional_properties[key]

    def __setitem__(self, key: str, value: Any) -> None:
        self.additional_properties[key] = value

    def __delitem__(self, key: str) -> None:
        del self.additional_properties[key]

    def __contains__(self, key: str) -> bool:
        return key in self.additional_properties
