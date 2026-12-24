#[test]
fn password_escaping() {
    assert_eq!(super::escaped(r"pa:ss\word"), r"pa\:ss\\word");
}
