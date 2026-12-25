//! Forward auth: a reverse proxy with single sign-on (Authelia, Authentik, oauth2-proxy, Traefik
//! with OIDC, …) has already logged the user in and names them in a header. Off unless
//! `HAUL_AUTH_PROXY_HEADER` is set, and the header only counts from the addresses in
//! `HAUL_AUTH_TRUSTED_PROXIES`: anyone else who reaches the port could set it too.

use std::net::{IpAddr, SocketAddr};

use anyhow::{bail, Context, Result};
use axum::extract::{ConnectInfo, Request};
use axum::http::{header, Extensions, HeaderMap, HeaderName};
use ipnet::IpNet;

use crate::api::App;

#[derive(Clone, Debug)]
pub struct ForwardAuth {
    header: HeaderName,
    trusted: Vec<IpNet>,
}

impl ForwardAuth {
    /// `None` without a header name. A header without trusted proxies is an error: Haul must not
    /// start open to everyone, nor with a login the user believes to be gone.
    pub fn parse(header: Option<&str>, trusted: Option<&str>) -> Result<Option<Self>> {
        let Some(header) = header.map(str::trim).filter(|h| !h.is_empty()) else {
            return Ok(None);
        };
        let header = header.parse().context("HAUL_AUTH_PROXY_HEADER")?;
        let trusted = trusted
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(parse_net)
            .collect::<Result<Vec<_>>>()?;
        if trusted.is_empty() {
            bail!(
                "HAUL_AUTH_PROXY_HEADER needs HAUL_AUTH_TRUSTED_PROXIES, the addresses of the \
                 reverse proxy (e.g. 172.18.0.10): anyone who reaches Haul could set the header"
            );
        }
        Ok(Some(Self { header, trusted }))
    }

    fn trusts(&self, peer: IpAddr) -> bool {
        // On a dual-stack socket an IPv4 peer arrives as ::ffff:a.b.c.d
        let peer = peer.to_canonical();
        self.trusted.iter().any(|net| net.contains(&peer))
    }

    /// The user the proxy names. The header twice is refused: one of them may be the client's.
    fn user(&self, peer: IpAddr, headers: &HeaderMap) -> Option<String> {
        let mut values = headers.get_all(&self.header).iter();
        let (Some(value), None) = (values.next(), values.next()) else {
            return None;
        };
        let user = String::from_utf8_lossy(value.as_bytes()).trim().to_string();
        (!user.is_empty() && self.trusts(peer)).then_some(user)
    }
}

fn parse_net(text: &str) -> Result<IpNet> {
    let net = text
        .parse::<IpNet>()
        .or_else(|_| text.parse::<IpAddr>().map(IpNet::from))
        .with_context(|| format!("HAUL_AUTH_TRUSTED_PROXIES: {text:?} is no address or network"))?;
    // ::ffff:a.b.c.d is IPv4, as for the peer it is compared with
    Ok(match (net.addr().to_canonical(), net.prefix_len()) {
        (addr @ IpAddr::V4(_), len) if net.addr().is_ipv6() && len >= 96 => {
            IpNet::new(addr, len - 96)?
        }
        _ => net,
    })
}

/// The user a trusted proxy has logged in, if this request comes from one.
pub(super) fn proxy_user(app: &App, headers: &HeaderMap, ext: &Extensions) -> Option<String> {
    let auth = app.engine.cfg.forward_auth.as_ref()?;
    // The TCP peer, never X-Forwarded-For: that one is only what the client says
    let ConnectInfo(peer) = ext.get::<ConnectInfo<SocketAddr>>()?;
    auth.user(peer.ip(), headers)
}

/// Whether a request may change something with the proxy's login alone. Haul's own cookie is
/// `SameSite=Lax`, so other websites cannot use it; the proxy's cookie may lack that, and its
/// header then sits on requests another website made the browser send.
pub(super) fn from_own_page(req: &Request) -> bool {
    if req.method().is_safe() {
        return true;
    }
    let text = |name: &str| req.headers().get(name).and_then(|v| v.to_str().ok());
    if let Some(site) = text("sec-fetch-site") {
        return matches!(site, "same-origin" | "none");
    }
    // Browsers leave Sec-Fetch-Site out on plain HTTP, but always send the Origin with a POST.
    // Without either it is a program.
    let Some(origin) = req.headers().get(header::ORIGIN) else {
        return true;
    };
    let host = |url: &str| {
        let url = url::Url::parse(url).ok()?;
        url.host_str().map(str::to_string)
    };
    let origin = origin.to_str().ok().and_then(host);
    origin.is_some()
        && [text("host"), text("x-forwarded-host")]
            .into_iter()
            .flatten()
            // Several proxies list the hosts they were asked for, the browser's first
            .filter_map(|own| own.split(',').next())
            .map(str::trim)
            .any(|own| host(&format!("http://{own}")) == origin)
}

#[cfg(test)]
mod tests;
