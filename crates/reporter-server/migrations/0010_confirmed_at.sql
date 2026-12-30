-- When single sign-on last said who this is. Without a password, AI tools and API keys work only
-- for a while after it, so that somebody who is blocked at the provider loses them too.
ALTER TABLE users ADD COLUMN confirmed_at timestamptz;

-- Sessions with an end came from the provider, 12 hours before it.
UPDATE users SET confirmed_at = s.confirmed_at
FROM (SELECT user_id, max(ends_at) - interval '12 hours' AS confirmed_at
      FROM sessions WHERE ends_at IS NOT NULL GROUP BY user_id) s
WHERE s.user_id = users.id;
