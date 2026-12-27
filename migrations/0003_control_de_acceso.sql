-- Rol por organización: se agrega MANAGER y el rol pasa a ser obligatorio.
ALTER TABLE memberships
  MODIFY COLUMN role enum('ADMIN','MANAGER','USER','VIEWER') NOT NULL DEFAULT 'USER';

-- Permisos concedidos aparte del rol, por ejemplo web:write para quien redacta el blog.
CREATE TABLE membership_permissions (
  membership_id uuid NOT NULL,
  permission varchar(40) NOT NULL,
  created_at timestamp NOT NULL DEFAULT current_timestamp(),
  PRIMARY KEY (membership_id, permission),
  CONSTRAINT fk_membership_permissions_membership
    FOREIGN KEY (membership_id) REFERENCES memberships (id) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;
