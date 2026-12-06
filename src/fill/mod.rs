//! Submission payload construction and validation.

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::model::TaskKind;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Prepared {
    pub task_id: String,
    pub course_id: String,
    pub open_id: String,
    pub submit_type: u8,
    pub questions: Vec<Value>,
    pub blanks: usize,
    pub needs: usize,
    pub body: Value,
}

impl Prepared {
    pub fn body(&self) -> Value {
        self.body.clone()
    }

    pub fn complete(&self) -> bool {
        self.blanks >= self.needs
    }
}

fn repeat<T: Clone>(v: T, n: usize) -> Vec<T> {
    std::iter::repeat_n(v, n).collect()
}

fn submit_info(group: &str, total_blanks: usize) -> Value {
    let now = chrono::Utc::now();
    let now_ms = now.timestamp_millis();
    let now_s = now.timestamp();
    json!({
        "group_id": group,
        "strategyId": 0,
        "record_grade": {"scorePct": 1.0, "ts": now_ms},
        "state": {
            "expired": false,
            "lastSubmit": now_s,
            "not_start": false,
            "real_score_pct": "1.0",
            "score": repeat(1, total_blanks),
            "score_avg": "100",
            "score_pct": "1.0",
            "state": 0
        },
        "strategy": {
            "endTime": now_s + 30 * 24 * 3600,
            "record_every_submit": false,
            "record_max_submit": false,
            "required": true,
            "startTime": now_s,
            "task_mini_score_pct": 0
        },
        "version": now_s.to_string(),
        "pass": true
    })
}

fn course_answer(group: &str, qid: &str, blanks: usize, info: &Value) -> Value {
    json!({
        "isStudy": false,
        "groupId": group,
        "quesId": qid,
        "isRight": repeat(true, blanks),
        "isDone": repeat(true, blanks),
        "subPct": repeat(1, blanks),
        "counted": repeat(true, blanks),
        "isObjective": repeat(true, blanks),
        "firstSubmit": false,
        "submitInfo": info
    })
}

fn child(values: &[String]) -> Value {
    json!({"value": values, "isDone": true, "isRight": true, "replyCategory": "objective"})
}

fn question(
    group: &str,
    qid: &str,
    children: Vec<Value>,
    record_url: Option<&str>,
    course_answer_map: &Value,
    info: &Value,
) -> Value {
    let answer = json!({
        "value": [],
        "children": children,
        "progress": {},
        "record": {"url": record_url.unwrap_or("")}
    });
    let mut course = course_answer(group, qid, children.len(), info);
    if let Some(items) = course.get_mut("isObjective").and_then(|v| v.as_array_mut()) {
        for (i, child) in children.iter().enumerate() {
            let objective =
                child.get("replyCategory").and_then(|v| v.as_str()) == Some("objective");
            if let Some(slot) = items.get_mut(i) {
                *slot = json!(objective);
            }
        }
    }
    json!({
        "courseAnswer": course,
        "courseAnswerMap": course_answer_map,
        "instanceId": qid,
        "answer": serde_json::to_string(&answer).unwrap_or_default(),
        "context": "{\"state\":\"submitted\"}",
        "contextVersion": 1,
        "answerVersion": 0
    })
}

pub fn prepare(
    kind: TaskKind,
    task_id: &str,
    course_id: &str,
    open_id: &str,
    answers: &crate::answer::TaskAnswers,
) -> Result<Prepared> {
    let has_record = answers.questions.iter().any(|q| {
        q.content
            .get("children")
            .and_then(|v| v.as_array())
            .is_some_and(|cs| {
                cs.iter()
                    .any(|c| c.get("replyType").and_then(|v| v.as_str()) == Some("record"))
            })
    });
    let mut prepared = Prepared {
        task_id: task_id.into(),
        course_id: course_id.into(),
        open_id: open_id.into(),
        submit_type: if kind.needs_media() || has_record {
            2
        } else {
            1
        },
        questions: Vec::new(),
        blanks: 0,
        needs: answers.questions.len().max(answers.answers.len()),
        body: Value::Null,
    };

    if kind == TaskKind::Preset || (kind == TaskKind::ExitTicket && answers.total_blanks == 0) {
        prepared.submit_type = 2;
        prepared.body = json!({
            "quesDatas": [], "groupId": task_id, "isCompleted": [], "thirdPartyJudges": "[]",
            "submitType": 2, "hideLoading": true, "associationGroupId": "",
            "courseId": course_id, "openId": open_id, "version": "default"
        });
        return Ok(prepared);
    }

    if kind == TaskKind::MultiChoice {
        let mut qs = Vec::new();
        let mut judges = Vec::new();
        for (i, (q, a)) in answers
            .questions
            .iter()
            .zip(answers.answers.iter())
            .enumerate()
        {
            if q.instance_id.is_empty() {
                bail!("第 {} 题缺少 instanceId", i + 1);
            }
            let values: Vec<String> = a.answers.iter().flatten().cloned().collect();
            if values.is_empty() {
                continue;
            }
            let answer = json!({"value": [], "children": [{"value": values, "isDone": true}], "progress": {}, "record": {"url": ""}});
            qs.push(json!({"instanceId": q.instance_id, "answer": serde_json::to_string(&answer).unwrap_or_default(), "context": "{\"state\":\"submitted\"}", "contextVersion": 1, "answerVersion": 3}));
            judges.push(json!({"value": values.join(","), "question_type": "basic", "reply_type": "multichoice", "versions": {"course": 0, "group": 1, "template": 1, "answer": 3, "content": 0}, "payloads": []}));
            prepared.blanks += 1;
        }
        prepared.needs = prepared.blanks.max(1);
        prepared.body = json!({
            "quesDatas": qs, "groupId": task_id, "isCompleted": repeat(true, qs.len()),
            "thirdPartyJudges": serde_json::to_string(&judges).unwrap_or_else(|_| "[]".into()),
            "submitType": 1, "hideLoading": false, "associationGroupId": "",
            "courseId": course_id, "openId": open_id, "version": "default"
        });
        validate(kind, answers, &mut prepared)?;
        return Ok(prepared);
    }

    let mut pairs: Vec<(String, Vec<Value>)> = Vec::new();
    for (i, (q, a)) in answers
        .questions
        .iter()
        .zip(answers.answers.iter())
        .enumerate()
    {
        if q.instance_id.is_empty() {
            bail!("第 {} 题缺少 instanceId", i + 1);
        }
        let mut children: Vec<Value> = match kind {
            TaskKind::SingleChoice
            | TaskKind::BasicScoopContent
            | TaskKind::BasicScoopContentDropdown
            | TaskKind::FillblankScoopDropdown
            | TaskKind::ExitTicket
            | TaskKind::MaterialBankedCloze => {
                a.answers.iter().map(|alts| child(&alts[..1])).collect()
            }
            TaskKind::MultiChoice => Vec::new(),
            TaskKind::TextMatch => a
                .answers
                .iter()
                .filter_map(|alts| alts.first())
                .map(|v| child(&[v.clone()]))
                .collect(),
            TaskKind::Evaluation => bail!("自评题由用户在课程页面填写"),
            TaskKind::Sequence => a
                .answers
                .iter()
                .filter_map(|alts| alts.first())
                .map(|v| child(&[v.clone()]))
                .collect(),
            TaskKind::ReviseMistake => a
                .records
                .iter()
                .sorted_by_key(|r| r.index)
                .map(|r| child(&[r.value.get(1).cloned().unwrap_or_default()]))
                .collect(),
            TaskKind::ShortAnswer | TaskKind::Translation | TaskKind::Writing => {
                let t = a
                    .analysis
                    .clone()
                    .filter(|t| !t.trim().is_empty())
                    .or_else(|| {
                        let joined = a
                            .answers
                            .iter()
                            .flatten()
                            .cloned()
                            .collect::<Vec<_>>()
                            .join(" ");
                        (!joined.trim().is_empty()).then_some(joined)
                    })
                    .unwrap_or_default();
                let parts: Vec<String> = t
                    .split("</p>")
                    .map(|p| strip_tags_fill(p))
                    .filter(|p| !p.trim().is_empty())
                    .collect();
                let n = q
                    .content
                    .get("children")
                    .and_then(|v| v.as_array())
                    .map(|c| c.len())
                    .unwrap_or(1)
                    .max(1);
                (0..n)
                    .map(|i| {
                        child(&[parts
                            .get(i)
                            .cloned()
                            .or_else(|| parts.first().cloned())
                            .unwrap_or_default()])
                    })
                    .collect()
            }
            TaskKind::OralSentence | TaskKind::OralPersonalState | TaskKind::VideoDub => {
                let n = a
                    .answers
                    .len()
                    .max(
                        q.content
                            .get("children")
                            .and_then(|v| v.as_array())
                            .map(|c| c.len())
                            .unwrap_or(1),
                    )
                    .max(1);
                (0..n)
                    .map(|_| json!({"value": [], "isDone": true, "replyCategory": "record", "record": {"url": ""}}))
                    .collect()
            }
            TaskKind::MultiFileUpload => {
                let n = q
                    .content
                    .get("children")
                    .and_then(|v| v.as_array())
                    .map(|c| c.len())
                    .unwrap_or(1)
                    .max(1);
                (0..n)
                    .map(|_| json!({"value": [], "isDone": true, "replyCategory": "file", "record": {"url": ""}}))
                    .collect()
            }
            TaskKind::Discussion | TaskKind::Unknown => continue,
            TaskKind::Preset => unreachable!(),
        };
        let expected = q
            .content
            .get("children")
            .and_then(|v| v.as_array())
            .map(Vec::len)
            .unwrap_or(children.len());
        while children.len() < expected {
            let reply = q
                .content
                .get("children")
                .and_then(|v| v.get(children.len()))
                .and_then(|c| c.get("replyType"))
                .and_then(|v| v.as_str())
                .unwrap_or("fillblank");
            children.push(if reply == "record" {
                let qt = q
                    .content
                    .get("type")
                    .and_then(|v| v.as_str())
                    .unwrap_or("basic-oral");
                json!({"value": [], "isDone": true, "replyCategory": "record", "question_type": qt, "reply_type": if qt == "basic-oral" { "record" } else { qt }, "record": {"url": ""}})
            } else if reply == "file" {
                json!({"value": [], "isDone": true, "replyCategory": "file", "record": {"url": ""}})
            } else {
                json!({"value": [], "isDone": true, "replyCategory": "objective"})
            });
        }
        prepared.blanks += children.len();
        pairs.push((q.instance_id.clone(), children));
    }
    if prepared.blanks == 0 && !pairs.is_empty() {
        prepared.blanks = 1;
    }

    let total_blanks = prepared.blanks;
    let info = submit_info(task_id, total_blanks);

    let mut map = serde_json::Map::new();
    for (qid, children) in &pairs {
        map.insert(
            qid.clone(),
            course_answer(task_id, qid, children.len(), &info),
        );
    }
    let map = Value::Object(map);

    let mut judges = Vec::new();
    for (_, children) in &pairs {
        for c in children {
            let v = c
                .get("value")
                .and_then(|v| v.as_array())
                .and_then(|v| v.first())
                .cloned()
                .unwrap_or_default();
            let reply = c
                .get("replyCategory")
                .and_then(|v| v.as_str())
                .unwrap_or("objective");
            judges.push(json!({
                "value": v,
                "question_type": map_question(kind),
                "reply_type": if kind == TaskKind::MaterialBankedCloze { "bankedcloze" } else { reply },
                "versions": {"course": 0, "group": 1, "template": 1, "answer": 3, "content": 0},
                "payloads": []
            }));
        }
    }

    for (qid, children) in pairs {
        prepared
            .questions
            .push(question(task_id, &qid, children, None, &map, &info));
    }

    prepared.body = json!({
        "quesDatas": prepared.questions,
        "groupId": task_id,
        "isCompleted": repeat(true, prepared.blanks),
        "thirdPartyJudges": serde_json::to_string(&judges).unwrap_or_else(|_| "[]".into()),
        "submitType": if kind == TaskKind::MultiFileUpload { 2 } else { 1 },
        "hideLoading": false,
        "associationGroupId": "",
        "courseId": course_id,
        "openId": open_id,
        "version": "default"
    });

    validate(kind, answers, &mut prepared)?;
    Ok(prepared)
}

fn strip_tags_fill(s: &str) -> String {
    let mut out = String::new();
    let mut tag = false;
    for c in s.chars() {
        match c {
            '<' => tag = true,
            '>' => tag = false,
            _ if !tag => out.push(c),
            _ => {}
        }
    }
    out.trim().to_string()
}

fn map_question(kind: TaskKind) -> &'static str {
    match kind {
        TaskKind::MaterialBankedCloze => "material-banked-cloze",
        TaskKind::SingleChoice => "single-choice",
        TaskKind::MultiChoice => "multichoice",
        TaskKind::Sequence => "sequence",
        TaskKind::ShortAnswer => "short_answer",
        _ => "basic",
    }
}

pub fn validate(
    kind: TaskKind,
    answers: &crate::answer::TaskAnswers,
    prepared: &mut Prepared,
) -> Result<()> {
    if !kind.needs_media()
        && kind != TaskKind::MultiChoice
        && prepared.questions.len() != prepared.needs
    {
        bail!(
            "提交题数不一致: 构造 {} / 期望 {}",
            prepared.questions.len(),
            prepared.needs
        );
    }
    match kind {
        TaskKind::Preset => {}
        TaskKind::SingleChoice
        | TaskKind::BasicScoopContent
        | TaskKind::BasicScoopContentDropdown
        | TaskKind::FillblankScoopDropdown
        | TaskKind::ExitTicket
        | TaskKind::MultiChoice
        | TaskKind::Sequence
        | TaskKind::MaterialBankedCloze => {
            if answers.total_blanks == 0 {
                bail!("答案为空");
            }
            if prepared.blanks < answers.total_blanks {
                bail!(
                    "答案条数少于题面空位 {} < {}",
                    prepared.blanks,
                    answers.total_blanks
                );
            }
        }
        TaskKind::ShortAnswer | TaskKind::Translation | TaskKind::Writing => {
            let empty = answers.answers.iter().all(|a| {
                a.analysis.as_deref().unwrap_or("").trim().is_empty()
                    && a.answers.iter().all(|v| v.is_empty())
            });
            if empty {
                bail!("缺少作答文本");
            }
        }
        TaskKind::ReviseMistake => {
            if prepared.blanks == 0 {
                bail!("缺少改错记录");
            }
        }
        TaskKind::OralSentence | TaskKind::OralPersonalState | TaskKind::VideoDub => {
            if answers.questions.is_empty() {
                bail!("缺少口语题面");
            }
        }
        TaskKind::TextMatch => {}
        TaskKind::Evaluation => bail!("自评题由用户在课程页面填写"),
        TaskKind::MultiFileUpload => {}
        TaskKind::Discussion | TaskKind::Unknown => bail!("该题型不走 submit"),
    }
    Ok(())
}

pub fn attach_record(prepared: &mut Prepared, instance_id: &str, url: &str) {
    attach_record_at(prepared, instance_id, 0, url, "");
}

pub fn attach_record_at(
    prepared: &mut Prepared,
    instance_id: &str,
    index: usize,
    url: &str,
    text: &str,
) {
    if prepared.questions.is_empty() {
        return;
    }
    let exact = prepared
        .questions
        .iter()
        .position(|q| q.get("instanceId").and_then(|v| v.as_str()) == Some(instance_id));
    let target = exact.unwrap_or(index.min(prepared.questions.len() - 1));
    for (qi, q) in prepared.questions.iter_mut().enumerate() {
        if qi == target {
            let raw = q.get("answer").and_then(|v| v.as_str()).unwrap_or("{}");
            if let Ok(mut answer) = serde_json::from_str::<Value>(raw) {
                if let Some(ch) = answer
                    .get_mut("children")
                    .and_then(|v| v.as_array_mut())
                    .and_then(|a| a.get_mut(index))
                {
                    let words: Vec<Value> = text
                        .split_whitespace()
                        .map(|w| json!({"score": 100, "char": w}))
                        .collect();
                    let payload = json!({
                        "url": url,
                        "specific_scores": {"total": 100, "accuracy": 100, "integrity": 100, "fluency": 100, "relevance": 100},
                        "recordDetail": {
                            "score": 100, "smooth": 100, "completed": 100, "correctness": 100, "relevance": 100,
                            "audioUrl": url, "details": words, "detailsWords": [], "comment": "", "asrDetail": ""
                        },
                        "list": [], "type": 1, "text": text, "score": 100
                    });
                    ch["record"] = payload.clone();
                    ch["payload"] = payload;
                } else {
                    answer["record"]["url"] = json!(url);
                }
                q["answer"] = json!(serde_json::to_string(&answer).unwrap_or_default());
            }
        }
    }
    refresh_judges(prepared);
    if let Some(qs) = prepared
        .body
        .get_mut("quesDatas")
        .and_then(|v| v.as_array_mut())
    {
        *qs = prepared.questions.clone();
    }
}

fn refresh_judges(prepared: &mut Prepared) {
    let versions = json!({"course": 0, "group": 1, "template": 1, "answer": 3, "content": 0});
    let mut judges = Vec::new();
    for q in &prepared.questions {
        let raw = q.get("answer").and_then(|v| v.as_str()).unwrap_or("{}");
        let Ok(answer) = serde_json::from_str::<Value>(raw) else {
            continue;
        };
        let Some(children) = answer.get("children").and_then(|v| v.as_array()) else {
            continue;
        };
        for child in children {
            if child.get("replyCategory").and_then(|v| v.as_str()) == Some("record") {
                let payload = child.get("payload").cloned().unwrap_or(Value::Null);
                judges.push(json!({
                    "value": "",
                    "question_type": child.get("question_type").and_then(|v| v.as_str()).unwrap_or("basic-oral"),
                    "reply_type": child.get("reply_type").and_then(|v| v.as_str()).unwrap_or("record"),
                    "specific_scores": payload.get("specific_scores").cloned().unwrap_or(Value::Null),
                    "versions": versions,
                    "payloads": if payload.is_null() { vec![] } else { vec![payload] }
                }));
            } else {
                let value = child
                    .get("value")
                    .and_then(|v| v.as_array())
                    .and_then(|v| v.first())
                    .cloned()
                    .unwrap_or_default();
                judges.push(json!({
                    "value": value,
                    "question_type": "basic",
                    "reply_type": "objective",
                    "versions": versions,
                    "payloads": []
                }));
            }
        }
    }
    prepared.body["thirdPartyJudges"] =
        json!(serde_json::to_string(&judges).unwrap_or_else(|_| "[]".into()));
}

use itertools::Itertools;
