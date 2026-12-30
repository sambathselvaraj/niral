-- Single sign-on that admins set up in the app. One for each provider.
CREATE TABLE sso_providers (
    provider text PRIMARY KEY CHECK (provider IN ('google', 'microsoft', 'zoho')),
    enabled boolean NOT NULL,
    client_id text NOT NULL,
    -- The client secret, encrypted.
    secret bytea NOT NULL,
    -- Whose accounts may sign in.
    settings jsonb NOT NULL,
    -- New with every change, so that nothing goes on using the old settings.
    revision uuid NOT NULL DEFAULT gen_random_uuid()
);
