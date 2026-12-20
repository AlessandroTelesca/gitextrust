//! A compact 20-byte object id, for callers that do not bring their own id type.
//!
//! [`crate::RevisionGraph`] is generic over any `Copy + Eq + Hash` id, so this type is optional.

use std::fmt;

/// A 20-byte (SHA-1) git object id.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct ObjectId(pub [u8; 20]);

impl ObjectId {
    /// The id GitExtensions uses for the working tree pseudo revision (`0x11` repeated).
    pub const WORK_TREE: ObjectId = ObjectId([0x11; 20]);
    /// The id GitExtensions uses for the index pseudo revision (`0x22` repeated).
    pub const INDEX: ObjectId = ObjectId([0x22; 20]);
    /// The id GitExtensions uses for the combined diff pseudo revision (`0x33` repeated).
    pub const COMBINED_DIFF: ObjectId = ObjectId([0x33; 20]);

    /// Parses 40 hexadecimal characters (either case).
    pub fn from_hex(hex: &str) -> Option<ObjectId> {
        let bytes = hex.as_bytes();
        if bytes.len() != 40 {
            return None;
        }
        let mut id = [0u8; 20];
        for (i, byte) in id.iter_mut().enumerate() {
            *byte = (nibble(bytes[2 * i])? << 4) | nibble(bytes[2 * i + 1])?;
        }
        Some(ObjectId(id))
    }

    /// The 40 character lower-case hexadecimal form.
    pub fn to_hex(&self) -> String {
        let mut s = String::with_capacity(40);
        for b in self.0 {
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
    /// and the combined diff (`0x11`, `0x22` or `0x33` repeated across all 20 bytes).
    pub fn is_artificial(&self) -> bool {
        let first = self.0[0];
        matches!(first, 0x11 | 0x22 | 0x33) && self.0.iter().all(|&b| b == first)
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
        let id = ObjectId::from_hex("a48da1aba59a65b2a7f0df7e3512817caf16819f").unwrap();
        assert_eq!(id.to_hex(), "a48da1aba59a65b2a7f0df7e3512817caf16819f");
        assert_eq!(id.short(), "a48da1ab");
        assert!(!id.is_artificial());
        assert!(ObjectId::WORK_TREE.is_artificial());
        assert!(ObjectId::INDEX.is_artificial());
        assert!(ObjectId::COMBINED_DIFF.is_artificial());
        assert!(ObjectId::from_hex("zz").is_none());
    }
}
