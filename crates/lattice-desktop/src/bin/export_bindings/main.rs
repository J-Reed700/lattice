//! TypeScript Bindings Generator
//!
//! Standalone binary that generates TypeScript type definitions for registered
//! Specta-compatible plugin commands.
//!
//! # Output
//!
//! Creates `src/lib/bindings.ts` with:
//! - TypeScript wrappers and DTOs for the registered plugin commands, each
//!   invoking its plugin route (`plugin:<plugin>|<command>`)
//! - Auto-exported DTOs from command signatures
//! - The registered constants, in name order
//! - A deterministic generated header
//!
//! and `src/shared/ipc/routes.generated.ts`, the plugin that owns each command,
//! which the renderer's transport invokes through.
//!
//! `--check` compares both against the committed files and writes neither.

mod contracts;
mod routes;
mod settings;

use specta_typescript::{BigIntExportBehavior, Typescript};
use std::path::{Path, PathBuf};

fn normalize_generated_bindings(generated: &str) -> Result<String, String> {
    let generated =
        settings::normalize_settings_output(generated).map_err(|error| error.to_string())?;
    let generated = constants_in_name_order(&generated)?;
    let normalized = generated
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n");
    Ok(format!("{normalized}\n"))
}

/// The bindings with their constants in name order. tauri-specta keeps
/// constants in a `HashMap`, so each run would otherwise write them in an
/// order of its own, and `--check` would find the committed file stale.
fn constants_in_name_order(generated: &str) -> Result<String, String> {
    const START: &str = "/** user-defined constants **/";
    const END: &str = "/** user-defined types **/";
    let (before, rest) = generated
        .split_once(START)
        .ok_or("The bindings have no constants block.")?;
    let (block, after) = rest
        .split_once(END)
        .ok_or("The bindings' constants block has no end.")?;
    let mut constants: Vec<&str> = block
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    if let Some(line) = constants
        .iter()
        .find(|line| !line.starts_with("export const "))
    {
        return Err(format!(
            "A constant of the bindings is not one line: {line}"
        ));
    }
    constants.sort_unstable();
    Ok(format!(
        "{before}{START}\n\n{}\n\n{END}{after}",
        constants.join("\n")
    ))
}

/// Where `generated` and `committed` first differ, as a 1-based line number
/// and the two lines; `None` when they are the same text. Compared line by
/// line, so a CRLF checkout on Windows matches LF output; a missing line is
/// reported against an empty one.
fn first_difference(generated: &str, committed: &str) -> Option<(usize, String, String)> {
    let mut generated_lines = generated.lines();
    let mut committed_lines = committed.lines();
    let mut line_number = 0usize;
    loop {
        line_number += 1;
        match (generated_lines.next(), committed_lines.next()) {
            (None, None) => return None,
            (generated, committed) if generated == committed => {}
            (generated, committed) => {
                return Some((
                    line_number,
                    generated.unwrap_or_default().to_string(),
                    committed.unwrap_or_default().to_string(),
                ));
            }
        }
    }
}

fn main() {
    let check_only = std::env::args().skip(1).any(|arg| arg == "--check");
    if let Err(error) = run(check_only) {
        eprintln!("✗ {error}");
        std::process::exit(1);
    }
}

/// The two generated files and their contents, rendered from the commands.
fn render(workspace_root: &Path) -> Result<Vec<(PathBuf, String)>, String> {
    // Build the tauri_specta builder with all plugin commands.
    // rustfmt::skip: collect_commands! parses each entry as a `path`, and
    // rustfmt would split the turbofish on the generic command across lines.
    #[rustfmt::skip]
    let builder =
        tauri_specta::Builder::<tauri::Wry>::new().commands(tauri_specta::collect_commands![
            lattice::features::explorer::plugin::explorer_resolve_root,
            lattice::features::explorer::plugin::explorer_list_dir,
            lattice::features::explorer::plugin::explorer_read_file,
            lattice::features::explorer::plugin::explorer_read_file_bytes,
            lattice::features::explorer::plugin::explorer_save_file,
            lattice::features::explorer::plugin::explorer_locate_file,
            lattice::features::explorer::plugin::explorer_search,
            lattice::features::explorer::plugin::set_conversation_explorer_root,
            lattice::features::explorer::plugin::explorer_index_open,
            lattice::features::explorer::plugin::explorer_index_close,
            lattice::features::explorer::plugin::explorer_index_status,
            lattice::features::explorer::plugin::explorer_index_rebuild,
            lattice::features::explorer::plugin::explorer_folders_list,
            lattice::features::explorer::plugin::explorer_folder_rename,
            lattice::features::explorer::plugin::explorer_folder_set_pinned,
            lattice::features::explorer::plugin::explorer_folder_set_last_thread,
            lattice::features::explorer::plugin::explorer_folder_set_settings,
            lattice::features::explorer::plugin::explorer_folder_delete_index,
            lattice::features::explorer::plugin::explorer_folder_remove,
            lattice::features::git_review::plugin::git_review_open_repository,
            lattice::features::git_review::plugin::git_review_list_refs,
            lattice::features::git_review::plugin::git_review_list_commits,
            lattice::features::git_review::plugin::git_review_create,
            lattice::features::git_review::plugin::git_review_list,
            lattice::features::git_review::plugin::git_review_get,
            lattice::features::git_review::plugin::git_review_set_comparison,
            lattice::features::git_review::plugin::git_review_refresh,
            lattice::features::git_review::plugin::git_review_rename,
            lattice::features::git_review::plugin::git_review_set_state,
            lattice::features::git_review::plugin::git_review_delete,
            lattice::features::git_review::plugin::git_review_set_lens,
            lattice::features::git_review::plugin::git_review_lenses,
            lattice::features::git_review::plugin::git_review_save_lens,
            lattice::features::git_review::plugin::git_review_delete_lens,
            lattice::features::git_review::plugin::git_review_read_rubric_file,
            lattice::features::git_review::plugin::git_review_files,
            lattice::features::git_review::plugin::git_review_file_diff,
            lattice::features::git_review::plugin::git_review_file_at,
            lattice::features::git_review::plugin::git_review_set_viewed,
            lattice::features::git_review::plugin::git_review_presets,
            lattice::features::git_review::plugin::git_review_save_preset,
            lattice::features::git_review::plugin::git_review_delete_preset,
            lattice::features::git_review::plugin::git_review_reorder_presets,
            lattice::features::git_review::plugin::git_review_repository_settings,
            lattice::features::git_review::plugin::git_review_set_repository_settings,
            lattice::features::git_review::plugin::git_review_discussions,
            lattice::features::git_review::plugin::git_review_add_discussion,
            lattice::features::git_review::plugin::git_review_add_comment,
            lattice::features::git_review::plugin::git_review_edit_comment,
            lattice::features::git_review::plugin::git_review_delete_comment,
            lattice::features::git_review::plugin::git_review_set_discussion_state,
            lattice::features::git_review::plugin::git_review_accept_drafts,
            lattice::features::git_review::plugin::git_review_dismiss_drafts,
            lattice::features::git_review::plugin::git_review_interdiff,
            lattice::features::git_review::plugin::git_review_watch,
            lattice::features::git_review::plugin::git_review_unwatch,
            lattice::features::git_review::plugin::git_review_bind_conversation,
            lattice::features::git_review::plugin::git_review_compose_handoff,
            lattice::features::git_review::plugin::git_review_mark_sent,
            lattice::features::git_review::plugin::git_review_compose_ai_pass,
            lattice::features::git_review::plugin::git_review_export_markdown,
            lattice::features::git_review::plugin::git_review_start_ai_pass,
            lattice::features::git_review::plugin::git_review_cancel_ai_pass,
            lattice::features::git_review::plugin::git_review_forge_hosts,
            lattice::features::git_review::plugin::git_review_save_forge_host,
            lattice::features::git_review::plugin::git_review_remove_forge_host,
            lattice::features::git_review::plugin::git_review_test_forge_host,
            lattice::features::git_review::plugin::git_review_forge_projects,
            lattice::features::git_review::plugin::git_review_list_change_requests,
            lattice::features::git_review::plugin::git_review_open_change_request,
            lattice::features::git_review::plugin::git_review_change_request,
            lattice::features::git_review::plugin::git_review_timeline,
            lattice::features::git_review::plugin::git_review_sync_forge,
            lattice::features::git_review::plugin::git_review_load_remote_image,
            lattice::features::git_review::plugin::git_review_set_publish_mode,
            lattice::features::git_review::plugin::git_review_comment_now,
            lattice::features::git_review::plugin::git_review_submit_forge_review,
            lattice::features::git_review::plugin::git_review_set_forge_resolved,
            lattice::features::git_review::plugin::git_review_post_timeline_comment,
            lattice::features::hub::plugin::hub_list_proposals,
            lattice::features::hub::plugin::hub_pending_proposal_count,
            lattice::features::hub::plugin::hub_accept_proposal,
            lattice::features::hub::plugin::hub_reject_proposal,
            lattice::features::hub::plugin::hub_accept_owner_proposals,
            lattice::features::hub::plugin::hub_list_clients,
            lattice::features::hub::plugin::hub_create_client,
            lattice::features::hub::plugin::hub_update_client_grant,
            lattice::features::hub::plugin::hub_rotate_client_token,
            lattice::features::hub::plugin::hub_revoke_client,
            lattice::features::hub::plugin::hub_preview_client_access,
            lattice::features::hub::plugin::hub_preview_memory_access,
            lattice::features::hub::plugin::hub_list_vaults,
            lattice::features::hub::plugin::hub_preview_sensitivity_change,
            lattice::features::hub::plugin::hub_set_space_sensitivity,
            lattice::features::hub::plugin::hub_set_default_vault_sensitivity,
            lattice::features::hub::plugin::hub_set_uplink_space,
            lattice::features::hub::plugin::hub_get_host_status,
            lattice::features::hub::plugin::hub_save_host_config,
            lattice::features::hub::plugin::hub_start_host,
            lattice::features::hub::plugin::hub_stop_host,
            lattice::features::hub::plugin::hub_get_spoke_status,
            lattice::features::hub::plugin::hub_save_spoke_config,
            lattice::features::hub::plugin::hub_test_hub_connection,
            lattice::features::hub::plugin::hub_uplink_document,
            lattice::features::hub::plugin::hub_start_pull_sync,
            lattice::features::hub::plugin::hub_list_audit_entries,
            lattice::features::hub::plugin::hub_export_audit_jsonl::<tauri::Wry>,
            lattice::features::hub::plugin::hub_get_document_provenance,
            lattice::features::hub::plugin::hub_get_staging_status,
            lattice::features::hub::plugin::hub_sweep_staged_blobs,
            lattice::features::memory::plugin::memory_list_catalog,
            lattice::features::memory::plugin::memory_get_summary_counts,
            lattice::features::memory::plugin::memory_get_detail,
            lattice::features::memory::plugin::memory_create,
            lattice::features::memory::plugin::memory_apply_command,
            lattice::features::memory::plugin::memory_bulk_command,
            lattice::features::learning::plugin::get_learning_plan,
            lattice::features::learning::plugin::get_learning_portability_workspace,
            lattice::features::learning::plugin::export_learning_pack,
            lattice::features::learning::plugin::preview_learning_pack_import,
            lattice::features::learning::plugin::apply_learning_pack_import,
            lattice::features::learning::plugin::cancel_learning_pack_import_preview,
            lattice::features::learning::plugin::save_learning_pack_as::<tauri::Wry>,
            lattice::features::learning::plugin::export_all_learning_packs::<tauri::Wry>,
            lattice::features::learning::plugin::preview_learning_curriculum_revision,
            lattice::features::learning::plugin::accept_learning_curriculum_revision,
            lattice::features::learning::plugin::discard_learning_curriculum_revision,
            lattice::features::learning::plugin::start_learning_diagnostic,
            lattice::features::learning::plugin::submit_learning_diagnostic,
            lattice::features::learning::plugin::skip_learning_diagnostic,
            lattice::features::learning::plugin::start_learning_generation_job,
            lattice::features::learning::plugin::cancel_learning_generation_job,
            lattice::features::learning::plugin::retry_learning_generation_job,
            lattice::features::learning::plugin::prioritize_learning_generation_job,
            lattice::features::learning::plugin::reset_learning_lesson_preparation,
            lattice::features::learning::plugin::get_learning_generation_job,
            lattice::features::learning::plugin::list_learning_programs,
            lattice::features::learning::plugin::get_learning_program,
            lattice::features::learning::plugin::get_learning_lesson_evidence,
            lattice::features::learning::plugin::get_learning_program_verifier_audit,
            lattice::features::learning::plugin::set_learning_program_verifier_audit,
            lattice::features::learning::plugin::get_learning_lesson_audit,
            lattice::features::learning::plugin::audit_learning_lesson_now,
            lattice::features::learning::plugin::get_learning_outline_evidence,
            lattice::features::learning::plugin::generate_learning_program,
            lattice::features::learning::plugin::cancel_learning_outline,
            lattice::features::learning::plugin::repair_learning_outline,
            lattice::features::learning::plugin::list_learning_outline_runs,
            lattice::features::learning::plugin::accept_learning_program,
            lattice::features::learning::plugin::prepare_learning_lesson,
            lattice::features::learning::plugin::prepare_learning_module,
            lattice::features::learning::plugin::prepare_learning_lessons,
            lattice::features::learning::plugin::get_learning_course_plan,
            lattice::features::learning::plugin::plan_learning_course,
            lattice::features::learning::plugin::edit_learning_course_plan_entry,
            lattice::features::learning::plugin::change_learning_course_plan_entries,
            lattice::features::learning::plugin::undo_learning_course_plan_entry,
            lattice::features::learning::plugin::prepare_learning_ahead,
            lattice::features::learning::plugin::complete_learning_lesson,
            lattice::features::learning::plugin::delete_learning_program,
            lattice::features::learning::plugin::get_learning_memory,
            lattice::features::learning::plugin::ensure_learning_lesson_note,
            lattice::features::learning::plugin::generate_learning_card_drafts,
            lattice::features::learning::plugin::save_learning_card_draft,
            lattice::features::learning::plugin::accept_learning_card_draft,
            lattice::features::learning::plugin::discard_learning_card_draft,
            lattice::features::learning::plugin::get_learning_canvas_workspace,
            lattice::features::learning::plugin::create_learning_canvas,
            lattice::features::learning::plugin::save_learning_canvas,
            lattice::features::learning::plugin::create_learning_canvas_snapshot,
            lattice::features::learning::plugin::restore_learning_canvas_snapshot,
            lattice::features::learning::plugin::get_learning_source_workspace,
            lattice::features::learning::plugin::get_learning_source_version,
            lattice::features::learning::plugin::search_learning_sources,
            lattice::features::learning::plugin::add_learning_web_source,
            lattice::features::learning::plugin::add_learning_document_source,
            lattice::features::learning::plugin::add_learning_text_source,
            lattice::features::learning::plugin::refresh_learning_source,
            lattice::features::learning::plugin::adopt_learning_source_version,
            lattice::features::learning::plugin::update_learning_source_policy,
            lattice::features::learning::plugin::delete_learning_source,
            lattice::features::learning::plugin::reimport_learning_source,
            lattice::features::learning::plugin::create_learning_source_selector,
            lattice::features::learning::plugin::get_learning_source_selector,
            lattice::features::learning::plugin::match_learning_source_selector,
            lattice::features::learning::plugin::search_learning_sources_semantically,
            lattice::features::learning::plugin::course_index_status,
            lattice::features::learning::plugin::course_index_open,
            lattice::features::learning::plugin::course_index_close,
            lattice::features::learning::plugin::get_learning_lesson_claim_review,
            lattice::features::learning::plugin::resolve_learning_claim,
            lattice::features::learning::plugin::resolve_learning_claims,
            lattice::features::learning::plugin::remove_learning_teaching_sentences,
            lattice::features::learning::plugin::attach_learning_claim_evidence,
            lattice::features::learning::plugin::attach_learning_lesson_source,
            lattice::features::learning::plugin::settle_learning_teaching_findings,
            lattice::features::learning::plugin::resume_learning_lesson_review,
            lattice::features::learning::plugin::capture_learning_source_snapshot,
            lattice::features::learning::plugin::get_learning_checker_accuracy,
            lattice::features::learning::plugin::export_learning_checker_examples::<tauri::Wry>,
            lattice::features::learning::plugin::get_learning_source_trust,
            lattice::features::learning::plugin::set_source_trust_override,
            lattice::features::learning::plugin::clear_source_trust_override,
            lattice::features::learning::plugin::list_source_trust_overrides,
            lattice::features::learning::plugin::get_source_trust_calibration,
            lattice::features::learning::plugin::reassess_learning_source_trust,
            lattice::features::learning::plugin::reprofile_learning_claim,
            lattice::features::learning::plugin::export_provenance_eval_examples::<tauri::Wry>,
            lattice::features::learning::plugin::get_learning_recall_workspace,
            lattice::features::learning::plugin::save_learning_recall_card,
            lattice::features::learning::plugin::decide_learning_recall_duplicate,
            lattice::features::learning::plugin::review_learning_recall_card,
            lattice::features::learning::plugin::get_learning_practice_workspace,
            lattice::features::learning::plugin::get_learning_practice_profile,
            lattice::features::learning::plugin::save_learning_practice_profile,
            lattice::features::learning::plugin::get_practice_fit,
            lattice::features::learning::plugin::check_practice_fit,
            lattice::features::learning::plugin::get_learning_practice_session,
            lattice::features::learning::plugin::start_learning_practice_session,
            lattice::features::learning::plugin::save_learning_practice_artifact,
            lattice::features::learning::plugin::change_learning_practice_mode,
            lattice::features::learning::plugin::open_learning_practice_source,
            lattice::features::learning::plugin::request_learning_tutor_response,
            lattice::features::learning::plugin::reveal_learning_practice_solution,
            lattice::features::learning::plugin::submit_learning_practice_attempt,
            lattice::features::learning::plugin::accept_learning_practice_proposal,
            lattice::features::learning::plugin::reject_learning_practice_proposal,
            lattice::features::learning::plugin::get_learning_assessment_form,
            lattice::features::learning::plugin::save_learning_assessment_response,
            lattice::features::learning::plugin::interrupt_learning_assessment_form,
            lattice::features::learning::plugin::submit_learning_assessment_form,
            lattice::features::learning::plugin::accept_learning_follow_up,
            lattice::features::learning::plugin::dismiss_learning_follow_up,
            lattice::features::learning::plugin::get_learning_quiz_overview,
            lattice::features::learning::plugin::update_learning_quiz_settings,
            lattice::features::learning::plugin::prepare_learning_quiz_bank,
            lattice::features::learning::plugin::start_learning_quiz,
            lattice::features::learning::plugin::resume_learning_quiz_grading,
            lattice::features::learning::plugin::contest_learning_quiz_grade,
            lattice::features::learning::plugin::override_learning_quiz_grade,
            lattice::features::learning::plugin::report_learning_quiz_item,
            lattice::features::learning::plugin::add_learning_quiz_misses_to_recall,
            lattice::features::learning::plugin::get_learning_practical_workspace,
            lattice::features::learning::plugin::get_learning_practical_draft,
            lattice::features::learning::plugin::save_learning_practical_draft,
            lattice::features::learning::plugin::get_learning_runtime_catalog,
            lattice::features::learning::plugin::prepare_learning_runtime_preset,
            lattice::features::learning::plugin::save_learning_runtime_profile,
            lattice::features::learning::plugin::generate_learning_practical_activity,
            lattice::features::learning::plugin::start_learning_practical_run,
            lattice::features::learning::plugin::cancel_learning_practical_run,
            lattice::features::learning::plugin::start_learning_simulation,
            lattice::features::learning::plugin::send_learning_simulation_turn,
            lattice::features::learning::plugin::finish_learning_simulation,
            lattice::features::learning::plugin::list_study_decks,
            lattice::features::learning::plugin::get_study_deck,
            lattice::features::learning::plugin::generate_study_deck,
            lattice::features::learning::plugin::generate_conversation_study_deck,
            lattice::features::learning::plugin::review_study_card,
            lattice::features::learning::plugin::delete_study_deck,
            lattice::features::learning::plugin::set_study_deck_target,
            lattice::features::learning::plugin::create_interview_study_deck,
            lattice::features::learning::plugin::create_study_deck,
            lattice::features::learning::plugin::add_study_card,
            lattice::features::learning::plugin::delete_study_card,
            lattice::features::learning::plugin::set_study_card_format,
            lattice::features::learning::plugin::set_study_card_suspended,
            lattice::features::learning::plugin::reset_study_card_progress,
            lattice::features::learning::plugin::create_learning_tangent,
            lattice::features::learning::plugin::list_learning_tangents,
            lattice::interfaces::commands::tutor_chat::create_tutor_chat,
            lattice::features::learning::plugin::start_course_drill,
            lattice::features::learning::plugin::submit_code_review,
            lattice::features::learning::plugin::code_review_result,
            lattice::features::learning::plugin::regrade_code_review,
            lattice::features::learning::plugin::code_review_languages,
            lattice::features::learning::plugin::course_drills,
            lattice::features::learning::plugin::start_practice_build,
            lattice::features::learning::plugin::cancel_practice_build,
            lattice::features::learning::plugin::start_practice_session,
            lattice::features::learning::plugin::get_practice_session,
            lattice::features::learning::plugin::list_practice_sessions,
            lattice::features::learning::plugin::move_practice_stage,
            lattice::features::learning::plugin::check_coding_example,
            lattice::features::learning::plugin::remove_coding_example,
            lattice::features::learning::plugin::check_practice_piece,
            lattice::features::learning::plugin::run_coding_input,
            lattice::features::learning::plugin::ask_practice_hint,
            lattice::features::learning::plugin::send_practice_turn,
            lattice::features::learning::plugin::respond_practice_session,
            lattice::features::learning::plugin::observe_practice_draft,
            lattice::features::learning::plugin::set_practice_clock,
            lattice::features::learning::plugin::set_practice_setting,
            lattice::features::learning::plugin::reveal_practice_solution,
            lattice::features::learning::plugin::finish_practice_session,
            lattice::features::learning::plugin::practice_due,
            lattice::features::learning::plugin::deepen_learning_section,
            lattice::features::learning::plugin::critique_lesson_response,
            // Model management plugin
            lattice::features::model_management::plugin::commands::download_model,
            lattice::features::model_management::plugin::commands::check_first_run_status,
            lattice::features::model_management::plugin::commands::download_default_embedding_model,
            lattice::features::model_management::plugin::commands::list_leftover_embedding_files,
            lattice::features::model_management::plugin::commands::remove_leftover_embedding_files,
            lattice::features::model_management::plugin::commands::delete_model,
            lattice::features::model_management::plugin::commands::get_model_download_path::<tauri::Wry>,
            lattice::features::model_management::plugin::commands::list_downloaded_models,
            lattice::features::model_management::plugin::commands::is_model_already_downloaded,
            lattice::features::model_management::plugin::commands::set_active_embedding_model,
            lattice::features::model_management::plugin::commands::set_active_chat_model,
            lattice::features::model_management::plugin::commands::get_active_chat_model,
            lattice::features::model_management::plugin::commands::get_active_embedding_model,
            lattice::features::model_management::plugin::commands::get_active_models,
            lattice::features::model_management::plugin::commands::clear_active_chat_model,
            lattice::features::model_management::plugin::commands::clear_active_embedding_model,
            lattice::features::model_management::plugin::commands::set_active_utility_model,
            lattice::features::model_management::plugin::commands::clear_active_utility_model,
            lattice::features::model_management::plugin::commands::warm_up_active_chat_model,
            lattice::features::model_management::plugin::commands::warm_up_active_utility_model,
            lattice::features::model_management::plugin::commands::warm_up_learning_model,
            lattice::features::model_management::plugin::commands::unload_local_model,
            lattice::features::model_management::plugin::commands::list_loaded_models,
            lattice::features::model_management::plugin::commands::warmup_status,
            lattice::features::model_management::plugin::commands::last_learning_window_shortfall,
            // Catalog/discovery commands
            lattice::features::model_management::commands::detect_system_capabilities,
            lattice::features::model_management::commands::recommend_chat_models,
            lattice::features::model_management::commands::read_model_fits,
            lattice::features::model_management::commands::get_compatible_models,
            lattice::features::model_management::commands::get_all_recommended_models,
            lattice::features::model_management::commands::search_model_catalog,
            lattice::features::model_management::commands::get_model_variants,
            lattice::features::model_management::commands::refresh_model_catalog,
            lattice::features::model_management::commands::clear_model_catalog_cache,
            lattice::features::model_management::commands::get_model_catalog_stats,
            // Search plugin
            lattice::features::search::commands::search_documents,
            lattice::features::search::commands::search_fast,
            lattice::features::search::commands::semantic_search,
            lattice::features::search::commands::hybrid_search,
            lattice::features::search::commands::find_similar,
            lattice::features::search::commands::find_similar_documents,
            lattice::features::search::commands::search_with_recency,
            lattice::features::search::commands::batch_search,
            lattice::features::search::plugin::reranker_status,
            lattice::features::search::plugin::download_reranker,
            lattice::features::search::plugin::remove_reranker,
            lattice::features::function_calling::plugin::list_available_functions,
            lattice::features::function_calling::plugin::execute_function,
            lattice::features::function_calling::plugin::get_function_stats,
            lattice::features::qa::plugin::check_llm_health,
            lattice::features::conversation::plugin::chat_with_conversation,
            lattice::features::conversation::commands::images::attach_message_images,
            lattice::features::conversation::commands::images::release_message_images,
            lattice::features::conversation::commands::images::restage_message_image,
            lattice::features::conversation::plugin::generate_chat_starters,
            lattice::features::conversation::plugin::regenerate_response,
            lattice::features::conversation::plugin::truncate_conversation_after,
            lattice::features::conversation::plugin::fork_conversation,
            lattice::features::conversation::plugin::create_conversation_tangent,
            lattice::features::conversation::plugin::list_conversation_tangents,
            lattice::features::conversation::plugin::create_code_tangent,
            lattice::features::conversation::plugin::list_code_tangents,
            lattice::features::conversation::plugin::list_code_tangent_summaries,
            lattice::features::conversation::plugin::promote_conversation_tangent,
            lattice::features::conversation::plugin::continue_in_new_conversation,
            lattice::features::conversation::plugin::compact_conversation,
            lattice::features::conversation::plugin::cancel_conversation_compaction,
            lattice::features::conversation::plugin::get_conversation_memory,
            lattice::features::conversation::plugin::manage_knowledge,
            lattice::features::settings::plugin::get_system_theme::<tauri::Wry>,
            lattice::features::settings::plugin::set_cloud_api_key,
            // Additional public IPC contracts (use the same signatures as runtime).
            lattice::features::file::commands::open_file,
            lattice::features::file::commands::open_file_by_id,
            lattice::features::file::commands::read_file_content,
            lattice::features::file::commands::read_file_bytes,
            lattice::features::file::commands::show_in_folder,
            lattice::interfaces::commands::document_list::get_document,
            lattice::features::compare::plugin::compare_documents,
            lattice::features::references::plugin::create_passage_reference,
            lattice::features::references::plugin::list_passage_references,
            lattice::features::references::plugin::update_passage_reference,
            lattice::features::references::plugin::delete_passage_reference,
            // File plugin
            lattice::interfaces::commands::indexing::index_file,
            lattice::interfaces::commands::indexing::index_directory,
            lattice::features::file::commands::get_file_metadata,
            lattice::interfaces::commands::indexing::remove_indexed_file,
            lattice::features::file::plugin::commands::list_indexed_files,
            lattice::features::file::plugin::commands::list_all_documents,
            lattice::interfaces::commands::indexing::get_indexing_status,
            lattice::interfaces::commands::indexing::get_indexing_stats,
            lattice::interfaces::commands::indexing::get_index_progress,
            lattice::interfaces::commands::indexing::cancel_indexing,
            lattice::interfaces::commands::indexing::pause_indexing,
            lattice::interfaces::commands::indexing::resume_indexing,
            lattice::interfaces::commands::indexing::clear_indexing_failure,
            lattice::interfaces::commands::indexing::reindex_file,
            lattice::interfaces::commands::indexing::delete_document,
            lattice::interfaces::commands::indexing::rename_document,
            lattice::features::file::plugin::commands::get_file_path_by_id,
            lattice::features::file::plugin::commands::get_indexed_folders,
            lattice::features::file::plugin::commands::get_indexing_activities,
            lattice::features::file::plugin::commands::get_recent_documents,
            // Credentials Plugin (7 commands)
            // Health Plugin (5 commands)
            lattice::features::health::plugin::commands::health_check,
            lattice::features::health::plugin::commands::get_system_stats,
            lattice::features::health::plugin::commands::get_version,
            lattice::features::health::plugin::commands::initialize_database,
            lattice::features::health::plugin::commands::get_backend_logs,
            // Tags Plugin (5 commands)
            lattice::features::tags::plugin::get_all_tags_with_counts,
            lattice::features::tags::plugin::get_document_tags,
            lattice::features::tags::plugin::apply_tags,
            lattice::features::tags::plugin::remove_tag_from_document,
            lattice::features::tags::plugin::generate_tags_for_document,
            // Favorites Plugin (4 commands)
            lattice::features::favorites::plugin::add_favorite,
            lattice::features::favorites::plugin::remove_favorite,
            lattice::features::favorites::plugin::get_favorites,
            lattice::features::favorites::plugin::is_favorite,
            // Cache Plugin (5 commands)
            lattice::features::cache::commands::clear_cache,
            lattice::features::cache::commands::get_cache_stats,
            lattice::features::cache::commands::get_cache_metrics,
            lattice::features::cache::commands::clear_search_cache,
            // Embeddings Plugin (4 commands)
            lattice::features::embedding::plugin::generate_embedding,
            lattice::features::embedding::plugin::generate_embeddings_batch,
            lattice::features::embedding::plugin::get_embedding_model_info,
            // HuggingFace Plugin (4 commands)
            lattice::features::huggingface::plugin::set_huggingface_token,
            lattice::features::huggingface::plugin::get_huggingface_token_status,
            lattice::features::huggingface::plugin::delete_huggingface_token,
            // Extraction Plugin (4 commands)
            lattice::features::extraction::plugin::parse_wikilinks,
            lattice::features::extraction::plugin::extract_document_title,
            lattice::features::extraction::plugin::resolve_wikilink,
            lattice::features::extraction::plugin::extract_and_resolve_links,
            // Conversation plugin
            lattice::features::conversation::plugin::create_conversation,
            lattice::features::conversation::plugin::set_conversation_model_choice,
            lattice::features::conversation::plugin::get_conversation,
            lattice::features::conversation::plugin::list_conversations,
            lattice::features::conversation::plugin::delete_conversation,
            lattice::features::conversation::plugin::get_conversation_messages,
            lattice::features::conversation::plugin::rename_conversation,
            // Chat commands accept a Tauri Window for streaming and are not
            // representable by tauri-specta's standalone collector.
            lattice::features::conversation::plugin::create_conversation_space,
            lattice::features::conversation::plugin::list_conversation_spaces,
            lattice::features::conversation::plugin::create_journal,
            lattice::features::conversation::plugin::list_journals,
            lattice::features::conversation::plugin::update_journal,
            lattice::features::conversation::plugin::archive_journal,
            lattice::features::conversation::plugin::delete_journal,
            lattice::features::conversation::plugin::list_conversation_space_members,
            lattice::features::conversation::plugin::upsert_conversation_space_member,
            lattice::features::conversation::plugin::remove_conversation_space_member,
            lattice::features::conversation::plugin::update_conversation_space,
            lattice::features::conversation::plugin::archive_conversation_space,
            lattice::features::conversation::plugin::move_conversation_to_space,
            lattice::features::conversation::plugin::add_conversation_to_journal,
            lattice::features::conversation::plugin::remove_conversation_from_journal,
            lattice::features::conversation::plugin::list_space_documents,
            lattice::features::conversation::plugin::list_conversation_linked_documents,
            lattice::features::conversation::plugin::remove_conversation_linked_document,
            lattice::features::conversation::plugin::add_conversation_web_source,
            lattice::features::conversation::plugin::list_conversation_web_sources,
            lattice::features::conversation::plugin::remove_conversation_web_source,
            lattice::features::conversation::plugin::list_document_space_memberships,
            lattice::features::conversation::plugin::add_documents_to_library,
            lattice::features::conversation::plugin::set_document_space_membership,
            lattice::features::conversation::plugin::set_documents_space_membership,
            lattice::features::conversation::plugin::set_conversation_saved,
            lattice::features::conversation::plugin::set_conversation_bookmarked,
            lattice::features::conversation::plugin::set_conversation_pinned,
            lattice::features::conversation::plugin::set_conversation_archived,
            lattice::features::conversation::plugin::bookmark_conversation_message,
            lattice::features::conversation::plugin::unbookmark_conversation_message,
            lattice::features::conversation::plugin::delete_conversation_message,
            lattice::features::conversation::plugin::list_message_bookmarks,
            lattice::features::conversation::plugin::list_conversations_explorer,
            lattice::features::conversation::plugin::list_journal_conversations,
            lattice::features::conversation::plugin::set_journal_entry_pinned,
            lattice::features::conversation::plugin::list_journal_entry_pins,
            lattice::features::conversation::plugin::synthesize_journal_entries,
            lattice::features::conversation::plugin::list_journal_syntheses,
            lattice::features::conversation::plugin::get_journal_synthesis_result,
            lattice::features::conversation::plugin::mark_journal_synthesis_applied,
            lattice::features::conversation::plugin::dismiss_journal_synthesis,
            lattice::features::conversation::plugin::retry_journal_synthesis,
            // Batch plugin
            lattice::features::batch::plugin::batch_import_files,
            lattice::features::batch::plugin::batch_import_urls,
            lattice::features::batch::plugin::get_batch_status,
            lattice::features::batch::plugin::cancel_batch,
            lattice::features::batch::plugin::get_batch_history,
            lattice::features::batch::plugin::delete_batch_job,
            lattice::features::batch::plugin::retry_failed_items,
            lattice::features::jobs::plugin::list_jobs,
            lattice::features::edits::plugin::open_content_edit,
            lattice::features::edits::plugin::preview_content_edit,
            lattice::features::edits::plugin::apply_content_edit,
            lattice::features::edits::plugin::revert_content_edit,
            lattice::features::edits::plugin::get_content_edit_history,
            lattice::features::edits::plugin::list_content_edits,
            lattice::features::activity::plugin::activity_snapshot,
            // Backup Plugin (7 commands)
            lattice::features::backup::plugin::plugin_create_backup,
            lattice::features::backup::plugin::plugin_restore_backup,
            lattice::features::backup::plugin::plugin_list_backups,
            lattice::features::backup::plugin::plugin_export_markdown,
            lattice::features::backup::plugin::plugin_export_json,
            lattice::features::backup::plugin::plugin_get_archive_status,
            lattice::features::backup::plugin::plugin_begin_archive_setup,
            lattice::features::backup::plugin::plugin_confirm_archive_setup,
            lattice::features::backup::plugin::plugin_choose_archive_destination::<tauri::Wry>,
            lattice::features::backup::plugin::plugin_set_archive_keep_count,
            lattice::features::backup::plugin::plugin_set_archive_passphrase,
            lattice::features::backup::plugin::plugin_rotate_recovery_code,
            lattice::features::backup::plugin::plugin_disable_archive,
            lattice::features::backup::plugin::plugin_create_archive_now,
            lattice::features::backup::plugin::plugin_restore_archive::<tauri::Wry>,
            // Daily notes plugin
            lattice::features::daily_notes::plugin::list_workspace_notes,
            lattice::features::daily_notes::plugin::create_workspace_note,
            lattice::features::daily_notes::plugin::update_workspace_note,
            lattice::features::daily_notes::plugin::capture_reference,
            lattice::features::daily_notes::plugin::delete_workspace_note,
            lattice::features::daily_notes::plugin::get_today_note,
            lattice::features::daily_notes::plugin::quick_capture,
            lattice::features::daily_notes::plugin::get_daily_notes_range,
            lattice::features::daily_notes::plugin::get_previous_daily_note,
            lattice::features::daily_notes::plugin::get_next_daily_note,
            lattice::features::daily_notes::plugin::update_daily_note_content,
            // Download lifecycle plugin
            lattice::features::download::plugin::start_model_download,
            lattice::features::download::plugin::pause_download,
            lattice::features::download::plugin::resume_download,
            lattice::features::download::plugin::cancel_download,
            lattice::features::download::plugin::retry_download,
            lattice::features::download::plugin::remove_download,
            lattice::features::download::plugin::clear_completed_downloads,
            lattice::features::download::plugin::get_download_status,
            lattice::features::download::plugin::list_downloads,
            lattice::features::download::plugin::start_vision_projector_download,
            // Mentions plugin
            lattice::features::mentions::plugin::extract_mentions,
            lattice::features::mentions::plugin::search_mentions,
            lattice::features::mentions::plugin::get_mentions_for_document,
            lattice::features::mentions::plugin::get_backlinks_for_mention,
            lattice::features::mentions::plugin::get_mentions_by_type,
            lattice::features::mentions::plugin::create_mention,
            lattice::features::mentions::plugin::delete_mention,
            // Settings plugin
            lattice::interfaces::commands::cloud_models::list_cloud_models,
            lattice::interfaces::commands::cloud_models::get_model_limits,
            lattice::features::settings::plugin::test_ollama_connection,
            lattice::features::settings::plugin::save_remote_auth_header_value,
            lattice::features::settings::plugin::get_remote_auth_header_status,
            lattice::interfaces::commands::model_setup::test_llama_cpp_connection,
            lattice::features::settings::plugin::test_custom_tool,
            lattice::features::settings::plugin::get_settings,
            lattice::features::settings::plugin::get_settings_category,
            lattice::features::settings::plugin::update_settings,
            lattice::features::settings::plugin::reset_settings,
            lattice::features::settings::plugin::export_settings,
            lattice::features::settings::plugin::import_settings,
            lattice::features::settings::plugin::save_text_file::<tauri::Wry>,
            lattice::features::settings::plugin::open_text_file::<tauri::Wry>,
            lattice::features::settings::plugin::validate_folder_path,
            lattice::features::settings::plugin::add_watch_folder,
            lattice::features::settings::plugin::remove_watch_folder,
            // Web and vault plugins
            lattice::features::web::plugin::ingest_web_url,
            lattice::features::web::plugin::fetch_url_preview,
            lattice::features::web::plugin::extract_article,
            lattice::features::web::plugin::read_web_page,
            lattice::features::web::plugin::get_web_page_snapshot,
            lattice::features::web::plugin::capture_web_page_snapshot,
            lattice::features::web::plugin::list_web_page_snapshots,
            lattice::features::web::plugin::get_sources_status,
            lattice::features::web::plugin::save_source_key,
            lattice::features::web::plugin::remove_source_key,
            lattice::features::web::plugin::saved_web_article,
            lattice::features::web::plugin::check_sourcing_address,
            lattice::features::vault::plugin::rescan_vault,
            lattice::features::vault::plugin::list_vault_conflicts,
            lattice::features::vault::plugin::dismiss_vault_conflicts,
            // Updates Plugin (2 commands)
            lattice::features::updates::plugin::check_for_updates,
            lattice::features::updates::plugin::get_version_info,
            // Corpus plugin (6 commands)
            lattice::features::corpus::plugin::corpus_list_sources,
            lattice::features::corpus::plugin::corpus_list_entries,
            lattice::features::corpus::plugin::corpus_read_entry,
            lattice::features::corpus::plugin::corpus_read_entry_bytes,
            lattice::features::corpus::plugin::corpus_search_source,
            lattice::features::corpus::plugin::corpus_reveal_entry,
            // Corpus-shape plugin
            lattice::features::file::plugin::commands::get_corpus_shape,
            lattice::features::file::plugin::commands::list_conversations_citing_document,
            lattice::features::file::custom_collections::commands::list_custom_collections,
            lattice::features::file::custom_collections::commands::create_custom_collection,
            lattice::features::file::custom_collections::commands::rename_custom_collection,
            lattice::features::file::custom_collections::commands::move_custom_collection,
            lattice::features::file::custom_collections::commands::delete_custom_collection,
            lattice::features::file::custom_collections::commands::add_documents_to_custom_collection,
            lattice::features::file::custom_collections::commands::remove_documents_from_custom_collection,
            lattice::features::corpus_shape::commands::cluster_vault_run::<tauri::Wry>,
            lattice::features::corpus_shape::commands::list_clusters,
            // Transcription plugin (2 commands)
            lattice::features::transcription::plugin::transcribe_file,
            lattice::features::transcription::plugin::transcribe_speech,
            lattice::features::transcription::plugin::get_transcription_status,
            lattice::features::speech::plugin::get_speech_status,
            lattice::features::speech::plugin::synthesize_speech,
        ])
        .constant("FILE_TYPES", lattice_core::domain::value_objects::FileFormat::all().to_vec())
        .constant("COURSE_DEPTHS", lattice_learning::planning::course_depth::course_depth_sizes())
        .constant("COURSE_TURN_EFFECTS", lattice_learning::tutor::course_turn_effects())
        .typ::<lattice::features::conversation::chat::ChatResponse>()
        .typ::<lattice::features::conversation::chat::ChatStreamEventDto>()
        .typ::<lattice::features::conversation::chat::RetrievalTraceDto>()
        // Event payloads of the frozen web snapshot feature.
        .typ::<lattice::features::web::snapshots::WebPageSnapshotChangedEvent>()
        .typ::<lattice::features::web::snapshots::WebPageSnapshotLinkEvent>()
        // The payload of `git-review://changed`: an event, so no command returns it.
        .typ::<lattice_core::application::contracts::git_review::ReviewChangedDto>()
        // Review lens DTOs for lens configuration and saved-lens management.
        .typ::<lattice_core::application::contracts::git_review::ReviewLensDto>()
        .typ::<lattice_core::application::contracts::git_review::SavedReviewLensDto>()
        .typ::<lattice_core::application::contracts::git_review::SaveReviewLensInputDto>()
        // The payload of `indexing://progress`: an event, so no command returns it.
        .typ::<lattice::features::indexing::engine::progress::IndexProgress>()
        // Persisted in `metadata.turn` rather than returned by a command, so it
        // reaches no signature on its own and has to be named here.
        .typ::<lattice::features::conversation::chat::TurnRecordDto>()
        .typ::<lattice::features::conversation::chat::ToolPreferences>()
        // What the constant `COURSE_TURN_EFFECTS` lists: no command signature reaches it.
        .typ::<lattice_learning::tutor::CourseTurnEffect>()
        // What `PracticeSessionDto.work` and `PracticeDebriefDto.work` hold for the program kind: the session's
        // wire carries them as JSON, so no command signature reaches them.
        .typ::<lattice_learning::practice::kinds::program::dto::ProgramWorkDto>()
        .typ::<lattice_learning::practice::kinds::program::dto::ProgramRunDto>()
        .typ::<lattice_learning::practice::kinds::program::dto::ProgramHintMarkDto>()
        .typ::<lattice_learning::practice::kinds::program::dto::ProgramDebriefWorkDto>();

    let bindings = builder
        .export_str(
            Typescript::default()
                .header(
                    "// Auto-generated TypeScript bindings for Lattice plugins\n\
                     // DO NOT EDIT - generated by crates/lattice-desktop/src/bin/export_bindings/main.rs\n\
                     // To regenerate: cargo run --features bindings-export --bin export_bindings\n\
                     // @ts-nocheck\n\
                     // tauri-specta currently emits runtime helpers unused by this app; declarations\n\
                     // exported from this file remain type-checked at their use sites.",
                )
                .bigint(BigIntExportBehavior::Number),
        )
        .map_err(|error| format!("Error generating bindings: {error}"))?;
    let bindings = normalize_generated_bindings(&bindings)?;

    let capabilities_path = workspace_root
        .join("crates")
        .join("lattice-desktop")
        .join("capabilities")
        .join("main.json");
    let capabilities = std::fs::read_to_string(&capabilities_path)
        .map_err(|error| format!("cannot read {}: {error}", capabilities_path.display()))?;
    let owners = routes::command_owners(&capabilities)?;
    let (bindings, command_routes) = routes::qualify_commands(&bindings, &owners)?;
    let bindings = format!("{bindings}\n{}", contracts::render_contracts(&bindings)?);

    Ok(vec![
        (
            workspace_root.join("src").join("lib").join("bindings.ts"),
            bindings,
        ),
        (
            workspace_root
                .join("src")
                .join("shared")
                .join("ipc")
                .join("routes.generated.ts"),
            routes::render_routes(&command_routes),
        ),
    ])
}

fn run(check_only: bool) -> Result<(), String> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let workspace_root = manifest_dir.ancestors().nth(2).ok_or_else(|| {
        format!(
            "unable to determine workspace root from {}",
            manifest_dir.display()
        )
    })?;
    let outputs = render(workspace_root)?;

    if !check_only {
        for (path, contents) in &outputs {
            std::fs::write(path, contents)
                .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
            println!("Generated {}", path.display());
        }
        return Ok(());
    }

    let mut stale = false;
    for (path, generated) in &outputs {
        let committed = std::fs::read_to_string(path)
            .map_err(|error| format!("cannot read committed {}: {error}", path.display()))?;
        if let Some((line, generated, committed)) = first_difference(generated, &committed) {
            stale = true;
            eprintln!(
                "{} is stale. First difference at line {line}:\n  generated: {generated}\n  committed: {committed}",
                path.display()
            );
        }
    }
    if stale {
        return Err(
            "TypeScript bindings are stale. Run `cargo run --features bindings-export --bin export_bindings`."
                .to_string(),
        );
    }
    println!("TypeScript bindings are up to date.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::first_difference;

    /// The Windows CI failure: same bindings, checked out with CRLF endings.
    #[test]
    fn a_crlf_checkout_of_the_same_bindings_is_not_stale() {
        let generated = "export type A = string\nexport type B = number\n";
        let committed = "export type A = string\r\nexport type B = number\r\n";
        assert_eq!(first_difference(generated, committed), None);
    }

    #[test]
    fn a_real_difference_is_reported_with_its_line() {
        let generated = "export type A = string\nexport type B = number\n";
        let committed = "export type A = string\nexport type B = boolean\n";
        assert_eq!(
            first_difference(generated, committed),
            Some((
                2,
                "export type B = number".to_string(),
                "export type B = boolean".to_string()
            ))
        );
    }

    /// A command added in Rust but not yet regenerated shows up as extra lines.
    #[test]
    fn bindings_that_only_differ_in_length_are_stale() {
        let generated = "export type A = string\nexport type B = number\n";
        let committed = "export type A = string\n";
        assert_eq!(
            first_difference(generated, committed),
            Some((2, "export type B = number".to_string(), String::new()))
        );
    }

    #[test]
    fn constants_come_out_in_name_order_whatever_order_they_were_written_in() -> Result<(), String>
    {
        let written = "/** user-defined constants **/\n\nexport const ZEBRA = 3 as const;\nexport const ALPHA = 1 as const;\n\n/** user-defined types **/\n";
        assert_eq!(
            super::constants_in_name_order(written)?,
            "/** user-defined constants **/\n\nexport const ALPHA = 1 as const;\nexport const ZEBRA = 3 as const;\n\n/** user-defined types **/\n"
        );
        Ok(())
    }

    /// tauri-specta writes its constants in an order of its own each run; the
    /// bindings list them by name, so two runs write the same file.
    #[test]
    fn generated_constants_are_listed_by_name() -> Result<(), String> {
        let bindings = tauri_specta::Builder::<tauri::Wry>::new()
            .constant("ZEBRA", 3)
            .constant("ALPHA", 1)
            .constant("MIDDLE", 2)
            .export_str(super::Typescript::default().bigint(super::BigIntExportBehavior::Number))
            .map_err(|error| format!("Error generating bindings: {error}"))?;
        let normalized = super::normalize_generated_bindings(&bindings)?;
        let at = |name: &str| {
            normalized
                .find(&format!("export const {name} = "))
                .ok_or_else(|| format!("{name} is not exported: {normalized}"))
        };
        assert!(at("ALPHA")? < at("MIDDLE")? && at("MIDDLE")? < at("ZEBRA")?);
        Ok(())
    }

    #[test]
    fn read_file_bytes_command_is_generated_and_qualified_as_array_buffer() -> Result<(), String> {
        let builder =
            tauri_specta::Builder::<tauri::Wry>::new().commands(tauri_specta::collect_commands![
                lattice::features::file::commands::read_file_content,
                lattice::features::file::commands::read_file_bytes,
                lattice::features::file::commands::show_in_folder,
            ]);
        let bindings = builder
            .export_str(super::Typescript::default().bigint(super::BigIntExportBehavior::Number))
            .map_err(|error| format!("Error generating bindings: {error}"))?;
        let normalized = super::normalize_generated_bindings(&bindings)?;
        let capabilities = r#"{
            "permissions": [
                "file:allow-read-file-content",
                "file:allow-read-file-bytes",
                "file:allow-show-in-folder"
            ]
        }"#;
        let owners = super::routes::command_owners(capabilities)?;
        let (qualified, routes) = super::routes::qualify_commands(&normalized, &owners)?;
        let contracts = super::contracts::render_contracts(&qualified)?;

        assert_eq!(
            routes.get("read_file_bytes").map(String::as_str),
            Some("file")
        );
        assert!(qualified.contains(
            "async readFileBytes(path: string) : Promise<Result<ArrayBuffer, ApiError>>"
        ));
        assert!(qualified.contains("TAURI_INVOKE(\"plugin:file|read_file_bytes\", { path })"));
        assert!(contracts.contains("\tread_file_bytes: { path: string };\n"));
        assert!(contracts.contains("\tread_file_bytes: ArrayBuffer;\n"));
        Ok(())
    }
}
