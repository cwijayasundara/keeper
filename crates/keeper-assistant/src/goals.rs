//! Goal-oriented metrics: deterministic, database-computed scores the model cannot forge.
use crate::store::goals as store;
use keeper_core::db::Db;

#[derive(Clone, Copy, Debug)]
pub struct MetricDef {
    pub key: &'static str,
    pub description: &'static str,
    pub unit: &'static str,
    pub default_comparison: &'static str,
}

pub const METRICS: &[MetricDef] = &[
    MetricDef {
        key: "commitments_tracked",
        description: "Open commitment task files in memory (tasks/*.md)",
        unit: "count",
        default_comparison: "gte",
    },
    MetricDef {
        key: "quiet_ratio",
        description: "Share of runs that stayed silent (quiet / (quiet + messaged))",
        unit: "ratio 0..1",
        default_comparison: "gte",
    },
    MetricDef {
        key: "approval_acceptance_rate",
        description: "Approved / decided tool approvals",
        unit: "ratio 0..1",
        default_comparison: "gte",
    },
    MetricDef {
        key: "messages_delivered",
        description: "Proactive messages delivered to the user",
        unit: "count",
        default_comparison: "gte",
    },
    MetricDef {
        key: "acted_on_ratio",
        description: "User feedback on delivered messages: acted / (acted + dismissed)",
        unit: "ratio 0..1",
        default_comparison: "gte",
    },
    MetricDef {
        key: "runs_completed",
        description: "Runs that finished successfully",
        unit: "count",
        default_comparison: "gte",
    },
];

pub fn metric_def(key: &str) -> Option<&'static MetricDef> {
    METRICS.iter().find(|m| m.key == key)
}

/// Compute a metric from the database. This is the only source of truth for goal progress:
/// the model records snapshots of these values but can never set the number itself.
async fn count_rows(db: &Db, sql: &'static str) -> anyhow::Result<f64> {
    let n: i64 = sqlx::query_scalar(sql).fetch_one(db).await?;
    Ok(n as f64)
}

/// Compute a metric from the database. This is the only source of truth for goal progress:
/// the model records snapshots of these values but can never set the number itself.
pub async fn compute_metric(db: &Db, key: &str, _now_ms: i64) -> anyhow::Result<f64> {
    match key {
        "commitments_tracked" => {
            count_rows(
                db,
                "SELECT COUNT(*) FROM memory_files WHERE path LIKE 'tasks/%'",
            )
            .await
        }
        "quiet_ratio" => {
            let quiet = count_rows(
                db,
                "SELECT COUNT(*) FROM runs WHERE outcome='quiet' AND status='done'",
            )
            .await?;
            let messaged = count_rows(
                db,
                "SELECT COUNT(*) FROM runs WHERE outcome='messaged' AND status='done'",
            )
            .await?;
            Ok(if quiet + messaged > 0.0 {
                quiet / (quiet + messaged)
            } else {
                0.0
            })
        }
        "approval_acceptance_rate" => {
            let approved =
                count_rows(db, "SELECT COUNT(*) FROM approvals WHERE status='approved'").await?;
            let denied =
                count_rows(db, "SELECT COUNT(*) FROM approvals WHERE status='denied'").await?;
            Ok(if approved + denied > 0.0 {
                approved / (approved + denied)
            } else {
                0.0
            })
        }
        "acted_on_ratio" => {
            let acted =
                count_rows(db, "SELECT COUNT(*) FROM outbox WHERE feedback='acted'").await?;
            let dismissed =
                count_rows(db, "SELECT COUNT(*) FROM outbox WHERE feedback='dismissed'").await?;
            Ok(if acted + dismissed > 0.0 {
                acted / (acted + dismissed)
            } else {
                0.0
            })
        }
        "messages_delivered" => {
            count_rows(db, "SELECT COUNT(*) FROM outbox WHERE status='delivered'").await
        }
        "runs_completed" => count_rows(db, "SELECT COUNT(*) FROM runs WHERE status='done'").await,
        other => anyhow::bail!("unknown metric: {other}"),
    }
}

pub fn is_on_track(value: f64, comparison: &str, target: f64) -> bool {
    match comparison {
        "lte" => value <= target,
        _ => value >= target,
    }
}

/// Compact block injected into the system prompt every run.
pub async fn goals_block(db: &Db, now_ms: i64) -> anyhow::Result<String> {
    let goals = store::list(db).await?;
    let active: Vec<_> = goals.into_iter().filter(|g| g.status == "active").collect();
    if active.is_empty() {
        return Ok("(no active goals)".into());
    }
    let mut out = String::new();
    for g in active {
        let current = compute_metric(db, &g.metric_key, now_ms)
            .await
            .unwrap_or(f64::NAN);
        let latest = store::latest_snapshot(db, &g.id).await?;
        let prev = {
            let snaps = store::snapshots(db, &g.id, 2).await?;
            if snaps.len() >= 2 {
                Some(snaps[1].value)
            } else {
                None
            }
        };
        let track = if is_on_track(current, &g.comparison, g.target) {
            "on track"
        } else {
            "OFF TRACK"
        };
        out.push_str(&format!(
            "- [{}] {} — metric `{}` = {:.3} (target {} {:.3}) → {}",
            &g.id[..8.min(g.id.len())],
            g.title,
            g.metric_key,
            current,
            g.comparison,
            g.target,
            track
        ));
        if let Some(l) = latest {
            if let Some(p) = prev {
                out.push_str(&format!("; last recorded {:.3} (was {:.3})", l.value, p));
            } else {
                out.push_str(&format!("; last recorded {:.3}", l.value));
            }
        } else {
            out.push_str("; no snapshot yet");
        }
        out.push('\n');
    }
    out.push_str(
        "Use list_goals, record_goal_progress, revise_plan and escalate to manage these goals.\n",
    );
    Ok(out)
}
