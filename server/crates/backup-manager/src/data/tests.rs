use super::*;

async fn read(tables: &[(&str, &[&str])]) -> Data {
    let mut script = "SET client_encoding = 'UTF8';\n\n".to_owned();
    for (copy, rows) in tables {
        script += &format!("COPY public.{copy} FROM stdin;\n");
        for r in *rows {
            script += &format!("{r}\n");
        }
        script += "\\.\n\n";
    }
    Data::read(script.as_bytes()).await.unwrap()
}

#[tokio::test]
async fn every_row_counts_and_order_does_not() {
    let party = "party (id, name)";
    let same = read(&[(party, &["1\tAna", "2\tBen"])]).await;
    assert_eq!(same, read(&[(party, &["2\tBen", "1\tAna"])]).await);
    for other in [
        &["1\tAna"][..],
        &["1\tAna", "2\tBen", "2\tBen"],
        &["1\tAna", "2\tBe"],
        &["1\tBen", "2\tAna"],
    ] {
        assert_ne!(same, read(&[(party, other)]).await, "{other:?}");
    }
    // A table or a column nobody has heard of.
    let more = read(&[(party, &["1\tAna", "2\tBen"]), ("new (id)", &["1"])]).await;
    assert_ne!(same, more);
    let wider = read(&[("party (id, nick)", &["1\tAna", "2\tBen"])]).await;
    assert_ne!(same, wider);
}

#[tokio::test]
async fn what_the_app_writes_about_itself_does_not() {
    let passkey = "passkey (id, name, credential, last_used_at)";
    let before = read(&[("audit_log (id)", &[]), (passkey, &["1\tPhone\t{5}\t\\N"])]).await;
    let signed_in = read(&[
        ("audit_log (id)", &["1"]),
        (passkey, &["1\tPhone\t{6}\t2026-12-26"]),
    ])
    .await;
    assert_eq!(before, signed_in);
    let renamed = read(&[("audit_log (id)", &[]), (passkey, &["1\tKey\t{5}\t\\N"])]).await;
    assert_ne!(before, renamed);
}

#[tokio::test]
async fn a_cut_script_is_an_error() {
    let cut = "COPY public.party (id) FROM stdin;\n1\n";
    assert!(Data::read(cut.as_bytes()).await.is_err());
}

/// A misspelled one would silently count.
#[test]
fn ignored_tables_exist() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../migrations");
    let sql: String = std::fs::read_dir(dir)
        .unwrap()
        .map(|f| std::fs::read_to_string(f.unwrap().path()).unwrap())
        .collect();
    // The server makes that one (store's installation.rs).
    for table in IGNORED.iter().filter(|t| **t != "installation") {
        assert!(sql.contains(&format!("CREATE TABLE {table} (")), "{table}");
    }
}
