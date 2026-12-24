use time::macros::datetime;

use super::*;

#[test]
fn names_round_trip() {
    let at = datetime!(2026-01-02 03:04:05 UTC);
    for (reason, want) in [
        (Reason::Import, "exchequer-20260102T030405Z-v0034.dump"),
        (
            Reason::Migration,
            "exchequer-20260102T030405Z-v0034-migration.dump",
        ),
    ] {
        let file = name(at, 34, reason);
        assert_eq!(file, want);
        let e = parse(&file, 7).unwrap();
        assert_eq!((e.backup.at, e.backup.schema), (at, 34));
        assert_eq!(e.before_migration, reason == Reason::Migration);
    }
    for other in [
        "notes.txt",
        "exchequer-20260102T030405Z-v0034.dump.partial",
        "exchequer-20260102T030405Z-v.dump",
        "exchequer-20260102T030405Z-v34x.dump",
        "exchequer-yesterday-v0034.dump",
    ] {
        assert!(parse(other, 0).is_none(), "{other}");
    }
}
