//! Tests for request limits, priorities, token estimates, thinking policy and logprobs.

#![cfg(test)]

use super::*;
use crate::application::services::model_contract::legacy;

#[tokio::test(start_paused = true)]
async fn interactive_completions_can_opt_out_without_changing_default_limits() {
    let request = legacy::completion(legacy::Completion {
        time_budget: Some(Duration::from_secs(1)),
        ..Default::default()
    });
    assert!(request
        .within_time_budget(tokio::time::sleep(Duration::from_secs(2)))
        .await
        .is_err());
    let mut request = request;
    request.no_time_limit = true;
    request
        .within_time_budget(tokio::time::sleep(Duration::from_secs(3600)))
        .await
        .unwrap();
    assert_eq!(
        legacy::completion(legacy::Completion::default()).wall_clock_budget(),
        Some(DEFAULT_COMPLETION_TIME_BUDGET)
    );
}

#[test]
fn interactive_work_outranks_verification_maintenance_and_background() {
    use InferencePriority::*;
    assert!(Interactive > Verification);
    assert!(Verification > Maintenance);
    assert!(Maintenance > Background);
    assert_eq!(
        legacy::completion(legacy::Completion::default()).priority,
        Background
    );
}

#[test]
fn token_estimates_round_up_and_character_budgets_err_short() {
    assert_eq!(tokens_for_chars(0, 4.0), 0);
    assert_eq!(tokens_for_chars(1, 4.0), 1);
    assert_eq!(tokens_for_chars(9, 3.0), 3);
    assert_eq!(
        tokens_for_chars(10, 0.0),
        3,
        "a broken ratio falls back to the default"
    );
    assert_eq!(estimate_tokens("héllo wörld!"), 3, "characters, not bytes");
    assert_eq!(chars_within_tokens(1_000, 4.0), 3_000);
    assert_eq!(chars_within_tokens(1_000, 3.0), 2_250);
}

#[test]
fn a_pinned_policy_overrides_the_request_and_interleaved_tools_is_explicit_opt_in() {
    let tool = ToolDefinition {
        name: "search".into(),
        description: "Search".into(),
        parameters: serde_json::json!({"type":"object"}),
    };
    let plain = legacy::completion(legacy::Completion::default());
    let thinking = legacy::completion(legacy::Completion {
        thinking: ThinkingMode::On,
        ..Default::default()
    });
    let mut tool_round = thinking.clone();
    *legacy::says(&mut tool_round).tools = vec![tool];
    let per_request = ThinkingPolicy::PerRequest;
    assert_eq!(per_request.mode_for(&plain), ThinkingMode::Off);
    assert_eq!(per_request.mode_for(&thinking), ThinkingMode::On);
    // Safe default: PerRequest holds tool rounds off per track-a.md.
    assert_eq!(per_request.mode_for(&tool_round), ThinkingMode::Off);
    assert_eq!(
        ThinkingMode::for_answer(true, &tool_round),
        ThinkingMode::Off
    );
    assert_eq!(ThinkingMode::for_answer(true, &thinking), ThinkingMode::On);
    assert_eq!(
        ThinkingMode::for_round(true, false, &tool_round),
        ThinkingMode::Off
    );
    assert_eq!(
        ThinkingMode::for_round(true, true, &tool_round),
        ThinkingMode::On
    );

    // Explicit opt-in enables interleaved thinking on tool rounds for non-Qwen-3.5 models.
    let interleaved = ThinkingPolicy::InterleavedTools;
    assert_eq!(interleaved.mode_for(&tool_round), ThinkingMode::On);
    assert_eq!(
        interleaved.mode_for_model("Qwen3.8-27B-Q4_K_M.gguf", &tool_round),
        ThinkingMode::On
    );
    assert_eq!(
        interleaved.mode_for_model("Glimmer-1.5-30B", &tool_round),
        ThinkingMode::On
    );
    // All Qwen 3.5 sizes are guarded across every provider.
    for qwen35 in [
        "Qwen3.5-9B-Q4_K_M.gguf",
        "qwen3.5:27b",
        "Qwen3.5-35B-A3B-Q4_K_M.gguf",
        "qwen3_5-14b",
        "qwen-3.5-4b",
    ] {
        assert!(is_qwen35_model(qwen35), "{qwen35}");
        assert_eq!(
            interleaved.mode_for_model(qwen35, &tool_round),
            ThinkingMode::Off,
            "{qwen35} must hold tool rounds off"
        );
    }

    assert_eq!(ThinkingPolicy::AlwaysOn.mode_for(&plain), ThinkingMode::On);
    assert_eq!(
        ThinkingPolicy::AlwaysOn.mode_for(&tool_round),
        ThinkingMode::On
    );
    assert_eq!(
        ThinkingPolicy::AlwaysOff.mode_for(&thinking),
        ThinkingMode::Off
    );
    assert_eq!(
        ThinkingPolicy::PerRequest.or(ThinkingPolicy::AlwaysOn),
        ThinkingPolicy::AlwaysOn
    );
    assert_eq!(
        ThinkingPolicy::AlwaysOff.or(ThinkingPolicy::AlwaysOn),
        ThinkingPolicy::AlwaysOff,
        "the user's pin beats the model's"
    );

    // Interleaved tool rounds receive a bounded thinking budget while final
    // answer rounds stay uncapped and Qwen 3.5 stays off.
    assert_eq!(
        interleaved.reasoning_budget_for_model("Qwen3.8-27B-Q4_K_M.gguf", &tool_round),
        Some(INTERLEAVED_TOOL_ROUND_REASONING_BUDGET_TOKENS)
    );
    assert_eq!(
        interleaved.reasoning_budget_for_model("Qwen3.8-27B-Q4_K_M.gguf", &thinking),
        None
    );
    assert_eq!(
        interleaved.reasoning_budget_for_model("Qwen3.5-27B-Q4_K_M.gguf", &tool_round),
        None
    );
    assert_eq!(
        per_request.reasoning_budget_for_model("Qwen3.8-27B-Q4_K_M.gguf", &thinking),
        None
    );
    let mut explicit = tool_round.clone();
    explicit.reasoning_budget_tokens = std::num::NonZeroU32::new(1536);
    assert_eq!(
        interleaved.reasoning_budget_for_model("Qwen3.8-27B-Q4_K_M.gguf", &explicit),
        Some(1536)
    );
    assert_eq!(
        per_request.reasoning_budget_for_model("Qwen3.8-27B-Q4_K_M.gguf", &explicit),
        None
    );
    // AlwaysOn never gets the default cap, even while tools are offered: most of
    // its answers are written in those rounds. An explicit budget still applies.
    let always_on = ThinkingPolicy::AlwaysOn;
    for request in [&tool_round, &thinking] {
        assert_eq!(
            always_on.reasoning_budget_for_model("Qwen3.8-27B-Q4_K_M.gguf", request),
            None
        );
    }
    assert_eq!(
        always_on.reasoning_budget_for_model("Qwen3.8-27B-Q4_K_M.gguf", &explicit),
        Some(1536)
    );
}

#[test]
fn first_token_alternatives_are_read_from_the_openai_logprobs_shape() {
    let logprobs = serde_json::json!({"content":[
        {"token":"supported","logprob":-0.1,"top_logprobs":[
            {"token":"uns","logprob":-2.5},
            {"token":"supported","logprob":-0.1}
        ]},
        {"token":"!","logprob":-3.0}
    ]});
    let alternatives = first_token_logprobs(&logprobs).expect("first token present");
    assert_eq!(alternatives[0], ("supported".to_string(), -0.1));
    assert_eq!(alternatives[1], ("uns".to_string(), -2.5));

    // No alternatives offered: the chosen token alone still counts.
    let bare = serde_json::json!({"content":[{"token":"contr","logprob":-0.3}]});
    assert_eq!(
        first_token_logprobs(&bare),
        Some(vec![("contr".to_string(), -0.3)])
    );
    assert_eq!(
        first_token_logprobs(&serde_json::json!({"content":[]})),
        None
    );
    assert_eq!(first_token_logprobs(&serde_json::Value::Null), None);
}

fn picture_message(role: &str) -> CompletionInput {
    CompletionInput::Multimodal {
        role: role.into(),
        parts: vec![
            ContentPart::Image(ImagePart {
                mime: "image/png".into(),
                data_base64: "iVBORw0KGgo=".into(),
                width: 640,
                height: 480,
                tokens: 402,
                alt: "plot.png".into(),
            }),
            ContentPart::Text {
                text: "Read the axis".into(),
            },
        ],
    }
}

#[test]
fn a_multimodal_message_round_trips_with_tagged_parts() {
    let json = serde_json::to_value(picture_message("user")).unwrap();
    assert_eq!(json["type"], "multimodal");
    assert_eq!(json["parts"][0]["type"], "image");
    assert_eq!(json["parts"][0]["tokens"], 402);
    assert_eq!(
        json["parts"][1],
        serde_json::json!({"type":"text","text":"Read the axis"})
    );
    let back: CompletionInput = serde_json::from_value(json).unwrap();
    assert_eq!(back.image_tokens(), 402);
}

#[test]
fn pictures_count_by_declared_tokens_and_fall_back_to_captions() {
    let request = legacy::completion(legacy::Completion {
        input: vec![
            CompletionInput::Message {
                role: "system".into(),
                content: "Be brief".into(),
            },
            picture_message("user"),
        ],
        ..Default::default()
    });
    assert!(request.has_images());
    assert_eq!((request.image_tokens(), request.image_count()), (402, 1));
    assert_eq!(request.user_text(), "Read the axis");
    assert!(!request.input()[0].is_user() && request.input()[1].is_user());
    assert!(matches!(
        request.input()[1].without_images(),
        CompletionInput::Message { content, .. } if content == "Read the axis\n[Picture: plot.png (640×480)]"
    ));
    assert!(matches!(
        request.input()[0].without_images(),
        CompletionInput::Message { content, .. } if content == "Be brief"
    ));
}

#[test]
fn a_model_sees_nothing_unless_declared() {
    struct Plain;
    #[async_trait]
    impl crate::application::ports::CompletionPort for Plain {
        async fn complete(&self, _: &CompletionRequest) -> Result<CompletionResponse> {
            Ok(CompletionResponse::default())
        }

        async fn is_ready(&self) -> Result<bool> {
            Ok(true)
        }
    }

    impl crate::application::ports::ModelCapabilities for Plain {
        fn model_name(&self) -> &str {
            "plain"
        }

        fn max_context_tokens(&self) -> usize {
            1
        }

        fn enforces(
            &self,
            _schema: &crate::application::services::model_contract::shape::Schema,
        ) -> bool {
            false
        }
    }

    impl crate::application::ports::TokenCounting for Plain {}

    impl crate::application::ports::BackendTelemetry for Plain {}

    impl crate::application::ports::PromptCacheControl for Plain {}
    let port: &dyn LLMPort = &Plain;
    let caps: &dyn ModelCapabilities = port;
    let tok: &dyn TokenCounting = port;
    let tel: &dyn BackendTelemetry = port;
    let cache: &dyn PromptCacheControl = port;
    let comp: &dyn CompletionPort = port;
    assert_eq!(caps.vision(), None);
    assert_eq!(tok.count_tokens("abcd"), 1);
    assert!(tel.is_alive());
    assert!(tel.pace().is_none());
    assert!(tel.requests().is_none());
    assert!(cache.hold_cache("k").is_none());
    assert!(!cache.keeps_read_prompts());
    let _ = comp;
}

#[test]
fn cache_hold_releases_typed_cache_lease_on_drop() {
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };

    struct FlagLease(Arc<AtomicBool>);
    impl CacheLease for FlagLease {}
    impl Drop for FlagLease {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    let released = Arc::new(AtomicBool::new(false));
    let hold = CacheHold::new(FlagLease(Arc::clone(&released)));
    assert!(!released.load(Ordering::SeqCst));
    drop(hold);
    assert!(released.load(Ordering::SeqCst));
}

#[test]
fn a_finish_reason_names_how_the_reply_ended() {
    use super::Finish;
    for reason in [
        "",
        "stop",
        "end_turn",
        "completed",
        "STOP",
        "tool_calls",
        "eos",
    ] {
        assert_eq!(Finish::of(reason), Finish::Complete, "{reason:?}");
    }
    assert_eq!(Finish::of("refusal"), Finish::Declined);
    assert_eq!(Finish::of("content_filter"), Finish::Filtered);
    for reason in ["length", "MAX_TOKENS", "max_output_tokens", "incomplete"] {
        assert_eq!(Finish::of(reason), Finish::CutOff, "{reason}");
    }
}
