use super::*;

const RIGHT: Outcome = Outcome(Some((true, 950)));
const UNSURE: Outcome = Outcome(Some((true, 420)));
const WRONG: Outcome = Outcome(Some((false, 1000)));
const NONE: Outcome = Outcome(None);

fn of(rows: &[&[Outcome]]) -> Outcomes {
    let row = |r: &&[Outcome]| Label::ALL.into_iter().zip(r.iter().copied()).collect();
    Outcomes {
        rows: rows.iter().map(row).collect(),
        accounts: vec![RIGHT],
    }
}

#[test]
fn a_version_is_counted_next_to_the_base() {
    let base = of(&[&[RIGHT, RIGHT], &[NONE, WRONG]]);
    let this = of(&[&[RIGHT, WRONG], &[UNSURE, RIGHT]]);
    let mut t = Tally::default();
    t.add(&base, &this);
    assert_eq!(
        t.labels[&Label::Counterparty],
        Counts {
            asked: 2,
            right: 2,
            sure: 1,
            sure_right: 1,
            gained: 1,
            lost: 0,
        }
    );
    assert_eq!(
        t.labels[&Label::Category],
        Counts {
            asked: 2,
            right: 1,
            sure: 2,
            sure_right: 1,
            gained: 1,
            lost: 1,
        }
    );
    assert_eq!(
        (t.transactions, t.all_right, t.all_sure, t.all_sure_right),
        (2, 1, 1, 0)
    );
    assert_eq!((t.bins[9], t.bins[4]), ((3, 2), (1, 1)));
    // Periods add up.
    t.add(&base, &this);
    assert_eq!((t.transactions, t.accounts.asked), (4, 2));
}
