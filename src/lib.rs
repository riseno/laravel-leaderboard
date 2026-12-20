#![doc = include_str!("../README.md")]

mod console;
mod error;
mod events;
mod http;
mod integrations;
mod models;
mod service_provider;
pub mod testing;

#[cfg(test)]
extern crate self as laravel_leaderboard;
#[cfg(test)]
#[path = "../tests/common/mod.rs"]
mod common;

pub use error::{Error, LeaderboardError};
pub use events::PeriodEnded;
#[cfg(feature = "organization")]
pub use integrations::organization::migrations;
pub use models::*;
pub use service_provider::{LeaderboardConfig, LeaderboardServiceProvider};

/// What most code needs: `use laravel_leaderboard::prelude::*;`.
pub mod prelude {
    pub use crate::{
        Board, Error, HasScores, Leaderboard, LeaderboardConfig, LeaderboardError,
        LeaderboardPeriod, LeaderboardServiceProvider, PeriodEnded, Record, Sort, Standing,
        Submitted, WriteMode,
    };
}
