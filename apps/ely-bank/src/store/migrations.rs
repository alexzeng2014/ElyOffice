//! Schema steps, applied in order.

pub(super) const STEPS: &[&str] = &[STEP_ONE];

const STEP_ONE: &str = r#"
CREATE TABLE papers (
  id                  TEXT PRIMARY KEY,
  title               TEXT NOT NULL,
  grade               TEXT,
  subject             TEXT,
  exam_at             TEXT,
  duration_min        INTEGER,
  school_year         TEXT,
  term                TEXT,
  notes               TEXT NOT NULL DEFAULT '',
  segmentation_status TEXT NOT NULL DEFAULT 'none'
                      CHECK (segmentation_status IN ('none','proposed','confirmed')),
  status              TEXT NOT NULL DEFAULT 'ready'
                      CHECK (status IN ('draft','ready','archived')),
  created_at          TEXT NOT NULL,
  updated_at          TEXT NOT NULL
);

CREATE TABLE documents (
  id             TEXT PRIMARY KEY,
  paper_id       TEXT NOT NULL REFERENCES papers(id) ON DELETE CASCADE,
  original_name  TEXT NOT NULL,
  mime           TEXT NOT NULL,
  size_bytes     INTEGER NOT NULL,
  sha256         TEXT NOT NULL,
  blob_path      TEXT NOT NULL,
  engine         TEXT NOT NULL CHECK (engine IN ('lok','mupdf')),
  page_count     INTEGER NOT NULL,
  page_sizes     TEXT NOT NULL,
  fingerprint    TEXT,
  created_at     TEXT NOT NULL
);

CREATE TABLE segments (
  id          TEXT PRIMARY KEY,
  paper_id    TEXT NOT NULL REFERENCES papers(id) ON DELETE CASCADE,
  document_id TEXT NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
  kind        TEXT NOT NULL CHECK (kind IN ('paper','answer','listening','other')),
  label       TEXT NOT NULL DEFAULT '',
  start_page  INTEGER NOT NULL,
  end_page    INTEGER NOT NULL,
  sort_order  INTEGER NOT NULL DEFAULT 0,
  CHECK (start_page >= 1 AND start_page <= end_page)
);

CREATE TABLE attachments (
  id          TEXT PRIMARY KEY,
  paper_id    TEXT NOT NULL REFERENCES papers(id) ON DELETE CASCADE,
  kind        TEXT NOT NULL DEFAULT 'other'
              CHECK (kind IN ('listening','attachment','other')),
  name        TEXT NOT NULL,
  mime        TEXT NOT NULL,
  size_bytes  INTEGER NOT NULL,
  sha256      TEXT NOT NULL,
  blob_path   TEXT NOT NULL,
  created_at  TEXT NOT NULL
);

CREATE TABLE pages (
  document_id TEXT NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
  page_no     INTEGER NOT NULL,
  width_pt    REAL NOT NULL,
  height_pt   REAL NOT NULL,
  text        TEXT,
  thumb_path  TEXT,
  PRIMARY KEY (document_id, page_no)
);

CREATE TABLE question_blocks (
  id                    TEXT PRIMARY KEY,
  paper_id              TEXT NOT NULL REFERENCES papers(id) ON DELETE CASCADE,
  segment_id            TEXT NOT NULL REFERENCES segments(id) ON DELETE CASCADE,
  document_id           TEXT NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
  parent_id             TEXT REFERENCES question_blocks(id) ON DELETE CASCADE,
  level                 INTEGER NOT NULL CHECK (level BETWEEN 1 AND 3),
  style_key             TEXT,
  number                TEXT,
  title                 TEXT,
  start_page            INTEGER NOT NULL,
  end_page              INTEGER NOT NULL,
  bbox_json             TEXT NOT NULL,
  confidence            REAL NOT NULL DEFAULT 0,
  status                TEXT NOT NULL DEFAULT 'proposed'
                        CHECK (status IN ('proposed','confirmed')),
  edited_after_confirm  INTEGER NOT NULL DEFAULT 0,
  revision              INTEGER NOT NULL DEFAULT 0,
  confirmed_revision    INTEGER,
  sort_order            INTEGER NOT NULL,
  created_at            TEXT NOT NULL,
  updated_at            TEXT NOT NULL,
  CHECK (start_page >= 1 AND start_page <= end_page)
);

CREATE TABLE numbering_profiles (
  id           TEXT PRIMARY KEY,
  name         TEXT NOT NULL,
  signature    TEXT NOT NULL,
  mapping_json TEXT NOT NULL,
  target_depth INTEGER NOT NULL DEFAULT 2,
  created_at   TEXT NOT NULL,
  updated_at   TEXT NOT NULL
);

CREATE INDEX idx_papers_meta ON papers(grade, subject, exam_at);
CREATE INDEX idx_documents_paper ON documents(paper_id);
CREATE INDEX idx_segments_paper ON segments(paper_id, sort_order);
CREATE INDEX idx_qblocks_paper ON question_blocks(paper_id, sort_order);
CREATE INDEX idx_qblocks_parent ON question_blocks(parent_id, sort_order);
CREATE INDEX idx_qblocks_doc ON question_blocks(document_id, start_page);

CREATE VIRTUAL TABLE paper_fts USING fts5(
  title, notes, content, tokenize='unicode61'
);

CREATE TRIGGER papers_ai AFTER INSERT ON papers BEGIN
  INSERT INTO paper_fts(rowid, title, notes, content)
  VALUES (new.rowid, new.title, new.notes, '');
END;

CREATE TRIGGER papers_ad AFTER DELETE ON papers BEGIN
  DELETE FROM paper_fts WHERE rowid = old.rowid;
END;

CREATE TRIGGER papers_au AFTER UPDATE ON papers BEGIN
  DELETE FROM paper_fts WHERE rowid = old.rowid;
  INSERT INTO paper_fts(rowid, title, notes, content)
  VALUES (new.rowid, new.title, new.notes, '');
END;
"#;
