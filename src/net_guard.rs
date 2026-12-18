//! Kiểm tra URL, IP an toàn và chống SSRF / DNS rebinding dùng chung cho webhook và AI.
use std::{
    io,
    net::{IpAddr, Ipv6Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};
use reqwest::{
    Client, Url,
    dns::{Addrs, Name, Resolve, Resolving},
};

pub fn allowed_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            !ip.is_link_local()
                && !ip.is_unspecified()
                && !ip.is_multicast()
                && ip.octets()[0] != 0
                && ip.octets()[0] < 224
                && ip.octets() != [100, 100, 100, 200]
        }
        IpAddr::V6(ip) => {
            if let Some(mapped) = ip.to_ipv4_mapped() {
                return allowed_ip(mapped.into());
            }
            !ip.is_unspecified()
                && !ip.is_multicast()
                && ip.segments()[0] & 0xffc0 != 0xfe80
                && ip != Ipv6Addr::new(0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254)
        }
    }
}

fn is_loopback_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_loopback(),
        IpAddr::V6(v6) => v6.is_loopback() || v6.to_ipv4_mapped().is_some_and(|m| m.is_loopback()),
    }
}

pub fn is_private_or_loopback_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_multicast()
                || v4.is_broadcast()
                || v4.is_documentation()
                || (v4.octets()[0] == 100 && (v4.octets()[1] & 0b1100_0000) == 64)
                || v4.octets()[0] == 0
        }
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_private_or_loopback_ip(IpAddr::V4(mapped));
            }
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (v6.segments()[0] & 0xfe00) == 0xfc00
                || (v6.segments()[0] & 0xffc0) == 0xfe80
        }
    }
}

fn is_loopback_host(host: &str) -> bool {
    let h = host
        .trim()
        .trim_matches(['[', ']'])
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if h == "localhost" || h.ends_with(".localhost") {
        return true;
    }
    h.parse::<IpAddr>().is_ok_and(is_loopback_ip)
}

pub fn is_lan_or_loopback_host(host: &str) -> bool {
    let h = host
        .trim()
        .trim_matches(['[', ']'])
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if h.is_empty() {
        return false;
    }
    if h == "localhost"
        || h.ends_with(".localhost")
        || h == "supervisor"
        || h.ends_with(".local")
        || h.ends_with(".lan")
    {
        return true;
    }
    match h.parse::<IpAddr>() {
        Ok(IpAddr::V4(v4)) => v4.is_loopback() || v4.is_private(),
        Ok(IpAddr::V6(v6)) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return mapped.is_loopback() || mapped.is_private();
            }
            v6.is_loopback() || (v6.segments()[0] & 0xfe00) == 0xfc00
        }
        Err(_) => false,
    }
}

pub fn validate_url_with(
    raw: &str,
    err_too_long: &'static str,
    err_invalid: &'static str,
    err_blocked: &'static str,
) -> Result<Url, &'static str> {
    if raw.len() > 2048 {
        return Err(err_too_long);
    }
    let url = Url::parse(raw).map_err(|_| err_invalid)?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.host_str().is_none()
    {
        return Err(err_invalid);
    }
    let host = url.host_str().unwrap().trim_matches(['[', ']']);
    if matches!(
        host.trim_end_matches('.').to_ascii_lowercase().as_str(),
        "metadata.google.internal" | "metadata" | "instance-data"
    ) {
        return Err(err_blocked);
    }
    if let Ok(ip) = host.parse::<IpAddr>()
        && !allowed_ip(ip)
    {
        return Err(err_blocked);
    }
    Ok(url)
}

pub fn validate_ai_url(raw: &str, ralo_port: u16) -> Result<Url, &'static str> {
    let url = validate_url_with(
        raw,
        "ai_url_khong_hop_le",
        "ai_url_khong_hop_le",
        "ai_dich_bi_chan",
    )?;
    if url.port() == Some(0) {
        return Err("ai_url_khong_hop_le");
    }
    if ralo_port > 0
        && url.port_or_known_default() == Some(ralo_port)
        && url.host_str().is_some_and(is_loopback_host)
    {
        return Err("ai_dich_bi_chan");
    }
    Ok(url)
}

pub fn validate_mcp_url(
    raw: &str,
    ralo_port: u16,
    allow_private: bool,
) -> Result<Url, &'static str> {
    let url = validate_ai_url(raw, ralo_port)?;
    if !allow_private {
        let host = url
            .host_str()
            .unwrap()
            .trim_matches(['[', ']'])
            .trim_end_matches('.')
            .to_ascii_lowercase();
        if let Ok(ip) = host.parse::<IpAddr>() {
            if is_private_or_loopback_ip(ip) {
                return Err("ai_dich_bi_chan");
            }
        } else if is_lan_or_loopback_host(&host)
            || host.ends_with(".internal")
            || !host.contains('.')
        {
            return Err("ai_dich_bi_chan");
        }
    }
    Ok(url)
}

pub fn validate_online_url(
    raw: &str,
    ralo_port: u16,
    allow_private: bool,
) -> Result<Url, &'static str> {
    validate_mcp_url(raw, ralo_port, allow_private)
}

pub fn filter_resolved_addrs<I: IntoIterator<Item = SocketAddr>>(
    addrs: I,
    block_loopback: bool,
) -> Result<Vec<SocketAddr>, io::Error> {
    let filtered: Vec<SocketAddr> = addrs
        .into_iter()
        .filter(|a| allowed_ip(a.ip()) && !(block_loopback && is_loopback_ip(a.ip())))
        .collect();
    if filtered.is_empty() {
        return Err(io::Error::other("ai_dich_bi_chan"));
    }
    Ok(filtered)
}

pub fn filter_mcp_resolved_addrs<I: IntoIterator<Item = SocketAddr>>(
    addrs: I,
    block_loopback: bool,
    block_private: bool,
) -> Result<Vec<SocketAddr>, io::Error> {
    let filtered: Vec<SocketAddr> = addrs
        .into_iter()
        .filter(|a| {
            allowed_ip(a.ip())
                && !(block_loopback && is_loopback_ip(a.ip()))
                && !(block_private && is_private_or_loopback_ip(a.ip()))
        })
        .collect();
    if filtered.is_empty() {
        return Err(io::Error::other("ai_dich_bi_chan"));
    }
    Ok(filtered)
}

pub struct SafeDns {
    pub block_loopback: bool,
}

impl Resolve for SafeDns {
    fn resolve(&self, name: Name) -> Resolving {
        let block_loopback = self.block_loopback;
        Box::pin(async move {
            let resolved = tokio::net::lookup_host((name.as_str(), 0)).await?;
            let addresses = filter_resolved_addrs(resolved, block_loopback)?;
            Ok(Box::new(addresses.into_iter()) as Addrs)
        })
    }
}

pub struct McpSafeDns {
    pub block_loopback: bool,
    pub block_private: bool,
}

impl Resolve for McpSafeDns {
    fn resolve(&self, name: Name) -> Resolving {
        let block_loopback = self.block_loopback;
        let block_private = self.block_private;
        Box::pin(async move {
            let resolved = tokio::net::lookup_host((name.as_str(), 0)).await?;
            let addresses = filter_mcp_resolved_addrs(resolved, block_loopback, block_private)?;
            Ok(Box::new(addresses.into_iter()) as Addrs)
        })
    }
}

pub fn build_ai_client(url: &Url, ralo_port: u16, timeout_s: u64) -> Result<Client, &'static str> {
    let block_loopback = ralo_port > 0 && url.port_or_known_default() == Some(ralo_port);
    Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(timeout_s.clamp(1, 120)))
        .dns_resolver(Arc::new(SafeDns { block_loopback }))
        .build()
        .map_err(|_| "ai_client_loi")
}

pub fn build_mcp_client(
    url: &Url,
    ralo_port: u16,
    allow_private: bool,
    timeout_s: u64,
) -> Result<Client, &'static str> {
    let block_loopback = ralo_port > 0 && url.port_or_known_default() == Some(ralo_port);
    Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(timeout_s.clamp(1_u64, 60_u64)))
        .dns_resolver(Arc::new(McpSafeDns {
            block_loopback,
            block_private: !allow_private,
        }))
        .build()
        .map_err(|_| "ai_client_loi")
}

pub fn build_online_client(
    url: &Url,
    ralo_port: u16,
    allow_private: bool,
    timeout_s: u64,
) -> Result<Client, &'static str> {
    build_mcp_client(url, ralo_port, allow_private, timeout_s)
}

pub fn build_supervisor_client(timeout_s: u64) -> Result<Client, &'static str> {
    Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(timeout_s.clamp(1, 120)))
        .build()
        .map_err(|_| "ai_client_loi")
}

pub async fn read_response_capped(
    mut resp: reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>, &'static str> {
    if resp.content_length().is_some_and(|n| n > max_bytes as u64) {
        return Err("ai_than_qua_lon");
    }
    let cap = resp
        .content_length()
        .map(|n| (n as usize).min(max_bytes))
        .unwrap_or(0)
        .min(64 * 1024);
    let mut out = Vec::with_capacity(cap);
    while let Some(chunk) = resp.chunk().await.map_err(|e| {
        if e.is_timeout() {
            "ai_het_gio"
        } else {
            "ai_doc_than_loi"
        }
    })? {
        if out.len().saturating_add(chunk.len()) > max_bytes {
            return Err("ai_than_qua_lon");
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}
