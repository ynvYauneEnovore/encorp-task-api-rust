-- El registro de IA se consulta por organización. Los anteriores quedan sin organización.
ALTER TABLE ai_logs
  ADD COLUMN tenant_id uuid NULL AFTER id,
  MODIFY COLUMN created_at timestamp NOT NULL DEFAULT current_timestamp(),
  ADD KEY idx_ai_logs_tenant (tenant_id, created_at),
  ADD CONSTRAINT fk_ai_logs_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id) ON DELETE CASCADE;
