from __future__ import annotations

from collections.abc import Mapping
from typing import Any, TypeVar

from attrs import define as _attrs_define

T = TypeVar("T", bound="Reconcile")


@_attrs_define
class Reconcile:
    """The difference the user saw, so a ledger that moved since isn't
    adjusted blindly.

        Attributes:
            difference (str): The check's `difference` as last read. Example: 0.03.
    """

    difference: str

    def to_dict(self) -> dict[str, Any]:
        difference = self.difference

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "difference": difference,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls: type[T], src_dict: Mapping[str, Any]) -> T:
        d = dict(src_dict)
        difference = d.pop("difference")

        reconcile = cls(
            difference=difference,
        )

        return reconcile
