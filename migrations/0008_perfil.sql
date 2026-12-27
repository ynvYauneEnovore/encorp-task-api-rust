ALTER TABLE user_preferences
  ADD CONSTRAINT fk_user_preferences_staff FOREIGN KEY (staff_id) REFERENCES staff (id) ON DELETE CASCADE;
ALTER TABLE staff_avatars
  ADD CONSTRAINT fk_staff_avatars_staff FOREIGN KEY (staff_id) REFERENCES staff (id) ON DELETE CASCADE;
