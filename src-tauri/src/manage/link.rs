//! The link that pairs a device with this computer, also drawn as a picture for
//! a phone to look at: `geode://manage?addr=…&addr=…&pin=…&code=…`.
//!
//! Read as strictly as a join link ([`crate::share::link`]) and by the same
//! rules for its parts, because it arrives the same ways.

use crate::error::{Error, Result};
use crate::share::link::{encode_value, is_plain, parse_address, Address, Pin, MAX_LEN, SCHEME};

/// Enough for a home address and an outside one, each in both kinds of IP.
const MAX_ADDRESSES: usize = 6;

/// What a device needs to reach this computer, know it, and be let in once.
#[derive(Clone, PartialEq, Eq)]
pub struct PairLink {
    /// `host:port`, in the order to try them. Home first.
    pub addresses: Vec<String>,
    /// The one certificate this computer shows.
    pub pin: Pin,
    pub code: PairCode,
}

/// The one-time code. 128 bits, so nobody types it and nobody guesses it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PairCode([u8; 16]);

impl PairCode {
    pub fn generate() -> Self {
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).expect("the OS always has randomness");
        Self(bytes)
    }

    pub fn to_hex(self) -> String {
        hex::encode(self.0)
    }

    pub fn from_hex(input: &str) -> Option<Self> {
        let mut bytes = [0u8; 16];
        hex::decode_to_slice(input, &mut bytes).ok()?;
        Some(Self(bytes))
    }

    /// Without saying, by how long it takes, how much of it was right.
    pub fn matches(self, other: Self) -> bool {
        self.0.iter().zip(other.0).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
    }
}

/// Says nothing, so that it cannot end up in a log.
impl std::fmt::Debug for PairLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PairLink({:?}, <redacted>)", self.addresses)
    }
}

/// Whether `input` is a link of this kind, well made or not.
pub fn is_one(input: &str) -> bool {
    let front = input.split_once('?').map_or(input, |(front, _)| front);
    let front = front.strip_suffix('/').unwrap_or(front);
    front.eq_ignore_ascii_case(&format!("{SCHEME}://manage"))
}

/// `host:port`, checked and written the one way. An address a device keeps goes
/// through here too, wherever it came from.
pub fn address(input: &str) -> Result<String> {
    match parse_address(input, None)? {
        direct @ Address::Direct { .. } => Ok(direct.display()),
        Address::Https { .. } => Err(Error::msg("this has to be an address and a port")),
    }
}

impl PairLink {
    pub fn parse(input: &str) -> Result<Self> {
        let input = input.trim();
        if input.len() > MAX_LEN {
            return Err(Error::msg("this link is too long to be a Geode link"));
        }
        if !is_plain(input) || !is_one(input) {
            return Err(Error::msg("this is not a link to pair a device with"));
        }
        let query = input.split_once('?').map_or("", |(_, query)| query);
        let (mut addresses, mut pin, mut code) = (Vec::new(), None, None);
        for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
            if !is_plain(&value) {
                return Err(Error::msg("this link contains characters a Geode link never has"));
            }
            let twice = match key.as_ref() {
                "addr" => {
                    addresses.push(address(&value)?);
                    addresses.len() > MAX_ADDRESSES
                }
                "pin" => pin.replace(value).is_some(),
                "code" => code.replace(value).is_some(),
                _ => return Err(Error::msg("this link has a part a Geode link never has")),
            };
            if twice {
                return Err(Error::msg("this link says something more often than a Geode link does"));
            }
        }
        let broken = || Error::msg("Part of this link is missing. Copy it again, or scan the picture.");
        if addresses.is_empty() {
            return Err(broken());
        }
        Ok(Self {
            addresses,
            pin: pin.and_then(|hex| Pin::from_hex(&hex)).ok_or_else(broken)?,
            code: code.and_then(|hex| PairCode::from_hex(&hex)).ok_or_else(broken)?,
        })
    }

    pub fn to_url(&self) -> String {
        let mut url = format!("{SCHEME}://manage?");
        for address in &self.addresses {
            url.push_str(&format!("addr={}&", encode_value(address)));
        }
        url.push_str(&format!("pin={}&code={}", self.pin.to_hex(), self.code.to_hex()));
        url
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link() -> PairLink {
        PairLink {
            addresses: vec!["192.168.1.20:25591".into(), "[2001:db8::1]:25591".into()],
            pin: Pin([7; 32]),
            code: PairCode([9; 16]),
        }
    }

    #[test]
    fn a_link_reads_back_as_it_was_written() {
        let url = link().to_url();
        assert!(PairLink::parse(&url).unwrap() == link(), "{url}");
        assert!(PairLink::parse(&format!("  {url}\n")).unwrap() == link());
        assert!(is_one(&url) && !is_one("geode://join?addr=a:1"));
    }

    #[test]
    fn a_link_that_is_not_whole_or_says_too_much_is_refused() {
        let good = link().to_url();
        for bad in [
            good.replace("manage", "join"),
            good.replace("addr=", "at="),
            good.replace("&pin=", "&pin=00&pin="),
            good.replace(&"07".repeat(32), "07"),
            good.replace(&"09".repeat(16), "09"),
            good.replace("192.168.1.20:25591", "192.168.1.20"),
            good.replace("192.168.1.20:25591", "https://example.com"),
            good.replace("192.168.1.20:25591", "a%20b:1"),
            good.replace("manage?", &format!("manage?{}", "addr=10.0.0.1:1&".repeat(6))),
            format!("{good}&extra=1"),
            "geode://manage".into(),
        ] {
            assert!(PairLink::parse(&bad).is_err(), "took {bad}");
        }
    }

    #[test]
    fn a_code_matches_itself_and_nothing_else() {
        let code = PairCode::generate();
        assert!(code.matches(PairCode::from_hex(&code.to_hex()).unwrap()));
        assert!(!code.matches(PairCode::generate()));
        assert!(!format!("{:?}", link()).contains(&link().code.to_hex()));
    }
}
