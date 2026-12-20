use laravel::errors::Status;
use serde::Serialize;
use serde_json::{Value, json};

/// Why a board couldn't be read or written. Its `Display` is for the developer, and says what to
/// do next in code; [`message`](Self::message) is for the player, in plain words;
/// [`code`](Self::code) names it for a client.
///
/// The package's async calls return a `laravel::Error` that carries it. Returned from a handler
/// with `?`, an unknown board or a player with no record answers `404`, a player writing a board
/// only servers write `403`, a server with a wrong key `401`, a score or argument that's wrong
/// `422`, and a setting that's wrong `500`. A request that expects JSON, refused with a 4xx, gets
/// `{"message": .., "error": .., ..}`: the plain message, the code, and the error's fields, even
/// with `APP_DEBUG` off; the developer's message is logged at `debug`. [`LeaderboardError`]
/// checks which it is, and [`Error::from_laravel`] gets it back to match on its fields:
///
/// ```no_run
/// use laravel_leaderboard::prelude::*;
///
/// # async fn example(user: impl HasScores) -> laravel::Result<()> {
/// match Leaderboard::of("weekly-kills").submit(&user, 120).await {
///     Ok(submitted) => { /* show submitted.record.score */ }
///     Err(error) if error.is_score_out_of_range() => { /* show error's message */ }
///     Err(error) => return Err(error),
/// }
/// # Ok(()) }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Status, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Error {
    /// No board has the name `board`.
    #[error(
        "No board is named {board:?}: define it with LeaderboardServiceProvider::new().board(Leaderboard::define({board:?}))"
    )]
    #[status(404)]
    UnknownBoard { board: String },

    /// A submission's score is outside the board's bounds: below `min` or above `max`, either of
    /// which may be unset.
    #[error(
        "The score {score} is outside the board's bounds ({}..={}): submit a score the board allows, or change its .min(..) and .max(..)",
        min.map_or(String::new(), |min| min.to_string()),
        max.map_or(String::new(), |max| max.to_string())
    )]
    #[status(422)]
    ScoreOutOfRange {
        score: i64,
        min: Option<i64>,
        max: Option<i64>,
    },

    /// A submission's subscore is outside the board's subscore bounds: below `min` or above
    /// `max`, either of which may be unset.
    #[error(
        "The subscore {subscore} is outside the board's subscore bounds ({}..={}): submit a subscore the board allows, or change its .subscore_min(..) and .subscore_max(..)",
        min.map_or(String::new(), |min| min.to_string()),
        max.map_or(String::new(), |max| max.to_string())
    )]
    #[status(422)]
    SubscoreOutOfRange {
        subscore: i64,
        min: Option<i64>,
        max: Option<i64>,
    },

    /// A player tried to write a board that only the app's code and game servers write.
    #[error(
        "The board {board:?} is authoritative, so players can't submit to it: submit from the app's code, or from a game server through POST {{path}}/{board}/scores"
    )]
    #[status(403)]
    AuthoritativeBoard { board: String },

    /// The player has no record on the board in that period.
    #[error(
        "The player has no record on this board in this period: submit a score first, or check for None from leaderboard.rank_of(&player)"
    )]
    #[status(404)]
    NotRanked,

    /// A request to the game servers' route had no key, or one that isn't in
    /// `LEADERBOARD_SERVER_KEYS`.
    #[error(
        "The request's bearer token isn't one of LEADERBOARD_SERVER_KEYS: send Authorization: Bearer <key> with a key from it, and set it if it's empty"
    )]
    #[status(401)]
    UnknownServerKey,

    /// An argument isn't one the call can take. `reason` says what to fix in a player's words,
    /// such as "That's too much metadata.", and is the `message` a JSON client gets; `message`
    /// says it for the developer, naming the call.
    ///
    /// ```
    /// use laravel_leaderboard::Error;
    ///
    /// let error = Error::Invalid {
    ///     reason: "That's too much metadata.".into(),
    ///     message: ".metadata(..) is 5000 bytes: give 4096 at most".into(),
    /// };
    /// assert_eq!(error.message(), "That's too much metadata.");
    /// ```
    #[error("{message}")]
    #[status(422)]
    Invalid {
        #[serde(skip)]
        reason: String,
        message: String,
    },

    /// A setting or a board's definition isn't one the package can work with, as `message` says.
    #[error("{setting} {message}")]
    #[status(500)]
    Config { setting: String, message: String },
}

impl Error {
    /// The error of a setting or definition that's wrong, as `message` says.
    pub(crate) fn config(setting: impl Into<String>, message: impl Into<String>) -> Self {
        Self::Config {
            setting: setting.into(),
            message: message.into(),
        }
    }

    /// The error of an argument that's wrong: `reason` for the player, `message` for the
    /// developer.
    pub(crate) fn invalid(reason: impl Into<String>, message: impl Into<String>) -> Self {
        Self::Invalid {
            reason: reason.into(),
            message: message.into(),
        }
    }

    /// What to tell the player, in plain words, unlike the developer's `Display`. It's the
    /// `message` a JSON client gets.
    ///
    /// ```
    /// use laravel_leaderboard::Error;
    ///
    /// let unknown = Error::UnknownBoard { board: "weekly".into() };
    /// assert_eq!(unknown.message(), "We can't find that leaderboard.");
    /// assert!(unknown.to_string().contains("Leaderboard::define"));
    /// ```
    #[must_use]
    pub fn message(&self) -> String {
        match self {
            Self::UnknownBoard { .. } => "We can't find that leaderboard.".to_owned(),
            Self::ScoreOutOfRange { .. } => {
                "That score isn't allowed on this leaderboard.".to_owned()
            }
            Self::SubscoreOutOfRange { .. } => {
                "That subscore isn't allowed on this leaderboard.".to_owned()
            }
            Self::AuthoritativeBoard { .. } => {
                "Scores on this leaderboard come from the game's servers.".to_owned()
            }
            Self::NotRanked => "You don't have a score on this leaderboard yet.".to_owned(),
            Self::UnknownServerKey => "That server key isn't valid.".to_owned(),
            Self::Invalid { reason, .. } => reason.clone(),
            Self::Config { .. } => "Leaderboards aren't set up yet.".to_owned(),
        }
    }

    /// The body a JSON client gets: the plain [`message`](Self::message), the
    /// [`code`](Self::code) as `error`, and the error's fields but a `message` of its own, which
    /// the plain message says.
    pub(crate) fn body(&self) -> Value {
        let mut body = json!({ "message": self.message(), "error": self.code() });
        if let Ok(Value::Object(tagged)) = serde_json::to_value(self)
            && let Some((_, Value::Object(fields))) = tagged.into_iter().next()
        {
            for (field, value) in fields {
                if field != "message" {
                    body[field] = value;
                }
            }
        }
        body
    }

    /// The package's error inside a `laravel::Error`, as the async calls return it.
    ///
    /// ```
    /// use laravel_leaderboard::Error;
    ///
    /// let error: laravel::Error = Error::NotRanked.into();
    ///
    /// assert!(matches!(Error::from_laravel(&error), Some(Error::NotRanked)));
    /// ```
    #[must_use]
    pub fn from_laravel(error: &laravel::Error) -> Option<&Self> {
        error.downcast_ref::<Self>()
    }
}

/// The checks of [`LeaderboardError`], one per variant, each with its doc comment and example.
macro_rules! checks {
    ($($method:ident => $variant:ident,)*) => {
        /// Checks on a `laravel::Error` for each error, so the common case needs no `match`:
        /// `error.is_unknown_board()`. It's in the prelude. [`Error::from_laravel`] gets the
        /// error back, to match on its fields. No check shares a name with a sibling package's,
        /// so laravel-rewards' or laravel-orders' checks can be in scope with it.
        ///
        /// ```no_run
        /// use laravel_leaderboard::prelude::*;
        ///
        /// # async fn example(user: impl HasScores) -> laravel::Result<()> {
        /// match Leaderboard::of("weekly-kills").submit(&user, -5).await {
        ///     Err(error) if error.is_score_out_of_range() => { /* below the board's min */ }
        ///     result => { result?; }
        /// }
        /// # Ok(()) }
        /// ```
        pub trait LeaderboardError {
            $(
                #[doc = concat!("Whether this is [`Error::", stringify!($variant), "`].")]
                ///
                /// ```
                /// use laravel_leaderboard::prelude::*;
                ///
                #[doc = concat!("fn refused(error: &laravel::Error) -> bool {\n    error.", stringify!($method), "()\n}")]
                /// ```
                fn $method(&self) -> bool;
            )*
        }

        impl Error {
            /// The error's name for a client, as JSON's `error` gives it: its check's name
            /// without `is_`, such as `unknown_board` for
            /// [`is_unknown_board`](LeaderboardError::is_unknown_board).
            ///
            /// ```
            /// use laravel_leaderboard::Error;
            ///
            /// assert_eq!(Error::NotRanked.code(), "not_ranked");
            /// ```
            #[must_use]
            pub fn code(&self) -> &'static str {
                match self {
                    $(Self::$variant { .. } => &stringify!($method)[3..],)*
                }
            }
        }

        impl LeaderboardError for laravel::Error {
            $(
                fn $method(&self) -> bool {
                    matches!(self.downcast_ref(), Some(Error::$variant { .. }))
                }
            )*
        }
    };
}

checks! {
    is_unknown_board => UnknownBoard,
    is_score_out_of_range => ScoreOutOfRange,
    is_subscore_out_of_range => SubscoreOutOfRange,
    is_authoritative_board => AuthoritativeBoard,
    is_not_ranked => NotRanked,
    is_unknown_server_key => UnknownServerKey,
    is_invalid_leaderboard_input => Invalid,
    is_leaderboard_misconfigured => Config,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gives_json_clients_a_code_a_plain_message_and_the_fields() {
        let out = Error::ScoreOutOfRange {
            score: 1_000_001,
            min: Some(0),
            max: Some(1_000_000),
        };
        assert_eq!(
            out.body(),
            json!({
                "message": "That score isn't allowed on this leaderboard.",
                "error": "score_out_of_range",
                "score": 1_000_001,
                "min": 0,
                "max": 1_000_000,
            })
        );
        assert_eq!(
            out.to_string(),
            "The score 1000001 is outside the board's bounds (0..=1000000): submit a score the board allows, or change its .min(..) and .max(..)"
        );
        assert_eq!(
            Error::SubscoreOutOfRange {
                subscore: 1_000,
                min: Some(0),
                max: Some(999),
            }
            .body(),
            json!({
                "message": "That subscore isn't allowed on this leaderboard.",
                "error": "subscore_out_of_range",
                "subscore": 1_000,
                "min": 0,
                "max": 999,
            })
        );
        let below = Error::ScoreOutOfRange {
            score: -1,
            min: Some(0),
            max: None,
        };
        assert!(below.to_string().contains("(0..=)"), "{below}");

        assert_eq!(
            Error::UnknownBoard {
                board: "weekly".into()
            }
            .body(),
            json!({ "message": "We can't find that leaderboard.", "error": "unknown_board", "board": "weekly" })
        );
        assert_eq!(
            Error::NotRanked.body(),
            json!({ "message": "You don't have a score on this leaderboard yet.", "error": "not_ranked" })
        );
        assert_eq!(
            Error::UnknownServerKey.body(),
            json!({ "message": "That server key isn't valid.", "error": "unknown_server_key" }),
            "nothing says which keys there are"
        );
        assert_eq!(
            Error::invalid("That's too much metadata.", ".metadata(..) is too big").body(),
            json!({ "message": "That's too much metadata.", "error": "invalid_leaderboard_input" }),
            "the player is told why, and the developer's message stays in the log"
        );
        assert_eq!(
            Error::config("LEADERBOARD_END_GRACE_SECONDS", "is 7200").body(),
            json!({
                "message": "Leaderboards aren't set up yet.",
                "error": "leaderboard_misconfigured",
                "setting": "LEADERBOARD_END_GRACE_SECONDS",
            })
        );
        assert_eq!(
            Error::AuthoritativeBoard {
                board: "speedrun".into()
            }
            .code(),
            "authoritative_board"
        );
    }
}
