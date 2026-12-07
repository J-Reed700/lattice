//! What cites a source version: the one list of the tables whose rows name
//! versions. The course's list of sources keeps a version some row cites, and
//! a version's usage lists the rows that use it; both are built from `CITING`,
//! so a table that starts to cite versions is added here and nowhere else.
//!
//! A row cites whether or not what it cites is current. A deep dive that its
//! section has since left behind stays stored until a new one replaces it or
//! its lesson is reset, and it still names its sources, so every stored row of
//! it counts.

/// A table whose rows cite source versions. Its rows are named `c`, and a
/// row's lesson `l`.
struct Citing {
    /// What a listed row is called in a version's usage.
    kind: &'static str,
    table: &'static str,
    /// Ties a row to the course that `{program}` stands for.
    scope: &'static str,
    /// The column holding the JSON array of the version ids a row cites.
    ids: &'static str,
    /// Which rows keep a version in the course's list of sources.
    kept: &'static str,
    /// Which rows are listed as using a version.
    listed: &'static str,
    /// What a listed row is titled.
    title: &'static str,
    /// What a version's listed rows are ordered by, after their lesson.
    order: &'static str,
}

/// A row of a table scoped by lesson: its lesson belongs to the course.
const OF_LESSONS_OF_COURSE: &str =
    "c.lesson_id IN (SELECT id FROM learning_lessons WHERE program_id={program})";
/// A row of a table that names its course.
const OF_COURSE: &str = "c.program_id={program}";
const EVERY_ROW: &str = "1=1";

const CITING: &[Citing] = &[
    Citing {
        kind: "lesson_block",
        table: "learning_blocks",
        scope: OF_LESSONS_OF_COURSE,
        ids: "c.source_ids_json",
        kept: EVERY_ROW,
        listed: EVERY_ROW,
        title: "c.title",
        order: "c.ordinal",
    },
    Citing {
        kind: "deep_dive",
        table: "learning_block_deep_dives",
        scope: OF_LESSONS_OF_COURSE,
        ids: "c.source_ids_json",
        kept: EVERY_ROW,
        listed: EVERY_ROW,
        title: "(SELECT b.title FROM learning_blocks b WHERE b.lesson_id=c.lesson_id AND b.ordinal=c.ordinal)",
        order: "c.ordinal",
    },
    Citing {
        kind: "assessment_question",
        table: "learning_assessment_candidates",
        scope: OF_COURSE,
        ids: "c.source_version_ids_json",
        kept: "c.review_status<>'dropped'",
        listed: "c.review_status='agreed'",
        title: "c.prompt",
        order: "c.rowid",
    },
    Citing {
        kind: "recall_draft",
        table: "learning_card_drafts",
        scope: OF_COURSE,
        ids: "c.source_ids_json",
        kept: EVERY_ROW,
        listed: "c.status='pending'",
        title: "c.question",
        order: "c.created_at",
    },
    Citing {
        kind: "accepted_recall_card",
        table: "learning_card_origins",
        scope: OF_COURSE,
        ids: "c.source_ids_json",
        kept: EVERY_ROW,
        listed: EVERY_ROW,
        title: "(SELECT q.question FROM study_cards q WHERE q.id=c.card_id)",
        order: "c.accepted_at",
    },
];

impl Citing {
    /// Whether a row cites the version that the SQL expression `version` gives.
    fn row_cites(&self, version: &str) -> String {
        format!(
            "EXISTS(SELECT 1 FROM json_each({}) WHERE value={version})",
            self.ids
        )
    }

    /// Ties a row to the course that the SQL expression `program` gives.
    fn in_course(&self, program: &str) -> String {
        self.scope.replace("{program}", program)
    }
}

/// The condition that the version `version` of the course `program` is cited
/// by a row that keeps it in the course's list of sources, where each is an
/// SQL expression.
pub(crate) fn kept_by(version: &str, program: &str) -> String {
    CITING
        .iter()
        .map(|citing| {
            format!(
                "EXISTS(SELECT 1 FROM {} c WHERE {} AND {} AND {})",
                citing.table,
                citing.in_course(program),
                citing.kept,
                citing.row_cites(version),
            )
        })
        .collect::<Vec<_>>()
        .join(" OR ")
}

/// For each citing table, what its rows are listed as and the query that
/// lists those that use a version: it takes the course's id, then the
/// version's, and gives each row's lesson id and title and its own title.
pub(super) fn usage_queries() -> impl Iterator<Item = (&'static str, String)> {
    CITING.iter().map(|citing| {
        let sql = format!(
            "SELECT l.id lesson_id, l.title lesson_title, {title} ref_title \
             FROM {table} c JOIN learning_lessons l ON l.id=c.lesson_id \
             WHERE {scope} AND {listed} AND {cites} \
             ORDER BY l.ordinal, {order}",
            title = citing.title,
            table = citing.table,
            scope = citing.in_course("?"),
            listed = citing.listed,
            cites = citing.row_cites("?"),
            order = citing.order,
        );
        (citing.kind, sql)
    })
}
