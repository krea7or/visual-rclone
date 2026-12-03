//! When a scheduled task is due. Pure functions on local time so they are easy to test.

use chrono::{DateTime, Datelike, Duration, Local, NaiveDateTime, NaiveTime, TimeZone};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Schedule {
    pub enabled: bool,
    /// "interval" | "daily" | "weekly"
    pub kind: String,
    /// For "interval".
    pub every_minutes: u32,
    /// "HH:MM" for "daily" and "weekly".
    pub time: String,
    /// For "weekly": 0 = domingo … 6 = sábado.
    pub days: Vec<u8>,
}

impl Schedule {
    pub fn validate(&self) -> Result<(), String> {
        if !self.enabled {
            return Ok(());
        }
        match self.kind.as_str() {
            "interval" if self.every_minutes < 5 => Err("El intervalo mínimo es de 5 minutos.".into()),
            "interval" => Ok(()),
            "daily" | "weekly" => {
                parse_time(&self.time).ok_or("Escribe la hora como HH:MM, por ejemplo 02:30.")?;
                if self.kind == "weekly" && self.days.is_empty() {
                    return Err("Elige al menos un día de la semana.".into());
                }
                Ok(())
            }
            other => Err(format!("Tipo de programación desconocido: {other}")),
        }
    }

    fn day_allowed(&self, weekday_from_sunday: u32) -> bool {
        self.kind != "weekly" || self.days.contains(&(weekday_from_sunday as u8))
    }
}

fn parse_time(s: &str) -> Option<NaiveTime> {
    NaiveTime::parse_from_str(s.trim(), "%H:%M").ok()
}

/// Most recent calendar slot at or before `now`.
pub fn latest_slot_naive(s: &Schedule, now: NaiveDateTime) -> Option<NaiveDateTime> {
    let t = parse_time(&s.time)?;
    (0..=7).map(|d| now.date() - Duration::days(d)).find_map(|date| {
        let at = date.and_time(t);
        (at <= now && s.day_allowed(date.weekday().num_days_from_sunday())).then_some(at)
    })
}

/// First calendar slot strictly after `now`.
pub fn next_slot_naive(s: &Schedule, now: NaiveDateTime) -> Option<NaiveDateTime> {
    let t = parse_time(&s.time)?;
    (0..=7).map(|d| now.date() + Duration::days(d)).find_map(|date| {
        let at = date.and_time(t);
        (at > now && s.day_allowed(date.weekday().num_days_from_sunday())).then_some(at)
    })
}

fn to_ms(n: NaiveDateTime) -> Option<u64> {
    Local.from_local_datetime(&n).earliest().map(|d| d.timestamp_millis().max(0) as u64)
}

/// Whether the task should start now. A calendar slot missed while the app was
/// closed runs once, at the next opportunity.
pub fn is_due(s: &Schedule, now: DateTime<Local>, last_triggered_ms: u64) -> bool {
    if !s.enabled {
        return false;
    }
    let now_ms = now.timestamp_millis().max(0) as u64;
    match s.kind.as_str() {
        "interval" => now_ms.saturating_sub(last_triggered_ms) >= u64::from(s.every_minutes) * 60_000,
        "daily" | "weekly" => latest_slot_naive(s, now.naive_local())
            .and_then(to_ms)
            .is_some_and(|slot| slot > last_triggered_ms),
        _ => false,
    }
}

pub fn next_run(s: &Schedule, now: DateTime<Local>, last_triggered_ms: u64) -> Option<u64> {
    if !s.enabled {
        return None;
    }
    let now_ms = now.timestamp_millis().max(0) as u64;
    match s.kind.as_str() {
        "interval" => Some((last_triggered_ms + u64::from(s.every_minutes) * 60_000).max(now_ms)),
        "daily" | "weekly" => {
            if is_due(s, now, last_triggered_ms) {
                Some(now_ms)
            } else {
                next_slot_naive(s, now.naive_local()).and_then(to_ms)
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    fn at(y: i32, m: u32, d: u32, h: u32, min: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(y, m, d).unwrap().and_hms_opt(h, min, 0).unwrap()
    }

    fn sched(kind: &str, time: &str, days: Vec<u8>) -> Schedule {
        Schedule { enabled: true, kind: kind.into(), every_minutes: 60, time: time.into(), days }
    }

    #[test]
    fn daily_slots() {
        let s = sched("daily", "02:30", vec![]);
        // 2026-12-03 is a Thursday.
        assert_eq!(latest_slot_naive(&s, at(2026, 12, 3, 10, 0)), Some(at(2026, 12, 3, 2, 30)));
        assert_eq!(latest_slot_naive(&s, at(2026, 12, 3, 1, 0)), Some(at(2026, 12, 2, 2, 30)));
        assert_eq!(next_slot_naive(&s, at(2026, 12, 3, 10, 0)), Some(at(2026, 12, 4, 2, 30)));
    }

    #[test]
    fn weekly_slots_respect_days() {
        // Mondays (1) and Fridays (5).
        let s = sched("weekly", "20:00", vec![1, 5]);
        assert_eq!(latest_slot_naive(&s, at(2026, 12, 3, 21, 0)), Some(at(2026, 11, 30, 20, 0)));
        assert_eq!(next_slot_naive(&s, at(2026, 12, 3, 21, 0)), Some(at(2026, 12, 4, 20, 0)));
    }

    #[test]
    fn validation() {
        assert!(sched("daily", "25:00", vec![]).validate().is_err());
        assert!(sched("weekly", "08:00", vec![]).validate().is_err());
        let mut s = sched("interval", "", vec![]);
        s.every_minutes = 1;
        assert!(s.validate().is_err());
        s.every_minutes = 30;
        assert!(s.validate().is_ok());
    }

    #[test]
    fn interval_due() {
        let mut s = sched("interval", "", vec![]);
        s.every_minutes = 30;
        let now = Local::now();
        let ms = now.timestamp_millis() as u64;
        assert!(!is_due(&s, now, ms - 10 * 60_000));
        assert!(is_due(&s, now, ms - 31 * 60_000));
    }
}
