-- Los avisos solo van a teléfonos vinculados a una persona. Los anónimos se conservan
-- y vuelven a recibir avisos cuando alguien inicia sesión en ellos.
UPDATE mobile_push_devices d LEFT JOIN staff s ON s.id = d.staff_id SET d.staff_id = NULL WHERE s.id IS NULL;
ALTER TABLE mobile_push_devices
  ADD CONSTRAINT fk_mobile_push_staff FOREIGN KEY (staff_id) REFERENCES staff (id) ON DELETE CASCADE;
