//! GraphQL execution, rate-limit retries, and schema field fallback for [`ApiClient`].

use lattice_core::application::ports::forge::RateLimited;
use lattice_core::shared::error::{AppError, Result};
use reqwest::{Method, StatusCode};
use serde::de::DeserializeOwned;
use serde::Deserialize;

use super::{ApiClient, MAX_RATE_LIMIT_RETRIES};
use crate::failures::{clean, rate_limit_wait, DEFAULT_RATE_LIMIT_WAIT};

impl ApiClient {
    /// [`Self::graphql_query_counted`] without the length, for tests of the
    /// request and its failures.
    #[cfg(test)]
    pub(crate) async fn graphql_query<T: DeserializeOwned>(
        &self,
        query: &str,
        variables: &serde_json::Value,
    ) -> Result<T> {
        self.graphql(query, variables, false)
            .await
            .map(|(data, _)| data)
    }

    /// A GraphQL query, with the raw response's byte length so multi-page walks
    /// can enforce [`super::PAGES_BODY_LIMIT`]. Reads go straight out; see
    /// [`Self::graphql_mutation`].
    pub(crate) async fn graphql_query_counted<T: DeserializeOwned>(
        &self,
        query: &str,
        variables: &serde_json::Value,
    ) -> Result<(T, u64)> {
        self.graphql(query, variables, false).await
    }

    /// [`Self::graphql_query_counted`] for a query naming a field the server
    /// may not have: `None` when it says `field` is not in its schema (for
    /// example, `fullDatabaseId` on an older GitHub Enterprise Server), so the
    /// caller can ask another way.
    pub(crate) async fn graphql_query_unless_missing<T: DeserializeOwned>(
        &self,
        query: &str,
        field: &str,
        variables: &serde_json::Value,
    ) -> Result<Option<(T, u64)>> {
        match self
            .graphql_inner(query, variables, false, Some(field))
            .await?
        {
            GraphqlOutcome::Data(data, size) => Ok(Some((data, size))),
            GraphqlOutcome::MissingField => Ok(None),
        }
    }

    /// A GraphQL mutation, which is a write: one at a time, with the gap.
    pub(crate) async fn graphql_mutation<T: DeserializeOwned>(
        &self,
        query: &str,
        variables: &serde_json::Value,
    ) -> Result<T> {
        self.graphql(query, variables, true)
            .await
            .map(|(data, _)| data)
    }

    async fn graphql<T: DeserializeOwned>(
        &self,
        query: &str,
        variables: &serde_json::Value,
        write: bool,
    ) -> Result<(T, u64)> {
        match self.graphql_inner(query, variables, write, None).await? {
            GraphqlOutcome::Data(data, size) => Ok((data, size)),
            GraphqlOutcome::MissingField => Err(AppError::InternalError(
                "GraphQL query returned MissingField without a field fallback.".to_owned(),
            )),
        }
    }

    async fn graphql_inner<T: DeserializeOwned>(
        &self,
        query: &str,
        variables: &serde_json::Value,
        write: bool,
        missing_field: Option<&str>,
    ) -> Result<GraphqlOutcome<T>> {
        let url = self.graphql_url()?;
        let body = serde_json::json!({ "query": query, "variables": variables });
        let mut limited = 0u32;
        loop {
            let mut call = self.write_call(Method::POST, url.clone(), &body)?;
            call.write = write;
            let response = self.execute(&call).await?;
            let headers = response.headers().clone();
            let (envelope, size): (GraphqlEnvelope<T>, u64) =
                self.read_json_counted(response).await?;
            if let Some(error) = envelope.errors.first() {
                if error.kind.as_deref() == Some("RATE_LIMITED") {
                    // GraphQL says it with a 200 and an error, but sends the
                    // same headers a 429 would, so the wait is read the same
                    // way. Nothing was done, so a short wait is waited out and
                    // the request goes again, even a mutation.
                    let wait = rate_limit_wait(
                        StatusCode::TOO_MANY_REQUESTS,
                        &headers,
                        Some(error.message.as_str()),
                    )
                    .unwrap_or(DEFAULT_RATE_LIMIT_WAIT);
                    self.block_for(wait);
                    if limited < MAX_RATE_LIMIT_RETRIES && wait <= self.pacing.max_wait {
                        limited += 1;
                        continue;
                    }
                    return Err(RateLimited {
                        kind: self.kind,
                        retry_after: Some(wait),
                    }
                    .into());
                }
                if missing_field
                    .is_some_and(|field| is_missing_field_error(&envelope.errors, field))
                {
                    return Ok(GraphqlOutcome::MissingField);
                }
                return Err(self.graphql_error(error));
            }
            let data = envelope.data.ok_or_else(|| {
                AppError::Parsing(format!(
                    "{} answered without the data Lattice asked for",
                    self.kind.display_name()
                ))
            })?;
            return Ok(GraphqlOutcome::Data(data, size));
        }
    }

    fn graphql_error(&self, error: &GraphqlError) -> AppError {
        let said = clean(&error.message);
        match error.kind.as_deref() {
            Some("NOT_FOUND") => self.status_error(StatusCode::NOT_FOUND, Some(&said), false),
            Some("FORBIDDEN" | "INSUFFICIENT_SCOPES") => {
                self.status_error(StatusCode::FORBIDDEN, Some(&said), false)
            }
            _ => AppError::Other(format!(
                "{} couldn't do that: {said}",
                self.kind.display_name()
            )),
        }
    }
}

enum GraphqlOutcome<T> {
    /// The answer, and how many bytes it was.
    Data(T, u64),
    MissingField,
}

#[derive(Deserialize)]
struct GraphqlEnvelope<T> {
    data: Option<T>,
    #[serde(default)]
    errors: Vec<GraphqlError>,
}

#[derive(Deserialize)]
struct GraphqlError {
    #[serde(default)]
    message: String,
    #[serde(default, rename = "type")]
    kind: Option<String>,
    #[serde(default)]
    extensions: Option<serde_json::Value>,
}

/// Whether `errors` contains a GraphQL schema validation error indicating that
/// `field` does not exist on the server's schema.
fn is_missing_field_error(errors: &[GraphqlError], field: &str) -> bool {
    errors.iter().any(|error| {
        if matches!(
            error.kind.as_deref(),
            Some("NOT_FOUND" | "FORBIDDEN" | "INSUFFICIENT_SCOPES" | "RATE_LIMITED")
        ) {
            return false;
        }
        if let Some(extensions) = error
            .extensions
            .as_ref()
            .and_then(serde_json::Value::as_object)
        {
            let is_undefined = extensions
                .get("code")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|code| code.eq_ignore_ascii_case("undefinedField"));
            if is_undefined {
                // The error names the field it is about, so its words are not
                // searched for another.
                if let Some(name) = extensions
                    .get("fieldName")
                    .and_then(serde_json::Value::as_str)
                {
                    return name == field;
                }
                if error.message.contains(field) {
                    return true;
                }
            }
        }
        let message = error.message.to_ascii_lowercase();
        let needle = field.to_ascii_lowercase();
        message.contains(&needle)
            && (message.contains("doesn't exist")
                || message.contains("does not exist")
                || message.contains("cannot query field")
                || message.contains("unknown field"))
    })
}
