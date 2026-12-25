CREATE TABLE schedules (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    report_id uuid NOT NULL REFERENCES reports ON DELETE CASCADE,
    -- Runs with this person's rights, which are checked again every time.
    user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    timing jsonb NOT NULL,
    -- Only the values the owner chose. Others follow the report's own defaults.
    params jsonb NOT NULL DEFAULT '{}',
    format text NOT NULL CHECK (format IN ('pdf', 'xlsx', 'csv')),
    recipients text[] NOT NULL,
    subject text NOT NULL DEFAULT '',
    message text NOT NULL DEFAULT '',
    enabled boolean NOT NULL DEFAULT true,
    next_run_at timestamptz NOT NULL,
    -- Kept here because runs are deleted after a while.
    last_run_at timestamptz,
    last_status text CHECK (last_status IN ('running', 'sent', 'partial', 'failed')),
    last_error text,
    -- In a row. Too many turn the schedule off.
    failures int NOT NULL DEFAULT 0,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX schedules_due ON schedules (next_run_at) WHERE enabled;
CREATE INDEX schedules_report ON schedules (report_id);
