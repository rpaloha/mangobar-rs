use chrono::{DateTime, Datelike, Timelike, Utc};
use std::f64::consts::TAU;

pub fn temperature(time: DateTime<Utc>, latitude: f64, longitude: f64) -> u16 {
    // NOAA fractional-year approximation for the equation of time and solar declination.
    let minutes = f64::from(time.num_seconds_from_midnight()) / 60.0;
    let days = if time.date_naive().leap_year() {
        366.0
    } else {
        365.0
    };
    let year = TAU / days * (f64::from(time.ordinal0()) + minutes / 1440.0 - 0.5);
    let equation = 229.18
        * (0.000075 + 0.001868 * year.cos()
            - 0.032077 * year.sin()
            - 0.014615 * (2.0 * year).cos()
            - 0.040849 * (2.0 * year).sin());
    let declination = 0.006918 - 0.399912 * year.cos() + 0.070257 * year.sin()
        - 0.006758 * (2.0 * year).cos()
        + 0.000907 * (2.0 * year).sin()
        - 0.002697 * (3.0 * year).cos()
        + 0.00148 * (3.0 * year).sin();
    let hour_angle = ((minutes + equation + 4.0 * longitude) / 4.0 - 180.0).to_radians();
    let latitude = latitude.to_radians();
    let elevation = (latitude.sin() * declination.sin()
        + latitude.cos() * declination.cos() * hour_angle.cos())
    .clamp(-1.0, 1.0)
    .asin()
    .to_degrees();
    // Transition from twilight to daylight, including the horizon correction.
    let daylight = ((elevation + 6.833) / 9.0).clamp(0.0, 1.0);
    4500 + 10 * (daylight * 200.0).round() as u16
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn dublin_winter_has_a_gradual_morning_transition() {
        let temp = |hour, minute| {
            temperature(
                Utc.with_ymd_and_hms(2026, 12, 7, hour, minute, 0).unwrap(),
                53.3,
                -6.3,
            )
        };
        assert_eq!(temp(2, 0), 4500);
        assert!(temp(8, 0) > 4500 && temp(8, 0) < 6500);
        assert_eq!(temp(12, 0), 6500);
        assert_eq!(temp(20, 0), 4500);
    }

    #[test]
    fn polar_day_and_night_need_no_sunrise_event() {
        let at_noon = |month| Utc.with_ymd_and_hms(2026, month, 21, 12, 0, 0).unwrap();
        assert_eq!(temperature(at_noon(6), 85.0, 0.0), 6500);
        assert_eq!(temperature(at_noon(12), 85.0, 0.0), 4500);
    }
}
