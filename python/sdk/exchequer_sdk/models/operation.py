from __future__ import annotations

import datetime
from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, TypeVar, cast

from attrs import define as _attrs_define
from attrs import field as _attrs_field

from ..types import UNSET, Unset

if TYPE_CHECKING:
    from ..models.change import Change
    from ..models.undone_by import UndoneBy


T = TypeVar("T", bound="Operation")


@_attrs_define
class Operation:
    """Everything one request changed.

    Attributes:
        at (datetime.datetime):
        changes (list[Change]): In the order they were made.
        id (int): Pass to `POST /history/{id}/undo`.
        undoable (bool): Whether `undo` can put it back now.
        by (None | str | Unset): The user whose token made it; absent for the server itself.
        not_undoable (None | str | Unset): Why it can't be undone, when it can't.
        undoes (int | None | Unset): It is the undo of this operation.
        undone (None | UndoneBy | Unset):
    """

    at: datetime.datetime
    changes: list[Change]
    id: int
    undoable: bool
    by: None | str | Unset = UNSET
    not_undoable: None | str | Unset = UNSET
    undoes: int | None | Unset = UNSET
    undone: None | UndoneBy | Unset = UNSET
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        from ..models.undone_by import UndoneBy  # noqa: PLC0415

        at = self.at.isoformat()

        changes = []
        for changes_item_data in self.changes:
            changes_item = changes_item_data.to_dict()
            changes.append(changes_item)

        id = self.id

        undoable = self.undoable

        by: None | str | Unset
        if isinstance(self.by, Unset):
            by = UNSET
        else:
            by = self.by

        not_undoable: None | str | Unset
        if isinstance(self.not_undoable, Unset):
            not_undoable = UNSET
        else:
            not_undoable = self.not_undoable

        undoes: int | None | Unset
        if isinstance(self.undoes, Unset):
            undoes = UNSET
        else:
            undoes = self.undoes

        undone: dict[str, Any] | None | Unset
        if isinstance(self.undone, Unset):
            undone = UNSET
        elif isinstance(self.undone, UndoneBy):
            undone = self.undone.to_dict()
        else:
            undone = self.undone

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update(
            {
                "at": at,
                "changes": changes,
                "id": id,
                "undoable": undoable,
            }
        )
        if by is not UNSET:
            field_dict["by"] = by
        if not_undoable is not UNSET:
            field_dict["not_undoable"] = not_undoable
        if undoes is not UNSET:
            field_dict["undoes"] = undoes
        if undone is not UNSET:
            field_dict["undone"] = undone

        return field_dict

    @classmethod
    def from_dict(cls: type[T], src_dict: Mapping[str, Any]) -> T:
        from ..models.change import Change  # noqa: PLC0415
        from ..models.undone_by import UndoneBy  # noqa: PLC0415

        d = dict(src_dict)
        at = datetime.datetime.fromisoformat(d.pop("at"))

        changes = []
        _changes = d.pop("changes")
        for changes_item_data in _changes:
            changes_item = Change.from_dict(changes_item_data)

            changes.append(changes_item)

        id = d.pop("id")

        undoable = d.pop("undoable")

        def _parse_by(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        by = _parse_by(d.pop("by", UNSET))

        def _parse_not_undoable(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        not_undoable = _parse_not_undoable(d.pop("not_undoable", UNSET))

        def _parse_undoes(data: object) -> int | None | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(int | None | Unset, data)

        undoes = _parse_undoes(d.pop("undoes", UNSET))

        def _parse_undone(data: object) -> None | UndoneBy | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, dict):
                    raise TypeError()
                undone_type_0 = UndoneBy.from_dict(data)

                return undone_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(None | UndoneBy | Unset, data)

        undone = _parse_undone(d.pop("undone", UNSET))

        operation = cls(
            at=at,
            changes=changes,
            id=id,
            undoable=undoable,
            by=by,
            not_undoable=not_undoable,
            undoes=undoes,
            undone=undone,
        )

        operation.additional_properties = d
        return operation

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
