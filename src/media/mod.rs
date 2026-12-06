//! Media publishing (qiniu) and voice evaluation.

use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::api;
use crate::http::Http;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaRef {
    pub url: String,
    pub file_key: String,
    pub domain: String,
    pub mime: String,
    pub bytes: usize,
}

pub async fn publish(
    http: &Http,
    course_id: &str,
    open_id: &str,
    filename: &str,
    mime: &str,
    bytes: Vec<u8>,
) -> Result<MediaRef> {
    let kind = if mime.starts_with("audio") {
        "audio"
    } else if mime.starts_with("text") || mime.contains("pdf") || mime.contains("word") {
        "file"
    } else {
        "image"
    };
    let token_url = format!(
        "{}?name={}&filetype={}&isconvert=0&courseid={}&userid={}",
        api::media_token(http),
        urlencode(filename),
        kind,
        urlencode(course_id),
        urlencode(open_id)
    );
    let v = http
        .get_json(&token_url)
        .await
        .context("申请上传令牌失败")?;
    let up_token = v
        .get("upToken")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("缺少 upToken"))?;
    let file_key = v
        .get("fileKey")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("缺少 fileKey"))?;
    let domain = v
        .get("domain")
        .and_then(|v| v.as_str())
        .unwrap_or("http://course.media.unipus.cn/");
    let zone = v.get("zone").and_then(|v| v.as_str()).unwrap_or("");
    let upload_host = match zone {
        "zone1" => "https://up-z1.qiniup.com",
        "zone2" => "https://up-z2.qiniup.com",
        "zoneNa0" => "https://up-na0.qiniup.com",
        "zoneAs0" => "https://up-as0.qiniup.com",
        _ => http.hosts().qiniu.as_str(),
    };

    let up = http
        .post_multipart_bytes(
            upload_host,
            vec![
                ("token".into(), up_token.to_string()),
                ("key".into(), file_key.to_string()),
            ],
            "file",
            filename,
            mime,
            bytes.clone(),
        )
        .await
        .context("qiniu 上传失败")?;
    let _ = up;

    // The qiniu callback already publishes the object under course.media; this
    // endpoint is best-effort (it can 500 while still being usable).
    let _ = http
        .post_json(
            &api::media_fetch(http),
            &json!({
                "fileKey": file_key,
                "domain": domain,
                "zone": zone,
                "code": "200",
                "msg": "成功",
            }),
        )
        .await;

    Ok(MediaRef {
        url: format!("{}{}", domain.trim_end_matches('/'), format!("/{file_key}")),
        file_key: file_key.into(),
        domain: domain.into(),
        mime: mime.into(),
        bytes: bytes.len(),
    })
}

pub async fn report_evaluation(
    http: &Http,
    course_id: &str,
    unit_id: &str,
    details: &[serde_json::Value],
) -> Result<()> {
    let details: Vec<String> = details.iter().map(|d| d.to_string()).collect();
    let r = http
        .post_json(
            &api::voice_evaluation(http),
            &json!({"block_id": unit_id, "score_details": details, "course_id": course_id}),
        )
        .await?;
    let ok = r
        .get("code")
        .and_then(|v| v.as_i64())
        .is_some_and(|c| c == 0 || c == 1);
    if !ok {
        eprintln!("语音评测上报失败: {r}");
    }
    Ok(())
}

fn urlencode(s: &str) -> String {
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
