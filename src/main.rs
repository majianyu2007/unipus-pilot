use std::io::{BufRead, Write};
use std::path::PathBuf;

use clap::{Parser, Subcommand};
use serde_json::json;
use unipus_pilot::engine::{Config, Engine};

#[derive(Parser)]
#[command(name = "unipus-pilot", version, about = "U校园 course-v2 自动作答 CLI")]
struct Cli {
    /// 配置文件路径
    #[arg(long, global = true, default_value = "config.toml")]
    config: PathBuf,

    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// 以 MCP stdio server 运行
    Mcp,
    /// 以行式 JSON API 运行：输入 {"tool":..,"params":..}，输出 {"ok":..}
    Api,
    /// 启动本机 HTTP API（需设置 UNIPUS_HTTP_TOKEN）
    Http {
        #[arg(long, default_value_t = 8765)]
        port: u16,
    },
    /// 交互登录
    Login,
    /// 列出课程
    Courses,
    /// 生成任务计划
    Plan {
        #[arg(long)]
        course: String,
    },
    /// 执行课程
    Run {
        #[arg(long)]
        course: String,
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        max_tasks: Option<usize>,
        #[arg(long)]
        redo: bool,
        #[arg(long)]
        include_expired: bool,
        #[arg(long, value_delimiter = ',')]
        task_ids: Vec<String>,
    },
    /// 扫描全部课程并完成开放任务
    Auto {
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        max_tasks: Option<usize>,
        #[arg(long)]
        redo: bool,
        #[arg(long)]
        include_expired: bool,
    },
    /// 运行状态
    Status,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let cfg = load_config(&cli.config);
    let engine = std::sync::Arc::new(Engine::new(cfg));

    match cli.cmd {
        Cmd::Mcp => unipus_pilot::mcp::run_stdio(engine.clone()).await?,
        Cmd::Api => run_json_api(engine.clone()).await?,
        Cmd::Http { port } => {
            let token = std::env::var("UNIPUS_HTTP_TOKEN")
                .map_err(|_| anyhow::anyhow!("请先设置 UNIPUS_HTTP_TOKEN"))?;
            let listener =
                tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).await?;
            unipus_pilot::local_api::serve(listener, engine.clone(), &token).await?;
        }
        Cmd::Login => {
            let out = engine.dispatch("login", json!({})).await;
            print_json(&out);
        }
        Cmd::Courses => print_json(&engine.dispatch("list_courses", json!({})).await),
        Cmd::Plan { course } => print_json(
            &engine
                .dispatch("plan_course", json!({"course_instance_id": course}))
                .await,
        ),
        Cmd::Run {
            course,
            dry_run,
            max_tasks,
            redo,
            include_expired,
            task_ids,
        } => {
            let mut params = json!({
                "course_instance_id": course,
                "dry_run": dry_run,
                "redo_completed": redo,
                "skip_expired": !include_expired,
                "task_ids": task_ids
            });
            if let Some(n) = max_tasks {
                params["max_tasks"] = json!(n);
            }
            print_json(&engine.dispatch("run_course", params).await);
        }
        Cmd::Auto {
            dry_run,
            max_tasks,
            redo,
            include_expired,
        } => auto(&engine, dry_run, max_tasks, redo, include_expired).await,
        Cmd::Status => print_json(&engine.dispatch("run_status", json!({})).await),
    }
    Ok(())
}

async fn auto(
    engine: &std::sync::Arc<Engine>,
    dry_run: bool,
    max_tasks: Option<usize>,
    redo: bool,
    include_expired: bool,
) {
    let courses = match engine.dispatch("list_courses", json!({})).await {
        Ok(v) => v,
        Err(e) => return print_json(&e),
    };
    let empty = Vec::new();
    let courses = courses["courses"].as_array().unwrap_or(&empty);
    let mut reports = Vec::new();
    for course in courses {
        let Some(resource) = course["resources"].as_array().and_then(|r| r.first()) else {
            continue;
        };
        let cid = resource["instance_id"].as_str().unwrap_or("");
        let name = course["name"].as_str().unwrap_or(cid);
        let plan = engine
            .dispatch(
                "plan_course",
                json!({
                    "course_instance_id": cid,
                    "redo_completed": redo,
                    "skip_expired": !include_expired
                }),
            )
            .await;
        let tasks = plan
            .as_ref()
            .ok()
            .and_then(|v| v["tasks"].as_array())
            .map(Vec::len)
            .unwrap_or(0);
        if tasks == 0 {
            reports.push(json!({"course": name, "tasks": 0}));
            continue;
        }
        let mut params = json!({
            "course_instance_id": cid,
            "dry_run": dry_run,
            "redo_completed": redo,
            "skip_expired": !include_expired
        });
        if let Some(n) = max_tasks {
            params["max_tasks"] = json!(n);
        }
        let result = engine.dispatch("run_course", params).await;
        reports.push(json!({"course": name, "tasks": tasks, "result": result}));
    }
    print_json(&json!({"courses": reports}));
}

fn load_config(path: &PathBuf) -> Config {
    let mut cfg = std::fs::read_to_string(path)
        .ok()
        .and_then(|s| toml::from_str::<Config>(&s).ok())
        .unwrap_or_default();

    if let Ok(v) = std::env::var("UNIPUS_USERNAME") {
        cfg.account.username = v;
    }
    if let Ok(v) = std::env::var("UNIPUS_PASSWORD") {
        cfg.account.password = v;
    }
    cfg
}

fn print_json<T: serde::Serialize>(value: &T) {
    println!(
        "{}",
        serde_json::to_string_pretty(value).unwrap_or_default()
    );
}

/// Line-oriented API: one request per line, one response per line.
/// Kept framing-free so shell/agent clients do not need HTTP.
async fn run_json_api(engine: std::sync::Arc<Engine>) -> std::io::Result<()> {
    let stdin = std::io::stdin();
    let mut reader = std::io::BufReader::new(stdin.lock());
    let mut out = std::io::stdout().lock();
    let mut line = String::new();

    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<serde_json::Value>(line.trim()) {
            Ok(req) => {
                let tool = req.get("tool").and_then(|v| v.as_str()).unwrap_or("");
                let params = req.get("params").cloned().unwrap_or(json!({}));
                match engine.dispatch(tool, params).await {
                    Ok(result) => json!({"ok": true, "result": result}),
                    Err(e) => json!({"ok": false, "error": {"code": e.code, "message": e.message}}),
                }
            }
            Err(e) => json!({"ok": false, "error": {"code": "bad_json", "message": e.to_string()}}),
        };
        writeln!(out, "{}", serde_json::to_string(&reply).unwrap_or_default())?;
        out.flush()?;
    }
    Ok(())
}
