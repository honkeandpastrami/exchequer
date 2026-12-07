from __future__ import annotations

from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, TypeVar

from attrs import define as _attrs_define

if TYPE_CHECKING:
    from ..models.row_ref import RowRef


T = TypeVar("T", bound="Confirm")


@_attrs_define
class Confirm:
    """Rows to confirm, or untick.

    Attributes:
        confirmed (bool): `true` ticks the rows that can be (not those incomplete or
            omitted; they stay as they are); `false` unticks them all.
        rows (list[RowRef]): The rows, as you saw them; at most 500.
    """

    confirmed: bool
    rows: list[RowRef]

    def to_dict(self) -> dict[str, Any]:
        confirmed = self.confirmed

        rows = []
        for rows_item_data in self.rows:
            rows_item = rows_item_data.to_dict()
            rows.append(rows_item)

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "confirmed": confirmed,
                "rows": rows,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls: type[T], src_dict: Mapping[str, Any]) -> T:
        from ..models.row_ref import RowRef  # noqa: PLC0415

        d = dict(src_dict)
        confirmed = d.pop("confirmed")

        rows = []
        _rows = d.pop("rows")
        for rows_item_data in _rows:
            rows_item = RowRef.from_dict(rows_item_data)

            rows.append(rows_item)

        confirm = cls(
            confirmed=confirmed,
            rows=rows,
        )

        return confirm
