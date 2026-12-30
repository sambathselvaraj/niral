-- What admins chose for AI. A single row.
CREATE TABLE ai_settings (
    id boolean PRIMARY KEY DEFAULT true CHECK (id),
    -- Whether AI tools such as Claude Code may connect to this server, and see rows of data.
    mcp_enabled boolean NOT NULL DEFAULT false,
    mcp_rows boolean NOT NULL DEFAULT false,
    -- The same for the assistant in the designer.
    assistant_enabled boolean NOT NULL DEFAULT false,
    assistant_rows boolean NOT NULL DEFAULT false,
    -- Whose model the assistant uses.
    provider jsonb,
    -- The credentials for it, encrypted.
    secret bytea,
    -- New with every change of the assistant.
    revision uuid NOT NULL DEFAULT gen_random_uuid(),
    CHECK (provider IS NOT NULL OR NOT assistant_enabled)
);
INSERT INTO ai_settings DEFAULT VALUES;

-- AI tools that registered themselves, which anyone who can reach the server can do. It gives
-- them nothing until somebody signs in and agrees.
CREATE TABLE oauth_clients (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    name text NOT NULL,
    redirect_uris text[] NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    -- When somebody last agreed to it.
    approved_at timestamptz
);

-- What somebody agreed to, until the tool collects its tokens a moment later.
CREATE TABLE oauth_codes (
    code_hash bytea PRIMARY KEY,
    client_id uuid NOT NULL REFERENCES oauth_clients ON DELETE CASCADE,
    user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    redirect_uri text NOT NULL,
    challenge text NOT NULL,
    expires_at timestamptz NOT NULL
);

-- What may act for a person: an AI tool they agreed to, or an API key they made.
CREATE TABLE ai_access (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    -- Absent for an API key.
    client_id uuid REFERENCES oauth_clients ON DELETE CASCADE,
    name text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    expires_at timestamptz NOT NULL,
    last_used_at timestamptz
);
CREATE INDEX ai_access_user ON ai_access (user_id);

CREATE TABLE ai_tokens (
    -- SHA-256 of the token, so that a copy of this table is not enough to use it.
    token_hash bytea PRIMARY KEY,
    access_id uuid NOT NULL REFERENCES ai_access ON DELETE CASCADE,
    -- Only good for getting the next pair of tokens.
    refresh boolean NOT NULL,
    expires_at timestamptz NOT NULL,
    -- When a refresh token was exchanged. It must not be used again.
    used_at timestamptz
);
CREATE INDEX ai_tokens_access ON ai_tokens (access_id);
