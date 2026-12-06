//! Discussion tasks: find/create topic, post an AI reply.

use anyhow::{Context, Result, anyhow};
use serde_json::json;

use crate::http::{BBS_HOST, Http};

async fn call(
    http: &Http,
    path: &str,
    body: serde_json::Value,
    jwt: &str,
) -> Result<serde_json::Value> {
    let resp = http
        .post_bbs(&format!("{BBS_HOST}/api/bbs/{path}"), &body, jwt)
        .await
        .with_context(|| format!("bbs {path} 失败"))?;
    if resp
        .get("code")
        .and_then(|v| v.as_i64())
        .map(|c| c != 0 && c != 1 && c != 200 && c != 10001 && c != 10002)
        .unwrap_or(false)
    {
        return Err(anyhow!(
            "bbs {path} code={:?} {}",
            resp.get("code"),
            resp.get("message")
                .or_else(|| resp.get("msg"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
        ));
    }
    Ok(resp)
}

pub async fn post_reply(
    http: &Http,
    jwt: &str,
    course_id: &str,
    group_id: &str,
    class_id: &str,
    curricula_id: &str,
    content: &str,
) -> Result<()> {
    let base = json!({
        "courseId": course_id,
        "groupId": group_id,
        "classId": class_id,
        "curriculaId": curricula_id,
        "aiCourseId": curricula_id,
        "type": 2,
    });
    let page = call(
        http,
        "utopic/page",
        json!({"courseId": course_id, "groupId": group_id, "classId": class_id, "curriculaId": curricula_id,
               "aiCourseId": curricula_id, "type": 2, "order": "desc", "pageNum": 1, "pageSize": 1}),
        jwt,
    )
    .await?;
    let topic_id = page
        .pointer("/value/utopics/0/topicId")
        .map(|v| match v {
            serde_json::Value::String(s) => s.clone(),
            other => other.to_string(),
        })
        .unwrap_or_default();

    let topic_id = if topic_id.is_empty() {
        let topic = call(
            http,
            "utopic/add",
            json!({"courseId": course_id, "groupId": group_id, "classId": class_id, "curriculaId": curricula_id,
                   "aiCourseId": curricula_id, "type": 2, "title": "Discussion", "content": content}),
            jwt,
        )
        .await?;
        topic
            .pointer("/value/topicId")
            .map(|v| match v {
                serde_json::Value::String(s) => s.clone(),
                other => other.to_string(),
            })
            .unwrap_or_default()
    } else {
        topic_id
    };

    let mut body = base;
    body["topicId"] = json!(
        topic_id
            .parse::<i64>()
            .map(serde_json::Value::from)
            .unwrap_or(json!(topic_id))
    );
    body["content"] = json!(content);
    body["contentType"] = json!(1);
    call(http, "ureply/add", body, jwt).await?;
    Ok(())
}
