//! The stream's `data` lines (docs/protocol.md): the state of each widget of the dashboard on
//! screen, and of the header's, ready to draw — values in the client's units, levels judged,
//! strings filled in, table rows filtered, sorted and cut.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};

use serde_json::Value;

use crate::format;
use crate::history::timeline;
use crate::settings::{Bound, Labels, Widget};
use crate::ui::{Dashboard, Obj, Put, Sources, UiWidget};
use crate::values::{self, Item, Level, Limits, Scalar, View, V};

/// What the states of a client's widgets are built from.
pub struct States<'a> {
	pub view: View<'a>,
	/// Whether clients may act now: action widgets are enabled.
	pub control: bool,
	/// The other order a client asked a table for (`POST /api/v1/stream/{id}`), by its id.
	pub sorts: &'a HashMap<String, String>,
	/// The costlier sources the reading was made with: a widget that needs another has no state
	/// yet, rather than one of what isn't read (a table of no processes).
	pub read: Sources,
}

/// Rows a table sends at most unless it says.
pub const LIMIT: u64 = 500;
pub const LIMIT_MAX: u64 = 10_000;

/// A `data` line: the states of `dashboard`'s widgets and of the header's (unless it is the
/// header), and `history` when given (the first line after opening, or after the dashboard
/// changed).
pub fn data(t: u64, dashboard: &Dashboard, header: Option<&Dashboard>, s: &States, history: Option<Obj>) -> Obj {
	let mut widgets = widgets(dashboard, s);
	if let Some(h) = header.filter(|h| h.id != dashboard.id) {
		widgets.extend(self::widgets(h, s));
	}
	let mut o = Obj::new();
	o.put("type", "data");
	o.put("t", t);
	o.put("dashboard", dashboard.id.as_str());
	o.put("widgets", widgets);
	o.opt("history", history);
	o
}

/// The state of each widget of `d` that has one, by id, those in groups included; none for a widget
/// whose sources the reading wasn't made with.
pub fn widgets(d: &Dashboard, s: &States) -> Obj {
	let mut out = Obj::new();
	for w in d.all_widgets() {
		if !s.read.covers(w.needs()) {
			continue;
		}
		if let Some(state) = state(w, s) {
			out.put(&w.id, state);
		}
	}
	out
}

/// A string with its values filled in as they are now.
fn fill(s: &States, text: &str) -> String {
	format::fill(text, &|a, f| s.view.text(a, f))
}

/// One widget's state; none for a group or a text without values.
pub fn state(w: &UiWidget, s: &States) -> Option<Obj> {
	let d = &w.def;
	let mut o = Obj::new();
	// A caption whose values are all missing fills to nothing: then there's none, as for a widget without.
	let caption = d.caption.as_deref().filter(|c| format::holds_values(c)).map(|c| fill(s, c)).filter(|c| !c.is_empty());
	match w.kind.as_str() {
		"value" | "gauge" | "meter" | "status" => value_state(w, s, &mut o),
		"graph" => {
			let series: Vec<Option<Scalar>> = d.values.iter().flatten().map(|a| s.view.get(a)).collect();
			o.put("v", Value::Array(series.iter().map(|x| x.as_ref().map_or(Value::Null, |x| x.v.json())).collect()));
			if let Some(Bound::Name(a)) = &d.max {
				o.put("max", s.view.get(a).map_or(Value::Null, |x| x.v.json()));
			}
			if series.first().is_some_and(Option::is_none)
				&& let Some(e) = d.empty.as_deref().map(|e| fill(s, e)).filter(|e| !e.is_empty())
			{
				o.put("text", e);
			}
		}
		"bars" => bars_state(d, s, &mut o),
		"list" => {
			let items: Vec<Value> = d.items.iter().flatten().map(|i| Value::Object(item_state(i, s))).collect();
			o.put("items", Value::Array(items));
		}
		"table" => {
			o.opt("caption", caption.clone());
			table_state(w, s, &mut o);
		}
		"button" => o.put("enabled", d.action.is_none() || s.control),
		"toggle" | "select" | "slider" => {
			let now = d.value.as_deref().and_then(|a| s.view.get(a));
			// A toggle's state read through its map (`on` → `outlet.1.load.on`); what it hasn't, as it is.
			let mapped = now.as_ref().filter(|_| w.kind == "toggle").and_then(|x| d.map.as_ref()?.get(&x.v.map_key()));
			let v = mapped.map_or_else(|| now.as_ref().map_or(Value::Null, |x| x.v.json()), |m| Value::from(m.as_str()));
			// Its value missing, there is nothing to change it from; one given none is used without.
			let usable = d.value.is_none() || !v.is_null();
			o.put("v", v);
			o.put("enabled", s.control && usable);
		}
		"text" => {
			if let Some(t) = d.text.as_deref().filter(|t| format::holds_values(t)) {
				o.put("text", fill(s, t));
				// A timeline's in its place has its status's level.
				let own = d.value.as_deref().and_then(|a| s.view.get(a)).and_then(|x| x.level).map(|l| l.as_str().to_string());
				o.put("level", d.level.clone().or(own).unwrap_or_else(|| "normal".into()));
			}
		}
		"timeline" => {
			let to = s.view.values.t;
			let from = to.saturating_sub(d.range.unwrap_or(crate::consts::cadence::TIMELINE_RANGE).saturating_mul(1000));
			let changes = d.source.as_deref().and_then(|src| s.view.values.timelines.get(src));
			let segments = timeline::segments(changes.map_or(&[][..], |c| c.as_slice()), from, to);
			o.put("segments", timeline::json(&segments));
		}
		"media" => media_state(s, &mut o),
		// Its lines are the stream's, not the reading's (`journal::Logs`).
		"log" => return None,
		_ => {}
	}
	if w.kind != "table" {
		o.opt("caption", caption);
	}
	(!o.is_empty()).then_some(o)
}

/// The level of a value, and how far it has turned (0 left out): by `levels` when the widget maps
/// its values to levels, else by its limits (the widget's over the address's own). A number
/// without limits is `normal`; a duration or a moment, and a text, have none.
fn level_of(d_levels: Option<&BTreeMap<String, String>>, w: Option<&Widget>, format: &str, scalar: Option<&Scalar>, s: &States) -> Option<(Level, f64)> {
	let scalar = scalar?;
	if let Some(levels) = d_levels.filter(|l| !l.is_empty()) {
		return Some((levels.get(&scalar.v.map_key()).and_then(|l| Level::parse(l)).unwrap_or(Level::Normal), 0.0));
	}
	// A number the widget gives is in its value's own unit; the value is in the client's (G133).
	let own = w.and_then(|w| w.value.as_deref());
	let num = |x: f64| own.map_or(x, |a| s.view.number_in_units(a, x));
	let bound = |b: &Option<Bound>| match b {
		Some(Bound::Num(n)) => n.as_f64().map(num),
		Some(Bound::Name(a)) => s.view.get(a).and_then(|v| v.v.num()),
		None => None,
	};
	let given = w.map(|w| [bound(&w.warning_above), bound(&w.critical_above), bound(&w.warning_below), bound(&w.critical_below)]);
	let judged = given.is_some_and(|g| g.iter().any(Option::is_some)) || w.is_some_and(|w| w.soft.is_some());
	// A value with a level of its own (a source's status) has it, unless something judges it.
	if let Some(own) = scalar.level.filter(|_| scalar.limits.is_none() && !judged) {
		return Some((own, 0.0));
	}
	let x = scalar.v.num()?;
	let mut limits = scalar.limits.clone();
	if let Some(given) = given.filter(|_| judged) {
		let mut l = limits.unwrap_or_default();
		l.warning_above = given[0].or(l.warning_above);
		l.critical_above = given[1].or(l.critical_above);
		l.warning_below = given[2].or(l.warning_below);
		l.critical_below = given[3].or(l.critical_below);
		// A distance: scaled as the unit is, not moved (°F: 9/5 of it, without the 32).
		l.soft = w.and_then(|w| w.soft).map_or(l.soft, |x| num(x) - num(0.0));
		limits = Some(l);
	}
	match limits {
		Some(l) if l != Limits::default() => Some(l.judge(x)),
		_ if format == "duration" || format == "time" => None,
		_ => Some((Level::Normal, 0.0)),
	}
}

fn put_level(o: &mut Obj, level: Option<(Level, f64)>) {
	if let Some((l, blend)) = level {
		o.put("level", l.as_str());
		let blend = format::round(blend, 3);
		if blend > 0.0 {
			o.put("blend", blend);
		}
	}
}

/// What a missing value shows, or a mapped one says.
fn text_of(map: Option<&BTreeMap<String, String>>, empty: Option<&str>, scalar: Option<&Scalar>, s: &States) -> Option<String> {
	match scalar {
		Some(x) => map.and_then(|m| m.get(&x.v.map_key())).cloned(),
		None => empty.map(|e| fill(s, e)).filter(|e| !e.is_empty()),
	}
}

fn value_state(w: &UiWidget, s: &States, o: &mut Obj) {
	let d = &w.def;
	let scalar = d.value.as_deref().and_then(|a| s.view.get(a));
	o.put("v", scalar.as_ref().map_or(Value::Null, |x| x.v.json()));
	o.opt("text", text_of(d.map.as_ref(), d.empty.as_deref(), scalar.as_ref(), s));
	let format = d.format.as_deref().or(scalar.as_ref().map(|x| x.format)).unwrap_or("number");
	put_level(o, level_of(d.levels.as_ref(), Some(d), format, scalar.as_ref(), s));
	// The full scale, when it is another value.
	let max = match &d.max {
		Some(Bound::Name(a)) => Some(a.clone()),
		None if matches!(w.kind.as_str(), "gauge" | "meter") || d.kind.as_deref().is_some_and(|k| k == "gauge" || k == "meter") => {
			scalar.as_ref().and_then(|x| match &x.max {
				Some(values::Max::Address(a)) => Some(a.clone()),
				_ => None,
			})
		}
		_ => None,
	};
	if let Some(a) = max {
		o.put("max", s.view.get(&a).map_or(Value::Null, |x| x.v.json()));
	}
}

fn item_state(i: &crate::settings::ListItem, s: &States) -> Obj {
	let mut o = Obj::new();
	match (&i.value, &i.text) {
		(Some(a), _) => {
			let scalar = s.view.get(a);
			o.put("v", scalar.as_ref().map_or(Value::Null, |x| x.v.json()));
			o.opt("text", text_of(i.map.as_ref(), i.empty.as_deref(), scalar.as_ref(), s));
			let format = i.format.as_deref().or(scalar.as_ref().map(|x| x.format)).unwrap_or("number");
			if i.map.as_ref().is_none_or(|m| m.is_empty()) {
				put_level(&mut o, level_of(None, None, format, scalar.as_ref(), s));
			}
		}
		(None, Some(t)) => o.put("text", fill(s, t)),
		_ => {}
	}
	o
}

fn bars_state(d: &Widget, s: &States, o: &mut Obj) {
	let source = d.source.as_deref().unwrap_or("");
	let field = d.field.as_deref().unwrap_or("");
	let items = s.view.collection(source).unwrap_or_default();
	o.put("v", Value::Array(items.iter().map(|i| i.get(field).map_or(Value::Null, |v| v.json())).collect()));
	if let Some(Labels::Field(f)) = &d.labels {
		let (_, unit, fmt) = values::field_def(source, f).unwrap_or(("", "", "text"));
		let labels = items.iter().map(|i| Value::from(i.get(f).map(|v| format::format(v.shown(), fmt, unit)).unwrap_or_default())).collect();
		o.put("labels", Value::Array(labels));
	}
	let judged = values::collection_def(source).and_then(|c| c.level_field) == Some(field);
	let levels = items
		.iter()
		.map(|i| {
			let level = if judged { s.view.item_level(source, i).map_or(Level::Normal, |l| l.0) } else { Level::Normal };
			Value::from(level.as_str())
		})
		.collect();
	o.put("levels", Value::Array(levels));
	if let Some(Bound::Name(a)) = &d.max {
		o.put("max", s.view.get(a).map_or(Value::Null, |x| x.v.json()));
	}
}

/// Orders two values of a field: numbers by size, texts without regard to case; missing last.
fn compare(a: Option<&V>, b: Option<&V>) -> Ordering {
	match (a, b) {
		(None, None) => Ordering::Equal,
		(None, _) => Ordering::Greater,
		(_, None) => Ordering::Less,
		(Some(a), Some(b)) => match (a.num(), b.num()) {
			(Some(x), Some(y)) => x.total_cmp(&y),
			_ => a.map_key().to_lowercase().cmp(&b.map_key().to_lowercase()),
		},
	}
}

fn table_state(w: &UiWidget, s: &States, o: &mut Obj) {
	let d = &w.def;
	let source = d.source.as_deref().unwrap_or("");
	let mut items: Vec<Item> = s.view.collection(source).unwrap_or_default();
	if let Some(filter) = &d.filter {
		items.retain(|i| filter.iter().all(|(f, want)| i.get(f).is_some_and(|v| v.matches(want))));
	}
	let total = items.len();
	// Another of its sorts when the client asked for one (most first), else its own.
	let asked = s.sorts.get(&w.id).filter(|f| d.sorts.iter().flatten().any(|s| s == *f));
	let sort = match asked {
		Some(f) => Some((f.as_str(), true)),
		None => d.sort.as_ref().map(|s| (s.field.as_str(), s.desc)),
	};
	if let Some((field, desc)) = sort {
		items.sort_by(|a, b| {
			let (x, y) = (a.fields.get(field), b.fields.get(field));
			match (x.is_some(), y.is_some(), desc) {
				(true, true, true) => compare(y, x),
				_ => compare(x, y),
			}
		});
	}
	items.truncate(d.limit.unwrap_or(LIMIT).min(LIMIT_MAX) as usize);
	// Only the fields the columns, the opened row and its actions need.
	let mut fields: Vec<(&str, Option<&BTreeMap<String, String>>)> = Vec::new();
	fn need<'a>(fields: &mut Vec<(&'a str, Option<&'a BTreeMap<String, String>>)>, f: &'a str, map: Option<&'a BTreeMap<String, String>>) {
		if let Some(e) = fields.iter_mut().find(|(x, _)| *x == f) {
			e.1 = e.1.or(map);
		} else {
			fields.push((f, map));
		}
	}
	for c in d.columns.iter().flatten().chain(d.expand.iter().flatten()) {
		need(&mut fields, &c.field, c.map.as_ref());
		if let Some(crate::settings::Bar { max: Bound::Name(m) }) = &c.bar
			&& m != "top"
		{
			need(&mut fields, m, None);
		}
	}
	if let Some(f) = &d.row_open {
		need(&mut fields, f, None);
	}
	// The client searches these itself.
	let searched = crate::ui::search_fields(d);
	for f in &searched {
		need(&mut fields, f, None);
	}
	let placeholders: Vec<String> = d
		.row_actions
		.iter()
		.flatten()
		.flat_map(|a| a.params.iter().flatten())
		.filter_map(|(_, v)| v.as_str().and_then(|s| s.strip_prefix('{')).and_then(|s| s.strip_suffix('}')).map(str::to_string))
		.collect();
	for f in &placeholders {
		need(&mut fields, f, None);
	}
	let rows: Vec<Value> = items
		.iter()
		.map(|i| {
			let mut row = Obj::new();
			row.put("key", i.key.as_str());
			put_level(&mut row, s.view.item_level(source, i));
			let mut f = Obj::new();
			for (field, map) in &fields {
				let Some(v) = i.get(field) else { continue };
				match map.and_then(|m| m.get(&v.map_key())) {
					Some(text) => f.put(field, text.as_str()),
					None => f.put(field, v.json()),
				}
			}
			row.put("f", f);
			Value::Object(row)
		})
		.collect();
	o.put("rows", Value::Array(rows));
	o.put("total", total as u64);
}

fn media_state(s: &States, o: &mut Obj) {
	let media = s.view.values.media.as_ref();
	let players: Vec<Value> = media
		.map(|m| m.players.as_slice())
		.unwrap_or_default()
		.iter()
		.map(|p| {
			let mut q = Obj::new();
			q.put("id", p.id.as_str());
			q.put("name", p.name.as_str());
			q.put("status", p.status.as_str());
			q.opt("title", p.title.as_deref());
			q.opt("artist", p.artist.as_deref());
			q.opt("album", p.album.as_deref());
			q.opt("length", p.length.map(|us| format::round(us as f64 / 1e6, 1)));
			q.opt("position", p.position.map(|us| format::round(us as f64 / 1e6, 1)));
			q.opt("volume", p.volume.map(|v| format::round(v * 100.0, 1)));
			q.put("has_art", p.has_art);
			q.put("can_next", p.can_next);
			q.put("can_previous", p.can_previous);
			q.put("can_play", p.can_play);
			q.put("can_pause", p.can_pause);
			q.put("can_seek", p.can_seek);
			Value::Object(q)
		})
		.collect();
	o.put("players", Value::Array(players));
	if let Some(v) = media.and_then(|m| m.volume.as_ref()) {
		let mut vol = Obj::new();
		vol.put("level", format::round(v.level as f64 * 100.0, 1));
		vol.put("muted", v.muted);
		o.put("volume", vol);
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::access::Role;
	use crate::actions::Caps;
	use crate::values::Units;

	#[test]
	fn tables_filter_sort_and_cut() {
		let config = crate::settings::read_over_defaults(&[crate::settings::Source::new(
			"a.toml",
			"[profiles.default]\ndashboards = [\"t\"]\n[dashboards.t]\ntitle = \"T\"\n[[dashboards.t.widgets]]\nid = \"p\"\ntype = \"table\"\nsource = \"processes\"\nlimit = 1\nsort = { field = \"name\" }\nsorts = [\"mem\"]\nfilter = { status = \"Sleeping\" }\ncolumns = [{ field = \"name\" }, { field = \"cpu\", map = { \"3.5\" = \"some\" } }]\n",
		)])
		.unwrap();
		let mut values = crate::fixtures::values(&config);
		let mut other = values.collections["processes"][0].clone();
		other.key = "7".into();
		other.fields.insert("name", V::Text("Another".into()));
		other.fields.insert("mem", V::Int(1));
		values.collections.get_mut("processes").unwrap().push(other);
		let caps = Caps::all(&[]);
		let ui = crate::ui::build(&crate::ui::tests::input(&config, &values, &caps, Role::Admin, "default", None));
		let d = ui.dashboard("t").unwrap();
		let mut sorts = HashMap::new();
		let s = States { view: View::new(&values, Role::Admin, Units::default()), control: true, sorts: &sorts, read: Sources::ALL };
		let st = widgets(d, &s).get("t/p").unwrap().clone();
		assert_eq!((st["rows"][0]["key"].as_str(), st["total"].as_u64()), (Some("7"), Some(2)));
		sorts.insert("t/p".to_string(), "mem".to_string());
		let s = States { view: View::new(&values, Role::Admin, Units::default()), control: true, sorts: &sorts, read: Sources::ALL };
		let st = widgets(d, &s).get("t/p").unwrap().clone();
		assert_eq!(st["rows"][0]["key"].as_str(), Some("4242"));
		assert_eq!(st["rows"][0]["f"], serde_json::json!({ "name": "some", "cpu": "some" }));
		// A sort it doesn't offer isn't taken.
		sorts.insert("t/p".to_string(), "pid".to_string());
		let s = States { view: View::new(&values, Role::Admin, Units::default()), control: true, sorts: &sorts, read: Sources::ALL };
		assert_eq!(widgets(d, &s).get("t/p").unwrap().clone()["rows"][0]["key"].as_str(), Some("7"));
	}

	#[test]
	fn levels_units_and_control_in_the_states() {
		let config = crate::settings::read_over_defaults(&[crate::settings::Source::new(
			"a.toml",
			r#"
control = true
[profiles.hot]
use = "default"
fahrenheit = true
dashboards = ["t"]
[actions.go]
name = "Go"
command = ["true"]
[dashboards.t]
title = "T"
[[dashboards.t.widgets]]
id = "temp"
type = "gauge"
value = "cpu.temp"
warning_above = "temp.nvme_composite"
soft = 0
caption = "{cpu.temp:temp} · {gpu.amd.temp:temp}"
[[dashboards.t.widgets]]
id = "gone"
type = "value"
value = "gpu.amd.usage"
empty = "No such GPU"
caption = "{gpu.amd.temp:temp} · {gpu.amd.power:watts}"
[[dashboards.t.widgets]]
id = "graph"
type = "graph"
values = ["gpu.amd.usage", "cpu.temp"]
empty = "Asleep"
[[dashboards.t.widgets]]
id = "go"
type = "button"
action = "go"
[[dashboards.t.widgets]]
id = "uptime"
type = "value"
value = "system.uptime"
"#,
		)])
		.unwrap();
		let values = crate::fixtures::values(&config);
		let caps = Caps::all(&[]);
		let ui = crate::ui::build(&crate::ui::tests::input(&config, &values, &caps, Role::Admin, "hot", None));
		let d = ui.dashboard("t").unwrap();
		let sorts = HashMap::new();
		let state = |control: bool| {
			let s = States { view: View::new(&values, Role::Admin, ui.units), control, sorts: &sorts, read: Sources::ALL };
			widgets(d, &s)
		};
		let on = state(true);
		// 55.5 °C is 131.9 °F; the NVMe's 41.5 °C (106.7 °F) is where it turns warning, and it is
		// near critical's 95 °C (203 °F) by (131.9 - 106.7) / (203 - 106.7).
		assert_eq!(on["t/temp"]["v"], 131.9);
		assert_eq!(on["t/temp"]["level"], "warning");
		assert_eq!(on["t/temp"]["blend"], 0.262);
		assert_eq!(on["t/temp"]["caption"], "132°F");
		assert_eq!(on["t/gone"], serde_json::json!({ "v": null, "text": "No such GPU" }));
		assert_eq!(on["t/graph"], serde_json::json!({ "v": [null, 131.9], "text": "Asleep" }));
		assert_eq!(on["t/go"]["enabled"], true);
		// A duration has no level.
		assert_eq!(on["t/uptime"], serde_json::json!({ "v": 3600 }));
		let off = state(false);
		assert_eq!(off["t/go"]["enabled"], false);
		// The history in °F too.
		let mut ring = crate::history::Ring::new(10);
		ring.push_points(1000, [("cpu.temp".to_string(), Some(100.0))]);
		let h = crate::history::json(d, &ring, &values, ui.units, 2000);
		assert_eq!(h["t/graph"], serde_json::json!({ "t": [1000], "v": [[null], [212.0]] }));
	}

	/// A switch, a choice and a slider can be used only while their value is there; one whose settings
	/// give it none has nothing to wait for.
	#[test]
	fn a_control_waits_for_its_value_only_when_it_has_one() {
		let config = crate::settings::read_over_defaults(&[crate::settings::Source::new(
			"a.toml",
			r#"
control = true
[profiles.default]
dashboards = ["t"]
[actions.go]
name = "Go"
command = ["true"]
params.to = { choices = ["true", "false"] }
params.level = { range = [0, 100] }
[dashboards.t]
title = "T"
widgets = [
	{ id = "toggle", type = "toggle", action = "go", param = "to", on = "true", off = "false" },
	{ id = "select", type = "select", action = "go", param = "to" },
	{ id = "slider", type = "slider", action = "go", param = "level" },
	{ id = "toggle_now", type = "toggle", action = "go", param = "to", on = "true", off = "false", value = "cpu.usage" },
	{ id = "select_now", type = "select", action = "go", param = "to", value = "cpu.usage" },
	{ id = "slider_now", type = "slider", action = "go", param = "level", value = "cpu.usage" },
]
"#,
		)])
		.unwrap();
		let mut values = crate::fixtures::values(&config);
		let caps = Caps::all(&[]);
		let ui = crate::ui::build(&crate::ui::tests::input(&config, &values, &caps, Role::Admin, "default", None));
		let d = ui.dashboard("t").unwrap();
		let sorts = HashMap::new();
		let state = |values: &crate::values::Values, control: bool| widgets(d, &States { view: View::new(values, Role::Admin, ui.units), control, sorts: &sorts, read: Sources::ALL });
		let kinds = ["toggle", "select", "slider"];
		let known = state(&values, true);
		let off = state(&values, false);
		values.scalars.remove("cpu.usage");
		let gone = state(&values, true);
		for kind in kinds {
			let (own, now) = (format!("t/{kind}"), format!("t/{kind}_now"));
			for st in [&known, &gone] {
				assert_eq!(st[&own], serde_json::json!({ "v": null, "enabled": true }), "{kind} without a value");
			}
			assert!(!known[&now]["v"].is_null());
			assert_eq!(known[&now]["enabled"], true, "{kind} with its value");
			assert_eq!(gone[&now], serde_json::json!({ "v": null, "enabled": false }), "{kind}, its value gone");
			assert_eq!((&off[&own]["enabled"], &off[&now]["enabled"]), (&Value::from(false), &Value::from(false)), "{kind}, control off");
		}
	}

	#[test]
	fn a_widgets_numbers_are_in_its_values_unit() {
		// G133: thresholds, soft, a scale's ends and a graph's floor, written in °C and B/s, are
		// turned into °F and bit/s as the value is.
		let config = crate::settings::read_over_defaults(&[crate::settings::Source::new(
			"a.toml",
			r#"
[profiles.hot]
use = "default"
fahrenheit = true
network_bits = true
dashboards = ["t"]
[dashboards.t]
title = "T"
[[dashboards.t.widgets]]
id = "temp"
type = "gauge"
value = "cpu.temp"
warning_above = 50
critical_above = 85
soft = 0
min = 20
max = 100
[[dashboards.t.widgets]]
id = "cool"
type = "value"
value = "cpu.temp"
warning_above = 60
soft = 10
[[dashboards.t.widgets]]
id = "net"
type = "graph"
values = ["net.rx"]
floor = 65536
max = 1000000
[[dashboards.t.widgets]]
id = "sensors"
type = "table"
source = "temps"
columns = [{ field = "label" }, { field = "value", bar = { max = 100 } }]
"#,
		)])
		.unwrap();
		let values = crate::fixtures::values(&config);
		let caps = Caps::all(&[]);
		let ui = crate::ui::build(&crate::ui::tests::input(&config, &values, &caps, Role::Admin, "hot", None));
		let d = ui.dashboard("t").unwrap();
		let sorts = HashMap::new();
		let s = States { view: View::new(&values, Role::Admin, ui.units), control: true, sorts: &sorts, read: Sources::ALL };
		let on = widgets(d, &s);
		// 55.5 °C (131.9 °F): over 50 °C (122 °F), under 85 °C (185 °F) — not critical against 85.
		assert_eq!((on["t/temp"]["v"].as_f64(), on["t/temp"]["level"].as_str()), (Some(131.9), Some("warning")));
		// 60 °C is 140 °F, and 10 °C of soft 18 °F: 131.9 °F is (131.9 - 122) / 18 of the way there.
		assert_eq!(on["t/cool"]["level"], "normal");
		assert_eq!(on["t/cool"]["blend"], 0.55);
		let json = &ui.doc;
		let widget = |id: &str| json["dashboards"].as_array().unwrap().iter().find(|d| d["id"] == "t").unwrap()["widgets"].as_array().unwrap().iter().find(|w| w["id"] == format!("t/{id}")).unwrap().clone();
		assert_eq!((widget("temp")["min"].as_f64(), widget("temp")["max"].as_f64()), (Some(68.0), Some(212.0)));
		assert_eq!((widget("net")["floor"].as_f64(), widget("net")["max"].as_f64()), (Some(524_288.0), Some(8_000_000.0)));
		// G189: a table column's bar too.
		assert_eq!(widget("sensors")["columns"][1]["bar"]["max"].as_f64(), Some(212.0));
	}
}
