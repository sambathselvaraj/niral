-- People who sign in through an identity provider need no password here.
ALTER TABLE users ALTER COLUMN password_hash DROP NOT NULL;
-- Who the provider says they are. Names and email addresses can pass to someone else, and
-- these cannot.
ALTER TABLE users ADD COLUMN oidc_issuer text;
ALTER TABLE users ADD COLUMN oidc_subject text;
ALTER TABLE users ADD CONSTRAINT users_identity UNIQUE (oidc_issuer, oidc_subject);
ALTER TABLE users ADD CHECK ((oidc_issuer IS NULL) = (oidc_subject IS NULL));
ALTER TABLE users ADD CHECK (password_hash IS NOT NULL OR oidc_subject IS NOT NULL);

-- The latest end of a session, however active it is. Asks the provider again after that.
ALTER TABLE sessions ADD COLUMN ends_at timestamptz;
