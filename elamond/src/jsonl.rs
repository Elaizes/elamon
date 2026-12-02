//! A log of JSON lines in a file only its owner reads: the activity log and the events. Read as far
//! as its last line break, a line added in one write, written anew with what is kept; a failure to
//! write is said once until a write goes well again.

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use serde::Serialize;

pub struct Lines {
	pub path: PathBuf,
	/// Lines in the file, to know when to write it anew.
	pub count: usize,
	/// What the journal calls it, and what it says is kept while the file can't be written.
	name: &'static str,
	kept: &'static str,
	/// A failed write was said, so the next ones aren't.
	told: bool,
	/// Where the last whole line ends, when something follows it: cut off as the first line is added.
	cut: Option<u64>,
}

impl Lines {
	/// The log in `path`, and its text: each line as far as it is text, lines that don't parse
	/// being the caller's to skip. What follows the last line break (a line a crash or a full disk
	/// cut short) is cut off the file as a line is first added, so that line doesn't run into it
	/// (G157); a command that only reads the log (`elamond values`, `elamond events`) leaves the file
	/// as it is, the service maybe writing it (G188).
	pub fn open(path: PathBuf, name: &'static str, kept: &'static str) -> (Lines, String) {
		let (text, cut) = match fs::read(&path) {
			Ok(bytes) => {
				let whole = bytes.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
				(String::from_utf8_lossy(&bytes[..whole]).into_owned(), (whole < bytes.len()).then_some(whole as u64))
			}
			Err(e) => {
				if e.kind() != io::ErrorKind::NotFound {
					eprintln!("{name}: can't read {}: {e}; starting anew", path.display());
				}
				(String::new(), None)
			}
		};
		(Lines { path, count: 0, name, kept, told: false, cut }, text)
	}

	/// One line more, in one write, so a line is never split by another writer; whether it went.
	pub fn add(&mut self, line: &impl Serialize) -> bool {
		if let Some(at) = self.cut.take()
			&& let Err(e) = fs::OpenOptions::new().write(true).open(&self.path).and_then(|f| f.set_len(at))
		{
			eprintln!("{}: can't cut off the end of {} that isn't a whole line: {e}", self.name, self.path.display());
		}
		let added = append(&self.path, line);
		if added.is_ok() {
			self.count += 1;
		}
		self.said(added)
	}

	/// The file written anew, in one step, with `lines` alone; whether it went.
	pub fn rewrite<T: Serialize>(&mut self, lines: impl IntoIterator<Item = T>) -> bool {
		let mut text = Vec::new();
		let mut count = 0;
		for l in lines {
			text.extend(serde_json::to_vec(&l).unwrap_or_default());
			text.push(b'\n');
			count += 1;
		}
		let written = crate::store::write_private(&self.path, &text);
		self.cut = None;
		if written.is_ok() {
			self.count = count;
		}
		self.said(written)
	}

	fn said(&mut self, result: io::Result<()>) -> bool {
		match result {
			Ok(()) => {
				self.told = false;
				return true;
			}
			Err(e) if !self.told => {
				self.told = true;
				eprintln!("{}: can't write {}: {e}; {} in memory meanwhile", self.name, self.path.display(), self.kept);
			}
			Err(_) => {}
		}
		false
	}
}

/// One line more in a file only its owner reads, in one write.
pub fn append(path: &Path, line: &impl Serialize) -> io::Result<()> {
	if let Some(dir) = path.parent() {
		crate::store::private_dir(dir)?;
	}
	let mut bytes = serde_json::to_vec(line).map_err(io::Error::other)?;
	bytes.push(b'\n');
	fs::OpenOptions::new().append(true).create(true).mode(0o600).open(path)?.write_all(&bytes)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_line_cut_short_is_cut_off_and_the_next_one_starts_anew() {
		let dir = std::env::temp_dir().join(format!("elamond-jsonl-{}", std::process::id()));
		fs::create_dir_all(&dir).unwrap();
		let path = dir.join("log.jsonl");
		fs::write(&path, "{\"n\":1}\n{\"n\":2}\n{\"n\":").unwrap();
		// Read: the file stays as it is, the service maybe writing its end (G188).
		let (_, text) = Lines::open(path.clone(), "test", "kept");
		assert_eq!(text, "{\"n\":1}\n{\"n\":2}\n");
		assert!(fs::read_to_string(&path).unwrap().ends_with("{\"n\":"));
		let (mut log, _) = Lines::open(path.clone(), "test", "kept");
		log.add(&serde_json::json!({ "n": 3 }));
		assert_eq!(fs::read_to_string(&path).unwrap(), "{\"n\":1}\n{\"n\":2}\n{\"n\":3}\n");
		log.rewrite([serde_json::json!({ "n": 3 })]);
		assert_eq!((fs::read_to_string(&path).unwrap().as_str(), log.count), ("{\"n\":3}\n", 1));
		fs::remove_dir_all(&dir).unwrap();
	}
}
