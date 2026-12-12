//! A review's own state: whether the person is still reading it.

use super::error::{DomainResult, GitReviewError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewState {
    Open,
    Done,
}

impl ReviewState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Done => "done",
        }
    }

    pub fn parse(value: &str) -> DomainResult<Self> {
        match value {
            "open" => Ok(Self::Open),
            "done" => Ok(Self::Done),
            other => Err(GitReviewError::UnknownValue {
                kind: "review state",
                value: other.to_owned(),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_state_reads_back_as_it_was_written_and_nothing_else_reads() {
        for state in [ReviewState::Open, ReviewState::Done] {
            assert_eq!(ReviewState::parse(state.as_str()), Ok(state));
        }
        assert!(matches!(
            ReviewState::parse("archived"),
            Err(GitReviewError::UnknownValue { .. })
        ));
    }
}
