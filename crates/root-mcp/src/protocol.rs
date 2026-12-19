//! MCP protocol constants and version negotiation.
//!
//! Handshake revisions answer `initialize`. The modern revision carries its
//! version on every request in `_meta`.

use serde_json::Value;

/// Oldest handshake revision. `root mcp status` still reports this baseline.
pub const PROTOCOL_VERSION: &str = "2024-11-05";
pub const SERVER_NAME: &str = "root";
pub const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Handshake revisions, oldest to newest. `initialize` echoes one of these.
pub const HANDSHAKE_PROTOCOL_VERSIONS: &[&str] =
    &["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"];

/// Latest handshake revision. Unknown `initialize` requests counter-offer this.
pub const LATEST_HANDSHAKE_PROTOCOL_VERSION: &str = "2025-11-25";

/// Per-request revisions. There is no `initialize` handshake.
pub const MODERN_PROTOCOL_VERSIONS: &[&str] = &["2026-07-28"];

pub const MODERN_PROTOCOL_VERSION: &str = "2026-07-28";

/// Every revision this server can speak, handshake then modern.
pub const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &[
    "2024-11-05",
    "2025-03-26",
    "2025-06-18",
    "2025-11-25",
    "2026-07-28",
];

pub const META_PROTOCOL_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
pub const META_CLIENT_INFO: &str = "io.modelcontextprotocol/clientInfo";

/// Outcome of comparing a client version with the revisions Root implements.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Negotiation {
    /// The client asked for a revision this server implements.
    Accepted(&'static str),
    /// Legacy `initialize` counter-offer. The client disconnects if it cannot speak it.
    CounterOffer(&'static str),
    /// Modern request for a revision this server will not speak.
    Unsupported { requested: String },
}

/// `initialize` omitted `protocolVersion`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MissingProtocolVersion;

pub fn is_handshake_version(version: &str) -> bool {
    HANDSHAKE_PROTOCOL_VERSIONS.contains(&version)
}

pub fn is_modern_version(version: &str) -> bool {
    MODERN_PROTOCOL_VERSIONS.contains(&version)
}

/// Negotiate an `initialize` handshake.
///
/// A supported handshake revision is echoed. Any other requested revision,
/// including the modern revision, is a counter-offer of the latest handshake
/// revision. A missing `protocolVersion` is invalid.
pub fn negotiate_initialize(
    requested: Option<&str>,
) -> Result<Negotiation, MissingProtocolVersion> {
    let Some(requested) = requested else {
        return Err(MissingProtocolVersion);
    };
    if let Some(version) = HANDSHAKE_PROTOCOL_VERSIONS
        .iter()
        .copied()
        .find(|version| *version == requested)
    {
        return Ok(Negotiation::Accepted(version));
    }
    Ok(Negotiation::CounterOffer(LATEST_HANDSHAKE_PROTOCOL_VERSION))
}

/// Negotiate a modern per-request protocol version.
pub fn negotiate_modern(requested: &str) -> Negotiation {
    if let Some(version) = MODERN_PROTOCOL_VERSIONS
        .iter()
        .copied()
        .find(|version| *version == requested)
    {
        Negotiation::Accepted(version)
    } else {
        Negotiation::Unsupported {
            requested: requested.to_string(),
        }
    }
}

/// `params._meta["io.modelcontextprotocol/protocolVersion"]`, when it is a string.
pub fn meta_protocol_version(params: &Value) -> Option<&str> {
    params
        .get("_meta")
        .and_then(Value::as_object)
        .and_then(|meta| meta.get(META_PROTOCOL_VERSION))
        .and_then(Value::as_str)
}

pub fn message_meta_protocol_version(message: &Value) -> Option<&str> {
    message.get("params").and_then(meta_protocol_version)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supported_lists_are_handshake_then_modern() {
        let mut combined = HANDSHAKE_PROTOCOL_VERSIONS.to_vec();
        combined.extend_from_slice(MODERN_PROTOCOL_VERSIONS);
        assert_eq!(combined, SUPPORTED_PROTOCOL_VERSIONS);
        assert_eq!(
            LATEST_HANDSHAKE_PROTOCOL_VERSION,
            *HANDSHAKE_PROTOCOL_VERSIONS.last().unwrap()
        );
    }

    #[test]
    fn handshake_versions_are_echoed() {
        for version in HANDSHAKE_PROTOCOL_VERSIONS {
            assert_eq!(
                negotiate_initialize(Some(version)).unwrap(),
                Negotiation::Accepted(version)
            );
        }
    }

    #[test]
    fn unknown_and_modern_initialize_counter_offer_latest_handshake() {
        for requested in ["2099-01-01", "2026-07-28", "1.0.0"] {
            assert_eq!(
                negotiate_initialize(Some(requested)).unwrap(),
                Negotiation::CounterOffer(LATEST_HANDSHAKE_PROTOCOL_VERSION)
            );
        }
    }

    #[test]
    fn missing_initialize_version_is_rejected() {
        assert_eq!(
            negotiate_initialize(None).unwrap_err(),
            MissingProtocolVersion
        );
    }

    #[test]
    fn modern_version_is_accepted_and_other_versions_are_unsupported() {
        assert_eq!(
            negotiate_modern(MODERN_PROTOCOL_VERSION),
            Negotiation::Accepted(MODERN_PROTOCOL_VERSION)
        );
        assert_eq!(
            negotiate_modern("2025-11-25"),
            Negotiation::Unsupported {
                requested: "2025-11-25".to_string()
            }
        );
        assert_eq!(
            negotiate_modern("1900-01-01"),
            Negotiation::Unsupported {
                requested: "1900-01-01".to_string()
            }
        );
    }
}
