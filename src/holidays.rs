use gtk::glib;

pub fn mark_irish_holidays(calendar: &gtk::Calendar, date: &glib::DateTime) {
    calendar.clear_marks();
    if date.year() < 2023 {
        return;
    }
    for (month, day) in irish_public_holidays(date.year()) {
        if month == date.month() {
            calendar.mark_day(day as u32);
        }
    }
}

fn weekday(year: i32, month: i32, day: i32) -> i32 {
    glib::DateTime::from_utc(year, month, day, 12, 0, 0.0)
        .expect("valid calendar date")
        .day_of_week()
}

fn first_monday(year: i32, month: i32) -> i32 {
    1 + (1 - weekday(year, month, 1)).rem_euclid(7)
}

// Oudin's Gregorian Easter algorithm, as documented by the US Naval Observatory.
fn easter_monday(year: i32) -> (i32, i32) {
    let century = year / 100;
    let lunar_cycle = year % 19;
    let correction = (century - 17) / 25;
    let moon = (century - century / 4 - (century - correction) / 3 + 19 * lunar_cycle + 15) % 30;
    let moon =
        moon - (moon / 28) * (1 - (moon / 28) * (29 / (moon + 1)) * ((21 - lunar_cycle) / 11));
    let weekday = (year + year / 4 + moon + 2 - century + century / 4) % 7;
    let offset = moon - weekday;
    let month = 3 + (offset + 40) / 44;
    let day = offset + 28 - 31 * (month / 4);
    if month == 3 && day == 31 {
        (4, 1)
    } else {
        (month, day + 1)
    }
}

// Recurring public holidays in the Republic of Ireland from 2023 onward.
// https://www.workplacerelations.ie/en/what_you_should_know/public-holidays/
fn irish_public_holidays(year: i32) -> [(i32, i32); 10] {
    let st_brigid = if weekday(year, 2, 1) == 5 {
        1
    } else {
        first_monday(year, 2)
    };
    [
        (1, 1),
        (2, st_brigid),
        (3, 17),
        easter_monday(year),
        (5, first_monday(year, 5)),
        (6, first_monday(year, 6)),
        (8, first_monday(year, 8)),
        (10, 31 - (weekday(year, 10, 31) - 1)),
        (12, 25),
        (12, 26),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn irish_public_holidays_match_2027() {
        assert_eq!(
            irish_public_holidays(2027),
            [
                (1, 1),
                (2, 1),
                (3, 17),
                (3, 29),
                (5, 3),
                (6, 7),
                (8, 2),
                (10, 25),
                (12, 25),
                (12, 26),
            ]
        );
    }

    #[test]
    fn handles_friday_st_brigids_day_and_easter_month_boundary() {
        assert_eq!(irish_public_holidays(2030)[1], (2, 1));
        assert_eq!(easter_monday(2024), (4, 1));
        assert_eq!(easter_monday(2026), (4, 6));
    }
}
