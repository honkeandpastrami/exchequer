use time::macros::datetime;

use super::*;

#[test]
fn names_round_trip() {
    let at = datetime!(2026-01-02 03:04:05 UTC);
    for (release, reason, want) in [
        (None, Reason::Import, "v0034.dump"),
        (None, Reason::Migration, "v0034-migration.dump"),
        (Some("4.0.0"), Reason::Import, "v0034-4.0.0.dump"),
        (
            Some("4.0.1-dev.2+g1a2b.dirty"),
            Reason::Migration,
            "v0034-4.0.1-dev.2+g1a2b.dirty-migration.dump",
        ),
    ] {
        let file = name(at, 34, release, reason);
        let want = format!("exchequer-20260102T030405Z-{want}");
        assert_eq!(file, want);
        let e = parse(&file, 7).unwrap();
        assert_eq!((e.backup.at, e.backup.schema), (at, 34));
        assert_eq!(e.backup.release.as_deref(), release);
        assert_eq!(e.before_migration, reason == Reason::Migration);
    }
    for other in [
        "notes.txt",
        "exchequer-20260102T030405Z-v0034.dump.partial",
        "exchequer-20260102T030405Z-v.dump",
        "exchequer-20260102T030405Z-v34x.dump",
        "exchequer-20260102T030405Z-v0034-.dump",
        "exchequer-20260102T030405Z-v0034-4.0 0.dump",
        "exchequer-yesterday-v0034.dump",
    ] {
        assert!(parse(other, 0).is_none(), "{other}");
    }
}

#[test]
fn notices_backups_it_did_not_make() {
    let dir = std::env::temp_dir().join(format!("exchequer-others-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let since = datetime!(2026-01-02 03:00:00 UTC);
    let limits = Limits {
        max_age_days: 365,
        max_bytes: 1,
    };
    let local = Local::new(dir.clone(), limits, since);
    let others = || local.others(&local.list().unwrap());
    let day = time::Duration::DAY;
    fs::write(dir.join(name(since - day, 33, None, Reason::Manual)), "").unwrap();
    let own = local
        .start(since + day, 33, Some("4.0.0"), Reason::Import)
        .unwrap();
    local.keep(&own).unwrap();
    assert!(!others());
    fs::write(
        dir.join(name(since + day * 2, 33, None, Reason::Manual)),
        "",
    )
    .unwrap();
    assert!(others());
    fs::remove_dir_all(dir).unwrap();
}

/// What isn't a version stays out of the name.
#[test]
fn a_strange_release_is_left_out() {
    let at = datetime!(2026-01-02 03:04:05 UTC);
    assert_eq!(
        name(at, 34, Some("../x"), Reason::Import),
        "exchequer-20260102T030405Z-v0034.dump"
    );
}
