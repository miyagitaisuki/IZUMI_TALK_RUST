-- Izumi Talk Phase 0 Initial Schema (SQLite WAL + Foreign Keys ON)

CREATE TABLE IF NOT EXISTS lessons (
    id                  TEXT PRIMARY KEY NOT NULL,
    title               TEXT NOT NULL,
    level               TEXT NOT NULL CHECK (level IN ('N5','N4','N3','N2','N1','Business')),
    scenario_prompt     TEXT NOT NULL,
    character_id        TEXT NOT NULL,
    aivis_speaker_id    INTEGER NOT NULL,
    background_asset    TEXT NOT NULL,
    target_grammar_json TEXT NOT NULL,
    target_vocab_json   TEXT NOT NULL,
    milestones_json     TEXT NOT NULL,
    max_turns           INTEGER NOT NULL DEFAULT 16 CHECK (max_turns BETWEEN 4 AND 40),
    created_at          TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
    updated_at          TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now'))
);

CREATE TABLE IF NOT EXISTS sessions (
    id                     TEXT PRIMARY KEY NOT NULL,
    lesson_id              TEXT NOT NULL REFERENCES lessons(id) ON DELETE RESTRICT,
    status                 TEXT NOT NULL CHECK (status IN ('active','completed','aborted')),
    current_milestone_idx  INTEGER NOT NULL DEFAULT 0,
    completed_grammar_json TEXT NOT NULL DEFAULT '[]',
    rolling_summary        TEXT NOT NULL DEFAULT '',
    total_turns            INTEGER NOT NULL DEFAULT 0,
    grammar_score          REAL,
    summary_json           TEXT,
    started_at             TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
    ended_at               TEXT
);

CREATE TABLE IF NOT EXISTS turns (
    id                  INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id          TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    turn_index          INTEGER NOT NULL,
    speaker             TEXT NOT NULL CHECK (speaker IN ('user','npc')),
    raw_text            TEXT NOT NULL,
    furigana_html       TEXT,
    detected_lang       TEXT NOT NULL DEFAULT 'ja',
    expression_tag      TEXT NOT NULL DEFAULT 'E01',
    coach_feedback_json TEXT,
    asr_ms              INTEGER,
    llm_ttft_ms         INTEGER,
    tts_ms              INTEGER,
    created_at          TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
    UNIQUE(session_id, turn_index, speaker)
);

CREATE TABLE IF NOT EXISTS progress_daily (
    date_key           TEXT PRIMARY KEY NOT NULL,
    sessions_completed INTEGER NOT NULL DEFAULT 0,
    total_turns        INTEGER NOT NULL DEFAULT 0,
    avg_grammar_score  REAL NOT NULL DEFAULT 0.0,
    total_speak_sec    INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX IF NOT EXISTS idx_sessions_lesson_status
    ON sessions(lesson_id, status, started_at DESC);

CREATE INDEX IF NOT EXISTS idx_turns_session_keyset
    ON turns(session_id, id DESC);
