from enum import StrEnum


class AdjustmentType(StrEnum):
    OPENING_BALANCE = "opening_balance"
    RECONCILIATION = "reconciliation"

    def __str__(self) -> str:
        return str(self.value)
