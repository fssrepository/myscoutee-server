use mongodb::bson::{Document, doc};
use myscoutee_base::{
    common::{iso, parse_exact_instant},
    domain::integrations::service::mcp_event_callback::public_address,
};
use quick_xml::{Reader, events::Event};
use reqwest::Url;
use std::{env, time::Duration};
use time::OffsetDateTime;
use tokio::net::lookup_host;

pub fn valid_exchange_source(raw: &str, demo: bool) -> bool {
    if raw.is_empty() {
        return true;
    }
    let Ok(uri) = Url::parse(raw) else {
        return false;
    };
    if !uri.has_host()
        || !uri.username().is_empty()
        || uri.password().is_some()
        || raw.contains(['#', ' ', '\\'])
        || raw.chars().any(char::is_control)
    {
        return false;
    }
    let (restricted, dev) = exchange_hosts(&uri, demo);
    (!restricted || dev) && (uri.scheme() == "https" || dev && uri.scheme() == "http")
}
fn exchange_hosts(uri: &Url, demo: bool) -> (bool, bool) {
    let hosts = env::var("PAYMENT_EXCHANGE_RATE_DEVELOPMENT_HOSTS").unwrap_or_else(|_| {
        if env::var("SPRING_PROFILES_ACTIVE").is_ok_and(|p| p == "dev") {
            "payment-simulator".into()
        } else {
            String::new()
        }
    });
    let hosts: Vec<_> = hosts
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let dev = hosts
        .iter()
        .any(|h| h.eq_ignore_ascii_case(uri.host_str().unwrap_or_default()))
        || demo
            && env::var("PAYMENT_SIMULATOR_BASE_URL")
                .ok()
                .and_then(|s| Url::parse(s.trim()).ok())
                .is_some_and(|origin| origin.origin() == uri.origin());
    (!hosts.is_empty(), dev)
}

const LIMIT: usize = 1 << 20;
pub(super) async fn fetch_exchange_rates(raw: &str, demo: bool) -> Option<Vec<Document>> {
    let raw = raw.trim();
    if !valid_exchange_source(raw, demo) {
        return None;
    }
    let uri = Url::parse(raw).ok()?;
    let host = uri.host_str()?.trim_matches(['[', ']']);
    let mut client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(8));
    if !exchange_hosts(&uri, demo).1 {
        // Pin every connection to the validated DNS answers.
        let addrs: Vec<_> = tokio::time::timeout(
            Duration::from_secs(3),
            lookup_host((host, uri.port_or_known_default()?)),
        )
        .await
        .ok()?
        .ok()?
        .collect();
        if addrs.is_empty() || addrs.iter().any(|a| !public_address(a.ip())) {
            return None;
        }
        client = client.resolve_to_addrs(host, &addrs);
    }
    let mut response = client.build().ok()?.get(uri.clone()).send().await.ok()?;
    if response.status() != reqwest::StatusCode::OK {
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if bytes.len() + chunk.len() > LIMIT {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    parse_exchange_rates(&bytes, host, OffsetDateTime::now_utc())
}

// BigDecimal precision and scale are based on the unscaled significant digits.
fn plain_rate(raw: &str) -> Option<String> {
    let raw = raw.strip_prefix('+').unwrap_or(raw);
    let (decimal, exp) = match raw.split_once(['e', 'E']) {
        Some((s, exp)) => (s, exp.parse::<i32>().ok()?),
        None => (raw, 0),
    };
    let (whole, frac) = decimal.split_once('.').unwrap_or((decimal, ""));
    if !whole
        .bytes()
        .chain(frac.bytes())
        .all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let value = format!("{whole}{frac}");
    let digits = value.trim_start_matches('0');
    let scale = (frac.len() as i32).checked_sub(exp)?;
    if digits.is_empty() || digits.len() > 24 || !(-24..=16).contains(&scale) {
        return None;
    }
    if scale <= 0 {
        return Some(format!("{digits}{}", "0".repeat((-scale) as usize)));
    }
    let scale = scale as usize;
    if scale >= digits.len() {
        return Some(format!("0.{}{digits}", "0".repeat(scale - digits.len())));
    }
    let (a, b) = digits.split_at(digits.len() - scale);
    Some(format!("{a}.{b}"))
}

fn parse_exchange_rates(bytes: &[u8], host: &str, now: OffsetDateTime) -> Option<Vec<Document>> {
    let mut reader = Reader::from_reader(bytes);
    reader.config_mut().expand_empty_elements = true;
    let mut rows = Vec::new();
    let mut depth = 0usize;
    let mut root = false;
    let mut day: Option<(usize, String, Document)> = None;
    loop {
        match reader.read_event().ok()? {
            Event::Eof => break,
            Event::DocType(_) => return None,
            Event::Text(txt) if depth == 0 && !txt.as_ref().iter().all(u8::is_ascii_whitespace) => {
                return None;
            }
            Event::Start(node) => {
                if depth == 0 && root {
                    return None;
                }
                root = true;
                depth += 1;
                if node.local_name().as_ref() != b"Cube" {
                    continue;
                }
                let mut attrs = Document::new();
                for attr in node.attributes() {
                    let attr = attr.ok()?;
                    let name = std::str::from_utf8(attr.key.as_ref()).ok()?;
                    if matches!(name, "time" | "currency" | "rate") {
                        attrs.insert(
                            name,
                            attr.decode_and_unescape_value(reader.decoder())
                                .ok()?
                                .into_owned(),
                        );
                    }
                }
                if let Ok(date) = attrs.get_str("time") {
                    if day.is_some()
                        || rows.len() >= 400
                        || parse_exact_instant(&format!("{date}T00:00:00Z"))? > now
                    {
                        return None;
                    }
                    day = Some((depth, date.to_owned(), Document::new()));
                } else if let Some((_, _, rates)) = day.as_mut() {
                    let code = attrs.get_str("currency").ok()?;
                    let rate = plain_rate(attrs.get_str("rate").ok()?)?;
                    if code.len() != 3
                        || !code.bytes().all(|c| c.is_ascii_uppercase())
                        || rates.insert(code, rate).is_some()
                    {
                        return None;
                    }
                }
            }
            Event::End(_) => {
                if day.as_ref().is_some_and(|(level, _, _)| *level == depth) {
                    let (_, date, rates) = day.take()?;
                    if rates.is_empty() {
                        return None;
                    }
                    rows.push(doc! {"_id":date,"source":host,"rates":rates,"fetchedAt":iso(now)});
                }
                depth = depth.checked_sub(1)?;
            }
            _ => {}
        }
    }
    (depth == 0 && !rows.is_empty()).then_some(rows)
}
