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
}

impl Lines {
	/// The log in `path`, and its text: each line as far as it is text, lines that don't parse
	/// being the caller's to skip. What follows the last line break (a line a crash or a full disk
	/// cut short) is cut off the file, so the next line doesn't run into it (G157).
	pub fn open(path: PathBuf, name: &'static str, kept: &'static str) -> (Lines, String) {
		let text = match read_whole(&path) {
			Ok(t) => t,
			Err(e) => {
				if e.kind() != io::ErrorKind::NotFound {
					eprintln!("{name}: can't read {}: {e}; starting anew", path.display());
				}
				String::new()
			}
		};
		(Lines { path, count: 0, name, kept, told: false }, text)
	}

	/// One line more, in one write, so a line is never split by another writer; whether it went.
	pub fn add(&mut self, line: &impl Serialize) -> bool {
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

/// The text of `path` up to its last line break, the rest cut off the file.
fn read_whole(path: &Path) -> io::Result<String> {
	let bytes = fs::read(path)?;
	let whole = bytes.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
	if whole < bytes.len() {
		fs::OpenOptions::new().write(true).open(path)?.set_len(whole as u64)?;
	}
	Ok(String::from_utf8_lossy(&bytes[..whole]).into_owned())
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
		let (mut log, text) = Lines::open(path.clone(), "test", "kept");
		assert_eq!(text, "{\"n\":1}\n{\"n\":2}\n");
		log.add(&serde_json::json!({ "n": 3 }));
		assert_eq!(fs::read_to_string(&path).unwrap(), "{\"n\":1}\n{\"n\":2}\n{\"n\":3}\n");
		log.rewrite([serde_json::json!({ "n": 3 })]);
		assert_eq!((fs::read_to_string(&path).unwrap().as_str(), log.count), ("{\"n\":3}\n", 1));
		fs::remove_dir_all(&dir).unwrap();
	}
}
