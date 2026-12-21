from __future__ import annotations

import datetime
from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, TypeVar, cast
from uuid import UUID

from attrs import define as _attrs_define
from attrs import field as _attrs_field

from ..types import UNSET, Unset

if TYPE_CHECKING:
    from ..models.transaction_version import TransactionVersion


T = TypeVar("T", bound="PageDeletedTransactionItemsItem")


@_attrs_define
class PageDeletedTransactionItemsItem:
    """A transaction that's deleted, as it was when it was deleted.

    Attributes:
        change_id (UUID): The delete: pass as `change_id` to restore the transaction as it was.
        deleted_at (datetime.datetime):
        id (UUID): The transaction's ID, which a restore keeps.
        transaction (TransactionVersion): A transaction as it was at some point: what the audit log kept of it.
            Versions recorded before a field existed lack it.
        by (None | str | Unset): The user whose token deleted it; absent for the server itself.
    """

    change_id: UUID
    deleted_at: datetime.datetime
    id: UUID
    transaction: TransactionVersion
    by: None | str | Unset = UNSET
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        change_id = str(self.change_id)

        deleted_at = self.deleted_at.isoformat()

        id = str(self.id)

        transaction = self.transaction.to_dict()

        by: None | str | Unset
        if isinstance(self.by, Unset):
            by = UNSET
        else:
            by = self.by

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update(
            {
                "change_id": change_id,
                "deleted_at": deleted_at,
                "id": id,
                "transaction": transaction,
            }
        )
        if by is not UNSET:
            field_dict["by"] = by

        return field_dict

    @classmethod
    def from_dict(cls: type[T], src_dict: Mapping[str, Any]) -> T:
        from ..models.transaction_version import TransactionVersion  # noqa: PLC0415

        d = dict(src_dict)
        change_id = UUID(d.pop("change_id"))

        deleted_at = datetime.datetime.fromisoformat(d.pop("deleted_at"))

        id = UUID(d.pop("id"))

        transaction = TransactionVersion.from_dict(d.pop("transaction"))

        def _parse_by(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        by = _parse_by(d.pop("by", UNSET))

        page_deleted_transaction_items_item = cls(
            change_id=change_id,
            deleted_at=deleted_at,
            id=id,
            transaction=transaction,
            by=by,
        )

        page_deleted_transaction_items_item.additional_properties = d
        return page_deleted_transaction_items_item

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
