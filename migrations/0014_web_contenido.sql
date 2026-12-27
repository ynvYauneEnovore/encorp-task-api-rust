-- Las imágenes propias se piden ahora en /v1/site.
UPDATE web_posts SET cover_url = REPLACE(cover_url, '/web/public/covers/', '/site/covers/')
  WHERE cover_url LIKE '/web/public/covers/%';
UPDATE web_testimonials SET avatar_url = REPLACE(REPLACE(avatar_url, '/web/public/testimonials/', '/site/testimonials/'), '/avatar?', '/photo?')
  WHERE avatar_url LIKE '/web/public/testimonials/%';

UPDATE web_posts SET published_at = COALESCE(created_at, UTC_TIMESTAMP()) WHERE status = 'published' AND published_at IS NULL;
UPDATE web_posts x LEFT JOIN web_categories c ON c.id = x.category_id SET x.category_id = NULL WHERE c.id IS NULL;
UPDATE web_authors x LEFT JOIN staff s ON s.id = x.staff_id SET x.staff_id = NULL WHERE s.id IS NULL;

ALTER TABLE web_authors
  MODIFY COLUMN created_at timestamp NOT NULL DEFAULT current_timestamp(),
  ADD CONSTRAINT fk_web_authors_staff FOREIGN KEY (staff_id) REFERENCES staff (id) ON DELETE SET NULL;
ALTER TABLE web_posts
  MODIFY COLUMN created_at timestamp NOT NULL DEFAULT current_timestamp(),
  MODIFY COLUMN updated_at timestamp NOT NULL DEFAULT current_timestamp() ON UPDATE current_timestamp(),
  ADD CONSTRAINT fk_web_posts_author FOREIGN KEY (author_id) REFERENCES web_authors (id),
  ADD CONSTRAINT fk_web_posts_category FOREIGN KEY (category_id) REFERENCES web_categories (id) ON DELETE SET NULL,
  ADD CONSTRAINT ck_web_posts_date CHECK (status NOT IN ('scheduled', 'published') OR published_at IS NOT NULL);
ALTER TABLE web_testimonials
  MODIFY COLUMN created_at timestamp NOT NULL DEFAULT current_timestamp(),
  MODIFY COLUMN updated_at timestamp NOT NULL DEFAULT current_timestamp() ON UPDATE current_timestamp(),
  ADD CONSTRAINT ck_web_testimonials_rating CHECK (rating BETWEEN 1 AND 5);
