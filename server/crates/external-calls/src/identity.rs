//! An AI agent's identity document (design §10): the public JSON at the
//! HTTPS address it gives as its OAuth client ID, with its name and where it
//! may be sent back to. Nothing about the household is sent.
//!
//! The address is the agent's to choose, so only public hosts are asked: it
//! can't make the server reach into its own network. That's checked on the
//! addresses actually connected to, redirects aren't followed and the
//! system's proxy isn't used.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use serde::Deserialize;
use ureq::http::Uri;
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{DefaultConnector, NextTimeout};

/// How long the whole request may take.
const TIMEOUT: Duration = Duration::from_secs(5);
/// The largest document read.
const MAX_RESPONSE: u64 = 64 * 1024;

/// What the document says, as far as signing in needs it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Identity {
    /// The document's own address.
    pub client_id: String,
    pub client_name: Option<String>,
    #[serde(default)]
    pub redirect_uris: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("HTTP {0}")]
    Status(u16),
    /// No answer: the network, TLS, a timeout, or not a public address.
    #[error("unreachable: {0}")]
    Transport(String),
    #[error("not an identity document: {0}")]
    Malformed(String),
}

/// Reads identity documents: the HTTP client, or a stand-in in tests.
pub trait Identify: Send + Sync {
    /// The document at `url`, an `https://` address.
    fn identity(&self, url: &str) -> Result<Identity, Error>;
}

/// The HTTP client.
pub struct Client(ureq::Agent);

impl Default for Client {
    fn default() -> Self {
        Self::with(PublicOnly(DefaultResolver::default()), true)
    }
}

impl Client {
    fn with(resolver: impl Resolver, https_only: bool) -> Self {
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(TIMEOUT))
            .http_status_as_error(false)
            .https_only(https_only)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .proxy(None)
            .build();
        Self(ureq::Agent::with_parts(
            config,
            DefaultConnector::default(),
            resolver,
        ))
    }
}

impl Identify for Client {
    fn identity(&self, url: &str) -> Result<Identity, Error> {
        let mut res = self
            .0
            .get(url)
            .header("accept", "application/json")
            .call()
            .map_err(|e| Error::Transport(e.to_string()))?;
        if res.status().as_u16() != 200 {
            return Err(Error::Status(res.status().as_u16()));
        }
        let body = res
            .body_mut()
            .with_config()
            .limit(MAX_RESPONSE)
            .read_to_vec()
            .map_err(|e| Error::Transport(e.to_string()))?;
        serde_json::from_slice(&body).map_err(|e| Error::Malformed(e.to_string()))
    }
}

/// Resolves names as usual, keeping only public addresses.
#[derive(Debug)]
struct PublicOnly(DefaultResolver);

impl Resolver for PublicOnly {
    fn resolve(
        &self,
        uri: &Uri,
        config: &ureq::config::Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let found = self.0.resolve(uri, config, timeout)?;
        let mut public = self.empty();
        for addr in found.iter().filter(|a| is_public(a)) {
            public.push(*addr);
        }
        if public.is_empty() {
            return Err(ureq::Error::HostNotFound);
        }
        Ok(public)
    }
}

fn is_public(addr: &SocketAddr) -> bool {
    match addr.ip() {
        IpAddr::V4(ip) => v4_is_public(ip),
        IpAddr::V6(ip) => ip
            .to_ipv4_mapped()
            .map_or_else(|| v6_is_public(ip), v4_is_public),
    }
}

fn v4_is_public(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_documentation()
        || a == 0
        || a >= 224 // multicast, reserved, broadcast
        || (a == 100 && (64..128).contains(&b)) // shared (carrier NAT, VPNs)
        || (a, b, c) == (192, 0, 0)
        || (a == 198 && (18..20).contains(&b))) // benchmarking
}

/// Global unicast (`2000::/3`), less the ranges that wrap an IPv4 address
/// (Teredo, 6to4) and documentation's.
fn v6_is_public(ip: Ipv6Addr) -> bool {
    let [a, b, ..] = ip.segments();
    a & 0xe000 == 0x2000 && a != 0x2002 && (a, b) != (0x2001, 0) && (a, b) != (0x2001, 0xdb8)
}

#[cfg(test)]
mod tests;
