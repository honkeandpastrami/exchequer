# How the ledger works

Examples use a fictional household: *Alex*, *Sam*, and *Studio*, a small business run by Sam.

## Terms

| Term | Meaning |
|---|---|
| **Party** | Who money belongs to or is for: the *Household*, a person or a business |
| **Account** | Something of yours that holds value. It has one **owner**, a party, and holds any number of commodities |
| **Liquid** | Checking, savings and cards are. Investments and loans aren't |
| **Commodity** | A currency, security, fund or crypto |
| **Counterparty** | Anyone outside: a store, an employer. *Cash* is one, not an account |
| **Transaction** | One real event: a date, a description and its splits |
| **Split** | One movement, from an account or counterparty to another |
| **Purpose** | The party an income or expense was *for* |
| **Category** | What kind of income or expense it was |
| **Recurring** | An expense or income expected again and again, with a schedule (an iCalendar recurrence rule) and its amounts, each from a day on. Splits pay it; it never makes a transaction |
| **Due date** | A day a recurring one is expected, paid by one transaction. What's expected is its amount from the last day on or before it; a payment at a new price adds one, from the next due date on. It's **late** once its account has later transactions and it isn't paid |

## Kinds of split

The kind is derived from the two sides, never stored:

| From | To | Kind |
|---|---|---|
| account | counterparty | expense |
| counterparty | account | income |
| liquid account | non-liquid account | expense |
| non-liquid account | liquid account | income |
| account | account, both liquid or both not, same commodity | transfer |
| account | account, both liquid or both not, other commodity | conversion |
| counterparty | counterparty | refused |

- Every income and expense on a liquid account needs a purpose and a category. Nothing else
  has them.
- When both sides have the same commodity, both amounts are equal. When they don't, their
  ratio is the rate.
- An opening balance or a reconciliation is an **adjustment**: a date and a signed amount on
  one account, neither income nor expense.

## Who owes whom

Every party, person or business, settles with the Household, never with another party. The
Household funds every business.

Amounts are in USD, at the last known price on the transaction's date. A split with no price
is listed and left out.

| Event | Claim |
|---|---|
| Expense where owner and purpose differ: groceries on Alex's card, for the Household | Household owes Alex |
| Income where they differ: Alex's salary, for the Household | Alex owes Household |
| Stipend, set per person and month | Household owes the person |
| Transfer between liquid accounts of different owners | None: it's a **settlement payment**, and pays claims |
| Anything else | None |

Between two parties, a claim or a payment counts once for each, with the Household. If Sam
pays for something for Studio, then Studio owes the Household and the Household owes Sam.

## The monthly statement

For each party, in month M:

```
due         = claims in M              (above 0: the party pays the Household)
paid        = settlement payments for M
carried     = outstanding at the end of M − 1
outstanding = carried + due − paid
```

- A payment settles the month before the one it's made in, unless its split names another.
- A business needn't settle to zero: what's outstanding is its net funding.
- Closing a month refuses edits to it, against accidents. It can always be reopened.
- Closing freezes no amounts: these rules apply to closed months too, and a later fix to one
  changes what's carried into the months after it.
