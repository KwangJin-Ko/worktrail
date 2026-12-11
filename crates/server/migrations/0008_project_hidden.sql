-- Projects the owner does not want to see. Hiding is about what the views show: the
-- items stay, and sessions of a hidden project are still recorded (the capture policy is
-- what stops recording).
CREATE TABLE project_hidden (
    name      TEXT PRIMARY KEY,
    hidden_at TEXT NOT NULL
) WITHOUT ROWID;
