//! Reading and writing dates with strptime/strftime formats, as chrono did.

use jiff::civil::Date;

/// Parse `input` as a date in `format`, or `None` if it doesn't fit.
///
/// `%B` takes a full or a short month name (`October` or `Oct`), as it did
/// under chrono; jiff's own `%B` takes only the full one.
pub fn parse(format: &str, input: &str) -> Option<Date> {
    Date::strptime(format, input)
        .or_else(|_| Date::strptime(format.replace("%B", "%b"), input))
        .ok()
}

/// Write `date` in a strftime `format`.
///
/// `%x` and `%v` keep chrono's meaning (`03/05/24`, ` 5-Mar-2024`): jiff
/// writes `%x` differently and has no `%v`. Errors on a specifier that can't
/// write a date, such as `%H`.
pub fn format(format: &str, date: Date) -> Result<String, jiff::Error> {
    let mut chrono_like = String::with_capacity(format.len());
    let mut chars = format.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            chrono_like.push(c);
            continue;
        }
        match chars.next() {
            Some('x') => chrono_like.push_str("%m/%d/%y"),
            Some('v') => chrono_like.push_str("%e-%b-%Y"),
            Some(next) => {
                chrono_like.push('%');
                chrono_like.push(next);
            }
            None => chrono_like.push('%'),
        }
    }
    jiff::fmt::strtime::format(&chrono_like, date)
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    #[test]
    fn full_month_takes_long_or_short_names_in_any_case() {
        let expected = Some(date(2021, 10, 24));
        assert_eq!(parse("%B %d, %Y", "October 24, 2021"), expected);
        assert_eq!(parse("%B %d, %Y", "Oct 24, 2021"), expected);
        assert_eq!(parse("%B %d, %Y", "OCTOBER 24, 2021"), expected);
        assert_eq!(parse("%d %B %Y", "24 oct 2021"), expected);
    }

    #[test]
    fn short_month_takes_only_short_names() {
        assert_eq!(parse("%b %d, %Y", "Oct 24, 2021"), Some(date(2021, 10, 24)));
        assert_eq!(parse("%b %d, %Y", "October 24, 2021"), None);
        assert_eq!(parse("%B %d, %Y", "Sept 1, 2020"), None);
    }

    #[test]
    fn rejects_trailing_text_and_impossible_days() {
        assert_eq!(parse("%Y-%m-%d", "2021-10-24 "), None);
        assert_eq!(parse("%Y-%m-%d", "2021-02-30"), None);
        assert_eq!(parse("%Y", "2021"), None);
    }

    #[test]
    fn writes_x_and_v_as_chrono_did() -> Result<(), jiff::Error> {
        let day = date(2024, 3, 5);
        assert_eq!(format("%x", day)?, "03/05/24");
        assert_eq!(format("%v", day)?, " 5-Mar-2024");
        assert_eq!(format("%%x %%v %-d", day)?, "%x %v 5");
        assert!(format("%H", day).is_err());
        Ok(())
    }
}
