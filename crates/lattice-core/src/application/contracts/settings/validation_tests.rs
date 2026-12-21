use super::{SettingsDto, VectorIndexCompressionModeDto};

#[test]
fn default_settings_validate_without_errors() {
    let result = SettingsDto::default().validate();

    assert!(result.valid);
    assert!(!result.has_errors());
}

#[test]
fn invalid_values_are_reported_under_their_category() {
    let mut settings = SettingsDto::default();
    settings.indexing.chunk_size = 0;
    settings.search.similarity_threshold = 1.5;

    let result = settings.validate();

    assert!(!result.valid);
    assert!(result.has_errors());
    assert!(result.errors.contains_key("indexing"));
    assert!(result.errors.contains_key("search"));
}

#[test]
fn a_zero_highlight_term_budget_is_a_warning_not_an_error() {
    let mut settings = SettingsDto::default();
    settings.llm.tool_output.highlight_terms_max = 0;

    let result = settings.validate();

    assert!(result.valid);
    assert!(result.has_warnings());
    assert!(result.warnings.contains_key("llm"));
}

/// The dims are remembered while the mode is `none`, so validation only
/// reads them when truncation is actually on. Rejecting a remembered value
/// nothing consumes would make the whole settings document unsaveable.
#[test]
fn vector_compression_dims_are_only_checked_when_truncation_is_on() {
    let mut settings = SettingsDto::default();
    settings.search.vector_index_compression.mode = VectorIndexCompressionModeDto::None;
    settings.search.vector_index_compression.dims = 0;
    assert!(settings.validate().valid);

    settings.search.vector_index_compression.mode = VectorIndexCompressionModeDto::Truncated;
    let rejected = settings.validate();
    assert!(!rejected.valid);
    assert!(rejected
        .errors
        .values()
        .flatten()
        .any(|message| message.contains("vector_index_compression.dims")));

    settings.search.vector_index_compression.dims = 512;
    assert!(settings.validate().valid);

    settings.search.vector_index_compression.dims = 100_000;
    assert!(settings.validate().valid);
}

/// The page-fetch timeout bounds the pipeline's own page reads. With page
/// reading off nothing uses it, and a 0 left there made every save fail.
#[test]
fn the_page_fetch_timeout_is_only_checked_when_pages_are_read() {
    let mut settings = SettingsDto::default();
    settings.search.retrieval_tuning.read_web_pages = false;
    settings.search.retrieval_tuning.web_page_fetch_timeout_secs = 0;
    assert!(settings.validate().valid);

    settings.search.retrieval_tuning.read_web_pages = true;
    let rejected = settings.validate();
    assert!(!rejected.valid);
    assert!(rejected
        .errors
        .values()
        .flatten()
        .any(|message| message.contains("web_page_fetch_timeout_secs")));
}

#[test]
fn nan_float_settings_are_rejected() {
    let mut settings = SettingsDto::default();
    settings.search.similarity_threshold = f32::NAN;
    settings.search.hybrid_search_alpha = f32::NAN;
    settings
        .search
        .retrieval_tuning
        .doc_support_multi_hit_ratio_factor = f32::NAN;
    settings.llm.temperature = f32::NAN;
    settings.llm.top_p = f32::NAN;
    settings.llm.repeat_penalty = f32::NAN;

    let result = settings.validate();

    assert!(!result.valid);
    let search_errors = result.errors.get("search").expect("search errors");
    assert!(search_errors
        .iter()
        .any(|m| m.contains("similarity_threshold")));
    assert!(search_errors
        .iter()
        .any(|m| m.contains("hybrid_search_alpha")));
    assert!(search_errors
        .iter()
        .any(|m| m.contains("doc support ratio factors")));
    let llm_errors = result.errors.get("llm").expect("llm errors");
    assert!(llm_errors.iter().any(|m| m.contains("temperature")));
    assert!(llm_errors.iter().any(|m| m.contains("top_p")));
    assert!(llm_errors.iter().any(|m| m.contains("repeat_penalty")));
}

#[test]
fn nan_single_hit_ratio_factor_is_rejected() {
    let mut settings = SettingsDto::default();
    settings
        .search
        .retrieval_tuning
        .doc_support_single_hit_ratio_factor = f32::NAN;

    let result = settings.validate();

    assert!(!result.valid);
    let search_errors = result.errors.get("search").expect("search errors");
    assert!(search_errors
        .iter()
        .any(|m| m.contains("doc support ratio factors")));
}

#[test]
fn infinite_float_settings_are_rejected() {
    let mut repeat_penalty = SettingsDto::default();
    repeat_penalty.llm.repeat_penalty = f32::INFINITY;
    let repeat_result = repeat_penalty.validate();
    assert!(!repeat_result.valid);
    assert!(repeat_result
        .errors
        .get("llm")
        .expect("llm errors")
        .iter()
        .any(|m| m.contains("repeat_penalty")));

    let mut multi_hit = SettingsDto::default();
    multi_hit
        .search
        .retrieval_tuning
        .doc_support_multi_hit_ratio_factor = f32::INFINITY;
    let multi_result = multi_hit.validate();
    assert!(!multi_result.valid);
    assert!(multi_result
        .errors
        .get("search")
        .expect("search errors")
        .iter()
        .any(|m| m.contains("doc support ratio factors")));

    let mut single_hit = SettingsDto::default();
    single_hit
        .search
        .retrieval_tuning
        .doc_support_single_hit_ratio_factor = f32::INFINITY;
    let single_result = single_hit.validate();
    assert!(!single_result.valid);
    assert!(single_result
        .errors
        .get("search")
        .expect("search errors")
        .iter()
        .any(|m| m.contains("doc support ratio factors")));
}
