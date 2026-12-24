//! Compact object id of a SHA-1 or a SHA-256 repository.

use std::fmt;
use std::hash::{Hash, Hasher};
use std::str::FromStr;

const HEX: &[u8; 16] = b"0123456789abcdef";

/// The hash a repository names its objects with (`extensions.objectFormat`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ObjectFormat {
    /// 40 hex digits.
    #[default]
    Sha1,
    /// 64 hex digits.
    Sha256,
}

impl ObjectFormat {
    /// What `git rev-parse --show-object-format` prints.
    pub fn from_name(name: &[u8]) -> Option<ObjectFormat> {
        match name {
            b"sha1" => Some(ObjectFormat::Sha1),
            b"sha256" => Some(ObjectFormat::Sha256),
            _ => None,
        }
    }

    /// Number of hex digits of a full object id.
    pub const fn hex_len(self) -> usize {
        match self {
            ObjectFormat::Sha1 => 40,
            ObjectFormat::Sha256 => 64,
        }
    }

    /// The tree with no entries, which git knows without it being stored.
    pub const fn empty_tree(self) -> ObjectId {
        match self {
            ObjectFormat::Sha1 => ObjectId::from_bytes([
                0x4b, 0x82, 0x5d, 0xc6, 0x42, 0xcb, 0x6e, 0xb9, 0xa0, 0x60, 0xe5, 0x4b, 0xf8, 0xd6,
                0x92, 0x88, 0xfb, 0xee, 0x49, 0x04,
            ]),
            ObjectFormat::Sha256 => ObjectId::from_sha256_bytes([
                0x6e, 0xf1, 0x9b, 0x41, 0x22, 0x5c, 0x53, 0x69, 0xf1, 0xc1, 0x04, 0xd4, 0x5d, 0x8d,
                0x85, 0xef, 0xa9, 0xb0, 0x57, 0xb5, 0x3b, 0x14, 0xb4, 0xb9, 0xb9, 0x39, 0xdd, 0x74,
                0xde, 0xcc, 0x53, 0x21,
            ]),
        }
    }
}

/// An object id: 20 bytes (SHA-1) or 32 bytes (SHA-256).
///
/// Port of `GitExtensions.Extensibility.Git.ObjectId`. Ids of different lengths are never equal;
/// ids of one repository order like their hex form.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct ObjectId {
    /// The id; a SHA-1 id is followed by zeros.
    bytes: [u8; 32],
    /// How many of [`bytes`](Self::bytes) count: 20 or 32.
    len: u8,
}

impl ObjectId {
    /// Number of hex characters of the longest text form.
    pub const MAX_HEX_LEN: usize = 64;
    /// The all-zero SHA-1 id (no object). To ask whether an id of either kind is all zeros, use
    /// [`is_zero`](Self::is_zero).
    pub const ZERO: ObjectId = ObjectId::from_bytes([0; 20]);

    /// Wraps the raw bytes of a SHA-1 id.
    pub const fn from_bytes(sha1: [u8; 20]) -> Self {
        let mut bytes = [0u8; 32];
        let mut i = 0;
        while i < sha1.len() {
            bytes[i] = sha1[i];
            i += 1;
        }
        ObjectId { bytes, len: 20 }
    }

    /// Wraps the raw bytes of a SHA-256 id.
    pub const fn from_sha256_bytes(bytes: [u8; 32]) -> Self {
        ObjectId { bytes, len: 32 }
    }

    /// The raw bytes, 20 or 32 of them.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..usize::from(self.len)]
    }

    /// Which hash the id is of.
    pub fn format(&self) -> ObjectFormat {
        match self.len {
            32 => ObjectFormat::Sha256,
            _ => ObjectFormat::Sha1,
        }
    }

    /// Number of hex characters in the text form: 40 or 64.
    pub fn hex_len(&self) -> usize {
        self.format().hex_len()
    }

    /// `true` for an all-zero id.
    pub fn is_zero(&self) -> bool {
        self.bytes == [0; 32]
    }

    /// Parses exactly 40 or 64 hex digits (either case). Returns `None` for any other input.
    pub fn from_hex(hex: &[u8]) -> Option<ObjectId> {
        let len = match hex.len() {
            40 => 20,
            64 => 32,
            _ => return None,
        };
        let mut bytes = [0u8; 32];
        for (out, pair) in bytes.iter_mut().zip(hex.as_chunks::<2>().0) {
            let hi = hex_val(pair[0])?;
            let lo = hex_val(pair[1])?;
            *out = (hi << 4) | lo;
        }
        Some(ObjectId { bytes, len })
    }

    /// The lowercase hex digits as ASCII, in the first [`hex_len`](Self::hex_len) bytes.
    fn hex_buffer(&self) -> [u8; Self::MAX_HEX_LEN] {
        let mut out = [b'0'; Self::MAX_HEX_LEN];
        for (pair, b) in out.as_chunks_mut::<2>().0.iter_mut().zip(self.bytes) {
            *pair = [HEX[usize::from(b >> 4)], HEX[usize::from(b & 15)]];
        }
        out
    }

    /// The 40 or 64 lowercase hex digits.
    pub fn to_hex(&self) -> String {
        // The bytes are ASCII by construction.
        String::from_utf8_lossy(&self.hex_buffer()[..self.hex_len()]).into_owned()
    }

    /// The first `len` hex digits, e.g. for display. `len` is clamped to
    /// [`hex_len`](Self::hex_len).
    pub fn short(&self, len: usize) -> String {
        let mut s = self.to_hex();
        s.truncate(len.min(self.hex_len()));
        s
    }
}

impl Default for ObjectId {
    fn default() -> Self {
        ObjectId::ZERO
    }
}

/// As the bytes that count, so the lane colours of the graph, which are derived from this hash,
/// are those a plain 20-byte id gives.
impl Hash for ObjectId {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_bytes().hash(state);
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
        // Without a `String`: ids are formatted in loops.
        let hex = self.hex_buffer();
        f.write_str(std::str::from_utf8(&hex[..self.hex_len()]).map_err(|_| fmt::Error)?)
    }
}

impl fmt::Debug for ObjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ObjectId({self})")
    }
}

/// Error from [`ObjectId::from_str`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseObjectIdError;

impl fmt::Display for ParseObjectIdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("expected 40 or 64 hex digits")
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
    use std::hash::DefaultHasher;

    use super::*;

    const SHA1: &str = "0123456789abcdef0123456789abcdef01234567";
    const SHA256: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn hash_of(value: impl Hash) -> u64 {
        let mut h = DefaultHasher::new();
        value.hash(&mut h);
        h.finish()
    }

    #[test]
    fn hex_roundtrip() {
        for (s, format) in [(SHA1, ObjectFormat::Sha1), (SHA256, ObjectFormat::Sha256)] {
            let id: ObjectId = s.parse().unwrap();
            assert_eq!(id.to_string(), s);
            assert_eq!(id.to_hex(), s);
            assert_eq!(id.short(7), "0123456");
            assert_eq!(id.short(99), s);
            assert_eq!(id.format(), format);
            assert_eq!(id.hex_len(), s.len());
            assert_eq!(id.as_bytes().len(), s.len() / 2);
            assert!(!id.is_zero());
            assert_eq!(ObjectId::from_hex(s.to_uppercase().as_bytes()), Some(id));
        }
    }

    #[test]
    fn rejects_bad_input() {
        for len in [0, 3, 39, 41, 63, 65] {
            assert!(ObjectId::from_hex(&vec![b'a'; len]).is_none(), "{len}");
        }
        assert!(ObjectId::from_hex(&[b'g'; 40]).is_none());
        assert!(ObjectId::from_hex(&[b'g'; 64]).is_none());
    }

    #[test]
    fn the_two_kinds_differ() {
        let short = ObjectId::from_hex(&[b'0'; 40]).unwrap();
        let long = ObjectId::from_hex(&[b'0'; 64]).unwrap();
        assert!(short.is_zero() && long.is_zero());
        assert_eq!(short, ObjectId::ZERO);
        assert_eq!(short, ObjectId::default());
        assert_ne!(short, long);
        assert!(short < long);
    }

    #[test]
    fn hashes_as_its_bytes() {
        let id = ObjectId::from_bytes([7; 20]);
        assert_eq!(hash_of(id), hash_of([7u8; 20]));
        assert_ne!(hash_of(id), hash_of(ObjectId::from_sha256_bytes([7; 32])));
    }

    #[test]
    fn empty_trees() {
        for (format, hex) in [
            (
                ObjectFormat::Sha1,
                "4b825dc642cb6eb9a060e54bf8d69288fbee4904",
            ),
            (
                ObjectFormat::Sha256,
                "6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321",
            ),
        ] {
            assert_eq!(format.empty_tree().to_hex(), hex);
            assert_eq!(format.empty_tree().format(), format);
        }
    }
}
