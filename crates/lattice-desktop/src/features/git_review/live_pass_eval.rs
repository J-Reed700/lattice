//! Ignored live-model pass eval, wired to `crate::tests::live_llama_cpp` in
//! `lattice-desktop` and delegating to `lattice_review::tests::pass_eval`.

use lattice_core::shared::Result;

#[tokio::test]
#[ignore = "requires LATTICE_LLAMACPP_SETTINGS and LATTICE_REVIEW_EVAL_OUT; makes real model requests"]
async fn live_pass_eval() -> Result<()> {
    let llm = crate::tests::live_llama_cpp::live_model().await?;
    lattice_review::tests::pass_eval::run_live_pass_eval(llm).await
}
