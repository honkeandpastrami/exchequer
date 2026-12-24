use time::macros::datetime;

use super::*;

fn says(schema: i64, release: Option<&str>, server: &str) -> Result<String, String> {
    let versions = Versions::parse("34 4.0.0 4.0.2,33 3.6.0 3.7.3,32 3.5.0 3.5.0");
    let backup = Backup {
        file: String::new(),
        at: datetime!(2026-01-02 03:04:05 UTC),
        bytes: 0,
        schema,
        release: release.map(str::to_owned),
        location: "local".to_owned(),
    };
    let server = Server {
        schema: 34,
        release: Some(server.to_owned()).filter(|s| !s.is_empty()),
    };
    server.takes(&backup, &versions)
}

#[test]
fn says_whether_the_server_can_use_it() {
    let ok = |schema, release, want: &str| {
        assert_eq!(says(schema, release, "4.0.0").unwrap(), want);
    };
    ok(
        34,
        Some("4.0.2"),
        "This backup is from Exchequer 4.0.2. It works with this version.",
    );
    ok(
        33,
        Some("3.7.3"),
        "This backup is from Exchequer 3.7.3 (database 33, works with 3.6.0 to 3.7.3). \
         This server, 4.0.0, will upgrade it when it starts.",
    );
    // Made before names had the version.
    ok(
        32,
        None,
        "This backup is for Exchequer 3.5.0 (database 32). \
         This server, 4.0.0, will upgrade it when it starts.",
    );
    assert_eq!(
        says(35, Some("4.1.0"), "4.0.0").unwrap_err(),
        "This backup is from Exchequer 4.1.0, newer than this server. \
         This server, 4.0.0, can't use it. Install 4.1.0 first."
    );
    assert_eq!(
        says(35, None, "").unwrap_err(),
        "This backup is for database 35, newer than this server. \
         This server can't use it. Install a newer version first."
    );
}
