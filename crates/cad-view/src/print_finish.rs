//! "Done by" time for a sliced print, from the computer's local clock.
//! The maths is pure so it can be tested; only `read_clock` talks to the system.

use std::time::Instant;

/// Quiet hours: 11:00 PM up to (not including) 7:00 AM.
const QUIET_FROM: u32 = 23 * 60;
const QUIET_UNTIL: u32 = 7 * 60;
const DAY: u64 = 24 * 60;
const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

#[derive(Clone, Debug, PartialEq)]
pub struct Finish {
    /// "2:45 AM"
    pub time: String,
    /// 0 = same day, 1 = tomorrow, and so on.
    pub day_offset: u32,
    /// Short day name of the finish day, "Sun".
    pub day: &'static str,
    /// Lands in quiet hours (11 PM to 7 AM).
    pub overnight: bool,
}

/// "12:00 AM", "2:45 PM".
pub fn clock_text(minute_of_day: u32) -> String {
    let m = minute_of_day % 1440;
    let (h, min) = (m / 60, m % 60);
    let (h12, ampm) = match h {
        0 => (12, "AM"),
        1..=11 => (h, "AM"),
        12 => (12, "PM"),
        _ => (h - 12, "PM"),
    };
    format!("{h12}:{min:02} {ampm}")
}

/// When a print starting at `start_min` (minutes after midnight) on `weekday`
/// (1 = Mon … 7 = Sun) and lasting `seconds` will finish.
pub fn finish_time(start_min: u32, weekday: u32, seconds: u64) -> Finish {
    let total = u64::from(start_min % 1440) + seconds.div_ceil(60);
    let minute = (total % DAY) as u32;
    let day_offset = (total / DAY) as u32;
    let day = DAYS[((weekday.clamp(1, 7) - 1 + day_offset) % 7) as usize];
    Finish {
        time: clock_text(minute),
        day_offset,
        day,
        overnight: minute >= QUIET_FROM || minute < QUIET_UNTIL,
    }
}

impl Finish {
    /// "Done by about 2:45 AM tomorrow (Sun)".
    pub fn sentence(&self) -> String {
        let when = match self.day_offset {
            0 => "today".to_string(),
            1 => format!("tomorrow ({})", self.day),
            n => format!("on {} ({n} days from now)", self.day),
        };
        format!("Done by about {} {when}", self.time)
    }
}

/// The start time picked as hour:minute is taken as the next time that clock
/// reads that way: later today, or tomorrow if it has already passed.
pub fn picked_start(now_min: u32, now_weekday: u32, picked_min: u32) -> (u32, u32) {
    if picked_min >= now_min {
        (picked_min, now_weekday)
    } else {
        (picked_min, now_weekday % 7 + 1)
    }
}

/// Parse `date "+%H %M %S %u"` output into (minute of day, weekday).
fn parse_clock(text: &str) -> Option<(u32, u32)> {
    let mut parts = text.split_whitespace().map(|p| p.parse::<u32>().ok());
    let (h, m, _s, wd) = (parts.next()??, parts.next()??, parts.next()??, parts.next()??);
    (h < 24 && m < 60 && (1..=7).contains(&wd)).then_some((h * 60 + m, wd))
}

fn read_clock() -> Option<(u32, u32)> {
    let out = std::process::Command::new("date").arg("+%H %M %S %u").output().ok()?;
    parse_clock(&String::from_utf8_lossy(&out.stdout))
}

/// What the user chose, plus the clock reading it works from.
#[derive(Clone, Debug)]
pub struct FinishSettings {
    pub later: bool,
    pub hour: u32,
    pub minute: u32,
    clock: Option<(Instant, u32, u32)>,
}

impl Default for FinishSettings {
    fn default() -> Self {
        FinishSettings { later: false, hour: 22, minute: 0, clock: None }
    }
}

impl FinishSettings {
    /// Local time, read again only when the last reading is over a minute old.
    fn now(&mut self) -> Option<(u32, u32)> {
        if let Some((at, m, wd)) = self.clock {
            let passed = (at.elapsed().as_secs() / 60) as u32;
            if passed < 1 {
                return Some((m, wd));
            }
        }
        let (m, wd) = read_clock()?;
        self.clock = Some((Instant::now(), m, wd));
        Some((m, wd))
    }

    pub fn finish(&mut self, seconds: u64) -> Option<Finish> {
        let (now, wd) = self.now()?;
        let (start, wd) = if self.later {
            picked_start(now, wd, self.hour * 60 + self.minute)
        } else {
            (now, wd)
        };
        Some(finish_time(start, wd, seconds))
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, seconds: u64) {
        ui.horizontal_wrapped(|ui| {
            ui.label("Start at");
            ui.selectable_value(&mut self.later, false, "Now");
            ui.selectable_value(&mut self.later, true, "A set time");
            if self.later {
                ui.add(egui::DragValue::new(&mut self.hour).clamp_range(0..=23).custom_formatter(|v, _| format!("{:02}", v as u32)))
                    .on_hover_text("Hour, 24-hour clock");
                ui.label(":");
                ui.add(egui::DragValue::new(&mut self.minute).clamp_range(0..=59).custom_formatter(|v, _| format!("{:02}", v as u32)))
                    .on_hover_text("Minute");
            }
        });
        match self.finish(seconds) {
            Some(f) => {
                ui.label(f.sentence());
                if f.overnight {
                    ui.colored_label(
                        egui::Color32::from_rgb(240, 190, 90),
                        "Finishes overnight — check your printer is safe to leave.",
                    );
                }
            }
            None => {
                ui.weak("Couldn’t read the clock, so no finish time.");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: u64 = 3600;

    #[test]
    fn rolls_past_midnight_into_tomorrow() {
        // Sat 10:30 PM + 4 h 15 min = Sun 2:45 AM.
        let f = finish_time(22 * 60 + 30, 6, 4 * H + 15 * 60);
        assert_eq!((f.time.as_str(), f.day_offset, f.day, f.overnight), ("2:45 AM", 1, "Sun", true));
        assert_eq!(f.sentence(), "Done by about 2:45 AM tomorrow (Sun)");
    }

    #[test]
    fn same_day_finish_says_today() {
        let f = finish_time(9 * 60, 3, 2 * H);
        assert_eq!(f.sentence(), "Done by about 11:00 AM today");
        assert!(!f.overnight);
    }

    #[test]
    fn a_30_hour_print_lands_on_monday() {
        // Sun 12:00 PM + 30 h = Mon 6:00 PM, one day later.
        let f = finish_time(12 * 60, 7, 30 * H);
        assert_eq!((f.time.as_str(), f.day_offset, f.day), ("6:00 PM", 1, "Mon"));
        // Fri 12:00 PM + 54 h = Sun 6:00 PM, two days later.
        let f = finish_time(12 * 60, 5, 54 * H);
        assert_eq!((f.day_offset, f.day), (2, "Sun"));
        assert_eq!(f.sentence(), "Done by about 6:00 PM on Sun (2 days from now)");
    }

    #[test]
    fn exactly_midnight_reads_12_am() {
        let f = finish_time(22 * 60, 2, 2 * H);
        assert_eq!((f.time.as_str(), f.day_offset, f.day, f.overnight), ("12:00 AM", 1, "Wed", true));
        assert_eq!(clock_text(12 * 60), "12:00 PM");
    }

    #[test]
    fn zero_duration_finishes_at_the_start() {
        let f = finish_time(14 * 60 + 5, 1, 0);
        assert_eq!((f.time.as_str(), f.day_offset, f.day, f.overnight), ("2:05 PM", 0, "Mon", false));
    }

    #[test]
    fn partial_minutes_round_up() {
        assert_eq!(finish_time(60, 1, 61).time, "1:02 AM");
    }

    #[test]
    fn quiet_hours_boundaries() {
        assert!(!finish_time(22 * 60 + 59, 1, 0).overnight); // 10:59 PM
        assert!(finish_time(23 * 60, 1, 0).overnight); // 11:00 PM
        assert!(finish_time(0, 1, 0).overnight); // 12:00 AM
        assert!(finish_time(6 * 60 + 59, 1, 0).overnight); // 6:59 AM
        assert!(!finish_time(7 * 60, 1, 0).overnight); // 7:00 AM
    }

    #[test]
    fn a_picked_time_that_has_passed_means_tomorrow() {
        assert_eq!(picked_start(20 * 60, 3, 22 * 60), (22 * 60, 3));
        assert_eq!(picked_start(20 * 60, 7, 6 * 60), (6 * 60, 1));
    }

    #[test]
    fn reads_the_date_command_output() {
        assert_eq!(parse_clock("23 05 44 6\n"), Some((23 * 60 + 5, 6)));
        assert_eq!(parse_clock("25 00 00 1"), None);
        assert_eq!(parse_clock("nonsense"), None);
    }
}
