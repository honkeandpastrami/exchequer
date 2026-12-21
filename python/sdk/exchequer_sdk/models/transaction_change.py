from __future__ import annotations

import datetime
from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, TypeVar, cast
from uuid import UUID

from attrs import define as _attrs_define
from attrs import field as _attrs_field

from ..models.change_action import ChangeAction
from ..types import UNSET, Unset

if TYPE_CHECKING:
    from ..models.transaction_version import TransactionVersion


T = TypeVar("T", bound="TransactionChange")


@_attrs_define
class TransactionChange:
    """One change to a transaction.

    Attributes:
        action (ChangeAction):
        at (datetime.datetime):
        id (UUID): Pass as `change_id` to restore the transaction as it was before this
            change.
        after (None | TransactionVersion | Unset):
        before (None | TransactionVersion | Unset):
        by (None | str | Unset): The user whose token made it; absent for the server itself.
    """

    action: ChangeAction
    at: datetime.datetime
    id: UUID
    after: None | TransactionVersion | Unset = UNSET
    before: None | TransactionVersion | Unset = UNSET
    by: None | str | Unset = UNSET
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        from ..models.transaction_version import TransactionVersion  # noqa: PLC0415

        action = self.action.value

        at = self.at.isoformat()

        id = str(self.id)

        after: dict[str, Any] | None | Unset
        if isinstance(self.after, Unset):
            after = UNSET
        elif isinstance(self.after, TransactionVersion):
            after = self.after.to_dict()
        else:
            after = self.after

        before: dict[str, Any] | None | Unset
        if isinstance(self.before, Unset):
            before = UNSET
        elif isinstance(self.before, TransactionVersion):
            before = self.before.to_dict()
        else:
            before = self.before

        by: None | str | Unset
        if isinstance(self.by, Unset):
            by = UNSET
        else:
            by = self.by

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update(
            {
                "action": action,
                "at": at,
                "id": id,
            }
        )
        if after is not UNSET:
            field_dict["after"] = after
        if before is not UNSET:
            field_dict["before"] = before
        if by is not UNSET:
            field_dict["by"] = by

        return field_dict

    @classmethod
    def from_dict(cls: type[T], src_dict: Mapping[str, Any]) -> T:
        from ..models.transaction_version import TransactionVersion  # noqa: PLC0415

        d = dict(src_dict)
        action = ChangeAction(d.pop("action"))

        at = datetime.datetime.fromisoformat(d.pop("at"))

        id = UUID(d.pop("id"))

        def _parse_after(data: object) -> None | TransactionVersion | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, dict):
                    raise TypeError()
                after_type_0 = TransactionVersion.from_dict(data)

                return after_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(None | TransactionVersion | Unset, data)

        after = _parse_after(d.pop("after", UNSET))

        def _parse_before(data: object) -> None | TransactionVersion | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, dict):
                    raise TypeError()
                before_type_0 = TransactionVersion.from_dict(data)

                return before_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(None | TransactionVersion | Unset, data)

        before = _parse_before(d.pop("before", UNSET))

        def _parse_by(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        by = _parse_by(d.pop("by", UNSET))

        transaction_change = cls(
            action=action,
            at=at,
            id=id,
            after=after,
            before=before,
            by=by,
        )

        transaction_change.additional_properties = d
        return transaction_change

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
