from enum import StrEnum


class ReviewState(StrEnum):
    INCOMPLETE = "incomplete"
    OMITTED = "omitted"
    READY = "ready"
    UNCONFIRMED = "unconfirmed"

    def __str__(self) -> str:
        return str(self.value)
