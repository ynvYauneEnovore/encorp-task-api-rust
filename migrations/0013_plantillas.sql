-- Fecha de inicio de la repetición (de ella salen todas las siguientes) y último día en que se creó la tarea.
ALTER TABLE task_templates
  ADD COLUMN starts_on date DEFAULT NULL AFTER recurrence,
  ADD COLUMN last_run date DEFAULT NULL AFTER next_run,
  MODIFY COLUMN created_at timestamp NOT NULL DEFAULT current_timestamp(),
  MODIFY COLUMN updated_at timestamp NOT NULL DEFAULT current_timestamp() ON UPDATE current_timestamp();
UPDATE task_templates SET starts_on = next_run WHERE recurrence <> 'NONE';

DELETE x FROM task_templates x LEFT JOIN projects p ON p.id = x.project_id WHERE p.id IS NULL;
UPDATE task_templates x LEFT JOIN memberships m ON m.id = x.assigned_membership_id
  SET x.assigned_membership_id = NULL WHERE m.id IS NULL;
ALTER TABLE task_templates
  ADD CONSTRAINT fk_task_templates_project FOREIGN KEY (project_id) REFERENCES projects (id) ON DELETE CASCADE,
  ADD CONSTRAINT fk_task_templates_assignee FOREIGN KEY (assigned_membership_id) REFERENCES memberships (id) ON DELETE SET NULL;
