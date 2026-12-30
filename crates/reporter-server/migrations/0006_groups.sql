CREATE TABLE groups (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    name text NOT NULL
);
CREATE UNIQUE INDEX groups_name ON groups (lower(name));

CREATE TABLE group_members (
    group_id uuid NOT NULL REFERENCES groups ON DELETE CASCADE,
    user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    PRIMARY KEY (group_id, user_id)
);
CREATE INDEX group_members_user ON group_members (user_id);

-- 'manage' also allows publishing, deleting reports and inviting others.
ALTER TABLE folder_grants DROP CONSTRAINT folder_grants_access_check;
ALTER TABLE folder_grants ADD CHECK (access IN ('view', 'edit', 'manage'));

CREATE TABLE folder_group_grants (
    folder_id uuid NOT NULL REFERENCES folders ON DELETE CASCADE,
    group_id uuid NOT NULL REFERENCES groups ON DELETE CASCADE,
    access text NOT NULL CHECK (access IN ('view', 'edit', 'manage')),
    PRIMARY KEY (folder_id, group_id)
);

CREATE TABLE connection_group_grants (
    connection_id uuid NOT NULL REFERENCES connections ON DELETE CASCADE,
    group_id uuid NOT NULL REFERENCES groups ON DELETE CASCADE,
    PRIMARY KEY (connection_id, group_id)
);

-- The strongest access a user has to a folder, or null. A grant to them or to one of their
-- groups covers everything inside the folder. Viewers can never do more than view, whatever
-- they were granted.
DROP FUNCTION folder_access(uuid, uuid);
CREATE FUNCTION folder_access(p_user uuid, p_folder uuid) RETURNS text
LANGUAGE sql STABLE AS $$
    WITH RECURSIVE up AS (
        SELECT id, parent_id FROM folders WHERE id = p_folder
        UNION
        SELECT f.id, f.parent_id FROM folders f JOIN up ON f.id = up.parent_id
    ), given AS (
        SELECT g.access FROM folder_grants g JOIN up ON g.folder_id = up.id
        WHERE g.user_id = p_user
        UNION
        SELECT g.access FROM folder_group_grants g JOIN up ON g.folder_id = up.id
        JOIN group_members m ON m.group_id = g.group_id
        WHERE m.user_id = p_user
    )
    SELECT CASE
        WHEN NOT EXISTS (SELECT FROM up) THEN NULL
        WHEN u.role = 'admin' THEN 'manage'
        WHEN NOT EXISTS (SELECT FROM given) THEN NULL
        WHEN u.role = 'viewer' THEN 'view'
        WHEN 'manage' IN (SELECT access FROM given) THEN 'manage'
        WHEN 'edit' IN (SELECT access FROM given) THEN 'edit'
        ELSE 'view'
    END
    FROM users u WHERE u.id = p_user
$$;

-- Whether a user may design with a connection. A group can also hold viewers, who may not.
CREATE FUNCTION can_use_connection(p_user uuid, p_connection uuid) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT u.role = 'admin' OR (u.role = 'designer' AND (
        EXISTS (SELECT FROM connection_grants g
                WHERE g.connection_id = p_connection AND g.user_id = u.id)
        OR EXISTS (SELECT FROM connection_group_grants g
                   JOIN group_members m ON m.group_id = g.group_id
                   WHERE g.connection_id = p_connection AND m.user_id = u.id)
    ))
    FROM users u WHERE u.id = p_user
$$;
