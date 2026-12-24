from __future__ import annotations

import datetime
from collections.abc import Mapping
from typing import Any, TypeVar

from attrs import define as _attrs_define
from attrs import field as _attrs_field

T = TypeVar("T", bound="AvailableBackup")


@_attrs_define
class AvailableBackup:
    """A backup that can be restored.

    Attributes:
        at (datetime.datetime):
        bytes_ (int):
        file (str): Its file's name.
        location (str): `local`, or the cloud storage it's in.
    """

    at: datetime.datetime
    bytes_: int
    file: str
    location: str
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        at = self.at.isoformat()

        bytes_ = self.bytes_

        file = self.file

        location = self.location

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update(
            {
                "at": at,
                "bytes": bytes_,
                "file": file,
                "location": location,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls: type[T], src_dict: Mapping[str, Any]) -> T:
        d = dict(src_dict)
        at = datetime.datetime.fromisoformat(d.pop("at"))

        bytes_ = d.pop("bytes")

        file = d.pop("file")

        location = d.pop("location")

        available_backup = cls(
            at=at,
            bytes_=bytes_,
            file=file,
            location=location,
        )

        available_backup.additional_properties = d
        return available_backup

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
