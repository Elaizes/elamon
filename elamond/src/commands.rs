//! The commands about the settings: `elamond check`, `edit`, `schema`, `defaults` and `values`.

use std::fmt;
use std::fs;
use std::io::{self, IsTerminal, Write};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::migrate;
use crate::settings::{self, Mistake, Source, DEFAULTS};
use crate::store::{self, Place};
use crate::{collect, values};

/// The settings files of `place` as the service reads them, with `file` taking its place among
/// them: in place of the one it is, as a drop-in when it is in a folder named elamond.d, else in
/// place of the main file. Its text comes from `text` when given (an edited copy), from the file
/// otherwise.
pub(crate) fn sources_with(place: &Place, file: Option<&Path>, text: Option<String>) -> Result<Vec<Source>, Vec<Mistake>> {
	let mut files = place.files();
	let Some(file) = file else {
		return settings::read_files(&files);
	};
	let same = |a: &Path| a == file || fs::canonicalize(a).ok().zip(fs::canonicalize(file).ok()).is_some_and(|(x, y)| x == y);
	let dropin = file.parent().and_then(Path::file_name).is_some_and(|d| d == store::DROPIN_DIR);
	match files.iter().position(|f| same(f)) {
		Some(_) => {}
		None if dropin => {
			// Among the drop-ins by name, in place of one of the same name: after the main file and
			// an elamond.toml of the user's own beside it, whatever their names (G161).
			let name = file.file_name();
			let is_dropin = |f: &Path| f.parent().and_then(Path::file_name).is_some_and(|d| d == store::DROPIN_DIR);
			files.retain(|f| !is_dropin(f) || f.file_name() != name);
			let first = files.iter().position(|f| is_dropin(f)).unwrap_or(files.len());
			let at = files[first..].iter().position(|f| f.file_name() > name).map_or(files.len(), |i| first + i);
			files.insert(at, file.to_path_buf());
		}
		None => files[0] = file.to_path_buf(),
	}
	let mut sources = settings::read_files(&files)?;
	let name = file.display().to_string();
	match (text, sources.iter_mut().find(|s| s.name == name)) {
		(Some(t), Some(s)) => s.text = t,
		(Some(t), None) => {
			let at = files.iter().position(|f| f == file).unwrap_or(0).min(sources.len());
			sources.insert(at, Source::new(name, t));
		}
		(None, Some(_)) => {}
		(None, None) => {
			return Err(vec![Mistake { file: Some(name), line: None, path: String::new(), message: "there is no such file".into() }]);
		}
	}
	Ok(sources)
}

/// "1 link", "2 links".
fn count(n: usize, what: &str) -> String {
	format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// Prints the mistakes, one to a line.
fn tell(mistakes: &[Mistake]) {
	for m in mistakes {
		eprintln!("{m}");
	}
}

/// `elamond check [FILE]`: the settings as the service would read them; with FILE, that file in
/// its place. Each mistake with its file and line; exit 1 when there are any.
pub fn check(args: &[String]) -> Result<(), String> {
	let file = match args {
		[] => None,
		[f] if !f.starts_with('-') => Some(PathBuf::from(f)),
		_ => return Err("usage: elamond check [FILE]".into()),
	};
	let place = Place::here();
	let sources = sources_with(&place, file.as_deref(), None).inspect_err(|m| tell(m)).map_err(|_| "the settings can't be read".to_string())?;
	match settings::read_sources(&sources) {
		Ok(c) => {
			let read: Vec<&str> = sources.iter().map(|s| s.name.as_str()).collect();
			let from = if read.is_empty() { "no file at all".to_string() } else { read.join(", ") };
			println!(
				"The settings are sound: {}, {}, {}, {}, from {from}.",
				count(c.dashboards.len(), "dashboard"),
				count(c.actions.len(), "action"),
				count(c.links.len(), "link"),
				count(c.profiles.len(), "profile")
			);
			println!("{}", crate::history::disk::summary(&store::data_dir().join(crate::history::disk::DIR)));
			println!("{}", crate::events::def::summary(&c));
			// The computer's own, for the settings it runs with: not those a build checks.
			if file.is_none() {
				let d = crate::displays::Displays::quiet();
				d.apply(&c.displays);
				for (ok, line) in d.check() {
					let line = format!("{}{}", line[..1].to_uppercase(), &line[1..]);
					if ok { println!("{line}.") } else { println!("  ! {line}") }
				}
			}
			let mut warn = settings::warnings(&c);
			if !settings::main_in(&place.files(), &sources) && place.named.is_none() && file.is_none() {
				warn.push(format!(
					"there is no {} yet: the service writes the settings elamond starts with there at its next start, and elamond.d/dashboards.toml with them",
					store::shown(&place.main())
				));
			}
			warn.extend(migrate::read_beside(&place));
			// The dashboard editor's drop-in is to be read last, so what it writes is what shows.
			let editor = c.web.editor_file.as_str();
			let after: Vec<String> = place
				.files()
				.iter()
				.filter(|f| f.parent() == Some(place.dropins().as_path()))
				.filter_map(|f| f.file_name().map(|n| n.to_string_lossy().into_owned()))
				.filter(|n| n.as_str() > editor)
				.collect();
			if !after.is_empty() {
				warn.push(format!(
					"{} sort after the dashboard editor's {editor} and are read after it: what they set of a dashboard or a profile's tabs goes over the editor's",
					after.join(", ")
				));
			}
			if let Some((ok, line)) = crate::webcert::check(&c.web) {
				if ok { println!("{}{}.", line[..1].to_uppercase(), &line[1..]) } else { warn.push(line) }
			}
			// Tables of phones.toml left by phones unpaired: for the person to take out or keep.
			if file.is_none()
				&& let Ok(clients) = store::load_clients()
			{
				warn.extend(crate::phones::unowned_tables(&place, &clients, &c));
			}
			for w in warn {
				println!("  ! {w}");
			}
			Ok(())
		}
		Err(m) => {
			tell(&m);
			Err(format!("{} mistake{} in the settings", m.len(), if m.len() == 1 { "" } else { "s" }))
		}
	}
}

/// `elamond edit [FILE]`: a copy of elamond.toml (or FILE) in $VISUAL or $EDITOR; once saved, the
/// settings are checked with it in its place. Sound, it replaces the file and the running service
/// takes it up by itself; broken, it is kept out, and the editor opens again if wanted.
pub fn edit(args: &[String]) -> Result<(), String> {
	let place = Place::here();
	let target = match args {
		[] => place.main(),
		[f] if !f.starts_with('-') => PathBuf::from(f),
		_ => return Err("usage: elamond edit [FILE]".into()),
	};
	let editor = std::env::var("VISUAL").ok().filter(|e| !e.trim().is_empty()).or_else(|| std::env::var("EDITOR").ok().filter(|e| !e.trim().is_empty()));
	let editor = editor.unwrap_or_else(|| "vi".into());
	let original = original_of(&place, &target)?;
	// A file Nix or Home Manager put there is theirs: replacing their link would be undone, or
	// stop the next switch.
	if store::from_nix_store(&target) {
		return Err(format!("{} comes from the Nix store; change it where it is made, or put your own settings in a drop-in in {}/", target.display(), store::DROPIN_DIR));
	}
	if original.is_none() && fs::symlink_metadata(&target).is_ok() {
		return Err(format!("{} is a link to a file that isn't there", target.display()));
	}
	let real = real_of(&target);
	let dir = real.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
	if fs::create_dir_all(dir).is_err() || fs::metadata(dir).is_ok_and(|m| m.permissions().readonly()) {
		return Err(format!("can't write to {}; is it managed elsewhere (NixOS, Home Manager)? A drop-in in elamond.d/ is yours to edit", dir.display()));
	}
	// The copy is edited away from the settings, so the service never reads it half done.
	let base = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|d| d.is_absolute() && d.is_dir()).unwrap_or_else(std::env::temp_dir);
	let scratch = scratch_dir(&base).map_err(|e| format!("can't make a folder to edit in, in {}: {e}", base.display()))?;
	let copy = scratch.join(target.file_name().unwrap_or("elamond.toml".as_ref()));
	// A file ELAMON_CONFIG names starts with all of them, there being no drop-ins of its own; a new
	// drop-in, empty but for a word.
	let start = original.clone().unwrap_or_else(|| {
		if target == place.main() {
			DEFAULTS.to_string()
		} else {
			"# A drop-in of elamond's settings (docs/config.md): its tables add to those of elamond.toml\n# with the same id, key by key.\n\n".into()
		}
	});
	let result = edit_loop(&place, &editor, &target, &copy, &start, original.as_deref());
	let _ = fs::remove_dir_all(&scratch);
	result
}

/// The text of `target` to edit; none for a file that isn't there. The main file that isn't is
/// written first, with its drop-ins, as `elamond setup` and the service's start write them.
fn original_of(place: &Place, target: &Path) -> Result<Option<String>, String> {
	if place.named.is_none() && target == place.main() && fs::symlink_metadata(target).is_err() {
		migrate::write_starter(target).map_err(|e| format!("can't write {}: {e}", target.display()))?;
		println!("Wrote {} and its {}/, the settings elamond starts with.", store::shown(target), store::DROPIN_DIR);
	}
	match fs::read_to_string(target) {
		Ok(t) => Ok(Some(t)),
		Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
		Err(e) => Err(format!("can't read {}: {e}", target.display())),
	}
}

fn edit_loop(place: &Place, editor: &str, target: &Path, copy: &Path, start: &str, original: Option<&str>) -> Result<(), String> {
	fs::write(copy, start).map_err(|e| format!("can't write {}: {e}", copy.display()))?;
	loop {
		let mut words = editor.split_whitespace();
		let program = words.next().unwrap_or("vi");
		let status = std::process::Command::new(program).args(words).arg(copy).status().map_err(|e| format!("can't run {program}: {e}"))?;
		if !status.success() {
			return Err(format!("{program} ended with {status}; the settings weren't changed"));
		}
		let text = fs::read_to_string(copy).map_err(|e| format!("can't read {}: {e}", copy.display()))?;
		if Some(text.as_str()) == original || (original.is_none() && text == start) {
			println!("No change.");
			return Ok(());
		}
		let checked = sources_with(place, Some(target), Some(text.clone())).and_then(|s| settings::read_sources(&s));
		match checked {
			Ok(_) => {
				// The service writes phones.toml as phones pair and are unpaired, under the paired phones'
				// lock: held from looking at the file to saving it, so neither writes over the other.
				let data = store::data_dir();
				let _lock = if data.is_dir() { store::lock_clients(&data).ok() } else { None };
				let now = match fs::read_to_string(target) {
					Ok(t) => Some(t),
					Err(e) if e.kind() == io::ErrorKind::NotFound => None,
					Err(e) => return Err(format!("can't read {}: {e}", target.display())),
				};
				if now.as_deref() != original {
					return Err(match keep_beside(target, &text, "edited") {
						Ok(kept) => format!(
							"{} changed while you edited it (the service writes phones.toml as phones pair); it is left as it is now, and your edit is kept in {}: run elamond edit again and copy in what is yours",
							target.display(),
							kept.display()
						),
						Err(e) => format!("{} changed while you edited it; it is left as it is now, and the edit couldn't be kept beside it: {e}", target.display()),
					});
				}
				save(target, &text).map_err(|e| format!("can't write {}: {e}", target.display()))?;
				println!("Saved {}. A running service takes it up within a few seconds.", target.display());
				return Ok(());
			}
			Err(m) => {
				tell(&m);
				let again = std::io::stdin().is_terminal() && {
					print!("The settings aren't changed until these are mended. Edit again? [Y/n] ");
					let _ = std::io::stdout().flush();
					let mut line = String::new();
					std::io::stdin().read_line(&mut line).is_ok() && !matches!(line.trim().to_ascii_lowercase().as_str(), "n" | "no")
				};
				if !again {
					return Err(match keep_broken(target, &text) {
						Ok(kept) => format!("the settings weren't changed; the edit is kept in {}", kept.display()),
						Err(e) => format!("the settings weren't changed, and the edit couldn't be kept beside them: {e}"),
					});
				}
			}
		}
	}
}

/// A folder of its own for `elamond edit`'s copy in `base`, only its owner may enter: a new one,
/// with a name no one can tell in advance, never one that was there.
fn scratch_dir(base: &Path) -> io::Result<PathBuf> {
	let dir = base.join(format!("elamond-edit-{}", data_encoding::HEXLOWER.encode(&store::random_bytes::<8>())));
	fs::DirBuilder::new().mode(0o700).create(&dir)?;
	Ok(dir)
}

/// The permissions settings written for `path` get: its own, or only its owner's for a new file
/// (a link may hold a password, a command a token).
fn mode_for(path: &Path) -> u32 {
	store::mode_of(path, 0o600)
}

/// Replaces `path`, or the file it is a link to, with `text` in one step, keeping its permissions
/// (only its owner's for a new file). The text is never in a file others may read where the settings themselves aren't.
fn save(path: &Path, text: &str) -> io::Result<()> {
	store::replace_as(&real_of(path), text.as_bytes(), mode_for(path))
}

/// The file `path` is, or leads to as a link (settings kept in a dotfiles folder).
fn real_of(path: &Path) -> PathBuf {
	fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Keeps an edit the settings refused beside `target`, as `<name>.broken`, as private as it.
fn keep_broken(target: &Path, text: &str) -> io::Result<PathBuf> {
	keep_beside(target, text, "broken")
}

/// Keeps an edit beside `target` as `<name>.<what>`, as private as it.
fn keep_beside(target: &Path, text: &str, what: &str) -> io::Result<PathBuf> {
	let kept = target.with_file_name(format!("{}.{what}", target.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()));
	store::replace_as(&kept, text.as_bytes(), mode_for(target))?;
	Ok(kept)
}

/// `elamond schema`: the JSON Schema of a settings file.
pub fn schema() -> Result<(), String> {
	println!("{}", serde_json::to_string_pretty(&settings::json_schema()).unwrap_or_default());
	Ok(())
}

/// `elamond defaults`: the settings elamond starts with; `--diff`, where the settings differ from
/// them and how they changed since the version before; `TABLE`, one table of them to copy.
pub fn defaults(args: &[String]) -> Result<(), String> {
	match args {
		[] => {
			print!("{}", without_header(DEFAULTS));
			Ok(())
		}
		[d] if d == "--diff" => {
			print!("{}", defaults_diff(&Place::here(), env!("CARGO_PKG_VERSION"))?);
			Ok(())
		}
		[t] if !t.starts_with('-') => {
			print!("{}", defaults_table(t)?);
			Ok(())
		}
		_ => Err("usage: elamond defaults [--diff | TABLE]".into()),
	}
}

/// The starter file without its first lines, which speak of it as the file it is: from `schema` on.
fn without_header(text: &str) -> &str {
	match text.find("\n\n") {
		Some(i) if text.starts_with('#') => &text[i + 2..],
		_ => text,
	}
}

/// The tables with ids, in the order `elamond defaults --diff` lists them: as the starter file
/// has them, then those it has only as examples.
pub const SECTIONS: [&str; 12] = ["profiles", "dashboards", "templates", "links", "actions", "sources", "rules", "notify", "events", "history", "displays", "web"];

/// How a part of the settings differs from the same part of others.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
	Changed,
	Added,
	Removed,
}

impl Kind {
	pub fn word(self) -> &'static str {
		match self {
			Kind::Changed => "changed",
			Kind::Added => "added",
			Kind::Removed => "removed",
		}
	}
}

/// A part of the settings, `(top level)` or a table with an id (`dashboards.sensors`), that
/// differs, and in which of its keys when it is in both.
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
	pub kind: Kind,
	pub unit: String,
	pub keys: Vec<String>,
}

impl fmt::Display for Change {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		write!(f, "{} {}", self.kind.word(), self.unit)?;
		if !self.keys.is_empty() {
			write!(f, ": {}", self.keys.join(", "))?;
		}
		Ok(())
	}
}

/// The keys whose values differ between `a` and `b`, of those `keep` keeps, sorted.
fn keys_differing(a: &Map<String, Value>, b: &Map<String, Value>, keep: impl Fn(&str) -> bool) -> Vec<String> {
	let mut keys: Vec<String> = a.keys().chain(b.keys()).filter(|k| keep(k) && a.get(*k) != b.get(*k)).cloned().collect();
	keys.sort();
	keys.dedup();
	keys
}

/// Where the settings `yours` differ from `base`, both as merged from their files: the top-level
/// keys (but `schema`), then each table with an id, added, changed (and in which keys) or removed.
pub fn diff(yours: &Map<String, Value>, base: &Map<String, Value>) -> Vec<Change> {
	let mut out = Vec::new();
	let top = keys_differing(yours, base, |k| k != "schema" && !SECTIONS.contains(&k));
	if !top.is_empty() {
		out.push(Change { kind: Kind::Changed, unit: "(top level)".into(), keys: top });
	}
	let empty = Map::new();
	let mut tables = Vec::new();
	for section in SECTIONS {
		let of = |m: &'_ Map<String, Value>| m.get(section).and_then(Value::as_object).cloned().unwrap_or_default();
		let (mine, theirs) = (of(yours), of(base));
		let mut ids: Vec<&String> = mine.keys().chain(theirs.keys()).collect();
		ids.sort();
		ids.dedup();
		for id in ids {
			let unit = format!("{section}.{id}");
			let change = match (mine.get(id), theirs.get(id)) {
				(Some(_), None) => Change { kind: Kind::Added, unit, keys: Vec::new() },
				(None, Some(_)) => Change { kind: Kind::Removed, unit, keys: Vec::new() },
				(Some(a), Some(b)) if a != b => {
					let keys = keys_differing(a.as_object().unwrap_or(&empty), b.as_object().unwrap_or(&empty), |_| true);
					Change { kind: Kind::Changed, unit, keys }
				}
				_ => continue,
			};
			tables.push(change);
		}
	}
	// Changed, then added, then removed, each in the order of the sections.
	tables.sort_by_key(|c| c.kind);
	out.extend(tables);
	out
}

/// A settings file as JSON, its tables as they are: one file needs no merging.
pub(crate) fn as_json(text: &str) -> Result<Map<String, Value>, String> {
	let t: toml::Table = text.parse().map_err(|e: toml::de::Error| e.message().trim().to_string())?;
	match serde_json::to_value(t) {
		Ok(Value::Object(o)) => Ok(o),
		_ => Err("isn't a table".into()),
	}
}

/// The lines of `changes`, the keys in a column of their own.
fn lines_of(changes: &[Change]) -> String {
	let width = changes.iter().filter(|c| !c.keys.is_empty()).map(|c| c.unit.chars().count()).max().unwrap_or(0).max(19);
	let mut out = String::new();
	for c in changes {
		let line = format!("  {:<7}  {:<width$}  {}", c.kind.word(), c.unit, c.keys.join(", "));
		out.push_str(line.trim_end());
		out.push('\n');
	}
	out
}

/// `elamond defaults --diff`: where the settings of `place` differ from those elamond `version`
/// starts with, and what changed in those since the version whose defaults.toml.old is there.
fn defaults_diff(place: &Place, version: &str) -> Result<String, String> {
	let files = place.files();
	let sources = settings::read_files(&files).map_err(|m| settings::join_mistakes(&m))?;
	let (_, yours) = settings::read_merged(&sources)
		.map_err(|m| format!("{}\nthe settings have mistakes; elamond check names them", settings::join_mistakes(&m)))?;
	let defaults = as_json(DEFAULTS)?;
	let mut out = String::new();
	let mine = diff(&yours, &defaults);
	if mine.is_empty() {
		out.push_str(&format!("Your settings are the defaults of elamond {version}.\n"));
	} else {
		out.push_str(&format!("Your settings beside the defaults of elamond {version}:\n{}", lines_of(&mine)));
	}
	out.push('\n');
	let old_path = place.dir.join(migrate::DEFAULTS_OLD);
	let since = match fs::read_to_string(&old_path) {
		Ok(text) => {
			let before = migrate::version_of(&text).unwrap_or("the version before").to_string();
			let old = as_json(&text).map_err(|e| format!("{} doesn't parse: {e}", store::shown(&old_path)))?;
			let changed = diff(&defaults, &old);
			if changed.is_empty() {
				out.push_str(&format!("The defaults are the same as those of elamond {before} ({}).\n", migrate::DEFAULTS_OLD));
			} else {
				out.push_str(&format!("What changed in the defaults since elamond {before} ({}):\n{}", migrate::DEFAULTS_OLD, lines_of(&changed)));
			}
			changed
		}
		Err(_) => {
			out.push_str(&format!(
				"There is no {} yet: nothing to compare the defaults of elamond {version} with until another version starts here.\n",
				migrate::DEFAULTS_OLD
			));
			Vec::new()
		}
	};
	// A table worth a look: one the defaults changed or added, or one of the defaults yours changed.
	let worth = since
		.iter()
		.find(|c| c.kind != Kind::Removed && c.unit.contains('.'))
		.or_else(|| mine.iter().find(|c| c.kind != Kind::Added && c.unit.contains('.')));
	if let Some(c) = worth {
		out.push_str(&format!("\nCopy a table to start from: elamond defaults {}\n", c.unit));
	}
	Ok(out)
}

/// `elamond defaults TABLE`: the table `name` (`dashboards.sensors`) of the settings elamond starts
/// with, as TOML to copy into the settings, its lists of tables and comments with it.
fn defaults_table(name: &str) -> Result<String, String> {
	let doc: toml_edit::DocumentMut = DEFAULTS.parse().map_err(|e| format!("the defaults don't parse: {e}"))?;
	// A whole part of them, by its name alone: `rules`, every rule; `events`, all of `[events]`.
	if let Some(whole) = SECTIONS.iter().find(|s| **s == name).and_then(|s| doc.get(s)).filter(|i| i.as_table().is_some_and(|t| !t.is_empty())) {
		let mut out = toml_edit::DocumentMut::new();
		out.insert(name, whole.clone());
		return Ok(out.to_string());
	}
	let found = name.split_once('.').filter(|(s, _)| SECTIONS.contains(s)).and_then(|(section, id)| {
		let s = doc.get(section)?.as_table()?;
		Some((section, s.key(id)?.clone(), s.get(id)?.clone()))
	});
	let Some((section, key, mut item)) = found else {
		let mut all = Vec::new();
		for section in SECTIONS {
			if let Some(t) = doc.get(section).and_then(toml_edit::Item::as_table) {
				all.extend(t.iter().map(|(id, _)| format!("{section}.{id}")));
			}
		}
		return Err(format!("no table \"{name}\" in the defaults; they have {}; and rules, events, displays and web, each whole", all.join(", ")));
	};
	// Its own comment, not the heading of the part of the file it is in.
	if let Some(t) = item.as_table_mut() {
		let prefix = t.decor().prefix().and_then(|p| p.as_str()).unwrap_or("").to_string();
		t.decor_mut().set_prefix(crate::phones::split_own(&prefix).1.to_string());
	}
	let mut holder = toml_edit::Table::new();
	holder.set_implicit(true);
	holder.insert_formatted(&key, item);
	let mut out = toml_edit::DocumentMut::new();
	out.insert(section, toml_edit::Item::Table(holder));
	Ok(out.to_string())
}

/// `elamond values`: every address this computer has now, with its value, unit and format; then
/// the collections and how many items each has, and the sources. `elamond values <source>`: that
/// source's, read there and then (a UPS's asked of its upsd).
pub fn values(args: &[String]) -> Result<(), String> {
	let config = store::load_config()?;
	match args {
		[] => {}
		[id] if !id.starts_with('-') => {
			let listing = match config.feeds.get(id) {
				Some(feed) => crate::feeds::cli::listing(&config, id, feed)?,
				None if config.sources.contains_key(id) => crate::nut::cli::values(&config, id)?,
				None if id == "displays" => crate::displays::Displays::quiet().listing(&config.displays),
				None => {
					let ids = source_ids(&config);
					let there = if ids.is_empty() { "the settings have none".to_string() } else { format!("the settings have {}", ids.join(", ")) };
					return Err(format!("no source \"{id}\" ({there}); `elamond values` lists this computer's own"));
				}
			};
			print!("{listing}");
			return Ok(());
		}
		_ => return Err("usage: elamond values [SOURCE | displays]".into()),
	}
	let (interval, history_len, _) = crate::timing(&config);
	let mut c = collect::Collector::new(crate::consts::cadence::Ticks::new(crate::consts::cadence::CLI_SNAPSHOT));
	let all = crate::ui::Sources::ALL;
	c.read(true, all);
	std::thread::sleep(crate::consts::cadence::CLI_SNAPSHOT);
	let mut reading = c.read(true, all);
	reading.sample.links = crate::links::statuses(&config);
	let info = c.info("-", &crate::machine_name(&config), interval, history_len);
	let media = crate::control::volume_get().map(|v| crate::control::Media { players: Vec::new(), volume: Some(v) });
	let activity = crate::activity::Activity::load(&store::data_dir()).newest(crate::consts::limit::ACTIVITY_MAX);
	let v = values::read(&values::Reading {
		sample: &reading.sample,
		info: &info,
		media: media.as_ref(),
		processes: reading.processes.as_deref(),
		activity: &activity,
		actions: &config.actions,
	});
	let width = v.scalars.keys().map(|a| a.chars().count()).max().unwrap_or(0);
	let rows: Vec<(String, String)> = v
		.scalars
		.values()
		.map(|s| (crate::format::format(s.v.shown(), s.format, s.unit), s.unit.to_string()))
		.collect();
	let shown_width = rows.iter().map(|(t, _)| t.chars().count()).max().unwrap_or(0).min(40);
	println!("{:width$}  {:shown_width$}  {:8}  format", "address", "value", "unit");
	for ((address, s), (shown, unit)) in v.scalars.iter().zip(&rows) {
		println!("{address:width$}  {shown:shown_width$}  {unit:8}  {}", s.format);
	}
	println!();
	println!("Collections, for table and for_each (the fields are in docs/config.md):");
	for def in values::COLLECTIONS {
		let n = v.collections.get(def.name).map_or(0, Vec::len);
		println!("  {:10} {n:>4} {}  (role {})", def.name, if n == 1 { "item " } else { "items" }, def.role.as_str());
	}
	println!();
	println!("Processes and media are read only while a client shows them; here media is the volume alone.");
	if let Some(line) = sources_line(&config) {
		println!("{line}");
	}
	Ok(())
}

/// The ids of every source of `config`, of any kind, sorted.
fn source_ids(config: &settings::Config) -> Vec<&str> {
	let mut ids: Vec<&str> = config.sources.keys().chain(config.feeds.keys()).map(String::as_str).collect();
	ids.sort_unstable();
	ids
}

/// The line naming the sources, after the computer's values.
fn sources_line(config: &settings::Config) -> Option<String> {
	let ids = source_ids(config);
	(!ids.is_empty()).then(|| format!("Sources: {} (elamond values <id>)", ids.join(", ")))
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::os::unix::fs::PermissionsExt;

	#[test]
	fn a_file_stands_in_its_place() {
		// Run with no settings directory of the user's: the main file is replaced, a drop-in joins.
		let dir = std::env::temp_dir().join(format!("elamond-commands-{}", std::process::id()));
		let d = dir.join(store::DROPIN_DIR);
		fs::create_dir_all(&d).unwrap();
		fs::write(d.join("x.toml"), "port = 2\n").unwrap();
		let other = dir.join("other.toml");
		fs::write(&other, "port = 3\n").unwrap();
		let place = Place { dir: dir.join("config"), named: None };
		let s = sources_with(&place, Some(&d.join("x.toml")), None).unwrap();
		assert!(s.iter().any(|s| s.name.ends_with("x.toml") && s.text == "port = 2\n"));
		let s = sources_with(&place, Some(&other), Some("port = 4\n".into())).unwrap();
		assert!(s.iter().any(|s| s.name.ends_with("other.toml") && s.text == "port = 4\n"));
		assert!(sources_with(&place, Some(&dir.join("missing.toml")), None).is_err());
		fs::remove_dir_all(dir).unwrap();
	}

	#[test]
	fn a_new_drop_in_is_checked_where_the_service_will_read_it() {
		// G161: with ELAMON_CONFIG's main file and an elamond.toml of the user's own beside it, a
		// drop-in not written yet went in before that elamond.toml (its name sorted after "a.toml").
		let dir = std::env::temp_dir().join(format!("elamond-order-{}", data_encoding::HEXLOWER.encode(&store::random_bytes::<6>())));
		let place = Place { dir: dir.join("config"), named: Some(dir.join("module.toml")) };
		fs::create_dir_all(place.dropins()).unwrap();
		fs::write(dir.join("module.toml"), "port = 1\n").unwrap();
		fs::write(place.dir.join("elamond.toml"), "port = 2\n").unwrap();
		fs::write(place.dropins().join("b.toml"), "port = 4\n").unwrap();
		let new = place.dropins().join("a.toml");
		let s = sources_with(&place, Some(&new), Some("port = 3\n".into())).unwrap();
		let names: Vec<String> = s.iter().map(|s| Path::new(&s.name).file_name().unwrap().to_string_lossy().into_owned()).collect();
		assert_eq!(names, ["module.toml", "elamond.toml", "a.toml", "b.toml"]);
		assert_eq!(settings::read_sources(&s).unwrap().port, 4);
		fs::remove_dir_all(dir).unwrap();
	}

	/// Nothing is under the settings files, whether the main file says its schema or not.
	#[test]
	fn nothing_is_under_the_settings_files() {
		let dir = std::env::temp_dir().join(format!("elamond-main-{}", data_encoding::HEXLOWER.encode(&store::random_bytes::<6>())));
		let place = Place { dir: dir.clone(), named: None };
		fs::create_dir_all(place.dropins()).unwrap();
		fs::write(place.dropins().join("a.toml"), "[profiles.mine]\nname = \"Mine\"\n").unwrap();
		let read = || {
			settings::read_sources(&sources_with(&place, None, None).unwrap()).unwrap()
		};
		let c = read();
		assert!(c.dashboards.is_empty() && c.profiles.keys().eq(["mine"]));
		assert!(settings::warnings(&c).iter().any(|w| w.starts_with("there are no dashboards")));
		assert!(settings::warnings(&c).iter().any(|w| w.starts_with("default_profile \"default\" is none of the profiles (the profiles are mine)")));
		// A main file without `schema` is read as it is, as one with it is.
		fs::write(place.main(), "control = true\n").unwrap();
		let c = read();
		assert!(c.control && c.dashboards.is_empty() && c.profiles.keys().eq(["mine"]));
		fs::write(place.main(), "schema = 3\n").unwrap();
		assert!(read().dashboards.is_empty());
		fs::remove_dir_all(dir).unwrap();
	}

	#[test]
	fn the_defaults_beside_the_settings() {
		let dir = std::env::temp_dir().join(format!("elamond-diff-{}", data_encoding::HEXLOWER.encode(&store::random_bytes::<6>())));
		let place = Place { dir: dir.clone(), named: None };
		fs::create_dir_all(place.dropins()).unwrap();
		fs::write(place.main(), DEFAULTS.replace("control = false", "control = true").replace("theme = \"system\"", "theme = \"dark\"")).unwrap();
		fs::write(place.dropins().join("mine.toml"), "listen = [\"eno1\"]\n[profiles.owner]\nuse = \"default\"\n").unwrap();
		let out = defaults_diff(&place, "0.6.1").unwrap();
		assert_eq!(
			out,
			"Your settings beside the defaults of elamond 0.6.1:\n\
			 \x20 changed  (top level)          control, listen\n\
			 \x20 changed  profiles.default     theme\n\
			 \x20 added    profiles.owner\n\
			 \n\
			 There is no defaults.toml.old yet: nothing to compare the defaults of elamond 0.6.1 with until another version starts here.\n\
			 \n\
			 Copy a table to start from: elamond defaults profiles.default\n"
		);
		// The version before had other sensors, and a dashboard this one hasn't.
		let before = DEFAULTS.replace("label = \"Wireless\"", "label = \"Wi-Fi\"") + "\n[dashboards.extra]\ntitle = \"Extra\"\n";
		fs::write(place.dir.join(migrate::DEFAULTS_OLD), migrate::defaults_header("0.6.0") + &before).unwrap();
		let out = defaults_diff(&place, "0.6.1").unwrap();
		assert!(
			out.contains("What changed in the defaults since elamond 0.6.0 (defaults.toml.old):\n  changed  dashboards.sensors   widgets\n  removed  dashboards.extra\n\nCopy a table to start from: elamond defaults dashboards.sensors\n"),
			"{out}"
		);
		fs::remove_dir_all(dir).unwrap();
	}

	/// What the settings change of the rules, the targets and `[events]` shows like the rest.
	#[test]
	fn the_diff_tells_of_rules_targets_and_events() {
		let dir = std::env::temp_dir().join(format!("elamond-diff-events-{}", data_encoding::HEXLOWER.encode(&store::random_bytes::<6>())));
		let place = Place { dir: dir.clone(), named: None };
		fs::create_dir_all(place.dropins()).unwrap();
		fs::write(place.main(), DEFAULTS.replace("[rules.boot]\nenabled = false", "[rules.boot]\nenabled = true")).unwrap();
		let mine = "[rules.disk]\nabove = 80\ntext = \"{name} is filling\"\n[rules.mine]\nvalue = \"cpu.usage\"\nabove = 99\n[notify.phone]\ntopic_file = \"/x\"\n[events]\nkeep = 50\n[events.target]\nurl = \"https://ntfy.example.net\"\npriority = { warning = 3 }\n[web]\nrole = \"admin\"\n[sources.job]\nkind = \"file\"\npath = \"/x\"\n[history]\nkeep = 90\n";
		fs::write(place.dropins().join("mine.toml"), mine).unwrap();
		let out = defaults_diff(&place, "0.9.0").unwrap();
		for line in ["changed  rules.boot", "enabled", "changed  rules.disk", "above, text", "added    rules.mine", "added    notify.phone", "events.keep", "changed  events.target", "priority, url", "changed  web.role", "added    sources.job", "added    history.keep"] {
			assert!(out.contains(line), "{line}: {out}");
		}
		assert!(!out.contains("(top level)"), "{out}");
		fs::remove_dir_all(dir).unwrap();
	}

	/// `elamond values` ends naming the sources, of every kind.
	#[test]
	fn the_sources_are_named_after_the_values() {
		let text = "[sources.zone]\nkind = \"file\"\npath = \"/sys/x\"\n[sources.eco]\nkind = \"nut\"\nups = \"ups\"\n[sources.app]\nkind = \"http\"\nurl = \"http://localhost:8080\"\n";
		let config = settings::read_sources(&[Source::new("a.toml", text)]).unwrap();
		assert_eq!(sources_line(&config).as_deref(), Some("Sources: app, eco, zone (elamond values <id>)"));
		assert_eq!(sources_line(&settings::read_sources(&[]).unwrap()), None);
	}

	#[test]
	fn the_defaults_printed_start_at_their_schema() {
		assert!(without_header(DEFAULTS).starts_with("schema = 3\n"));
		assert!(DEFAULTS.ends_with(without_header(DEFAULTS)));
	}

	#[test]
	fn a_table_of_the_defaults_to_copy() {
		let sensors = defaults_table("dashboards.sensors").unwrap();
		assert!(sensors.starts_with("[dashboards.sensors]\ntitle = \"Sensors\"\n"), "{sensors}");
		assert_eq!(sensors.matches("[[dashboards.sensors.widgets]]").count(), 8);
		assert!(!sensors.contains("templates") && !sensors.contains("# ----"), "{sensors}");
		let profile = defaults_table("profiles.default").unwrap();
		assert!(profile.starts_with("[profiles.default]\n") && profile.contains("\n[profiles.default.android]\n"), "{profile}");
		let template = defaults_table("templates.sensor_table").unwrap();
		assert!(template.starts_with("[templates.sensor_table]\ntype = \"table\"\n"), "{template}");
		let web = defaults_table("web").unwrap();
		assert!(web.contains("[web]\npage = true\n") && web.contains("\ncookie_days = 30\n"), "{web}");
		// Each reads as settings, beside the template it uses.
		let text = format!("schema = 3\n{template}\n{sensors}");
		settings::read_sources(&[Source::new("a.toml", text)]).unwrap();
		let e = defaults_table("dashboards.nope").unwrap_err();
		assert!(e.starts_with("no table \"dashboards.nope\" in the defaults; they have profiles.default, dashboards.header, dashboards.overview"), "{e}");
	}

	#[test]
	fn the_first_edit_starts_from_the_files_setup_writes() {
		let dir = std::env::temp_dir().join(format!("elamond-first-{}", data_encoding::HEXLOWER.encode(&store::random_bytes::<6>())));
		let place = Place { dir: dir.clone(), named: None };
		let text = original_of(&place, &place.main()).unwrap().expect("written to be edited");
		assert!(text.starts_with("#:schema ") && !text.contains("[dashboards."), "{text}");
		let dropins: Vec<PathBuf> = place.files().into_iter().skip(1).collect();
		assert_eq!(dropins, [migrate::DASHBOARDS_FILE, migrate::EVENTS_FILE].map(|f| place.dropins().join(f)));
		// Another file that isn't there is a new one, and nothing is written for it.
		assert_eq!(original_of(&place, &place.dropins().join("mine.toml")).unwrap(), None);
		fs::remove_dir_all(dir).unwrap();
	}

	#[test]
	fn an_edit_goes_to_the_file_a_link_leads_to() {
		// The settings kept in a dotfiles folder and linked from here: the link stays one.
		let dir = std::env::temp_dir().join(format!("elamond-link-{}", data_encoding::HEXLOWER.encode(&store::random_bytes::<6>())));
		fs::create_dir_all(dir.join("dotfiles")).unwrap();
		let (real, link) = (dir.join("dotfiles/elamond.toml"), dir.join("elamond.toml"));
		fs::write(&real, "port = 1\n").unwrap();
		std::os::unix::fs::symlink("dotfiles/elamond.toml", &link).unwrap();
		save(&link, "port = 2\n").unwrap();
		assert!(fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
		assert_eq!(fs::read_to_string(&real).unwrap(), "port = 2\n");
		fs::remove_dir_all(dir).unwrap();
	}

	#[test]
	fn edits_are_written_as_private_as_the_settings() {
		let dir = std::env::temp_dir().join(format!("elamond-edit-test-{}", data_encoding::HEXLOWER.encode(&store::random_bytes::<6>())));
		fs::create_dir_all(&dir).unwrap();
		let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
		// A new file: only its owner reads it.
		let new = dir.join("new.toml");
		save(&new, "port = 1\n").unwrap();
		assert_eq!((mode(&new), fs::read_to_string(&new).unwrap().as_str()), (0o600, "port = 1\n"));
		// One that is there keeps its own, whatever the umask.
		let shared = dir.join("shared.toml");
		fs::write(&shared, "port = 2\n").unwrap();
		fs::set_permissions(&shared, fs::Permissions::from_mode(0o640)).unwrap();
		save(&shared, "port = 3\n").unwrap();
		assert_eq!((mode(&shared), fs::read_to_string(&shared).unwrap().as_str()), (0o640, "port = 3\n"));
		// An edit the settings refused, kept beside the file, no more readable than it; again over it.
		let private = dir.join("elamond.toml");
		fs::write(&private, "port = 4\n").unwrap();
		fs::set_permissions(&private, fs::Permissions::from_mode(0o600)).unwrap();
		let kept = keep_broken(&private, "port = \n").unwrap();
		assert_eq!((kept.clone(), mode(&kept)), (dir.join("elamond.toml.broken"), 0o600));
		keep_broken(&private, "port = x\n").unwrap();
		assert_eq!(fs::read_to_string(&kept).unwrap(), "port = x\n");
		// Nothing else left behind.
		let mut names: Vec<String> = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
		names.sort();
		assert_eq!(names, ["elamond.toml", "elamond.toml.broken", "new.toml", "shared.toml"]);
		// The folder the copy is edited in: a new one each time, of a name of its own, the owner's alone.
		let (a, b) = (scratch_dir(&dir).unwrap(), scratch_dir(&dir).unwrap());
		assert_ne!(a, b);
		assert_eq!(mode(&a), 0o700);
		assert!(fs::DirBuilder::new().mode(0o700).create(&a).is_err());
		fs::remove_dir_all(dir).unwrap();
	}
}
