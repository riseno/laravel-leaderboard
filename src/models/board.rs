use std::collections::HashMap;
use std::sync::Arc;

use cronexpr::Crontab;
use laravel::time::Timestamp;

use crate::Error;

/// The most a [`PeriodEnded`](crate::PeriodEnded) can carry.
const MOST_WINNERS: u32 = 1_000;

/// Which way a board ranks: [`Descending`](Self::Descending), highest first, unless it's set.
///
/// ```
/// use laravel_leaderboard::Sort;
///
/// assert_eq!(Sort::default(), Sort::Descending);
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum Sort {
    /// Highest first, as for kills or points.
    #[default]
    Descending,
    /// Lowest first, as for a time.
    Ascending,
}

/// What a submission does to the record it meets: [`KeepBest`](Self::KeepBest) unless it's set.
///
/// ```
/// use laravel_leaderboard::WriteMode;
///
/// assert_eq!(WriteMode::default(), WriteMode::KeepBest);
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum WriteMode {
    /// The record keeps the better of the two: the score, then the subscore, in the board's
    /// [`Sort`]. A tie keeps the record that reached it first.
    #[default]
    KeepBest,
    /// The record is the submission, better or not.
    KeepLatest,
    /// The submission's score and subscore are added to the record's.
    Increment,
    /// The submission's score and subscore are taken off the record's.
    Decrement,
}

/// A board's definition, which [`Leaderboard::define`](crate::Leaderboard::define) starts and
/// [`LeaderboardServiceProvider::board`](crate::LeaderboardServiceProvider::board) registers:
/// [`Descending`](Sort::Descending), [`KeepBest`](WriteMode::KeepBest), never reset and no
/// bounds, unless it says otherwise.
///
/// ```
/// use laravel_leaderboard::prelude::*;
///
/// let weekly = Leaderboard::define("weekly-kills").resets("0 0 * * MON").winners(3);
/// let speedrun = Leaderboard::define("speedrun").ascending().min(1_000).authoritative();
/// let xp = Leaderboard::define("xp").increment();
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
#[must_use]
pub struct Board {
    pub(crate) name: String,
    pub(crate) sort: Sort,
    pub(crate) write_mode: WriteMode,
    pub(crate) resets: Option<String>,
    pub(crate) min: Option<i64>,
    pub(crate) max: Option<i64>,
    pub(crate) subscore_min: Option<i64>,
    pub(crate) subscore_max: Option<i64>,
    pub(crate) authoritative: bool,
    pub(crate) winners: u32,
    pub(crate) keep_periods: Option<u32>,
}

impl Board {
    pub(crate) fn new(name: String) -> Self {
        Self {
            name,
            sort: Sort::Descending,
            write_mode: WriteMode::KeepBest,
            resets: None,
            min: None,
            max: None,
            subscore_min: None,
            subscore_max: None,
            authoritative: false,
            winners: 10,
            keep_periods: None,
        }
    }

    /// Rank highest first: the default.
    ///
    /// ```
    /// let kills = laravel_leaderboard::Leaderboard::define("kills").descending();
    /// ```
    pub const fn descending(mut self) -> Self {
        self.sort = Sort::Descending;
        self
    }

    /// Rank lowest first, as for a time: the best is the lowest, and so is a better subscore.
    ///
    /// ```
    /// let speedrun = laravel_leaderboard::Leaderboard::define("speedrun").ascending();
    /// ```
    pub const fn ascending(mut self) -> Self {
        self.sort = Sort::Ascending;
        self
    }

    /// Keep each owner's best submission: the default.
    ///
    /// ```
    /// let best = laravel_leaderboard::Leaderboard::define("high-scores").keep_best();
    /// ```
    pub const fn keep_best(mut self) -> Self {
        self.write_mode = WriteMode::KeepBest;
        self
    }

    /// Keep each owner's latest submission, better or not, as for a rating.
    ///
    /// ```
    /// let rating = laravel_leaderboard::Leaderboard::define("rating").keep_latest();
    /// ```
    pub const fn keep_latest(mut self) -> Self {
        self.write_mode = WriteMode::KeepLatest;
        self
    }

    /// Add each submission to the owner's record, as for experience or wins.
    ///
    /// ```
    /// let xp = laravel_leaderboard::Leaderboard::define("xp").increment();
    /// ```
    pub const fn increment(mut self) -> Self {
        self.write_mode = WriteMode::Increment;
        self
    }

    /// Take each submission off the owner's record, as for lives or a budget.
    ///
    /// ```
    /// let lives = laravel_leaderboard::Leaderboard::define("lives").decrement();
    /// ```
    pub const fn decrement(mut self) -> Self {
        self.write_mode = WriteMode::Decrement;
        self
    }

    /// Start a new period each time `cron` fires, in UTC: five fields, minute to day of the
    /// week, as Laravel's scheduler reads them. A day of the month and a day of the week
    /// together fire on either. Past periods stay readable.
    ///
    /// ```
    /// use laravel_leaderboard::Leaderboard;
    ///
    /// let weekly = Leaderboard::define("weekly-kills").resets("0 0 * * MON");
    /// let daily = Leaderboard::define("daily-run").resets("0 0 * * *");
    /// let monthly = Leaderboard::define("monthly-cup").resets("0 0 1 * *");
    /// ```
    pub fn resets(mut self, cron: impl Into<String>) -> Self {
        self.resets = Some(cron.into());
        self
    }

    /// Never start a new period: the default.
    ///
    /// ```
    /// let all_time = laravel_leaderboard::Leaderboard::define("all-time").never_resets();
    /// ```
    pub fn never_resets(mut self) -> Self {
        self.resets = None;
        self
    }

    /// Refuse a submission below `score`, with
    /// [`ScoreOutOfRange`](crate::Error::ScoreOutOfRange); for [`increment`](Self::increment)
    /// and [`decrement`](Self::decrement), each submission's amount.
    ///
    /// ```
    /// let speedrun = laravel_leaderboard::Leaderboard::define("speedrun").ascending().min(1_000);
    /// ```
    pub const fn min(mut self, score: i64) -> Self {
        self.min = Some(score);
        self
    }

    /// Refuse a submission above `score`, with
    /// [`ScoreOutOfRange`](crate::Error::ScoreOutOfRange); for [`increment`](Self::increment)
    /// and [`decrement`](Self::decrement), each submission's amount.
    ///
    /// ```
    /// let kills = laravel_leaderboard::Leaderboard::define("kills").max(500);
    /// ```
    pub const fn max(mut self, score: i64) -> Self {
        self.max = Some(score);
        self
    }

    /// Refuse a submission whose subscore is below `subscore`, as [`min`](Self::min) does a
    /// score: without it, a player who reaches the board's max wins every tie with the largest
    /// subscore. For [`increment`](Self::increment) and [`decrement`](Self::decrement), each
    /// submission's amount.
    ///
    /// ```
    /// let speedrun = laravel_leaderboard::Leaderboard::define("speedrun").subscore_min(0).subscore_max(59);
    /// ```
    pub const fn subscore_min(mut self, subscore: i64) -> Self {
        self.subscore_min = Some(subscore);
        self
    }

    /// Refuse a submission whose subscore is above `subscore`, as [`max`](Self::max) does a
    /// score; for [`increment`](Self::increment) and [`decrement`](Self::decrement), each
    /// submission's amount.
    ///
    /// ```
    /// let quiz = laravel_leaderboard::Leaderboard::define("quiz").max(100).subscore_max(1_000);
    /// ```
    pub const fn subscore_max(mut self, subscore: i64) -> Self {
        self.subscore_max = Some(subscore);
        self
    }

    /// Let only the app's code and game servers write the board: its route for players,
    /// `POST {path}/{board}/me`, refuses with
    /// [`AuthoritativeBoard`](crate::Error::AuthoritativeBoard).
    ///
    /// ```
    /// let ranked = laravel_leaderboard::Leaderboard::define("ranked").authoritative();
    /// ```
    pub const fn authoritative(mut self) -> Self {
        self.authoritative = true;
        self
    }

    /// How many of the top a [`PeriodEnded`](crate::PeriodEnded) carries: 1 to 1,000, and 10
    /// unless it's set.
    ///
    /// ```
    /// let weekly = laravel_leaderboard::Leaderboard::define("weekly").resets("0 0 * * MON").winners(3);
    /// ```
    pub const fn winners(mut self, count: u32) -> Self {
        self.winners = count;
        self
    }

    /// Keep the newest `count` periods, and let `leaderboard:prune` delete the older ones once
    /// their `PeriodEnded` has gone out. Without it, every period is kept.
    ///
    /// ```
    /// let daily = laravel_leaderboard::Leaderboard::define("daily").resets("0 0 * * *").keep_periods(30);
    /// ```
    pub const fn keep_periods(mut self, count: u32) -> Self {
        self.keep_periods = Some(count);
        self
    }

    /// The error that names what to fix, if the definition can't work.
    fn check(&self) -> Result<(), Error> {
        let setting = format!("Leaderboard::define({:?})", self.name);
        let named = !self.name.is_empty()
            && self.name.len() <= 64
            && self.name.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"-_.".contains(&byte)
            });
        if !named {
            return Err(Error::config(
                setting,
                "isn't a name a board can have: give 1 to 64 of a-z, 0-9, -, _ and ., such as \"weekly-kills\"",
            ));
        }
        for (name, min, max) in [
            ("", self.min, self.max),
            ("subscore_", self.subscore_min, self.subscore_max),
        ] {
            if let (Some(min), Some(max)) = (min, max)
                && min > max
            {
                return Err(Error::config(
                    setting,
                    format!(
                        "has .{name}min({min}) above .{name}max({max}): give a min at or below the max"
                    ),
                ));
            }
        }
        if let Some(cron) = &self.resets {
            let schedule = Schedule::parse(cron).map_err(|error| {
                Error::config(
                    &setting,
                    format!(".resets({cron:?}) {error}, such as \"0 0 * * MON\" for each Monday"),
                )
            })?;
            if schedule.next(Timestamp::now()).is_none() {
                return Err(Error::config(
                    &setting,
                    format!(
                        ".resets({cron:?}) never fires: give a schedule that does, such as \"0 0 * * MON\""
                    ),
                ));
            }
        }
        if !(1..=MOST_WINNERS).contains(&self.winners) {
            return Err(Error::config(
                setting,
                format!(
                    "has .winners({}): give 1 to 1,000, such as 10",
                    self.winners
                ),
            ));
        }
        if self.keep_periods == Some(0) {
            return Err(Error::config(
                setting,
                "has .keep_periods(0): give 1 or more, or leave it out to keep every period",
            ));
        }
        Ok(())
    }
}

/// A board's reset schedule, parsed: the crons that together fire when the board's does.
#[derive(Clone, Debug)]
pub(crate) struct Schedule(Vec<Crontab>);

impl Schedule {
    /// The schedule of a five-field cron, in UTC, as Laravel's scheduler parses it: a day of the
    /// month and a day of the week together fire on either.
    pub(crate) fn parse(cron: &str) -> Result<Self, String> {
        let fields: Vec<&str> = cron.split_whitespace().collect();
        let [minute, hour, day, month, weekday] = fields[..] else {
            return Err(format!(
                "has {} fields: give five, minute, hour, day of the month, month and day of the week",
                fields.len()
            ));
        };
        let parse = |day: &str, weekday: &str| {
            cronexpr::parse_crontab(&format!("{minute} {hour} {day} {month} {weekday} UTC"))
                .map_err(|error| format!("doesn't parse ({error})"))
        };
        if day != "*" && weekday != "*" {
            Ok(Self(vec![parse(day, "*")?, parse("*", weekday)?]))
        } else {
            Ok(Self(vec![parse(day, weekday)?]))
        }
    }

    /// The first time it fires after `at`, if it fires again within four years.
    pub(crate) fn next(&self, at: Timestamp) -> Option<Timestamp> {
        let at = cronexpr::jiff::Timestamp::from_second(at.as_second()).ok()?;
        let next = self
            .0
            .iter()
            .filter_map(|cron| cron.find_next(at).ok())
            .map(|next| next.timestamp().as_second())
            .min()?;
        Timestamp::from_second(next).ok()
    }

    /// The last time it fired at or before `at`, if it fired in the 30 years before.
    // ponytail: cronexpr has no "previous", so this bisects `next` (about 30 calls for a weekly
    // board, microseconds); cache the current period per board if submissions ever show it.
    pub(crate) fn last(&self, at: Timestamp) -> Option<Timestamp> {
        const MINUTE: i64 = 60;
        let at = at.as_second();
        let fired_by = |since: i64| {
            Timestamp::from_second(since)
                .ok()
                .and_then(|since| self.next(since))
                .is_some_and(|next| next.as_second() <= at)
        };
        // A time it fired after, doubling back from a minute...
        let mut span = MINUTE;
        while !fired_by(at - span) {
            span *= 2;
            if span > MINUTE << 24 {
                return None;
            }
        }
        // ...then the latest such time to the minute: at most one firing comes after it.
        let (mut low, mut high) = (at - span, at);
        while high - low > MINUTE {
            let middle = low + (high - low) / 2;
            if fired_by(middle) {
                low = middle;
            } else {
                high = middle;
            }
        }
        self.next(Timestamp::from_second(low).ok()?)
    }
}

/// One period of a board, by the schedule: its key, and its start and end.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Span {
    /// Its start, as `2026-12-14T00:00Z`, or `all` for a board that never resets.
    pub(crate) key: String,
    pub(crate) starts_at: Option<Timestamp>,
    pub(crate) ends_at: Option<Timestamp>,
}

/// The key of the one period of a board that never resets.
const ALL: &str = "all";

impl Span {
    fn starting(starts_at: Timestamp, ends_at: Option<Timestamp>) -> Self {
        Self {
            key: starts_at.strftime("%Y-%m-%dT%H:%MZ").to_string(),
            starts_at: Some(starts_at),
            ends_at,
        }
    }
}

/// A registered board: its definition and its parsed schedule.
#[derive(Debug)]
pub(crate) struct Defined {
    pub(crate) board: Board,
    pub(crate) schedule: Option<Schedule>,
}

impl Defined {
    /// The period that holds `at`.
    pub(crate) fn period_at(&self, at: Timestamp) -> Span {
        let Some(schedule) = &self.schedule else {
            return Span {
                key: ALL.to_owned(),
                starts_at: None,
                ends_at: None,
            };
        };
        // A schedule that fires has a last firing within 30 years and a next one: boot checks
        // that it fires, and only a clock set before 1970 has none behind it.
        let starts_at = schedule.last(at).unwrap_or(Timestamp::UNIX_EPOCH);
        Span::starting(starts_at, schedule.next(at))
    }

    /// The period before the one that holds `at`, or `None` for a board that never resets.
    pub(crate) fn period_before(&self, at: Timestamp) -> Option<Span> {
        let schedule = self.schedule.as_ref()?;
        let current = self.period_at(at).starts_at?;
        let starts_at = schedule.last(
            current
                .checked_sub(laravel::time::SignedDuration::from_secs(1))
                .ok()?,
        )?;
        Some(Span::starting(starts_at, Some(current)))
    }
}

/// The registered boards, by name: a container instance, so `laravel::resolve::<Boards>()`
/// reads them anywhere.
#[derive(Clone, Debug, Default)]
pub(crate) struct Boards(HashMap<String, Arc<Defined>>);

impl Boards {
    /// The boards, with their schedules parsed; [`check`](Self::check) reports one that doesn't.
    pub(crate) fn new(boards: &[Board]) -> Self {
        Self(
            boards
                .iter()
                .map(|board| {
                    let schedule = board
                        .resets
                        .as_deref()
                        .and_then(|cron| Schedule::parse(cron).ok());
                    let defined = Defined {
                        board: board.clone(),
                        schedule,
                    };
                    (board.name.clone(), Arc::new(defined))
                })
                .collect(),
        )
    }

    /// The board named `name`.
    pub(crate) fn get(&self, name: &str) -> Result<Arc<Defined>, Error> {
        self.0
            .get(name)
            .cloned()
            .ok_or_else(|| Error::UnknownBoard {
                board: name.to_owned(),
            })
    }

    /// Every board, in no order.
    pub(crate) fn all(&self) -> impl Iterator<Item = &Arc<Defined>> {
        self.0.values()
    }

    /// The error that names the board that can't work, if any: `boards` are the provider's, in
    /// its order, as two of one name are one here.
    pub(crate) fn check(boards: &[Board]) -> Result<(), Error> {
        for (i, board) in boards.iter().enumerate() {
            board.check()?;
            if boards[..i].iter().any(|before| before.name == board.name) {
                return Err(Error::config(
                    format!("Leaderboard::define({:?})", board.name),
                    "defines a board twice: give each board a name of its own",
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Leaderboard;

    fn at(time: &str) -> Timestamp {
        time.parse().unwrap()
    }

    fn defined(board: Board) -> Arc<Defined> {
        Boards::new(std::slice::from_ref(&board))
            .get(&board.name)
            .unwrap()
    }

    #[test]
    fn a_period_runs_from_the_last_firing_to_the_next() {
        let weekly = defined(Leaderboard::define("weekly").resets("0 0 * * MON"));
        // 2026-12-19 is a Saturday...
        let span = weekly.period_at(at("2026-12-19T18:30:00Z"));
        assert_eq!(span.key, "2026-12-14T00:00Z");
        assert_eq!(span.starts_at, Some(at("2026-12-14T00:00:00Z")));
        assert_eq!(span.ends_at, Some(at("2026-12-21T00:00:00Z")));
        // ...the boundary itself is the new period's, and a second before it the old one's.
        assert_eq!(
            weekly.period_at(at("2026-12-21T00:00:00Z")).key,
            "2026-12-21T00:00Z"
        );
        assert_eq!(
            weekly.period_at(at("2026-12-20T23:59:59Z")).key,
            "2026-12-14T00:00Z"
        );

        let before = weekly.period_before(at("2026-12-19T18:30:00Z")).unwrap();
        assert_eq!(before.key, "2026-12-07T00:00Z");
        assert_eq!(before.ends_at, Some(at("2026-12-14T00:00:00Z")));

        let daily = defined(Leaderboard::define("daily").resets("30 6 * * *"));
        assert_eq!(
            daily.period_at(at("2026-12-19T06:29:00Z")).key,
            "2026-12-18T06:30Z"
        );
        assert_eq!(
            daily.period_at(at("2026-12-19T06:30:00Z")).key,
            "2026-12-19T06:30Z"
        );

        let minutes = defined(Leaderboard::define("minutes").resets("* * * * *"));
        assert_eq!(
            minutes.period_at(at("2026-12-19T06:29:59Z")).key,
            "2026-12-19T06:29Z"
        );

        let leap = defined(Leaderboard::define("leap").resets("0 0 29 2 *"));
        assert_eq!(
            leap.period_at(at("2026-12-19T00:00:00Z")).key,
            "2024-02-29T00:00Z"
        );
        assert_eq!(
            leap.period_at(at("2026-12-19T00:00:00Z")).ends_at,
            Some(at("2028-02-29T00:00:00Z"))
        );

        // The 1st of the month or a Monday, as cron reads both days...
        let either = defined(Leaderboard::define("either").resets("0 0 1 * MON"));
        assert_eq!(
            either.period_at(at("2026-12-02T12:00:00Z")).key,
            "2026-12-01T00:00Z"
        );
        assert_eq!(
            either.period_at(at("2026-12-08T12:00:00Z")).key,
            "2026-12-07T00:00Z"
        );

        let forever = defined(Leaderboard::define("forever"));
        assert_eq!(forever.period_at(at("2026-12-19T00:00:00Z")).key, "all");
        assert_eq!(forever.period_before(at("2026-12-19T00:00:00Z")), None);
    }

    #[test]
    fn boot_refuses_a_board_that_cant_work() {
        let check = |board: Board| Boards::check(&[board]).map_err(|error| error.to_string());
        assert_eq!(check(Leaderboard::define("weekly-kills.v2_eu")), Ok(()));
        for (board, says) in [
            (Leaderboard::define(""), "isn't a name a board can have"),
            (
                Leaderboard::define("Weekly Kills"),
                "isn't a name a board can have",
            ),
            (
                Leaderboard::define("a".repeat(65)),
                "isn't a name a board can have",
            ),
            (
                Leaderboard::define("bounds").min(10).max(9),
                "has .min(10) above .max(9)",
            ),
            (
                Leaderboard::define("bounds")
                    .subscore_min(1)
                    .subscore_max(0),
                "has .subscore_min(1) above .subscore_max(0)",
            ),
            (
                Leaderboard::define("cron").resets("0 0 * *"),
                "has 4 fields",
            ),
            (
                Leaderboard::define("cron").resets("0 0 * * FUNDAY"),
                "doesn't parse",
            ),
            (
                Leaderboard::define("cron").resets("0 0 30 2 *"),
                "never fires",
            ),
            (Leaderboard::define("none").winners(0), "has .winners(0)"),
            (
                Leaderboard::define("many").winners(1_001),
                "has .winners(1001)",
            ),
            (
                Leaderboard::define("kept").keep_periods(0),
                "has .keep_periods(0)",
            ),
        ] {
            let error = check(board.clone()).unwrap_err();
            assert!(error.contains(says), "{board:?}: {error}");
        }
        assert!(check(Leaderboard::define("one").min(5).max(5)).is_ok());

        let twice = Boards::check(&[
            Leaderboard::define("xp"),
            Leaderboard::define("xp").increment(),
        ]);
        assert!(
            twice
                .unwrap_err()
                .to_string()
                .contains("defines a board twice")
        );
    }
}
