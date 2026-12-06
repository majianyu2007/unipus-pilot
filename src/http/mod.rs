//! HTTP client, cookie jar, auth-token injection, retries.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, anyhow};
use reqwest::header::{CONTENT_TYPE, HeaderMap, RETRY_AFTER, USER_AGENT};
use reqwest::{Method, RequestBuilder, Response, StatusCode, Url};
use reqwest_cookie_store::{CookieStore, CookieStoreMutex};
use serde::Serialize;
use serde_json::Value;
use tokio::sync::{Mutex, OwnedMutexGuard, RwLock};
use tokio::time::Instant;

use crate::api;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Hosts {
    pub sso: String,
    pub main: String,
    pub content: String,
    pub bbs: String,
    pub qiniu: String,
}

impl Default for Hosts {
    fn default() -> Self {
        Self {
            sso: SSO_HOST.into(),
            main: MAIN_HOST.into(),
            content: CONTENT_HOST.into(),
            bbs: BBS_HOST.into(),
            qiniu: QINIU_UPLOAD.into(),
        }
    }
}

impl Hosts {
    pub fn all(&self) -> [&str; 5] {
        [&self.sso, &self.main, &self.content, &self.bbs, &self.qiniu]
    }

    pub fn is_platform(&self, host: &str) -> bool {
        host == "unipus.cn"
            || host.ends_with(".unipus.cn")
            || self.all().iter().any(|base| {
                url::Url::parse(base)
                    .ok()
                    .and_then(|u| u.host_str().map(str::to_string))
                    .is_some_and(|h| h == host)
            })
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct HttpConfig {
    pub timeout_secs: u64,
    pub retries: u32,
    pub min_interval_ms: u64,
    pub cooldown_secs: u64,
    pub user_agent: String,
}

impl Default for HttpConfig {
    fn default() -> Self {
        Self {
            timeout_secs: 30,
            retries: 3,
            min_interval_ms: 1200,
            cooldown_secs: 120,
            user_agent: String::new(),
        }
    }
}

fn load_cookies(path: &str) -> Vec<cookie::Cookie<'static>> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(items) = serde_json::from_str::<Vec<serde_json::Value>>(&text) else {
        return Vec::new();
    };
    items
        .into_iter()
        .filter_map(|v| {
            let name = v.get("name")?.as_str()?.to_string();
            let value = v.get("value")?.as_str()?.to_string();
            let domain = v
                .get("domain")
                .and_then(|d| d.as_str())
                .unwrap_or("")
                .trim_start_matches('.')
                .to_string();
            let mut b = cookie::Cookie::build((name, value)).path(
                v.get("path")
                    .and_then(|p| p.as_str())
                    .unwrap_or("/")
                    .to_string(),
            );
            if !domain.is_empty() {
                b = b.domain(domain);
            }
            if v.get("secure").and_then(|s| s.as_bool()).unwrap_or(false) {
                b = b.secure(true);
            }
            Some(b.build())
        })
        .collect()
}

pub const SSO_HOST: &str = "https://sso.unipus.cn";
pub const MAIN_HOST: &str = "https://uai.unipus.cn";
pub const CONTENT_HOST: &str = "https://ucontent.unipus.cn";
pub const BBS_HOST: &str = "https://ucloud.unipus.cn";
pub const QINIU_UPLOAD: &str = "https://upload.qiniup.com";

/// Recent desktop UAs. Empty `HttpConfig::user_agent` picks one per process.
pub const USER_AGENTS: &[&str] = &[
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/157.0.0.0 Safari/537.36",
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/156.0.0.0 Safari/537.36",
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.1 Safari/605.1.15",
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:145.0) Gecko/20100101 Firefox/145.0",
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/157.0.0.0 Safari/537.36 Edg/157.0.0.0",
];

pub fn random_ua() -> &'static str {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let index = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed) % USER_AGENTS.len();
    USER_AGENTS[index]
}

#[derive(Debug, thiserror::Error)]
#[error("服务端限流；距下次可重试约 {remaining_secs} 秒")]
pub(crate) struct RateLimited {
    remaining_secs: u64,
}

pub(crate) fn rate_limited_error(_message: String) -> anyhow::Error {
    // Caller has no Http here; a short fixed cooldown is enough to pause the run.
    RateLimited {
        remaining_secs: 120,
    }
    .into()
}

#[derive(Default)]
pub(crate) struct Gate {
    last: Option<Instant>,
    blocked: Option<(Instant, Duration)>,
    strikes: u32,
}

impl Gate {
    fn remaining(&self) -> Duration {
        self.blocked.map_or(Duration::ZERO, |(at, delay)| {
            delay.saturating_sub(at.elapsed())
        })
    }

    pub(crate) fn deferred(&self) -> RateLimited {
        let remaining = self.remaining();
        RateLimited {
            remaining_secs: remaining
                .as_secs()
                .saturating_add(u64::from(remaining.subsec_nanos() != 0)),
        }
    }

    pub(crate) async fn wait(&mut self, min_interval: Duration, max_wait: Duration) -> Result<()> {
        let remaining = self.remaining();
        if remaining > max_wait {
            return Err(self.deferred().into());
        }
        let spacing = self.last.map_or(Duration::ZERO, |at| {
            min_interval.saturating_sub(at.elapsed())
        });
        let wait = remaining.max(spacing);
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
        self.last = Some(Instant::now());
        Ok(())
    }

    pub(crate) fn back_off(&mut self, server_delay: Option<Duration>, base: Duration) {
        let delay = server_delay.unwrap_or_else(|| base.saturating_mul(1 << self.strikes.min(5)));
        self.strikes = self.strikes.saturating_add(1);
        self.blocked = Some((Instant::now(), self.remaining().max(delay)));
    }

    pub(crate) fn recovered(&mut self) {
        self.strikes = 0;
        self.blocked = None;
    }
}

pub(crate) fn retry_after(headers: &HeaderMap, now: SystemTime) -> Option<Duration> {
    let value = headers.get(RETRY_AFTER)?.to_str().ok()?.trim();
    if let Ok(seconds) = value.parse::<u64>() {
        return Some(Duration::from_secs(seconds));
    }
    let date = chrono::NaiveDateTime::parse_from_str(value, "%a, %d %b %Y %H:%M:%S GMT").ok()?;
    let target: SystemTime = date.and_utc().into();
    Some(target.duration_since(now).unwrap_or_default())
}

fn is_platform(host: &str) -> bool {
    host == "unipus.cn" || host.ends_with(".unipus.cn")
}

fn client_hints(ua: &str) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    let platform = if ua.contains("Windows") {
        Some("\"Windows\"")
    } else if ua.contains("Macintosh") || ua.contains("Mac OS X") {
        Some("\"macOS\"")
    } else if ua.contains("Android") {
        Some("\"Android\"")
    } else if ua.contains("iPhone") || ua.contains("iPad") {
        Some("\"iOS\"")
    } else if ua.contains("Linux") {
        Some("\"Linux\"")
    } else {
        None
    };
    if ua.contains("Firefox/") {
        return out;
    }
    let brands = if ua.contains("Edg/") {
        "\"Microsoft Edge\";v=\"157\", \"Chromium\";v=\"157\", \"Not_A Brand\";v=\"24\""
    } else if ua.contains("Chrome/") {
        "\"Google Chrome\";v=\"157\", \"Chromium\";v=\"157\", \"Not_A Brand\";v=\"24\""
    } else {
        ""
    };
    if !brands.is_empty() {
        out.push(("sec-ch-ua", brands.to_string()));
        out.push((
            "sec-ch-ua-mobile",
            if ua.contains("Mobile") || ua.contains("Android") || ua.contains("iPhone") {
                "?1".into()
            } else {
                "?0".into()
            },
        ));
        if let Some(platform) = platform {
            out.push(("sec-ch-ua-platform", platform.into()));
        }
    }
    out.push(("accept-language", "zh-CN,zh;q=0.9,en;q=0.8".into()));
    out
}

/// Shared HTTP client. One instance per app.
pub struct Http {
    client: reqwest::Client,
    completion_client: reqwest::Client,
    gate: Mutex<Gate>,
    min_interval: Duration,
    cooldown_base: Duration,
    jar: Arc<CookieStoreMutex>,
    cookie_file: Option<String>,
    open_id: RwLock<String>,
    auth: RwLock<String>,
    retries: u32,
    ua: String,
    hints: Vec<(&'static str, String)>,
    hosts: Hosts,
}

impl Http {
    pub fn new(cfg: &HttpConfig, cookie_file: Option<String>, hosts: &Hosts) -> Result<Self> {
        let mut store = CookieStore::default();
        if let Some(path) = cookie_file.as_deref() {
            for cookie in load_cookies(path) {
                let Some(domain) = cookie.domain() else {
                    continue;
                };
                let Ok(url) = url::Url::parse(&format!("https://{domain}/")) else {
                    continue;
                };
                let _ = store.insert_raw(&cookie, &url);
            }
        }
        Self::with_cookie_store(cfg, cookie_file, store, hosts)
    }

    pub(crate) fn fresh(
        cfg: &HttpConfig,
        cookie_file: Option<String>,
        hosts: &Hosts,
    ) -> Result<Self> {
        Self::with_cookie_store(cfg, cookie_file, CookieStore::default(), hosts)
    }

    fn with_cookie_store(
        cfg: &HttpConfig,
        cookie_file: Option<String>,
        store: CookieStore,
        hosts: &Hosts,
    ) -> Result<Self> {
        let jar = Arc::new(CookieStoreMutex::new(store));
        let ua = if cfg.user_agent.trim().is_empty() {
            random_ua().to_string()
        } else {
            cfg.user_agent.clone()
        };
        let hints = client_hints(&ua);
        let client = reqwest::Client::builder()
            .cookie_provider(jar.clone())
            .user_agent(&ua)
            .retry(reqwest::retry::never())
            .timeout(std::time::Duration::from_secs(cfg.timeout_secs))
            .build()
            .context("build http client")?;
        let completion_client = reqwest::Client::builder()
            .user_agent(&ua)
            .timeout(Duration::from_secs(cfg.timeout_secs))
            .retry(reqwest::retry::never())
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .context("build AI HTTP client")?;
        Ok(Self {
            client,
            completion_client,
            gate: Mutex::new(Gate::default()),
            min_interval: Duration::from_millis(cfg.min_interval_ms),
            cooldown_base: Duration::from_secs(cfg.cooldown_secs.max(1)),
            jar,
            cookie_file,
            open_id: RwLock::new(String::new()),
            auth: RwLock::new(String::new()),
            retries: cfg.retries,
            ua,
            hints,
            hosts: hosts.clone(),
        })
    }

    pub async fn set_auth(&self, value: impl Into<String>) {
        *self.auth.write().await = value.into();
    }

    pub async fn import_cookies(&self, path: &str) -> Result<usize> {
        let cookies = load_cookies(path);
        let mut store = self.jar.lock().unwrap();
        let mut n = 0;
        for cookie in cookies {
            let Some(domain) = cookie.domain() else {
                continue;
            };
            if !is_platform(domain) {
                continue;
            }
            let Ok(url) = url::Url::parse(&format!("https://{domain}/")) else {
                continue;
            };
            if store.insert_raw(&cookie, &url).is_ok() {
                n += 1;
            }
        }
        Ok(n)
    }

    pub fn jwt_from_jar(&self) -> Option<String> {
        let guard = self.jar.lock().ok()?;
        guard
            .iter_any()
            .find(|c| c.name() == "jwt")
            .map(|c| c.value().to_string())
    }

    pub async fn set_open_id(&self, open_id: impl Into<String>) {
        *self.open_id.write().await = open_id.into();
    }

    pub async fn open_id(&self) -> String {
        self.open_id.read().await.clone()
    }

    pub fn ua(&self) -> &str {
        &self.ua
    }

    pub fn hosts(&self) -> &Hosts {
        &self.hosts
    }

    fn decorate(&self, request: RequestBuilder) -> RequestBuilder {
        let mut request = request.header(USER_AGENT, &self.ua);
        for (name, value) in &self.hints {
            request = request.header(*name, value);
        }
        request
    }

    pub fn save_cookies(&self) -> Result<()> {
        let Some(path) = self.cookie_file.as_deref() else {
            return Ok(());
        };
        let parent = std::path::Path::new(path)
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| std::path::Path::new("."));
        std::fs::create_dir_all(parent)?;
        let guard = self.jar.lock().map_err(|e| anyhow!("cookie lock: {e}"))?;
        let out: Vec<_> = guard
            .iter_unexpired()
            .map(|c| {
                serde_json::json!({
                    "name": c.name(),
                    "value": c.value(),
                    "domain": c.domain().unwrap_or(""),
                    "path": c.path().unwrap_or("/"),
                    "secure": c.secure().unwrap_or(false),
                })
            })
            .collect();
        drop(guard);
        let mut cache = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer_pretty(&mut cache, &out)?;
        cache.persist(path)?;
        Ok(())
    }

    pub async fn get(&self, url: &str) -> Result<Response> {
        self.send(Method::GET, url, None, &[]).await
    }

    pub async fn get_json(&self, url: &str) -> Result<Value> {
        let resp = self.get(url).await?;
        let status = resp.status();
        let text = resp.text().await?;
        if !status.is_success() {
            return Err(anyhow!(
                "GET {url} -> {status}: {}",
                text.chars().take(300).collect::<String>()
            ));
        }
        if text.trim().is_empty() {
            return Err(anyhow!("GET {url} -> {status} 空响应"));
        }
        Ok(serde_json::from_str(&text)?)
    }

    pub async fn post_json<T: Serialize + ?Sized>(&self, url: &str, body: &T) -> Result<Value> {
        self.post_json_headers(url, body, &[]).await
    }

    pub async fn post_json_headers<T: Serialize + ?Sized>(
        &self,
        url: &str,
        body: &T,
        headers: &[(&str, &str)],
    ) -> Result<Value> {
        let bytes = serde_json::to_vec(body)?;
        let resp = self
            .send(
                Method::POST,
                url,
                Some((bytes, "application/json")),
                headers,
            )
            .await?;
        let status = resp.status();
        let text = resp.text().await?;
        if !status.is_success() {
            return Err(anyhow!(
                "POST {url} -> {status}: {}",
                text.chars().take(300).collect::<String>()
            ));
        }
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        Ok(serde_json::from_str(&text)?)
    }

    pub(crate) async fn ai_gate(&self, url: &Url) -> OwnedMutexGuard<Gate> {
        // Share cooldowns across the standalone AI tool and course runner.
        type ProviderGates = Mutex<HashMap<String, Arc<Mutex<Gate>>>>;
        static GATES: LazyLock<ProviderGates> = LazyLock::new(Mutex::default);
        let gate = GATES
            .lock()
            .await
            .entry(url.origin().ascii_serialization())
            .or_default()
            .clone();
        gate.lock_owned().await
    }

    pub(crate) async fn post_completion(
        &self,
        url: &Url,
        body: &Value,
        bearer: Option<&str>,
    ) -> Result<Response> {
        let mut request = self
            .decorate(self.completion_client.post(url.clone()))
            .json(body);
        if let Some(bearer) = bearer {
            request = request.bearer_auth(bearer);
        }
        Ok(request.send().await.map_err(reqwest::Error::without_url)?)
    }

    pub async fn post_bbs(
        &self,
        url: &str,
        body: &serde_json::Value,
        jwt: &str,
    ) -> Result<serde_json::Value> {
        let bytes = serde_json::to_vec(body)?;
        let request = self.client.post(url);
        let request = self
            .decorate(request)
            .header("Authorization", jwt)
            .header("appid", self.open_id().await)
            .header(CONTENT_TYPE, "application/json")
            .header("u-platform", "2")
            .header("u-app-id", "1501")
            .header("Origin", self.hosts.content.clone())
            .body(bytes);
        let resp = self.send_request(request, true, false).await?;
        let status = resp.status();
        let text = resp.text().await?;
        if !status.is_success() {
            return Err(anyhow!(
                "POST {url} -> {status}: {}",
                text.chars().take(300).collect::<String>()
            ));
        }
        Ok(serde_json::from_str(&text)?)
    }

    pub async fn post_raw_json<T: Serialize + ?Sized>(
        &self,
        url: &str,
        body: &T,
        auth: &str,
    ) -> Result<Value> {
        let bytes = serde_json::to_vec(body)?;
        let open_id = self.open_id().await;
        let request = self.client.post(url);
        let request = self
            .decorate(request)
            .header("Authorization", auth)
            .header("x-annotator-auth-token", api::annotator_token(&open_id))
            .header(CONTENT_TYPE, "application/json")
            .body(bytes);
        let resp = self.send_request(request, true, false).await?;
        let status = resp.status();
        let text = resp.text().await?;
        if !status.is_success() {
            return Err(anyhow!(
                "POST {url} -> {status}: {}",
                text.chars().take(300).collect::<String>()
            ));
        }
        Ok(serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    pub async fn post_multipart_bytes(
        &self,
        url: &str,
        fields: Vec<(String, String)>,
        file_field: &str,
        file_name: &str,
        mime: &str,
        bytes: Vec<u8>,
    ) -> Result<Value> {
        let part = reqwest::multipart::Part::bytes(bytes)
            .file_name(file_name.to_string())
            .mime_str(mime)?;
        let mut form = reqwest::multipart::Form::new();
        for (k, v) in fields {
            form = form.text(k, v);
        }
        form = form.part(file_field.to_string(), part);
        let request = self.client.post(url);
        let request = self.decorate(request).multipart(form);
        let resp = self.send_request(request, false, false).await?;
        let status = resp.status();
        let text = resp.text().await?;
        if !status.is_success() {
            return Err(anyhow!(
                "POST {url} -> {status}: {}",
                text.chars().take(300).collect::<String>()
            ));
        }
        Ok(serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    pub async fn get_text(&self, url: &str) -> Result<String> {
        let resp = self.get(url).await?;
        let status = resp.status();
        let text = resp.text().await?;
        if !status.is_success() {
            return Err(anyhow!(
                "GET {url} -> {status}: {}",
                text.chars().take(300).collect::<String>()
            ));
        }
        Ok(text)
    }

    async fn send(
        &self,
        method: Method,
        url: &str,
        body: Option<(Vec<u8>, &str)>,
        headers: &[(&str, &str)],
    ) -> Result<Response> {
        let url = Url::parse(url)?;
        let host = url.host_str().unwrap_or_default().to_string();
        let platform = self.hosts.is_platform(&host);
        let safe_read = method == Method::GET;
        let send_auth = self.hosts.all().iter().any(|base| {
            url::Url::parse(base)
                .ok()
                .and_then(|u| u.host_str().map(str::to_string))
                .as_deref()
                == Some(host.as_str())
        }) || matches!(host.as_str(), "ipub.unipus.cn" | "ipublish.unipus.cn");
        let mut request = self.decorate(self.client.request(method, url));
        if send_auth {
            let auth = self.auth.read().await.clone();
            if !auth.is_empty() {
                request = request.header("Authorization", auth);
            }
            let open_id = self.open_id().await;
            if !open_id.is_empty() {
                request = request.header("x-annotator-auth-token", api::annotator_token(&open_id));
                request = request.header("appid", "undefined");
            }
            if Some(host.as_str())
                == url::Url::parse(&self.hosts.bbs)
                    .ok()
                    .and_then(|u| u.host_str().map(str::to_string))
                    .as_deref()
            {
                request = request.header("u-platform", "2").header("u-app-id", "1501");
            }
        }
        for (k, v) in headers {
            request = request.header(*k, *v);
        }
        if let Some((bytes, mime)) = body {
            request = request
                .header(CONTENT_TYPE, mime)
                .body(bytes)
                .header("Origin", self.hosts.content.clone());
        }
        self.send_request(request, platform, safe_read).await
    }

    async fn send_request(
        &self,
        mut request: RequestBuilder,
        platform: bool,
        safe_read: bool,
    ) -> Result<Response> {
        let mut gate = if platform {
            Some(self.gate.lock().await)
        } else {
            None
        };
        let max_retries = if safe_read { self.retries.min(5) } else { 0 };
        let mut retries = max_retries;
        loop {
            if let Some(gate) = &mut gate {
                gate.wait(self.min_interval, Duration::from_secs(120))
                    .await?;
            }
            let retry = if retries > 0 {
                request.try_clone()
            } else {
                None
            };
            let result = request.send().await.map_err(reqwest::Error::without_url);
            let mut backoff = Duration::from_millis(400);
            let transient = match &result {
                Ok(response) => {
                    let status = response.status();
                    let delay = retry_after(response.headers(), SystemTime::now());
                    if status == StatusCode::TOO_MANY_REQUESTS
                        || (status == StatusCode::SERVICE_UNAVAILABLE && delay.is_some())
                    {
                        if let Some(gate) = &mut gate {
                            gate.back_off(delay, self.cooldown_base);
                            if retry.is_none() {
                                return Err(gate.deferred().into());
                            }
                        }
                        backoff = delay.unwrap_or(backoff);
                        true
                    } else if status.is_server_error() {
                        true
                    } else {
                        if let Some(gate) = &mut gate {
                            gate.recovered();
                        }
                        false
                    }
                }
                Err(error) => error.is_timeout() || error.is_connect(),
            };
            let Some(next) = retry.filter(|_| transient) else {
                return Ok(result?);
            };
            if gate.is_none() && backoff > Duration::from_secs(30) {
                return Ok(result?);
            }
            let exponential = Duration::from_millis(400) * (1 << (max_retries - retries));
            let wait = if platform {
                exponential
            } else {
                exponential.max(backoff)
            };
            tokio::time::sleep(wait).await;
            retries -= 1;
            request = next;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_after_seconds_and_http_date() {
        let mut headers = HeaderMap::new();
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(784111770);
        headers.insert(RETRY_AFTER, "3600".parse().unwrap());
        assert_eq!(retry_after(&headers, now), Some(Duration::from_secs(3600)));
        headers.insert(
            RETRY_AFTER,
            "Sun, 06 Nov 1994 08:49:37 GMT".parse().unwrap(),
        );
        assert_eq!(retry_after(&headers, now), Some(Duration::from_secs(7)));
    }
}
