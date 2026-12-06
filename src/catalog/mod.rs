//! Course catalog: list, tree flattening, progress/required.

use std::collections::HashMap;

use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};

use crate::api;
use crate::http::Http;
use crate::model::{ChapterStatus, Course, CourseResource, Engine, Task, TaskKind, engine_of};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Progress {
    pub required: bool,
    pub duration: u32,
    pub start_time: i64,
    pub end_time: i64,
    pub passed: bool,
    pub perm: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PlanOptions {
    pub include_optional: bool,
    pub units: Vec<String>,
    pub task_ids: Vec<String>,
    pub redo_completed: bool,
    pub skip_expired: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Plan {
    pub course: String,
    pub tasks: Vec<Task>,
    pub skipped: Vec<Skip>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Skip {
    pub task_id: String,
    pub name: String,
    pub reason: String,
}

pub async fn list_courses(http: &Http) -> Result<Vec<Course>> {
    let v = http
        .get_json(&api::course_list(http))
        .await
        .context("获取课程列表失败")?;
    let list = v
        .pointer("/value/courseList")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for c in list {
        let id = c.get("id").and_then(|v| v.as_u64()).unwrap_or_default();
        let name = c
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let class_id = c
            .get("classId")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let mut resources = Vec::new();
        for r in c
            .get("courseResourceList")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default()
        {
            let instance_id = r
                .get("instanceId")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if engine_of(&instance_id).0 != Engine::CourseV2 {
                continue;
            }
            if instance_id.is_empty() || !seen.insert(instance_id.clone()) {
                continue;
            }
            let resource_id = r
                .get("resourceId")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let (engine, _) = engine_of(&resource_id);
            resources.push(CourseResource {
                id: r.get("id").and_then(|v| v.as_u64()).unwrap_or_default(),
                name: r
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                instance_id,
                resource_id,
                strategy_id: r
                    .get("strategyId")
                    .and_then(|v| v.as_i64())
                    .unwrap_or_default(),
                required_points: r
                    .get("finishPointNum")
                    .and_then(|v| v.as_u64())
                    .unwrap_or_default() as u32,
                total_points: r
                    .get("totalPointNum")
                    .and_then(|v| v.as_u64())
                    .unwrap_or_default() as u32,
                engine,
            });
        }
        if !resources.is_empty() {
            let curricula_id = resources
                .iter()
                .find(|r| {
                    r.instance_id == format!("course-v2:{id}")
                        || r.instance_id.contains(&id.to_string())
                })
                .map(|r| r.id.to_string())
                .or_else(|| resources.first().map(|r| r.id.to_string()))
                .unwrap_or_default();
            out.push(Course {
                id,
                name,
                class_id,
                curricula_id,
                resources,
            });
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Node {
    pub id: String,
    pub role: String,
    pub name: String,
    pub base: String,
    pub question_num: u32,
    pub tab_type: String,
    pub external_node_id: String,
    pub unit_id: String,
    pub unit_name: String,
    pub duration: u32,
    pub finish_progress: f64,
    pub score: f64,
}

pub async fn fetch_tree(http: &Http, instance_id: &str) -> Result<Vec<Node>> {
    let v = http
        .get_json(&api::course_tree(http, instance_id))
        .await
        .context("获取课程树失败")?;
    let raw = v
        .get("course")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("课程树缺少 course 字段"))?;
    let root: serde_json::Value = serde_json::from_str(raw)?;
    let mut out = Vec::new();
    for unit in root
        .get("units")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default()
    {
        let unit_id = unit
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let unit_name = unit
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        walk(&unit, &unit_id, &unit_name, &mut out);
    }
    Ok(out)
}

fn walk(node: &serde_json::Value, unit_id: &str, unit_name: &str, out: &mut Vec<Node>) {
    if let Some(children) = node.get("children").and_then(|v| v.as_array()) {
        for child in children {
            walk(child, unit_id, unit_name, out);
        }
        return;
    }
    let role = node.get("role").and_then(|v| v.as_str()).unwrap_or("");
    if role != "group" && role != "link" {
        return;
    }
    out.push(Node {
        id: node
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        role: role.into(),
        name: node
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        base: node
            .get("base")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown")
            .into(),
        external_node_id: node
            .get("externalNodeId")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .into(),
        tab_type: node
            .get("tab_type")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .into(),
        question_num: node
            .get("question_num")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32,
        unit_id: unit_id.into(),
        unit_name: unit_name.into(),
        duration: node.get("duration").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
        finish_progress: node
            .get("finishProgress")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0),
        score: node.get("score").and_then(|v| v.as_f64()).unwrap_or(0.0),
    });
}

pub async fn fetch_progress(
    http: &Http,
    instance_id: &str,
    unit_id: &str,
) -> Result<HashMap<String, Progress>> {
    let open_id = http.open_id().await;
    let v = http
        .get_json(&api::unit_progress(http, instance_id, unit_id, &open_id))
        .await
        .context("获取任务进度失败")?;
    let leafs = v
        .pointer("/rt/leafs")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    let mut map = HashMap::new();
    for (id, leaf) in leafs {
        let strategies = leaf.get("strategies").cloned().unwrap_or_default();
        map.insert(
            id,
            Progress {
                required: strategies
                    .get("required")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true),
                duration: leaf.get("duration").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
                start_time: strategies
                    .get("start_time")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0),
                end_time: strategies
                    .get("end_time")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0),
                passed: leaf
                    .pointer("/state/pass")
                    .and_then(|v| v.as_i64())
                    .map(|v| v == 1)
                    .unwrap_or(false),
                perm: leaf
                    .pointer("/state/perm")
                    .and_then(|v| v.as_i64())
                    .map(|v| v == 1)
                    .unwrap_or(true),
            },
        );
    }
    Ok(map)
}

pub async fn build_plan(
    http: &Http,
    instance_id: &str,
    opts: &PlanOptions,
    now: i64,
) -> Result<Plan> {
    let nodes = fetch_tree(http, instance_id).await?;
    let mut units: Vec<String> = nodes.iter().map(|n| n.unit_id.clone()).collect();
    units.sort();
    units.dedup();

    let mut progress = HashMap::new();
    for unit in &units {
        match fetch_progress(http, instance_id, unit).await {
            Ok(p) => progress.extend(p),
            Err(e) => tracing::warn!("单元 {unit} 进度获取失败: {e}"),
        }
    }

    let mut plan = Plan {
        course: instance_id.into(),
        tasks: Vec::new(),
        skipped: Vec::new(),
    };
    for node in nodes {
        if !opts.units.is_empty()
            && !opts.units.iter().any(|u| {
                node.unit_id == *u || node.unit_id.contains(u) || node.unit_name.contains(u)
            })
        {
            continue;
        }
        if !opts.task_ids.is_empty() && !opts.task_ids.contains(&node.id) {
            continue;
        }
        let p = progress.get(&node.id).cloned().unwrap_or(Progress {
            required: true,
            duration: 0,
            start_time: 0,
            end_time: 0,
            passed: false,
            perm: true,
        });
        let kind = node
            .base
            .split(',')
            .map(|b| TaskKind::from_base(b.trim()))
            .find(|k| *k != TaskKind::Unknown)
            .unwrap_or(TaskKind::Unknown);
        let status = status_of(now, &p);
        let mut reason = None;
        if kind == TaskKind::Unknown
            && !matches!(
                node.tab_type.as_str(),
                "task" | "discussion" | "exit-ticket"
            )
        {
            reason = Some(format!("非题任务 {}", node.base));
        } else if !p.perm {
            reason = Some("无权限".to_string());
        } else if opts.skip_expired && status == ChapterStatus::Expired {
            reason = Some("已过截止时间".into());
        } else if status == ChapterStatus::Locked {
            reason = Some("无权限".into());
        } else if !p.required && !opts.include_optional {
            reason = Some("选修且未启用 include_optional".into());
        } else if p.passed && !opts.redo_completed {
            reason = Some("已完成".into());
        } else if kind == TaskKind::Unknown {
            reason = Some(format!("未知题型 {}", node.base));
        }
        if let Some(reason) = reason {
            plan.skipped.push(Skip {
                task_id: node.id,
                name: node.name,
                reason,
            });
            continue;
        }
        plan.tasks.push(Task {
            id: node.id.clone(),
            course_id: instance_id.to_string(),
            unit_id: node.unit_id.clone(),
            name: format!("{} / {}", node.unit_name, node.name),
            kind,
            base: node.base.clone(),
            question_count: node.question_num.max(1),
            external_node_id: node.external_node_id.clone(),
            required: p.required,
            start_time: (p.start_time > 0).then_some(p.start_time),
            end_time: (p.end_time > 0).then_some(p.end_time),
            finished: p.passed,
            status,
            duration: p.duration.max(node.duration),
            finish_progress: node.finish_progress,
            score: node.score,
        });
    }
    Ok(plan)
}

pub async fn find_class_id(http: &Http, instance_id: &str) -> Result<String> {
    let courses = list_courses(http).await?;
    Ok(courses
        .iter()
        .find(|c| c.resources.iter().any(|r| r.instance_id == instance_id))
        .map(|c| c.class_id.clone())
        .unwrap_or_default())
}

pub async fn find_unit(http: &Http, course_id: &str, task_id: &str) -> Result<String> {
    let tree = fetch_tree(http, course_id).await?;
    Ok(tree
        .iter()
        .find(|n| n.id == task_id)
        .map(|n| n.unit_id.clone())
        .unwrap_or_default())
}

pub async fn find_curricula_id(http: &Http, instance_id: &str) -> Result<String> {
    let courses = list_courses(http).await?;
    Ok(courses
        .iter()
        .find(|c| c.resources.iter().any(|r| r.instance_id == instance_id))
        .map(|c| c.curricula_id.clone())
        .unwrap_or_default())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OverviewUnit {
    pub id: String,
    pub name: String,
    pub required: bool,
    pub duration: u32,
    pub finish_progress: f64,
    pub score: f64,
    pub status: ChapterStatus,
    pub tasks: Vec<OverviewTask>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OverviewTask {
    pub id: String,
    pub name: String,
    pub base: String,
    pub kind: TaskKind,
    pub duration: u32,
    pub status: ChapterStatus,
    pub passed: bool,
    pub score: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Overview {
    pub course: String,
    pub name: String,
    pub engine: Engine,
    pub total_duration: u32,
    pub finish_progress: f64,
    pub score: f64,
    pub units: Vec<OverviewUnit>,
    pub summary: OverviewSummary,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OverviewSummary {
    pub open: usize,
    pub not_started: usize,
    pub expired: usize,
    pub locked: usize,
    pub completed: usize,
    pub total_tasks: usize,
}

pub fn status_of(now: i64, p: &Progress) -> ChapterStatus {
    if !p.perm {
        ChapterStatus::Locked
    } else if p.start_time > 0 && now < p.start_time {
        ChapterStatus::NotStarted
    } else if p.end_time > 0 && now > p.end_time {
        ChapterStatus::Expired
    } else {
        ChapterStatus::Open
    }
}

pub async fn overview(app: &crate::app::App, instance_id: &str, now: i64) -> Result<Overview> {
    let courses = list_courses(&app.http).await?;
    let course = courses
        .iter()
        .find(|c| c.resources.iter().any(|r| r.instance_id == instance_id))
        .ok_or_else(|| anyhow!("课程不存在"))?;
    let resource = course
        .resources
        .iter()
        .find(|r| r.instance_id == instance_id)
        .ok_or_else(|| anyhow!("课程不存在"))?;
    let sso_id = app.sso_id().await;
    let app_user_id = app.app_user_id().await;
    let url = format!(
        "{}?id={}&appUserId={}&ssoId={}",
        api::overview(&app.http),
        resource.id,
        urlencode(&app_user_id),
        urlencode(&sso_id)
    );
    let value = app
        .http
        .get_json(&url)
        .await
        .context("获取学习时长概览失败")?
        .get("value")
        .cloned()
        .unwrap_or_default();

    let nodes = fetch_tree(&app.http, instance_id).await?;
    let mut units: Vec<String> = nodes.iter().map(|n| n.unit_id.clone()).collect();
    units.sort();
    units.dedup();
    let mut progress = HashMap::new();
    for unit in &units {
        if let Ok(p) = fetch_progress(&app.http, instance_id, unit).await {
            progress.extend(p);
        }
    }

    #[derive(Clone)]
    struct UnitMeta {
        name: String,
        required: bool,
        duration: u32,
        score: f64,
        finish_progress: f64,
    }
    let units_meta: HashMap<String, UnitMeta> = value
        .get("unitList")
        .and_then(|v| v.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|u| {
                    let id = u.get("nodeId")?.as_str()?.to_string();
                    Some((
                        id,
                        UnitMeta {
                            name: u
                                .get("name")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string(),
                            required: u.get("required").and_then(|v| v.as_bool()).unwrap_or(false),
                            duration: u.get("duration").and_then(|v| v.as_u64()).unwrap_or(0)
                                as u32,
                            score: u.get("score").and_then(|v| v.as_f64()).unwrap_or(0.0),
                            finish_progress: u
                                .get("finishProgress")
                                .and_then(|v| v.as_f64())
                                .unwrap_or(0.0),
                        },
                    ))
                })
                .collect()
        })
        .unwrap_or_default();

    let mut out_units = Vec::new();
    let mut summary = OverviewSummary::default();
    for unit in units {
        let mut tasks = Vec::new();
        for node in nodes.iter().filter(|n| n.unit_id == unit) {
            let kind = node
                .base
                .split(',')
                .map(|b| TaskKind::from_base(b.trim()))
                .find(|k| *k != TaskKind::Unknown)
                .unwrap_or(TaskKind::Unknown);
            if kind == TaskKind::Unknown
                && !matches!(
                    node.tab_type.as_str(),
                    "task" | "discussion" | "exit-ticket"
                )
            {
                continue;
            }
            let p = progress.get(&node.id).cloned().unwrap_or(Progress {
                required: true,
                duration: node.duration,
                start_time: 0,
                end_time: 0,
                passed: false,
                perm: true,
            });
            let status = status_of(now, &p);
            match status {
                ChapterStatus::Open => summary.open += 1,
                ChapterStatus::NotStarted => summary.not_started += 1,
                ChapterStatus::Expired => summary.expired += 1,
                ChapterStatus::Locked => summary.locked += 1,
            }
            if p.passed {
                summary.completed += 1;
            }
            summary.total_tasks += 1;
            tasks.push(OverviewTask {
                id: node.id.clone(),
                name: node.name.clone(),
                base: node.base.clone(),
                kind,
                duration: p.duration.max(node.duration),
                status,
                passed: p.passed,
                score: node.score,
            });
        }
        if tasks.is_empty() {
            continue;
        }
        let meta = units_meta.get(&unit).cloned().unwrap_or(UnitMeta {
            name: unit.clone(),
            required: true,
            duration: 0,
            score: 0.0,
            finish_progress: 0.0,
        });
        let name = meta.name.clone();
        let required = meta.required;
        let unit_status = status_of(
            now,
            &Progress {
                required,
                duration: 0,
                start_time: 0,
                end_time: 0,
                passed: tasks.iter().all(|t| t.passed),
                perm: tasks.iter().all(|t| t.status != ChapterStatus::Locked),
            },
        );
        let duration: u32 = meta.duration.max(tasks.iter().map(|t| t.duration).sum());
        let avg = tasks.iter().map(|t| t.score).sum::<f64>() / tasks.len() as f64;
        out_units.push(OverviewUnit {
            id: unit,
            name,
            required,
            duration,
            finish_progress: if meta.finish_progress > 0.0 {
                meta.finish_progress
            } else if tasks.is_empty() {
                0.0
            } else {
                tasks.iter().filter(|t| t.passed).count() as f64 * 100.0 / tasks.len() as f64
            },
            score: if meta.score > 0.0 { meta.score } else { avg },
            status: unit_status,
            tasks,
        });
    }

    Ok(Overview {
        course: instance_id.into(),
        name: resource.name.clone(),
        engine: resource.engine,
        total_duration: value
            .pointer("/totalDetail/duration")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32,
        finish_progress: value
            .pointer("/totalDetail/finishProgress")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0),
        score: value
            .pointer("/totalDetail/score")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0),
        units: out_units,
        summary,
    })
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
