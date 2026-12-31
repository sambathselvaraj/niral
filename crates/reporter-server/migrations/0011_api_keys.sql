-- API keys, with which programs run published reports for the person who made them. They are no use
-- to AI tools, whose keys are in ai_access.
CREATE TABLE api_keys (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    name text NOT NULL,
    -- SHA-256 of the key, so that a copy of this table is not enough to use it.
    token_hash bytea NOT NULL UNIQUE,
    -- Whether it works only in the folders below. When all of those are deleted, it works in none.
    limited boolean NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    expires_at timestamptz NOT NULL,
    last_used_at timestamptz
);
CREATE INDEX api_keys_user ON api_keys (user_id);

CREATE TABLE api_key_folders (
    key_id uuid NOT NULL REFERENCES api_keys ON DELETE CASCADE,
    folder_id uuid NOT NULL REFERENCES folders ON DELETE CASCADE,
    PRIMARY KEY (key_id, folder_id)
);

-- The key that started a run. A key sees no other runs, not even those of its owner.
ALTER TABLE runs ADD COLUMN key_id uuid REFERENCES api_keys ON DELETE SET NULL;
