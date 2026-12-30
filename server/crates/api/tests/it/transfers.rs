//! Transfers in staging: a row's other side may
//! be one of your accounts; two staged rows, in different files, that are
//! the two sides of one transfer are a transfer pair and are committed as
//! one transfer; a transfer already in the ledger makes its other side a
//! duplicate or a possible one. Needs `just db-up`.

use crate::common;

use axum::http::StatusCode;
use common::household::H;
use common::{Response, call};
use serde_json::{Value, json};
use sqlx::PgPool;
use suggest::{Guess, History, Identity, Kind, Method, Proposal, Row, Statement, Suggester};
use uuid::Uuid;

const CARD: &str = "Date,Description,Amount\n\
                    03/12/2026,TRANSFER FROM CHECKING,642.18\n";
const CHECKING: &str = "Date,Description,Amount\n\
                        03/13/2026,ONLINE PAYMENT TO CARD,-642.18\n\
                        03/14/2026,COFFEE,-4.50\n";

/// A suggestion stack that's certain of a row's other side when this says
/// one, and suggests nothing else.
#[derive(Clone, Copy)]
struct OtherSide(&'static (dyn Fn(&Row) -> Option<suggest::Value> + Send + Sync));

struct Fixed(OtherSide, Identity);

impl Method for OtherSide {
    fn name(&self) -> &'static str {
        "fixed"
    }

    fn version(&self) -> &'static str {
        "1"
    }

    fn train(&self, _: &History, _: Option<&serde_json::Value>) -> Box<dyn Suggester> {
        Box::new(Fixed(
            *self,
            Identity {
                kind: Kind::Local,
                name: "fixed".to_owned(),
                version: "1".to_owned(),
                details: json!({}),
            },
        ))
    }
}

impl Suggester for Fixed {
    fn identity(&self) -> &Identity {
        &self.1
    }

    fn labels(&self, rows: &[Row]) -> Vec<Proposal> {
        rows.iter()
            .map(|r| Proposal {
                counterparty: (self.0.0)(r)
                    .filter(|_| r.facts.counterparty.is_none())
                    .map(|value| Guess {
                        value,
                        confidence: suggest::CERTAIN,
                        reason: "fixed".to_owned(),
                    }),
                ..Proposal::default()
            })
            .collect()
    }

    fn account(&self, _: &Statement) -> Option<Guess<Uuid>> {
        None
    }
}

/// The stack suggesting what `f` says is a row's other side.
fn other_side(
    f: impl Fn(&Row) -> Option<suggest::Value> + Send + Sync + 'static,
) -> api::Suggestions {
    api::Suggestions::new(Some(Box::leak(Box::new(OtherSide(Box::leak(Box::new(f)))))))
}

/// Rows saying `text` are transfers with `account`, once a potential match
/// from it is staged.
fn matched_transfer(text: &'static str, account: &str) -> api::Suggestions {
    let account: Uuid = account.parse().unwrap();
    other_side(move |r| {
        (r.description.contains(text) && r.transfer_candidates.iter().any(|c| c.account == account))
            .then_some(suggest::Value::Account(account))
    })
}

async fn upload(pool: &PgPool, h: &H, account: &str, file: &str) -> String {
    upload_with(pool, h, account, file, api::Suggestions::default()).await
}

async fn upload_with(
    pool: &PgPool,
    h: &H,
    account: &str,
    file: &str,
    suggestions: api::Suggestions,
) -> String {
    let r = call(
        pool,
        "POST",
        format!("/api/v1/staging/files?account_id={account}"),
    )
    .token(&h.t)
    .suggestions(suggestions)
    .bytes(file.as_bytes().to_vec())
    .send()
    .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    r.id()
}

async fn read(pool: &PgPool, h: &H, id: &str) -> Response {
    h.send(pool, "GET", &format!("/api/v1/staging/{id}"), None)
        .await
}

async fn rows(pool: &PgPool, h: &H, id: &str) -> Vec<Value> {
    let r = h
        .send(pool, "GET", &format!("/api/v1/staging/{id}/rows"), None)
        .await;
    r.body["items"].as_array().unwrap().clone()
}

async fn set_row(pool: &PgPool, h: &H, id: &str, position: i32, body: Value) -> Response {
    let etag = read(pool, h, id).await.etag();
    call(
        pool,
        "PATCH",
        format!("/api/v1/staging/{id}/rows/0/{position}"),
    )
    .token(&h.t)
    .if_match(&etag)
    .json(body)
    .send()
    .await
}

async fn commit(pool: &PgPool, h: &H, id: &str) -> Response {
    let etag = read(pool, h, id).await.etag();
    call(pool, "POST", format!("/api/v1/staging/{id}/commit"))
        .token(&h.t)
        .if_match(&etag)
        .send()
        .await
}

fn status(row: &Value) -> (&Value, &Value) {
    (&row["status"], &row["decision"])
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn two_files_two_sides_one_transfer(pool: PgPool) {
    let h = H::new(&pool).await;
    let card = upload(&pool, &h, &h.alex_credit, CARD).await;
    let card_version = read(&pool, &h, &card).await.etag();
    let checking = upload(&pool, &h, &h.alex_checking, CHECKING).await;
    // Nothing chosen on either side, but the two rows fit: one transfer.
    let payment = &rows(&pool, &h, &checking).await[0];
    assert_eq!(
        (
            status(payment),
            &payment["transfer_account_id"],
            &payment["transfer_pair"]["import_id"],
            &payment["transfer_pair"]["account_id"],
            &payment["missing"],
        ),
        (
            (&json!("transfer_pair"), &json!("add")),
            &json!(h.alex_credit),
            &json!(card),
            &json!(h.alex_credit),
            &json!([])
        ),
        "{payment}"
    );
    assert_eq!(payment.get("counterparty_id"), None);
    // The card's row too, in its own import, which changed.
    assert_ne!(read(&pool, &h, &card).await.etag(), card_version);
    // Choosing the card as the payment's other side keeps the pair.
    let r = set_row(
        &pool,
        &h,
        &checking,
        0,
        json!({ "transfer_account_id": h.alex_credit }),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(status(&r.body), (&json!("transfer_pair"), &json!("add")));
    let deposit = &rows(&pool, &h, &card).await[0];
    assert_eq!(
        (
            status(deposit),
            &deposit["transfer_account_id"],
            &deposit["transfer_pair"]["import_id"],
            &deposit["missing"],
        ),
        (
            (&json!("transfer_pair"), &json!("add")),
            &json!(h.alex_checking),
            &json!(checking),
            &json!([])
        ),
        "{deposit}"
    );
    // Matching's default is one transfer, short of sure of two sides a day
    // apart: unconfirmed.
    let side = &rows(&pool, &h, &checking).await[0]["suggested_decision"];
    assert_eq!(
        (&side["decision"], &side["confidence"], &side["reason"]),
        (
            &json!("add"),
            &json!(970),
            &json!("the other side of a transfer, a day apart")
        )
    );
    assert_eq!(deposit["state"], json!("unconfirmed"));
    assert_eq!(
        read(&pool, &h, &card).await.body["readiness"]["adds"],
        json!(1)
    );

    // Committing either side records the one transfer, dated and described
    // as the side the money left.
    let r = commit(&pool, &h, &card).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(
        (&r.body["added"], &r.body["transfers"]),
        (&json!(1), &json!(1))
    );
    let batch = r.body["import_batch_id"].as_str().unwrap();
    let list = h
        .send(
            &pool,
            "GET",
            &format!("/api/v1/transactions?import_batch_id={batch}"),
            None,
        )
        .await;
    let t = &list.body["items"][0];
    let s = &t["splits"][0];
    assert_eq!(
        (
            &t["date"],
            &t["description"],
            &s["kind"],
            &s["from"]["account_id"],
            &s["to"]["account_id"],
            s.get("category_id"),
            s.get("purpose_id"),
        ),
        (
            &json!("2026-03-13"),
            &json!("ONLINE PAYMENT TO CARD"),
            &json!("transfer"),
            &json!(h.alex_checking),
            &json!(h.alex_credit),
            None,
            None
        ),
        "{t}"
    );
    // The payment is now a duplicate of it: nothing more to add.
    let payment = &rows(&pool, &h, &checking).await[0];
    assert_eq!(
        (status(payment), &payment["match_transaction_id"]),
        ((&json!("duplicate"), &json!("omit")), &t["id"])
    );
    set_row(&pool, &h, &checking, 1, json!({ "decision": "omit" })).await;
    let r = commit(&pool, &h, &checking).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(
        (&r.body["added"], &r.body["omitted"]),
        (&json!(0), &json!(2))
    );
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM transaction")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 1);
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn a_pair_can_be_split_and_a_lone_transfer_committed(pool: PgPool) {
    let h = H::new(&pool).await;
    let card = upload(&pool, &h, &h.alex_credit, CARD).await;
    let checking = upload(&pool, &h, &h.alex_checking, CHECKING).await;
    set_row(
        &pool,
        &h,
        &checking,
        0,
        json!({ "transfer_account_id": h.alex_credit }),
    )
    .await;
    // Add separately, you say: both rows are, and stay a transfer pair, so
    // you can change your mind.
    let r = set_row(
        &pool,
        &h,
        &checking,
        0,
        json!({ "decision": "add_separately" }),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(
        (status(&r.body), &r.body["decided"], &r.body["state"]),
        (
            (&json!("transfer_pair"), &json!("add_separately")),
            &json!(true),
            &json!("ready")
        )
    );
    assert_eq!(
        status(&rows(&pool, &h, &card).await[0]),
        (&json!("transfer_pair"), &json!("add_separately"))
    );
    // Back to one transfer, from either side.
    let r = set_row(&pool, &h, &card, 0, json!({ "decision": "add" })).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(
        status(&rows(&pool, &h, &checking).await[0]),
        (&json!("transfer_pair"), &json!("add"))
    );
    // Omitted: neither row.
    set_row(&pool, &h, &checking, 0, json!({ "decision": "omit" })).await;
    let deposit = &rows(&pool, &h, &card).await[0];
    assert_eq!(
        (status(deposit), &deposit["state"]),
        ((&json!("transfer_pair"), &json!("omit")), &json!("omitted"))
    );
    set_row(
        &pool,
        &h,
        &checking,
        0,
        json!({ "decision": "add_separately" }),
    )
    .await;
    assert_eq!(
        status(&rows(&pool, &h, &card).await[0]),
        (&json!("transfer_pair"), &json!("add_separately"))
    );
    // Still a transfer to the card, alone: committed as one.
    set_row(&pool, &h, &checking, 1, json!({ "decision": "omit" })).await;
    let r = commit(&pool, &h, &checking).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(
        (&r.body["added"], &r.body["transfers"]),
        (&json!(1), &json!(0))
    );
    // The card's row is now its other side, already recorded a day apart:
    // a possible duplicate, which a new label starts over at its default.
    let deposit = &rows(&pool, &h, &card).await[0];
    assert_eq!(
        (status(deposit), &deposit["match_kind"], &deposit["decided"]),
        (
            (&json!("possible_duplicate"), &json!("omit")),
            &json!("transfer"),
            &json!(false)
        )
    );
    // You decide: it can still be added.
    let r = set_row(&pool, &h, &card, 0, json!({ "decision": "add" })).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn a_suggestion_settles_a_transfer_from_its_potential_matches(pool: PgPool) {
    let h = H::new(&pool).await;
    let levels = matched_transfer("PAYMENT", &h.alex_credit);
    let card = upload_with(&pool, &h, &h.alex_credit, CARD, levels.clone()).await;
    // The card's row sees no payment staged yet; the payment sees the card's
    // row, and the suggestion settles it: they're matched on upload.
    let checking = upload_with(&pool, &h, &h.alex_checking, CHECKING, levels).await;
    let payment = &rows(&pool, &h, &checking).await[0];
    assert_eq!(
        (
            status(payment),
            &payment["suggestions"][0]["transfer_account_id"],
            &payment["suggestions"][0]["reason"],
        ),
        (
            (&json!("transfer_pair"), &json!("add")),
            &json!(h.alex_credit),
            &json!("fixed")
        ),
        "{payment}"
    );
    assert_eq!(
        rows(&pool, &h, &card).await[0]["transfer_pair"]["import_id"],
        json!(checking)
    );
    // Discarding one side ends the match.
    let etag = read(&pool, &h, &checking).await.etag();
    let r = call(&pool, "DELETE", format!("/api/v1/staging/{checking}"))
        .token(&h.t)
        .if_match(&etag)
        .send()
        .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    assert_eq!(
        status(&rows(&pool, &h, &card).await[0]),
        (&json!("new"), &json!("add"))
    );
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn money_out_of_an_investment_keeps_its_labels(pool: PgPool) {
    let h = H::new(&pool).await;
    let file = "Date,Description,Amount\n03/10/2026,FROM BROKERAGE,10000.00\n";
    let checking = upload(&pool, &h, &h.alex_checking, file).await;
    // From an investment account into a liquid one: income, which needs a
    // purpose and a category.
    let r = set_row(
        &pool,
        &h,
        &checking,
        0,
        json!({ "transfer_account_id": h.alex_brokerage }),
    )
    .await;
    assert_eq!(
        r.body["missing"],
        json!(["category", "purpose"]),
        "{}",
        r.body
    );
    // Between liquid accounts: neither.
    let r = set_row(
        &pool,
        &h,
        &checking,
        0,
        json!({ "transfer_account_id": h.joint_savings }),
    )
    .await;
    assert_eq!(r.body["missing"], json!([]), "{}", r.body);
    // Not to itself, and not both a counterparty and an account.
    let r = set_row(
        &pool,
        &h,
        &checking,
        0,
        json!({ "transfer_account_id": h.alex_checking }),
    )
    .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    let r = set_row(
        &pool,
        &h,
        &checking,
        0,
        json!({ "transfer_account_id": h.joint_savings, "counterparty_id": h.store }),
    )
    .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
}

/// One file, two statements: checking and the card, each with its side of
/// the card payment.
const BOTH: &str = "OFXHEADER:100\r\nDATA:OFXSGML\r\nVERSION:102\r\nSECURITY:NONE\r\n\
ENCODING:USASCII\r\nCHARSET:1252\r\nCOMPRESSION:NONE\r\nOLDFILEUID:NONE\r\nNEWFILEUID:NONE\r\n\r\n\
<OFX><SIGNONMSGSRSV1><SONRS><STATUS><CODE>0<SEVERITY>INFO</STATUS>\
<DTSERVER>20260331120000<LANGUAGE>ENG</SONRS></SIGNONMSGSRSV1>\
<BANKMSGSRSV1><STMTTRNRS><TRNUID>1<STATUS><CODE>0<SEVERITY>INFO</STATUS>\
<STMTRS><CURDEF>USD<BANKACCTFROM><BANKID>000000000<ACCTID>11112222<ACCTTYPE>CHECKING</BANKACCTFROM>\
<BANKTRANLIST><DTSTART>20260301<DTEND>20260331\
<STMTTRN><TRNTYPE>DEBIT<DTPOSTED>20260310<TRNAMT>-300.00<FITID>C1<NAME>PAYMENT TO CARD</STMTTRN>\
</BANKTRANLIST></STMTRS></STMTTRNRS></BANKMSGSRSV1>\
<CREDITCARDMSGSRSV1><CCSTMTTRNRS><TRNUID>2<STATUS><CODE>0<SEVERITY>INFO</STATUS>\
<CCSTMTRS><CURDEF>USD<CCACCTFROM><ACCTID>33334444</CCACCTFROM>\
<BANKTRANLIST><DTSTART>20260301<DTEND>20260331\
<STMTTRN><TRNTYPE>CREDIT<DTPOSTED>20260309<TRNAMT>300.00<FITID>K1<NAME>PAYMENT THANK YOU</STMTTRN>\
</BANKTRANLIST></CCSTMTRS></CCSTMTTRNRS></CREDITCARDMSGSRSV1></OFX>";

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn both_sides_in_one_file(pool: PgPool) {
    let h = H::new(&pool).await;
    let r = call(&pool, "POST", "/api/v1/staging/files")
        .token(&h.t)
        .bytes(BOTH.as_bytes().to_vec())
        .send()
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    let id = r.id();
    for (position, account) in [(0, &h.alex_checking), (1, &h.alex_credit)] {
        let etag = read(&pool, &h, &id).await.etag();
        let r = call(
            &pool,
            "PATCH",
            format!("/api/v1/staging/{id}/statements/{position}"),
        )
        .token(&h.t)
        .if_match(&etag)
        .json(json!({ "account_id": account }))
        .send()
        .await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    }
    let r = set_row(
        &pool,
        &h,
        &id,
        0,
        json!({ "transfer_account_id": h.alex_credit }),
    )
    .await;
    assert_eq!(
        (&r.body["status"], &r.body["transfer_pair"]["statement"]),
        (&json!("transfer_pair"), &json!(1)),
        "{}",
        r.body
    );
    let r = commit(&pool, &h, &id).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(
        (&r.body["added"], &r.body["transfers"]),
        (&json!(1), &json!(1))
    );
    // One transfer, with both bank rows.
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM transaction")
        .fetch_one(&pool)
        .await
        .unwrap();
    let fps: i64 = sqlx::query_scalar("SELECT count(DISTINCT account_id) FROM import_fingerprint")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!((n, fps), (1, 2));
}

/// Settles the card's deposit as a transfer from checking, once a payment
/// from checking is staged; the payment itself is left open.
fn from_checking(h: &H) -> api::Suggestions {
    matched_transfer("FROM CHECKING", &h.alex_checking)
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn an_upload_suggests_the_other_staged_imports_again(pool: PgPool) {
    let h = H::new(&pool).await;
    // Staged alone, the deposit sees no payment, and nothing settles it.
    let card = upload_with(&pool, &h, &h.alex_credit, CARD, from_checking(&h)).await;
    let before = read(&pool, &h, &card).await.etag();
    assert_eq!(
        status(&rows(&pool, &h, &card).await[0]),
        (&json!("new"), &json!("add"))
    );
    // The payment's upload suggests the deposit again: now it's settled as
    // the transfer, and the two are matched.
    let checking = upload_with(&pool, &h, &h.alex_checking, CHECKING, from_checking(&h)).await;
    let deposit = &rows(&pool, &h, &card).await[0];
    assert_eq!(
        (
            status(deposit),
            &deposit["suggestions"][0]["transfer_account_id"]
        ),
        (
            (&json!("transfer_pair"), &json!("add")),
            &json!(h.alex_checking)
        ),
        "{deposit}"
    );
    assert_eq!(deposit["transfer_pair"]["import_id"], json!(checking));
    assert_ne!(read(&pool, &h, &card).await.etag(), before);
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn refresh_suggests_again_but_keeps_your_labels(pool: PgPool) {
    let h = H::new(&pool).await;
    let card = upload(&pool, &h, &h.alex_credit, CARD).await;
    let checking = upload(&pool, &h, &h.alex_checking, CHECKING).await;
    let r = set_row(
        &pool,
        &h,
        &checking,
        1,
        json!({ "counterparty_id": h.store }),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    // The two rows fit: a pair, with nothing suggested.
    let transfer_suggested = |row: &Value| {
        row["suggestions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s.get("transfer_account_id").is_some())
    };
    let deposit = &rows(&pool, &h, &card).await[0];
    assert_eq!(status(deposit), (&json!("transfer_pair"), &json!("add")));
    assert!(!transfer_suggested(deposit), "{deposit}");
    // What would be suggested now shows once refreshed.
    let stale = read(&pool, &h, &card).await.etag();
    let refresh = |etag: String| {
        let pool = pool.clone();
        let (t, card, levels) = (h.t.clone(), card.clone(), from_checking(&h));
        async move {
            call(&pool, "POST", format!("/api/v1/staging/{card}/refresh"))
                .token(&t)
                .suggestions(levels)
                .if_match(&etag)
                .send()
                .await
        }
    };
    let r = refresh(stale.clone()).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_ne!(r.etag(), stale);
    let deposit = &rows(&pool, &h, &card).await[0];
    assert_eq!(status(deposit), (&json!("transfer_pair"), &json!("add")));
    assert!(transfer_suggested(deposit), "{deposit}");
    // Your choice on the other import is still yours.
    let coffee = &rows(&pool, &h, &checking).await[1];
    assert_eq!(
        (&coffee["counterparty_id"], &coffee["chosen"]),
        (&json!(h.store), &json!(["counterparty"])),
        "{coffee}"
    );
    // A stale version is refused.
    assert_eq!(refresh(stale).await.status, StatusCode::PRECONDITION_FAILED);
}

/// Suggests the card's deposit came from the brokerage: wrong, as a
/// suggestion can be.
fn from_brokerage(h: &H) -> api::Suggestions {
    let brokerage: Uuid = h.alex_brokerage.parse().unwrap();
    other_side(move |r| {
        r.description
            .contains("FROM CHECKING")
            .then_some(suggest::Value::Account(brokerage))
    })
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn a_wrong_suggestion_doesnt_keep_a_pair_apart(pool: PgPool) {
    let h = H::new(&pool).await;
    let card = upload_with(&pool, &h, &h.alex_credit, CARD, from_brokerage(&h)).await;
    let checking = upload_with(&pool, &h, &h.alex_checking, CHECKING, from_brokerage(&h)).await;
    // Suggested from the brokerage, but the payment fits: the pair settles
    // the deposit's other side.
    let deposit = &rows(&pool, &h, &card).await[0];
    assert_eq!(
        (
            status(deposit),
            &deposit["transfer_account_id"],
            &deposit["transfer_pair"]["import_id"],
            &deposit["suggestions"][0]["transfer_account_id"],
        ),
        (
            (&json!("transfer_pair"), &json!("add")),
            &json!(h.alex_checking),
            &json!(checking),
            &json!(h.alex_brokerage),
        ),
        "{deposit}"
    );
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn a_transfer_chosen_elsewhere_keeps_your_choice(pool: PgPool) {
    let h = H::new(&pool).await;
    let card = upload(&pool, &h, &h.alex_credit, CARD).await;
    let checking = upload(&pool, &h, &h.alex_checking, CHECKING).await;
    // You say the deposit came from savings, but the payment from checking
    // fits it: a transfer pair, added separately as you said, unconfirmed.
    let r = set_row(
        &pool,
        &h,
        &card,
        0,
        json!({ "transfer_account_id": h.joint_savings }),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(
        (
            status(&r.body),
            &r.body["transfer_pair"]["import_id"],
            &r.body["transfer_pair"]["account_id"],
            &r.body["transfer_account_id"],
            &r.body["state"],
        ),
        (
            (&json!("transfer_pair"), &json!("add_separately")),
            &json!(checking),
            &json!(h.alex_checking),
            &json!(h.joint_savings),
            &json!("unconfirmed"),
        ),
        "{}",
        r.body
    );
    assert_eq!(
        r.body["suggested_decision"]["reason"],
        json!("it fits as the other side, but you chose another account")
    );
    let payment = &rows(&pool, &h, &checking).await[0];
    assert_eq!(
        (status(payment), &payment["transfer_pair"]["import_id"]),
        (
            (&json!("transfer_pair"), &json!("add_separately")),
            &json!(card)
        ),
        "{payment}"
    );
    // Ticking confirms it.
    let r = set_row(&pool, &h, &card, 0, json!({ "confirmed": true })).await;
    assert_eq!(r.body["state"], json!("ready"), "{}", r.body);

    // Adding them as one transfer, from either row, pairs them: the other
    // side you chose gives way.
    let r = set_row(&pool, &h, &checking, 0, json!({ "decision": "add" })).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let deposit = &rows(&pool, &h, &card).await[0];
    assert_eq!(
        (
            status(deposit),
            &deposit["decided"],
            &deposit["transfer_account_id"],
            &deposit["transfer_pair"]["import_id"],
            &deposit["state"],
        ),
        (
            (&json!("transfer_pair"), &json!("add")),
            &json!(true),
            &json!(h.alex_checking),
            &json!(checking),
            &json!("ready"),
        ),
        "{deposit}"
    );
    // Undone: back to the default, one transfer.
    set_row(&pool, &h, &card, 0, json!({ "decision": null })).await;
    assert_eq!(
        status(&rows(&pool, &h, &checking).await[0]),
        (&json!("transfer_pair"), &json!("add"))
    );
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn a_new_label_starts_the_choice_over(pool: PgPool) {
    let h = H::new(&pool).await;
    let checking = upload(&pool, &h, &h.alex_checking, CHECKING).await;
    let r = set_row(&pool, &h, &checking, 0, json!({ "decision": "omit" })).await;
    assert_eq!(status(&r.body), (&json!("new"), &json!("omit")));
    // The card's file makes the payment a transfer pair: your choice was
    // about something else.
    upload(&pool, &h, &h.alex_credit, CARD).await;
    let payment = &rows(&pool, &h, &checking).await[0];
    assert_eq!(
        (status(payment), &payment["decided"]),
        ((&json!("transfer_pair"), &json!("add")), &json!(false)),
        "{payment}"
    );
}

/// A row showing Cash, suggested or yours, is never paired on its own, even
/// when another account's row fits it; choosing the other account pairs it.
#[sqlx::test(migrator = "store::MIGRATOR")]
async fn cash_is_paired_only_by_you(pool: PgPool) {
    let h = H::new(&pool).await;
    let cash: String =
        sqlx::query_scalar("SELECT id::text FROM counterparty WHERE system = 'cash'")
            .fetch_one(&pool)
            .await
            .unwrap();
    let id: Uuid = cash.parse().unwrap();
    let levels = other_side(move |r| {
        r.description
            .contains("ATM")
            .then_some(suggest::Value::Id(id))
    });
    let checking = upload_with(
        &pool,
        &h,
        &h.alex_checking,
        "Date,Description,Amount\n03/12/2026,ATM WITHDRAWAL,-100.00\n",
        levels.clone(),
    )
    .await;
    let savings = upload_with(
        &pool,
        &h,
        &h.joint_savings,
        "Date,Description,Amount\n03/13/2026,DEPOSIT,100.00\n",
        levels,
    )
    .await;
    let atm = &rows(&pool, &h, &checking).await[0];
    assert_eq!(
        (status(atm), &atm["suggestions"][0]["value"]),
        ((&json!("new"), &json!("add")), &json!(cash)),
        "{atm}"
    );
    assert_eq!(rows(&pool, &h, &savings).await[0]["status"], "new");

    // Yours, too.
    let r = set_row(&pool, &h, &checking, 0, json!({ "counterparty_id": cash })).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(status(&r.body), (&json!("new"), &json!("add")));

    // You pair it by choosing the other account.
    let r = set_row(
        &pool,
        &h,
        &checking,
        0,
        json!({ "transfer_account_id": h.joint_savings }),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.body["status"], "transfer_pair", "{}", r.body);
    assert_eq!(
        rows(&pool, &h, &savings).await[0]["status"],
        "transfer_pair"
    );
}
