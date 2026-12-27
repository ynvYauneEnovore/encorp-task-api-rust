ALTER TABLE notifications
  MODIFY COLUMN created_at timestamp NOT NULL DEFAULT current_timestamp(),
  ADD KEY idx_notifications_recent (recipient_staff_id, created_at),
  ADD CONSTRAINT fk_notifications_recipient FOREIGN KEY (recipient_staff_id) REFERENCES staff (id) ON DELETE CASCADE,
  ADD CONSTRAINT fk_notifications_task FOREIGN KEY (task_id) REFERENCES tasks (id) ON DELETE SET NULL;
ALTER TABLE notification_cursors
  MODIFY COLUMN seen_at timestamp NOT NULL DEFAULT current_timestamp(),
  ADD CONSTRAINT fk_notification_cursors_staff FOREIGN KEY (staff_id) REFERENCES staff (id) ON DELETE CASCADE;
