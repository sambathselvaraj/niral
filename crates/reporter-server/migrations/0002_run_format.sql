-- What a run produces. Everything before this was a PDF.
ALTER TABLE runs ADD COLUMN format text NOT NULL DEFAULT 'pdf' CHECK (format IN ('pdf', 'xlsx', 'csv'));
