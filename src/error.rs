use std::fmt;
use std::io;
use std::io::Write;
use std::process::ExitCode;

/// Errors returned by the Amendable CLI and API client.
#[non_exhaustive]
#[derive(Debug)]
pub enum Error {
    /// The Amendable API returned an unexpected HTTP status code.
    Api {
        /// HTTP status code returned by the server.
        status: u16,
        /// Error detail extracted from the response body.
        detail: String,
    },
    /// No access token is configured in the environment or config file.
    NotLoggedIn,
    /// A user-facing validation or operational error.
    Message(String),
    /// An I/O error occurred while reading or writing files or stdio.
    Io(io::Error),
    /// An HTTP transport error occurred while talking to the API.
    Http(reqwest::Error),
    /// A JSON serialization or deserialization error occurred.
    Json(serde_json::Error),
    /// A TOML configuration file could not be parsed.
    TomlDe(toml::de::Error),
    /// A TOML configuration file could not be serialized.
    TomlSer(toml::ser::Error),
    /// A child `git` process exited with a non-zero status code.
    Git(i32),
    /// The user declined an interactive confirmation prompt.
    Aborted,
}

const _: () = {
    const fn assert_error_traits<T: std::error::Error + Send + Sync + 'static>() {}
    assert_error_traits::<Error>();
};

impl Error {
    /// Creates an [`Error::Api`] from an HTTP status code and detail message.
    pub fn api(status: u16, detail: impl Into<String>) -> Self {
        Self::Api {
            status,
            detail: detail.into(),
        }
    }

    /// Creates an [`Error::Message`] with the given text.
    pub fn message(msg: impl Into<String>) -> Self {
        Self::Message(msg.into())
    }

    /// Returns the process exit status corresponding to this error.
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::Git(code) => u8::try_from((*code).clamp(1, i32::from(u8::MAX))).unwrap_or(1),
            _ => 1,
        }
    }

    /// Writes a human-readable error message to standard error.
    pub fn print(&self) {
        let mut stderr = io::stderr().lock();
        let _ = match self {
            Self::Api { status, detail } => writeln!(stderr, "{status} {detail}"),
            Self::NotLoggedIn => writeln!(
                stderr,
                "Not logged in. Run `amendable login` or set AMENDABLE_TOKEN."
            ),
            Self::Aborted => writeln!(stderr, "Aborted."),
            Self::Git(_) => Ok(()),
            other => writeln!(stderr, "{other}"),
        };
    }

    /// Prints this error to standard error and converts it into a process [`ExitCode`].
    pub fn exit(self) -> ExitCode {
        self.print();
        ExitCode::from(self.exit_code())
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Api { status, detail } => write!(f, "{status}: {detail}"),
            Self::NotLoggedIn => {
                write!(
                    f,
                    "Not logged in. Run `amendable login` or set AMENDABLE_TOKEN."
                )
            }
            Self::Message(msg) => write!(f, "{msg}"),
            Self::Io(err) => write!(f, "{err}"),
            Self::Http(err) => write!(f, "{err}"),
            Self::Json(err) => write!(f, "{err}"),
            Self::TomlDe(err) => write!(f, "{err}"),
            Self::TomlSer(err) => write!(f, "{err}"),
            Self::Git(code) => write!(f, "git exited with status {code}"),
            Self::Aborted => write!(f, "Aborted."),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            Self::Http(err) => Some(err),
            Self::Json(err) => Some(err),
            Self::TomlDe(err) => Some(err),
            Self::TomlSer(err) => Some(err),
            Self::Api { .. }
            | Self::NotLoggedIn
            | Self::Message(_)
            | Self::Git(_)
            | Self::Aborted => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

impl From<reqwest::Error> for Error {
    fn from(err: reqwest::Error) -> Self {
        Self::Http(err)
    }
}

impl From<serde_json::Error> for Error {
    fn from(err: serde_json::Error) -> Self {
        Self::Json(err)
    }
}

impl From<toml::de::Error> for Error {
    fn from(err: toml::de::Error) -> Self {
        Self::TomlDe(err)
    }
}

impl From<toml::ser::Error> for Error {
    fn from(err: toml::ser::Error) -> Self {
        Self::TomlSer(err)
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error as StdError;

    use super::*;

    #[test]
    fn git_exit_code_is_clamped_to_nonzero_u8() {
        assert_eq!(Error::Git(0).exit_code(), 1, "zero git status clamps to 1");
        assert_eq!(
            Error::Git(-5).exit_code(),
            1,
            "negative git status clamps to 1"
        );
        assert_eq!(
            Error::Git(128).exit_code(),
            128,
            "in-range git status is preserved"
        );
        assert_eq!(
            Error::Git(300).exit_code(),
            255,
            "overflowing git status clamps to 255"
        );
        assert_eq!(
            Error::NotLoggedIn.exit_code(),
            1,
            "non-git errors exit with 1"
        );
    }

    #[test]
    fn wrapped_errors_expose_source() {
        let io_err = Error::from(io::Error::new(io::ErrorKind::NotFound, "missing"));
        assert!(io_err.source().is_some(), "Io variant should expose source");

        let json_err = Error::from(serde_json::from_str::<serde_json::Value>("{").unwrap_err());
        assert!(
            json_err.source().is_some(),
            "Json variant should expose source"
        );

        assert!(
            Error::api(404, "not found").source().is_none(),
            "Api variant has no underlying source error"
        );
    }
}
