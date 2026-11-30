-- A role review's rating (`role_review_rate`): `up`, `down` or none. Set on the agent's
-- `role_reviews` row only; counts in the agent's useful share with its card ratings.
ALTER TABLE summaries ADD COLUMN rating TEXT CHECK (rating IN ('up', 'down'));
