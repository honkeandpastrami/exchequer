use super::*;

#[test]
fn the_origin_names_the_relying_party() {
    assert!(passkeys("https://books.example.org/exchequer/").is_ok());
    assert!(passkeys("http://localhost:5173").is_ok());
    assert!(passkeys("not a url").is_err());
    assert!(passkeys("http://books.example.org").is_err());
}
