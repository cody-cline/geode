//! Share codes: short enough to read aloud, useless to a guesser.
//!
//! Used for **server** shares. A personal pack is a file you hand over
//! directly, so it needs no code; a server hands its setup to players who are
//! not standing next to it, and they need something to type.
//!
//! A code is what somebody types or pastes into Geode to fetch a pack. It has
//! to survive being read out over voice chat, retyped from a phone screen, and
//! copied out of a Discord message that helpfully capitalised it — so the
//! alphabet is Crockford's Base32, which drops `I`, `L`, `O` and `U`, treats
//! `I`/`l` as `1` and `O` as `0`, and ignores case and hyphens.
//!
//! The code is generated on the machine sharing the pack and handed to players
//! inside a `geode://join` link. It is both what picks one server out of the
//! several a machine may share and the secret that lets a player download that
//! server's pack, so it is compared in constant time wherever it is checked.

use serde::{Deserialize, Serialize};

/// Crockford's alphabet: no I, L, O or U, so nothing reads as something else.
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// Ten characters, fifty bits.
///
/// Enough that guessing is hopeless — a million tries a second would need
/// eighteen years for an even chance — and short enough to say out loud.
const LENGTH: usize = 10;


/// What `GEODE` becomes once normalised — `O` is not in the alphabet and maps
/// to zero. Written out rather than computed so the surprise is visible.
const PREFIX: &str = "GE0DE";

/// Only ever [`LENGTH`] characters of [`ALPHABET`], wherever it came from:
/// made here, typed, or read back off a disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Code(String);

impl Code {
    /// A fresh code, from the operating system's randomness.
    pub fn generate() -> Self {
        let mut bytes = [0u8; LENGTH];
        getrandom::fill(&mut bytes).expect("the OS always has randomness");
        Self(
            bytes
                .iter()
                .map(|b| ALPHABET[(*b % 32) as usize] as char)
                .collect(),
        )
    }

    /// Read a code somebody typed, however they typed it.
    ///
    /// Accepts the `GEODE-` prefix or not, any hyphens or spaces anywhere, any
    /// case, and the characters Crockford says stand in for others. Returns
    /// `None` when what is left is not a code at all, rather than guessing.
    pub fn parse(input: &str) -> Option<Self> {
        let mut out = String::with_capacity(LENGTH + PREFIX.len());
        for c in input.chars() {
            let upper = c.to_ascii_uppercase();
            let mapped = match upper {
                '-' | ' ' | '_' => continue,
                // Crockford's confusables, which is the whole point of the
                // alphabet: someone reading a code aloud says "oh", not "zero".
                'O' => '0',
                'I' | 'L' => '1',
                'U' => continue, // never emitted; treat as noise rather than fail
                other => other,
            };
            // Not `as u8`, which keeps the low byte of whatever it is given and
            // so reads `İ`, U+0130, as `0`.
            if !u8::try_from(mapped).is_ok_and(|byte| ALPHABET.contains(&byte)) {
                // A stray letter means this is not a code — a URL, say.
                return None;
            }
            out.push(mapped);
            // Bounded so a pasted novel cannot make this work forever. The
            // allowance is the code plus the prefix people paste with it.
            if out.len() > LENGTH + PREFIX.len() {
                return None;
            }
        }
        // "GEODE" is a prefix people will paste, and every one of its letters
        // is also a valid code character — `O` normalises to `0`, giving
        // `GE0DE`. So it is stripped only when what remains is a whole code,
        // never when it might be the start of one.
        if out.len() == LENGTH + PREFIX.len() && out.starts_with(PREFIX) {
            out = out[PREFIX.len()..].to_string();
        }
        (out.len() == LENGTH).then_some(Self(out))
    }

    /// How it should be shown: `GEODE-XXXXX-XXXXX`.
    pub fn display(&self) -> String {
        format!("GEODE-{}-{}", &self.0[..5], &self.0[5..])
    }

    /// The bare characters, without decoration.
    pub fn raw(&self) -> &str {
        &self.0
    }

    /// Whether `other` is this code, without leaking where they first differ.
    ///
    /// The code is a secret checked against whatever a stranger on the internet
    /// sends, so the comparison must take the same time however much of a guess
    /// was right.
    pub fn matches(&self, other: &str) -> bool {
        let Some(other) = Code::parse(other) else {
            return false;
        };
        let (a, b) = (self.0.as_bytes(), other.0.as_bytes());
        // Both are exactly LENGTH bytes once parsed, so only content can differ.
        a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
    }
}

/// Through [`Code::parse`], because a stored code is not always one Geode wrote
/// here: `share.json` can be edited by hand, and a moved server's comes from
/// the other machine. A file holding anything else is reported as unreadable,
/// the way any other damaged one is.
impl<'de> Deserialize<'de> for Code {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Code::parse(&text).ok_or_else(|| serde::de::Error::custom("not a share password"))
    }
}

impl std::fmt::Display for Code {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.display())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_generated_code_round_trips_through_its_own_display() {
        for _ in 0..200 {
            let code = Code::generate();
            assert_eq!(code.raw().len(), LENGTH);
            assert_eq!(Code::parse(&code.display()).as_ref(), Some(&code));
        }
    }

    /// The whole reason for this alphabet. Somebody reading a code aloud says
    /// "oh" for zero and "eye" for one, and somebody retyping it from a phone
    /// gets the case wrong. All of that has to land on the same code.
    #[test]
    fn the_ways_people_mistype_a_code_all_land_on_the_same_one() {
        let canonical = Code::parse("GEODE-K3VB0-1NQ7Z").unwrap();
        for variant in [
            "geode-k3vb0-1nq7z",       // lower case
            "K3VB01NQ7Z",              // no prefix, no hyphens
            "k3vb0 1nq7z",             // spaces instead
            "GEODE-K3VBO-INQ7Z",       // O for zero, I for one
            "GEODE-k3vbO-lnq7z",       // l for one, mixed case
            "  GEODE-K3VB0-1NQ7Z  ",   // pasted with whitespace
        ] {
            assert_eq!(
                Code::parse(variant).as_ref(),
                Some(&canonical),
                "{variant:?} should read as the same code"
            );
        }
    }

    #[test]
    fn something_that_is_not_a_code_is_refused_rather_than_guessed_at() {
        for junk in [
            "",
            "GEODE-",
            "K3VB0",                        // too short
            "K3VB01NQ7ZEXTRA",              // too long
            "https://example.com/pack.zip", // a URL someone pasted
            "K3VB0-1NQ7!",                  // punctuation
            // Ten bytes each, of letters whose low byte alone is a code
            // character: `İ` is U+0130 and `0` is 0x30.
            "\u{130}\u{130}\u{130}\u{130}\u{130}",
            "\u{141}\u{141}\u{141}\u{141}\u{141}",
            "K3VB01NQ\u{130}",
        ] {
            assert!(Code::parse(junk).is_none(), "{junk:?} should not parse");
        }
    }

    /// A code read off a disk answers to the same rules as one somebody typed.
    /// `share.json` can be edited by hand, and a moved server's arrives written
    /// by the machine it came from — and [`Code::display`] cuts a code in two,
    /// which on anything shorter ends the whole app rather than the one screen.
    #[test]
    fn a_stored_code_that_is_not_one_is_refused_when_it_is_read() {
        for stored in ["", "ABC", "K3VB01NQ7ZEXTRA", "\u{130}\u{130}\u{130}\u{130}\u{130}"] {
            let json = serde_json::to_string(stored).unwrap();
            let read = serde_json::from_str::<Code>(&json);
            assert!(read.is_err(), "{json} was taken for a code: {read:?}");
        }

        // And what Geode writes still reads back as what it wrote.
        let code = Code::generate();
        let json = serde_json::to_string(&code).unwrap();
        assert_eq!(json, format!("\"{}\"", code.raw()));
        assert_eq!(serde_json::from_str::<Code>(&json).unwrap(), code);
    }

    /// A code is checked against whatever a player's Geode sends, which is
    /// the code as it was pasted or typed — so matching accepts every form
    /// parsing does, and nothing a character away.
    #[test]
    fn a_code_matches_itself_however_it_was_typed_and_nothing_else() {
        let code = Code::parse("GEODE-K3VB0-1NQ7Z").unwrap();
        for typed in ["GEODE-K3VB0-1NQ7Z", "k3vb01nq7z", "K3VBO-INQ7Z", code.raw()] {
            assert!(code.matches(typed), "{typed} should match");
        }
        for wrong in ["GEODE-K3VB0-1NQ70", "", "K3VB01NQ7", "not a code at all"] {
            assert!(!code.matches(wrong), "{wrong:?} must not match");
        }
    }

    /// Codes are what stands between a stranger and somebody's pack, so the
    /// generator must not be quietly producing a handful of values.
    #[test]
    fn generated_codes_do_not_repeat() {
        let seen: std::collections::HashSet<String> = (0..2000)
            .map(|_| Code::generate().raw().to_string())
            .collect();
        assert_eq!(seen.len(), 2000, "a collision in 2000 draws means a broken generator");
    }
}
