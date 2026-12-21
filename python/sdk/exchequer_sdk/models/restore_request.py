from __future__ import annotations

from collections.abc import Mapping
from typing import Any, TypeVar
from uuid import UUID

from attrs import define as _attrs_define

T = TypeVar("T", bound="RestoreRequest")


@_attrs_define
class RestoreRequest:
    """
    Attributes:
        change_id (UUID): A change from the transaction's history: the transaction is put back
            as it was just before it.
    """

    change_id: UUID

    def to_dict(self) -> dict[str, Any]:
        change_id = str(self.change_id)

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "change_id": change_id,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls: type[T], src_dict: Mapping[str, Any]) -> T:
        d = dict(src_dict)
        change_id = UUID(d.pop("change_id"))

        restore_request = cls(
            change_id=change_id,
        )

        return restore_request
