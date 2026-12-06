//! Study-time accumulation and readback.

use anyhow::{Context, Result, anyhow};
use hmac::{Hmac, Mac};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::Sha256;

use crate::api;
use crate::app::App;
use crate::engine::EngineError;

const DURATION_SECRET: &str = "y2WyF1*HP*5oEw@Pe37rqeeT7Ns3z1rqtwI!u9NsDncHHssJcAQ4WAjSXANDX4B5";

pub fn sign(delta: u64) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(DURATION_SECRET.as_bytes()).expect("hmac key");
    mac.update(delta.to_string().as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

async fn state_version(http: &crate::http::Http, course_id: &str, task_id: &str) -> Result<String> {
    let url = format!(
        "{}/api/mobile/user_module/{course_id}/{task_id}/",
        http.hosts().content
    );
    let v = http.get_json(&url).await.context("读取任务状态失败")?;
    v.pointer("/data/state/version")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| anyhow!("任务状态缺少 version"))
}

#[derive(Debug, Clone, Serialize)]
pub struct Total {
    pub course: String,
    pub total_duration: u32,
    pub finish_progress: f64,
    pub score: f64,
    pub units: Vec<UnitTime>,
}

#[derive(Debug, Clone, Serialize)]
pub struct UnitTime {
    pub id: String,
    pub name: String,
    pub duration: u32,
}

impl Total {
    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or_default()
    }
}

async fn curricula_id(app: &App, course_id: &str) -> Result<String> {
    let courses = crate::catalog::list_courses(&app.http).await?;
    courses
        .iter()
        .find(|c| c.resources.iter().any(|r| r.instance_id == course_id))
        .and_then(|c| {
            c.resources
                .iter()
                .find(|r| r.instance_id == course_id)
                .map(|r| r.id.to_string())
        })
        .ok_or_else(|| anyhow!("课程不存在"))
}

pub async fn read(app: &App, course_id: &str) -> Result<Total> {
    let id = curricula_id(app, course_id).await?;
    let sso = app.sso_id().await;
    let app_user = app.app_user_id().await;
    let url = format!(
        "{}?id={}&appUserId={}&ssoId={}",
        api::overview(&app.http),
        id,
        enc(&app_user),
        enc(&sso)
    );
    let value = app
        .http
        .get_json(&url)
        .await
        .context("读取学习时长失败")?
        .get("value")
        .cloned()
        .unwrap_or_default();
    let units = value
        .get("unitList")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|u| {
                    Some(UnitTime {
                        id: u.get("nodeId")?.as_str()?.to_string(),
                        name: u.get("name")?.as_str()?.to_string(),
                        duration: u.get("duration").and_then(Value::as_u64).unwrap_or(0) as u32,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(Total {
        course: course_id.into(),
        total_duration: value
            .pointer("/totalDetail/duration")
            .and_then(Value::as_u64)
            .unwrap_or(0) as u32,
        finish_progress: value
            .pointer("/totalDetail/finishProgress")
            .and_then(Value::as_f64)
            .unwrap_or(0.0),
        score: value
            .pointer("/totalDetail/score")
            .and_then(Value::as_f64)
            .unwrap_or(0.0),
        units,
    })
}

pub async fn add(app: &App, course_id: &str, task_id: &str, seconds: u64) -> Result<Value> {
    let before = read(app, course_id).await?.total_duration;
    let version = state_version(&app.http, course_id, task_id).await?;
    let body = json!({
        "delta": seconds,
        "version": version,
        "deltaConsistency": sign(seconds),
    });
    let url = api::duration(&app.http, course_id, task_id);
    app.http
        .post_json(&url, &body)
        .await
        .context("上报学习时长失败")?;
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    let after = read(app, course_id).await?.total_duration;
    Ok(json!({
        "seconds": seconds,
        "before": before,
        "after": after,
        "applied": after.saturating_sub(before),
        "note": if after > before { Value::Null } else { json!("平台总时长可能延迟聚合，可用 get_study_time 复查") },
    }))
}

pub fn ai_required(code: &str) -> EngineError {
    EngineError::new(code, "需要 AI 但未配置")
}

fn enc(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signature_matches_known_hmac() {
        assert_eq!(
            sign(11),
            "5b66560ba3071081e93e546601468500c87c880388512e2aa056d7e6640c2df7"
        );
        assert_ne!(sign(11), sign(12));
    }
}

pub async fn report(app: &App, course_id: &str, task_id: &str, seconds: u64) -> Result<()> {
    let version = state_version(&app.http, course_id, task_id).await?;
    let body = json!({
        "delta": seconds,
        "version": version,
        "deltaConsistency": sign(seconds),
    });
    app.http
        .post_json(&api::duration(&app.http, course_id, task_id), &body)
        .await
        .map(|_| ())
}
