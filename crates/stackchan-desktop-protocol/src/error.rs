//! Typed errors for the desktop protocol.

use alloc::string::String;

use thiserror::Error;

/// Errors surfaced by [`crate::parse_inbound`] and the framing
/// helpers in [`crate::frame`]. Outbound builders are infallible —
/// the type system carries the schema.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ProtoError {
    /// The byte slice was not valid UTF-8.
    #[error("invalid utf-8")]
    InvalidUtf8,

    /// The input was not a well-formed JSON object literal (missing
    /// brace, unbalanced quotes, dangling escape, etc.).
    #[error("malformed json: {0}")]
    MalformedJson(&'static str),

    /// The structure parsed, but a required field for the inferred
    /// message kind was missing.
    #[error("missing required field `{0}`")]
    MissingField(&'static str),

    /// A field's value had the wrong shape (string where an integer
    /// was expected, etc.).
    #[error("bad value for `{field}`: {reason}")]
    BadValue {
        /// JSON key whose value was rejected.
        field: &'static str,
        /// Human-readable reason.
        reason: &'static str,
    },

    /// The message could not be classified as any known kind. The
    /// payload (a short slice of the input) is included for debug.
    #[error("unknown message kind: {0}")]
    UnknownKind(String),

    /// A folder-push chunk's base64 payload could not be decoded.
    #[error("invalid base64 in chunk payload")]
    InvalidBase64,
}

/// Reasons a name does not fit the FAT 8.3 form. See
/// [`crate::check_short_name`].
#[derive(Debug, Clone, Copy, Error, PartialEq, Eq)]
pub enum ShortNameError {
    /// A character that a FAT short name cannot hold.
    #[error("illegal filename character")]
    IllegalCharacter,

    /// More than 8 characters before the period, or more than 3 after
    /// it.
    #[error("name longer than 8.3")]
    TooLong,

    /// A period at the start of the name, or more than one period.
    #[error("misplaced period in name")]
    MisplacedPeriod,
}
