ALTER TABLE work_sessions MODIFY COLUMN start_time timestamp NOT NULL DEFAULT current_timestamp();
ALTER TABLE task_comments MODIFY COLUMN created_at timestamp NOT NULL DEFAULT current_timestamp();
ALTER TABLE task_attachments
  MODIFY COLUMN created_at timestamp NOT NULL DEFAULT current_timestamp(),
  ADD CONSTRAINT fk_task_attachments_uploader FOREIGN KEY (uploader_membership_id) REFERENCES memberships (id) ON DELETE CASCADE;
