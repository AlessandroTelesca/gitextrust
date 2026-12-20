//! Compact object id.

use std::fmt;
use std::str::FromStr;

const HEX: &[u8; 16] = b"0123456789abcdef";

/// A 20-byte SHA-1 object id.
///
/// Port of `GitExtensions.Extensibility.Git.ObjectId` (SHA-1 part only). SHA-256 repositories
/// (`extensions.objectFormat = sha256`, 64 hex digits) are **not supported yet**: parsing a
/// 64-digit id fails.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct ObjectId([u8; 20]);

impl ObjectId {
    /// Number of hex characters in the text form.
    pub const HEX_LEN: usize = 40;
    /// The all-zero id (no object).
    pub const ZERO: ObjectId = ObjectId([0; 20]);

    /// Wraps raw bytes.
    pub const fn from_bytes(bytes: [u8; 20]) -> Self {
        ObjectId(bytes)
    }

    /// The raw bytes.
    pub const fn as_bytes(&self) -> &[u8; 20] {
        &self.0
    }

    /// `true` for the all-zero id.
    pub fn is_zero(&self) -> bool {
        self.0 == [0; 20]
    }

    /// Parses exactly 40 hex digits (either case). Returns `None` for any other input.
    pub fn from_hex(hex: &[u8]) -> Option<ObjectId> {
        if hex.len() != Self::HEX_LEN {
            return None;
        }
        let mut out = [0u8; 20];
        for (i, pair) in hex.as_chunks::<2>().0.iter().enumerate() {
            let hi = hex_val(pair[0])?;
            let lo = hex_val(pair[1])?;
            out[i] = (hi << 4) | lo;
        }
        Some(ObjectId(out))
    }

    /// The 40 lowercase hex digits as ASCII bytes, without allocating.
    pub fn to_hex_bytes(&self) -> [u8; 40] {
        let mut out = [0u8; 40];
        for (i, b) in self.0.iter().enumerate() {
            out[2 * i] = HEX[(b >> 4) as usize];
            out[2 * i + 1] = HEX[(b & 15) as usize];
        }
        out
    }

    /// The 40 lowercase hex digits.
    pub fn to_hex(&self) -> String {
        let bytes = self.to_hex_bytes();
        // The bytes are ASCII by construction.
        String::from_utf8_lossy(&bytes).into_owned()
    }

    /// The first `len` (at most 40) hex digits, e.g. for display. `len` is clamped.
    pub fn short(&self, len: usize) -> String {
        let mut s = self.to_hex();
        s.truncate(len.min(Self::HEX_LEN));
        s
    }
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

impl fmt::Display for ObjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl fmt::Debug for ObjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ObjectId({})", self.to_hex())
    }
}

/// Error from [`ObjectId::from_str`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseObjectIdError;

impl fmt::Display for ParseObjectIdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("expected 40 hex digits")
    }
}

impl std::error::Error for ParseObjectIdError {}

impl FromStr for ObjectId {
    type Err = ParseObjectIdError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        ObjectId::from_hex(s.as_bytes()).ok_or(ParseObjectIdError)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_roundtrip() {
        let s = "0123456789abcdef0123456789abcdef01234567";
        let id: ObjectId = s.parse().unwrap();
        assert_eq!(id.to_string(), s);
        assert_eq!(id.short(7), "0123456");
        assert!(!id.is_zero());
        assert_eq!(ObjectId::from_hex(s.to_uppercase().as_bytes()), Some(id));
    }

    #[test]
    fn rejects_bad_input() {
        assert!(ObjectId::from_hex(b"abc").is_none());
        assert!(ObjectId::from_hex(&[b'g'; 40]).is_none());
        assert!(
            ObjectId::from_hex(&[b'a'; 64]).is_none(),
            "sha256 unsupported"
        );
        assert!(ObjectId::ZERO.is_zero());
    }
}
