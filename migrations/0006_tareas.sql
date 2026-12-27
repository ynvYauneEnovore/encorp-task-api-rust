-- Historial y adjuntos de tareas que ya no existen: se apartan, no se borran.
CREATE TABLE orphan_task_events AS
  SELECT e.* FROM task_events e LEFT JOIN tasks t ON t.id = e.task_id WHERE t.id IS NULL;
DELETE e FROM task_events e LEFT JOIN tasks t ON t.id = e.task_id WHERE t.id IS NULL;
CREATE TABLE orphan_task_attachments AS
  SELECT a.* FROM task_attachments a LEFT JOIN tasks t ON t.id = a.task_id WHERE t.id IS NULL;
DELETE a FROM task_attachments a LEFT JOIN tasks t ON t.id = a.task_id WHERE t.id IS NULL;

-- El número deja de ser global: cada proyecto sigue desde su último número usado
-- y las tareas existentes conservan el suyo, porque los commits lo citan.
ALTER TABLE projects ADD COLUMN last_task_number int NOT NULL DEFAULT 0;
UPDATE projects p
  SET p.last_task_number = COALESCE((SELECT MAX(t.sequence_num) FROM tasks t WHERE t.project_id = p.id), 0);

UPDATE tasks SET status = COALESCE(status, 'BACKLOG'), priority = COALESCE(priority, 'MEDIUM'), labels = COALESCE(labels, '[]');
UPDATE tasks t LEFT JOIN milestones m ON m.id = t.milestone_id SET t.milestone_id = NULL WHERE m.id IS NULL;
ALTER TABLE tasks
  MODIFY COLUMN sequence_num int NOT NULL,
  MODIFY COLUMN status enum('BACKLOG','TODO','IN_PROGRESS','TESTING','DONE') NOT NULL DEFAULT 'BACKLOG',
  MODIFY COLUMN priority enum('LOW','MEDIUM','HIGH','CRITICAL') NOT NULL DEFAULT 'MEDIUM',
  MODIFY COLUMN labels text NOT NULL DEFAULT '[]',
  DROP INDEX unique_sequence,
  ADD UNIQUE KEY uq_tasks_project_number (project_id, sequence_num),
  ADD KEY idx_tasks_tenant_created (tenant_id, created_at),
  ADD CONSTRAINT fk_tasks_milestone FOREIGN KEY (milestone_id) REFERENCES milestones (id) ON DELETE SET NULL;

ALTER TABLE milestones
  ADD CONSTRAINT fk_milestones_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id) ON DELETE CASCADE,
  ADD CONSTRAINT fk_milestones_project FOREIGN KEY (project_id) REFERENCES projects (id) ON DELETE CASCADE;
ALTER TABLE task_dependencies
  ADD CONSTRAINT fk_task_dependencies_task FOREIGN KEY (task_id) REFERENCES tasks (id) ON DELETE CASCADE,
  ADD CONSTRAINT fk_task_dependencies_blocker FOREIGN KEY (blocked_by_task_id) REFERENCES tasks (id) ON DELETE CASCADE;
ALTER TABLE task_events
  ADD CONSTRAINT fk_task_events_task FOREIGN KEY (task_id) REFERENCES tasks (id) ON DELETE CASCADE;
ALTER TABLE task_attachments
  ADD CONSTRAINT fk_task_attachments_task FOREIGN KEY (task_id) REFERENCES tasks (id) ON DELETE CASCADE;
