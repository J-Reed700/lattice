//! MCP protocol version negotiation (`2025-06-18`, `2025-03-26`, `2024-11-05`).

use http::HeaderMap;

/// Streamable HTTP protocol version header name.
pub const MCP_PROTOCOL_VERSION_HEADER: &str = "mcp-protocol-version";

/// MCP protocol revisions supported by `lattice-mcp`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ProtocolVersion {
    V2024_11_05,
    V2025_03_26,
    V2025_06_18,
}

impl ProtocolVersion {
    /// Latest protocol revision supported by this server.
    pub const LATEST: Self = Self::V2025_06_18;

    /// Wire string representation of this protocol revision.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::V2024_11_05 => "2024-11-05",
            Self::V2025_03_26 => "2025-03-26",
            Self::V2025_06_18 => "2025-06-18",
        }
    }

    /// Parses a wire protocol version string if supported.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "2024-11-05" => Some(Self::V2024_11_05),
            "2025-03-26" => Some(Self::V2025_03_26),
            "2025-06-18" => Some(Self::V2025_06_18),
            _ => None,
        }
    }

    /// Negotiates the protocol version for `initialize`: echoes the client's version
    /// when supported, otherwise returns [`Self::LATEST`].
    pub fn negotiate(requested: Option<&str>) -> Self {
        requested.and_then(Self::parse).unwrap_or(Self::LATEST)
    }

    /// Returns `true` when `structuredContent` is part of `CallToolResult` in this revision.
    pub const fn supports_structured_content(self) -> bool {
        matches!(self, Self::V2025_06_18)
    }
}

/// Extracts and validates the optional `MCP-Protocol-Version` HTTP header.
///
/// Per the MCP `2025-06-18` Streamable HTTP specification, when the header is
/// absent (as sent by `2025-03-26` clients predating the header), default to
/// [`ProtocolVersion::V2025_03_26`] for backward compatibility rather than
/// sending `2025-06-18`-only fields like `structuredContent`.
pub fn from_headers(headers: &HeaderMap) -> Result<ProtocolVersion, &'static str> {
    let mut values = headers.get_all(MCP_PROTOCOL_VERSION_HEADER).iter();
    let Some(first) = values.next() else {
        return Ok(ProtocolVersion::V2025_03_26);
    };
    if values.next().is_some() {
        return Err("multiple MCP-Protocol-Version headers are not permitted");
    }
    let raw = first
        .to_str()
        .map_err(|_| "invalid MCP-Protocol-Version header encoding")?;
    ProtocolVersion::parse(raw).ok_or("unsupported MCP-Protocol-Version")
}

#[cfg(test)]
mod tests {
    use http::HeaderValue;

    use super::*;

    #[test]
    fn negotiates_supported_versions_and_falls_back_to_latest() {
        assert_eq!(
            ProtocolVersion::negotiate(Some("2024-11-05")),
            ProtocolVersion::V2024_11_05
        );
        assert_eq!(
            ProtocolVersion::negotiate(Some("2025-03-26")),
            ProtocolVersion::V2025_03_26
        );
        assert_eq!(
            ProtocolVersion::negotiate(Some("2025-06-18")),
            ProtocolVersion::V2025_06_18
        );
        assert_eq!(
            ProtocolVersion::negotiate(Some("2099-01-01")),
            ProtocolVersion::V2025_06_18
        );
        assert_eq!(
            ProtocolVersion::negotiate(None),
            ProtocolVersion::V2025_06_18
        );
    }

    #[test]
    fn structured_content_only_for_2025_06_18() {
        assert!(!ProtocolVersion::V2024_11_05.supports_structured_content());
        assert!(!ProtocolVersion::V2025_03_26.supports_structured_content());
        assert!(ProtocolVersion::V2025_06_18.supports_structured_content());
    }

    #[test]
    fn parses_header_and_rejects_unsupported() {
        let mut headers = HeaderMap::new();
        assert_eq!(from_headers(&headers), Ok(ProtocolVersion::V2025_03_26));

        headers.insert(
            MCP_PROTOCOL_VERSION_HEADER,
            HeaderValue::from_static("2025-06-18"),
        );
        assert_eq!(from_headers(&headers), Ok(ProtocolVersion::V2025_06_18));

        headers.insert(
            MCP_PROTOCOL_VERSION_HEADER,
            HeaderValue::from_static("2024-11-05"),
        );
        assert_eq!(from_headers(&headers), Ok(ProtocolVersion::V2024_11_05));

        headers.insert(
            MCP_PROTOCOL_VERSION_HEADER,
            HeaderValue::from_static("1999-01-01"),
        );
        assert!(from_headers(&headers).is_err());
    }
}
