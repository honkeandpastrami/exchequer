from __future__ import annotations

from collections.abc import Mapping
from typing import Any, TypeVar

from attrs import define as _attrs_define
from attrs import field as _attrs_field

T = TypeVar("T", bound="RequestingAgent")


@_attrs_define
class RequestingAgent:
    """Who is asking, for the person to approve.

    Attributes:
        decline_url (str): Where declining sends the browser.
        host (str): The site that vouches for it.
        idle_days (int): How many days without use end its access.
        local (bool): It runs on the approver's own computer: any program there could be
            the one asking.
        name (str): What it calls itself.
        redirect_host (str): Where approving sends the browser.
    """

    decline_url: str
    host: str
    idle_days: int
    local: bool
    name: str
    redirect_host: str
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        decline_url = self.decline_url

        host = self.host

        idle_days = self.idle_days

        local = self.local

        name = self.name

        redirect_host = self.redirect_host

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update(
            {
                "decline_url": decline_url,
                "host": host,
                "idle_days": idle_days,
                "local": local,
                "name": name,
                "redirect_host": redirect_host,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls: type[T], src_dict: Mapping[str, Any]) -> T:
        d = dict(src_dict)
        decline_url = d.pop("decline_url")

        host = d.pop("host")

        idle_days = d.pop("idle_days")

        local = d.pop("local")

        name = d.pop("name")

        redirect_host = d.pop("redirect_host")

        requesting_agent = cls(
            decline_url=decline_url,
            host=host,
            idle_days=idle_days,
            local=local,
            name=name,
            redirect_host=redirect_host,
        )

        requesting_agent.additional_properties = d
        return requesting_agent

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
