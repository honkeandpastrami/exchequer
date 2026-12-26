use axum::body::{Body, to_bytes};
use axum::routing::get;

use super::*;

async fn ask(gate: &Gate, method: Method, path: &str) -> (StatusCode, String) {
    let req = Request::builder().method(method).uri(path);
    let req = req.body(Body::empty()).unwrap();
    let res = gate.router().oneshot(req).await.unwrap();
    let status = res.status();
    let body = to_bytes(res.into_body(), usize::MAX).await.unwrap();
    (status, String::from_utf8(body.to_vec()).unwrap())
}

#[tokio::test]
async fn answers_until_the_app_opens() {
    let gate = Gate::new("<4.0.0>");
    gate.show(Phase::Updating {
        step: Step::BackingUp,
    });
    let (status, page) = ask(&gate, Method::GET, "/").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(page.contains("Updating to &lt;4.0.0&gt;"), "{page}");
    assert!(page.contains("Step 1 of 2: backing up the data."), "{page}");
    // Healthy: a restart would only cut the update short.
    let (status, health) = ask(&gate, Method::GET, "/healthz").await;
    assert_eq!(
        (status, health.as_str()),
        (StatusCode::OK, r#"{"status":"updating"}"#)
    );
    let (status, _) = ask(&gate, Method::GET, "/version").await;
    assert_eq!(status, StatusCode::OK);
    let (status, problem) = ask(&gate, Method::GET, "/api/v1/accounts").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(
        problem.contains("urn:exchequer:problem:updating"),
        "{problem}"
    );

    gate.open(Router::new().route("/", get(|| async { "the app" })));
    let (status, page) = ask(&gate, Method::GET, "/").await;
    assert_eq!((status, page.as_str()), (StatusCode::OK, "the app"));
    let (status, _) = ask(&gate, Method::POST, "/try-again").await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(gate.phase(), None);
}

#[tokio::test]
async fn a_failure_can_be_tried_again() {
    let gate = Gate::new("4.0.0");
    gate.show(Phase::Failed {
        why: Why::Check,
        works_with: Some("3.7.3".to_owned()),
    });
    let (_, page) = ask(&gate, Method::GET, "/").await;
    assert!(
        page.contains("A safety check failed. The data is unchanged and still works with 3.7.3."),
        "{page}"
    );
    assert!(page.contains("Details are in the server log."), "{page}");
    let (status, health) = ask(&gate, Method::GET, "/healthz").await;
    assert_eq!(
        (status, health.as_str()),
        (StatusCode::OK, r#"{"status":"update failed"}"#)
    );
    // Reloading changes nothing.
    let (status, _) = ask(&gate, Method::GET, "/try-again").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(matches!(gate.phase(), Some(Phase::Failed { .. })));
    ask(&gate, Method::POST, "/try-again").await;
    gate.asked_again().await;
    assert!(matches!(gate.phase(), Some(Phase::Updating { .. })));
}
