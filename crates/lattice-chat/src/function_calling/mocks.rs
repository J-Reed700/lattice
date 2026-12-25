//! Mock implementations for testing
//!
//! This module provides mock implementations of service traits.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::unwrap_in_result,
    clippy::indexing_slicing,
    clippy::panic
)]

use super::trait_def::{FunctionExecutorTrait, FunctionRegistryTrait};
use async_trait::async_trait;
use lattice_core::application::contracts::settings::CustomToolSettingsDto;
use lattice_core::application::contracts::tools::{
    FunctionCall, FunctionResult, RegistryStats, ToolDefinition,
};
use lattice_core::shared::error::Result;
use std::collections::HashMap;
use std::sync::{Arc, RwLock};

/// Mock function registry for testing
pub struct MockFunctionRegistry {
    tools: Arc<RwLock<HashMap<String, ToolDefinition>>>,
    stats: Arc<RwLock<RegistryStats>>,
}

impl MockFunctionRegistry {
    pub fn new() -> Self {
        Self {
            tools: Arc::new(RwLock::new(HashMap::new())),
            stats: Arc::new(RwLock::new(RegistryStats::default())),
        }
    }

    pub fn with_tools(tools: Vec<ToolDefinition>) -> Result<Self> {
        let registry = Self::new();
        for tool in tools {
            registry.register(tool)?;
        }
        Ok(registry)
    }
}

impl Default for MockFunctionRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl FunctionRegistryTrait for MockFunctionRegistry {
    fn register(&self, tool: ToolDefinition) -> Result<()> {
        let mut tools = self.tools.write().unwrap();
        if tools.contains_key(&tool.name) {
            return Err(lattice_core::shared::error::AppError::InvalidData(format!(
                "Tool '{}' already registered",
                tool.name
            )));
        }
        tools.insert(tool.name.clone(), tool);

        let mut stats = self.stats.write().unwrap();
        stats.total_functions = tools.len();

        Ok(())
    }

    fn unregister(&self, name: &str) -> bool {
        let mut tools = self.tools.write().unwrap();
        let removed = tools.remove(name).is_some();
        if removed {
            let mut stats = self.stats.write().unwrap();
            stats.total_functions = tools.len();
        }
        removed
    }

    fn record_call(&self, function_name: &str) {
        let mut stats = self.stats.write().unwrap();
        stats.record_call(function_name);
    }

    fn get_tool(&self, name: &str) -> Option<ToolDefinition> {
        self.tools.read().unwrap().get(name).cloned()
    }

    fn list_tools(&self) -> Vec<ToolDefinition> {
        self.tools.read().unwrap().values().cloned().collect()
    }

    fn stats(&self) -> RegistryStats {
        self.stats.read().unwrap().clone()
    }
}

/// Mock function executor for testing
pub struct MockFunctionExecutor {
    responses: Arc<RwLock<HashMap<String, FunctionResult>>>,
    validation_errors: Arc<RwLock<HashMap<String, String>>>,
}

impl MockFunctionExecutor {
    pub fn new() -> Self {
        Self {
            responses: Arc::new(RwLock::new(HashMap::new())),
            validation_errors: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// Set a canned response for a function call
    pub fn set_response(&self, function_name: impl Into<String>, result: FunctionResult) {
        self.responses
            .write()
            .unwrap()
            .insert(function_name.into(), result);
    }

    /// Set a validation error for a function
    pub fn set_validation_error(&self, function_name: impl Into<String>, error: impl Into<String>) {
        self.validation_errors
            .write()
            .unwrap()
            .insert(function_name.into(), error.into());
    }
}

impl Default for MockFunctionExecutor {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl FunctionExecutorTrait for MockFunctionExecutor {
    async fn execute(&self, call: FunctionCall) -> Result<FunctionResult> {
        let responses = self.responses.read().unwrap();
        if let Some(result) = responses.get(&call.name) {
            Ok(result.clone())
        } else {
            Ok(FunctionResult::success(serde_json::json!({
                "mock_result": true,
                "function": call.name,
                "call_id": call.id
            })))
        }
    }

    fn set_custom_tools(&self, _custom_tools: HashMap<String, CustomToolSettingsDto>) {}

    fn validate_arguments(
        &self,
        function_name: &str,
        _arguments: &serde_json::Value,
    ) -> Result<()> {
        let validation_errors = self.validation_errors.read().unwrap();
        if let Some(error) = validation_errors.get(function_name) {
            Err(lattice_core::shared::error::AppError::InvalidInput(
                error.clone(),
            ))
        } else {
            Ok(())
        }
    }
}
