#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cfg: unipus_pilot::engine::Config = std::fs::read_to_string("config.toml")
        .ok()
        .and_then(|s| toml::from_str(&s).ok())
        .unwrap_or_default();
    let engine = std::sync::Arc::new(unipus_pilot::engine::Engine::new(cfg));
    let app = engine.app("default").await?;
    let task = "7255c11090e224d";
    let course = "course-v2:758cf954f0028fd+nhce_4_vls_3+20240205";
    let unit = "740bf44f0002750";
    let answers = unipus_pilot::answer::fetch_answer(&app.http, course, task, unit).await?;
    for (i, q) in answers.questions.iter().enumerate() {
        println!(
            "Q{i} id={} type={} content={}",
            q.instance_id, q.reply_type, q.content
        );
        if let Some(a) = answers.answers.get(i) {
            println!("  blanks={} {:?}", a.answers.len(), a.answers);
        }
    }
    let open_id = app.open_id().await;
    let p = unipus_pilot::fill::prepare(
        unipus_pilot::model::TaskKind::BasicScoopContent,
        task,
        course,
        &open_id,
        &answers,
    )?;
    println!(
        "blanks={} needs={} body={}",
        p.blanks,
        p.needs,
        serde_json::to_string_pretty(&p.body)?
    );
    Ok(())
}
