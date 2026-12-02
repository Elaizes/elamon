//! The names of the long ranges (docs/protocol.md, "Range names"): a whole number and `h`, `d` or
//! `y`, or `all`. A widget's `ranges` in `ui` and the `range` of `GET /api/v1/history` are read
//! here; the page (history.js) and the app (HistoryRanges.kt) read them the same way, and
//! fixtures/range-names.json holds what all three are tested on.

/// The ranges graphs and timelines offer.
pub const DEFAULT: [&str; 6] = ["1h", "24h", "7d", "30d", "1y", "all"];

/// The shortest range a name gives: an hour.
pub const LEAST_SECS: u64 = HOUR;
/// The longest but `all`: ten years.
pub const MOST_SECS: u64 = 10 * YEAR;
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
	}
}
