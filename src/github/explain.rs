use super::commit::PushedCommit;
use crate::{
    access::Actor,
    id::Id,
    state::AppState,
    tasks::{self, Task},
};

/// Commit ya registrado que espera su explicación.
pub struct Pending {
    pub actor: Actor,
    pub repository_id: Id,
    pub repository: String,
    pub commit: PushedCommit,
    /// Tarea que creó.
    pub task: Option<Task>,
}

/// Lo hace después de responder: GitHub espera como máximo 10 segundos.
pub fn in_background(state: &AppState, pending: Vec<Pending>) {
    if pending.is_empty() || !state.ai.enabled() {
        return;
    }
    let state = state.clone();
    tokio::spawn(async move {
        for item in pending {
            if let Err(error) = explain(&state, &item).await {
                tracing::warn!(%error, commit = item.commit.short_id(), "no se guardó la explicación");
            }
        }
    });
}

async fn explain(state: &AppState, item: &Pending) -> sqlx::Result<()> {
    let commit = &item.commit;
    let message: String = commit.message.chars().take(2000).collect();
    let files: Vec<&str> = [&commit.added, &commit.modified, &commit.removed]
        .into_iter()
        .flatten()
        .take(40)
        .map(String::as_str)
        .collect();
    let input = format!(
        "Repositorio: {}\nCommit: {message}\nArchivos: {}",
        item.repository,
        files.join(", ")
    );
    let reference = format!("{}@{}", item.repository, commit.short_id());
    let tenant = item.actor.tenant_id;
    let Some(text) = state
        .ai
        .explain(&state.db, tenant, &reference, &input)
        .await
    else {
        return Ok(());
    };
    sqlx::query(
        "UPDATE github_push_events SET summary_es = ? WHERE repository_id = ? AND commit_id = ?",
    )
    .bind(&text.summary)
    .bind(item.repository_id)
    .bind(&commit.id)
    .execute(&state.db)
    .await?;
    let Some(task) = &item.task else {
        return Ok(());
    };
    // Si alguien ya la editó, se respeta lo que escribió.
    let changed = sqlx::query(
        "UPDATE tasks SET title = ?, description = CONCAT(?, description)
         WHERE id = ? AND BINARY title = BINARY ? AND BINARY description = BINARY ? AND deleted_at IS NULL",
    )
    .bind(&text.title)
    .bind(format!("## Qué cambió\n\n{}\n\n## What changed\n\n{}\n\n", text.es, text.en))
    .bind(task.id)
    .bind(&task.title)
    .bind(&task.description)
    .execute(&state.db)
    .await?
    .rows_affected();
    if changed > 0 {
        let fields = ["title", "description"];
        tasks::announce(
            state,
            &item.actor,
            "task_updated",
            task.id,
            task.project_id,
            "updated",
            &fields,
        )
        .await;
    }
    Ok(())
}
