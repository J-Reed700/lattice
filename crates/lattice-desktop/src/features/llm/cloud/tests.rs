use super::protocol::{cloud_provider, protocols};
use super::*;
use lattice_core::application::contracts::settings::LLMProvider;
use lattice_core::application::ports::llm_port::CompletionInput;
use lattice_core::application::ports::llm_port::{ThinkingMode, ToolChoice};
use lattice_core::application::services::model_contract::legacy;
use lattice_core::domain::models::model_ref::CloudProvider;
use serde_json::json;

fn parse_completion(provider: LLMProvider, value: Value) -> Result<CompletionResponse> {
    protocols(cloud_provider(provider)?)
        .completion
        .parse_reply(value)
}

trait UncutBody {
    fn uncut_body(&self, request: &CompletionRequest, stream: bool) -> Result<Value>;
}

impl UncutBody for CloudLlm {
    fn uncut_body(&self, request: &CompletionRequest, stream: bool) -> Result<Value> {
        self.body(&Fitted::uncut(self, request), stream)
    }
}

fn claude_thinks_unasked(model: &str) -> bool {
    protocols(CloudProvider::Anthropic)
        .completion
        .thinking(model, &legacy::completion(legacy::Completion::default()))
        .is_on()
}

#[test]
fn typed_tool_calls_keep_ids_and_usage() {
    let result = parse_completion(LLMProvider::Openai, json!({"status":"completed","output":[{"type":"function_call","call_id":"call_123","name":"search","arguments":"{\"q\":\"rust\"}"}],"usage":{"input_tokens":12,"output_tokens":3}})).unwrap();
    assert!(
        matches!(&result.tool_calls[0], CompletionInput::ToolCall { id, .. } if id == "call_123")
    );
    assert_eq!(result.input_tokens, 12);
}

#[test]
fn openai_reasoning_summary_is_kept_separate_from_answer_text() {
    let result = parse_completion(
        LLMProvider::Openai,
        json!({
            "status":"completed",
            "output":[
                {"type":"reasoning","summary":[{"type":"summary_text","text":"Compared the available evidence."}]},
                {"type":"message","content":[{"type":"output_text","text":"The answer."}]}
            ]
        }),
    )
    .unwrap();
    assert_eq!(result.text, "The answer.");
    assert_eq!(
        result.reasoning.as_deref(),
        Some("Compared the available evidence.")
    );
}
#[test]
fn provider_wire_formats_preserve_tool_results() {
    let mut settings = LLMSettingsDto::default();
    let request = legacy::completion(legacy::Completion {
        input: vec![CompletionInput::ToolResult {
            id: "abc".into(),
            output: "found".into(),
        }],
        ..Default::default()
    });
    settings.provider = LLMProvider::Openai;
    let openai = CloudLlm::new(&settings, "test".into(), Some(settings.max_tokens)).unwrap();
    assert_eq!(
        openai.uncut_body(&request, false).unwrap()["input"][0]["call_id"],
        "abc"
    );
    settings.provider = LLMProvider::Anthropic;
    let anthropic = CloudLlm::new(&settings, "test".into(), Some(settings.max_tokens)).unwrap();
    assert_eq!(
        anthropic.uncut_body(&request, false).unwrap()["messages"][0]["content"][0]["tool_use_id"],
        "abc"
    );
    settings.provider = LLMProvider::Google;
    let google = CloudLlm::new(&settings, "test".into(), Some(settings.max_tokens)).unwrap();
    assert_eq!(
        google.uncut_body(&request, false).unwrap()["messages"][0]["tool_call_id"],
        "abc"
    );
}

/// A turn is replayed by appending the response's own replay items: the
/// next request then answers calls the provider recognises, signed
/// thinking included, with no knowledge of which provider it is.
#[test]
fn each_provider_replays_its_own_turn_ahead_of_the_tool_results() {
    let continue_with = |llm: &CloudLlm, response: CompletionResponse| {
        let mut input = vec![CompletionInput::Message {
            role: "user".into(),
            content: "find".into(),
        }];
        input.extend(response.replay);
        input.push(CompletionInput::ToolResult {
            id: "call_7".into(),
            output: "found".into(),
        });
        llm.uncut_body(
            &legacy::completion(legacy::Completion {
                input,
                ..Default::default()
            }),
            false,
        )
        .unwrap()
    };

    let mut settings = LLMSettingsDto {
        provider: LLMProvider::Openai,
        ..Default::default()
    };
    let openai = CloudLlm::new(&settings, "test".into(), Some(settings.max_tokens)).unwrap();
    let reply = parse_completion(
        LLMProvider::Openai,
        json!({"status":"completed","output":[
            {"type":"reasoning","encrypted_content":"opaque","summary":[]},
            {"type":"function_call","call_id":"call_7","name":"search","arguments":"{}"}
        ]}),
    )
    .unwrap();
    let body = continue_with(&openai, reply);
    assert_eq!(body["input"][1]["encrypted_content"], "opaque");
    assert_eq!(body["input"][2]["call_id"], "call_7");
    assert_eq!(body["input"][3]["type"], "function_call_output");

    settings.provider = LLMProvider::Anthropic;
    let anthropic = CloudLlm::new(&settings, "test".into(), Some(settings.max_tokens)).unwrap();
    let reply = parse_completion(
        LLMProvider::Anthropic,
        json!({"stop_reason":"tool_use","content":[
            {"type":"thinking","thinking":"Search first.","signature":"signed"},
            {"type":"tool_use","id":"call_7","name":"search","input":{}}
        ]}),
    )
    .unwrap();
    let body = continue_with(&anthropic, reply);
    assert_eq!(body["messages"][1]["role"], "assistant");
    assert_eq!(body["messages"][1]["content"][0]["signature"], "signed");
    assert_eq!(body["messages"][1]["content"][1]["id"], "call_7");
    assert_eq!(body["messages"][2]["content"][0]["tool_use_id"], "call_7");

    settings.provider = LLMProvider::Google;
    let google = CloudLlm::new(&settings, "test".into(), Some(settings.max_tokens)).unwrap();
    let reply = parse_completion(
        LLMProvider::Google,
        json!({
            "choices": [{
                "message": {
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [{
                        "id": "call_7",
                        "type": "function",
                        "function": {
                            "name": "search",
                            "arguments": "{}"
                        }
                    }]
                },
                "finish_reason": "tool_calls"
            }],
            "usage": {"prompt_tokens": 10, "completion_tokens": 5}
        }),
    )
    .unwrap();
    let body = continue_with(&google, reply);
    assert_eq!(body["messages"][1]["role"], "assistant");
    assert_eq!(body["messages"][1]["tool_calls"][0]["id"], "call_7");
    assert_eq!(body["messages"][2]["role"], "tool");
    assert_eq!(body["messages"][2]["tool_call_id"], "call_7");
}

fn anthropic_body(effort: &str) -> Value {
    let settings = LLMSettingsDto {
        provider: LLMProvider::Anthropic,
        ..Default::default()
    };
    let anthropic = CloudLlm::new(&settings, "test".into(), Some(settings.max_tokens)).unwrap();
    anthropic
        .uncut_body(
            &legacy::completion(legacy::Completion {
                reasoning_effort: Some(effort.into()),
                ..Default::default()
            }),
            false,
        )
        .unwrap()
}

/// A `thinking` block is what switches extended thinking on, so asking for
/// no reasoning must not send one.
#[test]
fn anthropic_omits_the_thinking_block_when_no_reasoning_is_asked_for() {
    let body = anthropic_body("none");
    assert!(body.get("thinking").is_none(), "{body}");
    assert_eq!(body["output_config"]["effort"], "low");
}

/// A request that shares a prefix (a cache key) caches its system prompt, and
/// its whole prompt only when it continues an exchange; a one-off request pays
/// for no cache write.
#[test]
fn anthropic_caches_the_system_prompt_and_a_continued_exchange_whole() {
    let settings = LLMSettingsDto {
        provider: LLMProvider::Anthropic,
        ..Default::default()
    };
    let anthropic = CloudLlm::new(&settings, "test".into(), Some(settings.max_tokens)).unwrap();
    let message = |role: &str, content: &str| CompletionInput::Message {
        role: role.into(),
        content: content.into(),
    };
    let body = |cache_key: Option<&str>, input: Vec<CompletionInput>| {
        anthropic
            .uncut_body(
                &legacy::completion(legacy::Completion {
                    cache_key: cache_key.map(str::to_owned),
                    input,
                    ..Default::default()
                }),
                false,
            )
            .unwrap()
    };
    let one_step = vec![
        message("system", "Check one claim."),
        message("user", "The claim and its passages."),
    ];
    let keyed = body(Some("course-1"), one_step.clone());
    assert_eq!(keyed["system"][0]["text"], "Check one claim.");
    assert_eq!(keyed["system"][0]["cache_control"]["type"], "ephemeral");
    assert!(keyed.get("cache_control").is_none(), "{keyed}");

    let mut continued = one_step.clone();
    continued.extend([
        message("assistant", "The draft."),
        message("user", "Now structure it."),
    ]);
    let continued = body(Some("course-1"), continued);
    assert_eq!(continued["cache_control"]["type"], "ephemeral");
    assert_eq!(continued["system"][0]["cache_control"]["type"], "ephemeral");

    let one_off = body(None, one_step);
    assert_eq!(one_off["system"], "Check one claim.");
    assert!(one_off.get("cache_control").is_none());
}

/// Round-0 whole-prompt caching is enabled for interactive tool-capable turns
/// (which will read the prefix back on round 1+), but skipped on one-off
/// structured or background utility calls that never read back the write.
#[test]
fn anthropic_caches_round_zero_prompt_only_for_interactive_tool_turns() {
    use lattice_core::application::ports::llm_port::InferencePriority;
    use lattice_core::application::ports::ToolDefinition;

    let settings = LLMSettingsDto {
        provider: LLMProvider::Anthropic,
        ..Default::default()
    };
    let anthropic = CloudLlm::new(&settings, "test".into(), Some(settings.max_tokens)).unwrap();
    let base_input = vec![
        CompletionInput::Message {
            role: "system".into(),
            content: "You are helpful.".into(),
        },
        CompletionInput::Message {
            role: "user".into(),
            content: "Inspect the repository.".into(),
        },
    ];
    let search_tool = ToolDefinition {
        name: "search_files".into(),
        description: "Search files".into(),
        parameters: json!({"type": "object", "properties": {}}),
    };

    let interactive_tools = anthropic
        .uncut_body(
            &legacy::completion(legacy::Completion {
                priority: InferencePriority::Interactive,
                cache_key: Some("conv-1".into()),
                input: base_input.clone(),
                tools: vec![search_tool.clone()],
                ..Default::default()
            }),
            false,
        )
        .unwrap();
    assert_eq!(interactive_tools["cache_control"]["type"], "ephemeral");

    // One-off structured call even with tools/cache_key must NOT pay a whole-prompt write.
    let structured_one_off = anthropic
        .uncut_body(
            &legacy::completion(legacy::Completion {
                priority: InferencePriority::Interactive,
                cache_key: Some("conv-1".into()),
                input: base_input.clone(),
                tools: vec![search_tool.clone()],
                json_schema: Some(
                    json!({"type": "object", "properties": {"ok": {"type": "boolean"}}}),
                ),
                ..Default::default()
            }),
            false,
        )
        .unwrap();
    assert!(
        structured_one_off.get("cache_control").is_none(),
        "{structured_one_off}"
    );
    assert_eq!(
        structured_one_off["system"][0]["cache_control"]["type"],
        "ephemeral"
    );

    // Background non-interactive tool call must NOT pay a round-0 whole-prompt write.
    let background_tools = anthropic
        .uncut_body(
            &legacy::completion(legacy::Completion {
                priority: InferencePriority::Background,
                cache_key: Some("course-1".into()),
                input: base_input,
                tools: vec![search_tool],
                ..Default::default()
            }),
            false,
        )
        .unwrap();
    assert!(
        background_tools.get("cache_control").is_none(),
        "{background_tools}"
    );
}

/// The breakpoint goes on the system prompt as sent, after a schema too large
/// to compile was added to it in words.
#[test]
fn anthropic_caches_a_system_prompt_that_carries_a_schema_in_words() {
    let settings = LLMSettingsDto {
        provider: LLMProvider::Anthropic,
        ..Default::default()
    };
    let anthropic = CloudLlm::new(&settings, "test".into(), Some(settings.max_tokens)).unwrap();
    let properties: serde_json::Map<String, Value> = (0..30)
        .map(|i| (format!("field{i}"), json!({"type":"string"})))
        .collect();
    let body = anthropic
        .uncut_body(
            &legacy::completion(legacy::Completion {
                input: vec![
                    CompletionInput::Message {
                        role: "system".into(),
                        content: "Check one claim.".into(),
                    },
                    CompletionInput::Message {
                        role: "user".into(),
                        content: "The claim.".into(),
                    },
                ],
                json_schema: Some(json!({"type":"object","properties":properties})),
                cache_key: Some("course-1".into()),
                ..Default::default()
            }),
            false,
        )
        .unwrap();
    let system = body["system"][0]["text"].as_str().unwrap();
    assert!(system.starts_with("Check one claim."), "{system}");
    assert!(system.contains("field29"), "{system}");
    assert_eq!(body["system"][0]["cache_control"]["type"], "ephemeral");
}

/// Asked again in words after Claude refuses its schema, a cached request
/// keeps its system prompt and the breakpoint on it.
#[test]
fn a_schema_asked_for_again_in_words_keeps_the_cached_system_prompt() {
    let body = json!({
        "system": [{"type": "text", "text": "Check one claim.", "cache_control": {"type": "ephemeral"}}],
        "output_config": {"format": {"type": "json_schema", "schema": {"type": "object"}}},
        "messages": [],
    });
    let body = protocol::anthropic::schema::in_words(body);
    let system = body["system"][0]["text"].as_str().unwrap();
    assert!(system.starts_with("Check one claim.\n\n"), "{system}");
    assert!(system.contains("JSON Schema"), "{system}");
    assert_eq!(body["system"][0]["cache_control"]["type"], "ephemeral");
    assert!(body.get("output_config").is_none());
}

/// Current Claude models 400 on any sampling knob, so a caller's determinism
/// override must not reach the request.
#[test]
fn anthropic_never_sends_sampling_knobs() {
    let settings = LLMSettingsDto {
        provider: LLMProvider::Anthropic,
        ..Default::default()
    };
    let anthropic = CloudLlm::new(&settings, "test".into(), Some(settings.max_tokens)).unwrap();
    let body = anthropic
        .uncut_body(
            &legacy::completion(legacy::Completion {
                sampling: Some(
                    lattice_core::application::ports::llm_port::SamplingOverride {
                        temperature: Some(0.0),
                        top_p: Some(1.0),
                        top_k: Some(1),
                        ..Default::default()
                    },
                ),
                ..Default::default()
            }),
            false,
        )
        .unwrap();
    for knob in ["temperature", "top_p", "top_k"] {
        assert!(body.get(knob).is_none(), "{knob} sent: {body}");
    }
}

#[test]
fn anthropic_holds_no_schema_that_bounds_a_list_beyond_one() {
    let completion = protocols(CloudProvider::Anthropic).completion;
    let with = |bounds: serde_json::Value| {
        let mut list = json!({"type":"array","items":{"type":"string"}});
        list.as_object_mut()
            .unwrap()
            .extend(bounds.as_object().unwrap().clone());
        json!({"type":"object","properties":{"things":list},"required":["things"],
            "additionalProperties":false})
    };
    assert!(completion.enforces(&with(json!({}))));
    assert!(completion.enforces(&with(json!({"minItems":1}))));
    assert!(!completion.enforces(&with(json!({"maxItems":6}))));
    assert!(!completion.enforces(&with(json!({"minItems":4}))));
}

/// Claude's structured outputs 400 on `maxItems`, `uniqueItems`, numeric
/// bounds and a `minItems` above 1, so they reach the model as description.
#[test]
fn anthropic_moves_unsupported_schema_constraints_into_the_description() {
    let settings = LLMSettingsDto {
        provider: LLMProvider::Anthropic,
        ..Default::default()
    };
    let anthropic = CloudLlm::new(&settings, "test".into(), Some(settings.max_tokens)).unwrap();
    let body = anthropic
        .uncut_body(
            &legacy::completion(legacy::Completion {
                json_schema: Some(json!({"type":"object","required":["items","maximum"],"properties":{
                    "items":{"type":"array","minItems":2,"maxItems":6,"uniqueItems":true,
                        "items":{"type":"integer","minimum":1,"maximum":5}},
                    "maximum":{"type":"string","description":"A property, not a bound","minLength":1}
                }})),
                ..Default::default()
            }),
            false,
        )
        .unwrap();
    let schema = &body["output_config"]["format"]["schema"];
    let items = &schema["properties"]["items"];
    assert_eq!(items["minItems"], 1);
    for moved in ["maxItems", "uniqueItems"] {
        assert!(items.get(moved).is_none(), "{moved} sent: {schema}");
    }
    assert_eq!(
        items["description"],
        "minItems: 2, maxItems: 6, uniqueItems: true"
    );
    assert!(items["items"].get("minimum").is_none(), "{schema}");
    assert_eq!(items["items"]["description"], "minimum: 1, maximum: 5");
    assert_eq!(
        schema["properties"]["maximum"],
        json!({"type":"string","description":"A property, not a bound","minLength":1})
    );
    assert_eq!(
        schema["additionalProperties"], false,
        "every object must close its properties"
    );
}

/// Claude refuses to compile a schema with more than 24 optional parameters,
/// so a larger one is asked for in the system prompt instead.
#[test]
fn anthropic_asks_for_an_oversized_schema_in_words() {
    let settings = LLMSettingsDto {
        provider: LLMProvider::Anthropic,
        ..Default::default()
    };
    let anthropic = CloudLlm::new(&settings, "test".into(), Some(settings.max_tokens)).unwrap();
    let properties: serde_json::Map<String, Value> = (0..30)
        .map(|i| (format!("field{i}"), json!({"type":"string"})))
        .collect();
    let body = anthropic
        .uncut_body(
            &legacy::completion(legacy::Completion {
                json_schema: Some(json!({"type":"object","properties":properties})),
                ..Default::default()
            }),
            false,
        )
        .unwrap();
    assert!(body["output_config"].get("format").is_none(), "{body}");
    let system = body["system"].as_str().unwrap();
    assert!(system.contains("JSON Schema"), "{system}");
    assert!(system.contains("field29"), "{system}");
}

/// Claude refuses a grammar that writes a large part out in every place it
/// occurs, so a part that repeats is defined once and referred to.
#[test]
fn anthropic_defines_a_repeated_part_of_a_schema_once() {
    let settings = LLMSettingsDto {
        provider: LLMProvider::Anthropic,
        ..Default::default()
    };
    let anthropic = CloudLlm::new(&settings, "test".into(), Some(settings.max_tokens)).unwrap();
    let handles = json!({"type":"array","items":{"type":"string","enum":["q1","q2","q3"]}});
    let part = json!({"type":"object","required":["text","citations"],"additionalProperties":false,
    "properties":{
        "text":{"type":"string"},
        "citations":{"type":"array","items":{"type":"object","required":["sentence","cites"],
            "additionalProperties":false,
            "properties":{"sentence":{"type":"string"},"cites":handles}}}
    }});
    let body = anthropic
        .uncut_body(
            &legacy::completion(legacy::Completion {
                json_schema: Some(
                    json!({"type":"object","required":["recap","reflection","cites"],
                    "additionalProperties":false,
                    "properties":{"recap":part,"reflection":part,"cites":handles}}),
                ),
                ..Default::default()
            }),
            false,
        )
        .unwrap();
    let schema = &body["output_config"]["format"]["schema"];
    let sent = schema.to_string();
    for once in [r#""enum":"#, r#""sentence":{"#, r#""citations":{"#] {
        assert_eq!(sent.matches(once).count(), 1, "{once} in {schema}");
    }
    let recap = &schema["properties"]["recap"];
    assert!(recap.get("$ref").is_some(), "{schema}");
    assert_eq!(recap, &schema["properties"]["reflection"]);
}

/// Claude shows no thinking unless asked, so a caller that displays reasoning
/// asks for summaries.
#[test]
fn anthropic_asks_for_thinking_summaries_only_when_reasoning_is_shown() {
    let settings = LLMSettingsDto {
        provider: LLMProvider::Anthropic,
        ..Default::default()
    };
    let anthropic = CloudLlm::new(&settings, "test".into(), Some(settings.max_tokens)).unwrap();
    let body = |include_reasoning| {
        anthropic
            .uncut_body(
                &legacy::completion(legacy::Completion {
                    thinking: ThinkingMode::On,
                    include_reasoning,
                    ..Default::default()
                }),
                false,
            )
            .unwrap()
    };
    assert_eq!(body(true)["thinking"]["display"], "summarized");
    assert!(body(false)["thinking"].get("display").is_none());
}

#[test]
fn anthropic_still_enables_thinking_for_a_real_effort() {
    let body = anthropic_body("medium");
    assert_eq!(body["thinking"]["type"], "adaptive");
    assert_eq!(body["output_config"]["effort"], "medium");
}

#[test]
fn anthropic_thinks_when_asked_and_maps_the_tool_choice() {
    let settings = LLMSettingsDto {
        provider: LLMProvider::Anthropic,
        ..Default::default()
    };
    let anthropic = CloudLlm::new(&settings, "test".into(), Some(settings.max_tokens)).unwrap();
    let tool = lattice_core::application::ports::ToolDefinition {
        name: "search".into(),
        description: "Search".into(),
        parameters: json!({"type":"object"}),
    };
    let body = |thinking, choice| {
        anthropic
            .uncut_body(
                &legacy::completion(legacy::Completion {
                    tools: vec![tool.clone()],
                    thinking,
                    tool_choice: Some(choice),
                    ..Default::default()
                }),
                false,
            )
            .unwrap()
    };
    let plain = body(ThinkingMode::Off, ToolChoice::Required);
    assert!(plain.get("thinking").is_none());
    assert_eq!(
        plain["tool_choice"]["type"], "auto",
        "the newest models refuse a forced call even without thinking"
    );
    assert_eq!(
        body(ThinkingMode::Off, ToolChoice::None)["tool_choice"]["type"],
        "none"
    );
    let thinking = body(ThinkingMode::On, ToolChoice::Required);
    assert_eq!(thinking["thinking"]["type"], "adaptive");
    assert_eq!(
        thinking["tool_choice"]["type"], "auto",
        "a forced call is refused while thinking"
    );
}

#[test]
fn openai_sends_the_tool_choice_with_tools() {
    let settings = LLMSettingsDto {
        provider: LLMProvider::Openai,
        model: "gpt-5.1".into(),
        ..Default::default()
    };
    let openai = CloudLlm::new(&settings, "test".into(), Some(settings.max_tokens)).unwrap();
    let request = legacy::completion(legacy::Completion {
        tools: vec![lattice_core::application::ports::ToolDefinition {
            name: "search".into(),
            description: "Search".into(),
            parameters: json!({"type":"object"}),
        }],
        tool_choice: Some(ToolChoice::None),
        ..Default::default()
    });
    assert_eq!(
        openai.uncut_body(&request, false).unwrap()["tool_choice"],
        "none"
    );
    let mut bare = request;
    *legacy::says(&mut bare).tools = Vec::new();
    assert!(openai
        .uncut_body(&bare, false)
        .unwrap()
        .get("tool_choice")
        .is_none());
}

fn openai_body(model: &str, effort: Option<&str>) -> Value {
    let settings = LLMSettingsDto {
        provider: LLMProvider::Openai,
        model: model.into(),
        ..Default::default()
    };
    let openai = CloudLlm::new(&settings, "test".into(), Some(settings.max_tokens)).unwrap();
    openai
        .uncut_body(
            &legacy::completion(legacy::Completion {
                reasoning_effort: effort.map(str::to_owned),
                ..Default::default()
            }),
            false,
        )
        .unwrap()
}

/// A `reasoning` block on a model without reasoning controls is a 400, and
/// the retrieval callers discard errors — so the field must never be sent
/// speculatively.
#[test]
fn openai_sends_no_reasoning_block_to_a_model_that_has_no_reasoning() {
    let body = openai_body("gpt-4o-mini", Some("none"));
    assert!(body.get("reasoning").is_none(), "{body}");
}

#[test]
fn openai_clamps_no_reasoning_to_each_family_floor() {
    assert_eq!(
        openai_body("gpt-5.1", Some("none"))["reasoning"]["effort"],
        "minimal"
    );
    assert_eq!(
        openai_body("o3", Some("none"))["reasoning"]["effort"],
        "low"
    );
}

#[test]
fn openai_forwards_a_real_effort_unchanged() {
    assert_eq!(
        openai_body("gpt-5.1", Some("high"))["reasoning"]["effort"],
        "high"
    );
    assert!(openai_body("gpt-5.1", None).get("reasoning").is_none());
}

#[test]
fn openai_requests_a_displayable_summary_only_for_reasoning_models() {
    let body = |model: &str| {
        let settings = LLMSettingsDto {
            provider: LLMProvider::Openai,
            model: model.into(),
            ..Default::default()
        };
        CloudLlm::new(&settings, "test".into(), Some(settings.max_tokens))
            .unwrap()
            .uncut_body(
                &legacy::completion(legacy::Completion {
                    include_reasoning: true,
                    ..Default::default()
                }),
                false,
            )
            .unwrap()
    };
    assert_eq!(body("gpt-5.1")["reasoning"]["summary"], "auto");
    assert_eq!(body("gpt-6-sol")["reasoning"]["summary"], "auto");
    assert!(body("gpt-4o-mini").get("reasoning").is_none());
}

#[test]
fn google_completion_parses_content_reasoning_and_tool_calls() {
    let result = parse_completion(
        LLMProvider::Google,
        json!({
            "choices": [{
                "message": {
                    "role": "assistant",
                    "content": "The answer.",
                    "reasoning_content": "Thought step.",
                    "tool_calls": [{
                        "id": "call_123",
                        "type": "function",
                        "function": {
                            "name": "search",
                            "arguments": "{\"q\":\"rust\"}"
                        }
                    }]
                },
                "finish_reason": "stop"
            }],
            "usage": {
                "prompt_tokens": 15,
                "completion_tokens": 8
            }
        }),
    )
    .unwrap();
    assert_eq!(result.text, "The answer.");
    assert_eq!(result.reasoning.as_deref(), Some("Thought step."));
    assert_eq!(result.finish_reason, "tool_calls");
    assert_eq!(result.input_tokens, 15);
    assert_eq!(result.output_tokens, 8);
    assert!(
        matches!(&result.tool_calls[0], CompletionInput::ToolCall { id, name, arguments } if id == "call_123" && name == "search" && arguments["q"] == "rust")
    );
}

#[test]
fn google_sends_the_tool_choice_with_tools() {
    let settings = LLMSettingsDto {
        provider: LLMProvider::Google,
        model: "gemini-2.5-flash".into(),
        ..Default::default()
    };
    let google = CloudLlm::new(&settings, "test".into(), Some(settings.max_tokens)).unwrap();
    let request = legacy::completion(legacy::Completion {
        tools: vec![lattice_core::application::ports::ToolDefinition {
            name: "search".into(),
            description: "Search".into(),
            parameters: json!({"type":"object"}),
        }],
        tool_choice: Some(ToolChoice::None),
        ..Default::default()
    });
    assert_eq!(
        google.uncut_body(&request, false).unwrap()["tool_choice"],
        "none"
    );
    let mut bare = request;
    *legacy::says(&mut bare).tools = Vec::new();
    assert!(google
        .uncut_body(&bare, false)
        .unwrap()
        .get("tool_choice")
        .is_none());
}

#[test]
fn each_provider_that_takes_stop_sequences_is_sent_them() {
    let request = legacy::completion(legacy::Completion {
        input: vec![CompletionInput::Message {
            role: "user".into(),
            content: "Read them.".into(),
        }],
        stop: vec!["[5]".into(), "\n5.".into()],
        ..Default::default()
    });
    let mut bare = request.clone();
    *legacy::says(&mut bare).stop = Vec::new();
    for (provider, field) in [
        (LLMProvider::Anthropic, "stop_sequences"),
        (LLMProvider::Google, "stop"),
    ] {
        let settings = LLMSettingsDto {
            provider,
            model: "model".into(),
            ..Default::default()
        };
        let cloud = CloudLlm::new(&settings, "test".into(), Some(settings.max_tokens)).unwrap();
        assert_eq!(
            cloud.uncut_body(&request, false).unwrap()[field],
            json!(["[5]", "\n5."]),
            "{provider:?}"
        );
        assert!(
            cloud.uncut_body(&bare, false).unwrap().get(field).is_none(),
            "{provider:?}"
        );
    }
    let settings = LLMSettingsDto {
        provider: LLMProvider::Openai,
        model: "gpt-5.1".into(),
        ..Default::default()
    };
    let openai = CloudLlm::new(&settings, "test".into(), Some(settings.max_tokens)).unwrap();
    let body = openai.uncut_body(&request, false).unwrap();
    assert!(
        body.get("stop").is_none() && body.get("stop_sequences").is_none(),
        "the Responses API takes no stop sequences"
    );
}

fn picture_request() -> CompletionRequest {
    use lattice_core::application::ports::llm_port::{ContentPart, ImagePart};
    legacy::completion(legacy::Completion {
        input: vec![CompletionInput::Multimodal {
            role: "user".into(),
            parts: vec![
                ContentPart::Image(ImagePart {
                    mime: "image/png".into(),
                    data_base64: "iVBORw0KGgo=".into(),
                    width: 512,
                    height: 512,
                    tokens: 255,
                    alt: "chart.png".into(),
                }),
                ContentPart::Text {
                    text: "What does it show?".into(),
                },
            ],
        }],
        ..Default::default()
    })
}

fn seeing(provider: LLMProvider) -> CloudLlm {
    use lattice_core::domain::models::vision::VisionPreset;
    let settings = LLMSettingsDto {
        provider,
        model: "vision-model".into(),
        ..Default::default()
    };
    CloudLlm::new(&settings, "test".into(), Some(settings.max_tokens))
        .unwrap()
        .with_vision(Some(VisionPreset::OpenAi.geometry()))
}

#[test]
fn each_provider_receives_a_picture_in_its_own_format_before_the_text() {
    let request = picture_request();
    let openai = seeing(LLMProvider::Openai)
        .uncut_body(&request, false)
        .unwrap();
    assert_eq!(
        openai["input"][0],
        json!({"role":"user","content":[
            {"type":"input_image","image_url":"data:image/png;base64,iVBORw0KGgo=","detail":"auto"},
            {"type":"input_text","text":"What does it show?"}
        ]})
    );
    let anthropic = seeing(LLMProvider::Anthropic)
        .uncut_body(&request, false)
        .unwrap();
    assert_eq!(
        anthropic["messages"][0],
        json!({"role":"user","content":[
            {"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBORw0KGgo="}},
            {"type":"text","text":"What does it show?"}
        ]})
    );
    let google = seeing(LLMProvider::Google)
        .uncut_body(&request, false)
        .unwrap();
    assert_eq!(
        google["messages"][0],
        json!({"role":"user","content":[
            {"type":"image_url","image_url":{"url":"data:image/png;base64,iVBORw0KGgo="}},
            {"type":"text","text":"What does it show?"}
        ]})
    );
}

#[test]
fn a_cloud_model_nobody_declared_able_to_see_refuses_pictures() {
    let settings = LLMSettingsDto {
        provider: LLMProvider::Openai,
        model: "gpt-3.5-turbo".into(),
        ..Default::default()
    };
    let refused = CloudLlm::new(&settings, "test".into(), Some(settings.max_tokens))
        .unwrap()
        .uncut_body(&picture_request(), false)
        .unwrap_err();
    assert!(matches!(refused, AppError::InvalidConfig(_)), "{refused}");
    assert!(refused
        .to_string()
        .contains("gpt-3.5-turbo is not set up to see images"));
}

/// An OpenAI-compatible llama-server's `timings` object is taken as the
/// server reports it; a whole answer without one has no edge between
/// reading and writing and is not timed.
#[test]
fn a_reported_timings_object_times_a_cloud_answer() {
    let response = parse_completion(
        LLMProvider::Google,
        json!({"choices":[{"message":{"role":"assistant","content":"Hi"},"finish_reason":"stop"}],
            "usage":{"prompt_tokens":2060,"completion_tokens":226},
            "timings":{"cache_n":360,"prompt_n":1700,"prompt_ms":2000.0,"predicted_n":226,"predicted_per_second":11.3}}),
    )
    .unwrap();
    let timing = response.timing.unwrap();
    assert_eq!((timing.prompt_tokens, timing.output_tokens), (1700, 226));
    assert!((timing.prompt_seconds - 2.0).abs() < 1e-9);
    let untimed = parse_completion(
        LLMProvider::Openai,
        json!({"status":"completed","output":[],"usage":{"input_tokens":12,"output_tokens":3}}),
    )
    .unwrap();
    assert_eq!(untimed.timing, None);
}

fn stream_of(events: &[Value]) -> Vec<u8> {
    events
        .iter()
        .map(|event| format!("data: {event}\r\n\r\n"))
        .collect::<String>()
        .into_bytes()
}

/// A streamed answer is timed by the app's own clock on its own request:
/// until the model began its answer the backend was reading, after it
/// writing. The prompt tokens it read leave out those its usage says were
/// cached.
#[tokio::test]
async fn a_streamed_answer_is_timed_from_its_first_output() {
    let bytes = stream_of(&[
        json!({"type":"response.output_text.delta","delta":"Hello"}),
        json!({"type":"response.completed","response":{"status":"completed",
            "usage":{"input_tokens":2000,"input_tokens_details":{"cached_tokens":300},"output_tokens":226},
            "output":[{"type":"message","content":[{"type":"output_text","text":"Hello"}]}]}}),
    ]);
    let sent = Instant::now().checked_sub(Duration::from_secs(2)).unwrap();
    let response = streaming::drain(
        protocols(CloudProvider::Openai).completion,
        futures::stream::iter([Ok::<_, std::io::Error>(bytes)]),
        crate::features::llm::fitting::ResponseBudget::default(),
        Duration::from_secs(1),
        sent,
        &|_| Ok(()),
        &|_| Ok(()),
    )
    .await
    .unwrap();
    let timing = response.timing.unwrap();
    assert_eq!((timing.prompt_tokens, timing.output_tokens), (1700, 226));
    assert!(timing.prompt_seconds >= 2.0, "{timing:?}");
    assert!(timing.output_seconds < timing.prompt_seconds, "{timing:?}");
}

/// Two chunks with a pause between them, as a model's silence is.
fn paused(
    first: Vec<u8>,
    second: Vec<u8>,
) -> impl futures::Stream<Item = std::result::Result<Vec<u8>, std::io::Error>> + Unpin {
    use futures::StreamExt as _;
    Box::pin(
        futures::stream::iter([Ok::<_, std::io::Error>(first)]).chain(futures::stream::once(
            async move {
                tokio::time::sleep(Duration::from_millis(500)).await;
                Ok::<_, std::io::Error>(second)
            },
        )),
    )
}

/// A model that thinks without showing it began its answer when its thinking
/// did: the silence after that is writing, not the prompt being read.
#[tokio::test]
async fn a_claude_answer_that_thinks_unseen_is_timed_from_its_thinking() {
    let first = stream_of(&[
        json!({"type":"message_start","message":{"id":"m1","content":[],"usage":{"input_tokens":2000,"output_tokens":1},"stop_reason":null}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}),
    ]);
    let second = stream_of(&[
        json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"sig"}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}),
        json!({"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Done."}}),
        json!({"type":"content_block_stop","index":1}),
        json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":300}}),
        json!({"type":"message_stop"}),
    ]);
    let sent = Instant::now().checked_sub(Duration::from_secs(2)).unwrap();
    let response = streaming::drain(
        protocols(CloudProvider::Anthropic).completion,
        paused(first, second),
        crate::features::llm::fitting::ResponseBudget::default(),
        Duration::from_secs(5),
        sent,
        &|_| Ok(()),
        &|_| Ok(()),
    )
    .await
    .unwrap();
    let timing = response.timing.unwrap();
    assert!(timing.output_seconds >= 0.5, "{timing:?}");
    assert!((2.0..2.5).contains(&timing.prompt_seconds), "{timing:?}");
}

/// An OpenAI reasoning model with no summary announces its reasoning item and
/// then sends nothing to show; the answer began with that item.
#[tokio::test]
async fn an_openai_answer_that_reasons_unseen_is_timed_from_its_reasoning() {
    let first = stream_of(&[
        json!({"type":"response.output_item.added","output_index":0,"item":{"type":"reasoning","id":"rs_1","summary":[]}}),
    ]);
    let second = stream_of(&[
        json!({"type":"response.output_item.added","output_index":1,"item":{"type":"message","id":"msg_1","content":[]}}),
        json!({"type":"response.output_text.delta","delta":"Done."}),
        json!({"type":"response.completed","response":{"status":"completed",
            "usage":{"input_tokens":2000,"output_tokens":300},
            "output":[{"type":"message","content":[{"type":"output_text","text":"Done."}]}]}}),
    ]);
    let sent = Instant::now().checked_sub(Duration::from_secs(2)).unwrap();
    let response = streaming::drain(
        protocols(CloudProvider::Openai).completion,
        paused(first, second),
        crate::features::llm::fitting::ResponseBudget::default(),
        Duration::from_secs(5),
        sent,
        &|_| Ok(()),
        &|_| Ok(()),
    )
    .await
    .unwrap();
    let timing = response.timing.unwrap();
    assert!(timing.output_seconds >= 0.5, "{timing:?}");
    assert!((2.0..2.5).contains(&timing.prompt_seconds), "{timing:?}");
}

/// A chat-completions answer of tool calls alone streams nothing to show, but
/// the call's first chunk is where the model began and is timed from there.
#[tokio::test]
async fn a_chat_answer_of_tool_calls_alone_is_timed_from_its_first_call() {
    let first = stream_of(&[
        json!({"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call-1","type":"function","function":{"name":"search","arguments":""}}]}}]}),
    ]);
    let second = stream_of(&[
        json!({"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{\"query\":\"a\"}"}}]}}]}),
        json!({"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}],
            "usage":{"prompt_tokens":2000,"completion_tokens":300}}),
    ]);
    let sent = Instant::now().checked_sub(Duration::from_secs(2)).unwrap();
    let response = streaming::drain(
        protocols(CloudProvider::Google).completion,
        paused(first, second),
        crate::features::llm::fitting::ResponseBudget::default(),
        Duration::from_secs(5),
        sent,
        &|_| Ok(()),
        &|_| Ok(()),
    )
    .await
    .unwrap();
    assert!(
        response.timing.is_some(),
        "an answer of tool calls alone was not timed"
    );
    let timing = response.timing.unwrap();
    assert!(timing.output_seconds >= 0.5, "{timing:?}");
}

/// A chat-completions stream whose last chunk carries the server's own
/// timings is timed by them, not by the app's clock.
#[tokio::test]
async fn a_streams_own_timings_win_over_the_clock() {
    let bytes = stream_of(&[
        json!({"choices":[{"index":0,"delta":{"content":"Answer"}}],"usage":null}),
        json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}],
            "usage":{"prompt_tokens":2060,"completion_tokens":226},
            "timings":{"prompt_n":1700,"prompt_ms":2000.0,"predicted_n":226,"predicted_per_second":11.3}}),
    ]);
    let sent = Instant::now().checked_sub(Duration::from_secs(10)).unwrap();
    let response = streaming::drain(
        protocols(CloudProvider::Google).completion,
        futures::stream::iter([Ok::<_, std::io::Error>(bytes)]),
        crate::features::llm::fitting::ResponseBudget::default(),
        Duration::from_secs(1),
        sent,
        &|_| Ok(()),
        &|_| Ok(()),
    )
    .await
    .unwrap();
    let timing = response.timing.unwrap();
    assert_eq!(timing.prompt_tokens, 1700);
    assert!((timing.prompt_seconds - 2.0).abs() < 1e-9, "{timing:?}");
}

/// A provider refuses a prompt and output ceiling that together exceed the
/// model's window rather than writing less, so each is sent no more than the
/// room the scheduler measured the window to have left; a ceiling that fits is
/// sent as asked.
#[test]
fn each_provider_is_sent_no_more_than_the_window_has_left() {
    use crate::features::llm::fitting::PromptMeasure;
    for provider in [
        LLMProvider::Openai,
        LLMProvider::Anthropic,
        LLMProvider::Google,
    ] {
        let settings = LLMSettingsDto {
            provider,
            model: "model".into(),
            max_tokens: 4_096,
            context_window: 16_000,
            ..Default::default()
        };
        let cloud = CloudLlm::new(&settings, "test".into(), Some(settings.max_tokens)).unwrap();
        let ceiling = |max_output_tokens, room: u32| {
            let request = legacy::completion(legacy::Completion {
                input: vec![CompletionInput::Message {
                    role: "user".into(),
                    content: "When did the bridge open?".into(),
                }],
                max_output_tokens,
                reasoning_effort: Some("none".into()),
                ..Default::default()
            });
            let prompt = PromptMeasure {
                tokens: 16_000 - room as usize,
                counted_exactly: false,
            };
            let body = cloud
                .body(&Fitted::with_room(&cloud, &request, prompt, room), false)
                .unwrap();
            match provider {
                LLMProvider::Openai => body["max_output_tokens"].clone(),
                _ => body["max_tokens"].clone(),
            }
        };
        assert_eq!(ceiling(None, 1_400), json!(1_400), "{provider:?}");
        assert_eq!(ceiling(Some(512), 2_000), json!(512), "{provider:?}");
        assert_eq!(ceiling(None, 9_000), json!(4_096), "{provider:?}");
    }
}

/// A model whose ceiling nobody knows is sent none by a provider that does not
/// require one, whatever the Settings fallback says; Claude's API requires
/// one, so no client is built for it.
#[test]
fn an_unknown_ceiling_is_never_made_up() {
    let sent = |provider, known: Option<u32>, asked: Option<u32>| {
        let settings = LLMSettingsDto {
            provider,
            model: match provider {
                LLMProvider::Anthropic => "claude-opus-4-8",
                _ => "gpt-4.1",
            }
            .into(),
            max_tokens: 8_192,
            ..Default::default()
        };
        let cloud = CloudLlm::new(&settings, "test".into(), known).unwrap();
        let body = cloud
            .uncut_body(
                &legacy::completion(legacy::Completion {
                    input: vec![CompletionInput::Message {
                        role: "user".into(),
                        content: "hi".into(),
                    }],
                    max_output_tokens: asked,
                    ..Default::default()
                }),
                false,
            )
            .unwrap();
        match provider {
            LLMProvider::Openai => body.get("max_output_tokens").cloned(),
            _ => body.get("max_tokens").cloned(),
        }
    };
    let openai = LLMProvider::Openai;
    assert_eq!(sent(openai, None, None), None);
    assert_eq!(sent(openai, None, Some(300)), Some(json!(300)));
    assert_eq!(sent(openai, Some(4_000), None), Some(json!(4_000)));
    // Gemini thinks unless told not to, and its thinking counts toward the
    // ceiling, so the request's own cap is not sent.
    let google = LLMProvider::Google;
    assert_eq!(sent(google, None, Some(300)), None);
    assert_eq!(sent(google, Some(4_000), Some(300)), Some(json!(4_000)));
    let unknown = CloudLlm::new(
        &LLMSettingsDto {
            provider: LLMProvider::Anthropic,
            model: "claude-opus-4-8".into(),
            max_tokens: 8_192,
            ..Default::default()
        },
        "test".into(),
        None,
    )
    .err();
    assert!(
        matches!(unknown, Some(AppError::InvalidConfig(_))),
        "{unknown:?}"
    );
    assert_eq!(
        sent(LLMProvider::Anthropic, Some(4_000), Some(9_000)),
        Some(json!(4_000))
    );
}

/// Claude thinks unasked from the 5 family on, and its thinking counts toward
/// `max_tokens` though its text is not returned: such a request is given the
/// configured ceiling, not its reply-sized one. A model that thinks only when
/// asked keeps the request's ceiling until it is asked.
#[test]
fn claude_that_thinks_is_given_room_to_think_and_answer() {
    let body = |model: &str, thinking: ThinkingMode| {
        let settings = LLMSettingsDto {
            provider: LLMProvider::Anthropic,
            model: model.into(),
            max_tokens: 64_000,
            context_window: 200_000,
            ..Default::default()
        };
        CloudLlm::new(&settings, "test".into(), Some(settings.max_tokens))
            .unwrap()
            .uncut_body(
                &legacy::completion(legacy::Completion {
                    input: vec![CompletionInput::Message {
                        role: "user".into(),
                        content: "When did the bridge open?".into(),
                    }],
                    max_output_tokens: Some(512),
                    thinking,
                    ..Default::default()
                }),
                false,
            )
            .unwrap()
    };
    let always = body("claude-opus-5-5", ThinkingMode::Off);
    assert_eq!(always["max_tokens"], 64_000);
    assert_eq!(always["thinking"]["type"], "adaptive");
    let asked_only = body("claude-opus-4-8", ThinkingMode::Off);
    assert_eq!(asked_only["max_tokens"], 512);
    assert!(asked_only.get("thinking").is_none(), "{asked_only}");
    assert_eq!(
        body("claude-opus-4-8", ThinkingMode::On)["max_tokens"],
        64_000
    );
}

/// A request for no thinking at all gets each model's own way of turning it
/// off, and its reply-sized ceiling; a model that cannot turn it off thinks at
/// the lowest effort. A request that says nothing still thinks as before.
#[test]
fn claude_turns_thinking_off_where_the_model_allows_it() {
    let body = |model: &str, effort: Option<&str>| {
        let settings = LLMSettingsDto {
            provider: LLMProvider::Anthropic,
            model: model.into(),
            max_tokens: 64_000,
            context_window: 200_000,
            ..Default::default()
        };
        CloudLlm::new(&settings, "test".into(), Some(settings.max_tokens))
            .unwrap()
            .uncut_body(
                &legacy::completion(legacy::Completion {
                    input: vec![CompletionInput::Message {
                        role: "user".into(),
                        content: "Which passages bear on the question?".into(),
                    }],
                    max_output_tokens: Some(512),
                    reasoning_effort: effort.map(str::to_owned),
                    ..Default::default()
                }),
                false,
            )
            .unwrap()
    };
    for (model, off) in [
        ("claude-haiku-5-5", "disabled"),
        ("claude-opus-5", "disabled"),
        ("claude-sonnet-5", "disabled"),
        ("claude-sonnet-5-5", "between_tools"),
    ] {
        let request = body(model, Some("none"));
        assert_eq!(request["thinking"]["type"], off, "{model}");
        assert_eq!(request["max_tokens"], 512, "{model}");
    }
    for model in ["claude-opus-5-5", "claude-fable-5-1"] {
        let request = body(model, Some("none"));
        assert_eq!(request["thinking"]["type"], "adaptive", "{model}");
        assert_eq!(request["output_config"]["effort"], "low", "{model}");
    }
    assert_eq!(
        body("claude-haiku-5-5", None)["thinking"]["type"],
        "adaptive"
    );
    assert_eq!(
        body("claude-haiku-5-5", Some("low"))["thinking"]["type"],
        "adaptive"
    );
}

#[test]
fn claude_thinks_unasked_from_the_5_family_on() {
    for model in [
        "claude-opus-5-5",
        "claude-opus-5",
        "claude-sonnet-5-5",
        "claude-haiku-5-5",
        "claude-fable-5-1",
    ] {
        assert!(claude_thinks_unasked(model), "{model}");
    }
    for model in [
        "claude-opus-4-8",
        "claude-haiku-4-5-20251001",
        "claude-3-5-sonnet-20241022",
        "claude-sonnet",
        "gpt-5",
    ] {
        assert!(!claude_thinks_unasked(model), "{model}");
    }
    let settings = |model: &str| LLMSettingsDto {
        provider: LLMProvider::Anthropic,
        model: model.into(),
        ..Default::default()
    };
    let thinks = |model: &str| {
        let settings = settings(model);
        CloudLlm::new(&settings, "test".into(), Some(settings.max_tokens))
            .unwrap()
            .thinking(&legacy::completion(legacy::Completion::default()))
            .is_on()
    };
    assert!(thinks("claude-opus-5-5"));
    assert!(!thinks("claude-opus-4-8"));
}

/// OpenAI's arguments arrive as text: none is `{}`, and text that is not
/// JSON is answered with why rather than failing the reply as an outage.
#[test]
fn openai_calls_with_no_or_broken_arguments_do_not_fail_the_reply() {
    let result = parse_completion(
        LLMProvider::Openai,
        json!({"status":"incomplete","output":[
            {"type":"function_call","call_id":"c1","name":"list_attachments","arguments":""},
            {"type":"function_call","call_id":"c2","name":"search","arguments":"{\"query\":\"bri"}
        ],"usage":{"input_tokens":12,"output_tokens":3}}),
    )
    .unwrap();
    let arguments: Vec<_> = result
        .tool_calls
        .iter()
        .filter_map(|call| match call {
            CompletionInput::ToolCall { arguments, .. } => Some(arguments.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(arguments[0], json!({}));
    assert!(
        lattice_core::application::ports::llm_port::invalid_tool_call_problem(&arguments[1])
            .is_some()
    );
}

#[test]
fn non_thinking_sampling_applies_only_to_non_thinking_cloud_models() {
    use lattice_core::application::ports::llm_port::SamplingOverride;

    let body_for = |provider, model: &str, effort: Option<&str>| {
        let settings = LLMSettingsDto {
            provider,
            model: model.into(),
            ..Default::default()
        };
        let llm = CloudLlm::new(&settings, "test".into(), Some(settings.max_tokens)).unwrap();
        llm.uncut_body(
            &legacy::completion(legacy::Completion {
                thinking: ThinkingMode::On,
                reasoning_effort: effort.map(str::to_owned),
                sampling: None,
                non_thinking_sampling: Some(SamplingOverride::deterministic()),
                ..Default::default()
            }),
            false,
        )
        .unwrap()
    };

    let chat = body_for(LLMProvider::Openai, "gpt-4o-mini", Some("low"));
    assert_eq!(chat["temperature"], 0.0, "{chat}");
    assert_eq!(chat["top_p"], 1.0, "{chat}");

    let reasoning = body_for(LLMProvider::Openai, "o3", Some("low"));
    assert!(reasoning.get("temperature").is_none(), "{reasoning}");
    assert!(reasoning.get("top_p").is_none(), "{reasoning}");

    let google_off = body_for(LLMProvider::Google, "gemini-2.5-flash", Some("none"));
    assert_eq!(google_off["temperature"], 0.0, "{google_off}");
    assert_eq!(google_off["top_p"], 1.0, "{google_off}");

    let google_on = body_for(LLMProvider::Google, "gemini-2.5-flash", Some("low"));
    assert!(google_on.get("temperature").is_none(), "{google_on}");
    assert!(google_on.get("top_p").is_none(), "{google_on}");
}

/// The request a model gets with thinking on and this effort asked for.
fn claude_body(model: &str, effort: &str) -> serde_json::Value {
    let settings = LLMSettingsDto {
        provider: LLMProvider::Anthropic,
        model: model.into(),
        max_tokens: 16_000,
        context_window: 200_000,
        ..Default::default()
    };
    CloudLlm::new(&settings, "test".into(), Some(settings.max_tokens))
        .unwrap()
        .uncut_body(
            &legacy::completion(legacy::Completion {
                thinking: ThinkingMode::On,
                include_reasoning: true,
                reasoning_effort: Some(effort.into()),
                ..Default::default()
            }),
            false,
        )
        .unwrap()
}

#[test]
fn claude_models_from_before_thinking_are_asked_for_neither_it_nor_effort() {
    for model in [
        "claude-3-haiku-20240307",
        "claude-3-opus-20240229",
        "claude-3-5-sonnet-20241022",
    ] {
        let body = claude_body(model, "high");
        assert!(body.get("thinking").is_none(), "{model}: {body}");
        assert!(body.get("output_config").is_none(), "{model}: {body}");
    }
}

#[test]
fn claude_effort_is_lowered_to_what_the_model_takes() {
    for (model, asked, sent) in [
        ("claude-opus-4-5-20251101", "max", "high"),
        ("claude-opus-4-5-20251101", "xhigh", "high"),
        ("claude-opus-4-6", "xhigh", "high"),
        ("claude-opus-4-6", "max", "max"),
        ("claude-opus-4-7", "xhigh", "xhigh"),
    ] {
        let body = claude_body(model, asked);
        assert_eq!(
            body["output_config"]["effort"], sent,
            "{model} asked for {asked}: {body}"
        );
    }
}

#[test]
fn anthropic_claude_4_5_uses_a_thinking_budget_and_sends_effort_only_to_opus() {
    use crate::features::llm::fitting::PromptMeasure;

    for model in [
        "claude-sonnet-4-5-20250929",
        "claude-haiku-4-5-20251001",
        "claude-opus-4-5-20251101",
        "claude-3-7-sonnet-20250219",
    ] {
        let settings = LLMSettingsDto {
            provider: LLMProvider::Anthropic,
            model: model.into(),
            max_tokens: 16_000,
            context_window: 200_000,
            ..Default::default()
        };
        let llm = CloudLlm::new(&settings, "test".into(), Some(settings.max_tokens)).unwrap();
        let body = llm
            .uncut_body(
                &legacy::completion(legacy::Completion {
                    thinking: ThinkingMode::On,
                    include_reasoning: true,
                    reasoning_effort: Some("medium".into()),
                    ..Default::default()
                }),
                false,
            )
            .unwrap();
        assert_eq!(body["thinking"]["type"], "enabled", "{model}: {body}");
        assert!(body["thinking"].get("display").is_none(), "{model}: {body}");
        if model.starts_with("claude-opus-4-5") {
            assert_eq!(body["output_config"]["effort"], "medium", "{model}: {body}");
        } else {
            assert!(body.get("output_config").is_none(), "{model}: {body}");
        }
        let budget = body["thinking"]["budget_tokens"].as_u64().unwrap();
        let max_tokens = body["max_tokens"].as_u64().unwrap();
        assert!(
            budget >= 1024 && budget < max_tokens,
            "{model}: budget={budget}, max_tokens={max_tokens}"
        );

        // When room leaves `max_tokens <= 1024`, omit `thinking` so Anthropic does not 400.
        let tight_req = legacy::completion(legacy::Completion {
            thinking: ThinkingMode::On,
            ..Default::default()
        });
        let prompt = PromptMeasure {
            tokens: 198_976,
            counted_exactly: false,
        };
        let tight = llm
            .body(&Fitted::with_room(&llm, &tight_req, prompt, 1024), false)
            .unwrap();
        assert!(tight.get("thinking").is_none(), "{model}: {tight}");
    }

    // Claude 4.6+ retains adaptive thinking, display summaries, and output_config.effort.
    for model in ["claude-opus-4-6", "claude-sonnet-4-6"] {
        let settings = LLMSettingsDto {
            provider: LLMProvider::Anthropic,
            model: model.into(),
            max_tokens: 64_000,
            context_window: 200_000,
            ..Default::default()
        };
        let llm = CloudLlm::new(&settings, "test".into(), Some(settings.max_tokens)).unwrap();
        let body = llm
            .uncut_body(
                &legacy::completion(legacy::Completion {
                    thinking: ThinkingMode::On,
                    include_reasoning: true,
                    reasoning_effort: Some("high".into()),
                    ..Default::default()
                }),
                false,
            )
            .unwrap();
        assert_eq!(body["thinking"]["type"], "adaptive", "{model}: {body}");
        assert_eq!(body["thinking"]["display"], "summarized", "{model}: {body}");
        assert_eq!(body["output_config"]["effort"], "high", "{model}: {body}");
    }
}

#[test]
fn anthropic_and_google_coalesce_non_native_tool_calls_with_preceding_assistant_text() {
    let input = vec![
        CompletionInput::Message {
            role: "user".into(),
            content: "Find both.".into(),
        },
        CompletionInput::Message {
            role: "assistant".into(),
            content: "Checking both sources.".into(),
        },
        CompletionInput::ToolCall {
            id: "c1".into(),
            name: "search".into(),
            arguments: json!({"q": "a"}),
        },
        CompletionInput::ToolCall {
            id: "c2".into(),
            name: "fetch".into(),
            arguments: json!({"id": 2}),
        },
        CompletionInput::ToolResult {
            id: "c1".into(),
            output: "r1".into(),
        },
        CompletionInput::ToolResult {
            id: "c2".into(),
            output: "r2".into(),
        },
    ];
    let request = legacy::completion(legacy::Completion {
        input,
        ..Default::default()
    });

    let anthropic_settings = LLMSettingsDto {
        provider: LLMProvider::Anthropic,
        model: "claude-sonnet-4-6".into(),
        ..Default::default()
    };
    let anthropic = CloudLlm::new(
        &anthropic_settings,
        "test".into(),
        Some(anthropic_settings.max_tokens),
    )
    .unwrap();
    let anthropic_body = anthropic.uncut_body(&request, false).unwrap();
    let msgs = anthropic_body["messages"].as_array().unwrap();
    assert_eq!(msgs.len(), 3, "{anthropic_body}");
    assert_eq!(msgs[1]["role"], "assistant");
    assert_eq!(
        msgs[1]["content"],
        json!([
            {"type": "text", "text": "Checking both sources."},
            {"type": "tool_use", "id": "c1", "name": "search", "input": {"q": "a"}},
            {"type": "tool_use", "id": "c2", "name": "fetch", "input": {"id": 2}}
        ])
    );
    assert_eq!(msgs[2]["role"], "user");
    assert_eq!(msgs[2]["content"].as_array().unwrap().len(), 2);

    let google_settings = LLMSettingsDto {
        provider: LLMProvider::Google,
        model: "gemini-2.5-flash".into(),
        ..Default::default()
    };
    let google = CloudLlm::new(
        &google_settings,
        "test".into(),
        Some(google_settings.max_tokens),
    )
    .unwrap();
    let google_body = google.uncut_body(&request, false).unwrap();
    let gmsgs = google_body["messages"].as_array().unwrap();
    assert_eq!(gmsgs.len(), 4, "{google_body}");
    assert_eq!(gmsgs[1]["role"], "assistant");
    assert_eq!(gmsgs[1]["content"], "Checking both sources.");
    assert_eq!(gmsgs[1]["tool_calls"].as_array().unwrap().len(), 2);
    assert_eq!(gmsgs[1]["tool_calls"][0]["id"], "c1");
    assert_eq!(gmsgs[1]["tool_calls"][1]["id"], "c2");
}
