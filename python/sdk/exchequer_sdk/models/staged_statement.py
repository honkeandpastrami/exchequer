from __future__ import annotations

from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, TypeVar, cast
from uuid import UUID

from attrs import define as _attrs_define
from attrs import field as _attrs_field

from ..models.review_state import ReviewState
from ..models.statement_kind import StatementKind
from ..types import UNSET, Unset

if TYPE_CHECKING:
    from ..models.account_suggestion import AccountSuggestion
    from ..models.ledger_balance import LedgerBalance
    from ..models.skipped_line import SkippedLine
    from ..models.state_counts import StateCounts


T = TypeVar("T", bound="StagedStatement")


@_attrs_define
class StagedStatement:
    """One account's part of the file.

    Attributes:
        account_suggested (bool): Whether `account_id` is the suggestion's, not yet the statement's own.
        commodity_id (UUID):
        confirmed (bool): Whether you confirmed the suggested account, making it the
            statement's own.
        position (int):
        rows (StateCounts): How many rows are in each state.
        skipped (list[SkippedLine]):
        state (ReviewState): What a row, a statement or an import needs (design §6.7), shown as its
            colour.
        account_id (None | Unset | UUID): The account the rows are worked out against: the one the file's
            number belongs to, or the one you picked, else a confident
            suggestion (`account_suggested`). `null` until there is one.
        kind (None | StatementKind | Unset):
        ledger (LedgerBalance | None | Unset):
        number_last4 (None | str | Unset): The last four of the account number in the file (CSVs have none). Example:
            6789.
        suggested_account (AccountSuggestion | None | Unset):
    """

    account_suggested: bool
    commodity_id: UUID
    confirmed: bool
    position: int
    rows: StateCounts
    skipped: list[SkippedLine]
    state: ReviewState
    account_id: None | Unset | UUID = UNSET
    kind: None | StatementKind | Unset = UNSET
    ledger: LedgerBalance | None | Unset = UNSET
    number_last4: None | str | Unset = UNSET
    suggested_account: AccountSuggestion | None | Unset = UNSET
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        from ..models.account_suggestion import AccountSuggestion  # noqa: PLC0415
        from ..models.ledger_balance import LedgerBalance  # noqa: PLC0415

        account_suggested = self.account_suggested

        commodity_id = str(self.commodity_id)

        confirmed = self.confirmed

        position = self.position

        rows = self.rows.to_dict()

        skipped = []
        for skipped_item_data in self.skipped:
            skipped_item = skipped_item_data.to_dict()
            skipped.append(skipped_item)

        state = self.state.value

        account_id: None | str | Unset
        if isinstance(self.account_id, Unset):
            account_id = UNSET
        elif isinstance(self.account_id, UUID):
            account_id = str(self.account_id)
        else:
            account_id = self.account_id

        kind: None | str | Unset
        if isinstance(self.kind, Unset):
            kind = UNSET
        elif isinstance(self.kind, StatementKind):
            kind = self.kind.value
        else:
            kind = self.kind

        ledger: dict[str, Any] | None | Unset
        if isinstance(self.ledger, Unset):
            ledger = UNSET
        elif isinstance(self.ledger, LedgerBalance):
            ledger = self.ledger.to_dict()
        else:
            ledger = self.ledger

        number_last4: None | str | Unset
        if isinstance(self.number_last4, Unset):
            number_last4 = UNSET
        else:
            number_last4 = self.number_last4

        suggested_account: dict[str, Any] | None | Unset
        if isinstance(self.suggested_account, Unset):
            suggested_account = UNSET
        elif isinstance(self.suggested_account, AccountSuggestion):
            suggested_account = self.suggested_account.to_dict()
        else:
            suggested_account = self.suggested_account

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update(
            {
                "account_suggested": account_suggested,
                "commodity_id": commodity_id,
                "confirmed": confirmed,
                "position": position,
                "rows": rows,
                "skipped": skipped,
                "state": state,
            }
        )
        if account_id is not UNSET:
            field_dict["account_id"] = account_id
        if kind is not UNSET:
            field_dict["kind"] = kind
        if ledger is not UNSET:
            field_dict["ledger"] = ledger
        if number_last4 is not UNSET:
            field_dict["number_last4"] = number_last4
        if suggested_account is not UNSET:
            field_dict["suggested_account"] = suggested_account

        return field_dict

    @classmethod
    def from_dict(cls: type[T], src_dict: Mapping[str, Any]) -> T:
        from ..models.account_suggestion import AccountSuggestion  # noqa: PLC0415
        from ..models.ledger_balance import LedgerBalance  # noqa: PLC0415
        from ..models.skipped_line import SkippedLine  # noqa: PLC0415
        from ..models.state_counts import StateCounts  # noqa: PLC0415

        d = dict(src_dict)
        account_suggested = d.pop("account_suggested")

        commodity_id = UUID(d.pop("commodity_id"))

        confirmed = d.pop("confirmed")

        position = d.pop("position")

        rows = StateCounts.from_dict(d.pop("rows"))

        skipped = []
        _skipped = d.pop("skipped")
        for skipped_item_data in _skipped:
            skipped_item = SkippedLine.from_dict(skipped_item_data)

            skipped.append(skipped_item)

        state = ReviewState(d.pop("state"))

        def _parse_account_id(data: object) -> None | Unset | UUID:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, str):
                    raise TypeError()
                account_id_type_0 = UUID(data)

                return account_id_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(None | Unset | UUID, data)

        account_id = _parse_account_id(d.pop("account_id", UNSET))

        def _parse_kind(data: object) -> None | StatementKind | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, str):
                    raise TypeError()
                kind_type_0 = StatementKind(data)

                return kind_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(None | StatementKind | Unset, data)

        kind = _parse_kind(d.pop("kind", UNSET))

        def _parse_ledger(data: object) -> LedgerBalance | None | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, dict):
                    raise TypeError()
                ledger_type_0 = LedgerBalance.from_dict(data)

                return ledger_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(LedgerBalance | None | Unset, data)

        ledger = _parse_ledger(d.pop("ledger", UNSET))

        def _parse_number_last4(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        number_last4 = _parse_number_last4(d.pop("number_last4", UNSET))

        def _parse_suggested_account(data: object) -> AccountSuggestion | None | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, dict):
                    raise TypeError()
                suggested_account_type_0 = AccountSuggestion.from_dict(data)

                return suggested_account_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(AccountSuggestion | None | Unset, data)

        suggested_account = _parse_suggested_account(d.pop("suggested_account", UNSET))

        staged_statement = cls(
            account_suggested=account_suggested,
            commodity_id=commodity_id,
            confirmed=confirmed,
            position=position,
            rows=rows,
            skipped=skipped,
            state=state,
            account_id=account_id,
            kind=kind,
            ledger=ledger,
            number_last4=number_last4,
            suggested_account=suggested_account,
        )

        staged_statement.additional_properties = d
        return staged_statement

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
