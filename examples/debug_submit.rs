#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cfg: unipus_pilot::engine::Config = std::fs::read_to_string("config.toml")
        .ok()
        .and_then(|s| toml::from_str(&s).ok())
        .unwrap_or_default();
    let engine = std::sync::Arc::new(unipus_pilot::engine::Engine::new(cfg));
    let app = engine.app("default").await?;
    let course = "course-v2:758cf954f0028fd+nhce_4_vls_3+20240205";
    let task = "7255c11090e224d";
    let unit = "740bf44f0002750";
    let mut answers = unipus_pilot::answer::fetch_answer(&app.http, course, task, unit).await?;
    unipus_pilot::runner::maybe_ai_text(
        &app,
        course,
        task,
        unipus_pilot::model::TaskKind::OralPersonalState,
        &mut answers,
    )
    .await?;
    let mut p = unipus_pilot::fill::prepare(
        unipus_pilot::model::TaskKind::OralPersonalState,
        task,
        course,
        &app.open_id().await,
        &answers,
    )?;
    unipus_pilot::runner::enrich_media(
        &app,
        &unipus_pilot::model::Task {
            id: task.into(),
            course_id: course.into(),
            unit_id: unit.into(),
            name: "".into(),
            kind: unipus_pilot::model::TaskKind::OralPersonalState,
            base: "".into(),
            question_count: 1,
            external_node_id: "".into(),
            required: true,
            start_time: None,
            end_time: None,
            duration: 0,
            finished: false,
            status: unipus_pilot::model::ChapterStatus::Open,
            finish_progress: 0.0,
            score: 0.0,
        },
        &answers,
        &mut p,
    )
    .await?;
    println!("{}", serde_json::to_string_pretty(&p.body())?);
    let r = unipus_pilot::submit::submit(&app.http, &p).await?;
    println!("RESULT {r:?}");
    Ok(())
}
