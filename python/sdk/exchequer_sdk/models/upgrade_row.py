from __future__ import annotations

from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, TypeVar, cast

from attrs import define as _attrs_define
from attrs import field as _attrs_field

from ..models.row_action import RowAction
from ..types import UNSET, Unset

if TYPE_CHECKING:
    from ..models.row_transaction import RowTransaction
    from ..models.upgrade_row_after_type_0 import UpgradeRowAfterType0
    from ..models.upgrade_row_before_type_0 import UpgradeRowBeforeType0
    from ..models.upgrade_row_key import UpgradeRowKey


T = TypeVar("T", bound="UpgradeRow")


@_attrs_define
class UpgradeRow:
    """One row a migration changed, by its columns in the database; numbers are
    decimal strings. A `split` that is an opening balance or a reconciliation
    has `adjustment` (which of them), `account_id`, `commodity_id` and a signed
    `amount` instead of its two sides.

        Attributes:
            action (RowAction):
            id (int):
            key (UpgradeRowKey): Its primary key, before the change.
            table (str):
            version (int): The migration.
            after (None | Unset | UpgradeRowAfterType0):
            before (None | Unset | UpgradeRowBeforeType0): Its values before; for a change, only those that changed.
            transaction (None | RowTransaction | Unset):
    """

    action: RowAction
    id: int
    key: UpgradeRowKey
    table: str
    version: int
    after: None | Unset | UpgradeRowAfterType0 = UNSET
    before: None | Unset | UpgradeRowBeforeType0 = UNSET
    transaction: None | RowTransaction | Unset = UNSET
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        from ..models.row_transaction import RowTransaction  # noqa: PLC0415
        from ..models.upgrade_row_after_type_0 import UpgradeRowAfterType0  # noqa: PLC0415
        from ..models.upgrade_row_before_type_0 import UpgradeRowBeforeType0  # noqa: PLC0415

        action = self.action.value

        id = self.id

        key = self.key.to_dict()

        table = self.table

        version = self.version

        after: dict[str, Any] | None | Unset
        if isinstance(self.after, Unset):
            after = UNSET
        elif isinstance(self.after, UpgradeRowAfterType0):
            after = self.after.to_dict()
        else:
            after = self.after

        before: dict[str, Any] | None | Unset
        if isinstance(self.before, Unset):
            before = UNSET
        elif isinstance(self.before, UpgradeRowBeforeType0):
            before = self.before.to_dict()
        else:
            before = self.before

        transaction: dict[str, Any] | None | Unset
        if isinstance(self.transaction, Unset):
            transaction = UNSET
        elif isinstance(self.transaction, RowTransaction):
            transaction = self.transaction.to_dict()
        else:
            transaction = self.transaction

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update(
            {
                "action": action,
                "id": id,
                "key": key,
                "table": table,
                "version": version,
            }
        )
        if after is not UNSET:
            field_dict["after"] = after
        if before is not UNSET:
            field_dict["before"] = before
        if transaction is not UNSET:
            field_dict["transaction"] = transaction

        return field_dict

    @classmethod
    def from_dict(cls: type[T], src_dict: Mapping[str, Any]) -> T:
        from ..models.row_transaction import RowTransaction  # noqa: PLC0415
        from ..models.upgrade_row_after_type_0 import UpgradeRowAfterType0  # noqa: PLC0415
        from ..models.upgrade_row_before_type_0 import UpgradeRowBeforeType0  # noqa: PLC0415
        from ..models.upgrade_row_key import UpgradeRowKey  # noqa: PLC0415

        d = dict(src_dict)
        action = RowAction(d.pop("action"))

        id = d.pop("id")

        key = UpgradeRowKey.from_dict(d.pop("key"))

        table = d.pop("table")

        version = d.pop("version")

        def _parse_after(data: object) -> None | Unset | UpgradeRowAfterType0:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, dict):
                    raise TypeError()
                after_type_0 = UpgradeRowAfterType0.from_dict(data)

                return after_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(None | Unset | UpgradeRowAfterType0, data)

        after = _parse_after(d.pop("after", UNSET))

        def _parse_before(data: object) -> None | Unset | UpgradeRowBeforeType0:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, dict):
                    raise TypeError()
                before_type_0 = UpgradeRowBeforeType0.from_dict(data)

                return before_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(None | Unset | UpgradeRowBeforeType0, data)

        before = _parse_before(d.pop("before", UNSET))

        def _parse_transaction(data: object) -> None | RowTransaction | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, dict):
                    raise TypeError()
                transaction_type_0 = RowTransaction.from_dict(data)

                return transaction_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(None | RowTransaction | Unset, data)

        transaction = _parse_transaction(d.pop("transaction", UNSET))

        upgrade_row = cls(
            action=action,
            id=id,
            key=key,
            table=table,
            version=version,
            after=after,
            before=before,
            transaction=transaction,
        )

        upgrade_row.additional_properties = d
        return upgrade_row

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
