//! Single dispatch surface shared by CLI, MCP and loopback HTTP.
//!
//! All session-scoped tools accept an optional `session_id`. Each session owns
//! its cookie jar, cookie file, browser headers, rate-limit gate and run state.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::{Mutex, OnceCell, RwLock};
use tokio::task::JoinHandle;

use crate::app::App;
use crate::audio::TtsConfig;
use crate::auth::{Credentials, Session};
use crate::http::{Hosts, Http, HttpConfig};
use crate::runner::{PaceConfig, RunState, RunStats};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ScopeConfig {
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub include_optional: bool,
    pub units: Vec<String>,
    pub redo_completed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AnswerConfig {
    pub submit_partial: bool,
    pub pause_on_zero_score: bool,
    pub skip_expired: bool,
    pub ai_text: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct StudyConfig {
    pub enabled: bool,
    pub report_secs: u64,
    pub keepalive_secs: u64,
}

impl Default for StudyConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            report_secs: 30,
            keepalive_secs: 60,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Config {
    #[serde(default)]
    pub account: Credentials,
    #[serde(default)]
    pub scope: ScopeConfig,
    #[serde(default)]
    pub answers: AnswerConfig,
    #[serde(default)]
    pub pace: PaceConfig,
    #[serde(default)]
    pub ai: crate::ai::AiConfig,
    #[serde(default)]
    pub tts: TtsConfig,
    #[serde(default)]
    pub http: HttpConfig,
    #[serde(default)]
    pub hosts: Hosts,
    #[serde(default)]
    pub study: StudyConfig,
    pub cookie_file: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EngineError {
    pub code: String,
    pub message: String,
}

impl EngineError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }

    pub fn not_implemented(tool: &str) -> Self {
        Self::new("not_implemented", format!("{tool} 尚未实现"))
    }
}

impl std::fmt::Display for EngineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for EngineError {}

impl From<anyhow::Error> for EngineError {
    fn from(e: anyhow::Error) -> Self {
        let code = if e.is::<crate::http::RateLimited>() {
            "rate_limited"
        } else {
            "failed"
        };
        Self::new(code, format!("{e:#}"))
    }
}

pub type EngineResult<T = Value> = Result<T, EngineError>;

pub struct SessionSlot {
    app: RwLock<Option<Arc<App>>>,
    run_state: RwLock<RunState>,
    keepalive: Mutex<Option<JoinHandle<()>>>,
    keepalive_on: AtomicBool,
}

impl SessionSlot {
    fn new() -> Self {
        Self {
            app: RwLock::new(None),
            run_state: RwLock::new(RunState::Idle),
            keepalive: Mutex::new(None),
            keepalive_on: AtomicBool::new(false),
        }
    }
}

pub struct Engine {
    config: RwLock<Config>,
    ai_http: OnceCell<Http>,
    sessions: RwLock<HashMap<String, Arc<SessionSlot>>>,
}

impl Engine {
    pub fn new(config: Config) -> Self {
        Self {
            config: RwLock::new(config),
            ai_http: OnceCell::new(),
            sessions: RwLock::new(HashMap::new()),
        }
    }

    pub async fn config(&self) -> Config {
        self.config.read().await.clone()
    }

    pub async fn slot(&self, id: &str) -> Arc<SessionSlot> {
        let mut sessions = self.sessions.write().await;
        sessions
            .entry(id.to_string())
            .or_insert_with(|| Arc::new(SessionSlot::new()))
            .clone()
    }

    pub async fn app(self: &Arc<Self>, id: &str) -> EngineResult<Arc<App>> {
        let slot = self.slot(id).await;
        let mut guard = slot.app.write().await;
        if let Some(app) = guard.as_ref() {
            return Ok(app.clone());
        }
        let cfg = self.config.read().await.clone();
        let app = App::new(cfg, id).await.map_err(EngineError::from)?;
        app.ensure_session().await.map_err(EngineError::from)?;
        *guard = Some(app.clone());
        Ok(app)
    }

    pub async fn replace_session_app(&self, id: &str, app: Arc<App>) {
        let slot = self.slot(id).await;
        *slot.app.write().await = Some(app);
    }

    fn session_param() -> Value {
        json!({"session_id": {"type": "string", "description": "隔离会话 ID，默认 default"}})
    }

    pub fn tools() -> Value {
        let mut tools = Vec::new();
        let mut add = |name: &str, desc: &str, extra: Value, required: Vec<&str>| {
            let mut schema = match extra {
                Value::Object(map) => map,
                _ => serde_json::Map::new(),
            };
            if let Value::Object(session) = Self::session_param() {
                schema.insert("session_id".into(), session["session_id"].clone());
            }
            tools.push(json!({
                "name": name,
                "description": desc,
                "inputSchema": {"type": "object", "properties": schema, "required": required}
            }));
        };
        add("ping", "存活探针。", json!({}), vec![]);
        add("session_list", "列出进程内隔离会话。", json!({}), vec![]);
        add(
            "session_status",
            "登录态摘要（会话、昵称、UA）。",
            json!({}),
            vec![],
        );
        add(
            "config_get",
            "读取配置；密码和 API 密钥掩码。",
            json!({}),
            vec![],
        );
        add(
            "ai_complete",
            "用已配置的 OpenAI 兼容服务生成学习草稿，不访问 U校园。",
            json!({"prompt": {"type": "string"}}),
            vec!["prompt"],
        );
        add(
            "config_set",
            "按 JSON 片段合并配置。",
            json!({"patch": {"type": "object"}}),
            vec!["patch"],
        );
        add(
            "login",
            "账号密码登录（按 session_id 隔离）。",
            json!({"username": {"type": "string"}, "password": {"type": "string"}, "save_cookie": {"type": "boolean", "default": true}}),
            vec![],
        );
        add("logout", "清空当前会话登录态。", json!({}), vec![]);
        add(
            "list_courses",
            "列出课程与教程，标注 v2/v3。",
            json!({}),
            vec![],
        );
        add(
            "plan_course",
            "生成任务计划，不提交。",
            json!({
                "course_instance_id": {"type": "string"},
                "include_optional": {"type": "boolean"},
                "units": {"type": "array", "items": {"type": "string"}},
                "task_ids": {"type": "array", "items": {"type": "string"}},
                "redo_completed": {"type": "boolean"},
                "skip_expired": {"type": "boolean"}
            }),
            vec!["course_instance_id"],
        );
        add(
            "get_task",
            "任务元数据与进度。",
            json!({"task_id": {"type": "string"}, "course_instance_id": {"type": "string"}}),
            vec!["task_id", "course_instance_id"],
        );
        add(
            "course_overview",
            "教材/单元/小节全景：完成度、成绩、时长、状态。",
            json!({"course_instance_id": {"type": "string"}}),
            vec!["course_instance_id"],
        );
        add(
            "import_cookies",
            "从浏览器导出的 JSON 导入 Cookie 并登录。",
            json!({"path": {"type": "string"}}),
            vec!["path"],
        );
        add(
            "fetch_answer",
            "获取并解密答案（只读）。",
            json!({"task_id": {"type": "string"}, "course_instance_id": {"type": "string"}, "unit_id": {"type": "string"}}),
            vec!["task_id", "course_instance_id"],
        );
        add(
            "prepare_submission",
            "生成并校验提交体，不发送。",
            json!({"task_id": {"type": "string"}, "course_instance_id": {"type": "string"}, "unit_id": {"type": "string"}}),
            vec!["task_id", "course_instance_id"],
        );
        add(
            "submit_task",
            "提交作答；dry_run 只回 payload。",
            json!({"task_id": {"type": "string"}, "course_instance_id": {"type": "string"}, "unit_id": {"type": "string"}, "dry_run": {"type": "boolean"}}),
            vec!["task_id"],
        );
        add(
            "run_course",
            "按计划连续作答；默认直接执行，dry_run 仅预演。",
            json!({
                "course_instance_id": {"type": "string"},
                "task_id": {"type": "string"},
                "task_ids": {"type": "array", "items": {"type": "string"}},
                "units": {"type": "array", "items": {"type": "string"}},
                "dry_run": {"type": "boolean", "default": false},
                "max_tasks": {"type": "integer"}
            }),
            vec!["course_instance_id"],
        );
        add("run_status", "运行状态与计数。", json!({}), vec![]);
        add("run_stop", "软停止。", json!({}), vec![]);
        add("list_task_types", "题型矩阵。", json!({}), vec![]);
        add(
            "get_study_time",
            "读取教材与单元学习时长。",
            json!({"course_instance_id": {"type": "string"}}),
            vec!["course_instance_id"],
        );
        add(
            "add_study_time",
            "给指定任务叠加学习秒数并读回总时长。",
            json!({"course_instance_id": {"type": "string"}, "task_id": {"type": "string"}, "seconds": {"type": "integer"}}),
            vec!["course_instance_id", "task_id", "seconds"],
        );
        add(
            "keepalive_start",
            "启动会话级后台心跳保活。",
            json!({"seconds": {"type": "integer"}}),
            vec![],
        );
        add("keepalive_stop", "停止后台保活。", json!({}), vec![]);
        add("keepalive_status", "查看后台保活状态。", json!({}), vec![]);
        Value::Array(tools)
    }

    pub async fn dispatch(self: &Arc<Self>, tool: &str, params: Value) -> EngineResult {
        let sid = match session_id(&params) {
            Ok(sid) => sid,
            Err(e) => return Err(e),
        };
        if let Some(cid) = params.get("course_instance_id").and_then(Value::as_str) {
            self.check_course(cid)?;
        }
        match tool {
            "ping" => Ok(json!({"pong": true, "version": env!("CARGO_PKG_VERSION")})),
            "session_list" => {
                let sessions = self.sessions.read().await;
                Ok(json!({"sessions": sessions.keys().cloned().collect::<Vec<_>>() }))
            }
            "session_status" => Ok(self.session_status(&sid).await),
            "ai_complete" => {
                let prompt = param_str(&params, "prompt")?;
                let cfg = self.config().await;
                let http = self
                    .ai_http
                    .get_or_try_init(|| async { Http::new(&cfg.http, None, &cfg.hosts) })
                    .await?;
                let text =
                    crate::ai::complete(http, &cfg.ai, "你是英语写作助手，只输出正文。", &prompt)
                        .await?;
                Ok(json!({"text": text, "words": crate::ai::words(&text)}))
            }
            "import_cookies" => self.import_cookies(&sid, params).await,
            "config_get" => Ok(self.redacted_config().await),
            "config_set" => self.config_set(params).await,
            "list_task_types" => Ok(crate::runner::task_types()),
            "run_status" => {
                let slot = self.slot(&sid).await;
                let state = *slot.run_state.read().await;
                let stats = match slot.app.read().await.as_ref() {
                    Some(app) => app.stats().await,
                    None => RunStats::default(),
                };
                Ok(json!({"session_id": sid, "state": state, "stats": stats}))
            }
            "run_stop" => {
                let slot = self.slot(&sid).await;
                let mut state = slot.run_state.write().await;
                if *state == RunState::Running {
                    if let Some(app) = slot.app.read().await.as_ref() {
                        app.stop();
                    }
                    *state = RunState::Stopping;
                }
                Ok(json!({"session_id": sid, "state": *state}))
            }
            "login" => self.login(&sid, params).await,
            "logout" => {
                let slot = self.slot(&sid).await;
                if let Some(app) = slot.app.read().await.as_ref() {
                    *app.session.write().await = Session::default();
                }
                Ok(json!({"session_id": sid, "logged_out": true}))
            }
            "list_courses" => {
                let app = self.app(&sid).await?;
                let courses = crate::catalog::list_courses(&app.http).await?;
                Ok(json!({"courses": courses}))
            }
            "plan_course" => {
                let app = self.app(&sid).await?;
                let cid = param_str(&params, "course_instance_id")?;
                let opts = crate::catalog::PlanOptions {
                    include_optional: params
                        .get("include_optional")
                        .and_then(Value::as_bool)
                        .unwrap_or(app.cfg.scope.include_optional),
                    units: string_list(&params, "units")
                        .unwrap_or_else(|| app.cfg.scope.units.clone()),
                    task_ids: string_list(&params, "task_ids").unwrap_or_default(),
                    redo_completed: params
                        .get("redo_completed")
                        .and_then(Value::as_bool)
                        .unwrap_or(app.cfg.scope.redo_completed),
                    skip_expired: params
                        .get("skip_expired")
                        .and_then(Value::as_bool)
                        .unwrap_or(app.cfg.answers.skip_expired),
                };
                let plan = crate::catalog::build_plan(&app.http, &cid, &opts, now()).await?;
                Ok(serde_json::to_value(plan).unwrap_or_default())
            }
            "get_task" => {
                let cid = param_str(&params, "course_instance_id")?;
                let task_id = param_str(&params, "task_id")?;
                let app = self.app(&sid).await?;
                let nodes = crate::catalog::fetch_tree(&app.http, &cid).await?;
                let node = nodes.iter().find(|n| n.id == task_id);
                let progress = match node {
                    Some(n) => crate::catalog::fetch_progress(&app.http, &cid, &n.unit_id)
                        .await
                        .ok()
                        .and_then(|m| m.get(&task_id).cloned()),
                    None => None,
                };
                Ok(json!({"task": node, "progress": progress}))
            }
            "course_overview" => {
                let app = self.app(&sid).await?;
                let cid = param_str(&params, "course_instance_id")?;
                let view = crate::catalog::overview(&app, &cid, now()).await?;
                Ok(serde_json::to_value(view).unwrap_or_default())
            }
            "fetch_answer" => {
                let cid = param_str(&params, "course_instance_id")?;
                let task_id = param_str(&params, "task_id")?;
                let app = self.app(&sid).await?;
                let unit = unit_param(&app, &params, &cid, &task_id).await;
                let answers = crate::answer::fetch_answer(&app.http, &cid, &task_id, &unit).await?;
                Ok(serde_json::to_value(answers).unwrap_or_default())
            }
            "prepare_submission" => self.prepare(&sid, params).await,
            "submit_task" => self.submit(&sid, params).await,
            "run_course" => self.run(&sid, params).await,
            "get_study_time" => {
                let app = self.app(&sid).await?;
                let cid = param_str(&params, "course_instance_id")?;
                Ok(crate::study::read(&app, &cid).await?.to_value())
            }
            "add_study_time" => {
                let app = self.app(&sid).await?;
                let cid = param_str(&params, "course_instance_id")?;
                let task_id = param_str(&params, "task_id")?;
                let seconds = params
                    .get("seconds")
                    .and_then(Value::as_u64)
                    .filter(|s| *s > 0)
                    .ok_or_else(|| EngineError::new("bad_params", "seconds 必须为正整数"))?;
                crate::study::add(&app, &cid, &task_id, seconds)
                    .await
                    .map_err(EngineError::from)
            }
            "keepalive_start" => self.keepalive_start(&sid, params).await,
            "keepalive_stop" => self.keepalive_stop(&sid).await,
            "keepalive_status" => self.keepalive_status(&sid).await,
            "platform_request" => {
                let app = self.app(&sid).await?;
                let url = param_str(&params, "url")?;
                let parsed = reqwest::Url::parse(&url)
                    .map_err(|e| EngineError::new("bad_params", format!("URL 非法: {e}")))?;
                let host = parsed.host_str().unwrap_or_default();
                if !app.http.hosts().is_platform(host) {
                    return Err(EngineError::new("bad_params", "仅允许访问 U校园域名"));
                }
                let method = params
                    .get("method")
                    .and_then(Value::as_str)
                    .unwrap_or("GET")
                    .to_ascii_uppercase();
                let as_text = params.get("text").and_then(Value::as_bool).unwrap_or(false);
                if method == "POST" {
                    let body = params.get("body").cloned().unwrap_or_else(|| json!({}));
                    let headers: Vec<(String, String)> = params
                        .get("headers")
                        .and_then(Value::as_object)
                        .map(|m| {
                            m.iter()
                                .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                                .collect()
                        })
                        .unwrap_or_default();
                    let headers: Vec<(&str, &str)> = headers
                        .iter()
                        .map(|(k, v)| (k.as_str(), v.as_str()))
                        .collect();
                    Ok(app.http.post_json_headers(&url, &body, &headers).await?)
                } else if as_text {
                    let text = app.http.get_text(&url).await?;
                    Ok(json!({"len": text.len(), "text": text}))
                } else {
                    Ok(app.http.get_json(&url).await?)
                }
            }
            other => Err(EngineError::new(
                "unknown_tool",
                format!("未知工具 {other}"),
            )),
        }
    }

    fn check_course(&self, cid: &str) -> Result<(), EngineError> {
        if cid.starts_with("course-v3:") {
            return Err(EngineError::new(
                "unsupported_course",
                "v0.1 仅支持 course-v2；course-v3 尚未适配",
            ));
        }
        Ok(())
    }

    async fn session_status(&self, sid: &str) -> Value {
        let slot = self.slot(sid).await;
        let app = slot.app.read().await;
        match app.as_ref() {
            Some(app) => {
                let s = app.session.read().await.clone();
                json!({
                    "session_id": sid,
                    "logged_in": s.ready(),
                    "open_id": s.open_id,
                    "name": s.name,
                    "school": s.school,
                    "user_agent": app.http.ua(),
                })
            }
            None => json!({"session_id": sid, "logged_in": false}),
        }
    }

    async fn login(self: &Arc<Self>, sid: &str, params: Value) -> EngineResult {
        let mut cfg = self.config().await;
        let username = params
            .get("username")
            .and_then(Value::as_str)
            .unwrap_or(&cfg.account.username)
            .to_string();
        let password = params
            .get("password")
            .and_then(Value::as_str)
            .unwrap_or(&cfg.account.password)
            .to_string();
        if username.is_empty() || password.is_empty() {
            return Err(EngineError::new("bad_params", "缺少账号或密码"));
        }
        if let Some(save_cookie) = params.get("save_cookie") {
            match save_cookie.as_bool() {
                Some(false) => cfg.cookie_file = None,
                Some(true) => {}
                None => return Err(EngineError::new("bad_params", "save_cookie 必须为布尔值")),
            }
        }
        let app = App::fresh(cfg, sid)?;
        let session: Session =
            crate::auth::login(&app.http, &Credentials { username, password }).await?;
        let summary = json!({"session_id": sid, "open_id": session.open_id, "name": session.name, "school": session.school});
        *app.session.write().await = session;
        self.replace_session_app(sid, app).await;
        Ok(summary)
    }

    async fn import_cookies(self: &Arc<Self>, sid: &str, params: Value) -> EngineResult {
        let path = param_str(&params, "path")?;
        let app = App::fresh(self.config().await, sid)?;
        let n = app.http.import_cookies(&path).await?;
        if n == 0 {
            return Err(EngineError::new(
                "bad_params",
                "文件中没有可导入的 U校园 Cookie",
            ));
        }
        let Some(s) = crate::auth::restore(&app.http).await? else {
            return Err(EngineError::new(
                "unauthorized",
                "Cookie 已导入但未识别到登录态",
            ));
        };
        let out = json!({"session_id": sid, "imported": n, "name": s.name, "open_id": s.open_id});
        app.http.save_cookies()?;
        *app.session.write().await = s;
        self.replace_session_app(sid, app).await;
        Ok(out)
    }

    async fn prepare(self: &Arc<Self>, sid: &str, params: Value) -> EngineResult {
        let cid = param_str(&params, "course_instance_id")?;
        let task_id = param_str(&params, "task_id")?;
        let app = self.app(sid).await?;
        let kind = kind_of(&app, &cid, &task_id).await?;
        let unit = unit_param(&app, &params, &cid, &task_id).await;
        let mut answers = crate::answer::fetch_answer(&app.http, &cid, &task_id, &unit).await?;
        crate::runner::maybe_ai_text(&app, &cid, &task_id, kind, &mut answers).await?;
        let oid = app.open_id().await;
        let prepared = crate::fill::prepare(kind, &task_id, &cid, &oid, &answers)?;
        let complete = prepared.complete();
        app.store_prepared(prepared.clone()).await;
        Ok(json!({
            "complete": complete,
            "blanks": prepared.blanks,
            "needs": prepared.needs,
            "payload": prepared.body(),
            "answers": answers,
            "engine": crate::model::engine_of(&cid).0,
        }))
    }

    async fn submit(self: &Arc<Self>, sid: &str, params: Value) -> EngineResult {
        let task_id = param_str(&params, "task_id")?;
        let app = self.app(sid).await?;
        let dry = params
            .get("dry_run")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let prepared = match app.take_prepared(&task_id).await {
            Some(p) => p,
            None => {
                let cid = param_str(&params, "course_instance_id")?;
                let kind = kind_of(&app, &cid, &task_id).await?;
                let unit = unit_param(&app, &params, &cid, &task_id).await;
                let mut answers =
                    crate::answer::fetch_answer(&app.http, &cid, &task_id, &unit).await?;
                crate::runner::maybe_ai_text(&app, &cid, &task_id, kind, &mut answers).await?;
                let oid = app.open_id().await;
                crate::fill::prepare(kind, &task_id, &cid, &oid, &answers)?
            }
        };
        self.check_course(&prepared.course_id)?;
        if dry {
            return Ok(json!({"dry_run": true, "payload": prepared.body()}));
        }
        let result = crate::submit::submit(&app.http, &prepared).await?;
        Ok(serde_json::to_value(result).unwrap_or_default())
    }

    async fn run(self: &Arc<Self>, sid: &str, params: Value) -> EngineResult {
        let cid = param_str(&params, "course_instance_id")?;
        let dry = params
            .get("dry_run")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let app = self.app(sid).await?;
        let max = params.get("max_tasks").and_then(Value::as_u64).unwrap_or(0) as usize;
        let mut only = string_list(&params, "task_ids").unwrap_or_default();
        if let Some(one) = params.get("task_id").and_then(Value::as_str) {
            only.push(one.to_string());
        }
        let units = string_list(&params, "units").unwrap_or_default();
        let slot = self.slot(sid).await;
        app.clear_stop();
        *slot.run_state.write().await = RunState::Running;
        let redo_completed = params
            .get("redo_completed")
            .and_then(Value::as_bool)
            .unwrap_or(app.cfg.scope.redo_completed);
        let skip_expired = params
            .get("skip_expired")
            .and_then(Value::as_bool)
            .unwrap_or(app.cfg.answers.skip_expired);
        let result = crate::runner::run(
            &app,
            &cid,
            dry,
            max,
            only,
            units,
            redo_completed,
            skip_expired,
        )
        .await;
        *slot.run_state.write().await = match &result {
            Ok(_) => RunState::Finished,
            Err(e) if e.is::<crate::http::RateLimited>() => RunState::Paused,
            Err(_) => RunState::Failed,
        };
        let stats = app.stats().await;
        match result {
            Ok(summary) => Ok(json!({"session_id": sid, "stats": stats, "summary": summary})),
            Err(e) => Err(EngineError::from(e)),
        }
    }

    async fn keepalive_start(self: &Arc<Self>, sid: &str, params: Value) -> EngineResult {
        let app = self.app(sid).await?;
        let slot = self.slot(sid).await;
        if slot.keepalive_on.swap(true, Ordering::SeqCst) {
            return Ok(json!({"session_id": sid, "running": true}));
        }
        let seconds = params
            .get("seconds")
            .and_then(Value::as_u64)
            .unwrap_or(self.config().await.study.keepalive_secs)
            .max(10);
        let sid_owned = sid.to_string();
        let handle = tokio::spawn(async move {
            let mut failures = 0u32;
            loop {
                let url = crate::api::user_info(&app.http);
                match app.http.get_json(&url).await {
                    Ok(v) if v.pointer("/value/userInfo").is_some() => failures = 0,
                    _ => failures = failures.saturating_add(1),
                }
                eprintln!("keepalive[{}] failures={failures}", sid_owned);
                tokio::time::sleep(std::time::Duration::from_secs(seconds)).await;
            }
        });
        *slot.keepalive.lock().await = Some(handle);
        Ok(json!({"session_id": sid, "running": true, "seconds": seconds}))
    }

    async fn keepalive_stop(&self, sid: &str) -> EngineResult {
        let slot = self.slot(sid).await;
        slot.keepalive_on.store(false, Ordering::SeqCst);
        if let Some(handle) = slot.keepalive.lock().await.take() {
            handle.abort();
        }
        Ok(json!({"session_id": sid, "running": false}))
    }

    async fn keepalive_status(&self, sid: &str) -> EngineResult {
        let slot = self.slot(sid).await;
        Ok(json!({"session_id": sid, "running": slot.keepalive_on.load(Ordering::SeqCst)}))
    }

    async fn redacted_config(&self) -> Value {
        let c = self.config.read().await;
        let mut v = serde_json::to_value(&*c).unwrap_or_default();
        if let Some(p) = v.get_mut("account").and_then(|a| a.get_mut("password")) {
            *p = json!("***");
        }
        if let Some(key) = v.pointer_mut("/ai/api_key") {
            *key = json!("***");
        }
        v
    }

    async fn config_set(&self, params: Value) -> EngineResult {
        let patch = params
            .get("patch")
            .cloned()
            .filter(Value::is_object)
            .ok_or_else(|| EngineError::new("bad_params", "缺少 patch"))?;
        let mut cfg = self.config.write().await;
        let mut base = serde_json::to_value(&*cfg).unwrap_or_default();
        merge(&mut base, patch);
        *cfg = serde_json::from_value(base)
            .map_err(|e| EngineError::new("bad_params", format!("配置不合法: {e}")))?;
        drop(cfg);
        Ok(self.redacted_config().await)
    }
}

pub fn session_cookie_file(base: Option<&str>, sid: &str) -> Option<String> {
    let base = base?;
    if sid == "default" {
        return Some(base.to_string());
    }
    let path = std::path::Path::new(base);
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("json");
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("cookies");
    let parent = path.parent().unwrap_or_else(|| std::path::Path::new(""));
    Some(
        parent
            .join(format!("{stem}-{sid}.{ext}"))
            .to_string_lossy()
            .into_owned(),
    )
}

fn session_id(params: &Value) -> EngineResult<String> {
    let sid = params
        .get("session_id")
        .and_then(Value::as_str)
        .unwrap_or("default");
    if sid.is_empty()
        || sid.len() > 40
        || !sid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(EngineError::new(
            "bad_params",
            "session_id 只能是 1-40 位字母、数字、- 或 _",
        ));
    }
    Ok(sid.to_string())
}

fn param_str(params: &Value, key: &str) -> EngineResult<String> {
    params
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .ok_or_else(|| EngineError::new("bad_params", format!("缺少 {key}")))
}

fn string_list(params: &Value, key: &str) -> Option<Vec<String>> {
    params.get(key).and_then(Value::as_array).map(|items| {
        items
            .iter()
            .filter_map(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect()
    })
}

async fn kind_of(app: &App, cid: &str, task_id: &str) -> EngineResult<crate::model::TaskKind> {
    let nodes = crate::catalog::fetch_tree(&app.http, cid).await?;
    nodes
        .iter()
        .find(|n| n.id == task_id)
        .map(|n| {
            n.base
                .split(',')
                .map(|b| crate::model::TaskKind::from_base(b.trim()))
                .find(|k| *k != crate::model::TaskKind::Unknown)
                .unwrap_or(crate::model::TaskKind::Unknown)
        })
        .ok_or_else(|| EngineError::new("not_found", "任务不存在于课程树"))
}

fn merge(base: &mut Value, patch: Value) {
    match (base, patch) {
        (Value::Object(b), Value::Object(p)) => {
            for (k, v) in p {
                merge(b.entry(k).or_insert(Value::Null), v);
            }
        }
        (b, p) => *b = p,
    }
}

pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

async fn unit_param(app: &App, params: &Value, course_id: &str, task_id: &str) -> String {
    if let Some(u) = params.get("unit_id").and_then(Value::as_str) {
        return u.to_string();
    }
    crate::catalog::find_unit(&app.http, course_id, task_id)
        .await
        .unwrap_or_default()
}
