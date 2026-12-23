//! Fetching feeds and torrent files.
//!
//! The addresses come from feeds, so from strangers. Unless it is allowed, a
//! request never reaches a private address: beside this process sit the VPN
//! container's control server and, in the embedded setup, the whole network.

use std::collections::BTreeSet;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use regex::Regex;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use url::{Host, Url};

/// No feed or torrent file is anywhere near this large.
const MAX_BODY: usize = 32 * 1024 * 1024;

/// The site answered, but not with what was asked for.
#[derive(Debug, thiserror::Error)]
#[error("{host} answered {status}")]
pub struct Refused {
    host: String,
    pub status: reqwest::StatusCode,
}

pub struct Fetcher {
    http: reqwest::Client,
    allow_private: bool,
}

struct PublicOnly {
    allow_private: bool,
}

impl Resolve for PublicOnly {
    fn resolve(&self, name: Name) -> Resolving {
        let allow_private = self.allow_private;
        Box::pin(async move {
            let found: Vec<SocketAddr> = tokio::net::lookup_host((name.as_str(), 0))
                .await?
                // The tunnel carries IPv4 only.
                .filter(SocketAddr::is_ipv4)
                .filter(|addr| allow_private || is_public(addr.ip()))
                .collect();
            if found.is_empty() {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!("{} has no public IPv4 address", name.as_str()),
                )
                .into());
            }
            Ok(Box::new(found.into_iter()) as Addrs)
        })
    }
}

fn is_public(ip: IpAddr) -> bool {
    let IpAddr::V4(ip) = ip else {
        return false;
    };
    let [a, b, ..] = ip.octets();
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_multicast()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip == Ipv4Addr::UNSPECIFIED
        || a == 0
        || a >= 240
        // Carrier-grade NAT, which is also where mesh VPNs live.
        || (a == 100 && (64..128).contains(&b))
        || (a == 198 && (18..20).contains(&b)))
}

/// The resolver never sees an address written as a number, so look at those here.
fn check(url: &Url, allow_private: bool) -> Result<()> {
    if !matches!(url.scheme(), "http" | "https") {
        bail!("only http and https addresses can be fetched");
    }
    let literal = match url.host() {
        Some(Host::Ipv4(ip)) => Some(IpAddr::V4(ip)),
        Some(Host::Ipv6(ip)) => Some(IpAddr::V6(ip)),
        Some(Host::Domain(_)) => None,
        None => bail!("the address has no host"),
    };
    if !allow_private && literal.is_some_and(|ip| !is_public(ip)) {
        bail!("this address is on a private network, which is not allowed");
    }
    Ok(())
}

impl Fetcher {
    pub fn new(device: Option<&str>, allow_private: bool) -> Result<Self> {
        let mut builder = reqwest::Client::builder()
            .user_agent(concat!("tsukai/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(60))
            .connect_timeout(Duration::from_secs(20))
            // An environment proxy would lead around the tunnel.
            .no_proxy()
            .dns_resolver(Arc::new(PublicOnly { allow_private }))
            .redirect(reqwest::redirect::Policy::custom(move |attempt| {
                if attempt.previous().len() > 5 {
                    attempt.error("too many redirects")
                } else if let Err(e) = check(attempt.url(), allow_private) {
                    attempt.error(e.to_string())
                } else {
                    attempt.follow()
                }
            }));
        if let Some(device) = device {
            builder = builder.interface(device);
        }
        Ok(Self {
            http: builder.build()?,
            allow_private,
        })
    }

    pub async fn get(&self, address: &str) -> Result<Vec<u8>> {
        let url = Url::parse(address).context("this is not a valid address")?;
        check(&url, self.allow_private)?;
        let host = url.host_str().unwrap_or_default().to_owned();
        let mut response = self
            .http
            .get(url)
            .send()
            .await
            // The address may carry a key, which has no place in a log.
            .map_err(reqwest::Error::without_url)
            .with_context(|| format!("could not reach {host}"))?;
        if !response.status().is_success() {
            let status = response.status();
            return Err(Refused { host, status }.into());
        }
        let mut body = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(reqwest::Error::without_url)
            .with_context(|| format!("{host} broke off"))?
        {
            if body.len() + chunk.len() > MAX_BODY {
                bail!("{host} sent more than a feed or torrent file could be");
            }
            body.extend_from_slice(&chunk);
        }
        Ok(body)
    }
}

/// The one torrent a page is about: its file, or else its magnet link.
pub fn torrent_on(page: &str, address: &str) -> Result<String> {
    static LINK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)href\s*=\s*["'](magnet:\?[^"']+|[^"']+\.torrent(?:\?[^"']*)?)["']"#)
            .unwrap()
    });
    let base = Url::parse(address).context("this is not a valid address")?;
    let (mut magnets, mut files) = (BTreeSet::new(), BTreeSet::new());
    for found in LINK.captures_iter(page) {
        let link = found[1].replace("&amp;", "&");
        if link.starts_with("magnet:") {
            magnets.insert(link);
        } else if let Ok(link) = base.join(&link) {
            files.insert(link.to_string());
        }
    }
    if files.is_empty() && magnets.is_empty() {
        bail!("there is no torrent at this address");
    }
    let mut one = [files, magnets]
        .into_iter()
        .filter(|links| links.len() == 1);
    let one = one.next().and_then(|links| links.into_iter().next());
    one.context("this page lists several torrents; open the one you want and copy its address")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_about_one_torrent_leads_to_it() {
        let page = "https://example.org/view/7";
        let file = r#"<a href="/download/7.torrent">Torrent</a>"#;
        let magnet = r#"<a href='magnet:?xt=urn:btih:ab&amp;dn=Harbor'>Magnet</a>"#;
        let read = |html: &str| torrent_on(html, page);
        assert_eq!(
            read(&format!("{file}{magnet}{file}")).unwrap(),
            "https://example.org/download/7.torrent"
        );
        assert_eq!(read(magnet).unwrap(), "magnet:?xt=urn:btih:ab&dn=Harbor");
        assert!(read("<p>Not found</p>").is_err());
        let list = format!("{file}{}", file.replace('7', "8"));
        assert!(read(&list).unwrap_err().to_string().contains("several"));
    }

    #[test]
    fn private_addresses_are_told_from_public_ones() {
        for ip in [
            "127.0.0.1",
            "10.2.0.1",
            "192.168.1.1",
            "172.18.0.2",
            "169.254.1.1",
            "100.85.1.1",
            "0.0.0.0",
            "::1",
        ] {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["1.1.1.1", "100.1.1.1", "185.178.208.182"] {
            assert!(is_public(ip.parse().unwrap()), "{ip}");
        }
    }

    #[tokio::test]
    async fn a_private_address_is_refused_however_it_is_written() {
        let fetcher = Fetcher::new(None, false).unwrap();
        for address in [
            "http://127.0.0.1:8000/v1/publicip/ip",
            "http://[::1]/",
            "http://0x7f.1/",
            "file:///etc/passwd",
        ] {
            assert!(fetcher.get(address).await.is_err(), "{address}");
        }
        let error = fetcher.get("http://localhost:1/").await.unwrap_err();
        assert!(format!("{error:#}").contains("no public IPv4"), "{error:#}");
    }
}
