//! A conversation with a model, answered in prose: what was said, and the
//! tools it may call. A round's calls and results are added to it and it is
//! sent again, so unlike every other request it stays open to change.
//!
//! It holds no answer to a schema. A question whose answer has a shape is
//! asked with [`super::ask`], which is also what keeps this type the only one
//! whose content a caller can edit.

use std::ops::{Deref, DerefMut};

use super::request::CompletionRequest;
use crate::application::ports::llm_port::{CompletionInput, ToolChoice, ToolDefinition};

#[cfg(test)]
mod tests;

/// The request of a conversation's next round. Read, sent and timed as the
/// [`CompletionRequest`] it is; what it says changes only through its methods.
#[derive(Debug, Clone)]
pub struct Conversation(CompletionRequest);

impl Conversation {
    pub fn new(transcript: Vec<CompletionInput>) -> Self {
        Self(CompletionRequest {
            input: transcript,
            ..CompletionRequest::empty()
        })
    }

    /// One question from the user, with nothing said before it.
    pub fn asking(question: impl Into<String>) -> Self {
        Self::new(vec![CompletionInput::Message {
            role: "user".into(),
            content: question.into(),
        }])
    }

    /// The tools the model may call, as the provider's default lets it.
    pub fn with_tools(mut self, tools: Vec<ToolDefinition>) -> Self {
        self.0.tools = tools;
        self
    }

    /// The most tokens a round may generate; `None` keeps the provider's own limit.
    pub fn with_output_limit(mut self, tokens: Option<u32>) -> Self {
        self.0.max_output_tokens = tokens;
        self
    }

    /// Everything said so far, to add to or trim.
    pub fn transcript_mut(&mut self) -> &mut Vec<CompletionInput> {
        &mut self.0.input
    }

    /// Lets the model call the tools or not, as it sees fit.
    pub fn allow_tools(&mut self) {
        self.0.tool_choice = Some(ToolChoice::Auto);
    }

    /// Forbids calls and keeps the tools in the prompt, so a server's cached
    /// prefix stays valid.
    pub fn forbid_tools(&mut self) {
        self.0.tool_choice = Some(ToolChoice::None);
    }

    /// Takes the tools out of the prompt. Nothing is offered then, so there is
    /// nothing to choose, and some providers refuse a choice that names no tools.
    pub fn withdraw_tools(&mut self) {
        self.0.tools.clear();
        self.0.tool_choice = None;
    }
}

impl Deref for Conversation {
    type Target = CompletionRequest;

    fn deref(&self) -> &CompletionRequest {
        &self.0
    }
}

/// How the request is sent is public on [`CompletionRequest`]; what it says is not.
impl DerefMut for Conversation {
    fn deref_mut(&mut self) -> &mut CompletionRequest {
        &mut self.0
    }
}
