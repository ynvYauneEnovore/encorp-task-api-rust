-- Esquema de producción a 2026-12-27, sin datos. Donde las tablas ya existen no hace nada;
-- en una base vacía (desarrollo y pruebas) las crea.
SET FOREIGN_KEY_CHECKS = 0;

CREATE TABLE IF NOT EXISTS `ai_logs` (
  `id` uuid NOT NULL DEFAULT uuid(),
  `provider` varchar(30) NOT NULL,
  `model` varchar(80) NOT NULL,
  `purpose` varchar(40) NOT NULL,
  `reference` varchar(160) DEFAULT NULL,
  `system_prompt` text DEFAULT NULL,
  `input` text DEFAULT NULL,
  `output` text DEFAULT NULL,
  `parameters` text DEFAULT NULL,
  `prompt_tokens` int(11) DEFAULT NULL,
  `output_tokens` int(11) DEFAULT NULL,
  `latency_ms` int(11) DEFAULT NULL,
  `status` varchar(10) NOT NULL,
  `error` varchar(500) DEFAULT NULL,
  `created_at` timestamp NULL DEFAULT current_timestamp(),
  PRIMARY KEY (`id`),
  KEY `idx_ai_logs_created` (`created_at`),
  KEY `idx_ai_logs_purpose` (`purpose`,`created_at`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE IF NOT EXISTS `audit_logs` (
  `id` uuid NOT NULL DEFAULT uuid(),
  `actor_sub` varchar(64) DEFAULT NULL,
  `actor_name` varchar(150) DEFAULT NULL,
  `method` varchar(10) NOT NULL,
  `entity` varchar(60) NOT NULL,
  `entity_id` varchar(64) DEFAULT NULL,
  `path` varchar(255) NOT NULL,
  `status_code` int(11) NOT NULL,
  `created_at` timestamp NULL DEFAULT current_timestamp(),
  PRIMARY KEY (`id`),
  KEY `idx_audit_created` (`created_at`),
  KEY `idx_audit_entity` (`entity`,`entity_id`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE IF NOT EXISTS `github_push_events` (
  `id` int(11) NOT NULL AUTO_INCREMENT,
  `repository_id` uuid DEFAULT NULL,
  `commit_id` varchar(40) NOT NULL,
  `repository` varchar(255) NOT NULL,
  `author` varchar(255) NOT NULL,
  `message` text NOT NULL,
  `created_at` timestamp NULL DEFAULT current_timestamp(),
  `summary_es` varchar(300) DEFAULT NULL,
  `task_id` varchar(36) DEFAULT NULL,
  PRIMARY KEY (`id`),
  UNIQUE KEY `uq_github_push_events_repo_commit` (`repository_id`,`commit_id`),
  CONSTRAINT `fk_event_repo` FOREIGN KEY (`repository_id`) REFERENCES `repositories` (`id`) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE IF NOT EXISTS `memberships` (
  `id` uuid NOT NULL DEFAULT uuid(),
  `staff_id` uuid NOT NULL,
  `tenant_id` uuid NOT NULL,
  `role` enum('ADMIN','USER','VIEWER') DEFAULT 'USER',
  `is_active` tinyint(1) NOT NULL DEFAULT 0,
  `created_at` timestamp NULL DEFAULT current_timestamp(),
  `updated_at` timestamp NULL DEFAULT current_timestamp() ON UPDATE current_timestamp(),
  PRIMARY KEY (`id`),
  UNIQUE KEY `unique_staff_tenant` (`staff_id`,`tenant_id`),
  KEY `tenant_id` (`tenant_id`),
  KEY `idx_active_tenant` (`staff_id`,`is_active`),
  CONSTRAINT `memberships_ibfk_1` FOREIGN KEY (`staff_id`) REFERENCES `staff` (`id`) ON DELETE CASCADE,
  CONSTRAINT `memberships_ibfk_2` FOREIGN KEY (`tenant_id`) REFERENCES `tenants` (`id`) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_uca1400_ai_ci;

CREATE TABLE IF NOT EXISTS `milestones` (
  `id` uuid NOT NULL DEFAULT uuid(),
  `tenant_id` uuid NOT NULL,
  `project_id` uuid NOT NULL,
  `name` varchar(120) NOT NULL,
  `description` text DEFAULT NULL,
  `start_date` date DEFAULT NULL,
  `due_date` date DEFAULT NULL,
  `status` varchar(10) NOT NULL DEFAULT 'OPEN',
  `created_at` timestamp NULL DEFAULT current_timestamp(),
  `updated_at` timestamp NULL DEFAULT current_timestamp() ON UPDATE current_timestamp(),
  PRIMARY KEY (`id`),
  KEY `idx_milestones_project` (`project_id`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE IF NOT EXISTS `mobile_push_devices` (
  `id` uuid NOT NULL DEFAULT uuid(),
  `token` varchar(255) NOT NULL,
  `platform` varchar(20) DEFAULT NULL,
  `created_at` timestamp NULL DEFAULT current_timestamp(),
  `last_seen_at` timestamp NULL DEFAULT current_timestamp(),
  `staff_id` uuid DEFAULT NULL,
  `sounds` varchar(400) DEFAULT NULL,
  PRIMARY KEY (`id`),
  UNIQUE KEY `uq_mobile_push_token` (`token`),
  KEY `idx_mobile_push_staff` (`staff_id`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE IF NOT EXISTS `notification_cursors` (
  `staff_id` uuid NOT NULL,
  `channel` varchar(20) NOT NULL,
  `seen_at` timestamp NULL DEFAULT current_timestamp(),
  PRIMARY KEY (`staff_id`,`channel`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE IF NOT EXISTS `notifications` (
  `id` uuid NOT NULL DEFAULT uuid(),
  `recipient_staff_id` uuid NOT NULL,
  `actor_staff_id` uuid DEFAULT NULL,
  `actor_name` varchar(150) DEFAULT NULL,
  `type` varchar(30) NOT NULL,
  `task_id` uuid DEFAULT NULL,
  `project_id` uuid DEFAULT NULL,
  `task_ref` varchar(40) DEFAULT NULL,
  `task_title` varchar(200) DEFAULT NULL,
  `meta` text DEFAULT NULL,
  `read_at` timestamp NULL DEFAULT NULL,
  `created_at` timestamp NULL DEFAULT current_timestamp(),
  PRIMARY KEY (`id`),
  KEY `idx_notifications_recipient` (`recipient_staff_id`,`read_at`,`created_at`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE IF NOT EXISTS `project_assignments` (
  `project_id` uuid NOT NULL,
  `membership_id` uuid NOT NULL,
  `assigned_at` timestamp NULL DEFAULT current_timestamp(),
  PRIMARY KEY (`project_id`,`membership_id`),
  KEY `membership_id` (`membership_id`),
  CONSTRAINT `project_assignments_ibfk_1` FOREIGN KEY (`project_id`) REFERENCES `projects` (`id`) ON DELETE CASCADE,
  CONSTRAINT `project_assignments_ibfk_2` FOREIGN KEY (`membership_id`) REFERENCES `memberships` (`id`) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_uca1400_ai_ci;

CREATE TABLE IF NOT EXISTS `projects` (
  `id` uuid NOT NULL DEFAULT uuid(),
  `tenant_id` uuid NOT NULL,
  `name` varchar(150) NOT NULL,
  `key_code` varchar(20) NOT NULL,
  `status` enum('ACTIVE','ON_HOLD','COMPLETED') DEFAULT 'ACTIVE',
  `created_at` timestamp NULL DEFAULT current_timestamp(),
  `updated_at` timestamp NULL DEFAULT current_timestamp() ON UPDATE current_timestamp(),
  `deleted_at` timestamp NULL DEFAULT NULL,
  PRIMARY KEY (`id`),
  KEY `tenant_id` (`tenant_id`),
  CONSTRAINT `projects_ibfk_1` FOREIGN KEY (`tenant_id`) REFERENCES `tenants` (`id`) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_uca1400_ai_ci;

CREATE TABLE IF NOT EXISTS `repositories` (
  `id` uuid NOT NULL,
  `project_id` uuid NOT NULL,
  `full_name` varchar(255) NOT NULL,
  `provider` varchar(50) DEFAULT 'github',
  PRIMARY KEY (`id`),
  UNIQUE KEY `idx_full_name` (`full_name`),
  KEY `fk_repo_project` (`project_id`),
  CONSTRAINT `fk_repo_project` FOREIGN KEY (`project_id`) REFERENCES `projects` (`id`) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_general_ci;

CREATE TABLE IF NOT EXISTS `staff` (
  `id` uuid NOT NULL DEFAULT uuid(),
  `keycloak_id` varchar(255) NOT NULL,
  `email` varchar(150) NOT NULL,
  `full_name` varchar(100) NOT NULL,
  `avatar_url` text DEFAULT NULL,
  `created_at` timestamp NULL DEFAULT current_timestamp(),
  `updated_at` timestamp NULL DEFAULT current_timestamp() ON UPDATE current_timestamp(),
  PRIMARY KEY (`id`),
  UNIQUE KEY `keycloak_id` (`keycloak_id`),
  UNIQUE KEY `email` (`email`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_uca1400_ai_ci;

CREATE TABLE IF NOT EXISTS `staff_avatars` (
  `staff_id` uuid NOT NULL,
  `mime_type` varchar(40) NOT NULL,
  `data` mediumblob NOT NULL,
  `updated_at` timestamp NULL DEFAULT current_timestamp() ON UPDATE current_timestamp(),
  PRIMARY KEY (`staff_id`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE IF NOT EXISTS `task_attachments` (
  `id` uuid NOT NULL DEFAULT uuid(),
  `task_id` uuid NOT NULL,
  `uploader_membership_id` uuid NOT NULL,
  `file_name` varchar(255) NOT NULL,
  `mime_type` varchar(120) NOT NULL,
  `size_bytes` int(11) NOT NULL,
  `data` longblob NOT NULL,
  `created_at` timestamp NULL DEFAULT current_timestamp(),
  PRIMARY KEY (`id`),
  KEY `idx_task_attachments_task` (`task_id`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE IF NOT EXISTS `task_comments` (
  `id` uuid NOT NULL DEFAULT uuid(),
  `task_id` uuid NOT NULL,
  `author_membership_id` uuid NOT NULL,
  `content` text NOT NULL,
  `created_at` timestamp NULL DEFAULT current_timestamp(),
  PRIMARY KEY (`id`),
  KEY `task_id` (`task_id`),
  KEY `author_membership_id` (`author_membership_id`),
  KEY `idx_task_comments_task` (`task_id`),
  CONSTRAINT `task_comments_ibfk_1` FOREIGN KEY (`task_id`) REFERENCES `tasks` (`id`) ON DELETE CASCADE,
  CONSTRAINT `task_comments_ibfk_2` FOREIGN KEY (`author_membership_id`) REFERENCES `memberships` (`id`) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_uca1400_ai_ci;

CREATE TABLE IF NOT EXISTS `task_dependencies` (
  `task_id` uuid NOT NULL,
  `blocked_by_task_id` uuid NOT NULL,
  `created_at` timestamp NULL DEFAULT current_timestamp(),
  PRIMARY KEY (`task_id`,`blocked_by_task_id`),
  KEY `idx_task_dependencies_blocker` (`blocked_by_task_id`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE IF NOT EXISTS `task_events` (
  `id` uuid NOT NULL DEFAULT uuid(),
  `task_id` uuid NOT NULL,
  `actor_staff_id` uuid DEFAULT NULL,
  `actor_name` varchar(150) DEFAULT NULL,
  `type` varchar(30) NOT NULL,
  `field` varchar(30) DEFAULT NULL,
  `old_value` varchar(255) DEFAULT NULL,
  `new_value` varchar(255) DEFAULT NULL,
  `created_at` timestamp NULL DEFAULT current_timestamp(),
  PRIMARY KEY (`id`),
  KEY `idx_task_events_task` (`task_id`,`created_at`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE IF NOT EXISTS `task_templates` (
  `id` uuid NOT NULL DEFAULT uuid(),
  `tenant_id` uuid NOT NULL,
  `project_id` uuid NOT NULL,
  `name` varchar(120) NOT NULL,
  `title` varchar(200) NOT NULL,
  `description` text DEFAULT NULL,
  `priority` varchar(10) NOT NULL DEFAULT 'MEDIUM',
  `labels` text DEFAULT NULL,
  `checklist` text DEFAULT NULL,
  `assigned_membership_id` uuid DEFAULT NULL,
  `due_in_days` int(11) DEFAULT NULL,
  `recurrence` varchar(10) NOT NULL DEFAULT 'NONE',
  `next_run` date DEFAULT NULL,
  `active` tinyint(1) NOT NULL DEFAULT 1,
  `created_at` timestamp NULL DEFAULT current_timestamp(),
  `updated_at` timestamp NULL DEFAULT current_timestamp() ON UPDATE current_timestamp(),
  PRIMARY KEY (`id`),
  KEY `idx_task_templates_project` (`project_id`),
  KEY `idx_task_templates_due` (`active`,`recurrence`,`next_run`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE IF NOT EXISTS `tasks` (
  `id` uuid NOT NULL DEFAULT uuid(),
  `tenant_id` uuid NOT NULL,
  `project_id` uuid NOT NULL,
  `assigned_membership_id` uuid DEFAULT NULL,
  `parent_task_id` uuid DEFAULT NULL,
  `sequence_num` int(11) NOT NULL AUTO_INCREMENT,
  `title` varchar(200) NOT NULL,
  `description` longtext DEFAULT NULL,
  `priority` enum('LOW','MEDIUM','HIGH','CRITICAL') DEFAULT 'MEDIUM',
  `status` enum('BACKLOG','TODO','IN_PROGRESS','TESTING','DONE') DEFAULT 'BACKLOG',
  `created_at` timestamp NULL DEFAULT current_timestamp(),
  `updated_at` timestamp NULL DEFAULT current_timestamp() ON UPDATE current_timestamp(),
  `deleted_at` timestamp NULL DEFAULT NULL,
  `due_date` date DEFAULT NULL,
  `milestone_id` uuid DEFAULT NULL,
  `labels` text DEFAULT NULL,
  PRIMARY KEY (`id`),
  UNIQUE KEY `unique_sequence` (`sequence_num`),
  KEY `project_id` (`project_id`),
  KEY `assigned_membership_id` (`assigned_membership_id`),
  KEY `parent_task_id` (`parent_task_id`),
  KEY `idx_task_tenant` (`tenant_id`),
  KEY `idx_task_status` (`status`),
  KEY `idx_tasks_milestone` (`milestone_id`),
  CONSTRAINT `tasks_ibfk_1` FOREIGN KEY (`tenant_id`) REFERENCES `tenants` (`id`) ON DELETE CASCADE,
  CONSTRAINT `tasks_ibfk_2` FOREIGN KEY (`project_id`) REFERENCES `projects` (`id`) ON DELETE CASCADE,
  CONSTRAINT `tasks_ibfk_3` FOREIGN KEY (`assigned_membership_id`) REFERENCES `memberships` (`id`) ON DELETE SET NULL,
  CONSTRAINT `tasks_ibfk_4` FOREIGN KEY (`parent_task_id`) REFERENCES `tasks` (`id`) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_uca1400_ai_ci;

CREATE TABLE IF NOT EXISTS `tenants` (
  `id` uuid NOT NULL DEFAULT uuid(),
  `name` varchar(150) NOT NULL,
  `subdomain` varchar(100) NOT NULL,
  `created_at` timestamp NULL DEFAULT current_timestamp(),
  `updated_at` timestamp NULL DEFAULT current_timestamp() ON UPDATE current_timestamp(),
  `deleted_at` timestamp NULL DEFAULT NULL,
  PRIMARY KEY (`id`),
  UNIQUE KEY `subdomain` (`subdomain`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_uca1400_ai_ci;

CREATE TABLE IF NOT EXISTS `user_preferences` (
  `staff_id` uuid NOT NULL,
  `locale` varchar(5) NOT NULL DEFAULT 'es',
  `theme` varchar(10) NOT NULL DEFAULT 'system',
  `sound_enabled` tinyint(1) NOT NULL DEFAULT 1,
  `desktop_alerts` tinyint(1) NOT NULL DEFAULT 0,
  `updated_at` timestamp NULL DEFAULT current_timestamp() ON UPDATE current_timestamp(),
  `email_notifications` tinyint(1) NOT NULL DEFAULT 1,
  `sounds` text DEFAULT NULL,
  PRIMARY KEY (`staff_id`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE IF NOT EXISTS `web_authors` (
  `id` uuid NOT NULL DEFAULT uuid(),
  `tenant_id` uuid NOT NULL,
  `staff_id` uuid DEFAULT NULL,
  `name` varchar(120) NOT NULL,
  `slug` varchar(120) NOT NULL,
  `role_title` varchar(120) DEFAULT NULL,
  `bio` text DEFAULT NULL,
  `avatar_url` varchar(500) DEFAULT NULL,
  `created_at` timestamp NULL DEFAULT current_timestamp(),
  PRIMARY KEY (`id`),
  UNIQUE KEY `uq_web_authors_slug` (`tenant_id`,`slug`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE IF NOT EXISTS `web_categories` (
  `id` uuid NOT NULL DEFAULT uuid(),
  `tenant_id` uuid NOT NULL,
  `slug` varchar(120) NOT NULL,
  `name` varchar(120) NOT NULL,
  PRIMARY KEY (`id`),
  UNIQUE KEY `uq_web_categories_slug` (`tenant_id`,`slug`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE IF NOT EXISTS `web_comments` (
  `id` uuid NOT NULL DEFAULT uuid(),
  `tenant_id` uuid NOT NULL,
  `post_id` uuid NOT NULL,
  `parent_id` uuid DEFAULT NULL,
  `name` varchar(80) NOT NULL,
  `email` varchar(160) DEFAULT NULL,
  `content` text NOT NULL,
  `locale` enum('es','en','pt','fr','de') NOT NULL DEFAULT 'es',
  `status` enum('pending','approved','rejected','spam') NOT NULL DEFAULT 'pending',
  `is_staff_reply` tinyint(1) NOT NULL DEFAULT 0,
  `ip_hash` char(64) DEFAULT NULL,
  `user_agent` varchar(255) DEFAULT NULL,
  `moderated_by` uuid DEFAULT NULL,
  `moderated_at` datetime DEFAULT NULL,
  `created_at` timestamp NULL DEFAULT current_timestamp(),
  PRIMARY KEY (`id`),
  KEY `idx_web_comments_post` (`post_id`,`status`,`created_at`),
  KEY `idx_web_comments_tenant` (`tenant_id`,`status`,`created_at`),
  CONSTRAINT `fk_web_comments_post` FOREIGN KEY (`post_id`) REFERENCES `web_posts` (`id`) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE IF NOT EXISTS `web_contact_messages` (
  `id` uuid NOT NULL DEFAULT uuid(),
  `tenant_id` uuid NOT NULL,
  `name` varchar(120) NOT NULL,
  `company` varchar(160) DEFAULT NULL,
  `email` varchar(160) DEFAULT NULL,
  `phone` varchar(40) DEFAULT NULL,
  `service` varchar(120) DEFAULT NULL,
  `message` text DEFAULT NULL,
  `locale` enum('es','en','pt','fr','de') NOT NULL DEFAULT 'es',
  `source_page` varchar(255) DEFAULT NULL,
  `opened_whatsapp` tinyint(1) NOT NULL DEFAULT 0,
  `consent` tinyint(1) NOT NULL,
  `status` enum('new','read','replied','archived','spam') NOT NULL DEFAULT 'new',
  `assigned_to` uuid DEFAULT NULL,
  `internal_notes` text DEFAULT NULL,
  `ip_hash` char(64) DEFAULT NULL,
  `user_agent` varchar(255) DEFAULT NULL,
  `created_at` timestamp NULL DEFAULT current_timestamp(),
  `replied_at` datetime DEFAULT NULL,
  PRIMARY KEY (`id`),
  KEY `idx_web_contact_messages_status` (`tenant_id`,`status`,`created_at`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE IF NOT EXISTS `web_post_covers` (
  `post_id` uuid NOT NULL,
  `mime_type` varchar(40) NOT NULL,
  `data` mediumblob NOT NULL,
  `updated_at` timestamp NULL DEFAULT current_timestamp() ON UPDATE current_timestamp(),
  PRIMARY KEY (`post_id`),
  CONSTRAINT `fk_web_post_covers_post` FOREIGN KEY (`post_id`) REFERENCES `web_posts` (`id`) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE IF NOT EXISTS `web_post_tags` (
  `post_id` uuid NOT NULL,
  `tag_id` uuid NOT NULL,
  PRIMARY KEY (`post_id`,`tag_id`),
  KEY `idx_web_post_tags_tag` (`tag_id`),
  CONSTRAINT `fk_web_post_tags_post` FOREIGN KEY (`post_id`) REFERENCES `web_posts` (`id`) ON DELETE CASCADE,
  CONSTRAINT `fk_web_post_tags_tag` FOREIGN KEY (`tag_id`) REFERENCES `web_tags` (`id`) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE IF NOT EXISTS `web_post_translations` (
  `post_id` uuid NOT NULL,
  `locale` enum('es','en','pt','fr','de') NOT NULL,
  `slug` varchar(160) NOT NULL,
  `title` varchar(200) NOT NULL,
  `excerpt` text DEFAULT NULL,
  `content_md` mediumtext DEFAULT NULL,
  `seo_title` varchar(200) DEFAULT NULL,
  `seo_description` varchar(320) DEFAULT NULL,
  `reading_minutes` int(11) DEFAULT NULL,
  PRIMARY KEY (`post_id`,`locale`),
  UNIQUE KEY `uq_web_post_translations_slug` (`locale`,`slug`),
  CONSTRAINT `fk_web_post_translations_post` FOREIGN KEY (`post_id`) REFERENCES `web_posts` (`id`) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE IF NOT EXISTS `web_posts` (
  `id` uuid NOT NULL DEFAULT uuid(),
  `tenant_id` uuid NOT NULL,
  `author_id` uuid NOT NULL,
  `category_id` uuid DEFAULT NULL,
  `cover_url` varchar(500) DEFAULT NULL,
  `status` enum('draft','scheduled','published','archived') NOT NULL DEFAULT 'draft',
  `featured` tinyint(1) NOT NULL DEFAULT 0,
  `comments_open` tinyint(1) NOT NULL DEFAULT 1,
  `published_at` datetime DEFAULT NULL,
  `created_at` timestamp NULL DEFAULT current_timestamp(),
  `updated_at` timestamp NULL DEFAULT current_timestamp() ON UPDATE current_timestamp(),
  PRIMARY KEY (`id`),
  KEY `idx_web_posts_status` (`tenant_id`,`status`,`published_at`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE IF NOT EXISTS `web_sent_emails` (
  `id` uuid NOT NULL DEFAULT uuid(),
  `tenant_id` uuid NOT NULL,
  `message_id` uuid DEFAULT NULL,
  `from_address` varchar(200) NOT NULL,
  `to_name` varchar(120) NOT NULL,
  `to_email` varchar(160) NOT NULL,
  `subject` varchar(200) NOT NULL,
  `html` mediumtext NOT NULL,
  `status` enum('sent','failed') NOT NULL,
  `created_at` timestamp NULL DEFAULT current_timestamp(),
  PRIMARY KEY (`id`),
  KEY `idx_web_sent_emails_created` (`tenant_id`,`created_at`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE IF NOT EXISTS `web_tags` (
  `id` uuid NOT NULL DEFAULT uuid(),
  `tenant_id` uuid NOT NULL,
  `slug` varchar(120) NOT NULL,
  `name` varchar(120) NOT NULL,
  PRIMARY KEY (`id`),
  UNIQUE KEY `uq_web_tags_slug` (`tenant_id`,`slug`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE IF NOT EXISTS `web_testimonial_avatars` (
  `testimonial_id` uuid NOT NULL,
  `mime_type` varchar(40) NOT NULL,
  `data` mediumblob NOT NULL,
  `updated_at` timestamp NULL DEFAULT current_timestamp() ON UPDATE current_timestamp(),
  PRIMARY KEY (`testimonial_id`),
  CONSTRAINT `fk_web_testimonial_avatars` FOREIGN KEY (`testimonial_id`) REFERENCES `web_testimonials` (`id`) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE IF NOT EXISTS `web_testimonial_translations` (
  `testimonial_id` uuid NOT NULL,
  `locale` enum('es','en','pt','fr','de') NOT NULL,
  `quote` text NOT NULL,
  `author_role` varchar(120) DEFAULT NULL,
  PRIMARY KEY (`testimonial_id`,`locale`),
  CONSTRAINT `fk_web_testimonial_translations` FOREIGN KEY (`testimonial_id`) REFERENCES `web_testimonials` (`id`) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE IF NOT EXISTS `web_testimonials` (
  `id` uuid NOT NULL DEFAULT uuid(),
  `tenant_id` uuid NOT NULL,
  `author_name` varchar(120) NOT NULL,
  `company` varchar(160) DEFAULT NULL,
  `location` varchar(120) DEFAULT NULL,
  `avatar_url` varchar(500) DEFAULT NULL,
  `project_slug` varchar(160) DEFAULT NULL,
  `rating` tinyint(4) DEFAULT NULL,
  `status` enum('draft','published') NOT NULL DEFAULT 'draft',
  `sort_order` int(11) NOT NULL DEFAULT 0,
  `created_at` timestamp NULL DEFAULT current_timestamp(),
  `updated_at` timestamp NULL DEFAULT current_timestamp() ON UPDATE current_timestamp(),
  PRIMARY KEY (`id`),
  KEY `idx_web_testimonials_status` (`tenant_id`,`status`,`sort_order`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE IF NOT EXISTS `work_sessions` (
  `id` uuid NOT NULL DEFAULT uuid(),
  `task_id` uuid NOT NULL,
  `operator_membership_id` uuid NOT NULL,
  `start_time` timestamp NOT NULL,
  `end_time` timestamp NULL DEFAULT NULL,
  `duration_minutes` int(11) GENERATED ALWAYS AS (timestampdiff(MINUTE,`start_time`,`end_time`)) VIRTUAL,
  PRIMARY KEY (`id`),
  KEY `task_id` (`task_id`),
  KEY `operator_membership_id` (`operator_membership_id`),
  KEY `idx_work_sessions_task` (`task_id`),
  KEY `idx_work_sessions_operator` (`operator_membership_id`,`end_time`),
  CONSTRAINT `work_sessions_ibfk_1` FOREIGN KEY (`task_id`) REFERENCES `tasks` (`id`) ON DELETE CASCADE,
  CONSTRAINT `work_sessions_ibfk_2` FOREIGN KEY (`operator_membership_id`) REFERENCES `memberships` (`id`) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_uca1400_ai_ci;

SET FOREIGN_KEY_CHECKS = 1;
