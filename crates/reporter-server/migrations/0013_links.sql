-- Links with which a website shows one report to one visitor, who has no account here. A program
-- makes them with an API key, and they can do no more than that key.
CREATE TABLE links (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    key_id uuid NOT NULL REFERENCES api_keys ON DELETE CASCADE,
    report_id uuid NOT NULL REFERENCES reports ON DELETE CASCADE,
    -- SHA-256 of the secret part of the address.
    token_hash bytea NOT NULL UNIQUE,
    -- The only website that may show it, such as https://portal.example.com.
    site text NOT NULL,
    -- Values that the visitor cannot change or see.
    params jsonb NOT NULL,
    -- Parameters that the visitor may fill in.
    ask text[] NOT NULL,
    runs_left integer NOT NULL,
    expires_at timestamptz NOT NULL
);
CREATE INDEX links_key ON links (key_id);

-- The link that started a run. It is no reference, because runs outlive links and must still not
-- appear among those of the owner.
ALTER TABLE runs ADD COLUMN link_id uuid;
