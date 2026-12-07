from __future__ import annotations

from collections.abc import Mapping
from typing import Any, TypeVar

from attrs import define as _attrs_define
from attrs import field as _attrs_field

T = TypeVar("T", bound="StateCounts")


@_attrs_define
class StateCounts:
    """How many rows are in each state.

    Attributes:
        incomplete (int):
        omitted (int):
        ready (int):
        unconfirmed (int):
    """

    incomplete: int
    omitted: int
    ready: int
    unconfirmed: int
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        incomplete = self.incomplete

        omitted = self.omitted

        ready = self.ready

        unconfirmed = self.unconfirmed

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update(
            {
                "incomplete": incomplete,
                "omitted": omitted,
                "ready": ready,
                "unconfirmed": unconfirmed,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls: type[T], src_dict: Mapping[str, Any]) -> T:
        d = dict(src_dict)
        incomplete = d.pop("incomplete")

        omitted = d.pop("omitted")

        ready = d.pop("ready")

        unconfirmed = d.pop("unconfirmed")

        state_counts = cls(
            incomplete=incomplete,
            omitted=omitted,
            ready=ready,
            unconfirmed=unconfirmed,
        )

        state_counts.additional_properties = d
        return state_counts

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
