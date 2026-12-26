use super::*;

#[test]
fn a_client_id_is_a_documents_address() {
    assert!(client_url("https://agent.example/id.json").is_some());
    assert!(client_url("https://agent.example/a/b?v=1").is_some());
    for id in [
        "agent",
        "http://agent.example/id.json",
        "https://agent.example",
        "https://agent.example/",
        "https://agent.example/id.json#x",
        "https://me@agent.example/id.json",
        "https://agent.example/a/../id.json",
        "https://AGENT.example/id.json",
    ] {
        assert!(client_url(id).is_none(), "{id}");
    }
}

#[test]
fn redirects_go_back_to_a_registered_address() {
    let uris = [
        "https://agent.example/callback".to_owned(),
        "http://localhost/callback".to_owned(),
        "http://127.0.0.1:8080/callback".to_owned(),
    ];
    let ok = |uri: &str| registered(uri, &Url::parse(uri).unwrap(), &uris);
    assert!(ok("https://agent.example/callback"));
    assert!(ok("http://localhost:53122/callback"));
    assert!(ok("http://127.0.0.1:53122/callback"));
    for uri in [
        "https://agent.example/callback/",
        "https://agent.example:444/callback",
        "https://evil.example/callback",
        "https://localhost:53122/callback",
        "http://localhost:53122/other",
        "http://localhost:53122/callback?x=1",
        "http://[::1]:53122/callback",
    ] {
        assert!(!ok(uri), "{uri}");
    }
}

/// RFC 7636's own example.
#[test]
fn pkce() {
    let challenge = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
    assert!(verifies(
        "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk",
        challenge
    ));
    assert!(!verifies(
        "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXl",
        challenge
    ));
    assert!(!verifies("", challenge));
}

#[test]
fn names_are_fit_to_show() {
    assert_eq!(display_name(Some(" Claude\n Code "), "h"), "Claude Code");
    assert_eq!(display_name(Some("  "), "agent.example"), "agent.example");
    assert_eq!(display_name(None, "agent.example"), "agent.example");
    assert_eq!(display_name(Some(&"a".repeat(200)), "h").len(), 64);
}
