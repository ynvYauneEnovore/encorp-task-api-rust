-- Una clave no se repite entre los proyectos vigentes de una organización.
-- La columna queda en NULL al eliminar el proyecto y así libera la clave.
ALTER TABLE projects
  MODIFY COLUMN status enum('ACTIVE','ON_HOLD','COMPLETED') NOT NULL DEFAULT 'ACTIVE',
  ADD COLUMN active_key varchar(20) GENERATED ALWAYS AS (IF(deleted_at IS NULL, key_code, NULL)) VIRTUAL,
  ADD UNIQUE KEY uq_projects_tenant_key (tenant_id, active_key);
