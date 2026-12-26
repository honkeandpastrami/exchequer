//! Against a stand-in for Azure, with its lock and its refusals.

use std::collections::{BTreeMap, HashSet};

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Request, State as Shared};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use time::macros::datetime;

use super::*;

const NOW: OffsetDateTime = datetime!(2026-06-30 12:00 UTC);
const HOUR: time::Duration = time::Duration::HOUR;
const DAY: time::Duration = time::Duration::DAY;

/// The secrets of two passkeys.
const PASSKEYS: [&str; 2] = [
    "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
    "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE",
];

fn keys() -> Vec<Recipient> {
    let public = PASSKEYS.map(|s| keys::public(s).unwrap());
    public.iter().map(|p| keys::recipient(p).unwrap()).collect()
}

#[derive(Default)]
struct Fake {
    blobs: BTreeMap<String, Vec<u8>>,
    locked: HashSet<String>,
    versioning: bool,
    /// The code every request is refused with.
    refuses: Option<&'static str>,
}

type Blobs = Arc<Mutex<Fake>>;

fn refusal(status: StatusCode, code: &'static str) -> Response {
    (status, [("x-ms-error-code", code)]).into_response()
}

async fn azure(Shared(fake): Shared<Blobs>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let body: Bytes = axum::body::to_bytes(body, usize::MAX).await.unwrap();
    let mut fake = fake.lock().unwrap();
    if let Some(code) = fake.refuses {
        return refusal(StatusCode::FORBIDDEN, code);
    }
    let query = parts.uri.query().unwrap();
    assert!(query.contains("sig=s3cret"), "{query}");
    assert_eq!(parts.headers["x-ms-version"], "2023-11-03");
    let name = parts.uri.path().strip_prefix("/acct/copies").unwrap();
    let name = name.trim_start_matches('/').replace("%2B", "+");
    match parts.method {
        Method::GET if !name.is_empty() => fake.blobs.get(&name).map_or_else(
            || refusal(StatusCode::NOT_FOUND, "BlobNotFound"),
            |b| b.clone().into_response(),
        ),
        Method::GET => {
            // One a page.
            let from = query.split('&').find_map(|p| p.strip_prefix("marker="));
            let mut rest = fake
                .blobs
                .iter()
                .skip_while(|(n, _)| from.is_some_and(|f| n.replace('+', "%2B") != f));
            let blob = rest.next().map_or(String::new(), |(n, b)| {
                format!(
                    "<Blob><Name>{n}</Name><Properties><Content-Length>{}</Content-Length>\
                     </Properties></Blob>",
                    b.len()
                )
            });
            let next = rest.next().map_or("", |(n, _)| n);
            format!(
                "\u{feff}<EnumerationResults><Blobs>{blob}</Blobs>\
                 <NextMarker>{next}</NextMarker></EnumerationResults>"
            )
            .into_response()
        }
        Method::PUT => {
            assert_eq!(parts.headers["x-ms-blob-type"], "BlockBlob");
            assert_eq!(parts.headers["x-ms-access-tier"], "Hot");
            assert_eq!(parts.headers["if-none-match"], "*");
            assert_eq!(
                parts.headers["content-length"],
                body.len().to_string().as_str()
            );
            fake.blobs.insert(name, body.to_vec());
            if fake.versioning {
                (StatusCode::CREATED, [("x-ms-version-id", "1")]).into_response()
            } else {
                StatusCode::CREATED.into_response()
            }
        }
        Method::DELETE if fake.locked.contains(&name) => {
            refusal(StatusCode::CONFLICT, "BlobImmutableDueToPolicy")
        }
        Method::DELETE => {
            fake.blobs.remove(&name).unwrap();
            StatusCode::ACCEPTED.into_response()
        }
        _ => unreachable!(),
    }
}

struct Test {
    dir: PathBuf,
    fake: Blobs,
    link: String,
    _server: tokio::runtime::Runtime,
}

impl Drop for Test {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

impl Test {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("exchequer-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let fake = Blobs::default();
        let server = tokio::runtime::Runtime::new().unwrap();
        let listener = server
            .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
            .unwrap();
        let link = format!(
            "http://{}/acct/copies?sp=rcdl&se=2099-01-01T00%3A00%3A00Z&sig=s3cret",
            listener.local_addr().unwrap()
        );
        let app = Router::new().fallback(azure).with_state(fake.clone());
        server.spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            dir,
            fake,
            link,
            _server: server,
        }
    }

    fn copies(&self, max_bytes: u64) -> Copies {
        let azure = Azure {
            container: Container::new(&self.link).unwrap(),
        };
        let limits = Limits {
            max_age_days: 365,
            max_bytes,
        };
        Copies::new(&self.dir, Ok(azure), limits)
    }

    /// A local backup made then; its file's name.
    fn backup(&self, at: OffsetDateTime) -> String {
        let name = format!(
            "exchequer-{}{:02}{:02}T{:02}0000Z-v0034-4.0.1-dev.2+g1a.dump",
            at.year(),
            u8::from(at.month()),
            at.day(),
            at.hour()
        );
        fs::write(self.dir.join(&name), format!("the ledger, {name}")).unwrap();
        name
    }

    fn stored(&self) -> Vec<String> {
        self.fake.lock().unwrap().blobs.keys().cloned().collect()
    }

    /// Puts a copy of 10 kB there.
    fn old_copy(&self, at: OffsetDateTime) -> String {
        let local = self.backup(at);
        fs::remove_file(self.dir.join(&local)).unwrap();
        let name = format!("{local}.age");
        let mut fake = self.fake.lock().unwrap();
        fake.blobs.insert(name.clone(), vec![0; 10_000]);
        name
    }

    fn list(&self) -> Vec<Backup> {
        local::entries(&self.dir)
            .unwrap()
            .into_iter()
            .map(|e| e.backup)
            .collect()
    }
}

#[test]
fn copies_the_newest_encrypted_once_a_day() {
    let t = Test::new("copies");
    let c = t.copies(1_000_000);
    assert_eq!(
        c.look(NOW, &keys()).unwrap(),
        Next::Nothing,
        "nothing to copy"
    );
    t.backup(NOW - DAY * 40);
    let first = t.backup(NOW - HOUR * 3);
    assert_eq!(c.look(NOW, &[]).unwrap(), Next::Nothing);
    assert!(t.stored().is_empty(), "nobody could open it");
    assert_eq!(c.look(NOW, &keys()).unwrap(), Next::Nothing);
    assert_eq!(t.stored(), [format!("{first}.age")]);

    // Encrypted there, and either passkey opens it.
    let azure = c.azure.as_ref().unwrap();
    let there = t.fake.lock().unwrap().blobs[&format!("{first}.age")].clone();
    assert!(!String::from_utf8_lossy(&there).contains("the ledger"));
    for secret in PASSKEYS {
        let mut plain = Vec::new();
        azure.fetch(&first, secret, &mut plain).unwrap();
        assert_eq!(plain, format!("the ledger, {first}").into_bytes());
    }
    let refused =
        |file: &str, secret: &str| azure.fetch(file, secret, &mut Vec::new()).unwrap_err();
    let other = PASSKEYS[0].replacen('A', "B", 1);
    assert_eq!(
        refused(&first, &other),
        "that passkey can't open this backup"
    );
    assert_eq!(
        refused("exchequer-x.dump", PASSKEYS[0]),
        "the backup isn't in Azure"
    );
    let left: Vec<_> = fs::read_dir(&t.dir)
        .unwrap()
        .map(|f| f.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.contains(".age"))
        .collect();
    assert!(left.is_empty(), "{left:?}");

    // The next one waits until a day after it.
    let second = t.backup(NOW);
    let due = NOW - HOUR * 3 + DAY;
    assert_eq!(c.look(NOW, &keys()).unwrap(), Next::Copy(due));
    assert_eq!(c.status(&t.list()).waiting_since, Some(NOW));
    assert_eq!(c.look(due, &keys()).unwrap(), Next::Nothing);
    assert_eq!(t.stored().len(), 2);

    let s = c.status(&t.list());
    assert_eq!(s.location, "azure:acct/copies");
    assert_eq!(
        (s.count, s.waiting_since, s.keeps_deleted),
        (2, None, false)
    );
    let newest = s.newest.unwrap();
    assert_eq!(newest.file, format!("{second}.age"));
    assert_eq!((newest.at, newest.location), (NOW, s.location));

    // Known after a restart, before Azure answers; not for another container.
    assert_eq!(t.copies(1).list().len(), 2);
    let mut other = Test::new("copies-other");
    other.link = t.link.replace("/copies", "/others");
    fs::copy(t.dir.join(STATE_FILE), other.dir.join(STATE_FILE)).unwrap();
    assert!(other.copies(1).list().is_empty());
}

#[test]
fn limits_age_and_leaves_locked_ones() {
    let t = Test::new("copies-age");
    let c = t.copies(1_000_000);
    let ancient = t.old_copy(NOW - DAY * 400);
    let locked = t.old_copy(NOW - DAY * 380);
    t.fake.lock().unwrap().locked.insert(locked.clone());
    t.fake
        .lock()
        .unwrap()
        .blobs
        .insert("exchequer-notes.txt".to_owned(), vec![]);
    let new = t.backup(NOW);
    c.look(NOW, &keys()).unwrap();
    assert!(!t.stored().contains(&ancient));
    assert_eq!(
        t.stored(),
        [
            locked,
            format!("{new}.age"),
            "exchequer-notes.txt".to_owned()
        ]
    );
    assert_eq!(c.status(&[]).count, 2, "what isn't a copy isn't counted");
}

#[test]
fn never_goes_over_the_size_limit() {
    let t = Test::new("copies-size");
    let old = [5, 4, 3].map(|d| t.old_copy(NOW - DAY * d));
    let new = format!("{}.age", t.backup(NOW));

    // Locked: nothing is stored until a lock ends.
    t.fake.lock().unwrap().locked.insert(old[0].clone());
    let said = t.copies(30_000).look(NOW, &keys()).unwrap_err();
    assert!(said.contains("still locked"), "{said}");
    assert_eq!(t.stored(), old);
    t.fake.lock().unwrap().locked.clear();
    t.copies(30_000).look(NOW, &keys()).unwrap();
    assert_eq!(t.stored(), [old[1].clone(), old[2].clone(), new.clone()]);

    // The newest copy isn't given up for one that isn't there yet.
    t.fake.lock().unwrap().blobs.remove(&new);
    let said = t.copies(10_000).look(NOW, &keys()).unwrap_err();
    assert!(said.contains("too small for two"), "{said}");
    assert_eq!(t.stored(), [old[2].clone()]);
}

#[test]
fn says_what_is_wrong() {
    let t = Test::new("copies-wrong");
    t.backup(NOW);
    let c = t.copies(1_000_000);
    for (code, want) in [
        (
            "AuthenticationFailed",
            "Azure refused the link (AuthenticationFailed). It's valid until 2099-01-01",
        ),
        ("ContainerNotFound", "the Azure container doesn't exist"),
    ] {
        t.fake.lock().unwrap().refuses = Some(code);
        assert_eq!(c.look(NOW, &keys()).unwrap_err(), want);
    }
    let expires = |link: &str| {
        let mut old = Test::new("copies-expired");
        old.link = link.to_owned();
        old.backup(NOW);
        let c = old.copies(1_000_000);
        (c.status(&[]).link_expires, c.look(NOW, &keys()).err())
    };
    t.fake.lock().unwrap().refuses = Some("AuthenticationFailed");
    for se in [
        "2026-01-02T00%3A00%3A00Z",
        "2026-01-02T00:00:00Z",
        "2026-01-02",
    ] {
        let (at, said) = expires(&t.link.replace("2099-01-01T00%3A00%3A00Z", se));
        assert_eq!(at, Some(datetime!(2026-01-02 00:00 UTC)));
        assert_eq!(said.unwrap(), "the Azure link expired on 2026-01-02");
    }
    t.fake.lock().unwrap().refuses = None;
    t.fake.lock().unwrap().versioning = true;
    c.look(NOW, &keys()).unwrap();
    assert!(c.status(&[]).keeps_deleted);

    let mut gone = t.copies(1);
    gone.azure.as_mut().unwrap().container =
        Container::new("http://127.0.0.1:1/acct/copies?sig=s3cret").unwrap();
    let said = gone.look(NOW, &keys()).unwrap_err();
    assert!(
        said.starts_with("can't reach Azure") && !said.contains("s3cret"),
        "{said}"
    );

    // Wrong settings show like a failure.
    let c = Copies::new(&t.dir, Err("no link".to_owned()), c.limits);
    assert_eq!(c.status(&[]).failure.unwrap().error, "no link");
}
