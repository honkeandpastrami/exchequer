from __future__ import annotations

from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, TypeVar, cast
from uuid import UUID

from attrs import define as _attrs_define
from attrs import field as _attrs_field

from ..models.change_action import ChangeAction
from ..types import UNSET, Unset

if TYPE_CHECKING:
    from ..models.change_after_type_0 import ChangeAfterType0
    from ..models.change_before_type_0 import ChangeBeforeType0


T = TypeVar("T", bound="Change")


@_attrs_define
class Change:
    """One thing an operation changed.

    Attributes:
        action (ChangeAction):
        entity (str): What was changed: `transaction`, `account`, `category`…
        entity_id (UUID):
        after (ChangeAfterType0 | None | Unset): As the API showed it after; absent for a delete.
        before (ChangeBeforeType0 | None | Unset): As the API showed it before; absent for a create.
    """

    action: ChangeAction
    entity: str
    entity_id: UUID
    after: ChangeAfterType0 | None | Unset = UNSET
    before: ChangeBeforeType0 | None | Unset = UNSET
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        from ..models.change_after_type_0 import ChangeAfterType0  # noqa: PLC0415
        from ..models.change_before_type_0 import ChangeBeforeType0  # noqa: PLC0415

        action = self.action.value

        entity = self.entity

        entity_id = str(self.entity_id)

        after: dict[str, Any] | None | Unset
        if isinstance(self.after, Unset):
            after = UNSET
        elif isinstance(self.after, ChangeAfterType0):
            after = self.after.to_dict()
        else:
            after = self.after

        before: dict[str, Any] | None | Unset
        if isinstance(self.before, Unset):
            before = UNSET
        elif isinstance(self.before, ChangeBeforeType0):
            before = self.before.to_dict()
        else:
            before = self.before

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update(
            {
                "action": action,
                "entity": entity,
                "entity_id": entity_id,
            }
        )
        if after is not UNSET:
            field_dict["after"] = after
        if before is not UNSET:
            field_dict["before"] = before

        return field_dict

    @classmethod
    def from_dict(cls: type[T], src_dict: Mapping[str, Any]) -> T:
        from ..models.change_after_type_0 import ChangeAfterType0  # noqa: PLC0415
        from ..models.change_before_type_0 import ChangeBeforeType0  # noqa: PLC0415

        d = dict(src_dict)
        action = ChangeAction(d.pop("action"))

        entity = d.pop("entity")

        entity_id = UUID(d.pop("entity_id"))

        def _parse_after(data: object) -> ChangeAfterType0 | None | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, dict):
                    raise TypeError()
                after_type_0 = ChangeAfterType0.from_dict(data)

                return after_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(ChangeAfterType0 | None | Unset, data)

        after = _parse_after(d.pop("after", UNSET))

        def _parse_before(data: object) -> ChangeBeforeType0 | None | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, dict):
                    raise TypeError()
                before_type_0 = ChangeBeforeType0.from_dict(data)

                return before_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(ChangeBeforeType0 | None | Unset, data)

        before = _parse_before(d.pop("before", UNSET))

        change = cls(
            action=action,
            entity=entity,
            entity_id=entity_id,
            after=after,
            before=before,
        )

        change.additional_properties = d
        return change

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
