//! Per-session state: HTTP client, session, stop flag, stats, journal.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::Result;
use tokio::sync::{Mutex, RwLock};

use crate::auth::Session;
use crate::engine::{Config, session_cookie_file};
use crate::http::Http;
use crate::runner::RunStats;

pub struct App {
    pub id: String,
    pub http: Arc<Http>,
    pub session: RwLock<Session>,
    pub cfg: Config,
    stop: AtomicBool,
    stats: Mutex<RunStats>,
    last_prepared: Mutex<Option<(String, crate::fill::Prepared)>>,
}

impl App {
    pub async fn new(cfg: Config, id: &str) -> Result<Arc<Self>> {
        let cookie_file = session_cookie_file(cfg.cookie_file.as_deref(), id);
        let http = Http::new(&cfg.http, cookie_file, &cfg.hosts)?;
        Ok(Self::with_http(cfg, id, http))
    }

    pub(crate) fn fresh(cfg: Config, id: &str) -> Result<Arc<Self>> {
        let cookie_file = session_cookie_file(cfg.cookie_file.as_deref(), id);
        let http = Http::fresh(&cfg.http, cookie_file, &cfg.hosts)?;
        Ok(Self::with_http(cfg, id, http))
    }

    fn with_http(cfg: Config, id: &str, http: Http) -> Arc<Self> {
        Arc::new(Self {
            id: id.to_string(),
            http: Arc::new(http),
            session: RwLock::new(Session::default()),
            cfg,
            stop: AtomicBool::new(false),
            stats: Mutex::new(RunStats::default()),
            last_prepared: Mutex::new(None),
        })
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    pub fn stopping(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    pub fn clear_stop(&self) {
        self.stop.store(false, Ordering::SeqCst);
    }

    pub async fn stats(&self) -> RunStats {
        self.stats.lock().await.clone()
    }

    pub async fn bump<F: FnOnce(&mut RunStats)>(&self, f: F) {
        let mut guard = self.stats.lock().await;
        f(&mut guard);
    }

    pub fn journal(&self, line: serde_json::Value) {
        use std::io::Write;
        let _ = std::fs::create_dir_all("run");
        let path = if self.id == "default" {
            "run/journal.jsonl".to_string()
        } else {
            format!("run/journal-{}.jsonl", self.id)
        };
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        {
            let _ = writeln!(f, "{line}");
        }
    }

    pub async fn store_prepared(&self, prepared: crate::fill::Prepared) {
        *self.last_prepared.lock().await = Some((prepared.task_id.clone(), prepared));
    }

    pub async fn take_prepared(&self, task_id: &str) -> Option<crate::fill::Prepared> {
        let mut guard = self.last_prepared.lock().await;
        match guard.as_ref() {
            Some((id, _)) if id == task_id => guard.take().map(|(_, p)| p),
            _ => None,
        }
    }

    pub async fn open_id(&self) -> String {
        self.session.read().await.open_id.clone()
    }

    pub async fn app_user_id(&self) -> String {
        self.session.read().await.app_user_id.clone()
    }

    pub async fn sso_id(&self) -> String {
        self.session.read().await.sso_id.clone()
    }

    pub async fn jwt(&self) -> String {
        self.session.read().await.jwt.clone()
    }

    pub async fn ensure_session(&self) -> Result<()> {
        let s = self.session.read().await.clone();
        if s.ready() {
            self.http.set_open_id(s.open_id).await;
            Ok(())
        } else if let Some(s) = crate::auth::restore(&self.http).await? {
            *self.session.write().await = s;
            Ok(())
        } else {
            anyhow::bail!(
                "未登录：先运行 unipus-pilot login（配置账号密码），或调用 login/import_cookies"
            )
        }
    }
}
