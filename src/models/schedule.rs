use serde::{Deserialize, Serialize};

/// How often a source backs itself up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Frequency {
    Daily,
    Weekly,
    Monthly,
}

/// Automatic backup rule stored on a source.
///
/// Times are wall-clock times in `timezone`, so "every day at 03:00" keeps
/// meaning 03:00 local time across daylight-saving changes. `next_backup_at`
/// (on [`super::Source`]) is the cached UTC instant the scheduler will fire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Schedule {
    pub frequency: Frequency,
    /// ISO weekday (1 = Monday … 7 = Sunday) for weekly runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weekday: Option<u8>,
    /// Day of the month (1..=31) for monthly runs. Months without that day run
    /// on their last day.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub day: Option<u8>,
    /// Local time of day, `HH:MM` (24-hour clock).
    pub time: String,
    /// IANA time zone name, for example `Europe/Berlin`. `UTC` is accepted too.
    pub timezone: String,
}

impl Schedule {
    /// Short human-readable summary used by the CLI and the source list.
    pub fn describe(&self) -> String {
        let time = if self.time.is_empty() {
            "??:??".to_string()
        } else {
            self.time.clone()
        };
        match self.frequency {
            Frequency::Daily => format!("daily {time}"),
            Frequency::Weekly => format!(
                "weekly {} {time}",
                weekday_name(self.weekday.unwrap_or(1)).unwrap_or("Mon")
            ),
            Frequency::Monthly => format!("monthly day {} {time}", self.day.unwrap_or(1)),
        }
    }
}

/// English short name for an ISO weekday.
pub fn weekday_name(weekday: u8) -> Option<&'static str> {
    Some(match weekday {
        1 => "Mon",
        2 => "Tue",
        3 => "Wed",
        4 => "Thu",
        5 => "Fri",
        6 => "Sat",
        7 => "Sun",
        _ => return None,
    })
}
