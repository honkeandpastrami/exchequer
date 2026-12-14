from enum import StrEnum


class CheckStatus(StrEnum):
    AMBIGUOUS = "ambiguous"
    MATCHES = "matches"
    OPEN = "open"
    RESOLVED = "resolved"
    TOO_BUSY = "too_busy"

    def __str__(self) -> str:
        return str(self.value)
