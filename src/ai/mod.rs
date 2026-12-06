//! OpenAI-compatible chat client with provider-aware rate limiting.

use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, bail};
use reqwest::{StatusCode, Url};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::http::{Http, retry_after};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AiConfig {
    pub api_key: String,
    pub base_url: String,
    pub api_key_env: String,
    pub model: String,
    pub fallback_models: Vec<String>,
    pub temperature: f32,
    pub max_tokens: u32,
    pub min_words: u32,
    pub min_interval_ms: Option<u64>,
    pub max_attempts: u32,
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            api_key: String::new(),
            base_url: "https://openrouter.ai/api/v1".into(),
            api_key_env: String::new(),
            model: "openrouter/free".into(),
            fallback_models: Vec::new(),
            temperature: 0.7,
            max_tokens: 500,
            min_words: 0,
            min_interval_ms: None,
            max_attempts: 4,
        }
    }
}

impl AiConfig {
    /// Returns true if an AI completion endpoint and required API key are configured.
    pub fn is_configured(&self) -> bool {
        let Ok(endpoint) = Url::parse(&format!(
            "{}/chat/completions",
            self.base_url.trim_end_matches('/')
        )) else {
            return false;
        };
        if !matches!(endpoint.scheme(), "http" | "https") {
            return false;
        }
        let openrouter = endpoint.host_str() == Some("openrouter.ai");
        if openrouter {
            resolve_key(self, true).is_some()
        } else {
            if self.model.trim().is_empty() {
                return false;
            }
            let is_local = matches!(endpoint.host_str(), Some("localhost" | "127.0.0.1" | "::1"));
            is_local || resolve_key(self, false).is_some()
        }
    }
}

pub async fn complete(http: &Http, cfg: &AiConfig, system: &str, user: &str) -> Result<String> {
    let endpoint = Url::parse(&format!(
        "{}/chat/completions",
        cfg.base_url.trim_end_matches('/')
    ))
    .context("AI 接口地址不合法")?;
    if !matches!(endpoint.scheme(), "http" | "https")
        || !endpoint.username().is_empty()
        || endpoint.password().is_some()
        || endpoint.query().is_some()
        || endpoint.fragment().is_some()
    {
        bail!("AI 接口地址必须是无凭据、查询参数或片段的 HTTP(S) API 根地址");
    }
    let openrouter = endpoint.host_str() == Some("openrouter.ai");
    if openrouter && endpoint.scheme() != "https" {
        bail!("OpenRouter 必须使用 HTTPS");
    }
    let key = resolve_key(cfg, openrouter);
    let primary = match (cfg.model.trim(), openrouter) {
        ("", true) => "openrouter/free",
        ("", false) => bail!("自定义 AI 接口需要配置 [ai] model"),
        (model, _) => model,
    };
    let mut models = cfg.fallback_models.iter().map(String::as_str);
    let mut model = primary;
    let mut gate = http.ai_gate(&endpoint).await;
    let min_interval =
        Duration::from_millis(
            cfg.min_interval_ms
                .unwrap_or(if openrouter { 2500 } else { 0 }),
        );
    let max_attempts = cfg.max_attempts.clamp(1, 8);

    for attempt in 1..=max_attempts {
        gate.wait(min_interval, Duration::from_secs(30)).await?;
        let body = json!({
            "model": model,
            "temperature": cfg.temperature,
            "max_tokens": cfg.max_tokens,
            "messages": [
                {"role": "system", "content": system},
                {"role": "user", "content": user}
            ]
        });
        let response = http
            .post_completion(&endpoint, &body, key.as_deref())
            .await?;
        let status = response.status();
        let mut delay = retry_after(response.headers(), SystemTime::now());
        if openrouter && status == StatusCode::TOO_MANY_REQUESTS {
            let reset = response
                .headers()
                .get("x-ratelimit-reset")
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.parse::<u64>().ok())
                .and_then(|ms| SystemTime::UNIX_EPOCH.checked_add(Duration::from_millis(ms)))
                .and_then(|ts| ts.duration_since(SystemTime::now()).ok());
            delay = delay.max(reset);
        }
        if status == StatusCode::TOO_MANY_REQUESTS
            || (status == StatusCode::SERVICE_UNAVAILABLE && delay.is_some())
        {
            gate.back_off(delay, Duration::from_secs(2));
            if attempt == max_attempts {
                return Err(gate.deferred().into());
            }
            continue;
        }
        gate.recovered();
        if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
            bail!("AI 接口认证或权限错误（HTTP {status}）");
        }
        if status == StatusCode::NOT_FOUND {
            let error = response.json::<Value>().await.unwrap_or(Value::Null);
            if error.pointer("/error/code").and_then(Value::as_str) == Some("model_not_found") {
                if attempt < max_attempts {
                    if let Some(next) = models.next() {
                        model = next;
                        continue;
                    }
                }
                bail!("AI 接口找不到模型 {model}");
            }
            bail!("AI 接口地址或模型不存在（HTTP {status}）");
        }
        if !status.is_success() {
            bail!("AI 请求失败（HTTP {status}）；未重发");
        }
        let value: Value = response
            .json()
            .await
            .map_err(|_| anyhow::anyhow!("AI 接口未返回有效 JSON"))?;
        let text = value
            .pointer("/choices/0/message/content")
            .and_then(Value::as_str)
            .or_else(|| {
                value
                    .pointer("/choices/0/message/reasoning_content")
                    .and_then(Value::as_str)
            })
            .or_else(|| {
                value
                    .pointer("/choices/0/message/reasoning")
                    .and_then(Value::as_str)
            })
            .or_else(|| value.pointer("/choices/0/text").and_then(Value::as_str))
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .with_context(|| {
                format!(
                    "AI 接口未返回文本: {}",
                    value.to_string().chars().take(300).collect::<String>()
                )
            })?;
        if words(text) < cfg.min_words as usize {
            bail!("AI 返回文本过短");
        }
        return Ok(text.to_owned());
    }
    unreachable!("请求次数至少为 1，最后一次请求不会重试")
}

pub fn words(s: &str) -> usize {
    s.split_whitespace()
        .filter(|w| w.chars().any(|c| c.is_alphanumeric()))
        .count()
}

pub fn discussion_prompt(topic: &str) -> String {
    format!(
        "U校园课程讨论题，用英语写一条论坛评论。要求：口语化、40-120 词、\n\
         给出 1-2 个具体可行的例子、回应题干全部小问、不写标题、不用 Markdown、\n\
         不要开场套话。直接输出评论正文。\n\n题目：{topic}"
    )
}

fn resolve_key(cfg: &AiConfig, openrouter: bool) -> Option<String> {
    let env = match (cfg.api_key_env.trim(), openrouter) {
        ("", true) => Some("OPENROUTER_API_KEY"),
        ("", false) => None,
        (env, _) => Some(env),
    };
    env.and_then(|name| std::env::var(name).ok())
        .filter(|key| !key.trim().is_empty())
        .map(|key| key.trim().to_string())
        .or_else(|| {
            let key = cfg.api_key.trim();
            (!key.is_empty()).then(|| key.to_string())
        })
        .or_else(|| {
            if !openrouter {
                return None;
            }
            std::fs::read_to_string("run/openrouter.key")
                .ok()
                .filter(|key| !key.trim().is_empty())
                .map(|key| key.trim().to_string())
        })
}
