//! The documents, README.md and docs/*.md, held to the code: their TOML reads as settings, their
//! commands are there, and what a link or the code names in them exists. What an example is, the word
//! after ```toml says:
//!
//! - nothing: a file of its own (elamond.d/mine.toml, say) over the settings elamond starts with;
//! - `more`: goes on in the same file, below the example before it;
//! - `fragment`: a part shown for its form, or of another program's settings: not read.
//!
//! A build of the service alone (Nix builds elamond/ by itself) has no documents to check.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::settings::{join_mistakes, read_over_defaults, Source};

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/..");

/// The documents by their paths from the repository's root, with their texts.
fn documents() -> BTreeMap<String, String> {
	let mut names = vec!["README.md".to_string()];
	for e in std::fs::read_dir(format!("{ROOT}/docs")).into_iter().flatten().flatten() {
		let name = e.file_name().to_string_lossy().into_owned();
		if name.ends_with(".md") {
			names.push(format!("docs/{name}"));
		}
	}
	let read = |n: String| std::fs::read_to_string(format!("{ROOT}/{n}")).ok().map(|t| (n, t));
	let found: BTreeMap<_, _> = names.into_iter().filter_map(read).collect();
	if found.is_empty() {
		eprintln!("the documents aren't beside elamond/ here; not checked");
	}
	found
}

/// A code block: the words after its fence, the line it starts on, and its text as copied.
struct Block<'a> {
	info: &'a str,
	line: usize,
	text: String,
}

/// The code blocks of a document, and the rest of it line by line (a block's lines empty there).
fn split(doc: &str) -> (Vec<Block<'_>>, Vec<&str>) {
	let (mut blocks, mut prose): (Vec<Block>, Vec<&str>) = (Vec::new(), Vec::new());
	let mut open: Option<usize> = None;
	for (i, line) in doc.lines().enumerate() {
		let bare = line.trim_start();
		let indent = line.len() - bare.len();
		match (open, bare.strip_prefix("```")) {
			(None, Some(info)) => {
				open = Some(indent);
				blocks.push(Block { info: info.trim(), line: i + 1, text: String::new() });
			}
			(Some(_), Some("")) => open = None,
			(Some(by), _) => {
				let text = &mut blocks.last_mut().unwrap().text;
				text.push_str(&line[by.min(indent)..]);
				text.push('\n');
			}
			(None, None) => {
				prose.push(line);
				continue;
			}
		}
		prose.push("");
	}
	assert!(open.is_none(), "a code block is never closed");
	(blocks, prose)
}

/// The `code` spans of some prose, which may run over a line's end.
fn spans(prose: &[&str]) -> Vec<String> {
	prose.join("\n").split("\n\n").flat_map(|p| p.split('`').skip(1).step_by(2).map(|s| s.replace('\n', " ")).collect::<Vec<_>>()).collect()
}

/// The anchors of a document: its headings as GitHub names them, and those written out.
fn anchors(doc: &str) -> BTreeSet<String> {
	let mut out = BTreeSet::new();
	for line in split(doc).1 {
		if let Some(id) = line.strip_prefix("<a id=\"").and_then(|l| l.split('"').next()) {
			out.insert(id.to_string());
		}
		let Some(title) = heading(line) else { continue };
		let kept = title.to_lowercase().chars().filter(|c| c.is_alphanumeric() || " -_".contains(*c)).collect::<String>().replace(' ', "-");
		let same = (0..).map(|n| if n == 0 { kept.clone() } else { format!("{kept}-{n}") }).find(|a| !out.contains(a));
		out.extend(same);
	}
	out
}

fn heading(line: &str) -> Option<&str> {
	let title = line.trim_start_matches('#');
	(title.len() < line.len()).then(|| title.strip_prefix(' ')).flatten()
}

/// What stands after each `mark` of `text`, up to one of `ends`.
fn after<'a>(text: &'a str, mark: &str, ends: &[char]) -> Vec<&'a str> {
	text.split(mark).skip(1).filter_map(|rest| rest.find(ends).map(|n| &rest[..n])).collect()
}

/// The code and scripts that send people to the documents.
fn code_files() -> Vec<PathBuf> {
	fn walk(p: &Path, out: &mut Vec<PathBuf>) {
		if p.is_dir() {
			std::fs::read_dir(p).into_iter().flatten().flatten().for_each(|e| walk(&e.path(), out));
		} else if p.extension().and_then(|e| e.to_str()).is_some_and(|e| ["rs", "toml", "js", "mjs", "py", "html", "kt", "xml", "sh", "yml", "nix", "service"].contains(&e)) {
			out.push(p.to_path_buf());
		}
	}
	let mut out = Vec::new();
	for p in ["app/src", "elamond/src", "elamond/web", "elamond/dist", "nix", "maestro", ".github", "install.sh", "flake.nix"] {
		walk(&Path::new(ROOT).join(p), &mut out);
	}
	// This file's own marks aren't references.
	out.retain(|p| !p.ends_with("src/docs.rs"));
	out
}

#[test]
fn every_toml_example_reads_as_settings() {
	let mut wrong = Vec::new();
	for (name, doc) in documents() {
		let mut file = String::new();
		for b in split(&doc).0.iter().filter(|b| b.info.split(' ').next() == Some("toml")) {
			match b.info {
				"toml" => file = b.text.clone(),
				"toml more" => file.push_str(&b.text),
				"toml fragment" => continue,
				other => {
					wrong.push(format!("{name}:{}: ```{other} is none of toml, toml more and toml fragment", b.line));
					continue;
				}
			}
			if let Err(m) = read_over_defaults(&[Source::new("example", file.as_str())]) {
				wrong.push(format!("{name}:{}: {}", b.line, join_mistakes(&m)));
			}
		}
	}
	assert!(wrong.is_empty(), "examples that don't read as settings:\n{}", wrong.join("\n"));
}

#[test]
fn every_elamond_command_is_in_its_help() {
	let mut wrong = BTreeSet::new();
	for (name, doc) in documents() {
		let (blocks, prose) = split(&doc);
		let lines = blocks.iter().filter(|b| ["sh", ""].contains(&b.info)).flat_map(|b| b.text.lines()).map(|l| l.split(" #").next().unwrap_or(l).to_string());
		for line in lines.chain(spans(&prose)) {
			let words: Vec<&str> = line.split_whitespace().map(|w| w.trim_end_matches([';', '.', ',', ')', '"'])).collect();
			// Where a command stands: first, or after what ends the one before it.
			let first = |i: usize| i == 0 || ["&&", "||", "|", "$", "sudo"].contains(&words[i - 1]);
			for (i, _) in words.iter().enumerate().filter(|(i, w)| first(*i) && (**w == "elamond" || w.ends_with("/elamond"))) {
				let rest: Vec<&str> = words[i + 1..].iter().copied().take_while(|w| !["|", "||", "&&", ">"].contains(w)).collect();
				let Some(command) = rest.first().filter(|w| w.starts_with(|c: char| c.is_ascii_lowercase() || c == '-')) else { continue };
				if !crate::HELP.contains(&format!("  elamond {command}")) {
					wrong.insert(format!("{name}: elamond {command}"));
				}
				for flag in rest.iter().filter(|w| w.starts_with("--")) {
					if !crate::HELP.contains(*flag) {
						wrong.insert(format!("{name}: elamond {command} … {flag}"));
					}
				}
			}
		}
	}
	assert!(wrong.is_empty(), "not in `elamond help`:\n{}", wrong.into_iter().collect::<Vec<_>>().join("\n"));
}

#[test]
fn every_link_and_section_named_is_there() {
	let docs = documents();
	if docs.is_empty() {
		return;
	}
	let anchors: BTreeMap<&str, BTreeSet<String>> = docs.iter().map(|(n, d)| (n.as_str(), anchors(d))).collect();
	let mut wrong = Vec::new();
	for (name, doc) in &docs {
		let prose = split(doc).1.join("\n");
		for target in after(&prose, "](", &[')']).into_iter().chain(after(&prose, " src=\"", &['"'])) {
			if target.contains("://") {
				continue;
			}
			let (path, anchor) = target.split_once('#').map_or((target, None), |(p, a)| (p, Some(a)));
			let mut to = PathBuf::from(name);
			if !path.is_empty() {
				to.pop();
				for part in Path::new(path).components() {
					if part == std::path::Component::ParentDir { to.pop(); } else { to.push(part) }
				}
			}
			let there = Path::new(ROOT).join(&to).exists();
			let found = anchor.is_none_or(|a| to.to_str().and_then(|t| anchors.get(t)).is_some_and(|s| s.contains(a)));
			if !there || !found {
				wrong.push(format!("{name}: {target}"));
			}
		}
	}
	// The code names a section by its title, `(docs/config.md, "Levels")`, `(guide, "Install")`, or
	// links to it.
	for file in code_files() {
		let Ok(text) = std::fs::read_to_string(&file) else { continue };
		// As one line: a comment names a section over a line's end, a string escapes its quotes.
		let text = text.lines().map(|l| l.trim_start().trim_start_matches(['/', '!', '*', '#']).trim_start()).collect::<Vec<_>>().join(" ").replace("\\\"", "\"");
		let shown = file.strip_prefix(ROOT).unwrap_or(&file).display().to_string();
		for name in text.split("docs/").skip(1).filter_map(|r| r.split_once(".md")).map(|(n, _)| n).filter(|n| n.chars().all(|c| c.is_ascii_lowercase())) {
			if !anchors.contains_key(format!("docs/{name}.md").as_str()) {
				wrong.push(format!("{shown}: docs/{name}.md"));
			}
		}
		for doc in anchors.keys().filter(|d| d.starts_with("docs/")) {
			let base = doc.trim_start_matches("docs/");
			let ends = |c: char| !(c.is_ascii_alphanumeric() || "-_".contains(c));
			for a in text.split(&format!("{base}#")).skip(1).map(|r| r.split(ends).next().unwrap_or("")) {
				if !anchors[doc].contains(a) {
					wrong.push(format!("{shown}: {base}#{a}"));
				}
			}
			let titles: BTreeSet<String> = split(&docs[*doc]).1.into_iter().filter_map(heading).map(|t| t.replace('`', "")).collect();
			let marks = [format!("{base}, \""), format!("{base} \"")];
			let named = marks.iter().flat_map(|m| after(&text, m, &['"']));
			let guide = if base == "guide.md" { after(&text, "guide, \"", &['"']) } else { Vec::new() };
			for t in named.chain(guide).filter(|t| !titles.contains(*t)) {
				wrong.push(format!("{shown}: {base}, \"{t}\""));
			}
		}
		wrong.extend(after(&text, "guide, section ", &[')']).into_iter().map(|n| format!("{shown}: a section of the guide by its number, {n}")));
	}
	assert!(wrong.is_empty(), "leads nowhere:\n{}", wrong.join("\n"));
}

#[test]
fn the_protocol_has_every_error_with_its_status() {
	let docs = documents();
	let Some(doc) = docs.get("docs/protocol.md") else { return };
	let mut told = BTreeSet::new();
	for row in split(doc).1.into_iter().skip_while(|l| heading(l) != Some("Errors")) {
		let Some((status, codes)) = row.strip_prefix("| ").and_then(|r| r.split_once(" | ")) else { continue };
		let Ok(status) = status.parse::<u16>() else { continue };
		// What stands in brackets tells of the code before it.
		let (mut bare, mut depth) = (String::new(), 0);
		for c in codes.chars() {
			match c {
				'(' => depth += 1,
				')' => depth -= 1,
				c if depth == 0 => bare.push(c),
				_ => {}
			}
		}
		for code in spans(&[&bare]) {
			assert!(told.insert((status, code.clone())), "{code} twice");
		}
	}
	let answered: BTreeSet<_> = crate::errors::ErrorCode::ALL.iter().map(|c| (c.status().as_u16(), c.as_str().to_string())).collect();
	let (missing, extra): (Vec<_>, Vec<_>) = (answered.difference(&told).collect(), told.difference(&answered).collect());
	assert!(missing.is_empty() && extra.is_empty(), "docs/protocol.md, \"Errors\": lacks {missing:?}, has {extra:?} no answer carries");
}
