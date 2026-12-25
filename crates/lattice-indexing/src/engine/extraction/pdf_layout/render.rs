//! Grouping runs into lines and rendering them as markdown headings, tables and text.

use std::collections::{BTreeMap, HashMap};

use lattice_core::domain::value_objects::section_identifier::SectionIdentifier;

use super::{
    Line, PageLayout, Run, DEEPEST_HEADING_LEVEL, HEADING_RATIO, MAX_HEADING_CHARS,
    MAX_MARKDOWN_HEADING_LEVEL, MIN_TABLE_COLUMNS, MIN_TABLE_ROWS,
};

/// Document-wide typographic measurements computed once across every page.
pub(super) struct DocumentTypography {
    pub(super) body: f32,
    tiers: Vec<u32>,
    bold_marks: bool,
    ignore_rotated: bool,
    tolerance: f32,
    /// Resolved markdown levels for numbered headings whose dotted parent also
    /// appears as a heading in the same PDF, so subsections sharing a font tier
    /// with their parent still nest underneath it.
    numbered_levels: HashMap<String, usize>,
}

impl DocumentTypography {
    pub(super) fn analyze(pages: &[PageLayout]) -> Self {
        let ignore_rotated = upright_dominates(pages);
        let body = body_size(pages, ignore_rotated);
        let tiers = heading_tiers(pages, body, ignore_rotated);
        let bold_marks = bold_stands_out(pages, body, ignore_rotated);
        let tolerance = (body * 0.6).max(4.0);
        let mut typography = Self {
            body,
            tiers,
            bold_marks,
            ignore_rotated,
            tolerance,
            numbered_levels: HashMap::new(),
        };
        typography.numbered_levels = typography.resolve_numbered_levels(pages);
        typography
    }

    /// Whether `line` participates in normal document typography rather than
    /// being a rotated decorative overlay (margin stamp, diagonal watermark).
    fn counts(&self, line: &Line) -> bool {
        line_counts(line, self.ignore_rotated)
    }

    /// Font-tier / bold markdown level for a line, before dotted-section
    /// parent-child refinement.
    fn base_heading_level(&self, line: &Line) -> Option<usize> {
        if self.body <= 0.0 || !self.counts(line) || !is_heading_shaped(line) {
            return None;
        }
        let size = line.size();
        // Bold body-size lines sit below every size tier.
        let deepest = (2 + self.tiers.len()).min(DEEPEST_HEADING_LEVEL);
        if size >= self.body * HEADING_RATIO && !self.tiers.is_empty() {
            let tier = self
                .tiers
                .iter()
                .position(|tier| *tier == bucket(size))
                .unwrap_or(self.tiers.len());
            return Some((2 + tier).min(DEEPEST_HEADING_LEVEL));
        }
        // A bold run at body size is the other way documents mark a subheading.
        if self.bold_marks && line.bold() && size >= self.body {
            return Some(deepest);
        }
        None
    }

    /// Compute monotonic markdown depths for numbered PDF headings so a
    /// subsection (`3.1 Data`, `3.1.1 Web`) that shares a font tier with its
    /// parent (`3 Pre-Training`) nests strictly beneath it, while leaving
    /// unnumbered headings and already-nested font tiers untouched.
    fn resolve_numbered_levels(&self, pages: &[PageLayout]) -> HashMap<String, usize> {
        let mut base_by_id: HashMap<String, (usize, usize)> = HashMap::new();
        for line in pages.iter().flat_map(|page| page.lines.iter()) {
            let Some(base_level) = self.base_heading_level(line) else {
                continue;
            };
            let Some((id, depth)) = heading_section_id(&line.text()) else {
                continue;
            };
            base_by_id
                .entry(id)
                .and_modify(|(existing_level, _)| {
                    *existing_level = (*existing_level).min(base_level)
                })
                .or_insert((base_level, depth));
        }

        let mut ordered: Vec<(String, usize, usize)> = base_by_id
            .into_iter()
            .map(|(id, (base_level, depth))| (id, base_level, depth))
            .collect();
        ordered.sort_by(|a, b| a.2.cmp(&b.2).then_with(|| a.0.cmp(&b.0)));

        let mut resolved: HashMap<String, usize> = HashMap::with_capacity(ordered.len());
        for (id, base_level, _) in ordered {
            let mut level = base_level;
            let mut ancestor = parent_section_id(&id);
            while let Some(parent) = ancestor {
                if let Some(&parent_level) = resolved.get(parent) {
                    level = level.max(parent_level + 1).min(MAX_MARKDOWN_HEADING_LEVEL);
                    break;
                }
                ancestor = parent_section_id(parent);
            }
            resolved.insert(id, level);
        }
        resolved
    }

    /// The markdown level for a line, or `None` if it is body text.
    ///
    /// Known failure mode: a document typeset entirely in one size, and with no
    /// bold that stands out, has no headings (correctly — there is nothing to find).
    fn heading_level(&self, line: &Line) -> Option<usize> {
        let base_level = self.base_heading_level(line)?;
        if let Some((id, _)) = heading_section_id(&line.text()) {
            if let Some(&resolved) = self.numbered_levels.get(&id) {
                return Some(resolved.max(base_level).min(MAX_MARKDOWN_HEADING_LEVEL));
            }
        }
        Some(base_level)
    }
}

/// Extract a leading numbered section identifier (`3`, `3.1`, `3.1.2`,
/// `706.07(a)`) and its structural depth from a PDF heading line, ignoring
/// leading `0.x` decimals and lines without a following alphabetic title word.
fn heading_section_id(text: &str) -> Option<(String, usize)> {
    let mut words = text.split_whitespace();
    let first = words.next()?;
    let second = words.next()?;
    if !second.chars().next().is_some_and(char::is_alphabetic) {
        return None;
    }
    let cleaned = first.trim_start_matches('§').trim_end_matches('.');
    if cleaned.split('.').next() == Some("0") {
        return None;
    }
    if let Some(parsed) = SectionIdentifier::parse(cleaned) {
        return Some((cleaned.to_owned(), parsed.depth));
    }
    // `SectionIdentifier::parse` rejects 1–2 digit single-segment numbers to
    // avoid matching prose counts, whereas a font-promoted PDF heading like
    // `3 Pre-Training` is a genuine top-level section (depth 2).
    if !cleaned.is_empty()
        && cleaned.len() <= 2
        && cleaned.bytes().all(|b| b.is_ascii_digit())
        && cleaned.bytes().any(|b| b != b'0')
    {
        return Some((cleaned.to_owned(), 2));
    }
    None
}

/// Strip one structural level from a section identifier (`3.1.2` → `3.1`,
/// `3.1` → `3`, `706.07(a)(1)` → `706.07(a)`, `706.07(a)` → `706.07`).
fn parent_section_id(id: &str) -> Option<&str> {
    if id.ends_with(')') {
        let (prefix, _) = id.rsplit_once('(')?;
        return (!prefix.is_empty()).then_some(prefix);
    }
    let (prefix, _) = id.rsplit_once('.')?;
    (!prefix.is_empty()).then_some(prefix)
}

/// Group runs into visual lines, keeping the order the producer wrote them in.
///
/// Reading order is the producer's, not the geometry's. A two-column page is
/// normally written one column at a time, so sorting by descending y would
/// interleave the columns and destroy sentences; a page written row by row
/// across both columns still groups correctly here, because those runs are
/// adjacent in the stream. The cost is that a line whose runs are written out
/// of order (all the bold ones first, say) splits into several lines.
pub(super) fn group_lines(runs: Vec<Run>) -> Vec<Line> {
    let mut lines: Vec<Line> = Vec::new();
    for run in runs {
        let tolerance = (run.size * 0.35).max(1.0);
        match lines.last_mut() {
            Some(line) if line.rotated() == run.rotated && (line.y - run.y).abs() <= tolerance => {
                line.runs.push(run)
            }
            _ => lines.push(Line {
                y: run.y,
                runs: vec![run],
            }),
        }
    }
    for line in &mut lines {
        line.runs.sort_by(|left, right| left.x.total_cmp(&right.x));
    }
    lines
}

/// Whether upright horizontal text dominates the document.
///
/// When true, rotated lines (vertical arXiv margin stamps, diagonal watermarks)
/// are decorative overlays and must not distort body size or hijack heading
/// tiers. When false (e.g. a landscape PDF whose entire content stream is
/// rotated 90°), rotated lines are treated as normal text.
fn upright_dominates(pages: &[PageLayout]) -> bool {
    let (mut upright, mut rotated) = (0usize, 0usize);
    for line in pages.iter().flat_map(|page| page.lines.iter()) {
        let chars = line.char_count();
        if line.rotated() {
            rotated += chars;
        } else {
            upright += chars;
        }
    }
    upright > rotated
}

/// Round a size into half-point buckets so that 11.999 and 12.0 are one tier.
fn bucket(size: f32) -> u32 {
    (size.max(0.0) * 2.0).round() as u32
}

fn line_counts(line: &Line, ignore_rotated: bool) -> bool {
    !(ignore_rotated && line.rotated())
}

/// Iterate lines that participate in document-wide typography measurements.
fn countable_lines(pages: &[PageLayout], ignore_rotated: bool) -> impl Iterator<Item = &Line> {
    pages
        .iter()
        .flat_map(|page| page.lines.iter())
        .filter(move |line| line_counts(line, ignore_rotated))
}

/// The document's body size: the size that sets the most characters.
///
/// A mode rather than a mean, because a mean is dragged upward by title pages
/// and downward by footnotes, and the body size is what every other decision
/// here is relative to.
fn body_size(pages: &[PageLayout], ignore_rotated: bool) -> f32 {
    let mut weights: BTreeMap<u32, usize> = BTreeMap::new();
    for line in countable_lines(pages, ignore_rotated) {
        *weights.entry(bucket(line.size())).or_default() += line.char_count();
    }
    weights
        .into_iter()
        // Ties go to the smaller size: body text outnumbers headings, so a tie
        // means the larger tier is decoration.
        .max_by_key(|(size, weight)| (*weight, std::cmp::Reverse(*size)))
        .map(|(size, _)| size as f32 / 2.0)
        .unwrap_or(0.0)
}

/// Size buckets that count as headings, largest first.
fn heading_tiers(pages: &[PageLayout], body: f32, ignore_rotated: bool) -> Vec<u32> {
    if body <= 0.0 {
        return Vec::new();
    }
    let mut tiers: Vec<u32> = countable_lines(pages, ignore_rotated)
        .filter(|line| line.size() >= body * HEADING_RATIO && is_heading_shaped(line))
        .map(|line| bucket(line.size()))
        .collect();
    tiers.sort_unstable();
    tiers.dedup();
    tiers.reverse();
    tiers
}

/// Whether bold marks anything at body size: bold sets less than half of the
/// body-size characters. A body that reads as bold throughout, as one does in
/// a typeface whose regular stems pass the bold-stem bar, marks nothing by it.
fn bold_stands_out(pages: &[PageLayout], body: f32, ignore_rotated: bool) -> bool {
    let (mut bold, mut all) = (0usize, 0usize);
    for run in countable_lines(pages, ignore_rotated)
        .flat_map(|line| line.runs.iter())
        .filter(|run| bucket(run.size) == bucket(body))
    {
        let characters = run.text.chars().count();
        all += characters;
        if run.bold {
            bold += characters;
        }
    }
    bold.saturating_mul(2) < all
}

/// A heading must be short enough that the chunker will recognise it.
fn is_heading_shaped(line: &Line) -> bool {
    let text = line.text();
    !text.is_empty() && text.chars().count() <= MAX_HEADING_CHARS
}

/// Longest cell text a table row may carry. A cell is a datum; a sentence
/// that happens to start at a shared x is prose in a column layout.
const MAX_TABLE_CELL_CHARS: usize = 40;

/// Columns shared by a candidate table block, if there are enough of them.
///
/// Every run of every row must sit on one of the columns. That strictness is
/// deliberate: a two-column page of prose has its lines starting at exactly
/// two x-positions with words scattered between them, and admitting it as a
/// table would shred paragraphs into cells. The cost is that a table whose
/// cells are kerned into several positioned runs is not recognised.
///
/// Known failure modes: right-aligned numeric columns anchor at a different x
/// per row and will not cluster; a cell that wraps becomes its own row; a
/// three-column table with a merged cell is rejected.
fn table_columns(lines: &[Line], tolerance: f32) -> Option<Vec<f32>> {
    let first = lines.first()?;
    if first.runs.len() < MIN_TABLE_COLUMNS {
        return None;
    }
    let mut columns: Vec<f32> = Vec::new();
    for run in &first.runs {
        if !columns.iter().any(|x| (x - run.x).abs() <= tolerance) {
            columns.push(run.x);
        }
    }
    if columns.len() < MIN_TABLE_COLUMNS {
        return None;
    }
    for line in lines {
        if line.runs.len() != columns.len() {
            return None;
        }
        let aligned = line.runs.iter().all(|run| {
            run.text.chars().count() <= MAX_TABLE_CELL_CHARS
                && columns.iter().any(|x| (x - run.x).abs() <= tolerance)
        });
        if !aligned {
            return None;
        }
    }
    Some(columns)
}

/// The longest run of consecutive lines from `start` that share columns.
fn table_block(
    lines: &[Line],
    headings: &[bool],
    start: usize,
    tolerance: f32,
) -> Option<(usize, Vec<f32>)> {
    let mut end = start;
    let mut columns = None;
    while let Some(line) = lines.get(end) {
        if line.runs.len() < MIN_TABLE_COLUMNS || headings.get(end) == Some(&true) {
            break;
        }
        let candidate = lines
            .get(start..=end)
            .and_then(|block| table_columns(block, tolerance));
        match candidate {
            Some(found) => {
                columns = Some(found);
                end += 1;
            }
            None => break,
        }
    }
    let columns = columns?;
    if end.saturating_sub(start) < MIN_TABLE_ROWS {
        return None;
    }
    Some((end, columns))
}

fn escape_cell(text: &str) -> String {
    text.replace('|', "\\|")
}

fn table_row(line: &Line, columns: &[f32]) -> String {
    let mut cells = vec![String::new(); columns.len()];
    for run in &line.runs {
        let index = columns
            .iter()
            .enumerate()
            .min_by(|(_, left), (_, right)| {
                (*left - run.x).abs().total_cmp(&(*right - run.x).abs())
            })
            .map(|(index, _)| index)
            .unwrap_or(0);
        if let Some(cell) = cells.get_mut(index) {
            if !cell.is_empty() {
                cell.push(' ');
            }
            cell.push_str(run.text.trim());
        }
    }
    let cells: Vec<String> = cells.iter().map(|cell| escape_cell(cell.trim())).collect();
    format!("| {} |", cells.join(" | "))
}

pub(super) fn render_page(page: &PageLayout, typography: &DocumentTypography) -> String {
    if let Some(text) = &page.fallback_text {
        return text.clone();
    }
    let levels: Vec<Option<usize>> = page
        .lines
        .iter()
        .map(|line| typography.heading_level(line))
        .collect();
    let headings: Vec<bool> = levels.iter().map(Option::is_some).collect();
    let mut out = String::new();
    let mut index = 0;
    while let Some(line) = page.lines.get(index) {
        let level = levels.get(index).copied().flatten();
        // A heading is never a table row, even when it happens to have three
        // runs: promoting it would hide the structure the chunker wants most.
        if level.is_none() {
            if let Some((end, columns)) =
                table_block(&page.lines, &headings, index, typography.tolerance)
            {
                for row_index in index..end {
                    let Some(row) = page.lines.get(row_index) else {
                        break;
                    };
                    out.push_str(&table_row(row, &columns));
                    out.push('\n');
                    if row_index == index {
                        let separator: Vec<&str> = columns.iter().map(|_| "---").collect();
                        out.push_str(&format!("| {} |\n", separator.join(" | ")));
                    }
                }
                index = end;
                continue;
            }
        }
        let text = line.text();
        if !text.is_empty() {
            if let Some(level) = level {
                out.push_str(&"#".repeat(level));
                out.push(' ');
            }
            out.push_str(&text);
            out.push('\n');
        }
        index += 1;
    }
    out.trim_end().to_string()
}
