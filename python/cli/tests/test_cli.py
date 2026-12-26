"""The CLI's configuration and what it shows, without a server."""

import datetime
from importlib.metadata import version
from pathlib import Path
from uuid import UUID

import pytest

from exchequer_cli import config
from exchequer_cli.cli import main
from exchequer_cli.imports import Names, choice, row_line, statement_line, unconfirmed_question
from exchequer_sdk.models import (
    Decision,
    LedgerBalance,
    Readiness,
    ReviewState,
    RowSplit,
    RowStatus,
    SkippedLine,
    StagedRow,
    StagedRowRaw,
    StagedStatement,
    StateCounts,
    TransferPair,
)

CARD = UUID(int=1)


def test_version(capsys: pytest.CaptureFixture[str]):
    with pytest.raises(SystemExit) as exit:
        main(["--version"])
    assert (exit.value.code, capsys.readouterr().out) == (0, version("exchequer-cli") + "\n")


def test_a_missing_file_is_a_usage_error(tmp_path: Path, capsys: pytest.CaptureFixture[str]):
    with pytest.raises(SystemExit) as exit:
        main(["import", str(tmp_path / "missing.ofx")])
    assert exit.value.code == 2
    assert "is not a file" in capsys.readouterr().err


def test_a_group_alone_prints_its_help(capsys: pytest.CaptureFixture[str]):
    assert main(["prices"]) == 2
    assert "refresh" in capsys.readouterr().out


def test_config_from_env_or_file(tmp_path: Path):
    token = tmp_path / "token"
    token.write_text("  secret\n")
    c = config.load({"EXCHEQUER_URL": "https://x.example/", "EXCHEQUER_TOKEN_FILE": str(token)})
    assert (c.url, c.token()) == ("https://x.example", "secret")

    file = tmp_path / "config.toml"
    file.write_text(f'url = "https://y.example"\ntoken_file = "{token}"\n')
    assert config.load({}, file).url == "https://y.example"
    with pytest.raises(config.ConfigError):
        config.load({}, tmp_path / "missing.toml")
    token.write_text("")
    with pytest.raises(config.ConfigError, match="empty"):
        config.load({}, file).token()


def test_a_statement_shows_its_account_counts_and_balance():
    names = Names(accounts={CARD: "Alex · Card"})
    s = StagedStatement(
        commodity_id=UUID(int=9),
        rows=StateCounts(incomplete=0, unconfirmed=2, ready=3, omitted=1),
        state=ReviewState.READY,
        confirmed=False,
        position=0,
        skipped=[SkippedLine(line=4, reason="unreadable date")],
        account_id=CARD,
        account_suggested=False,
        number_last4="2222",
        ledger=LedgerBalance(amount="-50.00", date=datetime.date(2026, 3, 31)),
    )
    assert statement_line(s, names) == (
        "  …2222 → ✓ Alex · Card: ✗ incomplete 0 · ⚠ unconfirmed 2 · ✓ ready 3 · ⊘ omitted 1"
        " · all 6; bank balance -50.00 on 2026-03-31; 1 unreadable lines"
    )
    s.state = ReviewState.UNCONFIRMED
    assert statement_line(s, names).startswith("  …2222 → ⚠ Alex · Card: ")
    s.account_id = None
    s.number_last4 = None
    s.state = ReviewState.INCOMPLETE
    assert statement_line(s, names).startswith("  no number → ✗ no account: ")


def test_a_row_and_what_it_can_become():
    r = StagedRow(
        amount="-80.00",
        date=datetime.date(2026, 3, 2),
        decided=False,
        confirmed=False,
        description="GROCER",
        position=0,
        raw=StagedRowRaw(),
        statement=0,
        status=RowStatus.POSSIBLE_DUPLICATE,
        options=[Decision.ADD, Decision.OMIT],
        state=ReviewState.OMITTED,
        tags=[],
        chosen=[],
        suggestions=[],
        missing=[],
        not_applicable=[],
        splits=[],
    )
    assert row_line(r, "2026-03-01 'Groceries'") == (
        "2026-03-02        -80.00  GROCER"
        + " " * 34
        + "  ⊘ possible duplicate of 2026-03-01 'Groceries'"
    )
    # A transfer pair names its other side.
    r.status = RowStatus.TRANSFER_PAIR
    r.transfer_pair = TransferPair(
        import_id=UUID(int=5),
        statement=0,
        position=3,
        account_id=CARD,
        date=datetime.date(2026, 3, 1),
        description="PAYMENT",
    )
    assert row_line(r, None, Names(accounts={CARD: "Alex · Card"})).endswith(
        "transfer pair with Alex · Card: 2026-03-01 'PAYMENT'"
    )
    # A split row says so.
    r.status = RowStatus.NEW
    r.transfer_pair = None
    r.splits = [RowSplit(amount="50.00"), RowSplit(amount="30.00")]
    assert row_line(r).endswith("new, split 2 ways")
    # Choices in words: a transfer pair is added as one transfer.
    assert choice(RowStatus.NEW, Decision.ADD) == "add"
    assert choice(RowStatus.TRANSFER_PAIR, Decision.ADD) == "add as one transfer"
    assert choice(RowStatus.TRANSFER_PAIR, Decision.ADD_SEPARATELY) == "add separately"
    assert choice(RowStatus.DUPLICATE, Decision.OMIT) == "omit"


def test_committing_unconfirmed_asks_first():
    def readiness(rows: int, accounts: int) -> Readiness:
        return Readiness(
            state=ReviewState.UNCONFIRMED,
            rows=StateCounts(incomplete=0, unconfirmed=rows, ready=0, omitted=0),
            no_account=0,
            accounts_unconfirmed=accounts,
            adds=0,
        )

    assert unconfirmed_question(readiness(0, 0)) == ""
    assert unconfirmed_question(readiness(1, 0)) == "⚠ 1 row is unconfirmed; commit as shown?"
    assert unconfirmed_question(readiness(4, 1)) == (
        "⚠ 4 rows and 1 statement are unconfirmed; commit as shown?"
    )


def test_accounts_are_found_by_full_or_short_name():
    names = Names(accounts={CARD: "Alex · Card", UUID(int=2): "Sam · Card"})
    assert names.find("Alex · Card") == CARD
    with pytest.raises(Exception, match="no single account"):
        names.find("Card")
