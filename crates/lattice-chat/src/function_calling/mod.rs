//! LLM tool/function calling: define available tools, route LLM function
//! requests to Rust implementations, and return results back to the LLM.

pub mod executor;
pub mod registry;
pub mod trait_def;
pub mod use_cases;

pub use trait_def::{FunctionExecutorTrait, FunctionRegistryTrait};

#[cfg(any(test, feature = "test-support"))]
pub mod mocks;
