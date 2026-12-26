use super::test_support::{assert_round_trip, RenderAnswer};
use super::*;

struct TestContract;

impl Contract for TestContract {
    const ID: ContractId = ContractId::new("test-contract");
    type Input = PromptInput;
}

impl RenderAnswer for TestContract {
    type Answer = u32;

    fn render(answer: &u32) -> String {
        answer.to_string()
    }

    fn read(text: &str) -> Result<u32> {
        text.trim()
            .parse()
            .map_err(|_| AppError::InvalidInput(format!("`{text}` is not a number")))
    }
}

fn input() -> PromptInput {
    PromptInput {
        system: "system".into(),
        prompt: "prompt".into(),
    }
}

fn call() -> ContractCall {
    ContractCall::of::<TestContract>(&input()).unwrap()
}

#[test]
fn a_call_gives_back_its_typed_input_only_to_its_own_contract() {
    struct Other;
    impl Contract for Other {
        const ID: ContractId = ContractId::new("other");
        type Input = PromptInput;
    }
    let call = call();
    assert_eq!(call.input_as::<TestContract>().unwrap().prompt, "prompt");
    assert!(call.input_as::<Other>().is_none());
}

#[test]
fn the_test_contract_reads_what_it_renders() {
    assert_round_trip::<TestContract>(&42);
}

#[test]
fn a_refusal_is_the_errors_own_text() {
    assert_eq!(refusal(&AppError::InvalidInput("why".into())), "why");
    assert_eq!(refusal(&AppError::ModelAnswerUnusable("why".into())), "why");
    assert_eq!(refusal(&AppError::AnswerCutOff("why".into())), "why");
}

#[test]
fn answer_step_forces_deterministic_sampling_while_draft_step_preserves_caller_sampling() {
    use super::request::GroundedRequest;
    use crate::application::ports::llm_port::SamplingOverride;
    let base = GroundedRequest::of("System".into(), "Task".into());
    assert_eq!(base.call.sampling, None);
    let draft = base.draft_step("Think first.");
    assert_eq!(draft.call.sampling, None);
    let answer = base.answer_step("Now answer.", "Extract.", "Think first.", "Draft prose.");
    assert_eq!(
        answer.call.sampling,
        Some(SamplingOverride::deterministic())
    );
    let completion = answer.completion(Vec::new(), Some(512));
    assert_eq!(completion.sampling, Some(SamplingOverride::deterministic()));
}
