//! Fetch content/answer, decrypt, and map to typed questions.

use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api;
use crate::crypto;
use crate::http::Http;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Question {
    pub instance_id: String,
    pub reply_type: String,
    pub content: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviseRecord {
    pub index: u32,
    #[serde(rename = "type")]
    pub action: String,
    pub value: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Answer {
    /// One entry per blank/child; each is a list of alternatives.
    pub answers: Vec<Vec<String>>,
    pub analysis: Option<String>,
    pub records: Vec<ReviseRecord>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TaskAnswers {
    pub questions: Vec<Question>,
    pub answers: Vec<Answer>,
    pub total_blanks: usize,
    pub empty: bool,
}

pub async fn fetch_content(
    http: &Http,
    instance_id: &str,
    task_id: &str,
    unit_id: &str,
) -> Result<(Vec<Question>, String)> {
    let v = http
        .get_json(&api::content(http, instance_id, task_id, unit_id))
        .await
        .context("获取题目内容失败")?;
    let code = v.get("code").and_then(|v| v.as_i64()).unwrap_or(-1);
    if code != 0 {
        return Ok((Vec::new(), String::new()));
    }
    let content = v
        .get("content")
        .or_else(|| v.get("data"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let k = v
        .get("k")
        .and_then(|v| v.as_str())
        .unwrap_or_else(|| v.get("content_k").and_then(|x| x.as_str()).unwrap_or(""));
    if content.is_empty() {
        return Ok((Vec::new(), k.to_string()));
    }
    let plain = crypto::decrypt_string(content, k)?;
    let items: Vec<Value> = serde_json::from_str(&plain).context("题目内容 JSON 非法")?;
    let mut out = Vec::new();
    for item in items {
        let content: Value = item
            .get("content")
            .and_then(|v| v.as_str())
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or(Value::Null);
        let reply_type = content
            .get("replyType")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let instance_id = item
            .get("id")
            .map(|v| v.to_string().trim_matches('"').to_string())
            .or_else(|| {
                item.get("quesId")
                    .map(|v| v.to_string().trim_matches('"').to_string())
            })
            .unwrap_or_default();
        out.push(Question {
            instance_id,
            reply_type,
            content,
        });
    }
    Ok((out, k.to_string()))
}

/// Content for oral tasks comes from `user_module`; fall back to it when the
/// content endpoint returns empty.
pub async fn fetch_user_module(http: &Http, instance_id: &str, task_id: &str) -> Result<Value> {
    let open_id = http.open_id().await;
    let review = http
        .get_json(&format!(
            "{}/api/mobile/user_module/{instance_id}/{task_id}-review-version",
            http.hosts().content
        ))
        .await?;
    let version = review
        .pointer("/data/state/state/$ref")
        .and_then(|v| v.as_str())
        .and_then(|s| s.rsplit('-').next())
        .unwrap_or_default()
        .to_string();
    let version = if version.is_empty() {
        review
            .pointer("/data/commit")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string()
    } else {
        version
    };
    let _ = open_id;
    http.get_json(&api::user_module(http, instance_id, task_id, &version))
        .await
}

pub async fn fetch_answer(
    http: &Http,
    instance_id: &str,
    task_id: &str,
    unit_id: &str,
) -> Result<TaskAnswers> {
    let (mut questions, content_k) = fetch_content(http, instance_id, task_id, unit_id).await?;
    if questions.is_empty() {
        // oral/content-less tasks
        if let Ok(module) = fetch_user_module(http, instance_id, task_id).await {
            let ques = module
                .pointer("/data/state/quesData")
                .and_then(|v| v.as_str())
                .and_then(|s| serde_json::from_str::<Vec<Value>>(s).ok())
                .unwrap_or_default();
            for item in ques {
                questions.push(Question {
                    instance_id: item
                        .get("instanceId")
                        .map(|v| v.to_string().trim_matches('"').to_string())
                        .unwrap_or_default(),
                    reply_type: String::new(),
                    content: Value::Null,
                });
            }
        }
    }

    let v = http
        .get_json(&api::answer(http, instance_id, task_id, unit_id))
        .await
        .context("获取答案失败")?;
    let code = v.get("code").and_then(|v| v.as_i64()).unwrap_or(-1);
    if code != 0 {
        return Err(anyhow!(
            "答案接口 code={code}: {}",
            v.get("message").and_then(|v| v.as_str()).unwrap_or("")
        ));
    }
    let data = v.get("data").and_then(|v| v.as_str()).unwrap_or("");
    if data.is_empty() {
        return Ok(TaskAnswers {
            questions,
            empty: true,
            ..Default::default()
        });
    }
    let k = v
        .get("k")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(&content_k);
    let plain = crypto::decrypt_string(data, k)?;
    let items: Vec<Value> = serde_json::from_str(&plain).context("答案 JSON 非法")?;

    let mut by_id: std::collections::HashMap<String, Answer> = std::collections::HashMap::new();
    let mut total_blanks = 0;
    for item in items {
        let item_id = item
            .get("id")
            .map(|v| v.to_string().trim_matches('"').to_string())
            .unwrap_or_default();
        let mut answer = Answer::default();
        if let Some(raw) = item.get("answer").and_then(|v| v.as_str()) {
            let parsed: Value = serde_json::from_str(raw).unwrap_or(Value::Null);
            if let Some(children) = parsed.get("children").and_then(|v| v.as_array()) {
                for child in children {
                    if let Some(list) = child.get("answers").and_then(|v| v.as_array()) {
                        let alts: Vec<String> = list
                            .iter()
                            .map(|x| x.as_str().unwrap_or_default().to_string())
                            .filter(|s| !s.is_empty())
                            .collect();
                        if !alts.is_empty() {
                            total_blanks += 1;
                            answer.answers.push(alts);
                        }
                    }
                    if let Some(records) = child
                        .pointer("/answersExtra/records")
                        .and_then(|v| v.as_array())
                    {
                        for rec in records {
                            answer.records.push(ReviseRecord {
                                index: rec.get("index").and_then(|v| v.as_u64()).unwrap_or(0)
                                    as u32,
                                action: rec
                                    .get("type")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("change")
                                    .into(),
                                value: rec
                                    .get("value")
                                    .and_then(|v| v.as_array())
                                    .map(|a| {
                                        a.iter()
                                            .map(|x| x.as_str().unwrap_or_default().to_string())
                                            .collect()
                                    })
                                    .unwrap_or_default(),
                            });
                        }
                    }
                }
            }
            if answer.answers.is_empty() {
                if let Some(root) = parsed.get("answers").and_then(|v| v.as_array()) {
                    for ans in root {
                        if let Some(s) = ans.as_str() {
                            answer.answers.push(vec![s.into()]);
                            total_blanks += 1;
                        }
                    }
                }
            }
            if let Some(raw) = item.get("analysis").and_then(|v| v.as_str()) {
                let parsed: Value = serde_json::from_str(raw).unwrap_or(Value::Null);
                let mut text = parsed
                    .get("analysis")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if text.is_empty() {
                    if let Some(children) = parsed.get("children").and_then(|v| v.as_array()) {
                        text = children
                            .iter()
                            .filter_map(|c| c.get("analysis").and_then(|v| v.as_str()))
                            .collect::<Vec<_>>()
                            .join("\n");
                    }
                }
                if !text.trim().is_empty() {
                    answer.analysis = Some(text);
                }
            }
        }
        by_id.insert(item_id, answer);
    }

    let answers: Vec<Answer> = questions
        .iter()
        .map(|q| by_id.remove(&q.instance_id).unwrap_or_default())
        .collect();

    Ok(TaskAnswers {
        questions,
        empty: answers
            .iter()
            .all(|a| a.answers.is_empty() && a.analysis.is_none() && a.records.is_empty()),
        answers,
        total_blanks,
    })
}
