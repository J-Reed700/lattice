//! A call the model keeps making, run through the whole loop: the same result
//! coming back ends the research, and a repeat that reads on does not.

use super::super::final_round::REPEATED_CALLS_INSTRUCTION;
use super::super::stagnation::SAME_RESULT_LIMIT;
use super::*;

const ANSWER: &str = "It opened in 1932 [1].";

/// How many times the log says `subject` started.
fn started(web: &Web, subject: &str) -> usize {
    web.log()
        .iter()
        .filter(|line| **line == format!("start {subject}"))
        .count()
}

/// The same search with the same results, round after round, ends with an
/// answering round: tools kept but forbidden, and told why.
#[tokio::test]
async fn a_search_that_keeps_bringing_back_the_same_results_ends_the_research() {
    let mut script: Vec<CompletionResponse> = (0..SAME_RESULT_LIMIT)
        .map(|round| search(&format!("s{round}"), "bridge opening"))
        .collect();
    script.push(CompletionResponse::from_text(ANSWER));
    let model = Model::new(script);
    let web = Web::with_delays(&[]);
    let run = run(
        &model,
        &web,
        &[tool("web_search")],
        ROOMY,
        10,
        "same-search-again",
    )
    .await;

    assert_eq!(run.outcome.unwrap().response, ANSWER);
    let requests = model.requests();
    assert_eq!(requests.len(), SAME_RESULT_LIMIT + 1);
    let answering = requests.last().unwrap();
    assert_eq!(answering.tool_choice(), Some(ToolChoice::None));
    assert!(last_text(answering).ends_with(REPEATED_CALLS_INSTRUCTION));
    assert!(requests[..SAME_RESULT_LIMIT]
        .iter()
        .all(|request| request.tool_choice().is_none()));
    assert_eq!(started(&web, "bridge opening"), SAME_RESULT_LIMIT);
}

/// A long page asked for again without an offset carries on where the last
/// part stopped. Alongside searches that do bring the same results back, the
/// round is still reading, so the research goes on. The model's notes keep
/// everything, so condensing saves nothing and is refused: what came back is
/// never forgotten, and the page stays above rather than being read again.
#[tokio::test]
async fn reading_on_through_a_long_page_is_not_a_repeat() {
    let web = Web::with_pages_of(120_000);
    let round = |n: usize| {
        let ids = [
            format!("read-{n}"),
            format!("search-{n}"),
            format!("search-date-{n}"),
        ];
        calls(&[
            (
                ids[0].as_str(),
                "fetch_url_content",
                json!({ "url": PAGE_A }),
            ),
            (
                ids[1].as_str(),
                "web_search",
                json!({ "query": "bridge opening" }),
            ),
            (
                ids[2].as_str(),
                "web_search",
                json!({ "query": "bridge opening date" }),
            ),
        ])
    };
    let mut script: Vec<CompletionResponse> = (0..SAME_RESULT_LIMIT).map(round).collect();
    script.push(CompletionResponse::from_text(ANSWER));
    let model = Model::keeping_everything(script);
    let run = run(
        &model,
        &web,
        &[tool("fetch_url_content"), tool("web_search")],
        ROOMY,
        10,
        "read-on-through-a-page",
    )
    .await;

    assert_eq!(run.outcome.unwrap().response, ANSWER);
    let requests = model.requests();
    assert!(
        requests
            .iter()
            .all(|request| !last_text(request).ends_with(REPEATED_CALLS_INSTRUCTION)),
        "never told it repeated itself"
    );
    let answering = requests.last().unwrap();
    assert_eq!(answering.tool_choice(), None, "an ordinary round answered");
    // The parts after the first came from this turn's memory of the page.
    assert_eq!(started(&web, PAGE_A), 1);
    assert_eq!(started(&web, "bridge opening"), SAME_RESULT_LIMIT);
    assert_eq!(started(&web, "bridge opening date"), SAME_RESULT_LIMIT);
}

/// Once a page is read through, asking for it again is told it is already
/// above, and that same answer coming back ends the research.
#[tokio::test]
async fn rereading_a_page_already_read_through_ends_the_research() {
    let mut script: Vec<CompletionResponse> =
        (0..=SAME_RESULT_LIMIT).map(|_| reads(&[PAGE_A])).collect();
    script.push(CompletionResponse::from_text(ANSWER));
    let model = Model::new(script);
    let web = Web::with_delays(&[]);
    let run = run(
        &model,
        &web,
        &[tool("fetch_url_content")],
        ROOMY,
        10,
        "reread-a-whole-page",
    )
    .await;

    assert_eq!(run.outcome.unwrap().response, ANSWER);
    let requests = model.requests();
    // The read itself, then the same "already above" answer to the limit.
    assert_eq!(requests.len(), SAME_RESULT_LIMIT + 2);
    let answering = requests.last().unwrap();
    assert_eq!(answering.tool_choice(), Some(ToolChoice::None));
    assert!(last_text(answering).ends_with(REPEATED_CALLS_INSTRUCTION));
    assert_eq!(started(&web, PAGE_A), 1);
}
