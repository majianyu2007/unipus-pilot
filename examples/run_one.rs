#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut cfg: unipus_pilot::engine::Config = std::fs::read_to_string("config.toml")
        .ok()
        .and_then(|s| toml::from_str(&s).ok())
        .unwrap_or_default();
    cfg.pace.calibrate_duration = false;
    cfg.pace.task_dwell_min_secs = 1;
    cfg.pace.task_dwell_max_secs = 1;
    cfg.pace.between_tasks_min_secs = 0;
    cfg.pace.between_tasks_max_secs = 0;
    let engine = std::sync::Arc::new(unipus_pilot::engine::Engine::new(cfg));
    let app = engine.app("default").await?;
    let out = unipus_pilot::runner::run(
        &app,
        "course-v2:758cf954f0028fd+nhce_4_vls_3+20240205",
        false,
        1,
        vec!["7255c11090e224d".into()],
        vec![],
        true,
        false,
    )
    .await?;
    println!("{out}");
    Ok(())
}
