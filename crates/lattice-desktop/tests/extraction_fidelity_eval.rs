//! Deterministic Document Extraction & Structure Fidelity Benchmark.
//!
//! Exercises Lattice's production extraction, typographic normalization, PDF
//! layout analysis, heading hierarchy detection, and structure-aware chunking
//! pipeline across realistic multi-format fixtures generated programmatically
//! in code (no external LLM, no network, no checked-in binary blobs).
//!
//! See `evals/extraction/README.md` for metric definitions and pass bars.

use async_trait::async_trait;
use chrono::Utc;
use lattice::features::indexing::content_extraction_adapter::ContentExtractionAdapter;
use lattice::features::indexing::engine::extraction::{ContentExtractor, ExtractedContent};
use lattice::features::indexing::use_cases::prepare_structured;
use lattice::features::web::services::article_extractor::ArticleExtractorService;
use lattice::features::web::traits::ArticleExtractorServiceTrait;
use lattice_core::application::ports::content_extraction_port::ContentExtractionPort;
use lattice_core::application::ports::embedding_port::{EmbeddingPort, EmbeddingTextChunk};
use lattice_core::domain::entities::Document;
use lattice_core::domain::value_objects::{Checksum, ChunkingStrategy, FileFormat, FileMetadata};
use lattice_core::shared::error::{AppError, Result as CoreResult};
use lattice_core::shared::text::normalize_typographic_text;
use lattice_core::shared::types::ValidatedFilePath;
use lopdf::content::{Content, Operation};
use lopdf::{dictionary, Document as PdfDocument, Object, Stream};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};

type TestResult<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

/// Font resource names installed on every generated PDF page.
const FONT_REGULAR: &str = "F1";
const FONT_BOLD: &str = "F2";
const FONT_TYPOGRAPHIC: &str = "F3";

/// Standard 1-byte `/ToUnicode` CMap mapping printable ASCII plus PDF
/// presentation-form ligatures (`ff`, `fi`, `fl`, `ffi`, `ffl`), soft hyphen,
/// and non-breaking space so the PDF pipeline exercises real Unicode decoding
/// and typographic normalization end to end.
const TYPOGRAPHIC_TO_UNICODE_CMAP: &str = "\
/CIDInit /ProcSet findresource begin\n\
12 dict begin\n\
begincmap\n\
/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n\
/CMapName /Adobe-Identity-UCS def\n\
/CMapType 2 def\n\
1 begincodespacerange\n\
<00> <FF>\n\
endcodespacerange\n\
1 beginbfrange\n\
<20> <7E> <0020>\n\
endbfrange\n\
7 beginbfchar\n\
<80> <FB00>\n\
<81> <FB01>\n\
<82> <FB02>\n\
<83> <FB03>\n\
<84> <FB04>\n\
<85> <00AD>\n\
<86> <00A0>\n\
endbfchar\n\
endcmap\n\
CMapName currentdict /CMap defineresource pop\n\
end\n\
end\n";

/// Deterministic embedder stub implementing [`EmbeddingPort`] with lossless
/// UTF-8 byte spans and whitespace token counting so `prepare_structured`
/// runs identically in every environment without a model server.
struct DeterministicWordEmbedder;

#[async_trait]
impl EmbeddingPort for DeterministicWordEmbedder {
    async fn embed_single(&self, _text: &str) -> CoreResult<Vec<f32>> {
        Ok(vec![1.0, 0.0, 0.0, 0.0])
    }

    async fn embed_batch(&self, texts: &[String]) -> CoreResult<Vec<Vec<f32>>> {
        Ok(texts.iter().map(|_| vec![1.0, 0.0, 0.0, 0.0]).collect())
    }

    async fn split_text(&self, text: &str, _prefix: &str) -> CoreResult<Vec<EmbeddingTextChunk>> {
        if text.is_empty() {
            return Ok(Vec::new());
        }
        Ok(vec![EmbeddingTextChunk {
            text: text.to_owned(),
            start: 0,
            end: text.len(),
            token_count: text.split_whitespace().count(),
        }])
    }

    fn model_identity(&self) -> String {
        "deterministic-extraction-eval-v1".to_owned()
    }

    fn dimension(&self) -> usize {
        4
    }

    async fn is_ready(&self) -> CoreResult<bool> {
        Ok(true)
    }
}

// ---------------------------------------------------------------------------
// Quantitative fidelity scorecard
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
struct FidelityBars {
    min_token_recall: f64,
    min_heading_recall: f64,
    min_table_cell_recall: f64,
    max_noise_leakage_rate: f64,
}

impl FidelityBars {
    const STRICT_LOCAL: Self = Self {
        min_token_recall: 1.0,
        min_heading_recall: 1.0,
        min_table_cell_recall: 1.0,
        max_noise_leakage_rate: 0.0,
    };

    const WEB_READABILITY: Self = Self {
        min_token_recall: 0.95,
        min_heading_recall: 1.0,
        min_table_cell_recall: 1.0,
        max_noise_leakage_rate: 0.0,
    };
}

#[derive(Debug, Clone)]
struct CaseMetrics {
    case_name: &'static str,
    matched_tokens: usize,
    total_tokens: usize,
    missing_tokens: Vec<String>,
    matched_headings: usize,
    total_headings: usize,
    missing_headings: Vec<String>,
    matched_cells: usize,
    total_cells: usize,
    missing_cells: Vec<String>,
    leaked_noise: Vec<String>,
    total_forbidden_noise: usize,
    order_ok: bool,
}

impl CaseMetrics {
    fn ratio(matched: usize, total: usize) -> f64 {
        if total == 0 {
            1.0
        } else {
            matched as f64 / total as f64
        }
    }

    fn token_recall(&self) -> f64 {
        Self::ratio(self.matched_tokens, self.total_tokens)
    }

    fn heading_recall(&self) -> f64 {
        Self::ratio(self.matched_headings, self.total_headings)
    }

    fn table_cell_recall(&self) -> f64 {
        Self::ratio(self.matched_cells, self.total_cells)
    }

    fn noise_leakage_rate(&self) -> f64 {
        if self.total_forbidden_noise == 0 {
            0.0
        } else {
            self.leaked_noise.len() as f64 / self.total_forbidden_noise as f64
        }
    }

    fn assert_meets_bars(&self, bars: FidelityBars) {
        assert!(
            self.order_ok,
            "[{}] reading-order invariant failed",
            self.case_name
        );
        assert!(
            self.token_recall() >= bars.min_token_recall,
            "[{}] token_recall {:.4} < {:.4} (matched {}/{}, missing={:?})",
            self.case_name,
            self.token_recall(),
            bars.min_token_recall,
            self.matched_tokens,
            self.total_tokens,
            self.missing_tokens
        );
        assert!(
            self.heading_recall() >= bars.min_heading_recall,
            "[{}] heading_recall {:.4} < {:.4} (matched {}/{}, missing={:?})",
            self.case_name,
            self.heading_recall(),
            bars.min_heading_recall,
            self.matched_headings,
            self.total_headings,
            self.missing_headings
        );
        assert!(
            self.table_cell_recall() >= bars.min_table_cell_recall,
            "[{}] table_cell_recall {:.4} < {:.4} (matched {}/{}, missing={:?})",
            self.case_name,
            self.table_cell_recall(),
            bars.min_table_cell_recall,
            self.matched_cells,
            self.total_cells,
            self.missing_cells
        );
        assert!(
            self.noise_leakage_rate() <= bars.max_noise_leakage_rate,
            "[{}] noise_leakage_rate {:.4} > {:.4} (leaked={:?})",
            self.case_name,
            self.noise_leakage_rate(),
            bars.max_noise_leakage_rate,
            self.leaked_noise
        );
    }
}

#[derive(Default)]
struct FidelityScorecard {
    cases: Vec<CaseMetrics>,
}

impl FidelityScorecard {
    fn record(&mut self, metrics: CaseMetrics, bars: FidelityBars) {
        metrics.assert_meets_bars(bars);
        self.cases.push(metrics);
    }

    fn assert_aggregate_bars(&self, min_token_recall: f64) {
        assert!(
            !self.cases.is_empty(),
            "scorecard must evaluate at least one benchmark case"
        );
        let total_tokens: usize = self.cases.iter().map(|c| c.total_tokens).sum();
        let matched_tokens: usize = self.cases.iter().map(|c| c.matched_tokens).sum();
        let total_headings: usize = self.cases.iter().map(|c| c.total_headings).sum();
        let matched_headings: usize = self.cases.iter().map(|c| c.matched_headings).sum();
        let total_cells: usize = self.cases.iter().map(|c| c.total_cells).sum();
        let matched_cells: usize = self.cases.iter().map(|c| c.matched_cells).sum();
        let total_leaked: usize = self.cases.iter().map(|c| c.leaked_noise.len()).sum();
        let order_failures: Vec<&str> = self
            .cases
            .iter()
            .filter(|c| !c.order_ok)
            .map(|c| c.case_name)
            .collect();

        let agg_token_recall = CaseMetrics::ratio(matched_tokens, total_tokens);
        let agg_heading_recall = CaseMetrics::ratio(matched_headings, total_headings);
        let agg_cell_recall = CaseMetrics::ratio(matched_cells, total_cells);

        assert!(
            agg_token_recall >= min_token_recall,
            "aggregate token_recall {:.4} < {:.4} ({matched_tokens}/{total_tokens})",
            agg_token_recall,
            min_token_recall
        );
        assert!(
            (agg_heading_recall - 1.0).abs() < 1e-12,
            "aggregate heading_recall {:.4} < 1.0000 ({matched_headings}/{total_headings})",
            agg_heading_recall
        );
        assert!(
            (agg_cell_recall - 1.0).abs() < 1e-12,
            "aggregate table_cell_recall {:.4} < 1.0000 ({matched_cells}/{total_cells})",
            agg_cell_recall
        );
        assert_eq!(
            total_leaked, 0,
            "aggregate noise leakage must be 0 across all cases"
        );
        assert!(
            order_failures.is_empty(),
            "reading-order failures in cases: {order_failures:?}"
        );
    }
}

fn normalized_tokens(text: &str) -> HashSet<String> {
    let mut out = HashSet::new();
    let mut current = String::new();
    for ch in text.chars() {
        if ch.is_alphanumeric() {
            for lower in ch.to_lowercase() {
                current.push(lower);
            }
        } else if !current.is_empty() {
            out.insert(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        out.insert(current);
    }
    out
}

fn check_in_order(haystack: &str, anchors: &[&str]) -> bool {
    let mut cursor = 0usize;
    for anchor in anchors {
        let Some(rest) = haystack.get(cursor..) else {
            return false;
        };
        let Some(pos) = rest.find(anchor) else {
            return false;
        };
        cursor += pos + anchor.len();
    }
    true
}

struct ExpectedFidelity<'a> {
    tokens_text: &'a [&'a str],
    headings: &'a [&'a str],
    cells: &'a [&'a str],
    forbidden_noise: &'a [&'a str],
    ordered_anchors: &'a [&'a str],
}

fn evaluate_case(
    case_name: &'static str,
    extracted_text: &str,
    observed_headings: &[String],
    expected: &ExpectedFidelity<'_>,
) -> CaseMetrics {
    let actual_tokens = normalized_tokens(extracted_text);
    let mut expected_token_set = HashSet::new();
    for phrase in expected.tokens_text {
        expected_token_set.extend(normalized_tokens(phrase));
    }
    let mut missing_tokens: Vec<String> = expected_token_set
        .iter()
        .filter(|tok| !actual_tokens.contains(*tok))
        .cloned()
        .collect();
    missing_tokens.sort();
    let total_tokens = expected_token_set.len();
    let matched_tokens = total_tokens.saturating_sub(missing_tokens.len());

    let mut missing_headings = Vec::new();
    for expected_heading in expected.headings {
        if !observed_headings
            .iter()
            .any(|heading| heading == expected_heading || heading.ends_with(expected_heading))
        {
            missing_headings.push((*expected_heading).to_owned());
        }
    }
    let matched_headings = expected
        .headings
        .len()
        .saturating_sub(missing_headings.len());

    let mut missing_cells = Vec::new();
    for cell in expected.cells {
        if !extracted_text.contains(cell) {
            missing_cells.push((*cell).to_owned());
        }
    }
    let matched_cells = expected.cells.len().saturating_sub(missing_cells.len());

    let mut leaked_noise = Vec::new();
    for forbidden in expected.forbidden_noise {
        let leaked_in_text = extracted_text.contains(forbidden);
        let leaked_in_headings = observed_headings.iter().any(|h| h.contains(forbidden));
        if leaked_in_text || leaked_in_headings {
            leaked_noise.push((*forbidden).to_owned());
        }
    }

    let order_ok = if expected.ordered_anchors.is_empty() {
        true
    } else {
        check_in_order(extracted_text, expected.ordered_anchors)
    };

    CaseMetrics {
        case_name,
        matched_tokens,
        total_tokens,
        missing_tokens,
        matched_headings,
        total_headings: expected.headings.len(),
        missing_headings,
        matched_cells,
        total_cells: expected.cells.len(),
        missing_cells,
        leaked_noise,
        total_forbidden_noise: expected.forbidden_noise.len(),
        order_ok,
    }
}

// ---------------------------------------------------------------------------
// Production pipeline runner & universal invariants
// ---------------------------------------------------------------------------

async fn extract_and_prepare(path: &Path) -> TestResult<(ExtractedContent, Document)> {
    let extracted = ContentExtractor::new().extract_from_file(path).await?;
    let adapter_out = ContentExtractionAdapter::new()
        .extract_content(path)
        .await?;
    assert_eq!(
        adapter_out.text,
        extracted.text,
        "ContentExtractionAdapter must match ContentExtractor for {}",
        path.display()
    );
    assert_eq!(adapter_out.mime_type, extracted.mime_type);
    assert_eq!(adapter_out.page_ranges, extracted.page_ranges);
    assert_eq!(adapter_out.word_count, extracted.metadata.word_count);
    assert_eq!(adapter_out.char_count, extracted.metadata.char_count);

    assert_eq!(
        extracted.metadata.word_count,
        extracted.text.split_whitespace().count(),
        "word_count metadata drifted for {}",
        path.display()
    );
    assert_eq!(
        extracted.metadata.char_count,
        extracted.text.chars().count(),
        "char_count metadata drifted for {}",
        path.display()
    );

    if !extracted.page_ranges.is_empty() {
        let mut covered = 0usize;
        for &(page, start, end) in &extracted.page_ranges {
            assert!(page >= 1, "page numbers must be 1-based");
            assert_eq!(
                start,
                covered,
                "page ranges must be contiguous for {}",
                path.display()
            );
            assert!(end >= start, "inverted page range in {}", path.display());
            assert!(extracted.text.is_char_boundary(start));
            assert!(extracted.text.is_char_boundary(end));
            covered = end;
        }
        assert_eq!(
            covered,
            extracted.text.len(),
            "page ranges must cover extracted text exactly for {}",
            path.display()
        );
    }

    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("fixture path must have UTF-8 file name")?
        .to_owned();
    let hash = hex::encode(Sha256::digest(extracted.text.as_bytes()));
    let metadata = FileMetadata::new(
        file_name,
        extracted.mime_type.clone(),
        i64::try_from(extracted.text.len())?,
        Utc::now(),
    )?;
    let domain_doc = Document::from_file(
        ValidatedFilePath::new(path.to_path_buf())?,
        metadata,
        Checksum::new(hash)?,
        extracted.text.clone(),
        ChunkingStrategy::default(),
    )?;
    let prepared = prepare_structured(
        domain_doc,
        &DeterministicWordEmbedder,
        &extracted.page_ranges,
    )
    .await?;

    // Universal chunk provenance invariants: every chunk is a lossless UTF-8
    // slice of extracted text and carries valid page attribution when paged.
    assert!(
        !prepared.chunks().is_empty(),
        "non-empty document {} must produce chunks",
        path.display()
    );
    for chunk in prepared.chunks() {
        let start = chunk
            .start_char()
            .ok_or("chunk must record start_char provenance")?;
        let end = chunk
            .end_char()
            .ok_or("chunk must record end_char provenance")?;
        assert!(start <= end && end <= extracted.text.len());
        assert_eq!(
            extracted.text.get(start..end),
            Some(chunk.content()),
            "chunk byte slice must match source text verbatim in {}",
            path.display()
        );
        if !extracted.page_ranges.is_empty() {
            let page_num = chunk
                .page_number()
                .ok_or("paged PDF chunk must carry page_number")?
                as usize;
            let matching = extracted
                .page_ranges
                .iter()
                .find(|(p, _, _)| *p == page_num)
                .ok_or("chunk page_number must exist in page_ranges")?;
            assert!(
                start >= matching.1 && end <= matching.2,
                "chunk span {start}..{end} must stay within page {page_num} range {}..{}",
                matching.1,
                matching.2
            );
        }
    }

    Ok((extracted, prepared))
}

fn chunk_headings(doc: &Document) -> Vec<String> {
    doc.chunks()
        .iter()
        .filter_map(|chunk| chunk.section().map(str::to_owned))
        .collect()
}

// ---------------------------------------------------------------------------
// Programmatic fixture builders (PDF + OOXML/ODF/EPUB ZIPs)
// ---------------------------------------------------------------------------

fn pdf_line(x: f32, y: f32, size: f32, font: &str, text: &str) -> Vec<Operation> {
    vec![
        Operation::new("BT", vec![]),
        Operation::new("Tf", vec![font.into(), size.into()]),
        Operation::new("Td", vec![x.into(), y.into()]),
        Operation::new("Tj", vec![Object::string_literal(text)]),
        Operation::new("ET", vec![]),
    ]
}

fn encode_typographic_bytes(text: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\u{FB00}' => bytes.push(0x80),
            '\u{FB01}' => bytes.push(0x81),
            '\u{FB02}' => bytes.push(0x82),
            '\u{FB03}' => bytes.push(0x83),
            '\u{FB04}' => bytes.push(0x84),
            '\u{00AD}' => bytes.push(0x85),
            '\u{00A0}' => bytes.push(0x86),
            c if c.is_ascii() => bytes.push(c as u8),
            _ => bytes.push(b'?'),
        }
    }
    bytes
}

fn pdf_typographic_line(x: f32, y: f32, size: f32, text: &str) -> Vec<Operation> {
    let encoded = encode_typographic_bytes(text);
    vec![
        Operation::new("BT", vec![]),
        Operation::new("Tf", vec![FONT_TYPOGRAPHIC.into(), size.into()]),
        Operation::new("Td", vec![x.into(), y.into()]),
        Operation::new("Tj", vec![Object::string_literal(encoded)]),
        Operation::new("ET", vec![]),
    ]
}

/// Emit a 90°-rotated text run (`Tm [0 1 -1 0 x y]`).
fn pdf_rotated_line(x: f32, y: f32, size: f32, font: &str, text: &str) -> Vec<Operation> {
    vec![
        Operation::new("BT", vec![]),
        Operation::new("Tf", vec![font.into(), size.into()]),
        Operation::new(
            "Tm",
            vec![
                0.0_f32.into(),
                1.0_f32.into(),
                (-1.0_f32).into(),
                0.0_f32.into(),
                x.into(),
                y.into(),
            ],
        ),
        Operation::new("Tj", vec![Object::string_literal(text)]),
        Operation::new("ET", vec![]),
    ]
}

fn write_pdf_fixture(dir: &Path, name: &str, pages: Vec<Vec<Operation>>) -> TestResult<PathBuf> {
    let mut doc = PdfDocument::with_version("1.5");
    let pages_id = doc.new_object_id();

    let regular = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });
    let bold = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica-Bold",
    });
    let to_unicode = doc.add_object(Stream::new(
        dictionary! {},
        TYPOGRAPHIC_TO_UNICODE_CMAP.as_bytes().to_vec(),
    ));
    let typographic = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
        "ToUnicode" => to_unicode,
    });

    let mut page_ids = Vec::with_capacity(pages.len());
    for operations in pages {
        let resources_id = doc.add_object(dictionary! {
            "Font" => dictionary! {
                FONT_REGULAR => regular,
                FONT_BOLD => bold,
                FONT_TYPOGRAPHIC => typographic,
            },
        });
        let content_bytes = Content { operations }.encode()?;
        let content_id = doc.add_object(Stream::new(dictionary! {}, content_bytes));
        page_ids.push(doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "Contents" => content_id,
            "Resources" => resources_id,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        }));
    }

    let count = i64::try_from(page_ids.len())?;
    let kids: Vec<Object> = page_ids.into_iter().map(Object::Reference).collect();
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => kids,
            "Count" => count,
        }),
    );
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);

    let path = dir.join(name);
    doc.save(&path)?;
    Ok(path)
}

fn write_zip_fixture(dir: &Path, name: &str, parts: &[(&str, &str)]) -> TestResult<PathBuf> {
    let path = dir.join(name);
    let mut zip = zip::ZipWriter::new(File::create(&path)?);
    let options = zip::write::SimpleFileOptions::default();
    for (part_name, body) in parts {
        zip.start_file(*part_name, options)?;
        zip.write_all(body.as_bytes())?;
    }
    zip.finish()?;
    Ok(path)
}

// ---------------------------------------------------------------------------
// Individual benchmark evaluators (shared by per-case tests and scorecard)
// ---------------------------------------------------------------------------

async fn eval_multi_column_pdf(dir: &Path) -> TestResult<CaseMetrics> {
    let mut page1 = Vec::new();
    page1.extend(pdf_line(
        72.0,
        740.0,
        18.0,
        FONT_REGULAR,
        "Distributed Consensus Under Network Partitions",
    ));
    // Left column (emitted completely before right column, sharing y=690..630).
    page1.extend(pdf_line(
        72.0,
        690.0,
        13.0,
        FONT_REGULAR,
        "1 Protocol Design",
    ));
    // Two separate runs on the same baseline to exercise horizontal line grouping.
    page1.extend(pdf_line(
        72.0,
        668.0,
        10.0,
        FONT_REGULAR,
        "Left alpha describes quorum",
    ));
    page1.extend(pdf_line(
        212.0,
        668.2,
        10.0,
        FONT_REGULAR,
        "intersection safety.",
    ));
    page1.extend(pdf_line(
        72.0,
        652.0,
        10.0,
        FONT_REGULAR,
        "Left beta proves monotonic term elections across three zones.",
    ));
    page1.extend(pdf_line(
        72.0,
        636.0,
        10.0,
        FONT_REGULAR,
        "Left gamma bounds leader lease duration at 250 milliseconds.",
    ));

    // Right column shares identical y-coordinates (690, 668, 652, 636).
    page1.extend(pdf_line(
        330.0,
        690.0,
        13.0,
        FONT_REGULAR,
        "2 Fault Injection",
    ));
    page1.extend(pdf_line(
        330.0,
        668.0,
        10.0,
        FONT_REGULAR,
        "Right delta injects asymmetric packet loss on core links.",
    ));
    page1.extend(pdf_line(
        330.0,
        652.0,
        10.0,
        FONT_REGULAR,
        "Right epsilon measures p99 commit latency under failover.",
    ));
    page1.extend(pdf_line(
        330.0,
        636.0,
        10.0,
        FONT_REGULAR,
        "Right zeta confirms zero split-brain writes after healing.",
    ));

    let mut page2 = Vec::new();
    page2.extend(pdf_line(
        72.0,
        720.0,
        13.0,
        FONT_REGULAR,
        "3 Evaluation Results",
    ));
    page2.extend(pdf_line(
        72.0,
        695.0,
        10.0,
        FONT_REGULAR,
        "Page two reports steady throughput of 18400 commits per second.",
    ));
    page2.extend(pdf_line(
        72.0,
        678.0,
        10.0,
        FONT_REGULAR,
        "Recovery completes within 420 milliseconds once quorum reforms.",
    ));

    let path = write_pdf_fixture(dir, "multi_column_paper.pdf", vec![page1, page2])?;
    let (extracted, prepared) = extract_and_prepare(&path).await?;
    assert_eq!(extracted.page_ranges.len(), 2);

    let headings = chunk_headings(&prepared);
    let metrics = evaluate_case(
        "multi_column_pdf",
        &extracted.text,
        &headings,
        &ExpectedFidelity {
            tokens_text: &[
                "Distributed Consensus Under Network Partitions",
                "Left alpha describes quorum intersection safety",
                "Left beta proves monotonic term elections across three zones",
                "Left gamma bounds leader lease duration at 250 milliseconds",
                "Right delta injects asymmetric packet loss on core links",
                "Right epsilon measures p99 commit latency under failover",
                "Right zeta confirms zero split-brain writes after healing",
                "steady throughput of 18400 commits per second",
                "Recovery completes within 420 milliseconds",
            ],
            headings: &[
                "Distributed Consensus Under Network Partitions > 1 Protocol Design",
                "Distributed Consensus Under Network Partitions > 2 Fault Injection",
                "Distributed Consensus Under Network Partitions > 3 Evaluation Results",
            ],
            cells: &[],
            forbidden_noise: &["# Left alpha", "# Right delta"],
            ordered_anchors: &[
                "## Distributed Consensus Under Network Partitions",
                "### 1 Protocol Design",
                "Left alpha describes quorum intersection safety.",
                "Left beta proves monotonic term elections across three zones.",
                "Left gamma bounds leader lease duration at 250 milliseconds.",
                "### 2 Fault Injection",
                "Right delta injects asymmetric packet loss on core links.",
                "Right epsilon measures p99 commit latency under failover.",
                "Right zeta confirms zero split-brain writes after healing.",
                "### 3 Evaluation Results",
                "18400 commits per second",
            ],
        },
    );
    Ok(metrics)
}

async fn eval_typographic_and_rotated_stamp_pdf(dir: &Path) -> TestResult<CaseMetrics> {
    let mut ops = Vec::new();
    // Large 24pt 90°-rotated vertical margin stamp emitted first on the page.
    ops.extend(pdf_rotated_line(
        20.0,
        300.0,
        24.0,
        FONT_REGULAR,
        "CONFIDENTIAL DRAFT arXiv:2601.04219v2",
    ));
    ops.extend(pdf_line(
        72.0,
        740.0,
        18.0,
        FONT_REGULAR,
        "Neural Retrieval Architecture",
    ));
    ops.extend(pdf_line(72.0, 706.0, 13.0, FONT_REGULAR, "3 Pre-Training"));
    ops.extend(pdf_typographic_line(
        72.0,
        686.0,
        10.0,
        "Modern arti\u{FB01}cial \u{FB02}agship models achieve e\u{FB03}cient recall across di\u{FB00}erent corpora.",
    ));
    ops.extend(pdf_typographic_line(
        72.0,
        662.0,
        13.0,
        "3.1 Ef\u{FB01}cient Data Curation",
    ));
    ops.extend(pdf_typographic_line(
        72.0,
        642.0,
        10.0,
        "Complex ba\u{FB04}e routing and trans\u{00AD}former\u{00A0}weights scale cleanly in local search.",
    ));
    ops.extend(pdf_line(
        72.0,
        618.0,
        13.0,
        FONT_REGULAR,
        "3.1.1 Web Filtering",
    ));
    ops.extend(pdf_line(
        72.0,
        598.0,
        10.0,
        FONT_REGULAR,
        "Deduplication removes repeated navigation chrome and boilerplate fragments.",
    ));
    ops.extend(pdf_line(72.0, 574.0, 13.0, FONT_REGULAR, "4 Benchmarks"));
    ops.extend(pdf_line(72.0, 554.0, 10.0, FONT_BOLD, "Key Findings"));
    ops.extend(pdf_line(
        72.0,
        536.0,
        10.0,
        FONT_REGULAR,
        "Normalized indexing raises exact lexical match accuracy on typeset scientific papers.",
    ));
    ops.extend(pdf_line(
        72.0,
        520.0,
        10.0,
        FONT_REGULAR,
        "Additional upright body text establishes ten point as the unambiguous document body mode.",
    ));

    let path = write_pdf_fixture(dir, "typographic_paper.pdf", vec![ops])?;
    let (extracted, prepared) = extract_and_prepare(&path).await?;

    // Rotated margin stamp must never be promoted to a markdown heading or
    // leak into any chunk section or context prefix.
    for line in extracted.text.lines() {
        if line.contains("CONFIDENTIAL DRAFT") || line.contains("arXiv:2601.04219v2") {
            assert!(
                !line.trim_start().starts_with('#'),
                "rotated margin stamp was promoted to a heading: {line:?}"
            );
        }
    }
    for chunk in prepared.chunks() {
        if let Some(section) = chunk.section() {
            assert!(
                !section.contains("CONFIDENTIAL") && !section.contains("arXiv:2601.04219v2"),
                "rotated margin stamp leaked into chunk section: {section:?}"
            );
        }
        if let Some(prefix) = chunk.context_prefix() {
            assert!(
                !prefix.contains("CONFIDENTIAL") && !prefix.contains("arXiv:2601.04219v2"),
                "rotated margin stamp leaked into chunk context prefix: {prefix:?}"
            );
        }
    }

    // Verify exact monotonic heading tier promotion (stamp did not steal `##`).
    assert!(
        extracted
            .text
            .contains("## Neural Retrieval Architecture\n"),
        "top upright title lost ## tier:\n{}",
        extracted.text
    );
    assert!(
        extracted.text.contains("### 3 Pre-Training\n"),
        "section 3 lost ### tier:\n{}",
        extracted.text
    );
    assert!(
        extracted
            .text
            .contains("#### 3.1 Efficient Data Curation\n"),
        "numbered subsection 3.1 did not nest to #### or normalize ligature:\n{}",
        extracted.text
    );
    assert!(
        extracted.text.contains("##### 3.1.1 Web Filtering\n"),
        "numbered sub-subsection 3.1.1 did not nest to #####:\n{}",
        extracted.text
    );
    assert!(
        extracted.text.contains("#### Key Findings\n"),
        "bold body-size subheading did not promote under ### 4 Benchmarks:\n{}",
        extracted.text
    );

    let headings = chunk_headings(&prepared);
    let metrics = evaluate_case(
        "typographic_and_rotated_stamp_pdf",
        &extracted.text,
        &headings,
        &ExpectedFidelity {
            tokens_text: &[
                "Modern artificial flagship models achieve efficient recall across different corpora",
                "Complex baffle routing and transformer weights scale cleanly in local search",
                "Deduplication removes repeated navigation chrome and boilerplate fragments",
                "Normalized indexing raises exact lexical match accuracy on typeset scientific papers",
            ],
            headings: &[
                "Neural Retrieval Architecture > 3 Pre-Training",
                "Neural Retrieval Architecture > 3 Pre-Training > 3.1 Efficient Data Curation",
                "Neural Retrieval Architecture > 3 Pre-Training > 3.1 Efficient Data Curation > 3.1.1 Web Filtering",
                "Neural Retrieval Architecture > 4 Benchmarks > Key Findings",
            ],
            cells: &[],
            forbidden_noise: &[
                "\u{FB00}",
                "\u{FB01}",
                "\u{FB02}",
                "\u{FB03}",
                "\u{FB04}",
                "\u{00AD}",
                "\u{00A0}",
                "# CONFIDENTIAL",
                "# arXiv:2601.04219v2",
            ],
            ordered_anchors: &[
                "## Neural Retrieval Architecture",
                "### 3 Pre-Training",
                "#### 3.1 Efficient Data Curation",
                "##### 3.1.1 Web Filtering",
                "### 4 Benchmarks",
                "#### Key Findings",
            ],
        },
    );
    Ok(metrics)
}

async fn eval_landscape_rotated_pdf(dir: &Path) -> TestResult<CaseMetrics> {
    let mut ops = Vec::new();
    // Every line on the page is rotated 90° with distinct baseline coordinates.
    ops.extend(pdf_rotated_line(
        50.0,
        700.0,
        18.0,
        FONT_REGULAR,
        "Quarterly Landscape Operations Report",
    ));
    ops.extend(pdf_rotated_line(
        50.0,
        665.0,
        14.0,
        FONT_REGULAR,
        "1 Regional Throughput",
    ));
    ops.extend(pdf_rotated_line(
        50.0,
        640.0,
        10.0,
        FONT_REGULAR,
        "Every line on this landscape sheet is rotated ninety degrees in the PDF content stream.",
    ));
    ops.extend(pdf_rotated_line(
        50.0,
        620.0,
        10.0,
        FONT_REGULAR,
        "Zurich cluster sustained 4120 req/s with 99.94% availability across the quarter.",
    ));
    ops.extend(pdf_rotated_line(
        50.0,
        600.0,
        10.0,
        FONT_REGULAR,
        "Because rotated text dominates the page, headings and body copy remain intact.",
    ));

    let path = write_pdf_fixture(dir, "landscape_report.pdf", vec![ops])?;
    let (extracted, prepared) = extract_and_prepare(&path).await?;

    assert!(
        extracted
            .text
            .contains("## Quarterly Landscape Operations Report\n"),
        "landscape title heading dropped:\n{}",
        extracted.text
    );
    assert!(
        extracted.text.contains("### 1 Regional Throughput\n"),
        "landscape section heading dropped:\n{}",
        extracted.text
    );

    let headings = chunk_headings(&prepared);
    let metrics = evaluate_case(
        "landscape_rotated_pdf",
        &extracted.text,
        &headings,
        &ExpectedFidelity {
            tokens_text: &[
                "Quarterly Landscape Operations Report",
                "Zurich cluster sustained 4120 req/s with 99.94% availability",
                "rotated text dominates the page, headings and body copy remain intact",
            ],
            headings: &["Quarterly Landscape Operations Report > 1 Regional Throughput"],
            cells: &["4120 req/s", "99.94%"],
            forbidden_noise: &["# Every line", "# Zurich cluster"],
            ordered_anchors: &[
                "## Quarterly Landscape Operations Report",
                "### 1 Regional Throughput",
                "Zurich cluster sustained 4120 req/s",
            ],
        },
    );
    Ok(metrics)
}

async fn eval_table_pdf(dir: &Path) -> TestResult<CaseMetrics> {
    let mut ops = Vec::new();
    ops.extend(pdf_line(
        72.0,
        740.0,
        16.0,
        FONT_REGULAR,
        "Financial Performance Summary",
    ));
    ops.extend(pdf_line(
        72.0,
        710.0,
        10.0,
        FONT_REGULAR,
        "Quarterly financial metrics and service latency indicators are summarized below.",
    ));
    ops.extend(pdf_line(
        72.0,
        694.0,
        10.0,
        FONT_REGULAR,
        "All figures are audited in US dollars with millisecond telemetry precision.",
    ));
    ops.extend(pdf_line(
        72.0,
        678.0,
        10.0,
        FONT_REGULAR,
        "Variance columns track quarter-over-quarter percentage changes accurately.",
    ));

    let col_xs = [72.0_f32, 200.0, 310.0, 420.0];
    let rows = [
        ["Metric", "Q1 2026", "Q2 2026", "Delta"],
        ["Revenue (USD)", "$14.2M", "$16.8M", "+18.3%"],
        ["Latency p99", "42.5 ms", "31.0 ms", "-27.1%"],
        ["Error Rate", "0.14%", "0.06%", "-57.1%"],
    ];
    for (row_idx, row) in rows.iter().enumerate() {
        let y = 630.0 - row_idx as f32 * 18.0;
        for (col_idx, cell) in row.iter().enumerate() {
            let x = col_xs.get(col_idx).copied().unwrap_or(72.0);
            ops.extend(pdf_line(x, y, 10.0, FONT_REGULAR, cell));
        }
    }

    let path = write_pdf_fixture(dir, "financial_table.pdf", vec![ops])?;
    let (extracted, prepared) = extract_and_prepare(&path).await?;

    let headings = chunk_headings(&prepared);
    let metrics = evaluate_case(
        "structured_table_pdf",
        &extracted.text,
        &headings,
        &ExpectedFidelity {
            tokens_text: &[
                "Financial Performance Summary",
                "Quarterly financial metrics and service latency indicators",
                "Revenue USD",
                "Latency p99",
                "Error Rate",
            ],
            headings: &["Financial Performance Summary"],
            cells: &[
                "| Metric | Q1 2026 | Q2 2026 | Delta |",
                "| --- | --- | --- | --- |",
                "| Revenue (USD) | $14.2M | $16.8M | +18.3% |",
                "| Latency p99 | 42.5 ms | 31.0 ms | -27.1% |",
                "| Error Rate | 0.14% | 0.06% | -57.1% |",
            ],
            forbidden_noise: &["# Metric", "# Revenue", "# 0.14%"],
            ordered_anchors: &[
                "## Financial Performance Summary",
                "| Metric | Q1 2026 | Q2 2026 | Delta |",
                "| Revenue (USD) | $14.2M | $16.8M | +18.3% |",
                "| Latency p99 | 42.5 ms | 31.0 ms | -27.1% |",
                "| Error Rate | 0.14% | 0.06% | -57.1% |",
            ],
        },
    );
    Ok(metrics)
}

async fn eval_csv_and_tsv(dir: &Path) -> TestResult<CaseMetrics> {
    let csv_path = dir.join("telemetry_metrics.csv");
    std::fs::write(
        &csv_path,
        "Ticker,Revenue_USD,Margin_Pct,Latency_ms\n\
         QGRID,14250000,24.8%,18.4\n\
         VECTR,9840000,31.2%,11.7\n\
         LATTX,22105000,29.5%,9.2\n",
    )?;
    let (csv_extracted, _csv_prepared) = extract_and_prepare(&csv_path).await?;
    assert_eq!(csv_extracted.mime_type, "text/csv");

    let tsv_path = dir.join("cluster_regions.tsv");
    std::fs::write(
        &tsv_path,
        "Region\tActive_Nodes\tUptime_Pct\n\
         us-west-2\t128\t99.98%\n\
         eu-central-1\t96\t99.95%\n",
    )?;
    let (tsv_extracted, _tsv_prepared) = extract_and_prepare(&tsv_path).await?;
    assert_eq!(tsv_extracted.mime_type, "text/tab-separated-values");

    let combined = format!("{}\n{}", csv_extracted.text, tsv_extracted.text);
    let metrics = evaluate_case(
        "csv_and_tsv_tables",
        &combined,
        &[],
        &ExpectedFidelity {
            tokens_text: &[
                "QGRID 14250000 24.8 18.4",
                "VECTR 9840000 31.2 11.7",
                "LATTX 22105000 29.5 9.2",
                "us-west-2 128 99.98",
                "eu-central-1 96 99.95",
            ],
            headings: &[],
            cells: &[
                "Ticker: QGRID, Revenue_USD: 14250000, Margin_Pct: 24.8%, Latency_ms: 18.4",
                "Ticker: VECTR, Revenue_USD: 9840000, Margin_Pct: 31.2%, Latency_ms: 11.7",
                "Ticker: LATTX, Revenue_USD: 22105000, Margin_Pct: 29.5%, Latency_ms: 9.2",
                "Region: us-west-2, Active_Nodes: 128, Uptime_Pct: 99.98%",
                "Region: eu-central-1, Active_Nodes: 96, Uptime_Pct: 99.95%",
            ],
            forbidden_noise: &[],
            ordered_anchors: &[
                "Ticker: QGRID",
                "Ticker: VECTR",
                "Ticker: LATTX",
                "Region: us-west-2",
                "Region: eu-central-1",
            ],
        },
    );
    Ok(metrics)
}

async fn eval_xlsx_workbook(dir: &Path) -> TestResult<CaseMetrics> {
    let content_types = r#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/></Types>"#;
    let root_rels = r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#;
    // Workbook orders "Quarterly" (sheet2) before "Benchmarks" (sheet1).
    let workbook = r#"<?xml version="1.0" encoding="UTF-8"?><workbook xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Quarterly" sheetId="1" r:id="rId2"/><sheet name="Benchmarks" sheetId="2" r:id="rId1"/></sheets></workbook>"#;
    let wb_rels = r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/></Relationships>"#;
    let shared_strings = r#"<?xml version="1.0" encoding="UTF-8"?><sst count="6" uniqueCount="6"><si><t>Department</t></si><si><t>Budget_USD</t></si><si><r><t>R&amp;D</t></r><r><t xml:space="preserve"> Core</t></r><rPh><t>PHONETIC_NOISE_IGNORE</t></rPh></si><si><t>Total</t></si><si><t>Suite</t></si><si><t>Score</t></si></sst>"#;
    let sheet_quarterly = r#"<?xml version="1.0" encoding="UTF-8"?><worksheet><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c><c r="C1" t="inlineStr"><is><t>Approved</t></is></c></row><row r="2"><c r="A2" t="s"><v>2</v></c><c r="B2"><v>425000</v></c><c r="C2" t="b"><v>1</v></c></row><row r="3"><c r="A3" t="s"><v>3</v></c><c r="B3"><f>SUM(B2:B2)</f><v>425000</v></c></row></sheetData></worksheet>"#;
    let sheet_benchmarks = r#"<?xml version="1.0" encoding="UTF-8"?><worksheet><sheetData><row r="1"><c r="A1" t="s"><v>4</v></c><c r="B1" t="s"><v>5</v></c></row><row r="2"><c r="A2" t="inlineStr"><is><t>Recall@10</t></is></c><c r="B2"><v>0.974</v></c></row></sheetData></worksheet>"#;

    let path = write_zip_fixture(
        dir,
        "operating_plan.xlsx",
        &[
            ("[Content_Types].xml", content_types),
            ("_rels/.rels", root_rels),
            ("xl/workbook.xml", workbook),
            ("xl/_rels/workbook.xml.rels", wb_rels),
            ("xl/sharedStrings.xml", shared_strings),
            ("xl/worksheets/sheet1.xml", sheet_benchmarks),
            ("xl/worksheets/sheet2.xml", sheet_quarterly),
        ],
    )?;

    let (extracted, prepared) = extract_and_prepare(&path).await?;
    let headings = chunk_headings(&prepared);
    let metrics = evaluate_case(
        "xlsx_workbook",
        &extracted.text,
        &headings,
        &ExpectedFidelity {
            tokens_text: &["Quarterly", "Benchmarks", "Core", "425000", "0.974"],
            headings: &["Quarterly", "Benchmarks"],
            cells: &[
                "Department: R&D Core, Budget_USD: 425000, Approved: TRUE",
                "Department: Total, Budget_USD: 425000",
                "Suite: Recall@10, Score: 0.974",
            ],
            forbidden_noise: &["PHONETIC_NOISE_IGNORE", "SUM(B2:B2)", "<worksheet"],
            ordered_anchors: &["# Quarterly", "R&D Core", "# Benchmarks", "Recall@10"],
        },
    );
    Ok(metrics)
}

async fn eval_docx_archive(dir: &Path) -> TestResult<CaseMetrics> {
    let content_types = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#;
    let rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;
    // Single-line OOXML like Word produces: headings, split runs, tab stops vs
    // typed tabs, bullet list items, table cells, Unicode + entities,
    // typographic ligatures/soft hyphens, deleted text, and field codes.
    let document_xml = concat!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
        r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>"#,
        r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/><w:tabs><w:tab w:val="left" w:pos="720"/></w:tabs></w:pPr><w:r><w:t>Chapter 1 Storage Engine</w:t></w:r></w:p>"#,
        r#"<w:p><w:r><w:t>Arch</w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>itecture</w:t></w:r><w:r><w:t xml:space="preserve"> notes for Café &amp; 日本語 (Ω) — it&#8217;s efﬁcient with trans&#173;former caches.</w:t></w:r></w:p>"#,
        r#"<w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>101 Write-Ahead Log</w:t></w:r></w:p>"#,
        r#"<w:p><w:r><w:delText>DELETED_REVISION_SECRET</w:delText></w:r><w:r><w:instrText>MERGEFIELD INTERNAL_TOKEN</w:instrText></w:r><w:r><w:t>Every commit appends an atomic CRC32C frame.</w:t></w:r></w:p>"#,
        r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Bullet item one: fsync barrier before acknowledgment.</w:t></w:r></w:p>"#,
        r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Bullet item two:</w:t></w:r><w:r><w:tab/><w:t>zero torn pages on crash replay.</w:t></w:r></w:p>"#,
        r#"<w:p><w:pPr><w:pStyle w:val="Heading3"/></w:pPr><w:r><w:t>101.1 Checkpointing</w:t></w:r></w:p>"#,
        r#"<w:tbl><w:tr><w:tc><w:p><w:r><w:t>Parameter</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Default</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Unit</w:t></w:r></w:p></w:tc></w:tr>"#,
        r#"<w:tr><w:tc><w:p><w:r><w:t>wal_autocheckpoint</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>1000</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>pages</w:t></w:r></w:p></w:tc></w:tr>"#,
        r#"<w:tr><w:tc><w:p><w:r><w:t>busy_timeout</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>5000</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>ms</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#,
        r#"<w:sectPr/></w:body></w:document>"#
    );

    let path = write_zip_fixture(
        dir,
        "storage_engine_spec.docx",
        &[
            ("[Content_Types].xml", content_types),
            ("_rels/.rels", rels),
            ("word/document.xml", document_xml),
        ],
    )?;

    let (extracted, prepared) = extract_and_prepare(&path).await?;
    let headings = chunk_headings(&prepared);
    let metrics = evaluate_case(
        "docx_archive",
        &extracted.text,
        &headings,
        &ExpectedFidelity {
            tokens_text: &[
                "Architecture notes for Café",
                "日本語",
                "efficient with transformer caches",
                "Every commit appends an atomic CRC32C frame",
                "fsync barrier before acknowledgment",
                "zero torn pages on crash replay",
                "wal_autocheckpoint 1000 pages",
                "busy_timeout 5000 ms",
            ],
            headings: &[
                "Chapter 1 Storage Engine",
                "Chapter 1 Storage Engine > 101 Write-Ahead Log",
                "Chapter 1 Storage Engine > 101 Write-Ahead Log > 101.1 Checkpointing",
            ],
            cells: &[
                "Parameter",
                "Default",
                "Unit",
                "wal_autocheckpoint",
                "1000",
                "pages",
                "busy_timeout",
                "5000",
                "ms",
                "Café & 日本語 (Ω)",
                "it\u{2019}s efficient",
            ],
            forbidden_noise: &[
                "DELETED_REVISION_SECRET",
                "INTERNAL_TOKEN",
                "MERGEFIELD",
                "<w:",
                "&amp;",
                "\u{FB01}",
                "\u{00AD}",
            ],
            ordered_anchors: &[
                "Chapter 1 Storage Engine",
                "Architecture notes",
                "101 Write-Ahead Log",
                "Bullet item one:",
                "Bullet item two:\tzero torn pages",
                "101.1 Checkpointing",
                "wal_autocheckpoint",
                "busy_timeout",
            ],
        },
    );
    Ok(metrics)
}

async fn eval_pptx_and_odt_containers(dir: &Path) -> TestResult<CaseMetrics> {
    let slide_xml = |body: &str| {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><p:sld xmlns:a="a" xmlns:p="p"><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>{body}</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#
        )
    };
    let slide10_rels = r#"<?xml version="1.0" encoding="UTF-8"?><Relationships><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/notesSlide" Target="../notesSlides/notesSlide4.xml"/></Relationships>"#;
    let notes4 = r#"<?xml version="1.0" encoding="UTF-8"?><p:notes><a:p><a:r><a:t>Emphasize zero-copy mmap latency gains.</a:t></a:r></a:p><a:p><a:fld type="slidenum"><a:t>PLACEHOLDER_SLIDE_99</a:t></a:fld></a:p></p:notes>"#;

    // Deliberately write slide10 before slide2 and slide1 to verify numeric ordering.
    let pptx_path = write_zip_fixture(
        dir,
        "architecture_deck.pptx",
        &[
            (
                "ppt/slides/slide10.xml",
                &slide_xml("Rollout Checklist &amp; Next Steps"),
            ),
            ("ppt/slides/_rels/slide10.xml.rels", slide10_rels),
            ("ppt/notesSlides/notesSlide4.xml", notes4),
            (
                "ppt/slides/slide2.xml",
                &slide_xml("Hybrid Search Architecture"),
            ),
            ("ppt/slides/slide1.xml", &slide_xml("Executive Overview")),
        ],
    )?;
    let (pptx_extracted, pptx_prepared) = extract_and_prepare(&pptx_path).await?;

    let odt_content = r#"<?xml version="1.0" encoding="UTF-8"?><office:document-content><office:automatic-styles><style:style style:name="HIDDEN_STYLE_TOKEN"/></office:automatic-styles><office:body><office:text><text:h text:outline-level="1">Chapter 2 Release Notes</text:h><text:p>Verified ODT<text:tab/>build<text:s text:c="2"/>checksum &#8212; clean.</text:p></office:text></office:body></office:document-content>"#;
    let odt_path = write_zip_fixture(
        dir,
        "release_notes.odt",
        &[
            ("mimetype", "application/vnd.oasis.opendocument.text"),
            ("content.xml", odt_content),
        ],
    )?;
    let (odt_extracted, odt_prepared) = extract_and_prepare(&odt_path).await?;

    let combined_text = format!("{}\n\n{}", pptx_extracted.text, odt_extracted.text);
    let mut combined_headings = chunk_headings(&pptx_prepared);
    combined_headings.extend(chunk_headings(&odt_prepared));

    let metrics = evaluate_case(
        "pptx_and_odt_containers",
        &combined_text,
        &combined_headings,
        &ExpectedFidelity {
            tokens_text: &[
                "Executive Overview",
                "Hybrid Search Architecture",
                "Rollout Checklist",
                "Emphasize zero-copy mmap latency gains",
                "Chapter 2 Release Notes",
                "Verified ODT build checksum clean",
            ],
            headings: &["Slide 1", "Slide 2", "Slide 10", "Chapter 2 Release Notes"],
            cells: &[
                "Rollout Checklist & Next Steps",
                "Verified ODT\tbuild  checksum \u{2014} clean.",
            ],
            forbidden_noise: &[
                "PLACEHOLDER_SLIDE_99",
                "HIDDEN_STYLE_TOKEN",
                "<p:sld",
                "<text:p",
            ],
            ordered_anchors: &[
                "# Slide 1",
                "Executive Overview",
                "# Slide 2",
                "Hybrid Search Architecture",
                "# Slide 10",
                "Rollout Checklist & Next Steps",
                "Speaker notes:",
                "Emphasize zero-copy mmap latency gains.",
                "Chapter 2 Release Notes",
            ],
        },
    );
    Ok(metrics)
}

async fn eval_markdown_hierarchy_and_breadcrumbs(dir: &Path) -> TestResult<CaseMetrics> {
    let long_parent = "§ 706.07 Final Rejection Practice and Procedure Under 35 U.S.C. 132 When Prior Art Is Newly Cited After Amendment";
    assert!(
        long_parent.chars().count() > 100 && long_parent.chars().count() <= 136,
        "fixture long parent must exceed the 100-char compact breadcrumb budget while staying under MAX_HEADING_CHARS"
    );

    let markdown = format!(
        "# Technical Specification\n\n\
         ## 3.1 Data\n\
         Arti\u{FB01}cial \u{FB02}agship pipelines normalize trans\u{00AD}former corpora cleanly.\n\
         ```python\n\
         # FAKE_CODE_COMMENT_HEADING\n\
         threshold = 0.05\n\
         ```\n\
         94.2 96.1 96.4\n\
         1.5 million tokens were processed without loss.\n\n\
         ### Sources\n\
         Primary ingestion logs come from audited storage snapshots.\n\n\
         ## {long_parent}\n\
         Overview of procedural safeguards.\n\n\
         ### 706.07(a) First Action Criteria\n\
         First action rejections require complete claim-by-claim citation.\n\n\
         ### 706.07(b) Second Action Criteria\n\
         Second action finality applies only when no new grounds are introduced.\n"
    );

    let path = dir.join("spec.md");
    std::fs::write(&path, markdown)?;
    let (extracted, prepared) = extract_and_prepare(&path).await?;
    assert_eq!(extracted.mime_type, "text/markdown");

    // Verify leaf-first compact breadcrumbs under the >100-char parent heading:
    // sibling subsections must keep their full leaf names and remain distinct.
    let chunk_a = prepared
        .chunks()
        .iter()
        .find(|c| c.content().contains("First action rejections require"))
        .ok_or("missing chunk for 706.07(a)")?;
    let chunk_b = prepared
        .chunks()
        .iter()
        .find(|c| c.content().contains("Second action finality applies"))
        .ok_or("missing chunk for 706.07(b)")?;

    let prefix_a = chunk_a
        .context_prefix()
        .ok_or("chunk A must carry context_prefix")?;
    let prefix_b = chunk_b
        .context_prefix()
        .ok_or("chunk B must carry context_prefix")?;
    let crumb_a = prefix_a
        .split(" | ")
        .next()
        .ok_or("prefix A must contain breadcrumb segment")?;
    let crumb_b = prefix_b
        .split(" | ")
        .next()
        .ok_or("prefix B must contain breadcrumb segment")?;

    assert!(
        crumb_a.chars().count() <= 100,
        "compact breadcrumb exceeded 100 chars: {crumb_a:?}"
    );
    assert!(
        crumb_b.chars().count() <= 100,
        "compact breadcrumb exceeded 100 chars: {crumb_b:?}"
    );
    assert!(
        crumb_a.ends_with(" > 706.07(a) First Action Criteria"),
        "leaf-first breadcrumb truncated leaf A: {crumb_a:?}"
    );
    assert!(
        crumb_b.ends_with(" > 706.07(b) Second Action Criteria"),
        "leaf-first breadcrumb truncated leaf B: {crumb_b:?}"
    );
    assert_ne!(
        prefix_a, prefix_b,
        "sibling chunks under a >100-char parent heading must not collide"
    );

    // Ensure fenced `#` comments and decimal lines never become chunk sections.
    let headings = chunk_headings(&prepared);
    for section in &headings {
        assert!(
            !section.contains("FAKE_CODE_COMMENT_HEADING"),
            "fenced code comment leaked into section breadcrumb: {section:?}"
        );
        assert!(
            !section.contains("94.2 96.1"),
            "decimal row leaked into section breadcrumb: {section:?}"
        );
        assert!(
            !section.contains("1.5 million"),
            "wrapped decimal prose leaked into section breadcrumb: {section:?}"
        );
    }

    let metrics = evaluate_case(
        "markdown_hierarchy_and_breadcrumbs",
        &extracted.text,
        &headings,
        &ExpectedFidelity {
            tokens_text: &[
                "Artificial flagship pipelines normalize transformer corpora cleanly",
                "Primary ingestion logs come from audited storage snapshots",
                "First action rejections require complete claim-by-claim citation",
                "Second action finality applies only when no new grounds are introduced",
            ],
            headings: &[
                "Technical Specification > 3.1 Data",
                "Technical Specification > 3.1 Data > Sources",
                "706.07(a) First Action Criteria",
                "706.07(b) Second Action Criteria",
            ],
            cells: &["94.2 96.1 96.4"],
            forbidden_noise: &["\u{FB01}", "\u{FB02}", "\u{00AD}"],
            ordered_anchors: &[
                "# Technical Specification",
                "## 3.1 Data",
                "### Sources",
                "### 706.07(a) First Action Criteria",
                "### 706.07(b) Second Action Criteria",
            ],
        },
    );
    Ok(metrics)
}

async fn eval_local_html_document(dir: &Path) -> TestResult<CaseMetrics> {
    let html = r#"<!DOCTYPE html>
<html>
<head>
  <title>Indexer Handbook</title>
  <style>.banner { color: red; content: "CSS_NOISE_TOKEN"; }</style>
  <script>window.__BOOT_NOISE__ = "SCRIPT_NOISE_TOKEN";</script>
</head>
<body>
  <!-- HTML_COMMENT_NOISE_TOKEN -->
  <noscript>NOSCRIPT_NOISE_TOKEN</noscript>
  <template><p>TEMPLATE_NOISE_TOKEN</p></template>
  <svg><text>SVG_NOISE_TOKEN</text></svg>
  <h1>Indexer Handbook</h1>
  <h2>Pipeline Stages</h2>
  <p>W<b>or</b>d boundaries survive inline tags and AT&amp;amp;T &#8217;26 entities.</p>
  <h3>Metrics Table</h3>
  <table>
    <tr><th>Stage</th><th>Budget</th></tr>
    <tr><td>Parse</td><td>14 ms</td></tr>
    <tr><td>Chunk</td><td>6 ms</td></tr>
  </table>
  <pre>fn keep_indent() {
    let exact = 42;
}</pre>
</body>
</html>"#;

    let path = dir.join("handbook.html");
    std::fs::write(&path, html)?;
    let (extracted, prepared) = extract_and_prepare(&path).await?;
    assert_eq!(extracted.mime_type, "text/html");

    let headings = chunk_headings(&prepared);
    let metrics = evaluate_case(
        "local_html_indexing",
        &extracted.text,
        &headings,
        &ExpectedFidelity {
            tokens_text: &[
                "Indexer Handbook",
                "Word boundaries survive inline tags",
                "keep_indent",
            ],
            headings: &[
                "Indexer Handbook > Pipeline Stages",
                "Indexer Handbook > Pipeline Stages > Metrics Table",
            ],
            cells: &[
                "Stage\tBudget",
                "Parse\t14 ms",
                "Chunk\t6 ms",
                "AT&amp;T \u{2019}26",
                "    let exact = 42;",
            ],
            forbidden_noise: &[
                "CSS_NOISE_TOKEN",
                "SCRIPT_NOISE_TOKEN",
                "HTML_COMMENT_NOISE_TOKEN",
                "NOSCRIPT_NOISE_TOKEN",
                "TEMPLATE_NOISE_TOKEN",
                "SVG_NOISE_TOKEN",
                "<h1>",
                "<script>",
                "<style>",
            ],
            ordered_anchors: &[
                "# Indexer Handbook",
                "## Pipeline Stages",
                "Word boundaries survive inline tags",
                "### Metrics Table",
                "Stage\tBudget",
                "Parse\t14 ms",
            ],
        },
    );
    Ok(metrics)
}

async fn eval_web_article_html() -> TestResult<CaseMetrics> {
    let html = r#"<!DOCTYPE html>
<html>
<head>
  <title>Deterministic Storage Compaction - Systems Journal</title>
  <meta name="author" content="Elena Vance">
  <style>body { font-family: sans-serif; } .ad-banner::after { content: "STYLE_BOILERPLATE_LEAK"; }</style>
  <script>console.log("SCRIPT_BOILERPLATE_LEAK");</script>
</head>
<body>
  <nav class="site-nav">
    <a href="/">NAV_HOME_BOILERPLATE</a>
    <a href="/pricing">NAV_PRICING_BOILERPLATE</a>
    <a href="/login">NAV_LOGIN_BOILERPLATE</a>
  </nav>
  <aside class="sidebar">
    <div class="advertisement">
      <h3>SIDEBAR_AD_BOILERPLATE</h3>
      <p>Subscribe today for exclusive cloud discounts.</p>
    </div>
  </aside>
  <article class="post-content">
    <h1>Deterministic Storage Compaction</h1>
    <p>Log-structured merge trees rely on predictable compaction schedules to prevent write stalls during sustained ingestion bursts. When compaction lags behind incoming memtable flushes, read amplification grows linearly across overlapping sorted runs.</p>
    <h2>Leveled Compaction Guarantees</h2>
    <p>By partitioning disk levels into non-overlapping key ranges with a fixed fanout factor of 10, leveled compaction bounds point-lookup I/O to at most one file per level and keeps p99 read latency below 8.5 milliseconds under mixed workloads.</p>
    <p>Deterministic scheduling replaces background heuristics with explicit byte-budget pacing so tail latency stays flat even while rebuilding 64 gigabytes of SSTables across NVMe stripes.</p>
    <h2>Verification Metrics</h2>
    <p>In benchmark replays over 120 million synthetic records, space amplification remained at 1.11x and write amplification stabilized at 9.4x with zero corrupted checksums detected during crash recovery.</p>
  </article>
  <footer>
    <p>FOOTER_COPYRIGHT_BOILERPLATE All rights reserved.</p>
  </footer>
  <div class="comments">
    <h3>COMMENTS_SECTION_BOILERPLATE</h3>
    <p>First comment spam link.</p>
  </div>
</body>
</html>"#;

    let service = ArticleExtractorService::new()?;
    let article = service
        .extract_article(
            html,
            "https://systemsjournal.example.org/deterministic-compaction",
        )
        .await?;

    let observed_headings = vec![
        article.title.clone(),
        "Leveled Compaction Guarantees".to_owned(),
        "Verification Metrics".to_owned(),
    ];
    let present_headings: Vec<String> = observed_headings
        .into_iter()
        .filter(|h| article.text_content.contains(h) || article.title == *h)
        .collect();

    let metrics = evaluate_case(
        "web_article_readability_html",
        &article.text_content,
        &present_headings,
        &ExpectedFidelity {
            tokens_text: &[
                "Log-structured merge trees rely on predictable compaction schedules",
                "Leveled Compaction Guarantees",
                "fixed fanout factor of 10",
                "below 8.5 milliseconds",
                "rebuilding 64 gigabytes of SSTables",
                "Verification Metrics",
                "120 million synthetic records",
                "space amplification remained at 1.11x",
                "write amplification stabilized at 9.4x",
            ],
            headings: &["Leveled Compaction Guarantees", "Verification Metrics"],
            cells: &["8.5 milliseconds", "64 gigabytes", "1.11x", "9.4x"],
            forbidden_noise: &[
                "STYLE_BOILERPLATE_LEAK",
                "SCRIPT_BOILERPLATE_LEAK",
                "NAV_HOME_BOILERPLATE",
                "NAV_PRICING_BOILERPLATE",
                "NAV_LOGIN_BOILERPLATE",
                "SIDEBAR_AD_BOILERPLATE",
                "FOOTER_COPYRIGHT_BOILERPLATE",
                "COMMENTS_SECTION_BOILERPLATE",
            ],
            ordered_anchors: &[
                "Log-structured merge trees",
                "Leveled Compaction Guarantees",
                "Verification Metrics",
            ],
        },
    );
    Ok(metrics)
}

// ---------------------------------------------------------------------------
// CI-runnable test entry points
// ---------------------------------------------------------------------------

#[tokio::test]
async fn multi_column_pdf_preserves_reading_order_and_section_breadcrumbs() -> TestResult {
    let dir = tempfile::tempdir()?;
    let metrics = eval_multi_column_pdf(dir.path()).await?;
    metrics.assert_meets_bars(FidelityBars::STRICT_LOCAL);
    Ok(())
}

#[tokio::test]
async fn typographic_pdf_normalizes_ligatures_soft_hyphens_and_excludes_rotated_stamp_from_headings(
) -> TestResult {
    let dir = tempfile::tempdir()?;
    let metrics = eval_typographic_and_rotated_stamp_pdf(dir.path()).await?;
    metrics.assert_meets_bars(FidelityBars::STRICT_LOCAL);
    Ok(())
}

#[tokio::test]
async fn landscape_rotated_pdf_preserves_dominant_rotated_body_and_headings() -> TestResult {
    let dir = tempfile::tempdir()?;
    let metrics = eval_landscape_rotated_pdf(dir.path()).await?;
    metrics.assert_meets_bars(FidelityBars::STRICT_LOCAL);
    Ok(())
}

#[tokio::test]
async fn structured_table_pdf_csv_tsv_and_xlsx_preserve_cell_and_row_integrity() -> TestResult {
    let dir = tempfile::tempdir()?;
    eval_table_pdf(dir.path())
        .await?
        .assert_meets_bars(FidelityBars::STRICT_LOCAL);
    eval_csv_and_tsv(dir.path())
        .await?
        .assert_meets_bars(FidelityBars::STRICT_LOCAL);
    eval_xlsx_workbook(dir.path())
        .await?
        .assert_meets_bars(FidelityBars::STRICT_LOCAL);
    Ok(())
}

#[tokio::test]
async fn docx_archive_extracts_structure_tables_lists_unicode_and_excludes_revisions() -> TestResult
{
    let dir = tempfile::tempdir()?;
    let metrics = eval_docx_archive(dir.path()).await?;
    metrics.assert_meets_bars(FidelityBars::STRICT_LOCAL);
    Ok(())
}

#[tokio::test]
async fn office_containers_pptx_odt_and_epub_catalog_contract() -> TestResult {
    let dir = tempfile::tempdir()?;
    eval_pptx_and_odt_containers(dir.path())
        .await?
        .assert_meets_bars(FidelityBars::STRICT_LOCAL);

    // Lattice's file-type catalogue does not yet define an EPUB extraction route.
    // Construct a valid minimal EPUB ZIP and assert clean `UnsupportedFileType`
    // rejection rather than silent empty extraction or a panic.
    let epub_path = write_zip_fixture(
        dir.path(),
        "handbook.epub",
        &[
            ("mimetype", "application/epub+zip"),
            (
                "META-INF/container.xml",
                r#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#,
            ),
            (
                "OEBPS/content.opf",
                r#"<?xml version="1.0" encoding="UTF-8"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Systems Handbook</dc:title></metadata><manifest><item id="ch1" href="ch1.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="ch1"/></spine></package>"#,
            ),
            (
                "OEBPS/ch1.xhtml",
                r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml"><body><h1>Chapter 1</h1><p>Deterministic indexing.</p></body></html>"#,
            ),
        ],
    )?;
    assert!(
        FileFormat::from_extension("epub").is_none(),
        "EPUB gained a FileFormat entry; promote this contract check to a full chapter-order fidelity test"
    );
    let epub_result = ContentExtractor::new().extract_from_file(&epub_path).await;
    assert!(
        matches!(epub_result, Err(AppError::UnsupportedFileType { .. })),
        "expected UnsupportedFileType for .epub, got {epub_result:?}"
    );
    Ok(())
}

#[tokio::test]
async fn markdown_hierarchy_leaf_first_breadcrumbs_and_html_boilerplate_stripping() -> TestResult {
    let dir = tempfile::tempdir()?;
    eval_markdown_hierarchy_and_breadcrumbs(dir.path())
        .await?
        .assert_meets_bars(FidelityBars::STRICT_LOCAL);
    eval_local_html_document(dir.path())
        .await?
        .assert_meets_bars(FidelityBars::STRICT_LOCAL);
    eval_web_article_html()
        .await?
        .assert_meets_bars(FidelityBars::WEB_READABILITY);
    Ok(())
}

#[test]
fn typographic_normalization_covers_all_latin_ligatures_and_layout_spaces() {
    let raw = "di\u{FB00}erent arti\u{FB01}cial \u{FB02}agship e\u{FB03}cient ba\u{FB04}e \u{FB05}yle \u{FB06}andard trans\u{00AD}former\u{00A0}weights\u{2007}99\u{202F}%";
    assert_eq!(
        normalize_typographic_text(raw).as_ref(),
        "different artificial flagship efficient baffle style standard transformer weights 99 %"
    );
}

#[tokio::test]
async fn full_extraction_fidelity_scorecard_meets_release_bars() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut scorecard = FidelityScorecard::default();

    scorecard.record(
        eval_multi_column_pdf(dir.path()).await?,
        FidelityBars::STRICT_LOCAL,
    );
    scorecard.record(
        eval_typographic_and_rotated_stamp_pdf(dir.path()).await?,
        FidelityBars::STRICT_LOCAL,
    );
    scorecard.record(
        eval_landscape_rotated_pdf(dir.path()).await?,
        FidelityBars::STRICT_LOCAL,
    );
    scorecard.record(
        eval_table_pdf(dir.path()).await?,
        FidelityBars::STRICT_LOCAL,
    );
    scorecard.record(
        eval_csv_and_tsv(dir.path()).await?,
        FidelityBars::STRICT_LOCAL,
    );
    scorecard.record(
        eval_xlsx_workbook(dir.path()).await?,
        FidelityBars::STRICT_LOCAL,
    );
    scorecard.record(
        eval_docx_archive(dir.path()).await?,
        FidelityBars::STRICT_LOCAL,
    );
    scorecard.record(
        eval_pptx_and_odt_containers(dir.path()).await?,
        FidelityBars::STRICT_LOCAL,
    );
    scorecard.record(
        eval_markdown_hierarchy_and_breadcrumbs(dir.path()).await?,
        FidelityBars::STRICT_LOCAL,
    );
    scorecard.record(
        eval_local_html_document(dir.path()).await?,
        FidelityBars::STRICT_LOCAL,
    );
    scorecard.record(
        eval_web_article_html().await?,
        FidelityBars::WEB_READABILITY,
    );

    scorecard.assert_aggregate_bars(0.98);
    Ok(())
}
