use super::*;

#[test]
fn finds_the_releases_of_a_database() {
    for s in [
        "33 3.6.0 3.7.3,32 3.5.0 3.5.0",
        "33 3.6.0 3.7.3\n32 3.5.0 3.5.0\n",
    ] {
        let v = Versions::parse(s);
        assert_eq!(v.range(33).as_deref(), Some("3.6.0 to 3.7.3"));
        assert_eq!(v.range(32).as_deref(), Some("3.5.0"));
        assert_eq!(v.of(34), None);
    }
    assert_eq!(Versions::parse("").of(33), None);
    assert_eq!(Versions::parse("x y z,33").of(33), None);
}
