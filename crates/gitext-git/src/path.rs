//! Paths as git prints them: raw bytes (with `-z`) or C-style quoted strings (patch headers and
//! blame). Repository paths are returned as [`PathBuf`]s relative to the work tree root, with the
//! bytes unchanged, so non-UTF-8 names can be passed back to git.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

/// A path from the raw bytes git wrote.
pub(crate) fn from_bytes(bytes: &[u8]) -> PathBuf {
    PathBuf::from(OsStr::from_bytes(bytes))
}

/// Reads a C-style quoted string (`core.quotepath`, `quote_c_style` in git) at the start of
/// `input`, which must begin with `"`. Returns the unquoted bytes and the number of input bytes
/// consumed (closing quote included), or `None` if the string is not terminated or has a bad
/// escape. Port of `GitModule.UnescapeOctalCodePoints`, extended to all of git's escapes.
pub(crate) fn unquote(input: &[u8]) -> Option<(Vec<u8>, usize)> {
    if input.first() != Some(&b'"') {
        return None;
    }
    let mut out = Vec::with_capacity(input.len());
    let mut i = 1;
    loop {
        match *input.get(i)? {
            b'"' => return Some((out, i + 1)),
            b'\\' => {
                i += 1;
                let c = *input.get(i)?;
                out.push(match c {
                    b'a' => 0x07,
                    b'b' => 0x08,
                    b'f' => 0x0c,
                    b'n' => b'\n',
                    b'r' => b'\r',
                    b't' => b'\t',
                    b'v' => 0x0b,
                    b'"' | b'\\' => c,
                    b'0'..=b'3' => {
                        let digit = |d: u8| (b'0'..=b'7').contains(&d).then(|| d - b'0');
                        let hi = c - b'0';
                        let mid = digit(*input.get(i + 1)?)?;
                        let lo = digit(*input.get(i + 2)?)?;
                        i += 2;
                        (hi << 6) | (mid << 3) | lo
                    }
                    _ => return None,
                });
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
}

/// `token` unquoted if it is a quoted string, otherwise as is.
pub(crate) fn unquoted(token: &[u8]) -> Vec<u8> {
    match unquote(token) {
        Some((bytes, _)) => bytes,
        None => token.to_vec(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The valid cases of `GitModuleTests.UnescapeOctalCodePoints_handles_octal_codes`.
    #[test]
    fn unquotes_octal_code_points_and_escapes() {
        assert_eq!(
            unquoted(br#""\353\221\220\353\213\244.txt""#),
            "두다.txt".as_bytes()
        );
        assert_eq!(unquoted(b"Hello, World!"), b"Hello, World!");
        assert_eq!(unquoted(br#""a\tb\n\"c\\""#), b"a\tb\n\"c\\");
        assert_eq!(unquote(br#""x" rest"#), Some((b"x".to_vec(), 3)));
        // Invalid escapes and unterminated strings are left alone.
        assert_eq!(unquoted(br#""\777""#), br#""\777""#);
        assert!(unquote(b"\"open").is_none());
        assert!(unquote(b"\"open\\").is_none());
    }
}
