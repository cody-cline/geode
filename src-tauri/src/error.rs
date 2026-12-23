use serde::{Serialize, Serializer};

/// Every fallible operation in the backend funnels through this type. It is
/// serialized to a plain string for the frontend, so the `Display` text is
/// user-facing — keep it readable, not a debug dump.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("network request failed: {0}{why}", why = because(.0))]
    Http(#[from] reqwest::Error),

    #[error("filesystem error: {0}")]
    Io(#[from] std::io::Error),

    #[error("could not parse data from {context}: {source}")]
    Json {
        context: String,
        #[source]
        source: serde_json::Error,
    },

    #[error("archive error: {0}")]
    Zip(#[from] zip::result::ZipError),

    #[error("{0}")]
    Msg(String),

    #[error("checksum mismatch for {file}: expected {expected}, got {actual}")]
    Checksum {
        file: String,
        expected: String,
        actual: String,
    },

    #[error("no account is signed in — add an account before launching")]
    NoAccount,

    #[error("sign-in expired, please sign in again")]
    AuthExpired,

    #[error("this Microsoft account does not own Minecraft: Java Edition")]
    NoEntitlement,

    #[error("instance '{0}' was not found")]
    NoSuchInstance(String),

    #[error("no usable Java runtime found for Java {0}")]
    NoJava(u32),

    /// A shared server turned a request away. Its own variant because pressing
    /// Play has to tell this apart from a server that is simply not there: one
    /// is fixed by opening a new link, the other by waiting.
    #[error("the server did not accept this password — it may have been replaced; ask the admin for the current link")]
    PasswordRefused,

    /// A provider's file list was in hand and holds nothing for what was asked.
    /// An answer, not a failure to get one.
    ///
    /// Its own variant because `instance::retarget` has to tell the two apart
    /// and acts on the difference: a mod the new target genuinely has no build
    /// for is turned off, and a mod nothing could be asked about is left
    /// exactly as it is. Reaching that decision through a string would make a
    /// dropped connection look like a verdict about somebody's mod.
    #[error("{0}")]
    Unpublished(String),

    #[error("cancelled")]
    Cancelled,
}

impl Error {
    pub fn msg(m: impl Into<String>) -> Self {
        Error::Msg(m.into())
    }

    pub fn json(context: impl Into<String>, source: serde_json::Error) -> Self {
        Error::Json {
            context: context.into(),
            source,
        }
    }
}

/// Why `e` happened, to go after its own words; nothing when they say it.
///
/// `reqwest` says that a request failed and to which address, and leaves
/// "Connection refused" to the errors behind that one. The last of them is the
/// reason. The ones between are its layers: "client error (Connect)".
///
/// Nothing when the reason is that an answer could not be read, because what
/// says so quotes the answer, and the answer to a sign-in is a token.
fn because(e: &(dyn std::error::Error + 'static)) -> String {
    let mut last = e;
    while let Some(cause) = last.source() {
        last = cause;
    }
    let why = last.to_string();
    if last.is::<serde_json::Error>() || e.to_string().contains(&why) {
        return String::new();
    }
    format!(": {why}")
}

impl From<serde_json::Error> for Error {
    fn from(source: serde_json::Error) -> Self {
        Error::Json {
            context: "response".into(),
            source,
        }
    }
}

/// How a failed command reaches the window, and so the one place that sees all
/// of them. Nothing else serialises an `Error`, so being turned into JSON *is*
/// being handed to a person, and it is written to Geode's own log here rather
/// than by each command.
impl Serialize for Error {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let why = self.to_string();
        crate::ownlog::failed(None, &why);
        s.serialize_str(&why)
    }
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Adds `.ctx("what I was doing")` to any Result, so failures deep in the
/// download pipeline still say which file or step they came from.
pub trait Context<T> {
    fn ctx(self, what: impl std::fmt::Display) -> Result<T>;
}

impl<T, E: std::error::Error + 'static> Context<T> for std::result::Result<T, E> {
    fn ctx(self, what: impl std::fmt::Display) -> Result<T> {
        self.map_err(|e| Error::Msg(format!("{what}: {e}{}", because(&e))))
    }
}
