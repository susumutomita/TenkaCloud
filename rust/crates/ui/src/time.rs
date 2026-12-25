//! Moments as people read them.

use tenkacloud_core::js::parse_date;

use crate::i18n::Locale;

/// Milliseconds since 1970.
pub fn now() -> i64 {
    #[cfg(target_arch = "wasm32")]
    return js_sys::Date::now() as i64;
    #[cfg(not(target_arch = "wasm32"))]
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |passed| passed.as_millis() as i64)
}

/// Date and time where the reader is, or the moment itself when it cannot be read.
pub fn local(moment: &str) -> String {
    match parse_date(moment) {
        Some(at) => written(at).unwrap_or_else(|| moment.to_owned()),
        None => moment.to_owned(),
    }
}

/// Only the time of day where the reader is.
pub fn time_of_day(at: i64) -> String {
    let whole = written(at).unwrap_or_default();
    match whole.split_once(' ') {
        Some((_, time)) => time.to_owned(),
        None => whole,
    }
}

#[cfg(target_arch = "wasm32")]
fn written(at: i64) -> Option<String> {
    let date = js_sys::Date::new(&(at as f64).into());
    let two = |value: u32| format!("{value:02}");
    Some(format!(
        "{}-{}-{} {}:{}:{}",
        date.get_full_year(),
        two(date.get_month() + 1),
        two(date.get_date()),
        two(date.get_hours()),
        two(date.get_minutes()),
        two(date.get_seconds())
    ))
}

#[cfg(not(target_arch = "wasm32"))]
fn written(at: i64) -> Option<String> {
    // A test has no place, so it reads the time of Greenwich.
    let iso = tenkacloud_core::js::iso(at);
    Some(iso.get(..19)?.replace('T', " "))
}

/// What a field for date and time holds, `2026-03-29T02:30`, as moments where the reader is. When
/// clocks change there is none, or there are two.
pub fn moments_of(picked: &str) -> Vec<i64> {
    let Some(near) = read(picked) else {
        return Vec::new();
    };
    let shown = |at: i64| written(at).map(|text| text.replace(' ', "T"));
    // Clocks change by at most two hours, in steps of half an hour.
    let around = (-4..=4).map(|steps| near + steps * 30 * 60_000);
    let same = |at: &i64| shown(*at).is_some_and(|text| text.starts_with(picked));
    around.filter(same).collect()
}

#[cfg(target_arch = "wasm32")]
fn read(picked: &str) -> Option<i64> {
    let at = js_sys::Date::new(&picked.into()).get_time();
    at.is_finite().then_some(at as i64)
}

#[cfg(not(target_arch = "wasm32"))]
fn read(picked: &str) -> Option<i64> {
    parse_date(&format!("{picked}:00Z"))
}

/// The name of the time zone where the reader is.
pub fn zone() -> Option<String> {
    #[cfg(target_arch = "wasm32")]
    {
        let format =
            js_sys::Intl::DateTimeFormat::new(&js_sys::Array::new(), &js_sys::Object::new());
        let options = format.resolved_options();
        js_sys::Reflect::get(&options, &"timeZone".into())
            .ok()?
            .as_string()
    }
    #[cfg(not(target_arch = "wasm32"))]
    Some("UTC".into())
}

/// Date and time in a time zone, with its name.
pub fn in_zone(moment: &str, zone: &str) -> Option<String> {
    let at = parse_date(moment)?;
    #[cfg(target_arch = "wasm32")]
    {
        use wasm_bindgen::JsCast;
        let options = js_sys::Object::new();
        for (name, value) in [
            ("dateStyle", "medium"),
            ("timeStyle", "short"),
            ("timeZone", zone),
        ] {
            let _ = js_sys::Reflect::set(&options, &name.into(), &value.into());
        }
        // A browser may not know the zone yet that somebody chose in a newer one.
        let intl = js_sys::Reflect::get(&js_sys::global(), &"Intl".into()).ok()?;
        let new = js_sys::Reflect::get(&intl, &"DateTimeFormat".into()).ok()?;
        let given = js_sys::Array::of2(&wasm_bindgen::JsValue::UNDEFINED, &options);
        let format =
            js_sys::Reflect::construct(new.unchecked_ref::<js_sys::Function>(), &given).ok()?;
        let format: js_sys::Intl::DateTimeFormat = format.unchecked_into();
        let text = format
            .format()
            .call1(&format, &js_sys::Date::new(&(at as f64).into()))
            .ok()?;
        Some(format!("{} ({zone})", text.as_string()?))
    }
    #[cfg(not(target_arch = "wasm32"))]
    Some(format!("{} ({zone})", written(at)?))
}

/// How long ago, in one unit: "5 min ago".
pub fn ago(moment: Option<&str>, now: i64, locale: Locale) -> String {
    let Some(at) = moment.and_then(parse_date) else {
        return "—".into();
    };
    let minutes = (now - at).max(0) / 60_000;
    let ja = locale == Locale::Ja;
    match (now - at).max(0) / 1000 {
        ..30 if ja => "今".into(),
        ..30 => "just now".into(),
        _ if minutes < 60 && ja => format!("{minutes} 分前"),
        _ if minutes < 60 => format!("{minutes} min ago"),
        _ if minutes < 1440 && ja => format!("{} 時間前", minutes / 60),
        _ if minutes < 1440 => format!("{} h ago", minutes / 60),
        _ if minutes < 43_200 && ja => format!("{} 日前", minutes / 1440),
        _ if minutes < 43_200 => format!("{} d ago", minutes / 1440),
        _ => moment.unwrap_or_default().chars().take(10).collect(),
    }
}

/// `1:05:09`, or `05:09` within the last hour.
pub fn countdown(milliseconds: i64) -> String {
    let seconds = milliseconds.max(0) / 1000;
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_how_long_ago_in_one_unit() {
        let at = parse_date("2026-01-01T00:00:00Z").expect("date");
        let say =
            |seconds: i64, locale| ago(Some("2026-01-01T00:00:00Z"), at + seconds * 1000, locale);
        assert_eq!(say(-5, Locale::En), "just now");
        assert_eq!(say(29, Locale::Ja), "今");
        assert_eq!(say(30, Locale::En), "0 min ago");
        assert_eq!(say(3599, Locale::Ja), "59 分前");
        assert_eq!(say(7200, Locale::En), "2 h ago");
        assert_eq!(say(86_400 * 3, Locale::Ja), "3 日前");
        assert_eq!(say(86_400 * 30, Locale::Ja), "2026-01-01");
        assert_eq!(ago(None, at, Locale::Ja), "—");
        assert_eq!(ago(Some("soon"), at, Locale::Ja), "—");
    }

    #[test]
    fn counts_down_with_hours_only_when_there_are_some() {
        assert_eq!(countdown(3_909_999), "1:05:09");
        assert_eq!(countdown(309_000), "05:09");
        assert_eq!(countdown(-1), "00:00");
    }

    #[test]
    fn reads_what_somebody_picked() {
        let at = parse_date("2026-01-01T09:30:00Z").expect("date");
        assert_eq!(moments_of("2026-01-01T09:30"), [at]);
        assert!(moments_of("").is_empty());
        assert_eq!(
            in_zone("2026-01-01T09:30:00.000Z", "UTC").as_deref(),
            Some("2026-01-01 09:30:00 (UTC)")
        );
    }

    #[test]
    fn shows_what_it_cannot_read() {
        assert_eq!(local("2026-01-01T09:00:00Z"), "2026-01-01 09:00:00");
        assert_eq!(local("soon"), "soon");
    }
}
