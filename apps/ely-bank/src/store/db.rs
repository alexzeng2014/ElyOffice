//! The library database: one SQLite file under a chosen folder.

use std::{
    io,
    path::{Path, PathBuf},
    time::Duration,
};

use rusqlite::{Connection, OptionalExtension, params_from_iter};

use super::{
    blob,
    migrations::STEPS,
    model::{
        Attachment, Document, Facets, Filter, NewBlock, NewDocument, NewPaper, NewSegment, Paper,
        Profile, QuestionBlock, Segment,
    },
};

/// One opened library folder.
pub struct Library {
    root: PathBuf,
    conn: Connection,
}

impl Library {
    /// Opens, or makes, the library under `root`.
    pub fn open(root: &Path) -> io::Result<Self> {
        std::fs::create_dir_all(root.join("thumbs"))?;
        std::fs::create_dir_all(root.join("text"))?;
        let path = root.join("library.db");
        let mut conn = Connection::open(&path).map_err(db)?;
        conn.busy_timeout(Duration::from_millis(5_000))
            .map_err(db)?;
        conn.pragma_update(None, "foreign_keys", true).map_err(db)?;
        let journal: String = conn
            .query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))
            .map_err(db)?;
        let journal = if journal.eq_ignore_ascii_case("wal") {
            journal
        } else {
            let fallback: String = conn
                .query_row("PRAGMA journal_mode=DELETE", [], |row| row.get(0))
                .map_err(db)?;
            log::warn!("bank: {} takes journal {fallback}, not WAL", path.display());
            fallback
        };
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(db)?;
        let target = STEPS.len() as i64;
        if version > target {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("the library is at schema v{version}, this build reads v{target}"),
            ));
        }
        if version < target {
            let tx = conn.transaction().map_err(db)?;
            for step in &STEPS[version as usize..] {
                tx.execute_batch(step).map_err(db)?;
            }
            tx.pragma_update(None, "user_version", target).map_err(db)?;
            tx.commit().map_err(db)?;
        }
        log::info!(
            "bank: library {} at schema v{target}, journal {journal}",
            root.display()
        );
        Ok(Self {
            root: root.to_path_buf(),
            conn,
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Adds a paper.
    pub fn create_paper(&mut self, new: &NewPaper) -> io::Result<Paper> {
        let id = uuid::Uuid::new_v4().to_string();
        let now = now();
        self.conn
            .execute(
                "INSERT INTO papers (id, title, grade, subject, exam_at, duration_min,
                 school_year, term, notes, segmentation_status, status, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'none', 'ready', ?10, ?10)",
                rusqlite::params![
                    id,
                    new.title,
                    new.grade,
                    new.subject,
                    new.exam_at,
                    new.duration_min,
                    new.school_year,
                    new.term,
                    new.notes,
                    now
                ],
            )
            .map_err(db)?;
        self.paper(&id)?
            .ok_or_else(|| io::Error::other("the paper just added is not there"))
    }

    /// The papers matching `filter`.
    pub fn papers(&self, filter: &Filter) -> io::Result<Vec<Paper>> {
        let mut sql = String::from("SELECT p.* FROM papers p");
        let mut clauses: Vec<&str> = Vec::new();
        let mut args: Vec<String> = Vec::new();
        if let Some(query) = filter.query.as_ref().filter(|q| !q.trim().is_empty()) {
            sql.push_str(" JOIN paper_fts f ON f.rowid = p.rowid");
            clauses.push("paper_fts MATCH ?");
            args.push(fts_query(query));
        }
        exact(&mut clauses, &mut args, "p.grade = ?", &filter.grade);
        exact(&mut clauses, &mut args, "p.subject = ?", &filter.subject);
        exact(
            &mut clauses,
            &mut args,
            "p.school_year = ?",
            &filter.school_year,
        );
        exact(&mut clauses, &mut args, "p.term = ?", &filter.term);
        exact(&mut clauses, &mut args, "p.status = ?", &filter.status);
        exact(
            &mut clauses,
            &mut args,
            "p.segmentation_status = ?",
            &filter.segmentation,
        );
        if !clauses.is_empty() {
            sql.push_str(" WHERE ");
            sql.push_str(&clauses.join(" AND "));
        }
        sql.push_str(" ORDER BY p.updated_at DESC");
        let mut statement = self.conn.prepare(&sql).map_err(db)?;
        let rows = statement
            .query_map(params_from_iter(args.iter()), paper_row)
            .map_err(db)?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(db)
    }

    pub fn paper(&self, id: &str) -> io::Result<Option<Paper>> {
        self.conn
            .query_row(
                "SELECT id, title, grade, subject, exam_at, duration_min, school_year,
                 term, notes, segmentation_status, status, created_at, updated_at
                 FROM papers WHERE id = ?1",
                [id],
                paper_row,
            )
            .optional()
            .map_err(db)
    }

    /// Writes `paper`'s editable fields.
    pub fn update_paper(&mut self, paper: &Paper) -> io::Result<()> {
        let updated = now();
        let changed = self
            .conn
            .execute(
                "UPDATE papers SET title = ?2, grade = ?3, subject = ?4, exam_at = ?5,
                 duration_min = ?6, school_year = ?7, term = ?8, notes = ?9,
                 segmentation_status = ?10, status = ?11, updated_at = ?12
                 WHERE id = ?1",
                rusqlite::params![
                    paper.id,
                    paper.title,
                    paper.grade,
                    paper.subject,
                    paper.exam_at,
                    paper.duration_min,
                    paper.school_year,
                    paper.term,
                    paper.notes,
                    paper.segmentation_status,
                    paper.status,
                    updated
                ],
            )
            .map_err(db)?;
        match changed {
            1 => Ok(()),
            0 => Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("no paper {}", paper.id),
            )),
            _ => Err(io::Error::other("a paper match was not one row")),
        }
    }

    /// The distinct metadata values the filters offer.
    pub fn facets(&self) -> io::Result<Facets> {
        let values = |column: &str| -> io::Result<Vec<String>> {
            let sql = format!(
                "SELECT DISTINCT {column} FROM papers
                 WHERE {column} IS NOT NULL AND {column} <> '' ORDER BY {column}"
            );
            let mut statement = self.conn.prepare(&sql).map_err(db)?;
            statement
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(db)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(db)
        };
        Ok(Facets {
            grades: values("grade")?,
            subjects: values("subject")?,
            school_years: values("school_year")?,
            terms: values("term")?,
        })
    }

    /// Adds `source` as an attachment of `paper_id`.
    pub fn add_attachment(
        &mut self,
        paper_id: &str,
        source: &Path,
        kind: &str,
        name: &str,
        mime: &str,
    ) -> io::Result<Attachment> {
        let copy = blob::put(&self.root, source)?;
        let id = uuid::Uuid::new_v4().to_string();
        let created = now();
        self.conn
            .execute(
                "INSERT INTO attachments (id, paper_id, kind, name, mime, size_bytes,
                 sha256, blob_path, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                rusqlite::params![
                    id,
                    paper_id,
                    kind,
                    name,
                    mime,
                    copy.size_bytes,
                    copy.sha256,
                    copy.path,
                    created
                ],
            )
            .map_err(db)?;
        Ok(Attachment {
            id,
            paper_id: paper_id.to_string(),
            kind: kind.to_string(),
            name: name.to_string(),
            mime: mime.to_string(),
            size_bytes: copy.size_bytes,
            sha256: copy.sha256,
            blob_path: copy.path,
            created_at: created,
        })
    }

    pub fn attachments(&self, paper_id: &str) -> io::Result<Vec<Attachment>> {
        let mut statement = self
            .conn
            .prepare(
                "SELECT id, paper_id, kind, name, mime, size_bytes, sha256, blob_path, created_at
                 FROM attachments WHERE paper_id = ?1 ORDER BY created_at",
            )
            .map_err(db)?;
        let rows = statement
            .query_map([paper_id], |row| {
                Ok(Attachment {
                    id: row.get(0)?,
                    paper_id: row.get(1)?,
                    kind: row.get(2)?,
                    name: row.get(3)?,
                    mime: row.get(4)?,
                    size_bytes: row.get(5)?,
                    sha256: row.get(6)?,
                    blob_path: row.get(7)?,
                    created_at: row.get(8)?,
                })
            })
            .map_err(db)?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(db)
    }

    /// Replaces `document_id`'s blocks with `blocks`, in order.
    pub fn replace_blocks(
        &mut self,
        paper_id: &str,
        document_id: &str,
        segment_id: &str,
        blocks: &[NewBlock],
    ) -> io::Result<Vec<QuestionBlock>> {
        let tx = self.conn.transaction().map_err(db)?;
        tx.execute(
            "DELETE FROM question_blocks WHERE document_id = ?1",
            [document_id],
        )
        .map_err(db)?;
        let now = now();
        let mut ids: Vec<String> = Vec::with_capacity(blocks.len());
        for (order, block) in blocks.iter().enumerate() {
            let id = uuid::Uuid::new_v4().to_string();
            let parent = match block.parent {
                Some(index) => Some(ids.get(index).cloned().ok_or_else(|| {
                    io::Error::other(format!("a block's parent {index} is not before it"))
                })?),
                None => None,
            };
            tx.execute(
                "INSERT INTO question_blocks (id, paper_id, segment_id, document_id, parent_id,
                 level, style_key, number, title, start_page, end_page, bbox_json, confidence,
                 status, edited_after_confirm, revision, confirmed_revision, sort_order,
                 created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13,
                 'proposed', 0, 0, NULL, ?14, ?15, ?15)",
                rusqlite::params![
                    id,
                    paper_id,
                    segment_id,
                    document_id,
                    parent,
                    block.level,
                    block.style_key,
                    block.number,
                    block.title,
                    block.start_page,
                    block.end_page,
                    block.bbox_json,
                    block.confidence,
                    order as i64,
                    now
                ],
            )
            .map_err(db)?;
            ids.push(id);
        }
        tx.commit().map_err(db)?;
        self.blocks(paper_id)
    }

    pub fn blocks(&self, paper_id: &str) -> io::Result<Vec<QuestionBlock>> {
        let mut statement = self
            .conn
            .prepare(
                "SELECT id, paper_id, segment_id, document_id, parent_id, level, style_key,
                 number, title, start_page, end_page, bbox_json, confidence, status,
                 edited_after_confirm, revision, confirmed_revision, sort_order, created_at,
                 updated_at FROM question_blocks WHERE paper_id = ?1 ORDER BY sort_order",
            )
            .map_err(db)?;
        let rows = statement
            .query_map([paper_id], |row| {
                Ok(QuestionBlock {
                    id: row.get(0)?,
                    paper_id: row.get(1)?,
                    segment_id: row.get(2)?,
                    document_id: row.get(3)?,
                    parent_id: row.get(4)?,
                    level: row.get(5)?,
                    style_key: row.get(6)?,
                    number: row.get(7)?,
                    title: row.get(8)?,
                    start_page: row.get(9)?,
                    end_page: row.get(10)?,
                    bbox_json: row.get(11)?,
                    confidence: row.get(12)?,
                    status: row.get(13)?,
                    edited_after_confirm: row.get::<_, i64>(14)? != 0,
                    revision: row.get(15)?,
                    confirmed_revision: row.get(16)?,
                    sort_order: row.get(17)?,
                    created_at: row.get(18)?,
                    updated_at: row.get(19)?,
                })
            })
            .map_err(db)?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(db)
    }

    /// Marks every proposed block confirmed, and the paper too.
    pub fn confirm_blocks(&mut self, paper_id: &str) -> io::Result<usize> {
        let now = now();
        let tx = self.conn.transaction().map_err(db)?;
        let changed = tx
            .execute(
                "UPDATE question_blocks SET status = 'confirmed',
                 confirmed_revision = revision, updated_at = ?2
                 WHERE paper_id = ?1 AND status = 'proposed'",
                rusqlite::params![paper_id, now],
            )
            .map_err(db)?;
        tx.execute(
            "UPDATE papers SET segmentation_status = 'confirmed', updated_at = ?2 WHERE id = ?1",
            rusqlite::params![paper_id, now],
        )
        .map_err(db)?;
        tx.commit().map_err(db)?;
        Ok(changed)
    }

    /// Confirms one block, leaving its paper's status alone.
    pub fn confirm_block(&mut self, id: &str) -> io::Result<()> {
        self.conn
            .execute(
                "UPDATE question_blocks SET status = 'confirmed',
                 confirmed_revision = revision, updated_at = ?2 WHERE id = ?1",
                rusqlite::params![id, now()],
            )
            .map_err(db)?;
        Ok(())
    }

    pub fn delete_block(&mut self, id: &str) -> io::Result<()> {
        self.conn
            .execute("DELETE FROM question_blocks WHERE id = ?1", [id])
            .map_err(db)?;
        Ok(())
    }

    /// Writes a block's editable fields; a confirmed block is marked edited.
    pub fn update_block(&mut self, block: &QuestionBlock) -> io::Result<()> {
        let now = now();
        self.conn
            .execute(
                "UPDATE question_blocks SET parent_id = ?2, level = ?3, style_key = ?4,
                 number = ?5, title = ?6, start_page = ?7, end_page = ?8, bbox_json = ?9,
                 edited_after_confirm = CASE WHEN status = 'confirmed' THEN 1 ELSE 0 END,
                 revision = revision + 1, updated_at = ?10 WHERE id = ?1",
                rusqlite::params![
                    block.id,
                    block.parent_id,
                    block.level,
                    block.style_key,
                    block.number,
                    block.title,
                    block.start_page,
                    block.end_page,
                    block.bbox_json,
                    now
                ],
            )
            .map_err(db)?;
        Ok(())
    }

    /// Replaces a paper's blocks with `blocks`, ids and all.
    pub fn restore_blocks(&mut self, paper_id: &str, blocks: &[QuestionBlock]) -> io::Result<()> {
        let tx = self.conn.transaction().map_err(db)?;
        tx.execute(
            "DELETE FROM question_blocks WHERE paper_id = ?1",
            [paper_id],
        )
        .map_err(db)?;
        for block in blocks {
            tx.execute(
                "INSERT INTO question_blocks (id, paper_id, segment_id, document_id, parent_id,
                 level, style_key, number, title, start_page, end_page, bbox_json, confidence,
                 status, edited_after_confirm, revision, confirmed_revision, sort_order,
                 created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15,
                 ?16, ?17, ?18, ?19, ?20)",
                rusqlite::params![
                    block.id,
                    paper_id,
                    block.segment_id,
                    block.document_id,
                    block.parent_id,
                    block.level,
                    block.style_key,
                    block.number,
                    block.title,
                    block.start_page,
                    block.end_page,
                    block.bbox_json,
                    block.confidence,
                    block.status,
                    i64::from(block.edited_after_confirm),
                    block.revision,
                    block.confirmed_revision,
                    block.sort_order,
                    block.created_at,
                    block.updated_at
                ],
            )
            .map_err(db)?;
        }
        tx.commit().map_err(db)?;
        Ok(())
    }

    pub fn set_segmentation(&mut self, paper_id: &str, status: &str) -> io::Result<()> {
        self.conn
            .execute(
                "UPDATE papers SET segmentation_status = ?2, updated_at = ?3 WHERE id = ?1",
                rusqlite::params![paper_id, status, now()],
            )
            .map_err(db)?;
        Ok(())
    }

    /// Saves a numbering mapping for reuse.
    pub fn save_profile(
        &mut self,
        name: &str,
        signature: &str,
        mapping_json: &str,
        target_depth: u8,
    ) -> io::Result<Profile> {
        let id = uuid::Uuid::new_v4().to_string();
        let now = now();
        self.conn
            .execute(
                "INSERT INTO numbering_profiles (id, name, signature, mapping_json,
                 target_depth, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
                rusqlite::params![id, name, signature, mapping_json, target_depth, now],
            )
            .map_err(db)?;
        Ok(Profile {
            id,
            name: name.to_string(),
            signature: signature.to_string(),
            mapping_json: mapping_json.to_string(),
            target_depth,
        })
    }

    pub fn profile_for(&self, signature: &str) -> io::Result<Option<Profile>> {
        self.conn
            .query_row(
                "SELECT id, name, signature, mapping_json, target_depth
                 FROM numbering_profiles WHERE signature = ?1
                 ORDER BY updated_at DESC LIMIT 1",
                [signature],
                |row| {
                    Ok(Profile {
                        id: row.get(0)?,
                        name: row.get(1)?,
                        signature: row.get(2)?,
                        mapping_json: row.get(3)?,
                        target_depth: row.get(4)?,
                    })
                },
            )
            .optional()
            .map_err(db)
    }

    pub fn profiles(&self) -> io::Result<Vec<Profile>> {
        let mut statement = self
            .conn
            .prepare(
                "SELECT id, name, signature, mapping_json, target_depth
                 FROM numbering_profiles ORDER BY updated_at DESC",
            )
            .map_err(db)?;
        let rows = statement
            .query_map([], |row| {
                Ok(Profile {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    signature: row.get(2)?,
                    mapping_json: row.get(3)?,
                    target_depth: row.get(4)?,
                })
            })
            .map_err(db)?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(db)
    }

    pub fn delete_paper(&mut self, id: &str) -> io::Result<()> {
        self.conn
            .execute("DELETE FROM papers WHERE id = ?1", [id])
            .map_err(db)?;
        Ok(())
    }

    /// Adds `source` under the library and records it.
    pub fn add_document(&mut self, new: &NewDocument, source: &Path) -> io::Result<Document> {
        let copy = blob::put(&self.root, source)?;
        let id = uuid::Uuid::new_v4().to_string();
        let created = now();
        self.conn
            .execute(
                "INSERT INTO documents (id, paper_id, original_name, mime, size_bytes,
                 sha256, blob_path, engine, page_count, page_sizes, fingerprint, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                rusqlite::params![
                    id,
                    new.paper_id,
                    new.original_name,
                    new.mime,
                    copy.size_bytes,
                    copy.sha256,
                    copy.path,
                    new.engine,
                    new.page_count,
                    new.page_sizes,
                    new.fingerprint,
                    created
                ],
            )
            .map_err(db)?;
        self.document(&id)?
            .ok_or_else(|| io::Error::other("the document just added is not there"))
    }

    pub fn document(&self, id: &str) -> io::Result<Option<Document>> {
        self.conn
            .query_row(
                "SELECT id, paper_id, original_name, mime, size_bytes, sha256, blob_path,
                 engine, page_count, page_sizes, fingerprint, created_at
                 FROM documents WHERE id = ?1",
                [id],
                |row| {
                    Ok(Document {
                        id: row.get(0)?,
                        paper_id: row.get(1)?,
                        original_name: row.get(2)?,
                        mime: row.get(3)?,
                        size_bytes: row.get(4)?,
                        sha256: row.get(5)?,
                        blob_path: row.get(6)?,
                        engine: row.get(7)?,
                        page_count: row.get(8)?,
                        page_sizes: row.get(9)?,
                        fingerprint: row.get(10)?,
                        created_at: row.get(11)?,
                    })
                },
            )
            .optional()
            .map_err(db)
    }

    pub fn documents(&self, paper_id: &str) -> io::Result<Vec<Document>> {
        let mut statement = self
            .conn
            .prepare(
                "SELECT id, paper_id, original_name, mime, size_bytes, sha256, blob_path,
                 engine, page_count, page_sizes, fingerprint, created_at
                 FROM documents WHERE paper_id = ?1 ORDER BY created_at",
            )
            .map_err(db)?;
        let rows = statement
            .query_map([paper_id], |row| {
                Ok(Document {
                    id: row.get(0)?,
                    paper_id: row.get(1)?,
                    original_name: row.get(2)?,
                    mime: row.get(3)?,
                    size_bytes: row.get(4)?,
                    sha256: row.get(5)?,
                    blob_path: row.get(6)?,
                    engine: row.get(7)?,
                    page_count: row.get(8)?,
                    page_sizes: row.get(9)?,
                    fingerprint: row.get(10)?,
                    created_at: row.get(11)?,
                })
            })
            .map_err(db)?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(db)
    }

    /// Adds `segments` to `document`, in order.
    pub fn add_segments(
        &mut self,
        paper_id: &str,
        document_id: &str,
        segments: &[NewSegment],
    ) -> io::Result<Vec<Segment>> {
        let tx = self.conn.transaction().map_err(db)?;
        for (order, segment) in segments.iter().enumerate() {
            let id = uuid::Uuid::new_v4().to_string();
            tx.execute(
                "INSERT INTO segments (id, paper_id, document_id, kind, label,
                 start_page, end_page, sort_order)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                rusqlite::params![
                    id,
                    paper_id,
                    document_id,
                    segment.kind,
                    segment.label,
                    segment.start_page,
                    segment.end_page,
                    order as i64
                ],
            )
            .map_err(db)?;
        }
        tx.commit().map_err(db)?;
        self.segments(paper_id)
    }

    pub fn segments(&self, paper_id: &str) -> io::Result<Vec<Segment>> {
        let mut statement = self
            .conn
            .prepare(
                "SELECT id, paper_id, document_id, kind, label, start_page, end_page,
                 sort_order FROM segments WHERE paper_id = ?1 ORDER BY sort_order",
            )
            .map_err(db)?;
        let rows = statement
            .query_map([paper_id], |row| {
                Ok(Segment {
                    id: row.get(0)?,
                    paper_id: row.get(1)?,
                    document_id: row.get(2)?,
                    kind: row.get(3)?,
                    label: row.get(4)?,
                    start_page: row.get(5)?,
                    end_page: row.get(6)?,
                    sort_order: row.get(7)?,
                })
            })
            .map_err(db)?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(db)
    }

    /// Adds one page's size and text.
    pub fn add_page(
        &mut self,
        document_id: &str,
        page_no: i64,
        width_pt: f64,
        height_pt: f64,
        text: Option<&str>,
        thumb_path: Option<&str>,
    ) -> io::Result<()> {
        self.conn
            .execute(
                "INSERT INTO pages (document_id, page_no, width_pt, height_pt, text, thumb_path)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                rusqlite::params![document_id, page_no, width_pt, height_pt, text, thumb_path],
            )
            .map_err(db)?;
        Ok(())
    }
}

/// Whether `segments` cover pages 1..=page_count exactly once.
pub fn check_segments(segments: &[NewSegment], page_count: i64) -> Result<(), String> {
    if page_count < 1 {
        return Err("the document has no pages".into());
    }
    let mut bounds: Vec<(i64, i64)> = Vec::with_capacity(segments.len());
    for segment in segments {
        if !matches!(
            segment.kind.as_str(),
            "paper" | "answer" | "listening" | "other"
        ) {
            return Err(format!("unknown segment kind {}", segment.kind));
        }
        if segment.start_page < 1 || segment.end_page < segment.start_page {
            return Err(format!(
                "pages {}..{} are not a range",
                segment.start_page, segment.end_page
            ));
        }
        if segment.end_page > page_count {
            return Err(format!(
                "pages {}..{} pass the document's {page_count}",
                segment.start_page, segment.end_page
            ));
        }
        bounds.push((segment.start_page, segment.end_page));
    }
    bounds.sort_unstable();
    let mut next = 1;
    for (start, end) in &bounds {
        if *start != next {
            return Err(format!("page {next} is not covered exactly once"));
        }
        next = end + 1;
    }
    if next != page_count + 1 {
        return Err(format!("page {next} is not covered exactly once"));
    }
    Ok(())
}

fn exact(
    clauses: &mut Vec<&'static str>,
    args: &mut Vec<String>,
    clause: &'static str,
    value: &Option<String>,
) {
    if let Some(value) = value.as_ref().filter(|value| !value.is_empty()) {
        clauses.push(clause);
        args.push(value.clone());
    }
}

fn paper_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Paper> {
    Ok(Paper {
        id: row.get(0)?,
        title: row.get(1)?,
        grade: row.get(2)?,
        subject: row.get(3)?,
        exam_at: row.get(4)?,
        duration_min: row.get(5)?,
        school_year: row.get(6)?,
        term: row.get(7)?,
        notes: row.get(8)?,
        segmentation_status: row.get(9)?,
        status: row.get(10)?,
        created_at: row.get(11)?,
        updated_at: row.get(12)?,
    })
}

fn fts_query(query: &str) -> String {
    format!("\"{}\"", query.trim().replace('"', "\"\""))
}

fn now() -> String {
    jiff::Timestamp::now().to_string()
}

fn db(error: rusqlite::Error) -> io::Error {
    io::Error::other(format!("library: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library() -> (tempfile::TempDir, Library) {
        let dir = tempfile::tempdir().expect("a temp dir");
        let library = Library::open(dir.path()).expect("the library opens");
        (dir, library)
    }

    fn paper(title: &str, subject: &str) -> NewPaper {
        NewPaper {
            title: title.into(),
            subject: Some(subject.into()),
            ..NewPaper::default()
        }
    }

    #[test]
    fn papers_are_created_listed_and_searched() {
        let (_dir, mut library) = library();
        let math = library
            .create_paper(&paper("Math Final 2024", "Math"))
            .expect("a paper");
        library
            .create_paper(&paper("English Listening", "English"))
            .expect("a paper");
        assert_eq!(library.papers(&Filter::default()).expect("papers").len(), 2);
        let found = library
            .papers(&Filter {
                query: Some("Math".into()),
                ..Filter::default()
            })
            .expect("search");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, math.id);
        let by_subject = library
            .papers(&Filter {
                subject: Some("English".into()),
                ..Filter::default()
            })
            .expect("filter");
        assert_eq!(by_subject.len(), 1);
        assert_eq!(by_subject[0].title, "English Listening");
    }

    #[test]
    fn an_updated_title_is_what_search_finds() {
        let (_dir, mut library) = library();
        let mut paper = library
            .create_paper(&paper("Old Title", "Math"))
            .expect("a paper");
        paper.title = "New Title".into();
        library.update_paper(&paper).expect("the update");
        let old = library
            .papers(&Filter {
                query: Some("Old".into()),
                ..Filter::default()
            })
            .expect("search");
        assert!(old.is_empty());
        let new = library
            .papers(&Filter {
                query: Some("New".into()),
                ..Filter::default()
            })
            .expect("search");
        assert_eq!(new.len(), 1);
    }

    #[test]
    fn facets_list_each_value_once() {
        let (_dir, mut library) = library();
        for (title, grade, subject) in [
            ("A", "Grade 1", "Math"),
            ("B", "Grade 1", "English"),
            ("C", "Grade 2", "Math"),
        ] {
            library
                .create_paper(&NewPaper {
                    title: title.into(),
                    grade: Some(grade.into()),
                    subject: Some(subject.into()),
                    ..NewPaper::default()
                })
                .expect("a paper");
        }
        let facets = library.facets().expect("facets");
        assert_eq!(facets.grades, ["Grade 1", "Grade 2"]);
        assert_eq!(facets.subjects, ["English", "Math"]);
        assert!(facets.school_years.is_empty());
    }

    #[test]
    fn deleting_a_paper_removes_its_documents_and_segments() {
        let (dir, mut library) = library();
        let paper = library
            .create_paper(&paper("试卷", "数学"))
            .expect("a paper");
        let source = dir.path().join("source.pdf");
        std::fs::write(&source, b"%PDF-1.4 test").expect("the source");
        let document = library
            .add_document(
                &NewDocument {
                    paper_id: paper.id.clone(),
                    original_name: "source.pdf".into(),
                    mime: "application/pdf".into(),
                    engine: "mupdf".into(),
                    page_sizes: "[]".into(),
                    page_count: 1,
                    fingerprint: None,
                },
                &source,
            )
            .expect("the document");
        library
            .add_segments(
                &paper.id,
                &document.id,
                &[NewSegment {
                    kind: "paper".into(),
                    label: String::new(),
                    start_page: 1,
                    end_page: 1,
                }],
            )
            .expect("segments");
        library.delete_paper(&paper.id).expect("the delete");
        assert_eq!(library.documents(&paper.id).expect("documents").len(), 0);
        assert_eq!(library.segments(&paper.id).expect("segments").len(), 0);
    }

    #[test]
    fn one_blob_is_kept_for_the_same_bytes() {
        let (dir, mut library) = library();
        let paper = library
            .create_paper(&paper("试卷", "数学"))
            .expect("a paper");
        let source = dir.path().join("same.docx");
        std::fs::write(&source, b"the same bytes").expect("the source");
        let new = NewDocument {
            paper_id: paper.id.clone(),
            original_name: "same.docx".into(),
            mime: "application/vnd.openxmlformats-officedocument.wordprocessingml.document".into(),
            engine: "lok".into(),
            page_sizes: "[]".into(),
            page_count: 1,
            fingerprint: None,
        };
        let first = library.add_document(&new, &source).expect("the first");
        let second = library.add_document(&new, &source).expect("the second");
        assert_eq!(first.sha256, second.sha256);
        assert_eq!(first.blob_path, second.blob_path);
        assert!(dir.path().join(&first.blob_path).is_file());
    }

    #[test]
    fn two_libraries_keep_their_own_papers() {
        let one = tempfile::tempdir().expect("a temp dir");
        let two = tempfile::tempdir().expect("a temp dir");
        let mut first = Library::open(one.path()).expect("the first");
        let second = Library::open(two.path()).expect("the second");
        first
            .create_paper(&paper("第一库", "数学"))
            .expect("a paper");
        assert_eq!(first.papers(&Filter::default()).expect("papers").len(), 1);
        assert!(
            second
                .papers(&Filter::default())
                .expect("papers")
                .is_empty()
        );
    }

    #[test]
    fn a_reopened_library_keeps_its_papers() {
        let dir = tempfile::tempdir().expect("a temp dir");
        {
            let mut library = Library::open(dir.path()).expect("the library opens");
            library
                .create_paper(&paper("留下的试卷", "物理"))
                .expect("a paper");
        }
        let library = Library::open(dir.path()).expect("it reopens");
        assert_eq!(library.papers(&Filter::default()).expect("papers").len(), 1);
    }

    #[test]
    fn segments_must_cover_every_page_once() {
        let segment = |start, end| NewSegment {
            kind: "paper".into(),
            label: String::new(),
            start_page: start,
            end_page: end,
        };
        assert!(check_segments(&[segment(1, 3)], 3).is_ok());
        assert!(check_segments(&[segment(1, 2), segment(3, 3)], 3).is_ok());
        assert!(check_segments(&[segment(1, 2)], 3).is_err());
        assert!(check_segments(&[segment(1, 2), segment(2, 3)], 3).is_err());
        assert!(check_segments(&[segment(1, 4)], 3).is_err());
        assert!(check_segments(&[], 3).is_err());
    }
}
