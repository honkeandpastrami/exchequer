use serde_json::json;

use super::*;

const ALEX: &str = "00000000-0000-0000-0000-000000000001";
const SAM: &str = "00000000-0000-0000-0000-000000000002";
const HERS: &str = "00000000-0000-0000-0000-000000000003";
const HIS: &str = "00000000-0000-0000-0000-000000000004";
const GONE: &str = "00000000-0000-0000-0000-000000000009";

fn names() -> Names {
    let mut n = Names {
        items: HashMap::new(),
        named: HashMap::new(),
        labels: HashMap::new(),
    };
    n.add(
        Of::Party,
        vec![
            json!({ "id": ALEX, "name": "Alex" }),
            json!({ "id": SAM, "name": "Sam" }),
        ],
    );
    n.add(
        Of::Account,
        vec![
            json!({ "id": HERS, "name": "Checking", "owner_id": ALEX }),
            json!({ "id": HIS, "name": "Checking", "owner_id": SAM }),
        ],
    );
    n
}

#[test]
fn names_are_looked_up() {
    let n = names();
    let id = |given| n.id(Of::Account, given).map(|i| i.to_string());
    assert_eq!(id(" alex · checking ").unwrap(), HERS);
    assert_eq!(id(HIS).unwrap(), HIS);
    assert_eq!(
        id("Checking").unwrap_err().0,
        "\"Checking\" is more than one account: \"Alex · Checking\", \"Sam · Checking\""
    );
    // An ID of something else isn't an account.
    assert!(id(ALEX).is_err());
    assert_eq!(
        id("Visa").unwrap_err().0,
        "no account named \"Visa\"; there are: \"Alex · Checking\", \"Sam · Checking\""
    );
    let both = n.ids_or_none(Of::Party, &["none".into(), "Sam".into()]);
    assert_eq!(both.unwrap(), [None, Uuid::try_parse(SAM).ok()]);
}

#[test]
fn ids_become_names() {
    let rewritten = names().rewrite(json!({
        "id": GONE,
        "account_id": HERS,
        "purpose_id": null,
        "splits": [{ "owner_id": SAM, "party_id": GONE }],
        "suggestions": [{ "label": "purpose", "value": ALEX, "suggester": {} }],
    }));
    assert_eq!(
        rewritten,
        json!({
            "id": GONE,
            "account": "Alex · Checking",
            "purpose": null,
            "splits": [{ "owner": "Sam", "party_id": GONE }],
            "suggestions": [{ "label": "purpose", "value": "Alex" }],
        })
    );
}

#[test]
fn account_numbers_are_masked() {
    let row = json!({
        "Account Number": "4111-0000-1111-2222",
        "ACCTID": "123456789",
        "Card No.": "1234",
        "Reference": "123456789",
    });
    assert_eq!(
        mask(row),
        json!({
            "Account Number": "…2222",
            "ACCTID": "…6789",
            "Card No.": "1234",
            "Reference": "123456789",
        })
    );
}
