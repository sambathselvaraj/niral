-- The mail server that admins set up in the app. A single row.
CREATE TABLE mail_settings (
    id boolean PRIMARY KEY DEFAULT true CHECK (id),
    enabled boolean NOT NULL DEFAULT false,
    -- Where it is, who sends, and where reports may go.
    server jsonb,
    -- The password of the mail account, encrypted.
    secret bytea,
    -- New with every change, so that nobody overwrites the changes of someone else.
    revision uuid NOT NULL DEFAULT gen_random_uuid(),
    CHECK (server IS NOT NULL OR NOT enabled)
);
INSERT INTO mail_settings DEFAULT VALUES;
