from __future__ import annotations

import datetime
from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, TypeVar, cast

from attrs import define as _attrs_define
from attrs import field as _attrs_field

from ..models.backup_state import BackupState
from ..types import UNSET, Unset

if TYPE_CHECKING:
    from ..models.available_backup import AvailableBackup
    from ..models.backup_failure import BackupFailure
    from ..models.last_backup import LastBackup
    from ..models.stored_backups import StoredBackups


T = TypeVar("T", bound="BackupStatus")


@_attrs_define
class BackupStatus:
    """
    Attributes:
        backups (list[AvailableBackup]): Every stored backup, newest first.
        state (BackupState):
        last_backup (LastBackup | None | Unset):
        last_failure (BackupFailure | None | Unset):
        stored (None | StoredBackups | Unset):
        unsaved_since (datetime.datetime | None | Unset): When the first change that isn't backed up yet was made.
    """

    backups: list[AvailableBackup]
    state: BackupState
    last_backup: LastBackup | None | Unset = UNSET
    last_failure: BackupFailure | None | Unset = UNSET
    stored: None | StoredBackups | Unset = UNSET
    unsaved_since: datetime.datetime | None | Unset = UNSET
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        from ..models.backup_failure import BackupFailure  # noqa: PLC0415
        from ..models.last_backup import LastBackup  # noqa: PLC0415
        from ..models.stored_backups import StoredBackups  # noqa: PLC0415

        backups = []
        for backups_item_data in self.backups:
            backups_item = backups_item_data.to_dict()
            backups.append(backups_item)

        state = self.state.value

        last_backup: dict[str, Any] | None | Unset
        if isinstance(self.last_backup, Unset):
            last_backup = UNSET
        elif isinstance(self.last_backup, LastBackup):
            last_backup = self.last_backup.to_dict()
        else:
            last_backup = self.last_backup

        last_failure: dict[str, Any] | None | Unset
        if isinstance(self.last_failure, Unset):
            last_failure = UNSET
        elif isinstance(self.last_failure, BackupFailure):
            last_failure = self.last_failure.to_dict()
        else:
            last_failure = self.last_failure

        stored: dict[str, Any] | None | Unset
        if isinstance(self.stored, Unset):
            stored = UNSET
        elif isinstance(self.stored, StoredBackups):
            stored = self.stored.to_dict()
        else:
            stored = self.stored

        unsaved_since: None | str | Unset
        if isinstance(self.unsaved_since, Unset):
            unsaved_since = UNSET
        elif isinstance(self.unsaved_since, datetime.datetime):
            unsaved_since = self.unsaved_since.isoformat()
        else:
            unsaved_since = self.unsaved_since

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update(
            {
                "backups": backups,
                "state": state,
            }
        )
        if last_backup is not UNSET:
            field_dict["last_backup"] = last_backup
        if last_failure is not UNSET:
            field_dict["last_failure"] = last_failure
        if stored is not UNSET:
            field_dict["stored"] = stored
        if unsaved_since is not UNSET:
            field_dict["unsaved_since"] = unsaved_since

        return field_dict

    @classmethod
    def from_dict(cls: type[T], src_dict: Mapping[str, Any]) -> T:
        from ..models.available_backup import AvailableBackup  # noqa: PLC0415
        from ..models.backup_failure import BackupFailure  # noqa: PLC0415
        from ..models.last_backup import LastBackup  # noqa: PLC0415
        from ..models.stored_backups import StoredBackups  # noqa: PLC0415

        d = dict(src_dict)
        backups = []
        _backups = d.pop("backups")
        for backups_item_data in _backups:
            backups_item = AvailableBackup.from_dict(backups_item_data)

            backups.append(backups_item)

        state = BackupState(d.pop("state"))

        def _parse_last_backup(data: object) -> LastBackup | None | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, dict):
                    raise TypeError()
                last_backup_type_0 = LastBackup.from_dict(data)

                return last_backup_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(LastBackup | None | Unset, data)

        last_backup = _parse_last_backup(d.pop("last_backup", UNSET))

        def _parse_last_failure(data: object) -> BackupFailure | None | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, dict):
                    raise TypeError()
                last_failure_type_0 = BackupFailure.from_dict(data)

                return last_failure_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(BackupFailure | None | Unset, data)

        last_failure = _parse_last_failure(d.pop("last_failure", UNSET))

        def _parse_stored(data: object) -> None | StoredBackups | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, dict):
                    raise TypeError()
                stored_type_0 = StoredBackups.from_dict(data)

                return stored_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(None | StoredBackups | Unset, data)

        stored = _parse_stored(d.pop("stored", UNSET))

        def _parse_unsaved_since(data: object) -> datetime.datetime | None | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, str):
                    raise TypeError()
                unsaved_since_type_0 = datetime.datetime.fromisoformat(data)

                return unsaved_since_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(datetime.datetime | None | Unset, data)

        unsaved_since = _parse_unsaved_since(d.pop("unsaved_since", UNSET))

        backup_status = cls(
            backups=backups,
            state=state,
            last_backup=last_backup,
            last_failure=last_failure,
            stored=stored,
            unsaved_since=unsaved_since,
        )

        backup_status.additional_properties = d
        return backup_status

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
