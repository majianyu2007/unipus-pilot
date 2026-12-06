use unipus_pilot::engine::{Config, Engine};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cfg: Config = std::fs::read_to_string("config.toml")
        .ok()
        .and_then(|s| toml::from_str(&s).ok())
        .unwrap_or_default();
    let engine = std::sync::Arc::new(Engine::new(cfg));
    let out = engine.dispatch("list_courses", serde_json::json!({})).await;
    println!("{}", serde_json::to_string_pretty(&out)?);
    Ok(())
}
