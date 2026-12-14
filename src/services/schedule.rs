//! Automatic backups: schedule validation, next-run arithmetic, and the
//! background worker that starts due backups while the server is running.

use std::sync::Arc;
use std::time::Duration;

use chrono::{
    DateTime, Datelike, Days, LocalResult, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Timelike,
    Utc,
};
use chrono_tz::Tz;
use tracing::{info, warn};

use crate::error::{AppError, AppResult};
use crate::models::{Frequency, Schedule, Source};
use crate::AppState;

use super::backup;

/// How often the worker looks for due schedules. A minute is precise enough
/// for wall-clock schedules and keeps the database quiet.
const TICK: Duration = Duration::from_secs(20);
/// DST spring-forward gaps are at most two hours; a little slack is harmless.
const MAX_GAP_MINUTES: i64 = 240;

/// Validate a schedule and canonicalize its fields. Unknown time zones and
/// malformed times are rejected so a bad rule cannot silently never fire.
pub fn normalize(mut schedule: Schedule) -> AppResult<Schedule> {
    schedule.timezone = schedule.timezone.trim().to_string();
    if schedule.timezone.is_empty() {
        schedule.timezone = "UTC".to_string();
    }
    if schedule.timezone.parse::<Tz>().is_err() {
        return Err(AppError::BadRequest(format!(
            "unknown time zone '{}': use an IANA name such as Europe/Berlin, or UTC",
            schedule.timezone
        )));
    }
    schedule.time = normalize_time(&schedule.time)?;

    match schedule.frequency {
        Frequency::Daily => {
            schedule.weekday = None;
            schedule.day = None;
        }
        Frequency::Weekly => {
            let weekday = schedule.weekday.unwrap_or(1);
            if !(1..=7).contains(&weekday) {
                return Err(AppError::BadRequest(
                    "weekly schedules need a weekday from 1 (Monday) to 7 (Sunday)".into(),
                ));
            }
            schedule.weekday = Some(weekday);
            schedule.day = None;
        }
        Frequency::Monthly => {
            let day = schedule.day.unwrap_or(1);
            if !(1..=31).contains(&day) {
                return Err(AppError::BadRequest(
                    "monthly schedules need a day of month from 1 to 31".into(),
                ));
            }
            schedule.day = Some(day);
            schedule.weekday = None;
        }
    }
    Ok(schedule)
}

/// Accept `HH:MM` (and `H:MM`) and canonicalize to zero-padded `HH:MM`.
fn normalize_time(value: &str) -> AppResult<String> {
    let trimmed = value.trim();
    let time = NaiveTime::parse_from_str(trimmed, "%H:%M")
        .or_else(|_| NaiveTime::parse_from_str(trimmed, "%H:%M:%S"))
        .map_err(|_| {
            AppError::BadRequest(format!(
                "invalid schedule time '{trimmed}': use a 24-hour time such as 03:00"
            ))
        })?;
    Ok(format!("{:02}:{:02}", time.hour(), time.minute()))
}

/// First local wall-clock instant strictly after `after` that matches the
/// rule, converted to UTC. Daylight-saving folds run at their first
/// occurrence; gaps move to the first real instant after the gap.
pub fn next_run(schedule: &Schedule, after: DateTime<Utc>) -> AppResult<DateTime<Utc>> {
    let schedule = normalize(schedule.clone())?;
    let tz: Tz = schedule.timezone.parse().map_err(|_| {
        AppError::Internal(format!(
            "stored schedule has unknown time zone '{}'",
            schedule.timezone
        ))
    })?;
    let time = NaiveTime::parse_from_str(&schedule.time, "%H:%M")
        .map_err(|e| AppError::Internal(format!("stored schedule time is invalid: {e}")))?;
    let after_local = after.with_timezone(&tz);
    let after_naive = after_local.naive_local();

    let mut date = candidate_date(&schedule, after_local.date_naive(), time, after_naive);
    // Monthly rules clamp to the last day; a clamped candidate that already
    // passed rolls into the next month.
    if date.and_time(time) <= after_naive {
        date = match schedule.frequency {
            Frequency::Daily => date.succ_opt(),
            Frequency::Weekly => date.checked_add_days(Days::new(7)),
            Frequency::Monthly => {
                let (year, month) = next_month(date.year(), date.month());
                let day = u32::from(schedule.day.unwrap_or(1)).min(days_in_month(year, month));
                NaiveDate::from_ymd_opt(year, month, day)
            }
        }
        .ok_or_else(|| AppError::Internal("schedule date overflowed the calendar".into()))?;
    }

    local_to_utc(tz, date.and_time(time))
}

/// Pick the candidate date on or after `start` for the rule.
fn candidate_date(
    schedule: &Schedule,
    start: NaiveDate,
    time: NaiveTime,
    after: NaiveDateTime,
) -> NaiveDate {
    match schedule.frequency {
        Frequency::Daily => start,
        Frequency::Weekly => {
            let target = i64::from(schedule.weekday.unwrap_or(1));
            let current = i64::from(start.weekday().number_from_monday());
            let mut delta = (target - current).rem_euclid(7);
            let candidate = start
                .checked_add_days(Days::new(delta as u64))
                .unwrap_or(start);
            if delta == 0 && candidate.and_time(time) <= after {
                // Same weekday but the time already passed: next week.
                delta = 7;
                start
                    .checked_add_days(Days::new(delta as u64))
                    .unwrap_or(candidate)
            } else {
                candidate
            }
        }
        Frequency::Monthly => {
            let day = u32::from(schedule.day.unwrap_or(1))
                .min(days_in_month(start.year(), start.month()));
            NaiveDate::from_ymd_opt(start.year(), start.month(), day).unwrap_or(start)
        }
    }
}

fn local_to_utc(tz: Tz, naive: NaiveDateTime) -> AppResult<DateTime<Utc>> {
    match tz.from_local_datetime(&naive) {
        LocalResult::Single(dt) => Ok(dt.with_timezone(&Utc)),
        // Ambiguous hour: the first occurrence keeps the run predictable.
        LocalResult::Ambiguous(first, _) => Ok(first.with_timezone(&Utc)),
        LocalResult::None => {
            for minutes in 1..=MAX_GAP_MINUTES {
                let shifted = naive + chrono::Duration::minutes(minutes);
                if let Some(dt) = tz.from_local_datetime(&shifted).earliest() {
                    return Ok(dt.with_timezone(&Utc));
                }
            }
            Err(AppError::Internal(format!(
                "'{naive}' does not exist in the selected time zone"
            )))
        }
    }
}

fn days_in_month(year: i32, month: u32) -> u32 {
    let (next_year, next_month) = next_month(year, month);
    NaiveDate::from_ymd_opt(next_year, next_month, 1)
        .and_then(|date| date.pred_opt())
        .map(|date| date.day())
        .unwrap_or(28)
}

fn next_month(year: i32, month: u32) -> (i32, u32) {
    if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    }
}

/// Claim every due schedule and return the sources whose run should start.
///
/// Claiming advances `next_backup_at` before the backup runs, so a crash or a
/// long dump cannot trigger the same slot twice. A missed slot (server was
/// down) still runs once on the next tick.
pub fn claim_due(state: &AppState) -> AppResult<Vec<Source>> {
    let now = Utc::now();
    let due = state.store.due_scheduled_sources(now)?;
    let mut claimed = Vec::new();
    for mut source in due {
        let Some(schedule) = source.schedule.clone() else {
            continue;
        };
        let next = match next_run(&schedule, now) {
            Ok(next) => next,
            Err(err) => {
                warn!(
                    source = %source.name,
                    error = %err,
                    "skipping scheduled backup with an unusable schedule"
                );
                continue;
            }
        };
        if state.store.claim_scheduled_backup(source.id, next, now)? {
            source.next_backup_at = Some(next);
            claimed.push(source);
        }
    }
    Ok(claimed)
}

/// Background worker. Started by `vuckup serve`; backups run through the same
/// service as the API, so they upload to Keystone and honour the global lock.
pub async fn run(state: Arc<AppState>) {
    let mut ticker = tokio::time::interval(TICK);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        ticker.tick().await;
        let due = match claim_due(&state) {
            Ok(due) => due,
            Err(err) => {
                warn!(error = %err, "scheduler could not read due backups");
                continue;
            }
        };
        for source in due {
            let state = state.clone();
            tokio::spawn(async move {
                info!(source = %source.name, "starting scheduled backup");
                match backup::backup_source(&state, &source, Some("scheduled".to_string()), true)
                    .await
                {
                    Ok(outcome) => {
                        if let Some(warning) = outcome.warning {
                            warn!(
                                source = %source.name,
                                error = %warning,
                                "scheduled backup finished with a warning"
                            );
                        }
                    }
                    Err(err) => {
                        warn!(source = %source.name, error = %err, "scheduled backup failed");
                    }
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn schedule(frequency: Frequency) -> Schedule {
        Schedule {
            frequency,
            weekday: None,
            day: None,
            time: "03:00".to_string(),
            timezone: "Europe/Berlin".to_string(),
        }
    }

    fn at(y: i32, m: u32, d: u32, h: u32, min: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(y, m, d, h, min, 0).unwrap()
    }

    #[test]
    fn normalizes_times_and_clears_irrelevant_fields() {
        let mut weekly = schedule(Frequency::Weekly);
        weekly.time = "3:5".to_string();
        weekly.day = Some(12);
        let weekly = normalize(weekly).unwrap();
        assert_eq!(weekly.time, "03:05");
        assert_eq!(weekly.weekday, Some(1));
        assert_eq!(weekly.day, None);

        let mut monthly = schedule(Frequency::Monthly);
        monthly.weekday = Some(4);
        let monthly = normalize(monthly).unwrap();
        assert_eq!(monthly.day, Some(1));
        assert_eq!(monthly.weekday, None);

        let daily = normalize(schedule(Frequency::Daily)).unwrap();
        assert_eq!(daily.timezone, "Europe/Berlin");
        assert_eq!(daily.weekday, None);
        assert_eq!(daily.day, None);
    }

    #[test]
    fn rejects_impossible_rules() {
        let mut bad_tz = schedule(Frequency::Daily);
        bad_tz.timezone = "Mars/Olympus".into();
        assert!(normalize(bad_tz).is_err());

        let mut bad_time = schedule(Frequency::Daily);
        bad_time.time = "25:00".into();
        assert!(normalize(bad_time).is_err());

        let mut bad_weekday = schedule(Frequency::Weekly);
        bad_weekday.weekday = Some(8);
        assert!(normalize(bad_weekday).is_err());

        let mut bad_day = schedule(Frequency::Monthly);
        bad_day.day = Some(0);
        assert!(normalize(bad_day).is_err());
    }

    #[test]
    fn daily_rolls_to_tomorrow_once_the_time_has_passed() {
        // 2026-03-02 02:00 UTC is 03:00 in Berlin (CET): exactly the slot, so
        // the next run is tomorrow at the same wall-clock time.
        let next = next_run(&schedule(Frequency::Daily), at(2026, 3, 2, 2, 0)).unwrap();
        assert_eq!(next, at(2026, 3, 3, 2, 0));

        // Before the slot it stays today.
        let next = next_run(&schedule(Frequency::Daily), at(2026, 3, 2, 1, 59)).unwrap();
        assert_eq!(next, at(2026, 3, 2, 2, 0));
    }

    #[test]
    fn weekly_finds_the_selected_weekday() {
        // 2026-03-02 is a Monday; ask for Friday 03:00 local (CET).
        let mut rule = schedule(Frequency::Weekly);
        rule.weekday = Some(5);
        let next = next_run(&rule, at(2026, 3, 2, 12, 0)).unwrap();
        assert_eq!(next, at(2026, 3, 6, 2, 0));

        // Monday after Monday's slot is a full week later.
        let mut monday = schedule(Frequency::Weekly);
        monday.weekday = Some(1);
        let next = next_run(&monday, at(2026, 3, 2, 2, 0)).unwrap();
        assert_eq!(next, at(2026, 3, 9, 2, 0));
    }

    #[test]
    fn monthly_clamps_to_the_last_day_of_short_months() {
        let mut rule = schedule(Frequency::Monthly);
        rule.day = Some(31);
        // February 2026 has 28 days; the run lands on the 28th.
        let next = next_run(&rule, at(2026, 2, 1, 0, 0)).unwrap();
        assert_eq!(next, at(2026, 2, 28, 2, 0));

        // Once February's clamped slot passed, March keeps day 31.
        let next = next_run(&rule, at(2026, 2, 28, 3, 0)).unwrap();
        assert_eq!(next, at(2026, 3, 31, 1, 0));
    }

    #[test]
    fn summer_time_follows_the_local_clock() {
        // July: Berlin is UTC+2, so 03:00 local is 01:00 UTC.
        let next = next_run(&schedule(Frequency::Daily), at(2026, 7, 1, 0, 0)).unwrap();
        assert_eq!(next, at(2026, 7, 1, 1, 0));
    }

    #[test]
    fn non_existent_dst_time_moves_to_the_first_real_instant() {
        // 2026-03-29 02:30 does not exist in Berlin (clocks jump 02:00→03:00).
        let mut rule = schedule(Frequency::Daily);
        rule.time = "02:30".into();
        let next = next_run(&rule, at(2026, 3, 28, 12, 0)).unwrap();
        assert_eq!(next, at(2026, 3, 29, 1, 0), "03:00 CEST");
    }

    #[test]
    fn describes_schedules_for_humans() {
        assert_eq!(schedule(Frequency::Daily).describe(), "daily 03:00");
        let mut weekly = schedule(Frequency::Weekly);
        weekly.weekday = Some(3);
        assert_eq!(weekly.describe(), "weekly Wed 03:00");
        let mut monthly = schedule(Frequency::Monthly);
        monthly.day = Some(15);
        assert_eq!(monthly.describe(), "monthly day 15 03:00");
    }
}
