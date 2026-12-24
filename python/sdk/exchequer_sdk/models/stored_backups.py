from __future__ import annotations

from collections.abc import Mapping
from typing import Any, TypeVar

from attrs import define as _attrs_define
from attrs import field as _attrs_field

T = TypeVar("T", bound="StoredBackups")


@_attrs_define
class StoredBackups:
    """What's stored on the local drive, and its limits.

    Attributes:
        bytes_ (int):
        count (int):
        max_age_days (int):
        max_bytes (int):
    """

    bytes_: int
    count: int
    max_age_days: int
    max_bytes: int
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        bytes_ = self.bytes_

        count = self.count

        max_age_days = self.max_age_days

        max_bytes = self.max_bytes

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update(
            {
                "bytes": bytes_,
                "count": count,
                "max_age_days": max_age_days,
                "max_bytes": max_bytes,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls: type[T], src_dict: Mapping[str, Any]) -> T:
        d = dict(src_dict)
        bytes_ = d.pop("bytes")

        count = d.pop("count")

        max_age_days = d.pop("max_age_days")

        max_bytes = d.pop("max_bytes")

        stored_backups = cls(
            bytes_=bytes_,
            count=count,
            max_age_days=max_age_days,
            max_bytes=max_bytes,
        )

        stored_backups.additional_properties = d
        return stored_backups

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
