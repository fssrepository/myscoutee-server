use myscoutee_base::common::bootstrap::env_or;
use std::{path::PathBuf, time::Duration};

#[derive(Clone)]
pub struct Registry {
    pub demo: bool,
    pub enabled: bool,
    pub outbound_allowed: bool,
    pub confirmed: bool,
    pub trust_on_first_use: bool,
    pub allow_http: bool,
    pub base_url: String,
    pub scope: String,
    pub private_key: PathBuf,
    pub public_key: PathBuf,
    pub state_dir: PathBuf,
    pub package_key: PathBuf,
    pub expected_fingerprint: String,
    pub software_version: String,
    pub http_hosts: String,
    pub connect_timeout: Duration,
    pub request_timeout: Duration,
    pub retry_delay: Duration,
    pub max_response_bytes: usize,
}

fn duration(key: &str, default: u64) -> Duration {
    let raw = env_or(key, "");
    let s = raw.trim();
    for (suffix, scale) in [
        ("ms", 1),
        ("s", 1000),
        ("m", 60000),
        ("h", 3600000),
        ("", 1),
    ] {
        if let Some(n) = s.strip_suffix(suffix)
            && let Some(ms) = n
                .parse::<u64>()
                .ok()
                .and_then(|v| v.checked_mul(scale))
                .filter(|ms| *ms > 0)
        {
            return Duration::from_millis(ms);
        }
    }
    Duration::from_secs(default)
}

impl Registry {
    pub fn load(demo: bool) -> Self {
        let (prefix, keys, state) = if demo {
            (
                "REGISTRY_DEMO_",
                "/var/lib/myscoutee/registry-demo/keys",
                "/var/lib/myscoutee/registry-demo/state",
            )
        } else {
            (
                "REGISTRY_",
                "/etc/myscoutee/registry",
                "/var/lib/myscoutee/registry",
            )
        };
        let read = |key: &str, fallback: &str| {
            env_or(&format!("{prefix}{key}"), fallback)
                .trim()
                .to_owned()
        };
        let flag = |name: &str| env_or(name, "false").trim().eq_ignore_ascii_case("true");
        Self {
            demo,
            enabled: flag("REGISTRY_ENABLED"),
            outbound_allowed: demo || flag("REGISTRY_OUTBOUND_ALLOWED"),
            confirmed: !demo && flag("REGISTRY_OPERATOR_REGISTRATION_CONFIRMED"),
            trust_on_first_use: !demo && flag("REGISTRY_TRUST_ON_FIRST_USE"),
            base_url: read("BASE_URL", ""),
            scope: read("SCOPE", ""),
            private_key: read(
                "PRIVATE_KEY_PATH",
                &format!("{keys}/deployment-private-key.pem"),
            )
            .into(),
            public_key: read(
                "PUBLIC_KEY_PATH",
                &format!("{keys}/deployment-public-key.der"),
            )
            .into(),
            state_dir: read("STATE_DIR", state).into(),
            package_key: env_or(
                "OPERATOR_UPDATE_RELEASE_PUBLIC_KEY_PATH",
                "/etc/myscoutee/update/release-public-key.pem",
            )
            .into(),
            expected_fingerprint: read("EXPECTED_KEY_FINGERPRINT", ""),
            software_version: env_or("MYSCOUTEE_VERSION", "unknown").trim().into(),
            allow_http: read("ALLOW_INSECURE_HTTP", "").eq_ignore_ascii_case("true"),
            http_hosts: read("INSECURE_HTTP_ALLOWED_HOSTS", ""),
            connect_timeout: duration("REGISTRY_CONNECT_TIMEOUT", 5),
            request_timeout: duration("REGISTRY_REQUEST_TIMEOUT", 20),
            retry_delay: duration("REGISTRY_RETRY_DELAY", 60),
            max_response_bytes: env_or("REGISTRY_MAX_RESPONSE_BYTES", "")
                .trim()
                .parse::<i64>()
                .unwrap_or(1048576)
                .clamp(1024, 4194304) as usize,
        }
    }
}
