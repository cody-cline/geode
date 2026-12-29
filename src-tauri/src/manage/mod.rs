//! Running this computer's servers from the owner's other devices.
//!
//! The app answers the same requests `geoded` does ([`crate::daemon::api`]),
//! for a laptop with Geode on it or for the phone app in `mobile/`. It is off
//! until somebody turns it on, and then reachable from anywhere, because the
//! owner wanted to look after a server while they are out.
//!
//! # Who gets in
//!
//! A device is let in by a key of its own and by nothing else. It makes one,
//! keeps it, and shows its certificate in the TLS handshake; this computer
//! remembers the fingerprint. Anybody without a key on that list is hung up on
//! during the handshake, before a request has been read, so there is nothing
//! here to guess at: no token travels, and no password is asked for by a port
//! that faces the internet.
//!
//! A device gets on the list by pairing, which takes three things at once:
//!
//! 1. **The window being open.** Somebody at this computer pressed the button,
//!    not more than [`PAIRING_LASTS`] ago, and nothing has paired since.
//! 2. **The code**, 128 random bits in the link and the picture of it
//!    ([`link::PairLink`]), good for that window only.
//! 3. **The password** the owner chose when they turned this on, so a picture
//!    somebody else took of the screen is not enough.
//!
//! The link names this computer's certificate too, so a device never says the
//! password to anybody else.
//!
//! # What a device can do
//!
//! Everything a server's own page can that has a route. It is the owner's
//! device: there are no ranks, and the list says so. The one exception is what
//! the page itself has to ask a person at this computer about, such as letting a
//! server out of its sandbox. Taking a device off the list cuts whatever it has
//! open and it does not get back in.

pub mod client;
pub mod door;
pub mod link;
pub mod service;

use std::time::Duration;

/// Where this listens unless somebody chose another port. The next one after
/// the port packs are shared on.
pub const DEFAULT_PORT: u16 = 25591;

/// How long a pairing code is good for.
pub const PAIRING_LASTS: Duration = Duration::from_secs(10 * 60);
