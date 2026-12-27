-- La persona asignada, quien moderó y el mensaje de origen deben existir.
UPDATE web_contact_messages x LEFT JOIN staff s ON s.id = x.assigned_to SET x.assigned_to = NULL WHERE s.id IS NULL;
UPDATE web_comments x LEFT JOIN staff s ON s.id = x.moderated_by SET x.moderated_by = NULL WHERE s.id IS NULL;
UPDATE web_comments x LEFT JOIN web_comments p ON p.id = x.parent_id SET x.parent_id = NULL WHERE p.id IS NULL;
UPDATE web_sent_emails x LEFT JOIN web_contact_messages m ON m.id = x.message_id SET x.message_id = NULL WHERE m.id IS NULL;

ALTER TABLE web_contact_messages
  MODIFY COLUMN created_at timestamp NOT NULL DEFAULT current_timestamp(),
  ADD CONSTRAINT fk_web_contact_messages_staff FOREIGN KEY (assigned_to) REFERENCES staff (id) ON DELETE SET NULL;
ALTER TABLE web_comments
  MODIFY COLUMN created_at timestamp NOT NULL DEFAULT current_timestamp(),
  ADD CONSTRAINT fk_web_comments_parent FOREIGN KEY (parent_id) REFERENCES web_comments (id) ON DELETE CASCADE,
  ADD CONSTRAINT fk_web_comments_staff FOREIGN KEY (moderated_by) REFERENCES staff (id) ON DELETE SET NULL;
ALTER TABLE web_sent_emails
  MODIFY COLUMN created_at timestamp NOT NULL DEFAULT current_timestamp(),
  ADD CONSTRAINT fk_web_sent_emails_message FOREIGN KEY (message_id) REFERENCES web_contact_messages (id) ON DELETE SET NULL;
