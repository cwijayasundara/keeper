use keeper_core::db::Db;
use keeper_core::model::ChatMessage;
use keeper_core::store::memory;
use sqlx::Row;

fn digest_section(title: &str, lines: Vec<String>) -> String {
    let mut s = format!("## {title}\n");
    if lines.is_empty() {
        s.push_str("(none)\n");
    } else {
        for l in lines {
            s.push_str("- ");
            s.push_str(&l);
            s.push('\n');
        }
    }
    s.push('\n');
    s
}

/// System prompt for a dream run: curation instructions + all memory files + activity digest
/// since the previous dream run.
pub async fn dream_prompt(db: &Db, now_ms: i64) -> anyhow::Result<String> {
    let mut out = String::new();
    out.push_str(
        "You are Keeper in a dreaming run: consolidate your memory.\n\
         Review your memory files, the recent activity digest and the user feedback below. Merge duplicates, delete stale entries, record recurring feedback, and keep the index current.\n\
         Feedback (edited memory files, acted-on or dismissed messages, denied approvals) is the user correcting you: fold the lessons into notes.md and task files and stop repeating corrected mistakes.\n\
         You may only use write_memory and delete_memory. Do not message the user; reply with an empty message when done.\n\n",
    );
    out.push_str(&format!("Current time (unix ms): {now_ms}\n\n"));
    out.push_str("# Memory files\n");
    for meta in memory::list(db).await? {
        if let Some(f) = memory::get(db, &meta.path).await? {
            out.push_str(&format!("## {}\n{}\n\n", f.path, f.content));
        }
    }

    let prev: Option<i64> =
        sqlx::query_scalar("SELECT started_at FROM runs WHERE trigger='dream' AND status != 'running' ORDER BY started_at DESC LIMIT 1")
            .fetch_optional(db)
            .await?;
    let since = prev.unwrap_or(0);

    let run_rows = sqlx::query(
        "SELECT trigger, status, outcome, error FROM runs WHERE started_at > ? ORDER BY started_at DESC LIMIT 50",
    )
    .bind(since)
    .fetch_all(db)
    .await?;
    let run_lines: Vec<String> = run_rows
        .iter()
        .map(|r| {
            format!(
                "{} {}/{} {}",
                r.get::<String, _>("trigger"),
                r.get::<String, _>("status"),
                r.get::<Option<String>, _>("outcome")
                    .unwrap_or_else(|| "-".into()),
                r.get::<Option<String>, _>("error").unwrap_or_default()
            )
            .trim()
            .to_string()
        })
        .collect();

    let outbox_bodies: Vec<String> = sqlx::query_scalar(
        "SELECT body FROM outbox WHERE created_at > ? ORDER BY id DESC LIMIT 50",
    )
    .bind(since)
    .fetch_all(db)
    .await?;

    let appr_rows = sqlx::query(
        "SELECT tool, status FROM approvals WHERE created_at > ? ORDER BY created_at DESC LIMIT 50",
    )
    .bind(since)
    .fetch_all(db)
    .await?;
    let appr_lines: Vec<String> = appr_rows
        .iter()
        .map(|r| {
            format!(
                "{} {}",
                r.get::<String, _>("tool"),
                r.get::<String, _>("status")
            )
        })
        .collect();

    let msg_rows: Vec<String> = sqlx::query_scalar(
        "SELECT content FROM messages WHERE role='user' AND created_at > ? ORDER BY id DESC LIMIT 10",
    )
    .bind(since)
    .fetch_all(db)
    .await?;
    let msg_lines: Vec<String> = msg_rows
        .iter()
        .filter_map(|c| serde_json::from_str::<ChatMessage>(c).ok())
        .map(|m| m.content)
        .collect();

    let feedback_rows = crate::store::feedback::list_since(db, since, 30).await?;
    let feedback_lines: Vec<String> = feedback_rows
        .iter()
        .map(|f| {
            let detail = f
                .detail
                .as_deref()
                .unwrap_or("")
                .chars()
                .take(240)
                .collect::<String>();
            format!(
                "[{}] {}{} — {}",
                f.kind,
                f.target.as_deref().unwrap_or(""),
                f.actor
                    .as_deref()
                    .map(|a| format!(" by {a}"))
                    .unwrap_or_default(),
                detail
            )
        })
        .collect();

    out.push_str("# Activity since last dream\n");
    out.push_str(&digest_section("Runs", run_lines));
    out.push_str(&digest_section("Outbox messages", outbox_bodies));
    out.push_str(&digest_section("Approvals", appr_lines));
    out.push_str(&digest_section("Recent user messages", msg_lines));
    out.push_str(&digest_section("Recent user feedback", feedback_lines));
    Ok(out)
}
