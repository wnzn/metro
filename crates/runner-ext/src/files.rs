//! What the Files tab shares with every runner: the `files_v1` contract.
//!
//! A runner that announces `files_v1` (see [`crate::tasks::Features`]):
//!
//! - lists each entry with `modified` (seconds since the Unix epoch) when
//!   the file system knows it, and
//! - accepts `expected_sha256` in `workspace.write` arguments: the lowercase
//!   hex SHA-256 of the bytes the writer opened. If the target is missing or
//!   its bytes hash differently, nothing is written and the failure text
//!   contains [`CONFLICT_MARKER`]. Without `expected_sha256` the write is the
//!   plain `workspace.write` (create or replace).
//!
//! The marker is the only part of a runner failure the server looks at; it
//! never relays a runner's text.

use std::io::{self, Read};

use sha2::{Digest, Sha256};

/// Part of the failure text of a write whose expected hash didn't match.
pub const CONFLICT_MARKER: &str = "[metro:file_changed]";

/// The text a runner reports for a refused conflict check.
pub const CONFLICT_TEXT: &str =
    "[metro:file_changed] the file changed (or was removed) since it was opened";

/// Whether `s` is a lowercase hex SHA-256 digest.
pub fn valid_sha256(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(DIGITS[(b >> 4) as usize] as char);
        out.push(DIGITS[(b & 15) as usize] as char);
    }
    out
}

/// The lowercase hex SHA-256 of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// The lowercase hex SHA-256 of everything `r` yields.
pub fn sha256_reader(r: &mut impl Read) -> io::Result<String> {
    let mut h = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        match r.read(&mut buf) {
            Ok(0) => return Ok(hex(&h.finalize())),
            Ok(n) => h.update(&buf[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_match_the_known_digest() {
        let want = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(sha256_hex(b"abc"), want);
        assert_eq!(sha256_reader(&mut &b"abc"[..]).unwrap(), want);
        assert!(valid_sha256(want));
    }

    #[test]
    fn only_lowercase_hex_of_the_right_length_is_a_hash() {
        assert!(!valid_sha256(""));
        assert!(!valid_sha256(&"A".repeat(64)));
        assert!(!valid_sha256(&"a".repeat(63)));
        assert!(!valid_sha256(&"g".repeat(64)));
    }
}
