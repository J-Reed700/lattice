//! A domain refusal reaches the user as invalid input, in the domain's own
//! words (they are written for a person).

use crate::domain::git_review::GitReviewError;
use crate::shared::error::AppError;

impl From<GitReviewError> for AppError {
    fn from(error: GitReviewError) -> Self {
        AppError::InvalidInput(error.to_string())
    }
}
