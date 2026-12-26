use super::*;
use crate::test_server::serve;

const DOCUMENT: &str = r#"{"client_id":"https://agent.example/id.json","client_name":"Agent",
    "redirect_uris":["http://localhost/callback"],"token_endpoint_auth_method":"none",
    "logo_uri":"https://agent.example/logo.png"}"#;

fn local() -> Client {
    Client::with(DefaultResolver::default(), false)
}

#[test]
fn a_document_is_read() {
    let (url, server) = serve(vec![(200, "", DOCUMENT)]);
    let id = local().identity(&format!("{url}/id.json")).unwrap();
    assert_eq!(id.client_name.as_deref(), Some("Agent"));
    assert_eq!(id.redirect_uris, ["http://localhost/callback"]);
    let seen = server.join().unwrap();
    assert!(seen[0].0.starts_with("GET /id.json HTTP/1.1"));
}

#[test]
fn anything_else_is_an_error() {
    let (url, server) = serve(vec![
        (404, "", "{}"),
        (302, "location: http://127.0.0.1:1/\r\n", ""),
        (200, "", "<html>"),
    ]);
    assert!(matches!(local().identity(&url), Err(Error::Status(404))));
    // Redirects aren't followed.
    assert!(matches!(local().identity(&url), Err(Error::Status(302))));
    assert!(matches!(local().identity(&url), Err(Error::Malformed(_))));
    server.join().unwrap();
}

#[test]
fn a_large_document_is_refused() {
    let big: &'static str = Box::leak(format!("\"{}\"", "a".repeat(70_000)).into_boxed_str());
    let (url, server) = serve(vec![(200, "", big)]);
    assert!(matches!(local().identity(&url), Err(Error::Transport(_))));
    server.join().unwrap();
}

#[test]
fn the_servers_own_network_is_out_of_reach() {
    for url in [
        "https://127.0.0.1/id.json",
        "https://localhost/id.json",
        "https://10.0.0.5/id.json",
        "https://169.254.169.254/latest/meta-data",
        "https://[::1]/id.json",
        "http://agent.example/id.json",
    ] {
        assert!(
            matches!(Client::default().identity(url), Err(Error::Transport(_))),
            "{url}"
        );
    }
}

#[test]
fn public_addresses() {
    let public = |ip: &str| is_public(&SocketAddr::new(ip.parse().unwrap(), 443));
    for ip in ["1.1.1.1", "100.63.0.1", "172.32.0.1", "2606:4700::1111"] {
        assert!(public(ip), "{ip}");
    }
    for ip in [
        "0.0.0.0",
        "10.1.2.3",
        "100.64.0.1",
        "127.0.0.1",
        "169.254.1.1",
        "172.16.0.1",
        "192.168.1.1",
        "192.0.0.1",
        "198.18.0.1",
        "224.0.0.1",
        "255.255.255.255",
        "::",
        "::1",
        "::ffff:10.0.0.1",
        "64:ff9b::a00:1",
        "2002:a00:1::",
        "2001:db8::1",
        "fc00::1",
        "fe80::1",
        "ff02::1",
    ] {
        assert!(!public(ip), "{ip}");
    }
}
