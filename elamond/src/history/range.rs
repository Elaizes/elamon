//! The names of the long ranges (docs/protocol.md, "Range names"): a whole number and `h`, `d` or
//! `y`, or `all`. The settings' `[history] ranges`, a widget's `ranges` in `ui` and the `range` of
//! `GET /api/v1/history` are read here; the page (history.js) and the app (HistoryRanges.kt) read them the same way, and
//! fixtures/range-names.json holds what all three are tested on.

/// The ranges graphs and timelines offer while the settings' `[history] ranges` names none.
pub const DEFAULT: [&str; 6] = ["1h", "24h", "7d", "30d", "1y", "all"];

/// The shortest range a name gives: an hour.
pub const LEAST_SECS: u64 = HOUR;
/// The longest but `all`: ten years.
pub const MOST_SECS: u64 = 10 * YEAR;
/// The names `[history] ranges` takes at most.
pub const MOST_NAMES: usize = 12;
/// The digits a name's number has at most: more can't be within `MOST_SECS`.
const MOST_DIGITS: usize = 6;

const HOUR: u64 = 3600;
const DAY: u64 = 24 * HOUR;
/// A year of a name is 365 days.
const YEAR: u64 = 365 * DAY;

/// What a range's name says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Span {
	/// So many seconds back from now.
	Secs(u64),
	/// All there is.
	All,
}

/// What `name` says, or `None` for what is no range's name: `all`, or a whole number without a
/// leading zero and `h`, `d` or `y` (365 days), `LEAST_SECS` to `MOST_SECS` long.
pub fn span(name: &str) -> Option<Span> {
	if name == "all" {
		return Some(Span::All);
	}
	let (unit, digits) = name.as_bytes().split_last()?;
	let unit = match unit {
		b'h' => HOUR,
		b'd' => DAY,
		b'y' => YEAR,
		_ => return None,
	};
	if digits.is_empty() || digits.len() > MOST_DIGITS || digits[0] == b'0' || !digits.iter().all(u8::is_ascii_digit) {
		return None;
	}
	let secs = digits.iter().fold(0u64, |n, d| n * 10 + u64::from(d - b'0')) * unit;
	(LEAST_SECS..=MOST_SECS).contains(&secs).then_some(Span::Secs(secs))
}

/// What a range's name is, to say what was expected.
pub const WHAT: &str = "a whole number and h, d or y, from 1h to 10y (12h, 7d, 1y), or \"all\"";

/// The shape of a name as a JSON Schema pattern has it; how long it may be, `elamond check` says.
pub const PATTERN: &str = "^([1-9][0-9]{0,5}[hdy]|all)$";

/// What is wrong with `names` as the settings' `[history] ranges`, each with the index of the name
/// it is about (none for the list as a whole): a name that is none, two as long as each other,
/// more than `MOST_NAMES`.
pub fn mistakes(names: &[&str]) -> Vec<(Option<usize>, String)> {
	let mut out = Vec::new();
	if names.len() > MOST_NAMES {
		out.push((None, format!("{} ranges: {MOST_NAMES} at most", names.len())));
	}
	let mut seen: Vec<(Span, &str)> = Vec::new();
	for (i, name) in names.iter().enumerate() {
		match span(name) {
			None => out.push((Some(i), format!("\"{name}\" isn't a range: {WHAT}"))),
			Some(s) => match seen.iter().find(|(had, _)| *had == s) {
				Some((_, first)) if first == name => out.push((Some(i), format!("\"{name}\" is here twice"))),
				Some((_, first)) => out.push((Some(i), format!("\"{name}\" is as long as \"{first}\": one of them is enough"))),
				None => seen.push((s, name)),
			},
		}
	}
	out
}

#[cfg(test)]
pub mod tests {
	use super::*;
	use serde_json::Value;

	/// The names every reader of them is tested on: this one, the page's and the app's.
	fn fixture() -> Value {
		serde_json::from_str(include_str!("../../fixtures/range-names.json")).unwrap()
	}

	#[test]
	fn names_read_as_the_fixture_says() {
		let fx = fixture();
		assert_eq!((fx["least_seconds"].as_u64(), fx["most_seconds"].as_u64()), (Some(LEAST_SECS), Some(MOST_SECS)));
		for case in fx["names"].as_array().unwrap() {
			let name = case["name"].as_str().unwrap();
			let want = case["seconds"].as_u64().map_or(Span::All, Span::Secs);
			assert_eq!(span(name), Some(want), "{name}");
		}
		for name in fx["not_names"].as_array().unwrap() {
			let name = name.as_str().unwrap();
			assert_eq!(span(name), None, "{name:?}");
		}
		// The six there were before a name could be any, as they were.
		let six: Vec<Option<Span>> = [3600, 86_400, 604_800, 2_592_000, 31_536_000].map(|s| Some(Span::Secs(s))).into_iter().chain([Some(Span::All)]).collect();
		assert_eq!(DEFAULT.map(span).to_vec(), six);
		assert!(mistakes(&DEFAULT).is_empty());
	}

	#[test]
	fn a_list_of_them_is_checked_name_by_name_and_as_a_whole() {
		assert!(mistakes(&[]).is_empty());
		assert!(mistakes(&["1h", "12h", "24h", "36h", "48h", "7d", "30d", "1y", "all"]).is_empty());
		assert_eq!(mistakes(&["1h", "90m"]), [(Some(1), format!("\"90m\" isn't a range: {WHAT}"))]);
		assert_eq!(mistakes(&["24h", "7d", "1d"]), [(Some(2), "\"1d\" is as long as \"24h\": one of them is enough".to_string())]);
		assert_eq!(mistakes(&["365d", "1y"]), [(Some(1), "\"1y\" is as long as \"365d\": one of them is enough".to_string())]);
		assert_eq!(mistakes(&["all", "7d", "all"]), [(Some(2), "\"all\" is here twice".to_string())]);
		let hours: Vec<String> = (1..=13).map(|n| format!("{n}h")).collect();
		let hours: Vec<&str> = hours.iter().map(String::as_str).collect();
		assert!(mistakes(&hours[..12]).is_empty());
		assert_eq!(mistakes(&hours), [(None, "13 ranges: 12 at most".to_string())]);
	}

	/// Whether `s` is of `PATTERN`'s shape, for the tests that read a JSON Schema without a regex engine.
	pub fn fits_pattern(s: &str) -> bool {
		let b = s.as_bytes();
		s == "all" || ((2..=MOST_DIGITS + 1).contains(&b.len()) && matches!(b[b.len() - 1], b'h' | b'd' | b'y') && b[0] != b'0' && b[..b.len() - 1].iter().all(u8::is_ascii_digit))
	}

	/// The pattern takes every name; what it takes and isn't one is only too long (`11y`).
	#[test]
	fn the_pattern_is_the_shape_of_a_name() {
		let fx = fixture();
		for case in fx["names"].as_array().unwrap() {
			assert!(fits_pattern(case["name"].as_str().unwrap()), "{case}");
		}
		let shaped: Vec<&str> = fx["not_names"].as_array().unwrap().iter().filter_map(Value::as_str).filter(|n| fits_pattern(n)).collect();
		assert_eq!(shaped, ["87601h", "3651d", "11y", "100y"]);
	}
}
