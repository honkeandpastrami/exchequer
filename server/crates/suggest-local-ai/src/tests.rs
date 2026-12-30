#[test]
fn methods_are_found_by_id() {
    assert_eq!(
        super::method("lexical-knn-v3").unwrap().name(),
        "lexical-knn"
    );
    assert!(super::method("lexical-knn-v2").is_none());
    assert_eq!(super::in_use().id(), super::params::IN_USE);
}
