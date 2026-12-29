use time::macros::date;

use super::*;

const CHECKING: Uuid = Uuid::from_u128(1);
const CARD: Uuid = Uuid::from_u128(2);
const DINING: Uuid = Uuid::from_u128(3);
const GROCERIES: Uuid = Uuid::from_u128(4);

fn example(transaction: u128, account: Uuid, counterparty: Value, category: Value) -> Example {
    Example {
        transaction: Uuid::from_u128(transaction),
        account,
        date: date!(2026 - 01 - 01),
        amount: Decimal::ONE,
        description: String::new(),
        raw: serde_json::Value::Null,
        bank: None,
        labels: Labels {
            counterparty,
            category,
            ..Labels::default()
        },
    }
}

#[test]
fn an_answer_is_wrong_if_the_transaction_has_another_value() {
    let examples = [
        example(10, CARD, Value::None, Value::Id(DINING)),
        example(11, CARD, Value::Account(CHECKING), Value::None),
        example(11, CHECKING, Value::Account(CARD), Value::None),
    ];
    let answer = |transaction, label, suggested| Answer {
        transaction: Uuid::from_u128(transaction),
        label,
        suggested: Some(suggested),
    };
    let wrong = corrections(
        &[CHECKING, CARD],
        &examples,
        [
            answer(10, Label::Category, DINING),
            answer(10, Label::Category, GROCERIES),
            // Either side of a transfer.
            answer(11, Label::Counterparty, CARD),
            answer(11, Label::Counterparty, CHECKING),
            // No longer an example.
            answer(12, Label::Category, DINING),
        ],
    );
    assert_eq!(
        wrong,
        [Correction {
            transaction: Uuid::from_u128(10),
            label: Label::Category,
            wrong: Value::Id(GROCERIES),
        }]
    );
}
