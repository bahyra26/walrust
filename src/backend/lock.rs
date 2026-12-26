//! The password that opens the window. Only something to check it against is kept.
use ring::pbkdf2::{PBKDF2_HMAC_SHA256, derive, verify};
use ring::rand::{SecureRandom, SystemRandom};
use std::fmt::Write;
use std::num::NonZeroU32;

/// About a quarter of a second on a usual PC: nothing for a person, much for guessing.
const ROUNDS: u32 = 600_000;

fn hex(bytes: &[u8]) -> String {
    let mut out = String::new();
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    let pairs = text.as_bytes().chunks(2);
    pairs
        .map(|p| u8::from_str_radix(std::str::from_utf8(p).ok()?, 16).ok())
        .collect()
}

pub fn proof(word: &str) -> String {
    let mut salt = [0; 16];
    SystemRandom::new()
        .fill(&mut salt)
        .expect("Windows gives random numbers");
    let mut out = [0; 32];
    let rounds = NonZeroU32::new(ROUNDS).expect("not zero");
    derive(PBKDF2_HMAC_SHA256, rounds, &salt, word.as_bytes(), &mut out);
    format!("{ROUNDS}${}${}", hex(&salt), hex(&out))
}

pub fn fits(word: &str, proof: &str) -> bool {
    let parsed = || {
        let mut parts = proof.split('$');
        let rounds: NonZeroU32 = parts.next()?.parse().ok()?;
        Some((rounds, unhex(parts.next()?)?, unhex(parts.next()?)?))
    };
    parsed().is_some_and(|(rounds, salt, out)| {
        verify(PBKDF2_HMAC_SHA256, rounds, &salt, word.as_bytes(), &out).is_ok()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_right_password_fits_and_it_is_not_kept() {
        let kept = proof("anjing laut 7");
        assert!(fits("anjing laut 7", &kept));
        assert!(!fits("anjing laut 8", &kept) && !fits("", &kept));
        assert!(!kept.contains("anjing"));
        assert_ne!(kept, proof("anjing laut 7"), "salted");
        assert!(!fits("x", "rusak") && !fits("x", "0$00$00"));
    }
}
