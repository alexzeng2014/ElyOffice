//! Rows of the library.

/// A paper, the unit that is saved and searched.
#[derive(Clone, Debug, PartialEq)]
pub struct Paper {
    pub id: String,
    pub title: String,
    pub grade: Option<String>,
    pub subject: Option<String>,
    pub exam_at: Option<String>,
    pub duration_min: Option<i64>,
    pub school_year: Option<String>,
    pub term: Option<String>,
    pub notes: String,
    pub segmentation_status: String,
    pub status: String,
    pub created_at: String,
    pub updated_at: String,
}

/// A paper before it is stored.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NewPaper {
    pub title: String,
    pub grade: Option<String>,
    pub subject: Option<String>,
    pub exam_at: Option<String>,
    pub duration_min: Option<i64>,
    pub school_year: Option<String>,
    pub term: Option<String>,
    pub notes: String,
}

/// What a paper list shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filter {
    pub grade: Option<String>,
    pub subject: Option<String>,
    pub school_year: Option<String>,
    pub term: Option<String>,
    pub status: Option<String>,
    pub segmentation: Option<String>,
    pub query: Option<String>,
}

/// One original file.
#[derive(Clone, Debug, PartialEq)]
pub struct Document {
    pub id: String,
    pub paper_id: String,
    pub original_name: String,
    pub mime: String,
    pub size_bytes: i64,
    pub sha256: String,
    pub blob_path: String,
    pub engine: String,
    pub page_count: i64,
    pub page_sizes: String,
    pub fingerprint: Option<String>,
    pub created_at: String,
}

/// A file to add.
#[derive(Clone, Debug, PartialEq)]
pub struct NewDocument {
    pub paper_id: String,
    pub original_name: String,
    pub mime: String,
    pub engine: String,
    pub page_sizes: String,
    pub page_count: i64,
    pub fingerprint: Option<String>,
}

/// A page range of one document.
#[derive(Clone, Debug, PartialEq)]
pub struct Segment {
    pub id: String,
    pub paper_id: String,
    pub document_id: String,
    pub kind: String,
    pub label: String,
    pub start_page: i64,
    pub end_page: i64,
    pub sort_order: i64,
}

/// A segment to add.
#[derive(Clone, Debug, PartialEq)]
pub struct NewSegment {
    pub kind: String,
    pub label: String,
    pub start_page: i64,
    pub end_page: i64,
}

/// A file that is not cut into pages.
#[derive(Clone, Debug, PartialEq)]
pub struct Attachment {
    pub id: String,
    pub paper_id: String,
    pub kind: String,
    pub name: String,
    pub mime: String,
    pub size_bytes: i64,
    pub sha256: String,
    pub blob_path: String,
    pub created_at: String,
}

/// A question block as stored.
#[derive(Clone, Debug, PartialEq)]
pub struct QuestionBlock {
    pub id: String,
    pub paper_id: String,
    pub segment_id: String,
    pub document_id: String,
    pub parent_id: Option<String>,
    pub level: u8,
    pub style_key: Option<String>,
    pub number: Option<String>,
    pub title: Option<String>,
    pub start_page: i64,
    pub end_page: i64,
    pub bbox_json: String,
    pub confidence: f32,
    pub status: String,
    pub edited_after_confirm: bool,
    pub revision: i64,
    pub confirmed_revision: Option<i64>,
    pub sort_order: i64,
    pub created_at: String,
    pub updated_at: String,
}

/// A block before it is stored; `parent` is its index in the same list.
#[derive(Clone, Debug, PartialEq)]
pub struct NewBlock {
    pub parent: Option<usize>,
    pub level: u8,
    pub style_key: String,
    pub number: String,
    pub title: String,
    pub start_page: i64,
    pub end_page: i64,
    pub bbox_json: String,
    pub confidence: f32,
}

/// A saved numbering mapping.
#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub signature: String,
    pub mapping_json: String,
    pub target_depth: u8,
}

/// The values the filters offer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facets {
    pub grades: Vec<String>,
    pub subjects: Vec<String>,
    pub school_years: Vec<String>,
    pub terms: Vec<String>,
}

/// A stored file's bytes.
#[derive(Clone, Debug, PartialEq)]
pub struct Blob {
    pub sha256: String,
    pub size_bytes: i64,
    pub path: String,
}
