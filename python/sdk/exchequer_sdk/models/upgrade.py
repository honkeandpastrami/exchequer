from __future__ import annotations

import datetime
from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, TypeVar, cast

from attrs import define as _attrs_define
from attrs import field as _attrs_field

from ..types import UNSET, Unset

if TYPE_CHECKING:
    from ..models.migration import Migration


T = TypeVar("T", bound="Upgrade")


@_attrs_define
class Upgrade:
    """A release's changes to the database, made together when it first started.

    Attributes:
        at (datetime.datetime):
        attempts (int): How many times in a row it failed this way.
        failed (bool): It changed nothing: the database stayed as it was.
        has_rows (bool): Whether `/upgrades/{id}/rows` has anything: the rows are erased after
            the undo window.
        id (int):
        migrations (list[Migration]):
        release (str):
        backup (None | str | Unset): The backup made before it.
        error (None | str | Unset): Why it failed; erased after the undo window.
    """

    at: datetime.datetime
    attempts: int
    failed: bool
    has_rows: bool
    id: int
    migrations: list[Migration]
    release: str
    backup: None | str | Unset = UNSET
    error: None | str | Unset = UNSET
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        at = self.at.isoformat()

        attempts = self.attempts

        failed = self.failed

        has_rows = self.has_rows

        id = self.id

        migrations = []
        for migrations_item_data in self.migrations:
            migrations_item = migrations_item_data.to_dict()
            migrations.append(migrations_item)

        release = self.release

        backup: None | str | Unset
        if isinstance(self.backup, Unset):
            backup = UNSET
        else:
            backup = self.backup

        error: None | str | Unset
        if isinstance(self.error, Unset):
            error = UNSET
        else:
            error = self.error

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update(
            {
                "at": at,
                "attempts": attempts,
                "failed": failed,
                "has_rows": has_rows,
                "id": id,
                "migrations": migrations,
                "release": release,
            }
        )
        if backup is not UNSET:
            field_dict["backup"] = backup
        if error is not UNSET:
            field_dict["error"] = error

        return field_dict

    @classmethod
    def from_dict(cls: type[T], src_dict: Mapping[str, Any]) -> T:
        from ..models.migration import Migration  # noqa: PLC0415

        d = dict(src_dict)
        at = datetime.datetime.fromisoformat(d.pop("at"))

        attempts = d.pop("attempts")

        failed = d.pop("failed")

        has_rows = d.pop("has_rows")

        id = d.pop("id")

        migrations = []
        _migrations = d.pop("migrations")
        for migrations_item_data in _migrations:
            migrations_item = Migration.from_dict(migrations_item_data)

            migrations.append(migrations_item)

        release = d.pop("release")

        def _parse_backup(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        backup = _parse_backup(d.pop("backup", UNSET))

        def _parse_error(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        error = _parse_error(d.pop("error", UNSET))

        upgrade = cls(
            at=at,
            attempts=attempts,
            failed=failed,
            has_rows=has_rows,
            id=id,
            migrations=migrations,
            release=release,
            backup=backup,
            error=error,
        )

        upgrade.additional_properties = d
        return upgrade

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
