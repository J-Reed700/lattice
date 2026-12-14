use super::*;
use crate::features::learning::recall::{
    study_dto::*, study_repository::StudyRepository, study_service as service,
};

#[tauri::command]
#[specta::specta]
pub async fn list_study_decks(
    container: State<'_, Container>,
) -> Result<Vec<StudyDeckSummaryDto>, ApiError> {
    StudyRepository::new(container.database().clone())
        .list(chrono::Utc::now().timestamp_millis())
        .await
        .map_err(ApiError::from)
}
#[tauri::command]
#[specta::specta]
pub async fn get_study_deck(
    id: String,
    container: State<'_, Container>,
) -> Result<StudyDeckDto, ApiError> {
    StudyRepository::new(container.database().clone())
        .get(&id)
        .await
        .map_err(ApiError::from)
}
#[tauri::command]
#[specta::specta]
pub async fn generate_study_deck(
    request: GenerateStudyDeckRequestDto,
    container: State<'_, Container>,
) -> Result<StudyDeckDto, ApiError> {
    service::validate_generation(&request).map_err(ApiError::from)?;
    let pin = learning_model(
        &container,
        model_requirements::study_deck(request.count),
        &format!("A {}-card study deck", request.count),
    )
    .await?;
    let llm = &pin.llm;
    service::generate_deck(
        &StudyRepository::new(container.database().clone()),
        container.library_passages().as_ref(),
        llm.as_ref(),
        request,
    )
    .await
    .map_err(ApiError::from)
}
#[tauri::command]
#[specta::specta]
pub async fn generate_conversation_study_deck(
    request: GenerateConversationStudyDeckRequestDto,
    container: State<'_, Container>,
) -> Result<StudyDeckDto, ApiError> {
    let pin = learning_model(
        &container,
        model_requirements::conversation_study_deck(),
        "This study deck",
    )
    .await?;
    let llm = &pin.llm;
    service::generate_conversation_deck(
        &StudyRepository::new(container.database().clone()),
        llm.as_ref(),
        request,
    )
    .await
    .map_err(ApiError::from)
}
#[tauri::command]
#[specta::specta]
pub async fn review_study_card(
    request: ReviewStudyCardRequestDto,
    container: State<'_, Container>,
) -> Result<StudyCardDto, ApiError> {
    service::review(&StudyRepository::new(container.database().clone()), request)
        .await
        .map_err(ApiError::from)
}
#[tauri::command]
#[specta::specta]
pub async fn delete_study_deck(
    id: String,
    container: State<'_, Container>,
) -> Result<(), ApiError> {
    StudyRepository::new(container.database().clone())
        .delete_deck(&id)
        .await
        .map_err(ApiError::from)
}
#[tauri::command]
#[specta::specta]
pub async fn set_study_deck_target(
    request: SetStudyDeckTargetRequestDto,
    container: State<'_, Container>,
) -> Result<StudyDeckDto, ApiError> {
    service::set_target(&StudyRepository::new(container.database().clone()), request)
        .await
        .map_err(ApiError::from)
}
#[tauri::command]
#[specta::specta]
pub async fn create_interview_study_deck(
    request: CreateInterviewStudyDeckRequestDto,
    container: State<'_, Container>,
) -> Result<StudyDeckDto, ApiError> {
    let database = container.database().clone();
    service::create_interview_deck(&StudyRepository::new(database.clone()), &database, request)
        .await
        .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn create_study_deck(
    request: CreateStudyDeckRequestDto,
    container: State<'_, Container>,
) -> Result<StudyDeckDto, ApiError> {
    service::create_deck(&StudyRepository::new(container.database().clone()), request)
        .await
        .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn add_study_card(
    request: AddStudyCardRequestDto,
    container: State<'_, Container>,
) -> Result<StudyCardDto, ApiError> {
    service::add_card(&StudyRepository::new(container.database().clone()), request)
        .await
        .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn delete_study_card(
    id: String,
    container: State<'_, Container>,
) -> Result<(), ApiError> {
    service::delete_card(&StudyRepository::new(container.database().clone()), &id)
        .await
        .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn set_study_card_format(
    request: SetStudyCardFormatRequestDto,
    container: State<'_, Container>,
) -> Result<StudyCardDto, ApiError> {
    service::set_card_format(&StudyRepository::new(container.database().clone()), request)
        .await
        .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn set_study_card_suspended(
    request: SetStudyCardSuspendedRequestDto,
    container: State<'_, Container>,
) -> Result<StudyCardDto, ApiError> {
    service::set_card_suspended(&StudyRepository::new(container.database().clone()), request)
        .await
        .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn reset_study_card_progress(
    id: String,
    container: State<'_, Container>,
) -> Result<StudyCardDto, ApiError> {
    service::reset_card_progress(&StudyRepository::new(container.database().clone()), &id)
        .await
        .map_err(ApiError::from)
}
