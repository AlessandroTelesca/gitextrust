//! A compact object id, for callers that do not bring their own id type.
//!
//! [`crate::RevisionGraph`] is generic over any `Copy + Eq + Hash` id, so this type is optional.

use std::fmt;
use std::hash::{Hash, Hasher};

/// A git object id: 20 bytes (SHA-1) or 32 bytes (SHA-256).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct ObjectId {
    /// The id; a 20-byte one is followed by zeros.
    bytes: [u8; 32],
    len: u8,
}

impl ObjectId {
    /// The id GitExtensions uses for the working tree pseudo revision (`0x11` repeated).
    pub const WORK_TREE: ObjectId = ObjectId::from_bytes([0x11; 20]);
    /// The id GitExtensions uses for the index pseudo revision (`0x22` repeated).
    pub const INDEX: ObjectId = ObjectId::from_bytes([0x22; 20]);
    /// The id GitExtensions uses for the combined diff pseudo revision (`0x33` repeated).
    pub const COMBINED_DIFF: ObjectId = ObjectId::from_bytes([0x33; 20]);

    /// Wraps the raw bytes of a SHA-1 id.
    pub const fn from_bytes(sha1: [u8; 20]) -> ObjectId {
        let mut bytes = [0u8; 32];
        let mut i = 0;
        while i < sha1.len() {
            bytes[i] = sha1[i];
            i += 1;
        }
        ObjectId { bytes, len: 20 }
    }

    /// Parses 40 or 64 hexadecimal characters (either case).
    pub fn from_hex(hex: &str) -> Option<ObjectId> {
        let hex = hex.as_bytes();
        let len = match hex.len() {
            40 => 20,
            64 => 32,
            _ => return None,
        };
        let mut bytes = [0u8; 32];
        for (byte, pair) in bytes.iter_mut().zip(hex.as_chunks::<2>().0) {
            *byte = (nibble(pair[0])? << 4) | nibble(pair[1])?;
        }
        Some(ObjectId { bytes, len })
    }

    /// The raw bytes, 20 or 32 of them.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..usize::from(self.len)]
    }

    /// The 40 or 64 character lower-case hexadecimal form.
    pub fn to_hex(&self) -> String {
        let mut s = String::with_capacity(2 * usize::from(self.len));
        for b in self.as_bytes() {
            s.push(char::from_digit(u32::from(b >> 4), 16).unwrap_or('0'));
            s.push(char::from_digit(u32::from(b & 0xf), 16).unwrap_or('0'));
        }
        s
    }

    /// The first 8 hexadecimal characters.
    pub fn short(&self) -> String {
        self.to_hex()[..8].to_owned()
    }

    /// Whether this is one of the pseudo ids GitExtensions uses for the working tree, the index
    /// and the combined diff (`0x11`, `0x22` or `0x33` repeated across 20 bytes).
    pub fn is_artificial(&self) -> bool {
        [Self::WORK_TREE, Self::INDEX, Self::COMBINED_DIFF].contains(self)
    }
}

impl Default for ObjectId {
    /// The all-zero SHA-1 id.
    fn default() -> Self {
        ObjectId::from_bytes([0; 20])
    }
}

/// As the bytes that count, like a plain byte array of that length.
impl Hash for ObjectId {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_bytes().hash(state);
    }
}

fn nibble(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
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
        write!(f, "ObjectId({})", self.short())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_round_trip_and_artificial() {
        let sha1 = "a48da1aba59a65b2a7f0df7e3512817caf16819f";
        let sha256 = "a48da1aba59a65b2a7f0df7e3512817caf16819fa48da1aba59a65b2a7f0df7e";
        for hex in [sha1, sha256] {
            let id = ObjectId::from_hex(hex).unwrap();
            assert_eq!(id.to_hex(), hex);
            assert_eq!(id.short(), "a48da1ab");
            assert!(!id.is_artificial());
        }
        assert!(ObjectId::WORK_TREE.is_artificial());
        assert!(ObjectId::INDEX.is_artificial());
        assert!(ObjectId::COMBINED_DIFF.is_artificial());
        assert!(!ObjectId::from_hex(&"1".repeat(64)).unwrap().is_artificial());
        assert!(ObjectId::from_hex("zz").is_none());
    }
}
