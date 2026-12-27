-- Permite apagar, por repositorio, la creación de una tarea por cada commit.
ALTER TABLE repositories ADD COLUMN creates_tasks boolean NOT NULL DEFAULT 1;

UPDATE github_push_events g LEFT JOIN tasks t ON t.id = g.task_id SET g.task_id = NULL WHERE t.id IS NULL;
ALTER TABLE github_push_events
  MODIFY COLUMN task_id uuid DEFAULT NULL,
  MODIFY COLUMN created_at timestamp NOT NULL DEFAULT current_timestamp(),
  ADD KEY idx_github_push_events_recent (repository_id, created_at),
  ADD CONSTRAINT fk_github_push_events_task FOREIGN KEY (task_id) REFERENCES tasks (id) ON DELETE SET NULL;
