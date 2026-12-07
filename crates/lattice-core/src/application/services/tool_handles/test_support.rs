use super::ToolHandles;
use crate::application::services::model_contract::kept::TurnNames;
use std::sync::Arc;

impl ToolHandles {
    /// The handles of a turn whose names are not kept and that offers the
    /// model no tool: for a test that names or renders, and reads no call.
    pub fn unstored() -> Self {
        Self::in_turn(Arc::new(TurnNames::unstored()), &[])
    }
}
