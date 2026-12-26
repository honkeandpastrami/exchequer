//! An Azure blob container, reached with the link (SAS URL) its owner made
//! for it. Only what copies need: list, create, read and delete.

use std::fs::File;
use std::io::Read;
use std::time::Duration;

use serde::Deserialize;
use time::format_description::well_known::{Iso8601, Rfc3339};
use time::{Date, OffsetDateTime};
use ureq::http::{Response, Uri};
use ureq::{Agent, Body};

const VERSION: &str = "2023-11-03";
const QUICK: Duration = Duration::from_secs(60);
/// The longest an upload or a download may take.
const TRANSFER: Duration = Duration::from_secs(6 * 60 * 60);
/// The most Azure takes in one request.
const MAX_BLOB: u64 = 5000 << 20;

pub struct Container {
    /// Without the query, which is a secret.
    url: String,
    sas: String,
    agent: Agent,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Blob {
    pub name: String,
    pub bytes: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Deleted {
    Gone,
    /// The container's retention policy doesn't allow it yet.
    Locked,
}

#[derive(Deserialize)]
struct Listing {
    #[serde(rename = "Blobs")]
    blobs: Blobs,
    #[serde(rename = "NextMarker", default)]
    next: String,
}

#[derive(Deserialize)]
struct Blobs {
    #[serde(rename = "Blob", default)]
    all: Vec<Listed>,
}

#[derive(Deserialize)]
struct Listed {
    #[serde(rename = "Name")]
    name: String,
    #[serde(rename = "Properties")]
    properties: Properties,
}

#[derive(Deserialize)]
struct Properties {
    #[serde(rename = "Content-Length")]
    bytes: u64,
}

impl Container {
    /// From the "Blob SAS URL" the Azure portal makes for a container.
    /// Errors never repeat it.
    pub fn new(link: &str) -> Result<Self, String> {
        let link = link.trim();
        let bad = "the Azure link isn't a container's Blob SAS URL";
        let uri: Uri = link.parse().map_err(|_| bad)?;
        let local = matches!(uri.host(), Some("127.0.0.1" | "localhost"));
        let (url, sas) = link.split_once('?').ok_or(bad)?;
        let url = url.trim_end_matches('/');
        let path = uri.path().trim_matches('/');
        // An emulator has the account in the path.
        let deep = path.matches('/').count() == usize::from(local);
        if !(uri.scheme_str() == Some("https") || local) || path.is_empty() || !deep {
            return Err(bad.to_owned());
        }
        let this = Self {
            url: url.to_owned(),
            sas: sas.to_owned(),
            agent: Agent::config_builder()
                .http_status_as_error(false)
                .timeout_connect(Some(Duration::from_secs(30)))
                .build()
                .into(),
        };
        if this.param("sig").is_none() {
            return Err(bad.to_owned());
        }
        // Absent if they're in a stored access policy.
        if let Some(sp) = this.param("sp")
            && !(sp.contains(['c', 'w'])
                && sp.contains('r')
                && sp.contains('d')
                && sp.contains('l'))
        {
            return Err("the Azure link must allow Read, Create, Delete and List".to_owned());
        }
        Ok(this)
    }

    fn param(&self, name: &str) -> Option<&str> {
        self.sas
            .split('&')
            .filter_map(|p| p.split_once('='))
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v)
    }

    /// When the link stops working; `None` if it doesn't say.
    pub fn expires(&self) -> Option<OffsetDateTime> {
        let se = self.param("se")?.replace("%3A", ":").replace("%3a", ":");
        OffsetDateTime::parse(&se, &Rfc3339).ok().or_else(|| {
            let day = Date::parse(&se, &Iso8601::DATE).ok()?;
            Some(day.midnight().assume_utc())
        })
    }

    /// `azure:<account>/<container>`.
    pub fn location(&self) -> String {
        let rest = self.url.split_once("://").map_or("", |(_, r)| r);
        let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
        match path.split_once('/') {
            Some(_) => format!("azure:{path}"),
            None => format!("azure:{}/{path}", host.split('.').next().unwrap_or(host)),
        }
    }

    pub fn list(&self) -> Result<Vec<Blob>, String> {
        let mut out = Vec::new();
        let mut marker = String::new();
        loop {
            let mut request = self
                .agent
                .get(format!(
                    "{}?restype=container&comp=list&prefix=exchequer-&{}",
                    self.url, self.sas
                ))
                .header("x-ms-version", VERSION);
            if !marker.is_empty() {
                request = request.query("marker", &marker);
            }
            let r = request.config().timeout_global(Some(QUICK)).build().call();
            let mut r = self.answer(r)?;
            let xml = r.body_mut().read_to_string().map_err(|e| unreachable(&e))?;
            let page = listing(&xml)?;
            out.extend(page.blobs.all.into_iter().map(|b| Blob {
                name: b.name,
                bytes: b.properties.bytes,
            }));
            if page.next.is_empty() {
                return Ok(out);
            }
            marker = page.next;
        }
    }

    /// Stores `file` as a new blob: all of it or nothing. Says whether the
    /// account keeps deleted blobs as old versions.
    pub fn put(&self, name: &str, file: &File) -> Result<bool, String> {
        let bytes = file.metadata().map_err(|e| e.to_string())?.len();
        if bytes > MAX_BLOB {
            return Err("the backup is over 5000 MiB, the most Azure takes at once".to_owned());
        }
        let r = self
            .agent
            .put(self.blob(name))
            .header("x-ms-version", VERSION)
            .header("x-ms-blob-type", "BlockBlob")
            .header("x-ms-access-tier", "Hot")
            .header("If-None-Match", "*")
            .content_type("application/octet-stream")
            .config()
            .timeout_global(Some(TRANSFER))
            .build()
            .send(file);
        let r = self.answer(r)?;
        Ok(r.headers().contains_key("x-ms-version-id"))
    }

    pub fn get(&self, name: &str) -> Result<impl Read + use<>, String> {
        let r = self
            .agent
            .get(self.blob(name))
            .header("x-ms-version", VERSION)
            .config()
            .timeout_global(Some(TRANSFER))
            .build()
            .call();
        Ok(self.answer(r)?.into_body().into_reader())
    }

    pub fn delete(&self, name: &str) -> Result<Deleted, String> {
        let r = self
            .agent
            .delete(self.blob(name))
            .header("x-ms-version", VERSION)
            .config()
            .timeout_global(Some(QUICK))
            .build()
            .call();
        match r {
            Ok(r) if code(&r) == Some("BlobImmutableDueToPolicy") => Ok(Deleted::Locked),
            Ok(r) if code(&r) == Some("BlobNotFound") => Ok(Deleted::Gone),
            r => self.answer(r).map(|_| Deleted::Gone),
        }
    }

    fn blob(&self, name: &str) -> String {
        // The only character of a backup's name that needs it.
        format!("{}/{}?{}", self.url, name.replace('+', "%2B"), self.sas)
    }

    /// The answer, if it's a success; or what went wrong.
    fn answer(&self, r: Result<Response<Body>, ureq::Error>) -> Result<Response<Body>, String> {
        let r = r.map_err(|e| unreachable(&e))?;
        if r.status().is_success() {
            return Ok(r);
        }
        let code = code(&r).unwrap_or("no reason given");
        Err(match code {
            "AuthorizationPermissionMismatch" => {
                "Azure refused the link: it must allow Read, Create, Delete and List".to_owned()
            }
            "BlobNotFound" => "the backup isn't in Azure".to_owned(),
            "ContainerNotFound" => "the Azure container doesn't exist".to_owned(),
            // It expired, or its key was changed, or a firewall is in the way.
            _ if matches!(r.status().as_u16(), 401 | 403) => match self.expires() {
                Some(at) if at <= OffsetDateTime::now_utc() => {
                    format!("the Azure link expired on {}", at.date())
                }
                Some(at) => {
                    format!(
                        "Azure refused the link ({code}). It's valid until {}",
                        at.date()
                    )
                }
                None => format!("Azure refused the link ({code})"),
            },
            _ => format!("Azure answered {} ({code})", r.status().as_u16()),
        })
    }
}

fn code(r: &Response<Body>) -> Option<&str> {
    r.headers().get("x-ms-error-code")?.to_str().ok()
}

/// Its errors can name the host, never the whole link.
fn unreachable(e: &ureq::Error) -> String {
    match e {
        ureq::Error::BadUri(_) => "the Azure link isn't a URL".to_owned(),
        e => format!("can't reach Azure: {e}"),
    }
}

fn listing(xml: &str) -> Result<Listing, String> {
    // Azure's starts with a byte order mark.
    quick_xml::de::from_str(xml.trim_start_matches('\u{feff}'))
        .map_err(|e| format!("can't read Azure's list: {e}"))
}

#[cfg(test)]
mod tests;
