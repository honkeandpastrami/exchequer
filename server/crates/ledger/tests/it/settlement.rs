//! Household settlement on the fictional household: Alex,
//! Sam and Studio settle with the Household.

use crate::common;

use std::collections::BTreeMap;

use common::*;
use ledger::settlement::{Effect, Item, LineKind, Settlement, SettlementError, SplitRef};
use ledger::*;
use proptest::prelude::*;
use time::Date;
use time::macros::date;

#[test]
fn effects_follow_the_claims_table() {
    let h = H::new();
    let claim = |debtor, creditor| Effect::Claim { debtor, creditor };

    // Groceries on Alex Credit for the Household: the Household owes Alex.
    assert_eq!(
        h.effect(&spend(&h, h.alex_credit, "80", h.household))
            .unwrap(),
        Some((claim(h.household, h.alex), amt("80")))
    );
    // Salary into Alex Checking for the Household: Alex owes the Household.
    let salary = Split {
        purpose: Some(h.household),
        category: Some(h.groceries),
        ..split(
            Side::Counterparty(Some(h.store)),
            Side::Account(h.alex_checking),
            h.usd,
            "3000",
        )
    };
    assert_eq!(
        h.effect(&salary).unwrap(),
        Some((claim(h.alex, h.household), amt("3000")))
    );
    // Studio supplies on Sam Credit: Studio owes Sam.
    assert_eq!(
        h.effect(&spend(&h, h.sam_credit, "100", h.studio)).unwrap(),
        Some((claim(h.studio, h.sam), amt("100")))
    );
    // Owner = purpose: nothing.
    assert_eq!(
        h.effect(&spend(&h, h.alex_credit, "5", h.alex)).unwrap(),
        None
    );

    // Money out of an investment is income: for the Household, into Joint
    // Savings it simply becomes shared; into Alex Checking, Alex holds it for
    // the Household.
    let into_joint = crossing(&h, h.alex_brokerage, h.joint_savings, "10000", h.household);
    assert_eq!(h.effect(&into_joint).unwrap(), None);
    let into_alex = crossing(&h, h.alex_brokerage, h.alex_checking, "10000", h.household);
    assert_eq!(
        h.effect(&into_alex).unwrap(),
        Some((claim(h.alex, h.household), amt("10000")))
    );
    let kept = Split {
        purpose: Some(h.alex),
        ..into_alex
    };
    assert_eq!(h.effect(&kept).unwrap(), None);

    // Money into an investment or a loan is an expense: for the Household,
    // from Alex Checking, the Household owes Alex.
    let principal = crossing(&h, h.alex_checking, h.mortgage, "50", h.household);
    assert_eq!(
        h.effect(&principal).unwrap(),
        Some((claim(h.household, h.alex), amt("50")))
    );
    let principal = crossing(&h, h.joint_savings, h.mortgage, "50", h.household);
    assert_eq!(h.effect(&principal).unwrap(), None);

    // Transfers between liquid accounts of different owners are payments.
    for (from, to, payer, payee) in [
        (h.alex_checking, h.joint_savings, h.alex, h.household),
        (h.joint_savings, h.alex_checking, h.household, h.alex),
    ] {
        assert_eq!(
            h.effect(&transfer(&h, from, to, "50")).unwrap(),
            Some((Effect::Payment { payer, payee }, amt("50")))
        );
    }
    // Within one owner: nothing.
    let card = transfer(&h, h.alex_checking, h.alex_credit, "50");
    assert_eq!(h.effect(&card).unwrap(), None);
    let buy = Split {
        to: Leg {
            side: Side::Account(h.alex_brokerage),
            commodity: h.acme,
            quantity: amt("2"),
        },
        ..transfer(&h, h.alex_brokerage, h.alex_brokerage, "300")
    };
    assert_eq!(h.effect(&buy).unwrap(), None);
}

#[test]
fn values_are_in_the_household_currency() {
    let h = H::new();
    // Spent in EUR from a EUR account: no USD value until prices exist.
    let eur = Split {
        purpose: Some(h.household),
        category: Some(h.groceries),
        ..split(
            Side::Account(h.alex_eur),
            Side::Counterparty(Some(h.store)),
            h.eur,
            "90",
        )
    };
    assert_eq!(h.effect(&eur).unwrap_err(), SettlementError::Unpriced);
    // A EUR purchase charged in USD: the card's USD leg is the value.
    let charged = Split {
        to: Leg {
            side: Side::Counterparty(Some(h.store)),
            commodity: h.eur,
            quantity: amt("100"),
        },
        ..spend(&h, h.alex_credit, "110.40", h.household)
    };
    assert_eq!(h.effect(&charged).unwrap().unwrap().1, amt("110.40"));
}

#[test]
fn a_settled_month() {
    let h = H::new();
    let items = h.items(&[
        (
            date!(2026 - 06 - 03),
            spend(&h, h.alex_credit, "80", h.household),
        ),
        (
            date!(2026 - 06 - 20),
            spend(&h, h.alex_credit, "20", h.household),
        ),
        (
            date!(2026 - 06 - 25),
            spend(&h, h.sam_credit, "40", h.household),
        ),
        // Paid early in July, so it settles June.
        (
            date!(2026 - 07 - 02),
            transfer(&h, h.joint_savings, h.alex_checking, "600"),
        ),
    ]);
    let params = BTreeMap::from([(month("2026-06"), params(&[(h.alex, "500"), (h.sam, "0")]))]);
    let s = Settlement::compute(&h.parties, &params, &items, month("2026-12")).unwrap();

    let june = s.statement(month("2026-06")).unwrap();
    assert_eq!(june.params_from, Some(month("2026-06")));
    let alex = june.parties.iter().find(|e| e.party == h.alex).unwrap();
    assert_eq!(alex.claims, amt("-100"));
    assert_eq!(alex.stipend, amt("500"));
    assert_eq!(alex.due, amt("-600"));
    assert_eq!(alex.paid, amt("-600"));
    assert_eq!(alex.outstanding, Amount::ZERO);
    assert_eq!(alex.implied_stipend().unwrap(), amt("500"));
    assert_eq!(
        alex.lines.iter().map(|l| l.kind).collect::<Vec<_>>(),
        [LineKind::Claim, LineKind::Claim, LineKind::Payment]
    );

    let sam = june.parties.iter().find(|e| e.party == h.sam).unwrap();
    assert_eq!(sam.outstanding, amt("-40"), "the Household still owes Sam");

    // July carries June's parameters forward: Alex's stipend is due again.
    let july = s.statement(month("2026-07")).unwrap();
    assert_eq!(july.params_from, Some(month("2026-06")));
    let alex = july.parties.iter().find(|e| e.party == h.alex).unwrap();
    assert_eq!(
        (alex.due, alex.paid, alex.lines.len()),
        (amt("-500"), Amount::ZERO, 0)
    );
    assert_eq!(alex.outstanding, amt("-500"));
    // What June left unsettled is carried into July.
    assert_eq!(alex.carried, Amount::ZERO);
    let sam = july.parties.iter().find(|e| e.party == h.sam).unwrap();
    assert_eq!(sam.carried, amt("-40"));
    assert_eq!(
        sam.outstanding,
        Amount::sum([sam.carried, sam.due, -sam.paid]).unwrap()
    );
}

/// What parties owe or pay each other goes through the Household.
#[test]
fn every_party_settles_with_the_household() {
    let h = H::new();
    let items = h.items(&[
        // Sam pays for Studio.
        (
            date!(2026 - 06 - 10),
            spend(&h, h.sam_credit, "100", h.studio),
        ),
        // Alex pays Sam.
        (
            date!(2026 - 07 - 02),
            transfer(&h, h.alex_checking, h.sam_credit, "30"),
        ),
    ]);
    let s = Settlement::compute(&h.parties, &BTreeMap::new(), &items, month("2026-12")).unwrap();
    let june = s.statement(month("2026-06")).unwrap();
    let of = |party| june.parties.iter().find(|p| p.party == party).unwrap();

    assert_eq!(june.parties.len(), 3, "the Household has no statement");
    assert_eq!(of(h.studio).claims, amt("100"));
    assert_eq!(of(h.studio).outstanding, amt("100"));
    assert_eq!(of(h.alex).paid, amt("30"));
    assert_eq!(of(h.alex).outstanding, amt("-30"));
    let sam = of(h.sam);
    assert_eq!((sam.claims, sam.paid), (amt("-100"), amt("-30")));
    assert_eq!(sam.outstanding, amt("-70"));
    assert_eq!(sam.lines.len(), 2);
}

#[test]
fn proceeds_moved_on_settle_like_any_claim() {
    let h = H::new();
    let items = h.items(&[
        (
            date!(2026 - 05 - 20),
            crossing(&h, h.alex_brokerage, h.alex_checking, "10000", h.household),
        ),
        (
            date!(2026 - 05 - 28),
            spend(&h, h.alex_credit, "80", h.household),
        ),
        // Moved on to shared savings in June: a payment for May.
        (
            date!(2026 - 06 - 03),
            transfer(&h, h.alex_checking, h.joint_savings, "10000"),
        ),
        (
            date!(2026 - 06 - 05),
            transfer(&h, h.joint_savings, h.alex_checking, "80"),
        ),
    ]);
    let s = Settlement::compute(&h.parties, &BTreeMap::new(), &items, month("2026-12")).unwrap();
    let alex = |m: &str| {
        s.statement(month(m))
            .unwrap()
            .parties
            .into_iter()
            .find(|e| e.party == h.alex)
            .unwrap()
    };
    let may = alex("2026-05");
    assert_eq!(may.claims, amt("9920"));
    assert_eq!(may.paid, amt("9920"));
    assert_eq!(may.outstanding, Amount::ZERO);
    assert!(
        may.lines
            .iter()
            .all(|l| matches!(l.kind, LineKind::Claim | LineKind::Payment))
    );
}

#[test]
fn a_payment_can_settle_any_month() {
    let h = H::new();
    let mut items = h.items(&[
        (
            date!(2026 - 03 - 10),
            spend(&h, h.alex_credit, "70", h.household),
        ),
        (
            date!(2026 - 03 - 12),
            transfer(&h, h.joint_savings, h.alex_checking, "70"),
        ),
    ]);
    items[1].settles = Some(month("2026-03"));
    let s = Settlement::compute(&h.parties, &BTreeMap::new(), &items, month("2026-12")).unwrap();
    let march = s.statement(month("2026-03")).unwrap();
    let alex = march.parties.iter().find(|e| e.party == h.alex).unwrap();
    assert_eq!(
        (alex.due, alex.paid, alex.outstanding),
        (amt("-70"), amt("-70"), Amount::ZERO)
    );
    assert_eq!(march.params_from, None);
    let feb = s.statement(month("2026-02")).unwrap();
    assert!(feb.parties.iter().all(|e| e.outstanding.is_zero()));
}

proptest! {
    /// Whatever the claims, paying each claim back in the
    /// month it counts in leaves nothing outstanding for any party.
    #[test]
    fn paid_back_claims_net_to_zero(
        claims in prop::collection::vec((0usize..4, 0usize..4, 1u32..100_000, 1u8..=12), 0..30),
    ) {
        let h = H::new();
        let ids = [h.household, h.alex, h.sam, h.studio];
        let mut items = Vec::new();
        for (i, (a, b, cents, m)) in claims.into_iter().enumerate() {
            if a == b {
                continue;
            }
            let date = Date::from_calendar_date(2026, m.try_into().unwrap(), 15).unwrap();
            let amount = Amount::from_decimal(rust_decimal::Decimal::new(cents.into(), 2));
            let source = |position| SplitRef { transaction: TransactionId::new(), position };
            items.push(Item {
                source: source(i),
                date,
                effect: Effect::Claim { debtor: ids[a], creditor: ids[b] },
                amount,
                settles: None,
            });
            items.push(Item {
                source: source(i),
                date,
                effect: Effect::Payment { payer: ids[a], payee: ids[b] },
                amount,
                settles: Some(Month::of(date)),
            });
        }
        let s = Settlement::compute(&h.parties, &BTreeMap::new(), &items, month("2026-12")).unwrap();
        for m in 1..=12 {
            let st = s.statement(Month::new(2026, m).unwrap()).unwrap();
            for e in st.parties {
                prop_assert_eq!(e.due, e.paid);
                prop_assert!(e.outstanding.is_zero());
            }
        }
    }
}

#[test]
fn unknown_parties_are_refused() {
    let h = H::new();
    let bad = BTreeMap::from([(month("2026-01"), params(&[(PartyId::new(), "1")]))]);
    assert!(matches!(
        Settlement::compute(&h.parties, &bad, &[], month("2026-12")),
        Err(SettlementError::UnknownParty(_))
    ));
    assert_eq!(
        Settlement::compute(&[], &BTreeMap::new(), &[], month("2026-12")).unwrap_err(),
        SettlementError::HouseholdCount(0)
    );
}

#[test]
fn only_payments_settle_a_month() {
    let h = H::new();
    let settles = Some(month("2026-05"));
    let payment = Split {
        settles,
        ..transfer(&h, h.alex_checking, h.joint_savings, "50")
    };
    assert!(payment.classify(&h.book).is_ok());
    for s in [
        transfer(&h, h.alex_checking, h.alex_credit, "50"),
        crossing(&h, h.alex_brokerage, h.alex_checking, "50", h.household),
        spend(&h, h.alex_credit, "50", h.household),
    ] {
        let s = Split { settles, ..s };
        assert_eq!(
            s.classify(&h.book).unwrap_err(),
            SplitError::SettlesNotAllowed
        );
    }
}

#[test]
fn settlement_starts_with_the_first_month_with_parameters() {
    let h = H::new();
    // Paid in January for December, whose claims were never recorded.
    let items = h.items(&[
        (
            date!(2026 - 01 - 10),
            transfer(&h, h.alex_checking, h.joint_savings, "700"),
        ),
        (
            date!(2026 - 01 - 20),
            spend(&h, h.alex_credit, "50", h.household),
        ),
    ]);
    let params = BTreeMap::from([(month("2026-01"), params(&[(h.alex, "0")]))]);
    let s = Settlement::compute(&h.parties, &params, &items, month("2026-12")).unwrap();
    let alex = |m: &str| {
        s.statement(month(m))
            .unwrap()
            .parties
            .into_iter()
            .find(|e| e.party == h.alex)
            .unwrap()
    };
    assert_eq!(alex("2026-01").outstanding, amt("-50"));
    // December itself still shows what happened in it.
    assert_eq!(alex("2025-12").paid, amt("700"));
    assert_eq!(alex("2025-12").outstanding, amt("-700"));
}
