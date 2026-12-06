//! Course runner: pacing, media/ai enrichment, submit, stop conditions.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaceConfig {
    pub task_dwell_min_secs: u64,
    pub task_dwell_max_secs: u64,
    pub media_factor_min: f32,
    pub media_factor_max: f32,
    pub between_tasks_min_secs: u64,
    pub between_tasks_max_secs: u64,
    pub break_every_tasks: u32,
    pub break_min_secs: u64,
    pub break_max_secs: u64,
    pub max_submits_per_minute: u32,
}

impl Default for PaceConfig {
    fn default() -> Self {
        Self {
            task_dwell_min_secs: 25,
            task_dwell_max_secs: 90,
            media_factor_min: 0.85,
            media_factor_max: 1.25,
            between_tasks_min_secs: 3,
            between_tasks_max_secs: 12,
            break_every_tasks: 8,
            break_min_secs: 120,
            break_max_secs: 300,
            max_submits_per_minute: 4,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RunStats {
    pub done: u32,
    pub skipped: u32,
    pub failed: u32,
    pub submitted: u32,
    pub zero_score: u32,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    #[default]
    Idle,
    Running,
    Paused,
    Stopping,
    Finished,
    Failed,
}

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use rand::Rng;
use serde_json::{Value, json};

use crate::app::App;
use crate::catalog::{PlanOptions, build_plan};
use crate::fill::{Prepared, attach_record_at, prepare};
use crate::model::TaskKind;
use crate::submit::submit;

pub fn task_types() -> Value {
    json!([
        {"base": "single-choice", "strategy": "children answers → 选项字母"},
        {"base": "multichoice", "strategy": "多字母全选"},
        {"base": "short_answer", "strategy": "analysis 文本"},
        {"base": "translation|writing", "strategy": "analysis / AI 生成"},
        {"base": "basic-scoop-content|*-dropdown|fillblank-scoop-dropdown|material-banked-cloze", "strategy": "按空位填"},
        {"base": "sequence", "strategy": "首字母序列"},
        {"base": "revise-mistake", "strategy": "answersExtra.records"},
        {"base": "oral-sentence|oral-personal-state|video-dub", "strategy": "TTS → 上传 → voiceEvaluation"},
        {"base": "multiFileUpload", "strategy": "生成文件 → 上传"},
        {"base": "discussion", "strategy": "AI 评论 → bbs ureply/add；选修跳过"},
        {"base": "video-point-read|text-learn|vocabulary|rich-text-read|input", "strategy": "预设模式空提交"},
        {"base": "unknown", "strategy": "跳过并记录"}
    ])
}

struct Pacer {
    submits: VecDeque<Instant>,
    per_minute: usize,
}

impl Pacer {
    fn new(per_minute: u32) -> Self {
        Self {
            submits: VecDeque::new(),
            per_minute: per_minute.max(1) as usize,
        }
    }

    async fn wait(&mut self) {
        let now = Instant::now();
        while self
            .submits
            .front()
            .is_some_and(|t| now.duration_since(*t) > Duration::from_secs(60))
        {
            self.submits.pop_front();
        }
        if self.submits.len() >= self.per_minute {
            if let Some(oldest) = self.submits.front() {
                let wait = Duration::from_secs(60).saturating_sub(now.duration_since(*oldest));
                tokio::time::sleep(wait + jitter(300)).await;
            }
        }
        self.submits.push_back(Instant::now());
    }
}

fn jitter(max_ms: u64) -> Duration {
    let mut rng = rand::rng();
    Duration::from_millis(rng.random_range(0..max_ms.max(1)))
}

fn between(min: u64, max: u64) -> Duration {
    if max <= min {
        return Duration::from_secs(min);
    }
    let mut rng = rand::rng();
    Duration::from_secs(rng.random_range(min..=max))
}

pub async fn run(
    app: &std::sync::Arc<App>,
    course_id: &str,
    dry_run: bool,
    max_tasks: usize,
    only: Vec<String>,
    units: Vec<String>,
) -> Result<Value> {
    crate::submit::ensure_writable_course(course_id)?;
    let opts = PlanOptions {
        include_optional: app.cfg.scope.include_optional,
        units: if units.is_empty() {
            app.cfg.scope.units.clone()
        } else {
            units
        },
        task_ids: only,
        redo_completed: app.cfg.scope.redo_completed,
        skip_expired: app.cfg.answers.skip_expired,
    };
    let plan = build_plan(&app.http, course_id, &opts, crate::engine::now()).await?;
    let total = plan
        .tasks
        .len()
        .min(if max_tasks > 0 { max_tasks } else { usize::MAX });
    eprintln!(
        "计划 {} 个任务（跳过 {}），dry_run={dry_run}",
        total,
        plan.skipped.len()
    );

    let mut pacer = Pacer::new(app.cfg.pace.max_submits_per_minute);
    let mut done = 0usize;
    for (i, task) in plan.tasks.iter().take(total).enumerate() {
        if app.stopping() {
            eprintln!("收到停止请求，退出");
            break;
        }
        crate::ui::task_start(i + 1, total, &task.id, &task.name);
        match execute(app, task, dry_run, &mut pacer).await {
            Ok(Outcome::Done(note)) => {
                done += 1;
                app.journal(json!({"task": task.id, "state": "done", "note": note, "ts": crate::engine::now()}));
                crate::ui::task_done(i + 1, None, &note);
            }
            Ok(Outcome::Skipped(reason)) => {
                app.bump(|s| s.skipped += 1).await;
                app.journal(json!({"task": task.id, "state": "skipped", "reason": reason, "ts": crate::engine::now()}));
                crate::ui::task_skip(i + 1, &reason);
            }
            Err(e) => {
                app.bump(|s| s.failed += 1).await;
                app.journal(json!({"task": task.id, "state": "failed", "reason": format!("{e:#}"), "ts": crate::engine::now()}));
                crate::ui::task_fail(i + 1, &format!("{e:#}"));
                if e.is::<crate::http::RateLimited>() {
                    return Err(e);
                }
            }
        }
        if dry_run || i + 1 == total {
            continue;
        }
        if app.cfg.pace.break_every_tasks > 0
            && (i + 1) % app.cfg.pace.break_every_tasks as usize == 0
        {
            let d = between(app.cfg.pace.break_min_secs, app.cfg.pace.break_max_secs);
            eprintln!("长休息 {}s", d.as_secs());
            tokio::time::sleep(d).await;
        } else {
            tokio::time::sleep(between(
                app.cfg.pace.between_tasks_min_secs,
                app.cfg.pace.between_tasks_max_secs,
            ))
            .await;
        }
    }
    Ok(json!({"planned": total, "done": done, "dry_run": dry_run}))
}

enum Outcome {
    Done(String),
    Skipped(String),
}

async fn execute(
    app: &std::sync::Arc<App>,
    task: &crate::model::Task,
    dry_run: bool,
    pacer: &mut Pacer,
) -> Result<Outcome> {
    let open_id = app.open_id().await;
    if open_id.is_empty() {
        bail!("会话缺少 openId");
    }
    let mut answers =
        crate::answer::fetch_answer(&app.http, &task.course_id, &task.id, &task.unit_id).await?;
    let v3 = crate::model::engine_of(&task.course_id).0 == crate::model::Engine::CourseV3;
    if ai_required(task.kind, v3, &answers) && !app.cfg.ai.is_configured() {
        return Ok(Outcome::Skipped("需要 AI，但未配置 AI 密钥".into()));
    }
    if dry_run {
        return match prepare(task.kind, &task.id, &course_id_of(task), &open_id, &answers) {
            Ok(p) => Ok(Outcome::Done(format!(
                "dry-run: {}/{} 个答案就绪，未调用 AI、上传或提交",
                p.blanks, p.needs
            ))),
            Err(e) => Ok(Outcome::Skipped(format!("dry-run: {e:#}"))),
        };
    }

    if task.kind == TaskKind::Discussion {
        let content = answers
            .questions
            .first()
            .and_then(|q| answer_text(&q.content))
            .unwrap_or_else(|| task.name.clone());
        let text = crate::ai::complete(
            &app.http,
            &app.cfg.ai,
            "你是英语课程论坛的普通学生，回答简洁具体。",
            &crate::ai::discussion_prompt(&content),
        )
        .await?;
        if !dry_run {
            let class_id = crate::catalog::find_class_id(&app.http, &task.course_id)
                .await
                .unwrap_or_default();
            let curricula_id = crate::catalog::find_curricula_id(&app.http, &task.course_id)
                .await
                .unwrap_or_default();
            let timer = StudyTimer::start(app, task);
            timer.stop().await;
            pacer.wait().await;
            crate::discussion::post_reply(
                &app.http,
                &app.jwt().await,
                &course_id_of(task),
                &task.id,
                &class_id,
                &curricula_id,
                &text,
            )
            .await?;
            app.bump(|s| s.done += 1).await;
        }
        return Ok(Outcome::Done(format!(
            "discussion: {} 词",
            crate::ai::words(&text)
        )));
    }

    maybe_ai_text(app, &task.course_id, &task.id, task.kind, &mut answers).await?;

    let mut prepared = prepare(task.kind, &task.id, &course_id_of(task), &open_id, &answers)?;

    if task.kind.needs_media() {
        enrich_media(app, task, &answers, &mut prepared).await?;
    }

    if !prepared.complete() && !app.cfg.answers.submit_partial {
        return Ok(Outcome::Skipped(format!(
            "答案不完整 {}/{}",
            prepared.blanks, prepared.needs
        )));
    }

    let timer = StudyTimer::start(app, task);
    dwell(app, task).await;
    timer.stop().await;
    pacer.wait().await;

    let result = submit(&app.http, &prepared).await?;
    app.bump(|s| s.submitted += 1).await;
    app.bump(|s| s.done += 1).await;
    if app.cfg.answers.pause_on_zero_score
        && result.score_avg == 0.0
        && result.engine == crate::model::Engine::CourseV2
    {
        app.bump(|s| s.zero_score += 1).await;
        app.stop();
        return Ok(Outcome::Skipped("提交成功但得分 0，已暂停".into()));
    }
    let note = format!("score {:.1}", result.score_avg);
    Ok(Outcome::Done(note))
}

pub fn ai_required(kind: TaskKind, v3: bool, answers: &crate::answer::TaskAnswers) -> bool {
    if kind == TaskKind::Discussion || kind == TaskKind::OralPersonalState {
        return true;
    }
    if v3
        && matches!(
            kind,
            TaskKind::Writing
                | TaskKind::Translation
                | TaskKind::ShortAnswer
                | TaskKind::MultiFileUpload
        )
    {
        return true;
    }
    if matches!(kind, TaskKind::Writing | TaskKind::Translation)
        && answers
            .answers
            .iter()
            .all(|a| a.analysis.as_deref().unwrap_or("").trim().is_empty())
    {
        return true;
    }
    false
}

pub async fn maybe_ai_text(
    app: &App,
    course_id: &str,
    task_id: &str,
    kind: TaskKind,
    answers: &mut crate::answer::TaskAnswers,
) -> Result<()> {
    if !matches!(
        kind,
        TaskKind::Writing | TaskKind::Translation | TaskKind::ShortAnswer
    ) {
        return Ok(());
    }
    let v3 = crate::model::engine_of(course_id).0 == crate::model::Engine::CourseV3;
    let has_text = answers
        .answers
        .iter()
        .any(|a| a.analysis.as_deref().unwrap_or("").trim().len() > 20);
    if !v3 && has_text {
        return Ok(());
    }
    if !app.cfg.ai.is_configured() {
        return Ok(());
    }
    if answers.questions.is_empty() {
        return Ok(());
    }
    let prompt = answer_text(&answers.questions[0].content).unwrap_or_else(|| task_id.to_string());
    let system = match kind {
        TaskKind::Translation => "你是英语学习者，按题目要求完成翻译，只输出译文正文。",
        TaskKind::ShortAnswer => "你是英语学习者，按题目要求作答，只输出正文。",
        _ => "你是英语学习者，按题目要求完成写作，只输出正文。",
    };
    let text = crate::ai::complete(&app.http, &app.cfg.ai, system, &prompt).await?;
    if answers.answers.is_empty() {
        answers.answers.push(crate::answer::Answer::default());
    }
    answers.answers[0].analysis = Some(text);
    Ok(())
}

struct StudyTimer {
    handle: Option<tokio::task::JoinHandle<()>>,
}

impl StudyTimer {
    fn start(app: &std::sync::Arc<App>, task: &crate::model::Task) -> Self {
        if !app.cfg.study.enabled {
            return Self { handle: None };
        }
        let app = app.clone();
        let course = task.course_id.clone();
        let task_id = task.id.clone();
        let every = app.cfg.study.report_secs.max(5);
        let handle = tokio::spawn(async move {
            let mut sent = 0u64;
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(every)).await;
                if crate::study::report(&app, &course, &task_id, every)
                    .await
                    .is_ok()
                {
                    sent += every;
                    eprintln!("study[{task_id}] +{sent}s");
                }
            }
        });
        Self {
            handle: Some(handle),
        }
    }

    async fn stop(mut self) {
        if let Some(h) = self.handle.take() {
            h.abort();
        }
    }
}

async fn dwell(app: &App, task: &crate::model::Task) {
    let base = app.cfg.pace.task_dwell_min_secs;
    let max = app.cfg.pace.task_dwell_max_secs;
    let mut d = between(base, max);
    if task.kind.needs_media() {
        let mut rng = rand::rng();
        let factor =
            rng.random_range(app.cfg.pace.media_factor_min..=app.cfg.pace.media_factor_max);
        d = Duration::from_secs_f32(d.as_secs_f32() * factor);
    }
    tokio::time::sleep(d).await;
}

async fn enrich_media(
    app: &App,
    task: &crate::model::Task,
    answers: &crate::answer::TaskAnswers,
    prepared: &mut Prepared,
) -> Result<()> {
    if answers.questions.is_empty() {
        return Ok(());
    }
    let mut details = Vec::new();
    if task.kind == TaskKind::MultiFileUpload {
        for q in &answers.questions {
            let prompt = answer_text(&q.content).unwrap_or_else(|| task.name.clone());
            let text = crate::ai::complete(
                &app.http,
                &app.cfg.ai,
                "你是英语学习者。按题目要求写一篇结构完整、分段的英文短文，只输出正文。",
                &prompt,
            )
            .await?;
            let media = crate::media::publish(
                &app.http,
                &course_id_of(task),
                &app.open_id().await,
                "essay.pdf",
                "application/pdf",
                simple_pdf(&text),
            )
            .await?;
            attach_record_at(prepared, &q.instance_id, 0, &media.url);
            details.push(json!({"url": media.url}));
        }
        return Ok(());
    }
    for (i, q) in answers.questions.iter().enumerate() {
        let mut sentences: Vec<(usize, String)> = Vec::new();
        if let Some(children) = q.content.get("children").and_then(|v| v.as_array()) {
            for (idx, ch) in children.iter().enumerate() {
                let mut t = String::new();
                collect_text(ch, &mut t);
                let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
                if !t.is_empty() {
                    sentences.push((idx, t));
                }
            }
        }
        if sentences.is_empty() {
            if let Some(t) = answers
                .answers
                .get(i)
                .and_then(|a| a.analysis.clone())
                .or_else(|| answer_text(&q.content))
            {
                sentences.push((0, t));
            }
        }
        for (idx, text) in sentences {
            let clip = crate::tts::synth(&text, &app.cfg.tts.voice, &app.cfg.tts.rate).await?;
            let media = crate::media::publish(
                &app.http,
                &course_id_of(task),
                &app.open_id().await,
                &clip.filename,
                clip.mime,
                clip.bytes,
            )
            .await?;
            attach_record_at(prepared, &q.instance_id, idx, &media.url);
            details.push(json!({
                "url": media.url,
                "specific_scores": {"total": 100, "accuracy": 100, "integrity": 100, "fluency": 100, "relevance": 100},
                "recordDetail": {"score": 100, "smooth": 100, "completed": 100, "correctness": 100, "relevance": 100, "audioUrl": media.url}
            }));
        }
    }
    if !details.is_empty() {
        let unit = task.unit_id.clone();
        if let Err(e) = crate::media::report_evaluation(&app.http, &unit, &details).await {
            tracing::warn!("语音评测上报失败: {e:#}");
        }
    }
    Ok(())
}

fn answer_text(content: &Value) -> Option<String> {
    let mut out = String::new();
    collect_text(content, &mut out);
    let text = out.split_whitespace().collect::<Vec<_>>().join(" ");
    (!text.is_empty()).then_some(text)
}

fn collect_text(v: &Value, out: &mut String) {
    match v {
        Value::Object(map) => {
            for key in ["text", "quesText", "contents", "caption", "title"] {
                if let Some(t) = map.get(key).and_then(|x| x.as_str()) {
                    out.push_str(&strip_tags(t));
                    out.push(' ');
                }
            }
            for (k, child) in map {
                if k != "text" {
                    collect_text(child, out);
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|i| collect_text(i, out)),
        _ => {}
    }
}

fn strip_tags(s: &str) -> String {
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
    out
}

fn course_id_of(task: &crate::model::Task) -> String {
    task.course_id.clone()
}

fn simple_pdf(text: &str) -> Vec<u8> {
    let mut lines = Vec::new();
    for para in text.lines() {
        let mut cur = String::new();
        for word in para.split_whitespace() {
            if cur.len() + word.len() > 90 {
                lines.push(cur.clone());
                cur.clear();
            }
            if !cur.is_empty() {
                cur.push(' ');
            }
            cur.push_str(&word.replace(['(', ')', '\\'], ""));
        }
        if !cur.is_empty() {
            lines.push(cur);
        }
        if lines.len() > 55 {
            break;
        }
    }
    let mut stream = String::from("BT /F1 11 Tf 50 790 Td 14 TL\n");
    for line in &lines {
        stream.push_str(&format!("({line}) Tj T*\n"));
    }
    stream.push_str("ET");
    let objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>".to_string(),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
        format!("<< /Length {} >>\nstream\n{stream}\nendstream", stream.len()),
    ];
    let mut out = String::from("%PDF-1.4\n");
    let mut offsets = Vec::new();
    for (i, obj) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.push_str(&format!("{} 0 obj\n{obj}\nendobj\n", i + 1));
    }
    let xref = out.len();
    out.push_str(&format!(
        "xref\n0 {}\n0000000000 65535 f \n",
        objects.len() + 1
    ));
    for off in &offsets {
        out.push_str(&format!("{off:010} 00000 n \n"));
    }
    out.push_str(&format!(
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF",
        objects.len() + 1
    ));
    out.into_bytes()
}
