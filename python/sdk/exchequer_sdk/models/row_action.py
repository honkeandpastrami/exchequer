from enum import StrEnum


class RowAction(StrEnum):
    ADD = "add"
    CHANGE = "change"
    DELETE = "delete"
    DROP = "drop"

    def __str__(self) -> str:
        return str(self.value)
