use super::Registry;
use myscoutee_base::common::bootstrap::Error;
use reqwest::{Url, redirect::Policy};
use serde::de::DeserializeOwned;
use serde_json::Value;

#[derive(Debug)]
pub struct HTTPError {
    pub status: u16,
    pub code: String,
    pub message: String,
}
impl std::fmt::Display for HTTPError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.code)
    }
}
impl std::error::Error for HTTPError {}
fn failure(status: u16, code: &str) -> Error {
    Box::new(HTTPError {
        status,
        code: code.into(),
        message: String::new(),
    })
}
fn unavailable<E>(_: E) -> Error {
    failure(0, "registry_unavailable")
}

pub fn origin(value: &str) -> Result<String, Error> {
    let s = value.trim();
    let Some((_, authority)) = s.split_once("://") else {
        return Err("invalid registry origin".into());
    };
    let host = authority.strip_suffix('/').unwrap_or(authority);
    if host.is_empty()
        || host.contains(['@', '/', '?', '#', '\\', '%'])
        || host.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err("invalid registry origin".into());
    }
    let u = Url::parse(s)?;
    if !matches!(u.scheme(), "http" | "https") || u.host().is_none() {
        return Err("invalid registry origin".into());
    }
    Ok(s.trim_end_matches('/').into())
}

#[derive(Clone)]
pub struct Client {
    pub config: Registry,
    http: reqwest::Client,
}
impl Client {
    pub fn new(mut config: Registry) -> Result<Self, Error> {
        if !config.enabled || !config.outbound_allowed {
            return Err("registry egress disabled".into());
        }
        config.base_url = origin(&config.base_url)?;
        let url = Url::parse(&config.base_url)?;
        if url.scheme() == "http" {
            let host = url
                .host_str()
                .ok_or("missing registry host")?
                .trim_matches(['[', ']']);
            let allowed = host == "localhost"
                || host
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|v| v.is_loopback())
                || config
                    .http_hosts
                    .split(',')
                    .any(|v| host.eq_ignore_ascii_case(v.trim()));
            if !config.allow_http || !allowed {
                return Err("registry requires HTTPS".into());
            }
        }
        let version: String = config
            .software_version
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let http = reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(config.connect_timeout)
            .timeout(config.request_timeout)
            .redirect(Policy::none())
            .user_agent(format!("myscoutee-backend/{version}"))
            .build()?;
        Ok(Self { config, http })
    }

    pub(super) async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, Error> {
        self.send(self.http.get(format!("{}{path}", self.config.base_url)))
            .await
    }
    pub(super) async fn query<T: DeserializeOwned>(
        &self,
        path: &str,
        pairs: &[(&str, &str)],
    ) -> Result<T, Error> {
        self.send(
            self.http
                .get(format!("{}{path}", self.config.base_url))
                .query(pairs),
        )
        .await
    }
    pub(super) async fn post<T: DeserializeOwned>(
        &self,
        path: &str,
        payload: &impl serde::Serialize,
    ) -> Result<T, Error> {
        self.send(
            self.http
                .post(format!("{}{path}", self.config.base_url))
                .header("Content-Type", "application/json")
                .body(serde_json::to_vec(payload)?),
        )
        .await
    }
    async fn send<T: DeserializeOwned>(
        &self,
        request: reqwest::RequestBuilder,
    ) -> Result<T, Error> {
        let mut res = request
            .header("Accept", "application/json")
            .send()
            .await
            .map_err(unavailable)?;
        let status = res.status().as_u16();
        let mut data = Vec::new();
        while let Some(chunk) = res.chunk().await.map_err(unavailable)? {
            if chunk.len() > self.config.max_response_bytes - data.len() {
                return Err(failure(status, "registry_response_too_large"));
            }
            data.extend_from_slice(&chunk)
        }
        if !res.status().is_success() {
            let v = serde_json::from_slice::<Value>(&data).unwrap_or_default();
            let field = |k: &str| v["error"][k].as_str().unwrap_or_default().trim();
            let code = field("code");
            return Err(Box::new(HTTPError {
                status,
                code: if code.is_empty() {
                    format!("registry_http_{status}")
                } else {
                    code.into()
                },
                message: field("message").into(),
            }));
        }
        if !res
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|s| s.to_ascii_lowercase().starts_with("application/json"))
        {
            return Err(failure(status, "registry_invalid_content_type"));
        }
        serde_json::from_slice(&data).map_err(unavailable)
    }
}
