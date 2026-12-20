//! Validating a whole settings document into errors and warnings.
use super::{
    presence_penalty_problem, LLMProvider, SettingsDto, ValidationResult,
    VectorIndexCompressionModeDto, MIN_LLM_STALL_TIMEOUT_SECONDS,
};
use crate::application::contracts::tools::builtin;
use url::Url;

fn is_positive_finite(value: f32) -> bool {
    value.is_finite() && value > 0.0
}

impl SettingsDto {
    /// Validate the settings document into errors and warnings.
    pub fn validate(&self) -> ValidationResult {
        let mut result = ValidationResult::success();
        self.validate_indexing(&mut result);
        self.validate_search(&mut result);
        self.validate_llm(&mut result);
        self.validate_ui(&mut result);
        self.validate_sync(&mut result);
        for problem in self.sourcing.problems() {
            result.add_error("sourcing", problem);
        }
        self.validate_backup(&mut result);
        result
    }

    fn validate_indexing(&self, result: &mut ValidationResult) {
        if self.indexing.chunk_size == 0 {
            result.add_error("indexing", "chunk_size must be greater than 0".to_string());
        }
        if self.indexing.chunk_overlap >= self.indexing.chunk_size {
            result.add_error(
                "indexing",
                "chunk_overlap must be less than chunk_size".to_string(),
            );
        }
        if self.indexing.batch_size == 0 {
            result.add_error("indexing", "batch_size must be greater than 0".to_string());
        }
    }

    fn validate_search(&self, result: &mut ValidationResult) {
        if self.search.max_results == 0 {
            result.add_error("search", "max_results must be greater than 0".to_string());
        }
        if !(0.0..=1.0).contains(&self.search.similarity_threshold) {
            result.add_error(
                "search",
                "similarity_threshold must be between 0.0 and 1.0".to_string(),
            );
        }
        if !(0.0..=1.0).contains(&self.search.hybrid_search_alpha) {
            result.add_error(
                "search",
                "hybrid_search_alpha must be between 0.0 and 1.0".to_string(),
            );
        }
        // Only checked when truncation is on: the numbers are remembered while
        // the mode is `none`, and rejecting a remembered value the index never
        // reads would make the whole settings document unsaveable.
        if self.search.vector_index_compression.mode == VectorIndexCompressionModeDto::Truncated
            && self.search.vector_index_compression.dims == 0
        {
            result.add_error(
                "search",
                "vector_index_compression.dims must be greater than 0".to_string(),
            );
        }
        self.validate_retrieval_tuning(result);
    }

    fn validate_retrieval_tuning(&self, result: &mut ValidationResult) {
        let tuning = &self.search.retrieval_tuning;
        if tuning.doc_shortlist_candidate_min == 0
            || tuning.doc_shortlist_candidate_min > tuning.doc_shortlist_candidate_max
        {
            result.add_error(
                "search",
                "doc_shortlist_candidate_min must be > 0 and <= doc_shortlist_candidate_max"
                    .to_string(),
            );
        }
        if tuning.doc_shortlist_doc_min == 0
            || tuning.doc_shortlist_doc_min > tuning.doc_shortlist_doc_max
        {
            result.add_error(
                "search",
                "doc_shortlist_doc_min must be > 0 and <= doc_shortlist_doc_max".to_string(),
            );
        }
        if tuning.shortlist_gate_min_candidates == 0 || tuning.shortlist_gate_min_docs == 0 {
            result.add_error(
                "search",
                "shortlist gate minimums must be greater than 0".to_string(),
            );
        }
        if tuning.wiki_search_max_results == 0 || tuning.web_search_max_results == 0 {
            result.add_error(
                "search",
                "wiki_search_max_results and web_search_max_results must be greater than 0"
                    .to_string(),
            );
        }
        // The timeout bounds only the pipeline's own page reads, so it is
        // only wrong when those are on.
        if tuning.read_web_pages && tuning.web_page_fetch_timeout_secs == 0 {
            result.add_error(
                "search",
                "web_page_fetch_timeout_secs must be greater than 0".to_string(),
            );
        }
        if tuning.deep_research_depth == 0 {
            result.add_error(
                "search",
                "deep_research_depth must be greater than 0".to_string(),
            );
        }
        if tuning.deep_research_branch_queries == 0 {
            result.add_error(
                "search",
                "deep_research_branch_queries must be greater than 0".to_string(),
            );
        }
        if tuning.external_search_query_max_chars == 0 || tuning.rerank_query_max_chars == 0 {
            result.add_error(
                "search",
                "query character limits must be greater than 0".to_string(),
            );
        }
        if tuning.external_search_max_wiki_terms == 0 || tuning.external_search_max_web_terms == 0 {
            result.add_error(
                "search",
                "external_search_max_wiki_terms and external_search_max_web_terms must be > 0"
                    .to_string(),
            );
        }
        if tuning.rerank_max_candidates == 0 {
            result.add_error(
                "search",
                "rerank_max_candidates must be greater than 0".to_string(),
            );
        }
        if tuning.overlap_min_hits_for_multi_term == 0 {
            result.add_error(
                "search",
                "overlap_min_hits_for_multi_term must be greater than 0".to_string(),
            );
        }
        if !(0.0..=1.0).contains(&tuning.sufficiency_min_top_score)
            || !(0.0..=1.0).contains(&tuning.sufficiency_min_term_coverage)
        {
            result.add_error(
                "search",
                "sufficiency thresholds must be between 0.0 and 1.0".to_string(),
            );
        }
        if !is_positive_finite(tuning.doc_support_multi_hit_ratio_factor)
            || !is_positive_finite(tuning.doc_support_single_hit_ratio_factor)
        {
            result.add_error(
                "search",
                "doc support ratio factors must be greater than 0.0".to_string(),
            );
        }
        if !(0.0..=1.0).contains(&tuning.doc_support_multi_hit_ratio_min)
            || !(0.0..=1.0).contains(&tuning.doc_support_multi_hit_ratio_max)
            || tuning.doc_support_multi_hit_ratio_min > tuning.doc_support_multi_hit_ratio_max
        {
            result.add_error(
                "search",
                "doc_support_multi_hit_ratio bounds must be between 0.0 and 1.0 and ordered"
                    .to_string(),
            );
        }
        if !(0.0..=1.0).contains(&tuning.doc_support_single_hit_ratio_min)
            || !(0.0..=1.0).contains(&tuning.doc_support_single_hit_ratio_max)
            || tuning.doc_support_single_hit_ratio_min > tuning.doc_support_single_hit_ratio_max
        {
            result.add_error(
                "search",
                "doc_support_single_hit_ratio bounds must be between 0.0 and 1.0 and ordered"
                    .to_string(),
            );
        }
    }

    fn validate_llm(&self, result: &mut ValidationResult) {
        if !(0.0..=2.0).contains(&self.llm.temperature) {
            result.add_error("llm", "temperature must be between 0.0 and 2.0".to_string());
        }
        if !(0.0..=1.0).contains(&self.llm.top_p) {
            result.add_error("llm", "top_p must be between 0.0 and 1.0".to_string());
        }
        if self.llm.top_k < 0 {
            result.add_error(
                "llm",
                "top_k must be greater than or equal to 0".to_string(),
            );
        }
        if !is_positive_finite(self.llm.repeat_penalty) {
            result.add_error("llm", "repeat_penalty must be greater than 0.0".to_string());
        }
        let generation_problems = presence_penalty_problem("llm", self.llm.presence_penalty)
            .into_iter()
            .chain(self.llm.thinking_sampling.problems("thinking_sampling"))
            .chain(self.llm.speculative_decoding.problem())
            .chain(self.llm.vision_problems())
            .chain(self.llm.model_window_problems());
        for problem in generation_problems {
            result.add_error("llm", problem);
        }
        if self.llm.max_tokens == 0 {
            result.add_error("llm", "max_tokens must be greater than 0".to_string());
        }
        if self.llm.context_window == 0 {
            result.add_error("llm", "context_window must be greater than 0".to_string());
        }
        if self.llm.provider == LLMProvider::Ollama {
            if self.llm.ollama_url.is_empty() {
                result.add_error("llm", "ollama_url cannot be empty".to_string());
            }
            if self.llm.model.is_empty() {
                result.add_error("llm", "model cannot be empty".to_string());
            }
        }
        if let Err(error) = self.llm.llama_cpp.validated_base_url() {
            result.add_error("llm", error.to_string());
        }
        if self.llm.timeout_seconds < MIN_LLM_STALL_TIMEOUT_SECONDS {
            result.add_error(
                "llm",
                format!(
                    "timeout_seconds is the stall timeout — the silence a response may go without \
                     being declared dead — and must be at least {} second",
                    MIN_LLM_STALL_TIMEOUT_SECONDS
                ),
            );
        }
        self.validate_external_model_directories(result);
        self.validate_llm_templates_and_routing(result);
        self.validate_custom_tools(result);
    }

    fn validate_external_model_directories(&self, result: &mut ValidationResult) {
        for path in &self.llm.external_model_directories {
            let trimmed = path.trim();
            if trimmed.is_empty() {
                result.add_error(
                    "llm",
                    "external_model_directories cannot contain empty paths".to_string(),
                );
                continue;
            }
            if trimmed.contains('\0') {
                result.add_error(
                    "llm",
                    "external_model_directories cannot contain null bytes".to_string(),
                );
                continue;
            }
            if !std::path::Path::new(trimmed).is_absolute() {
                result.add_warning(
                    "llm",
                    format!(
                        "external_model_directories path '{}' is not absolute and may be ignored",
                        trimmed
                    ),
                );
            }
        }
    }

    fn validate_llm_templates_and_routing(&self, result: &mut ValidationResult) {
        let prompts = &self.llm.prompts;
        let tool_templates = &self.llm.tool_output.templates;

        for (label, template) in [
            ("rag_prompt_template", prompts.rag_prompt_template.as_str()),
            (
                "greeting_prompt_template",
                prompts.greeting_prompt_template.as_str(),
            ),
            (
                "no_context_prompt_template",
                prompts.no_context_prompt_template.as_str(),
            ),
        ] {
            if template.trim().is_empty() {
                result.add_error("llm", format!("{label} cannot be empty"));
            }
        }

        if self.llm.tool_output.excerpt_chars == 0 {
            result.add_error(
                "llm",
                "tool_output.excerpt_chars must be greater than 0".to_string(),
            );
        }
        if self.llm.tool_output.highlight_terms_max == 0 {
            result.add_warning(
                "llm",
                "tool_output.highlight_terms_max is 0; excerpts will be less relevant".to_string(),
            );
        }
        if !self.llm.router.enabled {
            result.add_warning(
                "llm",
                "router.enabled is false; follow-up routing will use deterministic fallback behavior"
                    .to_string(),
            );
        }
        if self.llm.router.enabled && self.llm.router.model.trim().is_empty() {
            result.add_error(
                "llm",
                "router.model cannot be empty; configure a small router model (e.g. Qwen 3.5 4B)"
                    .to_string(),
            );
        }

        for (label, template) in [
            (
                "tool_output.templates.default_template",
                tool_templates.default_template.as_str(),
            ),
            (
                "tool_output.templates.get_document_template",
                tool_templates.get_document_template.as_str(),
            ),
            (
                "tool_output.templates.semantic_search_template",
                tool_templates.semantic_search_template.as_str(),
            ),
        ] {
            if template.trim().is_empty() {
                result.add_error("llm", format!("{label} cannot be empty"));
            }
        }

        for (label, template, placeholder) in [
            (
                "rag_prompt_template",
                prompts.rag_prompt_template.as_str(),
                "{context}",
            ),
            (
                "rag_prompt_template",
                prompts.rag_prompt_template.as_str(),
                "{question}",
            ),
            (
                "greeting_prompt_template",
                prompts.greeting_prompt_template.as_str(),
                "{question}",
            ),
            (
                "no_context_prompt_template",
                prompts.no_context_prompt_template.as_str(),
                "{question}",
            ),
            (
                "tool_output.templates.default_template",
                tool_templates.default_template.as_str(),
                "{json}",
            ),
            (
                "tool_output.templates.get_document_template",
                tool_templates.get_document_template.as_str(),
                "{excerpt}",
            ),
            (
                "tool_output.templates.semantic_search_template",
                tool_templates.semantic_search_template.as_str(),
                "{results}",
            ),
        ] {
            if !template.contains(placeholder) {
                result.add_warning("llm", format!("{label} missing {placeholder} placeholder"));
            }
        }
    }

    fn validate_custom_tools(&self, result: &mut ValidationResult) {
        let mut custom_tool_names = std::collections::HashSet::new();
        for tool in &self.llm.custom_tools {
            if !tool.enabled {
                continue;
            }

            let tool_name = tool.name.trim();
            let display_name = if tool_name.is_empty() {
                "<unnamed>"
            } else {
                tool_name
            };
            if tool_name.is_empty() {
                result.add_error("llm", "custom_tools.name cannot be empty".to_string());
            } else {
                let valid_name = tool_name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_');
                if !valid_name {
                    result.add_error(
                        "llm",
                        format!(
                            "custom_tools.name '{tool_name}' must use only alphanumeric characters and underscores"
                        ),
                    );
                }
                if !custom_tool_names.insert(tool_name.to_string()) {
                    result.add_error("llm", format!("Duplicate custom tool name '{tool_name}'"));
                }
                if builtin::is_builtin(tool_name) {
                    result.add_error(
                        "llm",
                        format!("custom tool name '{tool_name}' is reserved for a built-in tool"),
                    );
                }
            }

            if tool.description.trim().is_empty() {
                result.add_error(
                    "llm",
                    format!("custom tool '{tool_name}' description cannot be empty"),
                );
            }

            if tool.query_param.trim().is_empty() {
                result.add_error(
                    "llm",
                    format!("custom tool '{display_name}' query_param cannot be empty"),
                );
            }

            if tool.default_max_results == 0 {
                result.add_error(
                    "llm",
                    format!(
                        "custom tool '{display_name}' default_max_results must be greater than 0"
                    ),
                );
            }

            match Url::parse(tool.endpoint.trim()) {
                Ok(parsed) => {
                    if !matches!(parsed.scheme(), "https" | "http") {
                        result.add_error(
                            "llm",
                            format!("custom tool '{display_name}' endpoint must use http or https"),
                        );
                    }
                }
                Err(_) => {
                    result.add_error(
                        "llm",
                        format!("custom tool '{display_name}' endpoint must be a valid URL"),
                    );
                }
            }
        }
    }

    fn validate_ui(&self, result: &mut ValidationResult) {
        if self.ui.font_size < 8 || self.ui.font_size > 72 {
            result.add_error("ui", "font_size must be between 8 and 72".to_string());
        }
        if self.ui.results_per_page == 0 {
            result.add_error("ui", "results_per_page must be greater than 0".to_string());
        }
        if !["light", "dark", "system"].contains(&self.ui.theme.as_str()) {
            result.add_warning(
                "ui",
                format!("Unknown theme '{}', using 'system'", self.ui.theme),
            );
        }
    }

    fn validate_sync(&self, result: &mut ValidationResult) {
        if self.sync.sync_enabled && self.sync.sync_url.is_empty() {
            result.add_error(
                "sync",
                "sync_url is required when sync is enabled".to_string(),
            );
        }
        if self.sync.sync_interval_minutes == 0 {
            result.add_error(
                "sync",
                "sync_interval_minutes must be greater than 0".to_string(),
            );
        }
    }

    fn validate_backup(&self, result: &mut ValidationResult) {
        // `backup_path` is intentionally empty: scheduled backups always use
        // the application-owned backups directory. The field is retained for
        // settings-file compatibility, but accepting an arbitrary value here
        // would only defer a guaranteed adapter rejection until the scheduler
        // runs. Reject it while saving so the failure is immediate and visible.
        if !self.backup.backup_path.is_empty() {
            result.add_error(
                "backup",
                "custom backup locations are not supported; leave backup_path empty to use the application's protected backups directory".to_string(),
            );
        }
        if self.backup.backup_retention_days == 0 {
            result.add_warning(
                "backup",
                "backup_retention_days is 0, backups won't be retained".to_string(),
            );
        }
        if !["daily", "weekly", "monthly"].contains(&self.backup.backup_frequency.as_str()) {
            result.add_warning(
                "backup",
                format!(
                    "Unknown backup frequency '{}', using 'daily'",
                    self.backup.backup_frequency
                ),
            );
        }
    }
}
