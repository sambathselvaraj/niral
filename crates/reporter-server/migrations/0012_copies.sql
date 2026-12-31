-- For a schedule that sends everyone a copy of their own: the dataset with the people, its column
-- with the addresses, and the columns that fill in parameters. Then `recipients` is empty.
ALTER TABLE schedules ADD COLUMN copies jsonb;

-- Who gets what. Written before anything is sent, and kept until the schedule sends again.
CREATE TABLE deliveries (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    schedule_id uuid NOT NULL REFERENCES schedules ON DELETE CASCADE,
    position int NOT NULL,
    address text NOT NULL,
    -- Only the values from this person's row.
    params jsonb NOT NULL,
    -- It is 'sending' only while the mail server has it. If that is cut short, nobody can tell
    -- whether it arrived, and it becomes 'unknown'.
    status text NOT NULL DEFAULT 'waiting'
        CHECK (status IN ('waiting', 'sending', 'sent', 'failed', 'unknown')),
    error text,
    finished_at timestamptz,
    UNIQUE (schedule_id, position)
);
