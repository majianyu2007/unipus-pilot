//! CLI progress goes to stderr so stdout remains protocol-only.

pub fn task_start(index: usize, total: usize, task_id: &str, name: &str) {
    eprintln!("[{index}/{total}] {task_id} {name}");
}

pub fn task_done(index: usize, score: Option<f64>, note: &str) {
    match score {
        Some(s) => eprintln!("  [{index}] done score={s:.1} {note}"),
        None => eprintln!("  [{index}] done {note}"),
    }
}

pub fn task_skip(index: usize, reason: &str) {
    eprintln!("  skip {index}: {reason}");
}

pub fn task_fail(index: usize, reason: &str) {
    eprintln!("  fail {index}: {reason}");
}
