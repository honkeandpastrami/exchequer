from __future__ import annotations

from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, TypeVar, cast
from uuid import UUID

from attrs import define as _attrs_define

from ..models.decision import Decision
from ..models.label import Label
from ..types import UNSET, Unset

if TYPE_CHECKING:
    from ..models.row_split import RowSplit


T = TypeVar("T", bound="RowUpdate")


@_attrs_define
class RowUpdate:
    """Fields to change; omitted ones stay as they are, `null` clears one.

    Attributes:
        category_id (None | Unset | UUID):
        confirmed (bool | None | Unset): `true` confirms the row as it is after this change: you
            agree with what it shows, so what it takes counts as yours. Not for
            a row that's incomplete or omitted. `false` unticks it. The tick
            goes by itself when the row changes under it: a new suggestion, a
            new label, a transfer pair made or undone.
        counterparty_id (None | Unset | UUID):
        decision (Decision | None | Unset):
        purpose_id (None | Unset | UUID):
        revert (list[Label] | Unset): Labels to stop choosing, so their suggestions apply again. Setting a
            label (to a value or `null`) makes it your choice.
        set_description (None | str | Unset):
        splits (list[RowSplit] | None | Unset): Split the row into these parts (two or more, adding up to its
            amount), each a split of the new transaction; `null` or `[]`: not
            split. Only for a row that's added and isn't a transfer pair; a split
            row can't change its decision until the parts are cleared.
        tags (list[str] | None | Unset): The new transaction's tags, by name (1-100 characters each; new ones
            are created on commit), replacing the row's.
        transfer_account_id (None | Unset | UUID): One of your accounts as the other side: the row is a transfer. It
            sets the counterparty label (as yours), so not with
            `counterparty_id`; `null` is the same as `counterparty_id: null`.
    """

    category_id: None | Unset | UUID = UNSET
    confirmed: bool | None | Unset = UNSET
    counterparty_id: None | Unset | UUID = UNSET
    decision: Decision | None | Unset = UNSET
    purpose_id: None | Unset | UUID = UNSET
    revert: list[Label] | Unset = UNSET
    set_description: None | str | Unset = UNSET
    splits: list[RowSplit] | None | Unset = UNSET
    tags: list[str] | None | Unset = UNSET
    transfer_account_id: None | Unset | UUID = UNSET

    def to_dict(self) -> dict[str, Any]:
        category_id: None | str | Unset
        if isinstance(self.category_id, Unset):
            category_id = UNSET
        elif isinstance(self.category_id, UUID):
            category_id = str(self.category_id)
        else:
            category_id = self.category_id

        confirmed: bool | None | Unset
        if isinstance(self.confirmed, Unset):
            confirmed = UNSET
        else:
            confirmed = self.confirmed

        counterparty_id: None | str | Unset
        if isinstance(self.counterparty_id, Unset):
            counterparty_id = UNSET
        elif isinstance(self.counterparty_id, UUID):
            counterparty_id = str(self.counterparty_id)
        else:
            counterparty_id = self.counterparty_id

        decision: None | str | Unset
        if isinstance(self.decision, Unset):
            decision = UNSET
        elif isinstance(self.decision, Decision):
            decision = self.decision.value
        else:
            decision = self.decision

        purpose_id: None | str | Unset
        if isinstance(self.purpose_id, Unset):
            purpose_id = UNSET
        elif isinstance(self.purpose_id, UUID):
            purpose_id = str(self.purpose_id)
        else:
            purpose_id = self.purpose_id

        revert: list[str] | Unset = UNSET
        if not isinstance(self.revert, Unset):
            revert = []
            for revert_item_data in self.revert:
                revert_item = revert_item_data.value
                revert.append(revert_item)

        set_description: None | str | Unset
        if isinstance(self.set_description, Unset):
            set_description = UNSET
        else:
            set_description = self.set_description

        splits: list[dict[str, Any]] | None | Unset
        if isinstance(self.splits, Unset):
            splits = UNSET
        elif isinstance(self.splits, list):
            splits = []
            for splits_type_0_item_data in self.splits:
                splits_type_0_item = splits_type_0_item_data.to_dict()
                splits.append(splits_type_0_item)

        else:
            splits = self.splits

        tags: list[str] | None | Unset
        if isinstance(self.tags, Unset):
            tags = UNSET
        elif isinstance(self.tags, list):
            tags = self.tags

        else:
            tags = self.tags

        transfer_account_id: None | str | Unset
        if isinstance(self.transfer_account_id, Unset):
            transfer_account_id = UNSET
        elif isinstance(self.transfer_account_id, UUID):
            transfer_account_id = str(self.transfer_account_id)
        else:
            transfer_account_id = self.transfer_account_id

        field_dict: dict[str, Any] = {}

        field_dict.update({})
        if category_id is not UNSET:
            field_dict["category_id"] = category_id
        if confirmed is not UNSET:
            field_dict["confirmed"] = confirmed
        if counterparty_id is not UNSET:
            field_dict["counterparty_id"] = counterparty_id
        if decision is not UNSET:
            field_dict["decision"] = decision
        if purpose_id is not UNSET:
            field_dict["purpose_id"] = purpose_id
        if revert is not UNSET:
            field_dict["revert"] = revert
        if set_description is not UNSET:
            field_dict["set_description"] = set_description
        if splits is not UNSET:
            field_dict["splits"] = splits
        if tags is not UNSET:
            field_dict["tags"] = tags
        if transfer_account_id is not UNSET:
            field_dict["transfer_account_id"] = transfer_account_id

        return field_dict

    @classmethod
    def from_dict(cls: type[T], src_dict: Mapping[str, Any]) -> T:
        from ..models.row_split import RowSplit  # noqa: PLC0415

        d = dict(src_dict)

        def _parse_category_id(data: object) -> None | Unset | UUID:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, str):
                    raise TypeError()
                category_id_type_0 = UUID(data)

                return category_id_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(None | Unset | UUID, data)

        category_id = _parse_category_id(d.pop("category_id", UNSET))

        def _parse_confirmed(data: object) -> bool | None | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(bool | None | Unset, data)

        confirmed = _parse_confirmed(d.pop("confirmed", UNSET))

        def _parse_counterparty_id(data: object) -> None | Unset | UUID:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, str):
                    raise TypeError()
                counterparty_id_type_0 = UUID(data)

                return counterparty_id_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(None | Unset | UUID, data)

        counterparty_id = _parse_counterparty_id(d.pop("counterparty_id", UNSET))

        def _parse_decision(data: object) -> Decision | None | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, str):
                    raise TypeError()
                decision_type_0 = Decision(data)

                return decision_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(Decision | None | Unset, data)

        decision = _parse_decision(d.pop("decision", UNSET))

        def _parse_purpose_id(data: object) -> None | Unset | UUID:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, str):
                    raise TypeError()
                purpose_id_type_0 = UUID(data)

                return purpose_id_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(None | Unset | UUID, data)

        purpose_id = _parse_purpose_id(d.pop("purpose_id", UNSET))

        _revert = d.pop("revert", UNSET)
        revert: list[Label] | Unset = UNSET
        if _revert is not UNSET:
            revert = []
            for revert_item_data in _revert:
                revert_item = Label(revert_item_data)

                revert.append(revert_item)

        def _parse_set_description(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        set_description = _parse_set_description(d.pop("set_description", UNSET))

        def _parse_splits(data: object) -> list[RowSplit] | None | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, list):
                    raise TypeError()
                splits_type_0 = []
                _splits_type_0 = data
                for splits_type_0_item_data in _splits_type_0:
                    splits_type_0_item = RowSplit.from_dict(splits_type_0_item_data)

                    splits_type_0.append(splits_type_0_item)

                return splits_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(list[RowSplit] | None | Unset, data)

        splits = _parse_splits(d.pop("splits", UNSET))

        def _parse_tags(data: object) -> list[str] | None | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, list):
                    raise TypeError()
                tags_type_0 = cast(list[str], data)

                return tags_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(list[str] | None | Unset, data)

        tags = _parse_tags(d.pop("tags", UNSET))

        def _parse_transfer_account_id(data: object) -> None | Unset | UUID:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, str):
                    raise TypeError()
                transfer_account_id_type_0 = UUID(data)

                return transfer_account_id_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(None | Unset | UUID, data)

        transfer_account_id = _parse_transfer_account_id(d.pop("transfer_account_id", UNSET))

        row_update = cls(
            category_id=category_id,
            confirmed=confirmed,
            counterparty_id=counterparty_id,
            decision=decision,
            purpose_id=purpose_id,
            revert=revert,
            set_description=set_description,
            splits=splits,
            tags=tags,
            transfer_account_id=transfer_account_id,
        )

        return row_update
