-- La auditoría se consulta por organización. Los registros anteriores quedan sin organización.
ALTER TABLE audit_logs
  ADD COLUMN tenant_id uuid NULL AFTER id,
  ADD KEY idx_audit_tenant (tenant_id, created_at);
