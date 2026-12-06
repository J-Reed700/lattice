use super::*;

#[tauri::command]
#[specta::specta]
pub async fn deepen_learning_section(
    request: DeepenLearningSectionRequestDto,
    container: State<'_, Container>,
) -> Result<DeepenLearningSectionResultDto, ApiError> {
    let pin = learning_model(
        &container,
        model_requirements::section_deep_dive(),
        "Deepening this section",
    )
    .await?;
    let web: std::sync::Arc<dyn WebServiceTrait> = container.web_service();
    crate::features::learning::deepen::deepen_section(
        container.database(),
        pin.llm.as_ref(),
        web,
        &request,
    )
    .await
    .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn critique_lesson_response(
    request: CritiqueLessonResponseRequestDto,
    container: State<'_, Container>,
) -> Result<LessonResponseCritiqueDto, ApiError> {
    let pin = learning_model(
        &container,
        model_requirements::lesson_critique(),
        "Checking your reasoning",
    )
    .await?;
    crate::features::learning::critique::critique_response(
        container.database(),
        pin.llm.as_ref(),
        &request,
    )
    .await
    .map_err(ApiError::from)
}
