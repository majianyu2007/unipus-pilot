//! Login, session restore, user info.

use anyhow::{Context, Result, anyhow};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::api;
use crate::http::Http;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Credentials {
    pub username: String,
    pub password: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Session {
    pub open_id: String,
    pub app_user_id: String,
    pub sso_id: String,
    pub name: String,
    pub school: String,
    pub jwt: String,
}

impl Session {
    pub fn ready(&self) -> bool {
        !self.open_id.is_empty()
    }
}

fn decode_jwt_payload(jwt: &str) -> Option<serde_json::Value> {
    let payload = jwt.split('.').nth(1)?;
    let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload)
        .ok()?;
    serde_json::from_slice(&raw).ok()
}

/// Recover the session from cookies already present in the jar.
pub async fn restore(http: &Http) -> Result<Option<Session>> {
    if let Some(jwt) = http.jwt_from_jar() {
        http.set_auth(jwt.clone()).await;
        if let Some(p) = decode_jwt_payload(&jwt) {
            if let Some(open_id) = p
                .get("openId")
                .or_else(|| p.get("open_id"))
                .and_then(|v| v.as_str())
            {
                http.set_open_id(open_id).await;
            }
        }
    }
    let info = match http.get_json(&api::user_info(http)).await {
        Ok(v) => v,
        Err(_) => return Ok(None),
    };
    let Some(user) = info
        .pointer("/value/userInfo")
        .filter(|value| value.is_object())
    else {
        return Ok(None);
    };
    let open_id = http.open_id().await;
    if open_id.is_empty() {
        return Ok(None);
    }
    let session = Session {
        open_id: open_id.clone(),
        app_user_id: user
            .get("appUserId")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        sso_id: user
            .get("ssoId")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .into(),
        name: user
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .into(),
        school: user
            .get("schName")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .into(),
        jwt: http.jwt_from_jar().unwrap_or_default(),
    };
    http.set_open_id(session.open_id.clone()).await;
    http.set_auth(session.jwt.clone()).await;
    Ok(Some(session))
}

pub async fn login(http: &Http, cred: &Credentials) -> Result<Session> {
    let body = json!({
        "username": cred.username,
        "password": cred.password,
        "remember": true,
        "agreement": true,
        "service": "https://uai.unipus.cn/home",
    });
    let resp = http
        .post_json(&api::sso_login(http), &body)
        .await
        .context("SSO 登录请求失败")?;
    let code = resp.get("code").and_then(|v| v.as_str()).unwrap_or("");
    if code != "0" {
        return Err(anyhow!(
            "登录失败: {}",
            resp.get("msg")
                .and_then(|v| v.as_str())
                .unwrap_or("未知错误")
        ));
    }
    let rs = resp.get("rs").cloned().unwrap_or_default();
    let jwt = rs
        .get("jwt")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let open_id = rs
        .get("openid")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .or_else(|| {
            decode_jwt_payload(&jwt).and_then(|p| {
                p.get("open_id")
                    .or_else(|| p.get("openid"))
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
            })
        })
        .unwrap_or_default();
    if open_id.is_empty() {
        return Err(anyhow!("登录响应缺少 openId"));
    }
    http.set_open_id(open_id.clone()).await;
    http.set_auth(jwt.clone()).await;

    let info = http
        .get_json(&api::user_info(http))
        .await
        .context("读取用户信息失败")?;
    let user = info
        .pointer("/value/userInfo")
        .filter(|value| value.is_object())
        .context("登录后未取得用户信息")?;
    http.save_cookies()?;
    Ok(Session {
        open_id: open_id.clone(),
        app_user_id: user
            .get("appUserId")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .into(),
        sso_id: user
            .get("ssoId")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .into(),
        name: user
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .into(),
        school: user
            .get("schName")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .into(),
        jwt,
    })
}
