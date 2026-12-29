//! HTTPS GET only. Policy records are the only DNS source. No system fallback.
#![cfg(target_os = "linux")]
use curl::easy::{Easy, List};
use orion_domain::{RequestId, SandboxId};
use orion_errors::{Code, Result};
use orion_policy::{Grant, Policy};
use std::{net::IpAddr, time::Instant};

fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let [a, b, c, _] = v.octets();
            !(v.is_private()
                || v.is_loopback()
                || v.is_link_local()
                || v.is_documentation()
                || a == 0
                || a >= 224
                || matches!(
                    (a, b, c),
                    (100, 64..=127, _) | (192, 0, 0) | (192, 88, 99) | (198, 18..=19, _)
                )
                || v.octets() == [168, 63, 129, 16])
        }
        IpAddr::V6(v) => {
            let [a, b, ..] = v.segments();
            (0x2000..0x4000).contains(&a)
                && a != 0x2002
                && !(a == 0x2001 && (b <= 0x1ff || b == 0xdb8))
                && !(0x3fff == a && b <= 0xfff)
        }
    }
}
fn destination(p: &Policy, url: &str, answers: &[IpAddr], node: &[IpAddr]) -> Result<IpAddr> {
    p.authorize(Grant::Fetch)?;
    let (host, path) = url
        .strip_prefix("https://")
        .and_then(|s| s.split_once('/'))
        .ok_or(Code::Forbidden)?;
    if host != p.host
        || p.port != 443
        || !host.contains('.')
        || !host.ends_with(|c: char| c.is_ascii_lowercase())
        || host.split('.').any(|label| {
            label.is_empty()
                || label.len() > 63
                || label.starts_with('-')
                || label.ends_with('-')
                || !label
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        })
        || path.len() > 512
        || !path
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"/-_~.?=&".contains(&c))
        || answers
            .iter()
            .any(|ip| !p.addresses.contains(ip) || node.contains(ip) || !public(*ip))
    {
        return Err(Code::Forbidden);
    }
    answers.first().copied().ok_or(Code::Forbidden)
}
pub struct Meter {
    pub sandbox: SandboxId,
    pub exec: RequestId,
    pub connections: u32,
    pub bytes: usize,
}
pub fn get(p: &Policy, url: &str, max: usize, end: Instant, meter: &mut Meter) -> Result<String> {
    let node = if_addrs::get_if_addrs()
        .map_err(|_| Code::Unavailable)?
        .iter()
        .map(|n| n.ip())
        .collect::<Vec<_>>();
    request(p, url, max, end, meter, &node, https)
}
struct Response {
    body: Vec<u8>,
    location: Option<String>,
}
fn request(
    p: &Policy,
    url: &str,
    max: usize,
    end: Instant,
    meter: &mut Meter,
    node: &[IpAddr],
    mut send: impl FnMut(&str, IpAddr, usize, Instant, &mut Meter) -> Result<Response>,
) -> Result<String> {
    if !(1..=2048).contains(&max) {
        return Err(Code::InvalidArgument);
    }
    let mut next = url.to_owned();
    for _ in 0..3 {
        if Instant::now() >= end {
            return Err(Code::DeadlineExceeded);
        }
        let ip = destination(p, &next, &p.addresses, node)?;
        meter.connections += 1;
        let r = send(&next, ip, max, end, meter)?;
        if meter.bytes > max || r.body.len() > max {
            return Err(Code::ResourceExhausted);
        }
        if let Some(location) = r.location {
            next = location
        } else {
            return String::from_utf8(r.body).map_err(|_| Code::InvalidArgument);
        }
    }
    Err(Code::ResourceExhausted)
}
fn https(url: &str, ip: IpAddr, max: usize, end: Instant, meter: &mut Meter) -> Result<Response> {
    fn err(_: curl::Error) -> Code {
        Code::Unavailable
    }
    let mut easy = Easy::new();
    easy.url(url).map_err(err)?;
    easy.proxy("").map_err(err)?;
    easy.follow_location(false).map_err(err)?;
    let mut pin = List::new();
    let target = match ip {
        IpAddr::V4(v) => v.to_string(),
        IpAddr::V6(v) => format!("[{v}]"),
    };
    pin.append(&format!("::{target}:443")).map_err(err)?;
    easy.connect_to(pin).map_err(err)?;
    easy.timeout(
        end.checked_duration_since(Instant::now())
            .filter(|d| d.as_millis() > 0)
            .ok_or(Code::DeadlineExceeded)?,
    )
    .map_err(err)?;
    easy.max_recv_speed(64 * 1024).map_err(err)?;
    easy.max_filesize(max as u64).map_err(err)?;
    let mut data = Vec::new();
    let mut headers = 0;
    {
        let mut t = easy.transfer();
        t.header_function(|b| {
            headers += b.len();
            headers <= 8192
        })
        .map_err(err)?;
        t.write_function(|b| {
            meter.bytes += b.len();
            if meter.bytes > max {
                return Ok(0);
            }
            data.extend_from_slice(b);
            Ok(b.len())
        })
        .map_err(err)?;
        t.perform().map_err(|e| {
            if e.is_operation_timedout() {
                Code::DeadlineExceeded
            } else if e.is_write_error() || e.is_filesize_exceeded() {
                Code::ResourceExhausted
            } else {
                Code::Unavailable
            }
        })?;
    }
    let location = match easy.response_code().map_err(err)? {
        200..=299 => None,
        301 | 302 | 303 | 307 | 308 => Some(
            easy.redirect_url()
                .map_err(err)?
                .ok_or(Code::Forbidden)?
                .to_owned(),
        ),
        _ => return Err(Code::Unavailable),
    };
    Ok(Response {
        body: data,
        location,
    })
}
#[cfg(test)]
#[path = "../../../tests/security/network/proxy.rs"]
mod tests;
