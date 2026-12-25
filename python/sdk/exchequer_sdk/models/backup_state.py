from enum import StrEnum


class BackupState(StrEnum):
    OFF = "off"
    OK = "ok"
    OLD_CONTAINER = "old_container"
    OVERDUE = "overdue"
    OVER_LIMIT = "over_limit"
    UNREACHABLE = "unreachable"
    UPGRADE_BLOCKED = "upgrade_blocked"

    def __str__(self) -> str:
        return str(self.value)
