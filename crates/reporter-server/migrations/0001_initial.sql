CREATE TABLE users (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    username text NOT NULL,
    display_name text NOT NULL,
    password_hash text NOT NULL,
    role text NOT NULL CHECK (role IN ('admin', 'designer', 'viewer')),
    -- May write SQL, report scripts and dataset transforms.
    can_write_code boolean NOT NULL DEFAULT false,
    disabled boolean NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX users_username ON users (lower(username));

CREATE TABLE sessions (
    -- SHA-256 of the cookie, so that a copy of this table is not enough to sign in.
    token_hash bytea PRIMARY KEY,
    user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    expires_at timestamptz NOT NULL
);
CREATE INDEX sessions_user ON sessions (user_id);

CREATE TABLE folders (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    parent_id uuid REFERENCES folders ON DELETE RESTRICT,
    name text NOT NULL,
    UNIQUE NULLS NOT DISTINCT (parent_id, name)
);

CREATE TABLE folder_grants (
    folder_id uuid NOT NULL REFERENCES folders ON DELETE CASCADE,
    user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    access text NOT NULL CHECK (access IN ('view', 'edit')),
    PRIMARY KEY (folder_id, user_id)
);

-- The strongest access a user has to a folder: 2 edit, 1 view, 0 none. A grant covers
-- everything inside the folder. Viewers can never edit, whatever they were granted.
CREATE FUNCTION folder_access(p_user uuid, p_folder uuid) RETURNS int
LANGUAGE sql STABLE AS $$
    WITH RECURSIVE up AS (
        SELECT id, parent_id FROM folders WHERE id = p_folder
        UNION
        SELECT f.id, f.parent_id FROM folders f JOIN up ON f.id = up.parent_id
    )
    SELECT CASE
        WHEN NOT EXISTS (SELECT FROM up) THEN 0
        WHEN u.role = 'admin' THEN 2
        ELSE least(
            CASE WHEN u.role = 'viewer' THEN 1 ELSE 2 END,
            coalesce((
                SELECT max(CASE g.access WHEN 'edit' THEN 2 ELSE 1 END)
                FROM folder_grants g JOIN up ON g.folder_id = up.id
                WHERE g.user_id = p_user
            ), 0)
        )
    END
    FROM users u WHERE u.id = p_user
$$;

CREATE TABLE connections (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    name text NOT NULL UNIQUE,
    settings jsonb NOT NULL,
    -- Encrypted password, for connections that have one.
    secret bytea,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE connection_grants (
    connection_id uuid NOT NULL REFERENCES connections ON DELETE CASCADE,
    user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    PRIMARY KEY (connection_id, user_id)
);

-- Uploaded data files and images. The content is on disk, named by id.
CREATE TABLE files (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    folder_id uuid NOT NULL REFERENCES folders ON DELETE RESTRICT,
    name text NOT NULL,
    kind text NOT NULL CHECK (kind IN ('csv', 'xlsx', 'json', 'sqlite', 'image')),
    size bigint NOT NULL,
    created_by uuid REFERENCES users ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX files_folder ON files (folder_id);

CREATE TABLE shared_datasets (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    folder_id uuid NOT NULL REFERENCES folders ON DELETE RESTRICT,
    name text NOT NULL,
    definition jsonb NOT NULL,
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (folder_id, name)
);

CREATE TABLE reports (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    folder_id uuid NOT NULL REFERENCES folders ON DELETE RESTRICT,
    name text NOT NULL,
    latest_version int NOT NULL DEFAULT 1,
    published_version int,
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (folder_id, name)
);

CREATE TABLE report_versions (
    report_id uuid NOT NULL REFERENCES reports ON DELETE CASCADE,
    version int NOT NULL,
    definition jsonb NOT NULL,
    created_by uuid REFERENCES users ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (report_id, version)
);

CREATE TABLE runs (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    -- Null for a preview of a report that was never saved.
    report_id uuid REFERENCES reports ON DELETE CASCADE,
    name text NOT NULL,
    status text NOT NULL DEFAULT 'queued'
        CHECK (status IN ('queued', 'running', 'done', 'failed', 'cancelled')),
    error text,
    problems jsonb NOT NULL DEFAULT '[]',
    warnings jsonb NOT NULL DEFAULT '[]',
    pages int,
    created_at timestamptz NOT NULL DEFAULT now(),
    finished_at timestamptz,
    expires_at timestamptz NOT NULL
);
CREATE INDEX runs_expiry ON runs (expires_at);
