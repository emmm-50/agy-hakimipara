//! The host supplies the only clock. Use UTC+8 civil dates and the original
//! inclusive five-minute window, with no catch-up across midnight.
use chrono::{DateTime, Datelike, Duration, NaiveDate, NaiveDateTime, NaiveTime};
use serde_json::Value;

pub(super) fn local(now: i64) -> Option<NaiveDateTime> {
    DateTime::from_timestamp_millis(now)?
        .naive_utc()
        .checked_add_signed(Duration::hours(8))
}

pub(super) fn time(raw: &str) -> Option<NaiveTime> {
    let (h, m) = raw.trim().split_once([':', '：'])?;
    let (h, m) = (h.trim(), m.trim());
    if !(1..=2).contains(&h.len())
        || m.len() != 2
        || !h.bytes().chain(m.bytes()).all(|b| b.is_ascii_digit())
    {
        return None;
    }
    NaiveTime::from_hms_opt(h.parse().ok()?, m.parse().ok()?, 0)
}
pub(super) fn date(raw: &str, at: NaiveTime, now: i64) -> Option<NaiveDate> {
    if raw.trim().is_empty() {
        let local = local(now)?;
        return if at > local.time() {
            Some(local.date())
        } else {
            local.date().succ_opt()
        };
    }
    let day = NaiveDate::parse_from_str(raw.trim(), "%Y-%m-%d").ok()?;
    (day.year() >= 100 && day.to_string() == raw.trim() && raw.trim().len() == 10).then_some(day)
}
pub(super) fn next(row: &Value, now: i64) -> Option<i64> {
    if row["enabled"] != true {
        return None;
    }
    let local = local(now)?;
    let at = time(row["time"].as_str()?)?;
    let kind = row["scheduleType"].as_str()?;
    let once = kind == "once";
    let mut day = if once {
        date(row["date"].as_str()?, at, now)?
    } else {
        local.date()
    };
    for _ in 0..4 {
        if day < local.date() {
            return None;
        }
        let target = day.and_time(at);
        if row["lastTriggeredDate"] != day.to_string()
            && !(kind == "weekdays" && day.weekday().number_from_monday() > 5)
            && local.signed_duration_since(target).num_minutes() <= 5
        {
            let due = target
                .checked_sub_signed(Duration::hours(8))?
                .and_utc()
                .timestamp_millis();
            return Some(due.max(now));
        }
        if once {
            return None;
        }
        day = day.succ_opt()?;
    }
    None
}
