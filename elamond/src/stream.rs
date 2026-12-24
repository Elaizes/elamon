//! `GET /api/v1/stream` and `POST /api/v1/stream/{id}` (docs/protocol.md): what a client reads
//! while a computer is on its screen. An `open` line, then a `data` line for the dashboard on
//! screen every interval, and a `ui` line whenever the client's `ui` changes. Each stream runs on a
//! task of its own; `POST /api/v1/stream/{id}` reaches it through the hub.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, Extension, Path, Query, State};
use axum::http::{header, HeaderValue};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::{mpsc, watch, Notify};

use crate::access::Caller;
use crate::consts::{cadence, limit};
use crate::errors::ErrorCode;
use crate::journal::{self, Logs};
use crate::server::{self, body_of, data_of, dashboard_in, draws_from, error, heads_of, needs_of, ClientApp, Hub, TokenHash, Want};
use crate::ui::{Obj, Put, Sources, Ui};

/// An open stream, as the hub knows it.
pub struct Open {
	/// The client it is for.
	pub client: String,
	opened: Instant,
	ctl: Arc<Ctl>,
	/// What it sends for now, to check changes against.
	shown: Arc<Mutex<Shown>>,
}

/// The `ui` a stream sends for now, and the dashboard on screen.
struct Shown {
	ui: Arc<Ui>,
	dashboard: Option<String>,
}

impl Open {
	/// The change that waits for the stream to look, if one does.
	#[cfg(test)]
	pub(crate) fn waiting(&self) -> Option<Change> {
		self.ctl.change.lock().unwrap().clone()
	}
}

/// What reaches a stream from outside: the changes asked for since it last looked, merged into
/// one, and whether to end. However often a client asks, and whether or not the stream gets to
/// look (a client that doesn't read holds it up), no more than that waits for it.
struct Ctl {
	change: Mutex<Option<Change>>,
	changed: Notify,
	/// Why it is to end, once it is, for the journal.
	end: watch::Sender<Option<&'static str>>,
}

impl Ctl {
	fn new() -> Ctl {
		Ctl { change: Mutex::new(None), changed: Notify::new(), end: watch::channel(None).0 }
	}

	/// Adds `c` to what waits for the stream.
	fn change(&self, c: Change) {
		{
			let mut waiting = self.change.lock().unwrap_or_else(|p| p.into_inner());
			let merged = match waiting.take() {
				Some(before) => before.then(c),
				None => c,
			};
			*waiting = Some(merged);
		}
		self.changed.notify_one();
	}

	fn take_change(&self) -> Option<Change> {
		self.change.lock().unwrap_or_else(|p| p.into_inner()).take()
	}

	/// Ends the stream, as soon as it looks or while it waits to send.
	fn end(&self, why: &'static str) {
		self.end.send_if_modified(|e| e.is_none() && e.replace(why).is_none());
	}
}

/// `POST /api/v1/stream/{id}`: each key optional.
#[derive(Deserialize, Default, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct Change {
	pub dashboard: Option<String>,
	pub interval: Option<u64>,
	/// Another of a table's `sorts`, by the table's id; `null` for the table's own order back.
	pub sort: BTreeMap<String, Option<String>>,
	/// Another filter of a `log`, by its id; `null` for its own level and no search back.
	pub log: BTreeMap<String, Option<LogFilter>>,
}

/// A `log`'s filter, whole: a level of the six (the widget's own when left out), and a search
/// (none when left out or empty).
#[derive(Deserialize, Default, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct LogFilter {
	pub level: Option<String>,
	pub search: Option<String>,
}

impl LogFilter {
	/// The filter as the stream keeps it; none for a level not of the six or a search too long.
	fn asked(&self) -> Option<journal::Asked> {
		journal::Asked::of(self.level.as_deref(), self.search.as_deref()).ok()
	}
}

impl Change {
	/// This change, then `later`: what the one and the other in turn would leave.
	fn then(mut self, later: Change) -> Change {
		if later.dashboard.is_some() {
			self.dashboard = later.dashboard;
		}
		if later.interval.is_some() {
			self.interval = later.interval;
		}
		self.sort.extend(later.sort);
		self.log.extend(later.log);
		self
	}
}

#[derive(Deserialize, Default)]
pub struct StreamQuery {
	dashboard: Option<String>,
	interval: Option<u64>,
	/// The widget types the client draws, as `ui` takes them; without it, those of its last `ui`.
	widgets: Option<String>,
}

/// The `open` line.
pub fn open_line(stream: &str, ui: &str) -> Obj {
	let mut o = Obj::new();
	o.put("type", "open");
	o.put("stream", stream);
	o.put("ui", ui);
	o
}

/// The `ui` line, when the client's `ui` changed.
pub fn ui_line(ui: &str, endpoints: &[String]) -> Obj {
	let mut o = Obj::new();
	o.put("type", "ui");
	o.put("ui", ui);
	o.put("endpoints", Value::Array(endpoints.iter().cloned().map(Value::from).collect()));
	o
}

fn line(o: Obj) -> Bytes {
	let mut s = serde_json::to_string(&Value::Object(o)).unwrap_or_default();
	s.push('\n');
	Bytes::from(s)
}

/// The interval a client asked for, within the service's tick and `cadence::STREAM_INTERVAL_MAX`.
fn interval_of(hub: &Hub, asked: Option<u64>, profile_ms: u64) -> Duration {
	Duration::from_millis(asked.unwrap_or(profile_ms)).clamp(hub.interval, cadence::STREAM_INTERVAL_MAX.max(hub.interval))
}

/// Opens a stream: its `open` line at once, the rest from a task of its own.
pub async fn open(
	State(hub): State<Arc<Hub>>,
	Extension(who): Extension<Caller>,
	Extension(app): Extension<ClientApp>,
	Extension(token): Extension<TokenHash>,
	ConnectInfo(peer): ConnectInfo<SocketAddr>,
	Query(q): Query<StreamQuery>,
) -> Response {
	let fixed = q.widgets.as_deref().map(draws_from);
	let draws = fixed.clone().or_else(|| hub.draws_of(&who.id, &app.kind));
	let frame = hub.frame.borrow().clone();
	let ui = hub.ui(&hub.ui_key(&who, &app.kind, draws), &frame);
	// A dashboard the client no longer gets is the first tab: the data lines say which they carry.
	let dashboard = dashboard_in(&ui, q.dashboard.as_deref()).or_else(|| dashboard_in(&ui, None)).map(|d| d.id.clone());
	let interval = interval_of(&hub, q.interval, ui.profile.interval_ms);
	let id = data_encoding::HEXLOWER.encode(&crate::store::random_bytes::<8>());
	let ctl = Arc::new(Ctl::new());
	let shared = Arc::new(Mutex::new(Shown { ui: ui.clone(), dashboard: dashboard.clone() }));
	register(&hub, &id, Open { client: who.id.clone(), opened: Instant::now(), ctl: ctl.clone(), shown: shared.clone() });

	let mut words = vec![format!("dashboard {}", dashboard.as_deref().unwrap_or("none")), format!("every {} ms", interval.as_millis())];
	let need = dashboard.as_deref().and_then(|d| ui.dashboard(d)).map(|d| needs_of(&ui, d)).unwrap_or_default();
	let heads = dashboard.as_deref().and_then(|d| ui.dashboard(d)).map(|d| heads_of(&ui, d)).unwrap_or_default();
	words.extend(need.words().into_iter().map(String::from));
	hub.stream_opened(&who, peer.ip(), &words.join(", "));
	let mut run = Run {
		want: hub.want(need, heads.clone()),
		hub: hub.clone(),
		id: id.clone(),
		token,
		kind: app.kind,
		fixed,
		ui: ui.clone(),
		shared,
		dashboard,
		need,
		heads,
		interval,
		sorts: HashMap::new(),
		last: None,
		quick: None,
		history: true,
		partial: false,
		logs: Logs::default(),
		logs_of: 0,
		log: Log { hub: hub.clone(), id, who, opened: Instant::now(), why: "connection closed" },
	};
	run.show_logs();
	let (tx, rx) = mpsc::channel::<Bytes>(4);
	// Sent before the task starts, so it is the first line whatever happens after.
	let _ = tx.try_send(line(open_line(&run.id, &ui.version)));
	tokio::spawn(run.run(tx, ctl));

	let body = futures_util::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|b| (Ok::<_, Infallible>(b), rx)) });
	let mut resp = Body::from_stream(body).into_response();
	let h = resp.headers_mut();
	h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/x-ndjson"));
	h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
	resp
}

/// Adds a stream to those open; a client's oldest beyond `limit::STREAMS_PER_CLIENT` ends.
fn register(hub: &Hub, id: &str, open: Open) {
	let mut streams = hub.streams.lock().unwrap_or_else(|p| p.into_inner());
	let client = open.client.clone();
	streams.insert(id.to_string(), open);
	let mut mine: Vec<(Instant, String)> = streams.iter().filter(|(_, o)| o.client == client).map(|(k, o)| (o.opened, k.clone())).collect();
	mine.sort();
	let over = mine.len().saturating_sub(limit::STREAMS_PER_CLIENT);
	for (_, old) in mine.into_iter().take(over) {
		if let Some(o) = streams.remove(&old) {
			o.ctl.end("the phone opened more streams than it may hold");
		}
	}
}

/// A stream as it runs.
struct Run {
	hub: Arc<Hub>,
	id: String,
	token: TokenHash,
	kind: String,
	/// The widget types the stream was opened with, if it was.
	fixed: Option<BTreeSet<String>>,
	ui: Arc<Ui>,
	shared: Arc<Mutex<Shown>>,
	dashboard: Option<String>,
	need: Sources,
	/// The heads of the addresses its dashboard and the header name (`heads_of`).
	heads: BTreeSet<String>,
	want: Want,
	interval: Duration,
	sorts: HashMap<String, String>,
	/// When the last `data` line went.
	last: Option<Instant>,
	/// When the last line went at once for a change, rather than with a reading.
	quick: Option<Instant>,
	/// The next `data` line carries `history`.
	history: bool,
	/// The last `data` line went from a reading without all the dashboard needs, so some widgets
	/// had no state: the first reading with all of it sends one at once.
	partial: bool,
	/// The `log`s on screen, with their journals' tails, and the filters the client asked for.
	logs: Logs,
	/// The settings (`Hub::config_gen`) whose links said which journals they read.
	logs_of: u64,
	log: Log,
}

impl Run {
	async fn run(mut self, tx: mpsc::Sender<Bytes>, ctl: Arc<Ctl>) {
		let mut frames = self.hub.frame.clone();
		frames.borrow_and_update();
		let mut end = ctl.end.subscribe();
		// The first line goes at once, from the reading there is, as the opening line's follow-up;
		// once every half interval for a phone that opens one stream after another.
		let mut opening = self.hub.first_at_once(&self.log.who.id, self.interval / 2);
		loop {
			let mut quick = false;
			if !std::mem::take(&mut opening) {
				tokio::select! {
					_ = tx.closed() => break,
					_ = end.wait_for(Option::is_some) => break,
					_ = ctl.changed.notified() => {
						let Some(c) = ctl.take_change() else { continue };
						self.apply(c);
						// A new dashboard or order goes out at once, from the reading there is; otherwise
						// with the next one, as it would anyway. At once no more than once every half
						// interval, however often the client changes it.
						quick = self.last.is_none() && self.quick.is_none_or(|q| q.elapsed() >= self.interval / 2);
						if !quick {
							continue;
						}
					}
					r = frames.changed() => if r.is_err() {
						self.log.why = "the service is stopping";
						break;
					},
				}
			}
			let frame = frames.borrow_and_update().clone();
			// Revoking a phone ends its streams within a tick, not when it next reconnects.
			let Some(who) = self.hub.authorized(&self.token.0) else {
				self.log.why = "the phone was unpaired";
				break;
			};
			self.log.who = who.clone();
			let draws = self.fixed.clone().or_else(|| self.hub.draws_of(&who.id, &self.kind));
			let ui = self.hub.ui(&self.hub.ui_key(&who, &self.kind, draws), &frame);
			if ui.version != self.ui.version {
				if !send(&tx, &mut end, line(ui_line(&ui.version, &self.hub.endpoints()))).await {
					break;
				}
				self.set_ui(ui);
			}
			// A link's scope says whether its unit's journal is the system's or the user's, and no `ui`
			// has it: new settings may move a log to another journal.
			if self.hub.config_gen() != self.logs_of {
				self.show_logs();
			}
			// The first line of a dashboard doesn't wait for a reading made with all it needs: a widget
			// whose sources the reading hasn't has no state in it (the client shows it loading), and
			// gets one in the line of the first reading that has them.
			let Some(dashboard) = self.dashboard.as_deref().and_then(|d| self.ui.dashboard(d)) else { continue };
			// Ticks jitter a little; a tenth of the interval of slack keeps 2 s from becoming 3 s.
			let complete = frame.read.covers(self.need);
			let due = self.last.is_none_or(|l| l.elapsed() + self.interval / 10 >= self.interval) || (self.partial && complete);
			if !due {
				continue;
			}
			let mut data = data_of(&self.hub, &self.ui, dashboard, &who, &frame, &self.sorts, self.history);
			self.logs.put(&mut data);
			if !send(&tx, &mut end, line(data)).await {
				break;
			}
			self.hub.still_here(&who);
			let now = Instant::now();
			self.last = Some(now);
			self.partial = !complete;
			if quick {
				self.quick = Some(now);
			}
			self.history = false;
		}
		if let Some(why) = *end.borrow() {
			self.log.why = why;
		}
		// Its log, dropped with it, takes it off the hub's streams.
	}

	/// Takes a new `ui`: the dashboard on screen stays, or becomes the first tab when it is gone.
	/// With other widgets, there or in the header, or in other units, it comes with its history again:
	/// a graph may be new, or reach further back. Another title alone brings none: one that shows a
	/// value is another in most `ui`s.
	fn set_ui(&mut self, ui: Arc<Ui>) {
		self.shared.lock().unwrap_or_else(|p| p.into_inner()).ui = ui.clone();
		let had = std::mem::replace(&mut self.ui, ui);
		let on = self.dashboard.as_deref();
		let gone = on.is_none_or(|d| self.ui.dashboard(d).is_none());
		let drawn = |ui: &Ui| {
			let widgets = |id: Option<&str>| id.and_then(|d| ui.dashboard(d)).map(|d| d.widgets.clone());
			(ui.units, widgets(on), widgets(ui.header.as_deref()))
		};
		let same = !gone && drawn(&self.ui) == drawn(&had);
		if gone {
			self.dashboard = dashboard_in(&self.ui, None).map(|d| d.id.clone());
		}
		if !same {
			self.anew();
		}
		self.update_need();
	}

	/// The next reading sends a line, with its history.
	fn anew(&mut self) {
		self.last = None;
		self.history = true;
	}

	fn update_need(&mut self) {
		let on = self.dashboard.as_deref().and_then(|d| self.ui.dashboard(d));
		let need = on.map(|d| needs_of(&self.ui, d)).unwrap_or_default();
		let heads = on.map(|d| heads_of(&self.ui, d)).unwrap_or_default();
		if need != self.need || heads != self.heads {
			self.need = need;
			self.heads = heads.clone();
			self.want.set(need, heads);
		}
		self.shared.lock().unwrap_or_else(|p| p.into_inner()).dashboard = self.dashboard.clone();
		self.show_logs();
	}

	/// Holds the tails of the journals of the `log`s of the dashboard on screen, and lets go of the
	/// rest.
	fn show_logs(&mut self) {
		self.logs_of = self.hub.config_gen();
		let config = self.hub.config();
		let on = self.dashboard.as_deref().and_then(|d| self.ui.dashboard(d));
		let hub = &self.hub;
		self.logs.show(on.map(|d| journal::on_screen(d, &config)).unwrap_or_default(), |key| if *key == journal::Key::Events { hub.events.tail() } else { hub.journal.tail(key) });
	}

	/// What `POST /api/v1/stream/{id}` asked for, checked there, from the next line on.
	fn apply(&mut self, c: Change) {
		if let Some(d) = c.dashboard.filter(|d| self.ui.dashboard(d).is_some()) {
			// Said in the journal, so a stream's dashboards can be followed there.
			if self.dashboard.as_deref() != Some(d.as_str()) {
				eprintln!("stream: \"{}\" now on dashboard {d}", self.log.who.name);
			}
			self.dashboard = Some(d);
			self.anew();
		}
		if let Some(ms) = c.interval {
			self.interval = interval_of(&self.hub, Some(ms), ms);
		}
		if !c.sort.is_empty() {
			for (table, field) in c.sort {
				match field {
					Some(f) => self.sorts.insert(table, f),
					None => self.sorts.remove(&table),
				};
			}
			// The new order at once, as the dashboard would come.
			self.last = None;
		}
		if !c.log.is_empty() {
			for (id, filter) in c.log {
				self.logs.ask(&id, filter.as_ref().and_then(LogFilter::asked));
			}
			// Its lines anew at once, as an order would come.
			self.last = None;
		}
		self.update_need();
	}
}

/// Sends `line` on the stream, unless it is to end meanwhile: a client that stops reading holds
/// the line up, not the end of the stream. False when the stream is over.
async fn send(tx: &mpsc::Sender<Bytes>, end: &mut watch::Receiver<Option<&'static str>>, line: Bytes) -> bool {
	tokio::select! {
		sent = tx.send(line) => sent.is_ok(),
		_ = end.wait_for(Option::is_some) => false,
	}
}

/// Says in the journal when a stream ends, how long it lasted and why.
struct Log {
	hub: Arc<Hub>,
	id: String,
	who: Caller,
	opened: Instant,
	why: &'static str,
}

impl Drop for Log {
	fn drop(&mut self) {
		self.hub.streams.lock().unwrap_or_else(|p| p.into_inner()).remove(&self.id);
		self.hub.stream_closed(&self.who, self.opened.elapsed(), self.why);
	}
}

/// Changes what an open stream of this client sends, from its next line.
pub async fn change(State(hub): State<Arc<Hub>>, Extension(who): Extension<Caller>, Path(id): Path<String>, body: Bytes) -> Response {
	let c: Change = match body_of(&body) {
		Ok(c) => c,
		Err(r) => return *r,
	};
	let found = {
		let streams = hub.streams.lock().unwrap_or_else(|p| p.into_inner());
		streams.get(&id).filter(|o| o.client == who.id).map(|o| {
			let shown = o.shown.lock().unwrap_or_else(|p| p.into_inner());
			(o.ctl.clone(), shown.ui.clone(), shown.dashboard.clone())
		})
	};
	let Some((ctl, ui, on)) = found else { return error(ErrorCode::NoSuchStream) };
	if c.dashboard.as_deref().is_some_and(|d| ui.dashboard(d).is_none()) {
		return error(ErrorCode::NoSuchDashboard);
	}
	for (table, field) in &c.sort {
		if !sorts_by(&ui, table, field.as_deref()) {
			return server::error_with(ErrorCode::BadSort, table.clone());
		}
	}
	if !c.log.is_empty() {
		// The dashboard the request leaves the stream on: the one it asks for, or one asked for before
		// that the stream hasn't taken up yet, or the one it shows.
		let waiting = ctl.change.lock().unwrap_or_else(|p| p.into_inner()).as_ref().and_then(|w| w.dashboard.clone());
		let on = c.dashboard.clone().or(waiting).or(on);
		let config = hub.config();
		let logs = on.as_deref().and_then(|d| ui.dashboard(d)).map(|d| journal::on_screen(d, &config)).unwrap_or_default();
		let shown = |id: &str| logs.iter().any(|(w, _)| w.id == id);
		if c.log.iter().any(|(id, f)| !shown(id) || f.as_ref().is_some_and(|f| f.asked().is_none())) {
			return server::error_with(ErrorCode::BadParam, "log");
		}
	}
	if ctl.end.borrow().is_some() {
		return error(ErrorCode::NoSuchStream);
	}
	ctl.change(c);
	Json(json!({ "ok": true })).into_response()
}

/// Whether the table `table` of `ui` may be sorted by `field`: one of its `sorts`, or its own
/// sort; `None`, its own order back, any table may.
pub(crate) fn sorts_by(ui: &Ui, table: &str, field: Option<&str>) -> bool {
	ui.dashboards.iter().flat_map(|d| d.all_widgets()).filter(|w| w.id == table && w.kind == "table").any(|w| match field {
		None => true,
		Some(f) => w.def.sorts.iter().flatten().any(|s| s == f) || w.def.sort.as_ref().is_some_and(|s| s.field == f),
	})
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn changes_waiting_merge_as_they_would_apply_in_turn() {
		let change = |body: &str| serde_json::from_str::<Change>(body).unwrap();
		let ctl = Ctl::new();
		ctl.change(change(r#"{"dashboard":"processes","sort":{"processes/table":"mem","other/table":"cpu"}}"#));
		ctl.change(change(r#"{"interval":5000,"sort":{"processes/table":null}}"#));
		ctl.change(change(r#"{"dashboard":"control"}"#));
		let merged = ctl.take_change().unwrap();
		assert_eq!(merged, change(r#"{"dashboard":"control","interval":5000,"sort":{"processes/table":null,"other/table":"cpu"}}"#));
		assert_eq!(ctl.take_change(), None);
		// Told to end once; the first reason stays.
		ctl.end("first");
		ctl.end("second");
		assert_eq!(*ctl.end.borrow(), Some("first"));
	}
}
