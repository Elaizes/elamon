//! The HTTPS API clients talk to: docs/protocol.md, API 2. Pairing is here, with
//! `GET /api/v1/ui` and snapshots; the stream is in `stream`, acting in `control`.

use std::collections::{BTreeSet, HashMap};
use std::hash::{Hash, Hasher};
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime};

use axum::extract::{ConnectInfo, DefaultBodyLimit, Extension, Query, Request, State};
use axum::http::header;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::watch;

use crate::access::{Caller, Role};
use crate::actions::Caps;
use crate::activity::Activity;
use crate::consts::{cadence, limit, protocol, timeout};
use crate::errors::ErrorCode;
use crate::history::Ring;
use crate::store::{self, Attempt};
use crate::stream::{self, Open};
use crate::ui::{self, Sources, Ui};
use crate::values::Values;

/// What the collector publishes every tick.
pub struct Frame {
	/// Counts the readings.
	pub seq: u64,
	/// Every value of the reading.
	pub values: Arc<Values>,
	/// What in the reading a client's `ui` may depend on, hashed: the addresses that have values,
	/// the keys of each collection, and what the computer can do.
	pub shape: u64,
	/// What the computer can do, for the built-in actions.
	pub caps: Arc<Caps>,
	/// The costlier sources read afresh for this reading.
	pub read: Sources,
	/// `hello`'s `features` but those decided when it is asked: `control` by the settings, `admin`
	/// and `editor` by the asking client's role.
	pub features: Arc<Vec<&'static str>>,
}

impl Frame {
	/// Before the first reading.
	pub fn empty() -> Frame {
		Frame {
			seq: 0,
			values: Arc::new(Values::default()),
			shape: 0,
			caps: Arc::new(Caps::default()),
			read: Sources::default(),
			features: Arc::new(vec!["processes"]),
		}
	}
}

/// What in `values` and `caps` a client's `ui` may depend on, hashed: which addresses have values,
/// the items of each collection, and what the computer can do. A reading with the same shape as
/// the one before needs no new `ui`, unless what the strings hold changed (see `Hub::ui`).
pub fn shape_of(values: &Values, caps: &Caps) -> u64 {
	let mut h = std::collections::hash_map::DefaultHasher::new();
	// A source's by what it has had since it started, so a value that comes and goes (a link that
	// drops, a reading the station leaves out) doesn't make a new `ui`; one new to it does.
	for a in values.scalars.keys().filter(|a| !values.known.contains_key(*a)) {
		a.hash(&mut h);
	}
	for a in values.known.keys() {
		a.hash(&mut h);
	}
	for (name, items) in &values.collections {
		name.hash(&mut h);
		for i in items {
			i.key.hash(&mut h);
		}
	}
	values.power_profiles.hash(&mut h);
	format!("{caps:?}").hash(&mut h);
	h.finish()
}

/// What decides a client's `ui`: the same for two clients, the same document.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct UiKey {
	pub role: Role,
	/// The profile it gets: its own, or `default_profile`.
	pub profile: String,
	/// `android`, later `web`.
	pub kind: String,
	/// The widget types it draws; `None` for all of them.
	pub draws: Draws,
}

/// A `ui` as built, and what it was built from.
struct CachedUi {
	stamp: (u64, u64, Option<&'static str>, u64, u64),
	ui: Arc<Ui>,
	used: Instant,
}

/// The kinds of client the service knows, each with its part of a profile.
pub const CLIENT_KINDS: [&str; 2] = ["android", "web"];

/// What the client says it is: `Elamon-Client: <kind>/<version>`. Without it, or of a kind the
/// service doesn't know, `android` of an unknown version: what it is decides the `ui` it gets, and
/// each kind is a `ui` of its own to keep.
#[derive(Clone, Debug, PartialEq)]
pub struct ClientApp {
	pub kind: String,
	pub version: Option<String>,
}

impl ClientApp {
	pub fn parse(header: Option<&str>) -> ClientApp {
		let unknown = ClientApp { kind: "android".into(), version: None };
		let Some(h) = header.map(str::trim).filter(|h| !h.is_empty()) else { return unknown };
		let (kind, version) = h.split_once('/').unwrap_or((h, ""));
		let kind = kind.trim().to_ascii_lowercase();
		let version = version.trim();
		if !CLIENT_KINDS.contains(&kind.as_str()) {
			return unknown;
		}
		let version_ok = (1..=32).contains(&version.len()) && version.bytes().all(|b| b.is_ascii_alphanumeric() || b".+-_".contains(&b));
		ClientApp { kind, version: version_ok.then(|| version.to_string()) }
	}

	/// "android/0.6.0", as clients.json and `elamond clients` have it; none of an unknown version.
	pub fn label(&self) -> Option<String> {
		self.version.as_ref().map(|v| format!("{}/{v}", self.kind))
	}
}

pub struct Hub {
	pub id: String,
	pub name: String,
	pub frame: watch::Receiver<Arc<Frame>>,
	/// Every value a graph or a spark shows, over the last `history_minutes`.
	pub history: Mutex<Ring>,
	/// The values the long history records, every 10 seconds, 5 minutes and hour, on disk.
	pub long: Arc<crate::history::Store>,
	/// The UPS sources of the settings, each read by a poller of its own.
	pub nut: crate::nut::Runtime,
	/// The `command`, `http` and `file` sources, each read by a task of its own while it is needed.
	pub feeds: crate::feeds::Runtime,
	/// The monitors as Hyprland has them, read by a thread of its own while they are shown, and their actions.
	pub displays: Arc<crate::displays::Displays>,
	/// The journals the streams' `log`s follow, and the pages of older lines asked for.
	pub journal: crate::journal::Journal,
	/// The events the rules and `elamond notify` make: kept, shown by `log`s and sent on.
	pub events: Arc<crate::events::Events>,
	pub interval: Duration,
	/// Swapped whole when the settings files change; see `config()`.
	config: RwLock<Arc<store::Config>>,
	/// Counts the settings taken up, and the times they stopped parsing: a `ui` built before is stale.
	config_gen: AtomicU64,
	pub bus: crate::bus::Bus,
	/// Set after an action, so the next tick re-reads what it may have changed.
	pub refresh: AtomicBool,
	clients: RwLock<ClientCache>,
	pair_lock: Arc<tokio::sync::Mutex<()>>,
	/// The data directory: the paired phones, the activity log and `elamond control off`'s file.
	pub dir: PathBuf,
	/// Where the settings are, phones.toml among them, which pairing writes to.
	pub place: store::Place,
	/// `elamond control off` holds control off, as last looked.
	control_off: AtomicBool,
	/// Why the settings files don't parse, while they don't: control is off meanwhile.
	settings_broken: Mutex<Option<String>>,
	pub activity: Activity,
	/// The settings' actions running now, by id: one run of each at a time (G158).
	pub running: Mutex<BTreeSet<String>>,
	/// The settings files as they were when last read: what the watcher compares with, and the
	/// one lock every read of them takes, so an older read never lands over a newer one (R12).
	settings_seen: Mutex<store::Stamp>,
	/// Unix time the computer booted, as read when the service started: process start times
	/// count from it.
	pub boot_time: u64,
	/// When a stream of each phone last sent its first line at once (`first_at_once`).
	first_lines: Mutex<HashMap<String, Instant>>,
	/// What the clients looking now need read, by who asked: streams and snapshots. Beside the
	/// costlier sources, the heads of the addresses on their screens (`ui::Dashboard::heads`):
	/// the `command`, `http` and `file` sources to read.
	wants: Mutex<HashMap<u64, (Sources, BTreeSet<String>)>>,
	next_want: AtomicU64,
	/// Each `ui` built lately, by what decides it.
	uis: Mutex<HashMap<UiKey, CachedUi>>,
	/// The open streams, by id.
	pub(crate) streams: Mutex<HashMap<String, Open>>,
	/// The app each client said it is last ("android/0.6.0") and the address it came from, and when
	/// that was written down, by its id.
	apps: Mutex<HashMap<String, AppNote>>,
	/// A client's app and address are written down at most this often (`cadence::APP_NOTE`).
	app_note: Duration,
	/// The widget types each client said it draws in its last `GET /api/v1/ui`, by its id and kind:
	/// what its streams describe with.
	draws: Mutex<HashMap<(String, String), Draws>>,
	/// Where the computer is now, as paired phones are told (`endpoints`), and how often that changed.
	endpoints: RwLock<Arc<Vec<String>>>,
	endpoints_gen: AtomicU64,
	/// What `endpoints` are made of besides `names` from the settings: the addresses a phone could
	/// reach the service at, and the computer's Tailscale name, as `Upkeep` last found them.
	reach: Mutex<Reach>,
	/// The SHA-256 of the certificate the service presents, as `hello` tells it; after
	/// `elamond rotate-cert`, the new one's.
	fingerprint: RwLock<String>,
	/// Unix time the service started.
	pub started: u64,
	/// Held by every write of the admin API to the settings, so a check and its write are one step.
	pub writes: tokio::sync::Mutex<()>,
	/// The addresses the service listens on now, as `Upkeep` last set them up.
	listening: RwLock<Vec<SocketAddr>>,
	/// The real certificate for browsers (`[web] cert_*`), as last loaded or found wrong.
	pub web_cert: RwLock<Option<crate::webcert::State>>,
}

/// The addresses a phone could reach the service at, the local network first, and the computer's
/// Tailscale name: `endpoints` with the settings' `names` between them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reach {
	pub addrs: Vec<IpAddr>,
	pub tailscale: Option<String>,
}

/// The widget types a client draws; `None` for all of them.
pub type Draws = Option<BTreeSet<String>>;

/// The app a client said it is last and the address it came from, as clients.json is to have them;
/// None for what isn't known.
struct AppNote {
	said: Option<String>,
	from: Option<String>,
	/// When it was last written down.
	written: Option<Instant>,
	/// A write waits for its turn, and will write what the client said last.
	pending: bool,
}

/// The hash of the token a request came with, so a stream can tell when it is revoked.
#[derive(Clone)]
pub struct TokenHash(pub String);

struct ClientCache {
	stamp: Option<(SystemTime, u64, u64)>,
	/// Token hashes and the phones they belong to.
	clients: Vec<(String, Caller)>,
}

impl Hub {
	/// The hub for a service whose state is in `dir`, its settings in `place`.
	#[allow(clippy::too_many_arguments)]
	pub fn new(
		id: String,
		name: String,
		frame: watch::Receiver<Arc<Frame>>,
		history: Ring,
		interval: Duration,
		config: Arc<store::Config>,
		dir: PathBuf,
		place: store::Place,
	) -> Self {
		let long = crate::history::Store::new(dir.join(crate::history::disk::DIR));
		long.set_keep(config.history.keep);
		let seen = place.stamp();
		Hub {
			id,
			name,
			frame,
			history: Mutex::new(history),
			long: Arc::new(long),
			nut: crate::nut::Runtime::default(),
			feeds: crate::feeds::Runtime::default(),
			displays: Arc::new({
				let d = crate::displays::Displays::new();
				d.apply(&config.displays);
				d
			}),
			journal: crate::journal::Journal::default(),
			events: Arc::new(crate::events::Events::load(&dir, config.clone())),
			interval,
			config: RwLock::new(config),
			config_gen: AtomicU64::new(0),
			bus: crate::bus::Bus::new(),
			refresh: AtomicBool::new(false),
			clients: RwLock::new(ClientCache { stamp: None, clients: Vec::new() }),
			pair_lock: Arc::new(tokio::sync::Mutex::new(())),
			control_off: AtomicBool::new(store::control_held_off(&dir)),
			settings_broken: Mutex::new(None),
			activity: Activity::load(&dir),
			running: Mutex::new(BTreeSet::new()),
			settings_seen: Mutex::new(seen),
			boot_time: sysinfo::System::boot_time().unwrap_or(0),
			first_lines: Mutex::new(HashMap::new()),
			wants: Mutex::new(HashMap::new()),
			next_want: AtomicU64::new(1),
			uis: Mutex::new(HashMap::new()),
			streams: Mutex::new(HashMap::new()),
			apps: Mutex::new(HashMap::new()),
			app_note: cadence::APP_NOTE,
			draws: Mutex::new(HashMap::new()),
			endpoints: RwLock::new(Arc::new(Vec::new())),
			endpoints_gen: AtomicU64::new(0),
			reach: Mutex::new(Reach::default()),
			fingerprint: RwLock::new(String::new()),
			started: store::now(),
			writes: tokio::sync::Mutex::new(()),
			listening: RwLock::new(Vec::new()),
			web_cert: RwLock::new(None),
			dir,
			place,
		}
	}

	/// The phone a token's hash belongs to, rereading clients.json when `pair`, `revoke` or
	/// `clients role` changed it. A file that stops parsing is reported and the phones read
	/// before keep working, rather than all being locked out.
	pub fn authorized(&self, hash: &str) -> Option<Caller> {
		let stamp = store::clients_stamp_in(&self.dir);
		let stale = self.clients.read().map(|c| c.stamp != stamp || stamp.is_none()).unwrap_or(true);
		if stale && let Ok(mut c) = self.clients.write() {
			match store::load_clients_in(&self.dir) {
				Ok(list) => {
					let fresh: Vec<(String, Caller)> = list
						.iter()
						.map(|c| {
							let family = store::family_of(&list, &c.id);
							let who = Caller {
								id: c.id.clone(),
								name: c.name.clone(),
								role: c.role,
								profile: c.profile.clone(),
								app: c.app.clone(),
								address: c.address.clone(),
								family,
								web: c.web,
							};
							(c.token_hash.clone(), who)
						})
						.collect();
					for (_, now) in &fresh {
						if let Some((_, before)) = c.clients.iter().find(|(_, b)| b.id == now.id) {
							if before.role != now.role {
								eprintln!("clients: \"{}\" ({}) is now {}", now.name, now.id, now.role.as_str());
							}
							if before.profile != now.profile {
								let p = now.profile.as_deref().unwrap_or("the default profile");
								eprintln!("clients: \"{}\" ({}) now has {p}", now.name, now.id);
							}
						}
					}
					c.clients = fresh;
				}
				Err(e) if c.stamp != stamp => {
					eprintln!("{e}\n  keeping the {} paired phone(s) read before; fix the file or pair again", c.clients.len());
				}
				Err(_) => {}
			}
			c.stamp = stamp;
		}
		self.clients
			.read()
			.ok()?
			.clients
			.iter()
			.find(|(h, _)| store::same(h.as_bytes(), hash.as_bytes()))
			.map(|(_, who)| who.clone())
	}

	/// Notes the app a client says it is and the address `from` it came from; clients.json keeps the
	/// last of each, for `elamond clients`. They are written when they change: at once the first
	/// time, then at most once every `app_note` for a client, one write at a time, with what the
	/// client said last. A client that keeps saying another, or roams between networks, costs a
	/// write now and then, not one for each request.
	fn saw(self: &Arc<Self>, who: &Caller, app: &ClientApp, from: Option<IpAddr>) {
		let (label, address) = (app.label(), from.map(|a| a.to_canonical().to_string()));
		if label.is_none() && address.is_none() {
			return;
		}
		let wait = {
			let mut apps = self.apps.lock().unwrap_or_else(|p| p.into_inner());
			let note = apps.entry(who.id.clone()).or_insert_with(|| AppNote { said: None, from: None, written: None, pending: false });
			// What a request doesn't tell stays as it was told before.
			note.said = label.or(note.said.take());
			note.from = address.or(note.from.take());
			let kept = |noted: &Option<String>, file: &Option<String>| noted.is_none() || noted == file;
			// When it was last seen is written down too, at most once every `app_note`.
			let seen_lately = note.written.is_some_and(|t| t.elapsed() < self.app_note);
			if note.pending || (kept(&note.said, &who.app) && kept(&note.from, &who.address) && seen_lately) {
				return;
			}
			note.pending = true;
			note.written.map_or(Duration::ZERO, |t| self.app_note.saturating_sub(t.elapsed()))
		};
		let (id, name) = (who.id.clone(), who.name.clone());
		if wait.is_zero() {
			self.write_app(id, name);
		} else {
			let hub = self.clone();
			tokio::spawn(async move {
				tokio::time::sleep(wait).await;
				if let Some(writing) = hub.write_app(id, name) {
					let _ = writing.await;
				}
			});
		}
	}

	/// Notes that the client `who` reads a stream still, at most once every `app_note`: seen now, as
	/// what its last request said it is and from where.
	pub(crate) fn still_here(&self, who: &Caller) {
		{
			let mut apps = self.apps.lock().unwrap_or_else(|p| p.into_inner());
			let Some(note) = apps.get_mut(&who.id) else { return };
			if note.pending || note.written.is_none_or(|t| t.elapsed() < self.app_note) {
				return;
			}
		}
		self.write_app(who.id.clone(), who.name.clone());
	}

	/// Writes down what the client `id` said it is last and where it came from, off the runtime.
	fn write_app(&self, id: String, name: String) -> Option<tokio::task::JoinHandle<()>> {
		let (label, address) = {
			let mut apps = self.apps.lock().unwrap_or_else(|p| p.into_inner());
			let note = apps.get_mut(&id)?;
			note.pending = false;
			note.written = Some(Instant::now());
			(note.said.clone(), note.from.clone())
		};
		let dir = self.dir.clone();
		Some(tokio::task::spawn_blocking(move || {
			if let Err(e) = store::note_client(&dir, &id, label.as_deref(), address.as_deref(), Some(store::now())) {
				eprintln!("clients: can't note which app \"{name}\" ({id}) is and where it came from: {e}");
			}
		}))
	}

	/// The certificate's fingerprint as `hello` tells it.
	pub fn fingerprint(&self) -> String {
		self.fingerprint.read().map(|f| f.clone()).unwrap_or_default()
	}

	pub fn set_fingerprint(&self, fp: &str) {
		if let Ok(mut f) = self.fingerprint.write() {
			*f = fp.to_string();
		}
	}

	/// The addresses the service listens on now.
	pub fn listening(&self) -> Vec<SocketAddr> {
		self.listening.read().map(|l| l.clone()).unwrap_or_default()
	}

	pub fn set_listening(&self, now: Vec<SocketAddr>) {
		if let Ok(mut l) = self.listening.write() {
			*l = now;
		}
	}

	/// Takes the settings up again from the files now, rather than at the next look: after a write
	/// of the admin API, a pairing or an unpairing. The watcher then has nothing new to read.
	pub fn reload_now(&self) -> u64 {
		self.reread(true);
		self.config_gen()
	}

	/// `reload_now` on a blocking thread: from a request, which the runtime's few threads serve.
	pub async fn reload_off_thread(self: &Arc<Self>) -> u64 {
		let hub = self.clone();
		tokio::task::spawn_blocking(move || hub.reload_now()).await.unwrap_or_else(|_| self.config_gen())
	}

	/// Reads the settings again if the files changed since they were last read, or `always`;
	/// whether it took up new ones (settings that don't parse are said by `settings_failed`, G191).
	pub fn reread(&self, always: bool) -> bool {
		let mut seen = self.settings_seen.lock().unwrap_or_else(|p| p.into_inner());
		let now = self.place.stamp();
		if !always && now == *seen {
			return false;
		}
		*seen = now;
		match self.place.load() {
			Ok(c) => {
				self.set_config(c);
				true
			}
			Err(why) => {
				self.settings_failed(why);
				false
			}
		}
	}

	/// The settings as last read.
	pub fn config(&self) -> Arc<store::Config> {
		self.config.read().map(|c| c.clone()).unwrap_or_else(|p| p.into_inner().clone())
	}

	/// Why the settings files don't parse now, if they don't.
	pub fn settings_broken(&self) -> Option<String> {
		self.settings_broken.lock().unwrap_or_else(|p| p.into_inner()).clone()
	}

	/// Whether phones may act, as last looked: `control = true` in the settings, settings that
	/// parse, and no `elamond control off`.
	pub fn control_on(&self) -> bool {
		self.off_reason().is_none()
	}

	/// Why control is off, as last looked, if it is: the settings stopped parsing
	/// (`settings_unreadable`), `elamond control off` (`held_off`), or `control = false` (`settings`).
	pub fn off_reason(&self) -> Option<&'static str> {
		if self.settings_broken.lock().map(|b| b.is_some()).unwrap_or(true) {
			Some("settings_unreadable")
		} else if self.control_off.load(Ordering::SeqCst) {
			Some("held_off")
		} else if !self.config().control {
			Some("settings")
		} else {
			None
		}
	}

	/// The settings files no longer parse (`why`): the settings read before stay, but control is
	/// off until they parse again, so a half-written file can't leave it on.
	pub fn settings_failed(&self, why: String) {
		let mut broken = self.settings_broken.lock().unwrap_or_else(|p| p.into_inner());
		if broken.as_deref() != Some(why.as_str()) {
			let was = if self.config().control { "; control is off until they parse again" } else { "" };
			eprintln!("settings: they don't parse, so the ones read before stay{was}:\n  {why}");
			*broken = Some(why);
			self.config_gen.fetch_add(1, Ordering::SeqCst);
			self.refresh_soon();
		}
	}

	/// Looks at `elamond control off`'s file, says in the log when that changed, and returns
	/// whether control is held off.
	pub fn sync_control_off(&self) -> bool {
		let off = store::control_held_off(&self.dir);
		if self.control_off.swap(off, Ordering::SeqCst) != off {
			if off {
				eprintln!("control: held off by `elamond control off`; no phone acts until `elamond control on`");
			} else {
				let by = if self.config().control { "on" } else { "off" };
				eprintln!("control: `elamond control on` let go of it; control is {by} by the settings");
			}
			self.refresh_soon();
		}
		off
	}

	/// Takes newly read settings. What only applies at start (address, port, name, mDNS,
	/// interval, history) is reported and left as it was.
	pub fn set_config(&self, new: store::Config) {
		let old = self.config();
		let restart: Vec<&str> = [
			("listen", old.listen != new.listen),
			("port", old.port != new.port),
			("name", old.name != new.name),
			("mdns", old.mdns != new.mdns),
			("interval_ms", old.interval_ms != new.interval_ms),
			("history_minutes", old.history_minutes != new.history_minutes),
		]
		.into_iter()
		.filter_map(|(k, changed)| changed.then_some(k))
		.collect();
		if !restart.is_empty() {
			eprintln!("settings: {} take effect after a restart", restart.join(", "));
		}
		if old.control != new.control {
			let held = if new.control && self.control_off.load(Ordering::SeqCst) { ", but `elamond control off` holds it off" } else { "" };
			eprintln!("settings: control is now {}{held}", if new.control { "on" } else { "off" });
		}
		if old.default_role != new.default_role {
			eprintln!("settings: phones pair as {} from now on", new.default_role.as_str());
		}
		self.long.set_keep(new.history.keep);
		self.nut.apply(&new);
		self.feeds.apply(&new);
		self.displays.apply(&new.displays);
		let control = new.control;
		let names_changed = old.names != new.names;
		let cert_name_changed = old.web.cert_name != new.web.cert_name;
		if let Ok(mut c) = self.config.write() {
			*c = Arc::new(new);
		}
		self.events.apply(self.config());
		// `names` reach the phones with the rest of the settings, in the same `ui`.
		if names_changed || cert_name_changed {
			let reach = self.reach.lock().unwrap_or_else(|p| p.into_inner());
			self.set_endpoints(self.endpoints_of(&reach));
		}
		if self.settings_broken.lock().unwrap_or_else(|p| p.into_inner()).take().is_some() {
			eprintln!("settings: they parse again; control is {} by them", if control { "on" } else { "off" });
		}
		self.config_gen.fetch_add(1, Ordering::SeqCst);
		self.refresh_soon();
	}

	/// Where the computer is now: the addresses a phone could reach the service at, the local network
	/// first, then names (`endpoints`).
	pub fn endpoints(&self) -> Arc<Vec<String>> {
		self.endpoints.read().map(|e| e.clone()).unwrap_or_else(|p| p.into_inner().clone())
	}

	/// Takes the addresses a phone could reach the service at and the computer's Tailscale name as
	/// they are now: with `names` from the settings, the `endpoints` paired phones are told.
	pub fn set_reach(&self, now: Reach) {
		let mut reach = self.reach.lock().unwrap_or_else(|p| p.into_inner());
		// Held while the settings' names are read, so a reread of them meanwhile can't be undone.
		self.set_endpoints(self.endpoints_of(&now));
		*reach = now;
	}

	/// Where phones are told the computer is, from `reach` and the settings' `names`: all but the
	/// name a real certificate is for (`[web] cert_name`). A connection by that name gets that
	/// certificate, which the app, pinning the service's own, would refuse.
	fn endpoints_of(&self, reach: &Reach) -> Vec<String> {
		let config = self.config();
		let mut e = crate::names::endpoints(&reach.addrs, &config.names, reach.tailscale.as_deref());
		if let Some(n) = &config.web.cert_name {
			e.retain(|h| !crate::webcert::same_name(h, n));
		}
		e
	}

	/// Takes where the computer is now; a change goes to the phones as a new `ui`.
	pub fn set_endpoints(&self, endpoints: Vec<String>) {
		let mut e = self.endpoints.write().unwrap_or_else(|p| p.into_inner());
		if **e != endpoints {
			*e = Arc::new(endpoints);
			self.endpoints_gen.fetch_add(1, Ordering::SeqCst);
		}
	}

	/// Counts the settings taken up, and the times they stopped parsing.
	pub fn config_gen(&self) -> u64 {
		self.config_gen.load(Ordering::SeqCst)
	}

	/// Asks the collector to re-read links, profiles, the volume and what the computer can do on
	/// its next tick.
	pub fn refresh_soon(&self) {
		self.refresh.store(true, Ordering::SeqCst);
	}

	/// Asks for `sources` to be read, and the settings' sources whose ids `heads` has, for as long
	/// as the answer is held.
	pub fn want(self: &Arc<Self>, sources: Sources, heads: BTreeSet<String>) -> Want {
		let id = self.next_want.fetch_add(1, Ordering::SeqCst);
		self.wants.lock().unwrap_or_else(|p| p.into_inner()).insert(id, (sources, heads));
		Want { hub: self.clone(), id }
	}

	/// What the clients looking now need read; none when nobody looks.
	pub fn wanted(&self) -> Option<Sources> {
		let wants = self.wants.lock().unwrap_or_else(|p| p.into_inner());
		(!wants.is_empty()).then(|| wants.values().fold(Sources::default(), |a, b| a.union(b.0)))
	}

	/// The heads of the addresses on the screens of the clients looking now: the `command`, `http`
	/// and `file` sources to read.
	pub fn wanted_heads(&self) -> BTreeSet<String> {
		let wants = self.wants.lock().unwrap_or_else(|p| p.into_inner());
		wants.values().flat_map(|(_, h)| h.iter().cloned()).collect()
	}

	/// Clients looking now: streams and snapshots.
	#[cfg(test)]
	pub fn watchers(&self) -> usize {
		self.wants.lock().map(|w| w.len()).unwrap_or(0)
	}

	/// The service as `ui` names it to a client of `role`, with what the computer offers in the
	/// reading `frame` and what of the admin API is open to that role.
	pub(crate) fn service_for(&self, frame: &Frame, role: Role) -> ui::Service {
		let cap = self.history.lock().map(|h| h.capacity()).unwrap_or(0);
		ui::Service {
			id: self.id.clone(),
			name: self.name.clone(),
			version: env!("CARGO_PKG_VERSION").into(),
			interval_ms: self.interval.as_millis() as u64,
			history_seconds: (self.interval * cap as u32).as_secs(),
			features: {
				let config = self.config();
				let mut f = features_of(&frame.features, config.control);
				f.extend(crate::admin::features_for(role, &config.web));
				f.sort_unstable();
				f
			},
			endpoints: self.endpoints().to_vec(),
		}
	}

	/// What decides the `ui` of `who`, a client of `kind` that draws `draws`.
	pub fn ui_key(&self, who: &Caller, kind: &str, draws: Draws) -> UiKey {
		let config = self.config();
		let asked = who.profile.as_deref().unwrap_or(&config.default_profile);
		UiKey { role: who.role, profile: config.profile(asked).id, kind: kind.to_string(), draws }
	}

	/// The widget types the client `id` of `kind` said it draws last; all, when it never said.
	pub fn draws_of(&self, id: &str, kind: &str) -> Draws {
		self.draws.lock().ok().and_then(|d| d.get(&(id.to_string(), kind.to_string())).cloned()).flatten()
	}

	fn remember_draws(&self, id: &str, kind: &str, draws: Draws) {
		if let Ok(mut d) = self.draws.lock() {
			d.insert((id.to_string(), kind.to_string()), draws);
		}
	}

	/// The `ui` of clients with `key`, from the reading `frame`: the one built before while nothing
	/// it depends on changed, and at least every `cadence::UI_REBUILD` while the strings it fills
	/// in may have.
	pub fn ui(&self, key: &UiKey, frame: &Frame) -> Arc<Ui> {
		let ticks = (cadence::UI_REBUILD.as_millis() / self.interval.as_millis().max(1)).max(1) as u64;
		let stamp = (frame.shape, self.config_gen(), self.off_reason(), frame.seq / ticks, self.endpoints_gen.load(Ordering::SeqCst));
		let now = Instant::now();
		if let Some(c) = self.uis.lock().unwrap_or_else(|p| p.into_inner()).get_mut(key)
			&& c.stamp == stamp
		{
			c.used = now;
			return c.ui.clone();
		}
		let config = self.config();
		let off_reason = stamp.2;
		let built = Arc::new(ui::build(&ui::Input {
			config: &config,
			values: &frame.values,
			caps: &frame.caps,
			service: self.service_for(frame, key.role),
			control: ui::Control { enabled: off_reason.is_none(), off_reason },
			role: key.role,
			profile: &key.profile,
			kind: &key.kind,
			draws: key.draws.as_ref(),
		}));
		let mut uis = self.uis.lock().unwrap_or_else(|p| p.into_inner());
		uis.retain(|_, c| now.duration_since(c.used) < cadence::UI_FORGET);
		// However many ways clients ask, a few documents are kept: the least lately asked for goes.
		while !uis.contains_key(key) && uis.len() >= limit::UIS_KEPT {
			let Some(oldest) = uis.iter().min_by_key(|(_, c)| c.used).map(|(k, _)| k.clone()) else { break };
			uis.remove(&oldest);
		}
		uis.insert(key.clone(), CachedUi { stamp, ui: built.clone(), used: now });
		built
	}

	/// Writes a stream opening in the journal.
	pub(crate) fn stream_opened(&self, who: &Caller, from: IpAddr, what: &str) {
		eprintln!("stream: \"{}\" ({}) opened from {}: {what}", who.name, who.role.as_str(), from.to_canonical());
	}

	/// Whether a stream of the phone `id` may send its first line at once, from the reading there
	/// is, rather than with the next: once every `gap` for the phone, so opening stream after stream
	/// costs no more than a line a reading.
	pub(crate) fn first_at_once(&self, id: &str, gap: Duration) -> bool {
		let now = Instant::now();
		let mut map = self.first_lines.lock().unwrap_or_else(|p| p.into_inner());
		map.retain(|k, t| k == id || now.duration_since(*t) < cadence::STREAM_INTERVAL_MAX);
		if map.get(id).is_some_and(|t| now.duration_since(*t) < gap) {
			return false;
		}
		map.insert(id.to_string(), now);
		true
	}

	/// Writes a stream closing in the journal.
	pub(crate) fn stream_closed(&self, who: &Caller, lasted: Duration, why: &str) {
		eprintln!("stream: \"{}\" closed after {}: {why}", who.name, duration_words(lasted));
	}
}

/// Sources asked for, until dropped.
pub struct Want {
	hub: Arc<Hub>,
	id: u64,
}

impl Want {
	/// Asks for other sources from now on.
	pub fn set(&self, sources: Sources, heads: BTreeSet<String>) {
		self.hub.wants.lock().unwrap_or_else(|p| p.into_inner()).insert(self.id, (sources, heads));
	}
}

impl Drop for Want {
	fn drop(&mut self) {
		self.hub.wants.lock().unwrap_or_else(|p| p.into_inner()).remove(&self.id);
	}
}

/// "45 s", "3 min 20 s", "2 h 5 min".
fn duration_words(d: Duration) -> String {
	let s = d.as_secs();
	match s {
		0..60 => format!("{s} s"),
		60..3600 => format!("{} min {} s", s / 60, s % 60),
		_ => format!("{} h {} min", s / 3600, s % 3600 / 60),
	}
}

pub fn router(hub: Arc<Hub>) -> Router {
	let body = || DefaultBodyLimit::max(limit::BODY_MAX);
	let private = Router::new()
		.route("/api/v1/ui", get(ui_doc))
		.route("/api/v1/stream", get(stream::open))
		.route("/api/v1/stream/{id}", post(stream::change).layer(body()))
		.route("/api/v1/snapshot", get(snapshot))
		.route("/api/v1/history", get(crate::history::api::history))
		.route("/api/v1/log", get(crate::journal::api::log))
		.route("/api/v1/actions/{id}", post(crate::control::action).layer(body()))
		.route("/api/v1/media/art", get(crate::control::art))
		.route("/api/v1/unpair", post(unpair))
		.merge(crate::admin::routes(hub.clone()))
		.route_layer(middleware::from_fn_with_state(hub.clone(), auth));
	Router::new()
		.route("/", get(crate::web::index))
		.route("/web/{*path}", get(crate::web::asset))
		.route("/api/v1/hello", get(hello))
		.route("/api/v1/pair", post(pair).layer(body()))
		.merge(private)
		.fallback(|| async { error(ErrorCode::NotFound) })
		.layer(middleware::from_fn(crate::web::api_headers))
		.with_state(hub)
}

pub fn error(code: ErrorCode) -> Response {
	(code.status(), Json(json!({ "error": code.as_str() }))).into_response()
}

/// An error with a word on it: what failed (`failed`), or which parameter is wrong (`bad_param`).
pub fn error_with(code: ErrorCode, message: impl Into<String>) -> Response {
	(code.status(), Json(json!({ "error": code.as_str(), "message": message.into() }))).into_response()
}

/// A body that isn't the JSON asked for: plain text, as axum answers what it can't read.
pub fn unreadable(e: impl std::fmt::Display) -> Response {
	(axum::http::StatusCode::BAD_REQUEST, format!("Failed to parse the request body as JSON: {e}")).into_response()
}

/// A JSON body of `T`; an empty one is `T`'s default.
pub fn body_of<T: serde::de::DeserializeOwned + Default>(bytes: &[u8]) -> Result<T, Box<Response>> {
	if bytes.iter().all(u8::is_ascii_whitespace) {
		return Ok(T::default());
	}
	serde_json::from_slice(bytes).map_err(|e| Box::new(unreadable(e)))
}

/// The token from an `Authorization: Bearer <token>` header; the scheme's case doesn't matter.
fn bearer(header: &str) -> Option<&str> {
	let (scheme, token) = header.trim_start().split_once(' ')?;
	let token = token.trim();
	(scheme.eq_ignore_ascii_case("bearer") && !token.is_empty()).then_some(token)
}

/// Every request behind a token: the client it is, and the app it says it is. A phone's token comes
/// as `Authorization: Bearer`, a browser's in its cookie, and each is let in by its own way alone.
/// A request by the cookie that changes anything must come from the page itself; and none, reading
/// or not, may come from another site's page (another port of this host is the same site, which
/// `SameSite` lets through), as `Sec-Fetch-Site` tells it (S29).
async fn auth(State(hub): State<Arc<Hub>>, mut req: Request, next: Next) -> Response {
	let bearer_token = req.headers().get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(bearer).map(str::to_string);
	let (token, by_cookie) = match bearer_token {
		Some(t) => (Some(t), false),
		None => (crate::web::cookie_token(req.headers(), &crate::web::cookie_name(&hub.id)), true),
	};
	let Some(token) = token else { return error(ErrorCode::Unauthorized) };
	let hash = store::sha256_hex(token.as_bytes());
	let Some(who) = hub.authorized(&hash).filter(|w| w.web == by_cookie) else {
		let mut refused = error(ErrorCode::Unauthorized);
		if by_cookie {
			refused.headers_mut().append(header::SET_COOKIE, crate::web::clear_cookie(&crate::web::cookie_name(&hub.id)));
		}
		return refused;
	};
	if by_cookie && ((crate::web::changes(req.method()) && !crate::web::same_origin(req.headers())) || crate::web::from_elsewhere(req.headers())) {
		eprintln!("web: \"{}\" ({}): {} {} not from the page itself; refused", who.name, who.id, req.method(), req.uri().path());
		return crate::web::bad_origin();
	}
	let mut app = ClientApp::parse(req.headers().get(protocol::CLIENT_HEADER).and_then(|v| v.to_str().ok()));
	if by_cookie && app.kind != "web" {
		app = ClientApp { kind: "web".into(), version: None };
	}
	let from = req.extensions().get::<ConnectInfo<SocketAddr>>().map(|c| c.0.ip());
	hub.saw(&who, &app, from);
	// A page that reads its `ui` is in use: its cookie lasts another `cookie_days` from now.
	let renew = by_cookie && req.method() == axum::http::Method::GET && req.uri().path() == "/api/v1/ui";
	req.extensions_mut().insert(who);
	req.extensions_mut().insert(app);
	req.extensions_mut().insert(TokenHash(hash));
	let mut res = next.run(req).await;
	if renew && res.status().is_success() {
		res.headers_mut().append(header::SET_COOKIE, crate::web::set_cookie(&crate::web::cookie_name(&hub.id), &token, hub.config().web.cookie_days));
	}
	res
}

/// Lets a client check that an address is an Elamon service, which one, and which versions it
/// speaks, before pairing. What the computer can do (control among it) only paired clients learn,
/// in `ui`.
async fn hello(State(hub): State<Arc<Hub>>) -> Response {
	Json(hello_body(&hub.id, &hub.name, &hub.fingerprint())).into_response()
}

/// `hello`: which service this is and what it speaks; and the certificate's fingerprint, which
/// anyone connecting sees anyway, for a browser's person to compare.
pub(crate) fn hello_body(id: &str, name: &str, fingerprint: &str) -> serde_json::Value {
	let mut body = json!({
		"api": protocol::API_VERSION,
		"app": "elamon",
		"id": id,
		"min_app": protocol::MIN_APP,
		"name": name,
		"version": env!("CARGO_PKG_VERSION"),
		"widgets": protocol::WIDGETS_VERSION,
	});
	if !fingerprint.is_empty() {
		body["fingerprint"] = json!(fingerprint);
	}
	body
}

/// `ui`'s `service.features`: what the computer offers, `control` when the settings turn it on,
/// sorted.
pub(crate) fn features_of(features: &[&'static str], control: bool) -> Vec<&'static str> {
	let mut f = features.to_vec();
	if control {
		f.push("control");
	}
	f.sort_unstable();
	f.dedup();
	f
}

pub(crate) fn paired_body(token: &str, client_id: &str, id: &str, name: &str, role: Role, profile: &str, endpoints: &[String]) -> serde_json::Value {
	json!({ "client_id": client_id, "endpoints": endpoints, "id": id, "name": name, "profile": profile, "role": role, "token": token })
}

/// The profile a client with `profile` in clients.json gets: its own, or `default_profile`.
fn profile_of(hub: &Hub, profile: Option<&str>) -> String {
	let config = hub.config();
	config.profile(profile.unwrap_or(&config.default_profile)).id
}

/// The profile a pairing answer names: the phone's own table, or, without one, the profile it gets.
fn answered_profile(hub: &Hub, client: &store::Client) -> String {
	client.own_profile.clone().unwrap_or_else(|| profile_of(hub, client.profile.as_deref()))
}

#[derive(Deserialize)]
pub(crate) struct PairRequest {
	pub(crate) code: String,
	#[serde(default)]
	pub(crate) device: String,
	/// The entry this phone had here before and its token, from a phone that pairs again: the
	/// proof that it is the same phone, whose own profile the new entry takes.
	#[serde(default)]
	pub(crate) previous: Option<Previous>,
}

/// A phone's entry among the paired ones, and the token that proves it is that phone.
#[derive(Deserialize, Debug, PartialEq)]
pub(crate) struct Previous {
	pub(crate) client_id: String,
	pub(crate) token: String,
}

/// How an attempt at the pending code was judged.
enum Judged {
	/// No code is pending, or a phone that gave it waits for an answer.
	Nothing,
	Wrong,
	/// The right code: the phone gets `role` and `profile`, at once or, with `ask`, once let in;
	/// `same`, when its `previous` proved it is the phone of that entry.
	Right { code: String, role: Role, profile: Option<String>, ask: Option<String>, same: bool },
	/// The pending code couldn't be saved with the phone's request in it.
	Unsaved,
}

/// The entry `previous` proves the phone is, among those paired in `dir`, as `elamond pair` names
/// it; none, said in the journal, for one that proves nothing.
fn proven(dir: &std::path::Path, previous: Option<&Previous>, name: &str, ip: IpAddr) -> Option<store::Client> {
	let p = previous?;
	let found = store::load_clients_in(dir).ok().and_then(|list| list.into_iter().find(|c| c.id == p.client_id && store::proves(c, &p.token)));
	if found.is_none() {
		eprintln!(
			"pairing: \"{name}\" from {ip} says it was paired as {}, which it doesn't prove (not paired, or not its token): nothing taken, nothing unpaired",
			store::sanitize_name(&p.client_id)
		);
	}
	found
}

/// Judges an attempt with `code` from `ip` by a phone named `name` (cleaned), counting a wrong one
/// and, for a code from `elamond pair` without `--yes`, putting the phone's request in it for the
/// person there to answer: with the entry it replaces, when its `previous` proves it is that phone,
/// or else a profile left by an unpaired phone of its name to offer it. Called with the pairing
/// lock held: one attempt is judged at a time.
fn judge(dir: &std::path::Path, place: &store::Place, code: &str, name: &str, previous: Option<&Previous>, ip: IpAddr) -> Judged {
	let Some(mut pending) = store::load_pairing(dir) else { return Judged::Nothing };
	// Spoken for: the phone that gave it is waiting to be let in.
	if pending.ask.is_some() {
		return Judged::Nothing;
	}
	match pending.attempt(code) {
		Attempt::Wrong => {
			if pending.attempts >= limit::PAIRING_ATTEMPTS {
				store::clear_pairing(dir);
				eprintln!("pairing: wrong code from {ip}; the code is used up");
			} else {
				let _ = store::save_pairing(dir, &pending);
				eprintln!("pairing: wrong code from {ip}");
			}
			Judged::Wrong
		}
		Attempt::Right => {
			let same = proven(dir, previous, name, ip);
			if !pending.confirm {
				return Judged::Right { code: pending.code, role: pending.role, profile: pending.profile, ask: None, same: same.is_some() };
			}
			// A profile left by a phone of its name, unless it is a phone paired here already, or
			// `elamond pair --profile` says which profile it gets.
			let offer = match (&same, &pending.profile) {
				(None, None) => store::load_clients_in(dir).ok().and_then(|list| crate::phones::unowned_named(place, name, &list)),
				_ => None,
			};
			let replaces = same.as_ref().map(|c| store::Replaces {
				id: c.id.clone(),
				name: c.name.clone(),
				profile: pending.profile.is_none().then(|| c.own_profile.clone().or_else(|| c.profile.clone())).flatten(),
			});
			let id = data_encoding::HEXLOWER.encode(&store::random_bytes::<8>());
			pending.ask = Some(store::Ask {
				id: id.clone(),
				name: name.to_string(),
				address: ip.to_string(),
				at: store::now(),
				allow: None,
				replaces,
				offer,
				take: None,
			});
			// Good while the phone waits for the answer, even past the code's own time: else the
			// page that made it stops showing the request it is to answer (G141).
			pending.expires = pending.expires.max(store::now() + timeout::PAIR_APPROVAL_SECS + 10);
			if let Err(e) = store::save_pairing(dir, &pending) {
				eprintln!("pairing: can't save the request of \"{name}\" from {ip}: {e}");
				return Judged::Unsaved;
			}
			eprintln!("pairing: \"{name}\" from {ip} gave the right code; asking at elamond pair whether to let it in");
			Judged::Right { code: pending.code, role: pending.role, profile: pending.profile, ask: Some(id), same: same.is_some() }
		}
	}
}

/// Withdraws the code a phone waits with when its request goes away unanswered (it hung up), so
/// it can't be let in afterwards with no one to tell.
struct Waiting {
	dir: PathBuf,
	code: String,
	ask: Option<String>,
}

impl Drop for Waiting {
	fn drop(&mut self) {
		if let Some(id) = self.ask.take()
			&& store::read_pairing(&self.dir).is_some_and(|p| p.code == self.code && p.ask.is_some_and(|a| a.id == id))
		{
			store::clear_pairing_code(&self.dir, &self.code);
			eprintln!("pairing: the phone that gave the right code hung up before it was let in; the code no longer works");
		}
	}
}

/// Waits for the person at `elamond pair` to answer the phone `ask` waiting with `code`: whether
/// to let it in, with the table offered it when the person gave it, or why not.
async fn answer(dir: &std::path::Path, code: &str, ask: &str) -> Result<Option<String>, &'static str> {
	let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout::PAIR_APPROVAL_SECS);
	loop {
		tokio::time::sleep(cadence::PAIR_POLL).await;
		let Some(p) = store::read_pairing(dir).filter(|p| p.code == code) else {
			return Err("elamond pair withdrew the code");
		};
		let offered = p.ask.as_ref().filter(|a| a.take == Some(true)).and_then(|a| a.offer.clone());
		// A code made from the admin panel is answered there, whether `elamond pair` runs or not.
		let answered_here = p.from_page;
		match p.ask.filter(|a| a.id == ask).map(|a| a.allow) {
			None => return Err("elamond pair withdrew the code"),
			Some(Some(true)) => return Ok(offered),
			Some(Some(false)) => return Err("turned away at elamond pair"),
			Some(None) if !answered_here && !store::pairing_answered(dir) => return Err("elamond pair isn't running to answer"),
			Some(None) if tokio::time::Instant::now() >= deadline => return Err("no answer at elamond pair in time"),
			Some(None) => {}
		}
	}
}

/// `POST /api/v1/pair`. A client of kind `web` (a browser, by `Elamon-Client`) must ask from the
/// page itself, is named after its browser when it gives no name, proves no `previous`, and gets its
/// token as a cookie its script can't read, never in the body.
async fn pair(
	State(hub): State<Arc<Hub>>,
	ConnectInfo(peer): ConnectInfo<SocketAddr>,
	headers: axum::http::HeaderMap,
	Json(mut req): Json<PairRequest>,
) -> Response {
	let ip = peer.ip().to_canonical();
	let web = ClientApp::parse(headers.get(protocol::CLIENT_HEADER).and_then(|v| v.to_str().ok())).kind == "web";
	if web && !crate::web::same_origin(&headers) {
		eprintln!("pairing: a browser at {ip} asked from another page than this service's; refused");
		return crate::web::bad_origin();
	}
	let code: String = req.code.chars().filter(char::is_ascii_digit).collect();
	if web {
		req.previous = None;
	}
	let name = if web && store::sanitize_name(&req.device) == store::sanitize_name("") {
		crate::web::browser_name(headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok()))
	} else {
		store::sanitize_name(&req.device)
	};
	// Without a pending code there's nothing to judge; the lock isn't taken for it, nor held
	// while anyone waits for an answer at `elamond pair`, so one attempt can't hold up the others.
	// A code that needs no answer is held until its phone is written and the code gone: else two
	// phones giving it at once would both be let in by it (G140).
	let mut lock = None;
	let judged = if store::load_pairing(&hub.dir).is_none() {
		Judged::Nothing
	} else {
		let guard = hub.pair_lock.clone().lock_owned().await;
		let judged = judge(&hub.dir, &hub.place, &code, &name, req.previous.as_ref(), ip);
		if matches!(judged, Judged::Right { ask: None, .. }) {
			lock = Some(guard);
		}
		judged
	};
	let (code, role, profile, ask, same) = match judged {
		Judged::Nothing => {
			tokio::time::sleep(timeout::NO_PAIRING_DELAY).await;
			return error(ErrorCode::NoPairing);
		}
		Judged::Wrong => {
			tokio::time::sleep(timeout::WRONG_CODE_DELAY).await;
			return error(ErrorCode::WrongCode);
		}
		Judged::Unsaved => return error(ErrorCode::Storage),
		Judged::Right { code, role, profile, ask, same } => (code, role, profile, ask, same),
	};
	let mut waiting = Waiting { dir: hub.dir.clone(), code: code.clone(), ask: ask.clone() };
	let mut offered = None;
	if let Some(ask) = &ask {
		match answer(&hub.dir, &code, ask).await {
			Ok(o) => offered = o,
			Err(why) => {
				waiting.ask = None;
				store::clear_pairing_code(&hub.dir, &code);
				eprintln!("pairing: \"{name}\" from {ip} not added: {why}; the code no longer works");
				return error(ErrorCode::PairDeclined);
			}
		}
	}
	waiting.ask = None;
	// The phone is added before the code is withdrawn: `elamond pair` takes a code gone with
	// no new phone for one used up by wrong attempts. Its table in phones.toml is made under the
	// same lock, and the entry it replaces goes in the same write.
	// The code goes in the same task, so it goes even if this request is gone by then (G140); the
	// lock goes with them, held until the code is gone however this request ends (G190).
	let (dir, place, device, spent) = (hub.dir.clone(), hub.place.clone(), name.clone(), code.clone());
	let previous = req.previous.filter(|_| same).map(|p| (p.client_id, p.token));
	let added = tokio::task::spawn_blocking(move || {
		let mut notes = Vec::new();
		let added = store::pair_client(&dir, &device, role, web, previous.as_ref().map(|(i, t)| (i.as_str(), t.as_str())), |remaining, replaced, id| {
			let (given, n) = crate::phones::give(&place, remaining, replaced, offered.as_deref(), profile.as_deref(), &device, id, store::now());
			notes = n;
			given
		});
		store::clear_pairing_code(&dir, &spent);
		drop(lock);
		added.map(|a| (a, notes))
	})
	.await
	.unwrap_or_else(|e| Err(store::NotAdded::Io(std::io::Error::other(e))));
	match added {
		Ok((store::Added { client, token, replaced }, notes)) => {
			hub.reload_off_thread().await;
			let profile = answered_profile(&hub, &client);
			eprintln!("pairing: added \"{}\" ({}) as {} with the profile {profile} from {ip}", client.name, client.id, client.role.as_str());
			if let Some(old) = replaced {
				eprintln!("pairing: \"{}\" ({}) is that phone paired before, as its key proved, and is unpaired", old.name, old.id);
			} else if same {
				eprintln!("pairing: the entry \"{name}\" said it was is no longer paired with its token: nothing taken, nothing unpaired");
			}
			for n in notes {
				eprintln!("pairing: \"{}\" ({}): {n}", client.name, client.id);
			}
			let mut body = paired_body(&token, &client.id, &hub.id, &hub.name, client.role, &profile, &hub.endpoints());
			if !web {
				return Json(body).into_response();
			}
			// A browser's token is its cookie: its page's script never sees it.
			if let Some(o) = body.as_object_mut() {
				o.remove("token");
			}
			let mut res = Json(body).into_response();
			res.headers_mut().append(header::SET_COOKIE, crate::web::set_cookie(&crate::web::cookie_name(&hub.id), &token, hub.config().web.cookie_days));
			res
		}
		Err(e) => {
			eprintln!("pairing: \"{name}\" from {ip} not added: {e}");
			error(if matches!(e, store::NotAdded::Full) { ErrorCode::TooManyPhones } else { ErrorCode::Storage })
		}
	}
}

/// `POST /api/v1/unpair`: a phone that forgets this computer unpairs itself, its entry alone (never
/// those added with its key), whatever its role and with control off too. Its own table in
/// phones.toml stays, noted, for `elamond pair` to offer it by name when it pairs again.
async fn unpair(State(hub): State<Arc<Hub>>, Extension(who): Extension<Caller>) -> Response {
	let web = who.web;
	let mut res = unpair_self(&hub, &who).await;
	if web && (res.status().is_success() || res.status() == axum::http::StatusCode::UNAUTHORIZED) {
		res.headers_mut().append(header::SET_COOKIE, crate::web::clear_cookie(&crate::web::cookie_name(&hub.id)));
	}
	res
}

async fn unpair_self(hub: &Arc<Hub>, who: &Caller) -> Response {
	hub.act_as(who, None, false, "unpaired itself".into(), async {
		let (dir, place, id) = (hub.dir.clone(), hub.place.clone(), who.id.clone());
		let done = tokio::task::spawn_blocking(move || {
			let mut said = None;
			let gone = store::unpair_client(&dir, &id, |gone, left| said = crate::phones::release(&place, gone, left, store::now(), true));
			gone.map(|g| g.map(|_| said))
		})
		.await
		.unwrap_or_else(|e| Err(std::io::Error::other(e)));
		match done {
			Ok(Some(said)) => {
				eprintln!("pairing: \"{}\" ({}) unpaired itself", who.name, who.id);
				if let Some(n) = said {
					eprintln!("pairing: \"{}\" ({}): {n}", who.name, who.id);
				}
				hub.reload_off_thread().await;
				Ok(Json(json!({ "ok": true })).into_response().into())
			}
			// Unpaired meanwhile, by `elamond revoke`: its token is no one's now.
			Ok(None) => Err(ErrorCode::Unauthorized.into()),
			Err(e) => {
				eprintln!("pairing: \"{}\" ({}) asked to be unpaired, but {e}", who.name, who.id);
				Err(ErrorCode::Storage.into())
			}
		}
	})
	.await
}

/// The widget types a client draws, from `widgets=value,gauge,…`: those the service knows, the
/// rest left out, so what it keeps for a client is one of few sets whatever the client sends.
pub fn draws_from(widgets: &str) -> BTreeSet<String> {
	widgets
		.split(',')
		.map(str::trim)
		.filter_map(|w| crate::settings::WIDGET_TYPES.iter().find(|t| **t == w))
		.map(|t| t.to_string())
		.collect()
}

#[derive(Deserialize, Default)]
struct UiQuery {
	widgets: Option<String>,
}

/// What the client shows: its profile, its tabs, the dashboards and the actions, as far as its role
/// goes, with the widget types it draws. Its streams describe with the same types from then on.
async fn ui_doc(State(hub): State<Arc<Hub>>, Extension(who): Extension<Caller>, Extension(app): Extension<ClientApp>, Query(q): Query<UiQuery>) -> Response {
	let draws = q.widgets.as_deref().map(draws_from);
	hub.remember_draws(&who.id, &app.kind, draws.clone());
	let frame = hub.frame.borrow().clone();
	let ui = hub.ui(&hub.ui_key(&who, &app.kind, draws), &frame);
	json_response(ui.json())
}

/// The dashboard a client asked for in `ui`, or the first tab (the header, without tabs).
pub(crate) fn dashboard_in<'a>(ui: &'a Ui, asked: Option<&str>) -> Option<&'a ui::Dashboard> {
	match asked {
		Some(id) => ui.dashboard(id),
		None => ui.tabs.first().or(ui.header.as_ref()).and_then(|id| ui.dashboard(id)),
	}
}

/// What a dashboard on screen needs read: its own sources and the header's.
pub(crate) fn needs_of(ui: &Ui, dashboard: &ui::Dashboard) -> Sources {
	let header = ui.header.as_deref().and_then(|h| ui.dashboard(h)).map(ui::Dashboard::needs).unwrap_or_default();
	dashboard.needs().union(header)
}

/// The heads of the addresses a dashboard on screen names, and the header: the `command`, `http`
/// and `file` sources it needs read.
pub(crate) fn heads_of(ui: &Ui, dashboard: &ui::Dashboard) -> BTreeSet<String> {
	let header = ui.header.as_deref().and_then(|h| ui.dashboard(h));
	dashboard.heads.iter().chain(header.into_iter().flat_map(|h| &h.heads)).cloned().collect()
}

/// A `data` line's object for `dashboard` of `ui`, as `who` sees the reading `frame`, with its
/// history when `history`.
pub(crate) fn data_of(hub: &Hub, ui: &Ui, dashboard: &ui::Dashboard, who: &Caller, frame: &Frame, sorts: &HashMap<String, String>, history: bool) -> ui::Obj {
	let header = ui.header.as_deref().and_then(|h| ui.dashboard(h));
	let history = history.then(|| {
		let ring = hub.history.lock().unwrap_or_else(|p| p.into_inner());
		let mut h = crate::history::json(dashboard, &ring, &frame.values, ui.units, frame.values.t);
		if let Some(header) = header.filter(|h| h.id != dashboard.id) {
			h.extend(crate::history::json(header, &ring, &frame.values, ui.units, frame.values.t));
		}
		h
	});
	let states = crate::states::States { view: crate::values::View::new(&frame.values, who.role, ui.units), control: hub.control_on(), sorts, read: frame.read };
	crate::states::data(frame.values.t, dashboard, header, &states, history)
}

#[derive(Deserialize, Default)]
struct SnapshotQuery {
	dashboard: Option<String>,
	widgets: Option<String>,
	/// `0` leaves `history` out.
	history: Option<u8>,
}

/// One `data` object for a dashboard, with its history, once a reading has what it needs: a few
/// ticks at most.
async fn snapshot(
	State(hub): State<Arc<Hub>>,
	Extension(who): Extension<Caller>,
	Extension(app): Extension<ClientApp>,
	Query(q): Query<SnapshotQuery>,
) -> Response {
	let draws = match &q.widgets {
		Some(w) => Some(draws_from(w)),
		None => hub.draws_of(&who.id, &app.kind),
	};
	let key = hub.ui_key(&who, &app.kind, draws);
	let mut rx = hub.frame.clone();
	let mut frame = rx.borrow_and_update().clone();
	let ui = hub.ui(&key, &frame);
	let Some((need, heads)) = dashboard_in(&ui, q.dashboard.as_deref()).map(|d| (needs_of(&ui, d), heads_of(&ui, d))) else {
		return error(ErrorCode::NoSuchDashboard);
	};
	let _want = hub.want(need, heads.clone());
	let deadline = tokio::time::Instant::now() + hub.interval * (cadence::FIRST_FRAME_TICKS + 1);
	// The dashboard's own sources due a read are read once the collector, at its next tick, sees them
	// wanted: their values come in a reading after each has been read since this request.
	let reads = hub.feeds.due(&heads);
	let mut read_by: Option<u64> = None;
	loop {
		if read_by.is_none() && hub.feeds.reads(&heads).iter().all(|(id, n)| reads.get(id).is_none_or(|b| n > b)) {
			read_by = Some(frame.seq);
		}
		let read = reads.is_empty() || read_by.is_some_and(|seq| frame.seq > seq);
		if frame.read.covers(need) && read {
			break;
		}
		match tokio::time::timeout_at(deadline, rx.changed()).await {
			Ok(Ok(())) => frame = rx.borrow_and_update().clone(),
			_ => break,
		}
	}
	let ui = hub.ui(&key, &frame);
	let Some(dashboard) = dashboard_in(&ui, q.dashboard.as_deref()) else {
		return error(ErrorCode::NoSuchDashboard);
	};
	let mut data = data_of(&hub, &ui, dashboard, &who, &frame, &HashMap::new(), q.history != Some(0));
	data.remove("type");
	json_response(serde_json::to_string(&data).unwrap_or_default())
}

pub(crate) fn json_response(body: String) -> Response {
	([(header::CONTENT_TYPE, "application/json")], body).into_response()
}

/// Keepalive on the listening socket, which Linux hands down to every connection it accepts:
/// a phone that dropped off the network without closing stops counting as watching within
/// about a minute, instead of the kernel's two hours or more.
pub fn keep_alive(listener: &std::net::TcpListener) -> std::io::Result<()> {
	use std::os::fd::AsRawFd;
	let fd = listener.as_raw_fd();
	let set = |level: libc::c_int, name: libc::c_int, value: libc::c_int| {
		// SAFETY: setsockopt(2) on a socket we own, reading one int from the stack.
		let rc = unsafe {
			libc::setsockopt(fd, level, name, (&value as *const libc::c_int).cast(), size_of::<libc::c_int>() as libc::socklen_t)
		};
		if rc == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
	};
	let secs = |d: Duration| d.as_secs() as libc::c_int;
	set(libc::SOL_SOCKET, libc::SO_KEEPALIVE, 1)?;
	set(libc::IPPROTO_TCP, libc::TCP_KEEPIDLE, secs(timeout::KEEPALIVE_IDLE))?;
	set(libc::IPPROTO_TCP, libc::TCP_KEEPINTVL, secs(timeout::KEEPALIVE_INTERVAL))?;
	set(libc::IPPROTO_TCP, libc::TCP_KEEPCNT, timeout::KEEPALIVE_PROBES as libc::c_int)?;
	set(libc::IPPROTO_TCP, libc::TCP_USER_TIMEOUT, timeout::UNACKED.as_millis() as libc::c_int)
}


#[cfg(test)]
pub(crate) mod tests {
	use super::*;

	#[test]
	fn bearer_tokens() {
		assert_eq!(bearer("Bearer abc"), Some("abc"));
		assert_eq!(bearer("bearer abc "), Some("abc"));
		assert_eq!(bearer("BEARER  abc"), Some("abc"));
		assert_eq!(bearer("Basic abc"), None);
		assert_eq!(bearer("Bearer "), None);
		assert_eq!(bearer("Bearerabc"), None);
	}

	#[test]
	fn clients_say_what_they_are() {
		let app = |h: Option<&str>| ClientApp::parse(h);
		assert_eq!(app(Some("android/0.6.0")), ClientApp { kind: "android".into(), version: Some("0.6.0".into()) });
		assert_eq!(app(Some(" Web/0.8.0-rc.1 ")).label().as_deref(), Some("web/0.8.0-rc.1"));
		// Without it, with what isn't one, or of a kind the service doesn't know, an Android app of
		// no known version.
		for h in [None, Some(""), Some("andr oid/1"), Some("\u{1b}[31m/1"), Some(&"x".repeat(40)), Some("ios/1.0"), Some("k17/0.6.0")] {
			assert_eq!(app(h), ClientApp { kind: "android".into(), version: None }, "{h:?}");
		}
		assert_eq!(app(Some("android/1.0 \u{7}")).version, None);
		assert_eq!(app(Some("android")).label(), None);
	}

	#[test]
	fn accepted_connections_inherit_keepalive() {
		let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
		keep_alive(&listener).unwrap();
		let _client = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
		let (conn, _) = listener.accept().unwrap();
		let get = |level: libc::c_int, name: libc::c_int| {
			use std::os::fd::AsRawFd;
			let mut value: libc::c_int = 0;
			let mut len = size_of::<libc::c_int>() as libc::socklen_t;
			// SAFETY: getsockopt(2) into an int on the stack, with its size.
			let rc = unsafe { libc::getsockopt(conn.as_raw_fd(), level, name, (&mut value as *mut libc::c_int).cast(), &mut len) };
			assert_eq!(rc, 0);
			value
		};
		assert_eq!(get(libc::SOL_SOCKET, libc::SO_KEEPALIVE), 1);
		assert_eq!(get(libc::IPPROTO_TCP, libc::TCP_KEEPIDLE), 30);
		assert_eq!(get(libc::IPPROTO_TCP, libc::TCP_KEEPINTVL), 10);
		assert_eq!(get(libc::IPPROTO_TCP, libc::TCP_KEEPCNT), 3);
		assert_eq!(get(libc::IPPROTO_TCP, libc::TCP_USER_TIMEOUT), 60_000);
	}

	// ---- through the router as a phone meets it ----------------------------------------------

	use crate::store::Client;
	use axum::body::Body;
	use axum::http::{Method, StatusCode};
	use futures_util::StreamExt;
	use tower::ServiceExt;

	/// The phones every test hub has: one for each role, its token "t-<role>", and one paired
	/// before roles, whose entry in clients.json has none ("t-old").
	const PHONES: [&str; 6] = ["glance", "monitor", "operate", "admin", "owner", "old"];

	/// What the test hubs' settings add to the built-in ones: a link with a unit, an action with a
	/// parameter, a profile.
	pub(crate) const SETTINGS: &str = r#"
mdns = false
[links.web]
name = "Web"
url = "http://{host}:8080"
unit = "elamon-test-web.service"
[actions.echo]
name = "Echo"
command = ["echo", "{word}"]
params.word = { choices = ["hi", "there"], default = "hi" }
confirm = false
[profiles.owner]
name = "Owner"
theme = "dark"
dashboards = ["overview", "control"]
"#;

	pub(crate) fn scratch() -> PathBuf {
		let dir = std::env::temp_dir().join(format!("elamond-hub-{}", data_encoding::HEXLOWER.encode(&store::random_bytes::<6>())));
		std::fs::create_dir_all(&dir).unwrap();
		dir
	}

	pub(crate) fn client(name: &str, role: Role) -> Client {
		Client { id: format!("id-{name}"), name: name.into(), token_hash: store::sha256_hex(format!("t-{name}").as_bytes()), created: 1, role, ..Default::default() }
	}

	pub(crate) fn settings(control: bool) -> store::Config {
		let text = format!("control = {control}\n{SETTINGS}");
		crate::settings::read_over_defaults(&[crate::settings::Source::new("test.toml", text)]).unwrap()
	}

	/// A reading of the fixtures for `config`, with everything read for it.
	pub(crate) fn frame(config: &store::Config, seq: u64) -> Frame {
		let values = crate::fixtures::values(config);
		let caps = Caps::all(&values.power_profiles);
		let all = Sources::ALL;
		Frame { seq, shape: shape_of(&values, &caps), values: Arc::new(values), caps: Arc::new(caps), read: all, features: Arc::new(vec!["processes"]) }
	}

	/// A hub with its state in a directory of its own, the phones above paired.
	/// A test's data directory gone, though the app a phone said it is may still be being written
	/// down in the background (clients.json, under its lock): that write is waited out, not raced.
	pub(crate) fn remove_test_dir(dir: &std::path::Path) {
		for _ in 0..50 {
			let _lock = store::lock_clients(dir);
			match std::fs::remove_dir_all(dir) {
				Ok(()) => return,
				Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
				Err(_) => std::thread::sleep(std::time::Duration::from_millis(20)),
			}
		}
		panic!("{} stays", dir.display());
	}

	pub(crate) fn hub(control: bool) -> (Arc<Hub>, watch::Sender<Arc<Frame>>) {
		hub_with(control, |_| {})
	}

	/// `hub`, changed by `change` before it serves.
	pub(crate) fn hub_with(control: bool, change: impl FnOnce(&mut Hub)) -> (Arc<Hub>, watch::Sender<Arc<Frame>>) {
		let dir = scratch();
		let mut clients: Vec<serde_json::Value> =
			Role::ALL.iter().map(|r| serde_json::to_value(client(r.as_str(), *r)).unwrap()).collect();
		let mut old = serde_json::to_value(client("old", Role::Admin)).unwrap();
		old.as_object_mut().unwrap().remove("role");
		clients.push(old);
		std::fs::write(dir.join("clients.json"), serde_json::to_vec(&clients).unwrap()).unwrap();
		let config = settings(control);
		let (tx, rx) = watch::channel(Arc::new(frame(&config, 1)));
		// The settings in a folder of their own as well, as pairing writes phones.toml beside them.
		let place = store::Place { dir: dir.join("config"), named: None };
		std::fs::create_dir_all(&place.dir).unwrap();
		std::fs::create_dir_all(place.dropins()).unwrap();
		std::fs::write(place.main(), crate::settings::DEFAULTS).unwrap();
		std::fs::write(place.dropins().join("base.toml"), format!("control = {control}\n{SETTINGS}")).unwrap();
		let mut hub = Hub::new("id".into(), "test".into(), rx, Ring::new(10), Duration::from_millis(250), Arc::new(config), dir, place);
		change(&mut hub);
		(Arc::new(hub), tx)
	}

	pub(crate) fn request_as(method: &str, path: &str, token: &str, body: &str) -> Request {
		request_from(method, path, token, "android/0.6.0", body)
	}

	/// `request_as` from a client that says it is `app`.
	pub(crate) fn request_from(method: &str, path: &str, token: &str, app: &str, body: &str) -> Request {
		request_at(method, path, token, app, SocketAddr::from(([192, 0, 2, 1], 50000)), body)
	}

	/// `request_from` the address `peer`.
	pub(crate) fn request_at(method: &str, path: &str, token: &str, app: &str, peer: SocketAddr, body: &str) -> Request {
		axum::http::Request::builder()
			.method(Method::from_bytes(method.as_bytes()).unwrap())
			.uri(path)
			.header(header::AUTHORIZATION, format!("Bearer {token}"))
			.header(header::CONTENT_TYPE, "application/json")
			.header(protocol::CLIENT_HEADER, app)
			.extension(ConnectInfo(peer))
			.body(Body::from(body.to_string()))
			.unwrap()
	}

	pub(crate) async fn call(hub: &Arc<Hub>, method: &str, path: &str, phone: &str, body: &str) -> (StatusCode, serde_json::Value) {
		call_as(hub, method, path, &format!("t-{phone}"), body).await
	}

	/// `call` with a token of its own rather than one of the test phones'.
	pub(crate) async fn call_as(hub: &Arc<Hub>, method: &str, path: &str, token: &str, body: &str) -> (StatusCode, serde_json::Value) {
		let resp = router(hub.clone()).oneshot(request_as(method, path, token, body)).await.unwrap();
		let status = resp.status();
		if path.starts_with("/api/v1/stream") && method == "GET" {
			return (status, serde_json::Value::Null);
		}
		let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap();
		(status, serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null))
	}

	/// Every route behind a token, the least role it needs and whether it needs control, with a
	/// body that reads but changes nothing on the computer: a parameter the action hasn't, a value
	/// out of its range, an unknown player, PID 0. Every route of `router` behind a token is here
	/// but the admin API's, which `admin::tests` goes through.
	const ROUTES: &[(&str, &str, &str, Option<Role>, bool)] = &[
		("GET", "/api/v1/ui", "", None, false),
		("GET", "/api/v1/ui?widgets=value,text", "", None, false),
		("GET", "/api/v1/snapshot", "", None, false),
		("GET", "/api/v1/history?widget=overview/network&range=24h", "", None, false),
		("GET", "/api/v1/log?widget=journal/system&level=nothing", "", None, false),
		("GET", "/api/v1/stream", "", None, false),
		("POST", "/api/v1/stream/nothing", "{}", None, false),
		("GET", "/api/v1/media/art?player=nothing", "", Some(Role::Monitor), false),
		("POST", "/api/v1/actions/power.reboot", r#"{"params":{"nothing":1}}"#, Some(Role::Admin), true),
		("POST", "/api/v1/actions/power.poweroff", r#"{"params":{"nothing":1}}"#, Some(Role::Admin), true),
		("POST", "/api/v1/actions/process.signal", r#"{"params":{"pid":0,"signal":"term"}}"#, Some(Role::Admin), true),
		("POST", "/api/v1/actions/profile.set", r#"{"params":{"profile":"nothing"}}"#, Some(Role::Operate), true),
		("POST", "/api/v1/actions/unit.restart", r#"{"params":{"link":"nothing"}}"#, Some(Role::Operate), true),
		("POST", "/api/v1/actions/media.play_pause", r#"{"params":{"player":"nothing"}}"#, Some(Role::Operate), true),
		("POST", "/api/v1/actions/volume.set", r#"{"params":{"level":500}}"#, Some(Role::Operate), true),
		("POST", "/api/v1/actions/echo", r#"{"params":{"word":"nothing"}}"#, Some(Role::Operate), true),
		("POST", "/api/v1/actions/nothing", "", None, false),
		// Last: each phone unpairs itself once it has been through the rest.
		("POST", "/api/v1/unpair", "", None, false),
	];

	fn role_of(phone: &str) -> Role {
		Role::parse(phone).unwrap_or(Role::Admin)
	}

	#[tokio::test]
	async fn every_route_for_every_role() {
		for control in [true, false] {
			let (hub, _tx) = hub(control);
			for phone in PHONES {
				for (method, path, body, need, needs_control) in ROUTES {
					let (status, v) = call(&hub, method, path, phone, body).await;
					let error = v.get("error").and_then(|e| e.as_str()).unwrap_or("");
					assert!(!matches!(status.as_u16(), 401 | 405 | 415 | 422) && error != "not_found", "{method} {path} as {phone}: {status} {v}");
					let got = match error {
						"not_allowed" | "control_disabled" => error,
						_ => "let through",
					};
					let expected = match need {
						Some(r) if role_of(phone) < *r => "not_allowed",
						Some(_) if *needs_control && !control => "control_disabled",
						_ => "let through",
					};
					assert_eq!(got, expected, "{method} {path} as {phone} with control {control}: {status} {v}");
					if got != "let through" {
						assert_eq!(status, StatusCode::FORBIDDEN);
					}
				}
			}
			// Every acting request is in the log, refused or not, newest first.
			let log = hub.activity.newest(usize::MAX);
			let acting = ROUTES.iter().filter(|(m, p, ..)| *m == "POST" && !p.starts_with("/api/v1/stream")).count();
			assert_eq!(log.len(), acting * PHONES.len());
			let reboot = |phone: &str| log.iter().find(|e| e.phone == phone && e.what == "power reboot").unwrap().clone();
			assert_eq!((reboot("glance").result.as_str(), reboot("glance").client_id.as_str()), ("not_allowed", "id-glance"));
			if control {
				assert_eq!((reboot("old").result.as_str(), reboot("old").message.as_deref()), ("bad_param", Some("nothing")));
				let echo = log.iter().find(|e| e.phone == "admin" && e.what.starts_with("action Echo")).unwrap();
				assert_eq!((echo.what.as_str(), echo.result.as_str()), ("action Echo nothing", "bad_param"));
				let signal = log.iter().find(|e| e.phone == "admin" && e.what.starts_with("signal")).unwrap();
				assert_eq!((signal.what.as_str(), signal.result.as_str()), ("signal term 0", "not_permitted"));
				let unknown = log.iter().find(|e| e.phone == "admin" && e.what == "action nothing").unwrap();
				assert_eq!(unknown.result, "no_such_action");
				let unit = log.iter().find(|e| e.phone == "admin" && e.what.starts_with("unit")).unwrap();
				assert_eq!(unit.what, "unit restart nothing");
			} else {
				assert_eq!(reboot("admin").result, "control_disabled");
			}
			assert!(log.windows(2).all(|w| w[0].t >= w[1].t));
			remove_test_dir(&hub.dir);
		}
	}

	#[tokio::test]
	async fn the_ui_follows_the_role_the_profile_and_what_the_client_draws() {
		let (hub, _tx) = hub(true);
		let (status, v) = call(&hub, "GET", "/api/v1/ui", "admin", "").await;
		assert_eq!(status, StatusCode::OK);
		assert_eq!((v["role"].as_str(), v["profile"]["id"].as_str(), v["control"]["enabled"].as_bool()), (Some("admin"), Some("default"), Some(true)));
		assert_eq!(v["service"]["interval_ms"], 250);
		assert!(v["version"].as_str().is_some_and(|s| s.len() == 16));
		assert!(v["actions"].as_array().unwrap().iter().any(|a| a["id"] == "echo"));
		// The same, asked again with nothing changed.
		assert_eq!(call(&hub, "GET", "/api/v1/ui", "admin", "").await.1["version"], v["version"]);
		// A glance phone sees no processes, no actions.
		let (_, g) = call(&hub, "GET", "/api/v1/ui", "glance", "").await;
		assert_eq!(g["role"], "glance");
		assert!(g["actions"].as_array().unwrap().is_empty() && !g["tabs"].as_array().unwrap().iter().any(|t| t == "processes"), "{g}");
		assert_ne!(g["version"], v["version"]);
		// Its profile in clients.json; one the settings don't have is the default.
		let set_profile = |p: Option<&str>| {
			// Locked, as the commands change it: the service notes which app each phone is meanwhile.
			let _lock = store::lock_clients(&hub.dir).unwrap();
			let mut list = store::load_clients_in(&hub.dir).unwrap();
			list.iter_mut().find(|c| c.name == "admin").unwrap().profile = p.map(str::to_string);
			store::save_clients_in(&hub.dir, &list).unwrap();
		};
		set_profile(Some("owner"));
		let (_, o) = call(&hub, "GET", "/api/v1/ui", "admin", "").await;
		assert_eq!((o["profile"]["id"].as_str(), o["profile"]["theme"].as_str()), (Some("owner"), Some("dark")));
		assert_eq!(o["tabs"], serde_json::json!(["overview", "control"]));
		set_profile(Some("gone"));
		assert_eq!(call(&hub, "GET", "/api/v1/ui", "admin", "").await.1["profile"]["id"], "default");
		// A client that draws few types gets what it draws.
		let (_, few) = call(&hub, "GET", "/api/v1/ui?widgets=value,text", "admin", "").await;
		let types: BTreeSet<String> = few["dashboards"]
			.as_array()
			.unwrap()
			.iter()
			.flat_map(|d| d["widgets"].as_array().unwrap().iter().map(|w| w["type"].as_str().unwrap().to_string()))
			.collect();
		assert!(types.iter().all(|t| t == "value" || t == "text"), "{types:?}");
		// It said which app it is: clients.json keeps it, written once.
		let app = async || store::load_clients_in(&hub.dir).unwrap().into_iter().find(|c| c.name == "admin").unwrap().app;
		for _ in 0..100 {
			if app().await.is_some() {
				break;
			}
			tokio::time::sleep(Duration::from_millis(20)).await;
		}
		assert_eq!(app().await.as_deref(), Some("android/0.6.0"));
		let stamp = store::clients_stamp_in(&hub.dir);
		call(&hub, "GET", "/api/v1/ui", "admin", "").await;
		tokio::time::sleep(Duration::from_millis(100)).await;
		assert_eq!(store::clients_stamp_in(&hub.dir), stamp);
		remove_test_dir(&hub.dir);
	}

	#[tokio::test]
	async fn what_a_client_says_it_draws_and_is_keeps_to_a_few_documents() {
		let (hub, tx) = hub(true);
		// Types no service knows, by the thousand, and a kind of its own each time: the kind is
		// android, the types are the one it knows, and the service keeps one set for the phone.
		let junk: String = (0..3000).map(|i| format!("w{i}")).collect::<Vec<_>>().join(",");
		for i in 0..40 {
			let path = format!("/api/v1/ui?widgets=value,{junk}");
			let resp = router(hub.clone()).oneshot(request_from("GET", &path, "t-glance", &format!("k{i}/1.0"), "")).await.unwrap();
			assert_eq!(resp.status(), StatusCode::OK);
		}
		{
			let draws = hub.draws.lock().unwrap();
			let only = BTreeSet::from(["value".to_string()]);
			assert_eq!(draws.iter().collect::<Vec<_>>(), [(&("id-glance".to_string(), "android".to_string()), &Some(only))]);
		}
		let snapshot = format!("/api/v1/snapshot?history=0&widgets={junk}");
		assert_eq!(call(&hub, "GET", &snapshot, "glance", "").await.0, StatusCode::OK);
		let mut stream = Lines::open(&hub, &format!("/api/v1/stream?widgets={junk}"), "t-glance").await;
		stream.next().await.unwrap();
		drop(stream);
		// Every set of the types it knows, and readings meanwhile: no more documents kept than the
		// limit, and the ones asked for lately among them.
		for mask in 0..(limit::UIS_KEPT as u32 * 2) {
			let types: Vec<&str> = crate::settings::WIDGET_TYPES.iter().enumerate().filter(|(i, _)| mask & (1 << i) != 0).map(|(_, t)| *t).collect();
			assert_eq!(call(&hub, "GET", &format!("/api/v1/ui?widgets={}", types.join(",")), "glance", "").await.0, StatusCode::OK);
			if mask % 16 == 0 {
				tick(&hub, &tx);
			}
		}
		assert_eq!(hub.uis.lock().unwrap().len(), limit::UIS_KEPT);
		let last = Some(draws_from("value,gauge,meter,status,graph,list,bars"));
		assert!(hub.uis.lock().unwrap().keys().any(|k| k.draws == last));
		remove_test_dir(&hub.dir);
	}

	#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
	async fn a_client_that_keeps_saying_another_app_is_written_down_now_and_then() {
		let every = Duration::from_secs(3);
		let (hub, _tx) = hub_with(true, |h| h.app_note = every);
		let app = || store::load_clients_in(&hub.dir).unwrap().into_iter().find(|c| c.name == "glance").unwrap().app;
		let mut stamps = std::collections::HashSet::new();
		let t0 = Instant::now();
		for i in 0..30 {
			let said = if i % 2 == 0 { "android/1" } else { "android/2" };
			let resp = router(hub.clone()).oneshot(request_from("GET", "/api/v1/ui", "t-glance", said, "")).await.unwrap();
			assert_eq!(resp.status(), StatusCode::OK);
			tokio::time::sleep(Duration::from_millis(5)).await;
			stamps.insert(store::clients_stamp_in(&hub.dir));
		}
		// The first, written at once; the others wait for one write, of what it said last.
		assert!(t0.elapsed() < every, "a busy computer: {:?}", t0.elapsed());
		// Written at once, but aside: a slow disk may still be at it.
		for _ in 0..200 {
			if app().is_some() {
				break;
			}
			tokio::time::sleep(Duration::from_millis(5)).await;
		}
		assert_eq!(app().as_deref(), Some("android/1"));
		assert!(stamps.len() <= 2, "{} versions of clients.json", stamps.len());
		for _ in 0..250 {
			if app().as_deref() == Some("android/2") {
				break;
			}
			tokio::time::sleep(Duration::from_millis(20)).await;
		}
		assert_eq!(app().as_deref(), Some("android/2"));
		// Saying what the file has writes nothing.
		let stamp = store::clients_stamp_in(&hub.dir);
		for _ in 0..5 {
			let resp = router(hub.clone()).oneshot(request_from("GET", "/api/v1/ui", "t-glance", "android/2", "")).await.unwrap();
			assert_eq!(resp.status(), StatusCode::OK);
		}
		assert!(!hub.apps.lock().unwrap()["id-glance"].pending);
		tokio::time::sleep(Duration::from_millis(300)).await;
		assert_eq!(store::clients_stamp_in(&hub.dir), stamp);
		remove_test_dir(&hub.dir);
	}

	#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
	async fn where_a_phone_came_from_is_written_down_as_its_app_is() {
		let every = Duration::from_secs(2);
		let (hub, _tx) = hub_with(true, |h| h.app_note = every);
		let glance = || store::load_clients_in(&hub.dir).unwrap().into_iter().find(|c| c.name == "glance").unwrap();
		let from = |peer: &str| {
			let peer: SocketAddr = peer.parse().unwrap();
			router(hub.clone()).oneshot(request_at("GET", "/api/v1/ui", "t-glance", "android/0.6.1", peer, ""))
		};
		// The first, at once, with the app it said it is.
		assert_eq!(from("192.0.2.7:50000").await.unwrap().status(), StatusCode::OK);
		for _ in 0..100 {
			if glance().address.is_some() {
				break;
			}
			tokio::time::sleep(Duration::from_millis(20)).await;
		}
		assert_eq!((glance().address.as_deref(), glance().app.as_deref()), (Some("192.0.2.7"), Some("android/0.6.1")));
		// A phone that roams costs one write more, of where it came from last; an IPv4 address
		// reached over IPv6 is written as the IPv4 one it is.
		let t0 = Instant::now();
		let mut stamps = std::collections::HashSet::new();
		for peer in ["[2001:db8::7]:50000", "100.64.0.9:50000", "[::ffff:192.0.2.8]:50000"].iter().cycle().take(12) {
			assert_eq!(from(peer).await.unwrap().status(), StatusCode::OK);
			stamps.insert(store::clients_stamp_in(&hub.dir));
		}
		assert!(t0.elapsed() < every, "a busy computer: {:?}", t0.elapsed());
		assert_eq!(stamps.len(), 1, "written at once again");
		for _ in 0..250 {
			if glance().address.as_deref() == Some("192.0.2.8") {
				break;
			}
			tokio::time::sleep(Duration::from_millis(20)).await;
		}
		assert_eq!((glance().address.as_deref(), glance().app.as_deref()), (Some("192.0.2.8"), Some("android/0.6.1")));
		// From where the file says: nothing more is written.
		let stamp = store::clients_stamp_in(&hub.dir);
		for _ in 0..5 {
			assert_eq!(from("192.0.2.8:50001").await.unwrap().status(), StatusCode::OK);
		}
		assert!(!hub.apps.lock().unwrap()["id-glance"].pending);
		tokio::time::sleep(Duration::from_millis(300)).await;
		assert_eq!(store::clients_stamp_in(&hub.dir), stamp);
		remove_test_dir(&hub.dir);
	}

	#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
	async fn a_client_with_a_stream_open_is_seen_as_long_as_it_reads() {
		let (hub, tx) = hub_with(true, |h| h.app_note = Duration::from_secs(1));
		let glance = || store::load_clients_in(&hub.dir).unwrap().into_iter().find(|c| c.name == "glance").unwrap();
		let mut lines = Lines::open(&hub, "/api/v1/stream?interval=250", "t-glance").await;
		let _ticks = ticking(&hub, tx);
		let opened = store::now();
		let t0 = Instant::now();
		while glance().seen.is_none_or(|s| s < opened + 2) {
			assert!(t0.elapsed() < Duration::from_secs(8), "last seen {:?}, the stream opened at {opened}", glance().seen);
			lines.next_of("data").await.unwrap();
		}
		// Where it came from and what it is stay as its last request said.
		assert_eq!((glance().app.as_deref(), glance().address.as_deref()), (Some("android/0.6.0"), Some("192.0.2.1")));
		remove_test_dir(&hub.dir);
	}

	#[tokio::test]
	async fn phones_are_told_where_the_computer_is_as_that_changes() {
		let (hub, tx) = hub(true);
		let endpoints = async || call(&hub, "GET", "/api/v1/ui", "glance", "").await.1["service"]["endpoints"].clone();
		assert_eq!(endpoints().await, serde_json::json!([]));
		let mut lines = Lines::open(&hub, "/api/v1/stream", "t-glance").await;
		lines.next_of("open").await.unwrap();
		let _ticks = ticking(&hub, tx);
		// An address comes, and Tailscale with it: a `ui` line says where the computer is now.
		let reach = Reach { addrs: vec!["192.0.2.10".parse().unwrap(), "100.64.0.7".parse().unwrap()], tailscale: Some("desk.tail0000.ts.net".into()) };
		hub.set_reach(reach.clone());
		let line = lines.next_of("ui").await.unwrap();
		assert_eq!(line["endpoints"], serde_json::json!(["192.0.2.10", "100.64.0.7", "desk.tail0000.ts.net"]));
		let ui = call(&hub, "GET", "/api/v1/ui", "glance", "").await.1;
		assert_eq!((&ui["version"], &ui["service"]["endpoints"]), (&line["ui"], &line["endpoints"]));
		// The same again changes nothing.
		let generation = hub.endpoints_gen.load(Ordering::SeqCst);
		hub.set_reach(reach);
		assert_eq!(hub.endpoints_gen.load(Ordering::SeqCst), generation);
		// Names in the settings come after the addresses, with the settings' own `ui` line.
		let mut config = (*hub.config()).clone();
		config.names = vec!["desk.example.net".into()];
		hub.set_config(config.clone());
		let line = lines.next_of("ui").await.unwrap();
		assert_eq!(line["endpoints"], serde_json::json!(["192.0.2.10", "100.64.0.7", "desk.example.net", "desk.tail0000.ts.net"]));
		assert_eq!(endpoints().await, line["endpoints"]);
		// Settings reread with the same names leave them be.
		let generation = hub.endpoints_gen.load(Ordering::SeqCst);
		hub.set_config(config);
		assert_eq!(hub.endpoints_gen.load(Ordering::SeqCst), generation);
		// Gone from every network: names alone.
		hub.set_reach(Reach::default());
		assert_eq!(lines.next_of("ui").await.unwrap()["endpoints"], serde_json::json!(["desk.example.net"]));
		remove_test_dir(&hub.dir);
	}

	#[tokio::test]
	async fn control_off_disables_the_actions_and_says_why() {
		let (hub, _tx) = hub(true);
		let ui = async || call(&hub, "GET", "/api/v1/ui", "admin", "").await.1;
		assert_eq!(ui().await["control"], serde_json::json!({ "enabled": true, "off_reason": null }));
		let reboot = async || call(&hub, "POST", "/api/v1/actions/power.reboot", "admin", r#"{"params":{"nothing":1}}"#).await;
		assert_eq!(reboot().await.0, StatusCode::BAD_REQUEST);
		// Held off: still on in the settings, off for everyone.
		store::set_control_off(&hub.dir, true).unwrap();
		let (status, v) = reboot().await;
		assert_eq!((status, v["error"].as_str()), (StatusCode::FORBIDDEN, Some("control_disabled")));
		assert_eq!(ui().await["control"]["off_reason"], "held_off");
		store::set_control_off(&hub.dir, false).unwrap();
		assert_eq!(reboot().await.0, StatusCode::BAD_REQUEST);
		// Settings that stop parsing hold it off until they parse again; those read before stay.
		hub.settings_failed("elamond.d/half.toml: expected `=`".into());
		assert_eq!(ui().await["control"], serde_json::json!({ "enabled": false, "off_reason": "settings_unreadable" }));
		assert_eq!(reboot().await.1["error"], "control_disabled");
		assert!(hub.config().control);
		hub.set_config(settings(true));
		assert_eq!(ui().await["control"]["enabled"], true);
		hub.set_config(settings(false));
		assert_eq!(ui().await["control"]["off_reason"], "settings");
		remove_test_dir(&hub.dir);
	}

	#[test]
	fn settings_the_service_wrote_and_took_up_are_not_read_again() {
		// R12: the watcher looked at the files with a mark of its own, which a write of the admin
		// API (or a pairing) didn't move, and read them all again a few seconds later.
		let (hub, _tx) = hub(true);
		assert!(!hub.reread(false), "nothing changed since the start");
		let generation = hub.config_gen();
		std::fs::write(hub.place.dropins().join("more.toml"), "name = \"Elsewhere\"\n").unwrap();
		assert!(hub.reload_now() > generation);
		assert_eq!(hub.config().name, "Elsewhere");
		assert!(!hub.reread(false), "the watcher read again what the service had just read");
		// An edit by hand is read once.
		std::fs::write(hub.place.dropins().join("more.toml"), "name = \"Desk\"\n").unwrap();
		assert!(hub.reread(false) && !hub.reread(false));
		assert_eq!(hub.config().name, "Desk");
		// An edit that doesn't parse is no new settings: the watcher says nothing of a reread (G191).
		std::fs::write(hub.place.dropins().join("more.toml"), "name = \n").unwrap();
		assert!(!hub.reread(false));
		assert_eq!(hub.config().name, "Desk");
		remove_test_dir(&hub.dir);
	}

	#[tokio::test]
	async fn an_action_runs_once_at_a_time_and_to_its_end_when_its_request_goes_away() {
		let (hub, _tx) = hub(true);
		let mark = hub.dir.join("napped");
		let text = format!("control = true\n{SETTINGS}\n[actions.nap]\nname = \"Nap\"\ncommand = [\"sh\", \"-c\", \"sleep 1; touch '{}'\"]\nconfirm = false\n", mark.display());
		hub.set_config(crate::settings::read_over_defaults(&[crate::settings::Source::new("test.toml", text)]).unwrap());
		let nap = || call(&hub, "POST", "/api/v1/actions/nap", "operate", "");
		let running_already = |(status, v): (StatusCode, serde_json::Value)| {
			assert_eq!((status, v["error"].as_str(), v["message"].as_str()), (StatusCode::BAD_GATEWAY, Some("failed"), Some("the action is running already")));
		};
		// G158: a second run while the first runs is refused; the first goes on.
		let first = tokio::spawn({
			let hub = hub.clone();
			async move { call(&hub, "POST", "/api/v1/actions/nap", "operate", "").await }
		});
		tokio::time::sleep(Duration::from_millis(300)).await;
		running_already(nap().await);
		assert_eq!(first.await.unwrap().1["exit_code"], 0);
		assert!(mark.exists());
		std::fs::remove_file(&mark).unwrap();
		// G211: a request that goes away while the action runs doesn't take the action with it: it is
		// still running (and refuses a second run), ends as it would have, and the log says how.
		assert!(tokio::time::timeout(Duration::from_millis(300), nap()).await.is_err());
		assert!(!mark.exists());
		running_already(nap().await);
		let deadline = Instant::now() + Duration::from_secs(20);
		let ended = || hub.activity.newest(1).first().is_some_and(|e| e.what == "action Nap" && e.result == "ok");
		while !ended() && Instant::now() < deadline {
			tokio::time::sleep(Duration::from_millis(50)).await;
		}
		assert!(mark.exists(), "the action went with its request");
		let log = hub.activity.newest(1);
		assert_eq!((log[0].what.as_str(), log[0].result.as_str(), log[0].message.as_deref()), ("action Nap", "ok", Some("exit 0")));
		assert_eq!(nap().await.1["exit_code"], 0);
		remove_test_dir(&hub.dir);
	}

	#[tokio::test]
	async fn actions_run_with_their_parameters_checked() {
		let (hub, _tx) = hub(true);
		let (status, v) = call(&hub, "POST", "/api/v1/actions/echo", "operate", r#"{"params":{"word":"there"}}"#).await;
		assert_eq!(status, StatusCode::OK, "{v}");
		assert_eq!(v, serde_json::json!({ "ok": true, "exit_code": 0, "timed_out": false, "output": "there\n" }));
		// Its default, with no body at all.
		assert_eq!(call(&hub, "POST", "/api/v1/actions/echo", "operate", "").await.1["output"], "hi\n");
		// A value it doesn't take, a parameter it hasn't: 400 naming it.
		for (body, name) in [(r#"{"params":{"word":"rm -rf"}}"#, "word"), (r#"{"params":{"word":"hi","then":"x"}}"#, "then"), (r#"{"params":{"word":1}}"#, "word")] {
			let (status, v) = call(&hub, "POST", "/api/v1/actions/echo", "operate", body).await;
			assert_eq!((status, v["error"].as_str(), v["message"].as_str()), (StatusCode::BAD_REQUEST, Some("bad_param"), Some(name)), "{body}");
		}
		// What isn't JSON, or a body over 4 KiB, never reaches the action.
		assert_eq!(call(&hub, "POST", "/api/v1/actions/echo", "operate", "{").await.0, StatusCode::BAD_REQUEST);
		let big = format!(r#"{{"params":{{"word":"{}"}}}}"#, "x".repeat(limit::BODY_MAX));
		assert_eq!(call(&hub, "POST", "/api/v1/actions/echo", "operate", &big).await.0, StatusCode::PAYLOAD_TOO_LARGE);
		// A role that may see it but not run it, and one that doesn't run actions at all.
		assert_eq!(call(&hub, "POST", "/api/v1/actions/echo", "monitor", "").await.1["error"], "not_allowed");
		let log = hub.activity.newest(usize::MAX);
		let ok: Vec<(&str, Option<&str>)> = log.iter().filter(|e| e.result == "ok").map(|e| (e.what.as_str(), e.message.as_deref())).collect();
		assert_eq!(ok, [("action Echo hi", Some("exit 0")), ("action Echo there", Some("exit 0"))]);

		// A signal with a start time reaches only the process that started then.
		let mut child = std::process::Command::new("sleep").arg("30").spawn().unwrap();
		let pid = child.id();
		let start = process_start_of(pid, hub.boot_time);
		let body = |start: u64| format!(r#"{{"params":{{"pid":{pid},"signal":"kill","start":{start}}}}}"#);
		let (status, v) = call(&hub, "POST", "/api/v1/actions/process.signal", "admin", &body(start + 1)).await;
		assert_eq!((status, v["error"].as_str()), (StatusCode::CONFLICT, Some("process_changed")));
		assert!(child.try_wait().unwrap().is_none());
		// A start time no process has isn't one to leave unchecked.
		let before = format!(r#"{{"params":{{"pid":{pid},"signal":"kill","start":-1}}}}"#);
		let (status, v) = call(&hub, "POST", "/api/v1/actions/process.signal", "admin", &before).await;
		assert_eq!((status, v["error"].as_str(), v["message"].as_str()), (StatusCode::BAD_REQUEST, Some("bad_param"), Some("start")));
		assert!(child.try_wait().unwrap().is_none());
		let (status, v) = call(&hub, "POST", "/api/v1/actions/process.signal", "admin", &body(start)).await;
		assert_eq!((status, v), (StatusCode::OK, serde_json::json!({ "ok": true })));
		child.wait().unwrap();
		let e = &hub.activity.newest(1)[0];
		assert_eq!(e.what, format!("signal kill {pid} sleep"));
		// No signal for an operator.
		assert_eq!(call(&hub, "POST", "/api/v1/actions/process.signal", "operate", &body(start)).await.1["error"], "not_allowed");
		remove_test_dir(&hub.dir);
	}

	/// A monitor's action goes through the role, control and the typed name as any other, then
	/// to Hyprland (a stand-in), and into the activity log with what it was.
	#[tokio::test]
	async fn a_monitor_is_turned_off_as_the_role_control_and_its_name_allow() {
		let fake = crate::displays::tests::Fake::new(crate::settings::DisplaysDef { wait: 1, ..Default::default() });
		for control in [false, true] {
			let (hub, tx) = hub_with(control, |h| h.displays = fake.d.clone());
			let seen = fake.d.refresh();
			let config = hub.config();
			let values = crate::fixtures::values(&config);
			let caps = Caps { displays: crate::displays::specs(&seen, &config.displays), ..Caps::all(&values.power_profiles) };
			tx.send_replace(Arc::new(Frame { seq: 2, shape: shape_of(&values, &caps), values: Arc::new(values), caps: Arc::new(caps), read: Sources::ALL, features: Arc::new(vec!["processes", "display_control"]) }));
			let off = |text: &str| if text.is_empty() { r#"{"params":{"state":"off"}}"#.to_string() } else { format!(r#"{{"params":{{"state":"off"}},"confirm_text":"{text}"}}"#) };
			let act = |who: &'static str, body: String| {
				let hub = hub.clone();
				async move { call(&hub, "POST", "/api/v1/actions/display.output.DP-1", who, &body).await }
			};
			assert_eq!(act("monitor", off("DP-1")).await.1["error"], "not_allowed");
			if !control {
				assert_eq!(act("operate", off("DP-1")).await.1["error"], "control_disabled");
				assert!(fake.state("DP-1").contains("disabled=false"));
				continue;
			}
			let (status, v) = act("operate", off("")).await;
			assert_eq!((status, v), (StatusCode::FORBIDDEN, serde_json::json!({ "error": "confirm_required", "message": "DP-1" })));
			let (status, v) = act("operate", off("DP-1")).await;
			assert_eq!((status, v), (StatusCode::OK, serde_json::json!({ "ok": true, "output": "done" })));
			assert!(fake.state("DP-1").contains("disabled=true"));
			let (status, v) = call(&hub, "POST", "/api/v1/actions/display.output.HDMI-A-1", "admin", r#"{"params":{"state":"on"}}"#).await;
			assert_eq!((status, v["error"].as_str()), (StatusCode::NOT_FOUND, Some("no_such_action")));
			let log: Vec<(String, String, Option<String>)> = hub.activity.newest(usize::MAX).into_iter().map(|e| (e.what, e.result, e.message)).collect();
			assert!(log.contains(&("display output DP-1 off".into(), "ok".into(), Some("done".into()))), "{log:?}");
			assert!(log.contains(&("display output DP-1 off".into(), "confirm_required".into(), Some("DP-1".into()))), "{log:?}");
			remove_test_dir(&hub.dir);
		}
	}

	/// When a process started, as the process list counts it.
	fn process_start_of(pid: u32, boot: u64) -> u64 {
		let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
		let ticks: u64 = stat.rsplit_once(')').unwrap().1.split_whitespace().nth(19).unwrap().parse().unwrap();
		// SAFETY: sysconf(3) only reads a value.
		let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) } as u64;
		ticks / hz + boot
	}

	#[tokio::test]
	async fn a_phone_that_forgets_the_computer_unpairs_itself_alone() {
		// Control off, and the least role: neither stops it.
		let (hub, _tx) = hub(false);
		// One added with another's key, as a phone could ask for before 1.0.
		let table = Some("new-phone".to_string());
		let mut list = store::load_clients_in(&hub.dir).unwrap();
		list.push(store::Client { name: "New phone".into(), from: Some("id-monitor".into()), profile: table.clone(), own_profile: table, ..client("added", Role::Monitor) });
		store::save_clients_in(&hub.dir, &list).unwrap();
		std::fs::write(crate::phones::path(&hub.place), "[profiles.new-phone]\nname = \"New phone\"\nuse = \"default\"\n").unwrap();
		let added = "t-added".to_string();
		let ok = (StatusCode::OK, serde_json::json!({ "ok": true }));
		assert_eq!(call(&hub, "POST", "/api/v1/unpair", "glance", "").await, ok);
		assert_eq!(call(&hub, "GET", "/api/v1/ui", "glance", "").await.0, StatusCode::UNAUTHORIZED);

		// Its entry alone: the one added with its key stays paired, as do the others.
		assert_eq!(call(&hub, "POST", "/api/v1/unpair", "monitor", "").await, ok);
		assert_eq!(call(&hub, "GET", "/api/v1/ui", "monitor", "").await.0, StatusCode::UNAUTHORIZED);
		assert_eq!(call_as(&hub, "GET", "/api/v1/ui", &added, "").await.0, StatusCode::OK);
		assert_eq!(call(&hub, "GET", "/api/v1/ui", "admin", "").await.0, StatusCode::OK);

		// Its table stays, though as pairing wrote it and nobody else's (revoke would take it out),
		// noted, and offered by name to the phone pairing again.
		assert_eq!(call_as(&hub, "POST", "/api/v1/unpair", &added, "").await, ok);
		assert_eq!(call_as(&hub, "GET", "/api/v1/ui", &added, "").await.0, StatusCode::UNAUTHORIZED);
		let text = std::fs::read_to_string(crate::phones::path(&hub.place)).unwrap();
		assert!(text.contains("# Unpaired ") && text.contains("[profiles.new-phone]"), "{text}");
		let left = store::load_clients_in(&hub.dir).unwrap();
		assert!(left.iter().all(|c| !["id-glance", "id-monitor"].contains(&c.id.as_str()) && c.name != "New phone"));
		assert_eq!(crate::phones::unowned_named(&hub.place, "New phone", &left).as_deref(), Some("new-phone"));
		// Asked again, the token is no one's.
		assert_eq!(call_as(&hub, "POST", "/api/v1/unpair", &added, "").await.0, StatusCode::UNAUTHORIZED);

		let log = hub.activity.newest(usize::MAX);
		for phone in ["glance", "monitor", "New phone"] {
			assert!(log.iter().any(|e| e.phone == phone && e.what == "unpaired itself" && e.result == "ok"), "{phone}: {log:?}");
		}
		remove_test_dir(&hub.dir);
	}

	/// A clients.json that doesn't parse holds phones someone may yet get back: a phone that unpairs
	/// itself is told so, and nothing is written over it.
	#[tokio::test]
	async fn unpairing_leaves_a_broken_clients_file_as_it_is() {
		let (hub, _tx) = hub(true);
		// The phones are read before it breaks: the service goes on with those.
		assert_eq!(call(&hub, "GET", "/api/v1/ui", "glance", "").await.0, StatusCode::OK);
		{
			let _lock = store::lock_clients(&hub.dir).unwrap();
			std::fs::write(hub.dir.join(store::CLIENTS_FILE), "[{broken").unwrap();
		}
		let (status, v) = call(&hub, "POST", "/api/v1/unpair", "glance", "").await;
		assert_eq!((status, v["error"].as_str()), (StatusCode::INTERNAL_SERVER_ERROR, Some("storage")));
		assert_eq!(std::fs::read_to_string(hub.dir.join(store::CLIENTS_FILE)).unwrap(), "[{broken");
		// Still paired, as it was told.
		assert_eq!(call(&hub, "GET", "/api/v1/ui", "glance", "").await.0, StatusCode::OK);
		remove_test_dir(&hub.dir);
	}

	#[tokio::test]
	async fn only_a_link_the_settings_give_has_a_unit_to_use() {
		let (hub, _tx) = hub(true);
		// The link the settings give, and no other: the parameter's choices.
		let (_, ui) = call(&hub, "GET", "/api/v1/ui", "admin", "").await;
		let restart = ui["actions"].as_array().unwrap().iter().find(|a| a["id"] == "unit.restart").unwrap().clone();
		assert_eq!(restart["params"][0]["choices"], serde_json::json!([{ "value": "web", "label": "Web" }]));
		let (status, v) = call(&hub, "POST", "/api/v1/actions/unit.restart", "admin", r#"{"params":{"link":"gone"}}"#).await;
		assert_eq!((status, v["error"].as_str(), v["message"].as_str()), (StatusCode::BAD_REQUEST, Some("bad_param"), Some("link")));
		// Without a link with a unit, no unit actions at all.
		let config = crate::settings::read_over_defaults(&[crate::settings::Source::new(
			"a.toml",
			"control = true\nmdns = false\n[links.plain]\nname = \"Plain\"\nurl = \"http://{host}:81\"\n",
		)])
		.unwrap();
		hub.set_config(config);
		let (status, v) = call(&hub, "POST", "/api/v1/actions/unit.restart", "admin", r#"{"params":{"link":"plain"}}"#).await;
		assert_eq!((status, v["error"].as_str()), (StatusCode::NOT_FOUND, Some("no_such_action")));
		let statuses = hub.link_statuses().await;
		assert_eq!(statuses.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["plain"]);
		remove_test_dir(&hub.dir);
	}

	#[tokio::test]
	async fn snapshots_carry_a_dashboard_as_the_role_sees_it() {
		let (hub, _tx) = hub(true);
		for phone in PHONES {
			let (status, v) = call(&hub, "GET", "/api/v1/snapshot", phone, "").await;
			assert_eq!(status, StatusCode::OK, "{phone}");
			assert_eq!(v["dashboard"], "overview", "{phone}");
			assert!(v.get("type").is_none() && v["history"].is_object() && v["t"].is_u64(), "{phone}: {v}");
			let (_, bare) = call(&hub, "GET", "/api/v1/snapshot?history=0", phone, "").await;
			assert!(bare.get("history").is_none() && bare["widgets"].is_object(), "{phone}: {bare}");
			let (status, v) = call(&hub, "GET", "/api/v1/snapshot?dashboard=processes", phone, "").await;
			if role_of(phone) >= Role::Monitor {
				let rows = &v["widgets"]["processes/table"]["rows"];
				assert!(rows.as_array().is_some_and(|r| !r.is_empty()), "{phone}: {v}");
			} else {
				assert_eq!((status, v["error"].as_str()), (StatusCode::NOT_FOUND, Some("no_such_dashboard")), "{phone}");
			}
		}
		remove_test_dir(&hub.dir);
	}

	#[tokio::test]
	async fn history_answers_for_a_graph_in_the_clients_ui_alone() {
		let (hub, _tx) = hub(true);
		// A graph only monitor and up see, on a tab of the default profile.
		let secret = "[dashboards.secret]\ntitle = \"Secret\"\nrole = \"monitor\"\n\
			[[dashboards.secret.widgets]]\nid = \"load\"\ntype = \"graph\"\nvalues = [\"cpu.usage\", \"cpu.temp\"]\n\
			[profiles.default]\ndashboards = [\"overview\", \"secret\"]\n";
		let text = format!("control = true\n{SETTINGS}{secret}");
		hub.set_config(crate::settings::read_over_defaults(&[crate::settings::Source::new("test.toml", text)]).unwrap());
		let now = crate::activity::now_ms() / 1000;
		for t in now - 100..now {
			hub.long.push(t * 1000, [("cpu.usage", 25.0), ("net.rx", 1000.0)]);
		}
		let path = |w: &str, r: &str| format!("/api/v1/history?widget={w}&range={r}");
		for phone in PHONES {
			let (status, v) = call(&hub, "GET", &path("secret/load", "1h"), phone, "").await;
			if role_of(phone) < Role::Monitor {
				assert_eq!((status, v["error"].as_str()), (StatusCode::NOT_FOUND, Some("no_such_widget")), "{phone}: {v}");
				continue;
			}
			assert_eq!(status, StatusCode::OK, "{phone}: {v}");
			assert_eq!((v["widget"].as_str(), v["range"].as_str(), v["step_ms"].as_u64()), (Some("secret/load"), Some("1h"), Some(10_000)));
			let (t, usage, temp) = (v["t"].as_array().unwrap(), v["v"][0].as_array().unwrap(), v["v"][1].as_array().unwrap());
			assert_eq!((t.len(), usage.len(), temp.len()), (360, 360, 360));
			assert!(usage[351..358].iter().all(|x| *x == 25.0) && usage[..348].iter().all(serde_json::Value::is_null), "{usage:?}");
			assert!(temp.iter().all(serde_json::Value::is_null));
		}
		// A range by its name, whether the settings' `ranges` list it or not: an hour and a half of
		// 5-minute points for 36 hours, the last ten 10-second points a minute each for 12.
		for (range, step_ms, buckets) in [("36h", 300_000, 432), ("12h", 60_000, 720), ("2d", 300_000, 576), ("90d", 10_800_000, 720)] {
			let (status, v) = call(&hub, "GET", &path("secret/load", range), "admin", "").await;
			assert_eq!((status, v["range"].as_str(), v["step_ms"].as_u64(), v["t"].as_array().map(Vec::len)), (StatusCode::OK, Some(range), Some(step_ms), Some(buckets)), "{v}");
		}
		// Any range for a graph, a small one too; not for what isn't a graph.
		let (status, v) = call(&hub, "GET", &path("overview/network", "all"), "glance", "").await;
		assert_eq!((status, v["range"].as_str(), v["v"].as_array().map(Vec::len)), (StatusCode::OK, Some("all"), Some(2)), "{v}");
		for widget in ["header/os", "nothing", "secret"] {
			let (status, v) = call(&hub, "GET", &path(widget, "24h"), "admin", "").await;
			assert_eq!((status, v["error"].as_str()), (StatusCode::NOT_FOUND, Some("no_such_widget")), "{widget}: {v}");
		}
		// A range or a widget missing, or not one of those, is a bad parameter.
		for (query, which) in [
			("widget=secret/load&range=90m", "range"),
			("widget=secret/load&range=11y", "range"),
			("widget=secret/load&range=01h", "range"),
			("widget=secret/load&range=", "range"),
			("widget=secret/load", "range"),
			("range=1h", "widget"),
			("widget=&range=1h", "widget"),
			("", "widget"),
		] {
			let (status, v) = call(&hub, "GET", &format!("/api/v1/history?{query}"), "admin", "").await;
			assert_eq!((status, v["error"].as_str(), v["message"].as_str()), (StatusCode::BAD_REQUEST, Some("bad_param"), Some(which)), "{query}");
		}
		// A client that said it draws no graphs has none, so none of their history.
		assert_eq!(call(&hub, "GET", "/api/v1/ui?widgets=value,text", "admin", "").await.0, StatusCode::OK);
		let (status, v) = call(&hub, "GET", &path("secret/load", "1h"), "admin", "").await;
		assert_eq!((status, v["error"].as_str()), (StatusCode::NOT_FOUND, Some("no_such_widget")), "{v}");
		// History that can't be read at all.
		std::fs::write(hub.dir.join(crate::history::disk::DIR), b"not a folder").unwrap();
		let (status, v) = call(&hub, "GET", &path("overview/network", "1h"), "operate", "").await;
		assert_eq!((status, v["error"].as_str()), (StatusCode::INTERNAL_SERVER_ERROR, Some("storage")), "{v}");
		remove_test_dir(&hub.dir);
	}

	#[tokio::test]
	async fn history_answers_for_a_timeline_in_the_clients_ui_alone() {
		let (hub, tx) = hub(true);
		// The starter dashboard of a UPS source, which all see, and a timeline only monitor and up see.
		let extra = "[sources.eco]\nkind = \"nut\"\nups = \"ups\"\n\
			[dashboards.secret]\ntitle = \"Secret\"\nrole = \"monitor\"\n\
			[[dashboards.secret.widgets]]\nid = \"power\"\ntype = \"timeline\"\nsource = \"eco\"\nrange = 3600\n\
			[profiles.default]\ndashboards = [\"overview\", \"ups\", \"secret\"]\n";
		let config = crate::settings::read_over_defaults(&[crate::settings::Source::new("test.toml", format!("control = true\n{SETTINGS}{extra}"))]).unwrap();
		hub.set_config(config.clone());
		// The fixture station, its power's changes from 1699977600 to 1699999280, on battery since.
		let values = crate::fixtures::ups_values(&config);
		let caps = Caps::all(&values.power_profiles);
		tx.send_replace(Arc::new(Frame { seq: 2, shape: shape_of(&values, &caps), values: Arc::new(values), caps: Arc::new(caps), read: Sources::ALL, features: Arc::new(vec!["processes", "ups"]) }));
		let path = |w: &str, r: &str| format!("/api/v1/history?widget={w}&range={r}");
		let segments = |v: &serde_json::Value| -> Vec<(u64, u64, String)> {
			v["segments"].as_array().unwrap().iter().map(|s| (s["from"].as_u64().unwrap(), s["to"].as_u64().unwrap(), s["state"].as_str().unwrap().to_string())).collect()
		};
		for phone in PHONES {
			let (status, v) = call(&hub, "GET", &path("ups.eco/power", "all"), phone, "").await;
			assert_eq!(status, StatusCode::OK, "{phone}: {v}");
			let (from, to) = (v["from"].as_u64().unwrap(), v["to"].as_u64().unwrap());
			assert_eq!((v["widget"].as_str(), v["range"].as_str(), from), (Some("ups.eco/power"), Some("all"), 1_699_977_600_000), "{v}");
			let s = segments(&v);
			let states: Vec<&str> = s.iter().map(|s| s.2.as_str()).collect();
			// Years to now: its first hours are too short to tell apart, and made one, `none` among them.
			assert_eq!(states, ["none", "battery"], "{v}");
			assert_eq!((s[0].0, s[1].0, s[1].1), (from, 1_699_999_280_000, to));
			// A week back from now: on battery all of it, as nothing has changed since.
			let (_, week) = call(&hub, "GET", &path("ups.eco/power", "7d"), phone, "").await;
			let (from, to) = (week["from"].as_u64().unwrap(), week["to"].as_u64().unwrap());
			assert_eq!((to - from, segments(&week)), (7 * 86_400_000, vec![(from, to, "battery".to_string())]), "{week}");
			let (status, v) = call(&hub, "GET", &path("secret/power", "1h"), phone, "").await;
			if role_of(phone) < Role::Monitor {
				assert_eq!((status, v["error"].as_str()), (StatusCode::NOT_FOUND, Some("no_such_widget")), "{phone}: {v}");
			} else {
				assert_eq!((status, v["range"].as_str(), segments(&v).len()), (StatusCode::OK, Some("1h"), 1), "{phone}: {v}");
			}
		}
		// A range by its name, as long as the name says, whether `ranges` lists it or not.
		let (status, two) = call(&hub, "GET", &path("ups.eco/power", "2d"), "admin", "").await;
		assert_eq!((status, two["range"].as_str(), two["to"].as_u64().unwrap() - two["from"].as_u64().unwrap()), (StatusCode::OK, Some("2d"), 2 * 86_400_000), "{two}");
		let (status, v) = call(&hub, "GET", &path("ups.eco/power", "90m"), "admin", "").await;
		assert_eq!((status, v["error"].as_str(), v["message"].as_str()), (StatusCode::BAD_REQUEST, Some("bad_param"), Some("range")), "{v}");
		// A client that doesn't draw timelines has a text in their place, and no history of them.
		assert_eq!(call(&hub, "GET", "/api/v1/ui?widgets=value,text,status,graph", "admin", "").await.0, StatusCode::OK);
		let (status, v) = call(&hub, "GET", &path("ups.eco/power", "24h"), "admin", "").await;
		assert_eq!((status, v["error"].as_str()), (StatusCode::NOT_FOUND, Some("no_such_widget")), "{v}");
		remove_test_dir(&hub.dir);
	}

	/// A reading of the fixtures for the hub's settings, with its UPS sources as their tasks left
	/// them and their stations' actions.
	fn station_frame(hub: &Hub, seq: u64) -> Frame {
		let config = hub.config();
		let snapshots = hub.nut.snapshots();
		let mut values = crate::fixtures::values(&config);
		crate::nut::put(&mut values, &config, &snapshots);
		let caps = Caps { nut: crate::nut::actions::of_sources(&config, &snapshots), ..Caps::all(&values.power_profiles) };
		Frame { seq, shape: shape_of(&values, &caps), values: Arc::new(values), caps: Arc::new(caps), read: Sources::ALL, features: Arc::new(vec!["processes", "ups"]) }
	}

	/// A file of `text` at `path`, readable as `mode` says.
	fn write_mode(path: &std::path::Path, text: &str, mode: u32) {
		use std::os::unix::fs::PermissionsExt;
		std::fs::write(path, text).unwrap();
		std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
	}

	#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
	async fn a_station_runs_what_its_source_allows_and_says_how_it_went() {
		let _one = crate::nut::tests::POLLERS.lock().await;
		let server = upst_core::demo::Server::spawn().unwrap();
		let (hub, tx) = hub(true);
		// The password where the guide has it, among the settings; a marker that must go nowhere.
		let marker = format!("marker-{}", data_encoding::HEXLOWER.encode(&store::random_bytes::<6>()));
		let password = hub.place.dir.join("nut.password");
		write_mode(&password, &format!("{marker}\nsecond line\n"), 0o600);
		let extra = format!(
			"[sources.rack]\nkind = \"nut\"\nups = \"rack\"\nhost = \"127.0.0.1\"\nport = {}\ninterval_ms = 200\nbackground_ms = 1000\n\
			 user = \"admin\"\npassword_file = \"{}\"\ncommands = [\"beeper.*\", \"load.off\"]\nsettings = [\"battery.charge.low\", \"ups.beeper.status\"]\n",
			server.addr().port(),
			password.display()
		);
		let text = format!("control = true\n{SETTINGS}{extra}");
		std::fs::write(hub.place.dropins().join("base.toml"), &text).unwrap();
		let config = crate::settings::read_over_defaults(&[crate::settings::Source::new("test.toml", text)]).unwrap();
		hub.set_config(config.clone());
		hub.nut.start(tokio::runtime::Handle::current(), &config, hub.long.clone());
		// Readings as the collector makes them, until the station has told what it offers.
		let ticks = {
			let (hub, tx) = (hub.clone(), tx.clone());
			tokio::spawn(async move {
				for seq in 2..=u64::MAX {
					tx.send_replace(Arc::new(station_frame(&hub, seq)));
					tokio::time::sleep(Duration::from_millis(100)).await;
				}
			})
		};
		let start = std::time::Instant::now();
		while tx.borrow().caps.nut.len() < 3 {
			assert!(start.elapsed() < Duration::from_secs(10), "no actions: {:?}", tx.borrow().caps.nut);
			tokio::time::sleep(Duration::from_millis(50)).await;
		}
		// Everything said is kept, to look for the password in at the end.
		let said = std::sync::Mutex::new(Vec::<String>::new());
		let act = async |phone: &str, id: &str, body: &str| {
			let (status, v) = call(&hub, "POST", &format!("/api/v1/actions/{id}"), phone, body).await;
			said.lock().unwrap().push(v.to_string());
			(status.as_u16(), v["error"].as_str().map(str::to_string), v["message"].as_str().or(v["output"].as_str()).map(str::to_string))
		};
		let err = |status: u16, e: &str, m: &str| (status, Some(e.to_string()), Some(m.to_string()));
		let done = (200, None, Some("done".to_string()));

		// What the station offers that the source allows, in its order; the typed one with its text.
		let (_, ui) = call(&hub, "GET", "/api/v1/ui", "admin", "").await;
		said.lock().unwrap().push(ui.to_string());
		let actions: Vec<&serde_json::Value> = ui["actions"].as_array().unwrap().iter().filter(|a| a["kind"] == "nut").collect();
		let ids: Vec<&str> = actions.iter().map(|a| a["id"].as_str().unwrap()).collect();
		assert_eq!(ids, ["nut.command.rack", "nut.set.rack.battery.charge.low", "nut.set.rack.ups.beeper.status"]);
		assert_eq!(actions[0]["name"], "Smart 1500 RM (simulated)");
		assert_eq!(
			actions[0]["params"][0]["choices"],
			serde_json::json!([
				{ "value": "beeper.disable", "label": "Disable the UPS beeper" },
				{ "value": "beeper.enable", "label": "Enable the UPS beeper" },
				{ "value": "beeper.mute", "label": "Temporarily mute the UPS beeper" },
				{ "value": "load.off", "label": "Turn off the load immediately", "confirm_text": "load.off" }
			])
		);
		assert_eq!(actions[1]["params"][0], serde_json::json!({ "id": "value", "kind": "range", "label": "Value", "min": 10, "max": 90, "step": 1, "unit": "%" }));
		assert_eq!(actions[2]["params"][0]["choices"][2], serde_json::json!({ "value": "muted", "label": "Muted" }));
		assert!(actions.iter().all(|a| a["confirm"] == true && a["unlock"] == true));

		// A command it allows runs, and the station's state follows.
		assert_eq!(act("admin", "nut.command.rack", r#"{"params":{"cmd":"beeper.disable"}}"#).await, done);
		let start = std::time::Instant::now();
		while hub.nut.snapshots()["rack"].scalars.get("rack.ups.beeper.status").map(|s| s.v.clone()) != Some(crate::values::V::Text("disabled".into())) {
			assert!(start.elapsed() < Duration::from_secs(5), "the beeper isn't disabled");
			tokio::time::sleep(Duration::from_millis(50)).await;
		}
		// What it doesn't allow, the station hasn't, another UPS's on the same upsd, or more on a line: never sent.
		for cmd in ["load.on", "calibrate.start", "driver.reload", "beeper.mute\nLOGOUT", "beeper.mute ", "BEEPER.MUTE", ""] {
			let body = serde_json::json!({ "params": { "cmd": cmd } }).to_string();
			assert_eq!(act("admin", "nut.command.rack", &body).await, err(403, "not_allowed", "cmd"), "{cmd:?}");
		}
		// The wrong kind of parameter, none, or one it hasn't: 400.
		for body in [r#"{"params":{"cmd":5}}"#, r#"{"params":{}}"#, r#"{"params":{"cmd":"beeper.mute","value":1}}"#] {
			assert_eq!(act("admin", "nut.command.rack", body).await.0, 400, "{body}");
		}
		// A setting within its range and on its step, or among its values; nothing else.
		assert_eq!(act("admin", "nut.set.rack.battery.charge.low", r#"{"params":{"value":50}}"#).await, done);
		for value in ["95", "5", "50.5", "\"50\""] {
			assert_eq!(act("admin", "nut.set.rack.battery.charge.low", &format!(r#"{{"params":{{"value":{value}}}}}"#)).await, err(400, "bad_param", "value"), "{value}");
		}
		assert_eq!(act("admin", "nut.set.rack.ups.beeper.status", r#"{"params":{"value":"loud"}}"#).await, err(400, "bad_param", "value"));
		assert_eq!(act("admin", "nut.set.rack.ups.beeper.status", r#"{"params":{"value":"enabled"}}"#).await, done);
		// Not allowed by `settings`, not the station's, another source's: no such action.
		for id in ["nut.set.rack.input.sensitivity", "nut.set.rack.battery.runtime.low", "nut.command.pack", "nut.set.pack.battery.charge.low"] {
			assert_eq!(act("admin", id, r#"{"params":{"value":1}}"#).await.1.as_deref(), Some("no_such_action"), "{id}");
		}
		// Below the source's role (admin unless it says otherwise): refused before anything else.
		for phone in ["glance", "monitor", "operate"] {
			assert_eq!(act(phone, "nut.command.rack", r#"{"params":{"cmd":"beeper.enable"}}"#).await.1.as_deref(), Some("not_allowed"), "{phone}");
			assert_eq!(act(phone, "nut.set.rack.battery.charge.low", r#"{"params":{"value":95}}"#).await.1.as_deref(), Some("not_allowed"), "{phone}");
		}
		// Control held off.
		store::set_control_off(&hub.dir, true).unwrap();
		assert_eq!(act("admin", "nut.command.rack", r#"{"params":{"cmd":"load.on"}}"#).await.1.as_deref(), Some("control_disabled"));
		store::set_control_off(&hub.dir, false).unwrap();
		// The whole station's load off: typed in, exactly; a text where none is needed is ignored.
		assert_eq!(act("admin", "nut.command.rack", r#"{"params":{"cmd":"load.off"}}"#).await, err(403, "confirm_required", "load.off"));
		assert_eq!(act("admin", "nut.command.rack", r#"{"params":{"cmd":"load.off"},"confirm_text":"load.of"}"#).await, err(403, "confirm_required", "load.off"));
		assert_eq!(act("admin", "nut.command.rack", r#"{"params":{"cmd":"load.off"},"confirm_text":"load.off"}"#).await, done);
		assert_eq!(act("admin", "nut.command.rack", r#"{"params":{"cmd":"beeper.enable"},"confirm_text":"whatever"}"#).await, done);
		// One at a time on a source: two at once take as long as one after the other.
		let start = std::time::Instant::now();
		let (a, b) = tokio::join!(
			act("admin", "nut.command.rack", r#"{"params":{"cmd":"beeper.mute"}}"#),
			act("admin", "nut.set.rack.battery.charge.low", r#"{"params":{"value":40}}"#)
		);
		assert_eq!((a, b), (done.clone(), done.clone()));
		assert!(start.elapsed() >= Duration::from_millis(1500), "{:?}", start.elapsed());

		// The password file, read at each action: a wrong password is upsd's refusal; a file others may
		// read, or none, is refused before upsd is asked.
		write_mode(&password, "wrong\n", 0o600);
		assert_eq!(act("admin", "nut.command.rack", r#"{"params":{"cmd":"beeper.enable"}}"#).await, err(502, "failed", "access denied (check the user's permissions in upsd.users)"));
		write_mode(&password, &format!("{marker}\n"), 0o640);
		assert_eq!(act("admin", "nut.command.rack", r#"{"params":{"cmd":"beeper.enable"}}"#).await, err(502, "failed", "password_file may be read by others: chmod 600 it"));
		std::fs::remove_file(&password).unwrap();
		assert_eq!(act("admin", "nut.command.rack", r#"{"params":{"cmd":"beeper.enable"}}"#).await, err(502, "failed", "password_file is missing"));
		write_mode(&password, &format!("{marker}\n"), 0o600);

		// The activity log: the source and the command, or the variable and its value, and how it went.
		let log = hub.activity.newest(usize::MAX);
		let entries: Vec<(&str, &str, Option<&str>)> = log.iter().map(|e| (e.what.as_str(), e.result.as_str(), e.message.as_deref())).collect();
		for entry in [
			("nut rack beeper.disable", "ok", Some("done")),
			("nut rack load.on", "not_allowed", Some("cmd")),
			("nut rack battery.charge.low 50", "ok", Some("done")),
			("nut rack battery.charge.low 95", "bad_param", Some("value")),
			("nut rack ups.beeper.status enabled", "ok", Some("done")),
			("nut rack load.on", "control_disabled", None),
			("nut rack load.off", "confirm_required", Some("load.off")),
			("nut rack beeper.enable", "failed", Some("access denied (check the user's permissions in upsd.users)")),
		] {
			assert!(entries.contains(&entry), "no {entry:?} in {entries:?}");
		}

		// The password went nowhere: not to a client, an error, the activity log or its file, the
		// journal, `elamond check` or `elamond values`, nor a backup.
		for phone in PHONES {
			let (_, ui) = call(&hub, "GET", "/api/v1/ui", phone, "").await;
			let (_, snapshot) = call(&hub, "GET", "/api/v1/snapshot?dashboard=ups.rack", phone, "").await;
			said.lock().unwrap().extend([ui.to_string(), snapshot.to_string()]);
		}
		let mut seen = said.into_inner().unwrap();
		seen.extend(hub.activity.newest(usize::MAX).iter().map(|e| format!("{e:?}")));
		seen.push(std::fs::read_to_string(hub.dir.join(crate::activity::FILE)).unwrap_or_default());
		seen.extend(crate::nut::recorder::tests::JOURNAL.lock().unwrap().iter().cloned());
		seen.extend(crate::settings::warnings(&config));
		seen.push(crate::nut::cli::values(&config, "rack").unwrap());
		for name in [crate::identity::ID_FILE, crate::identity::CERT_FILE, crate::identity::KEY_FILE] {
			std::fs::write(hub.dir.join(name), b"test").unwrap();
		}
		let settings_files = vec![("elamond.toml".to_string(), hub.place.main()), ("elamond.d/base.toml".to_string(), hub.place.dropins().join("base.toml"))];
		let backup = crate::backup::collect(&hub.dir, &settings_files).unwrap();
		seen.extend(backup.state.values().map(|b| String::from_utf8_lossy(b).into_owned()));
		seen.extend(backup.settings.values().cloned());
		seen.push(String::from_utf8_lossy(&crate::backup::pack(&backup).unwrap()).into_owned());
		assert!(seen.iter().any(|s| s.contains("nut rack beeper.disable")), "nothing looked at");
		for s in &seen {
			assert!(!s.contains(&marker), "the password in: {s}");
		}

		// The settings read again, the station's actions not made anew yet (for a tick): what they no
		// longer allow is refused all the same.
		ticks.abort();
		let mut fewer = config.clone();
		fewer.sources.get_mut("rack").unwrap().commands = vec!["beeper.*".into()];
		hub.set_config(fewer);
		assert!(tx.borrow().caps.nut.iter().any(|s| s.params[0].typed.contains_key("load.off")), "{:?}", tx.borrow().caps.nut);
		let (status, v) = call(&hub, "POST", "/api/v1/actions/nut.command.rack", "admin", r#"{"params":{"cmd":"load.off"},"confirm_text":"load.off"}"#).await;
		assert_eq!((status.as_u16(), v["error"].as_str(), v["message"].as_str()), (403, Some("not_allowed"), Some("cmd")), "{v}");
		hub.nut.stop().await;
		server.stop();
		remove_test_dir(&hub.dir);
	}

	/// The lines of a stream as they come, each in time.
	struct Lines(axum::body::BodyDataStream);

	impl Lines {
		async fn open(hub: &Arc<Hub>, path: &str, token: &str) -> Lines {
			let resp = router(hub.clone()).oneshot(request_as("GET", path, token, "")).await.unwrap();
			assert_eq!(resp.status(), StatusCode::OK);
			assert_eq!(resp.headers()[header::CONTENT_TYPE], "application/x-ndjson");
			Lines(resp.into_body().into_data_stream())
		}

		async fn next(&mut self) -> Option<serde_json::Value> {
			let chunk = tokio::time::timeout(Duration::from_secs(5), self.0.next()).await.expect("a line in time")?.unwrap();
			assert!(chunk.ends_with(b"\n"));
			Some(serde_json::from_slice(&chunk).unwrap())
		}

		/// The next line of `kind`, after others.
		async fn next_of(&mut self, kind: &str) -> Option<serde_json::Value> {
			loop {
				let l = self.next().await?;
				if l["type"] == kind {
					return Some(l);
				}
			}
		}
	}

	/// A new reading, as the collector sends every tick.
	fn tick(hub: &Hub, tx: &watch::Sender<Arc<Frame>>) {
		let seq = tx.borrow().seq + 1;
		tx.send_replace(Arc::new(frame(&hub.config(), seq)));
	}

	/// Readings every 100 ms while held, as the collector sends them.
	fn ticking(hub: &Arc<Hub>, tx: watch::Sender<Arc<Frame>>) -> tokio::task::JoinHandle<()> {
		let hub = hub.clone();
		tokio::spawn(async move {
			loop {
				tokio::time::sleep(Duration::from_millis(100)).await;
				tick(&hub, &tx);
			}
		})
	}

	#[tokio::test]
	async fn a_stream_opens_sends_its_dashboard_and_changes_on_request() {
		let (hub, tx) = hub(true);
		let ui = call(&hub, "GET", "/api/v1/ui", "monitor", "").await.1;
		let mut lines = Lines::open(&hub, "/api/v1/stream", "t-monitor").await;
		let open = lines.next().await.unwrap();
		assert_eq!((open["type"].as_str(), open["ui"].as_str()), (Some("open"), ui["version"].as_str()));
		let id = open["stream"].as_str().unwrap().to_string();
		let _ticks = ticking(&hub, tx);
		// The first tab, with its history first.
		let first = lines.next_of("data").await.unwrap();
		assert_eq!(first["dashboard"], "overview");
		assert!(first["history"].is_object() && first["widgets"]["overview/cpu"].is_object() && first["widgets"]["header/os"].is_object(), "{first}");
		let next = lines.next_of("data").await.unwrap();
		assert!(next.get("history").is_none());
		assert!(hub.wanted().is_some());

		// Another dashboard, its table in another order, slower.
		let change = |body: &str| {
			let (hub, path, body) = (hub.clone(), format!("/api/v1/stream/{id}"), body.to_string());
			async move { call(&hub, "POST", &path, "monitor", &body).await }
		};
		assert_eq!(change(r#"{"dashboard":"nothing"}"#).await.1["error"], "no_such_dashboard");
		assert_eq!(change(r#"{"sort":{"processes/table":"nothing"}}"#).await.1["error"], "bad_sort");
		assert_eq!(change(r#"{"sort":{"overview/cpu":"cpu"}}"#).await.1["error"], "bad_sort");
		assert_eq!(change(r#"{"sort":{"overview/cpu":null}}"#).await.1["error"], "bad_sort");
		// A change refused in part is refused whole: the dashboard stays.
		let (status, v) = change(r#"{"dashboard":"processes","sort":{"processes/table":"nothing"}}"#).await;
		assert_eq!((status, v["message"].as_str()), (StatusCode::BAD_REQUEST, Some("processes/table")));
		assert_eq!(lines.next_of("data").await.unwrap()["dashboard"], "overview");
		let (status, v) = change(r#"{"dashboard":"processes","interval":300,"sort":{"processes/table":"mem"}}"#).await;
		assert_eq!((status, v), (StatusCode::OK, serde_json::json!({ "ok": true })));
		let procs = loop {
			let l = lines.next_of("data").await.unwrap();
			if l["dashboard"] == "processes" {
				break l;
			}
		};
		assert!(procs["history"].is_object() && procs["widgets"]["processes/table"]["rows"].is_array(), "{procs}");
		assert!(hub.wanted().is_some_and(|w| w.processes));
		// Back to the table's own order.
		assert_eq!(change(r#"{"sort":{"processes/table":null}}"#).await.0, StatusCode::OK);
		assert_eq!(lines.next_of("data").await.unwrap()["dashboard"], "processes");
		// Another phone's stream, or none, isn't there for this one.
		let (status, v) = call(&hub, "POST", &format!("/api/v1/stream/{id}"), "admin", "{}").await;
		assert_eq!((status, v["error"].as_str()), (StatusCode::NOT_FOUND, Some("no_such_stream")));

		// A new role: a `ui` line at once, and the stream goes on with what it sees.
		let set_role = |role: Option<Role>| {
			// Locked, as the commands change it: the service notes which app each phone is meanwhile.
			let _lock = store::lock_clients(&hub.dir).unwrap();
			let mut list = store::load_clients_in(&hub.dir).unwrap();
			match role {
				Some(r) => list.iter_mut().find(|c| c.name == "monitor").unwrap().role = r,
				None => list.retain(|c| c.name != "monitor"),
			}
			store::save_clients_in(&hub.dir, &list).unwrap();
		};
		set_role(Some(Role::Glance));
		let changed = lines.next_of("ui").await.unwrap();
		let glance = call(&hub, "GET", "/api/v1/ui", "monitor", "").await.1;
		assert_eq!(changed["ui"], glance["version"]);
		// Processes are gone for it: the first tab, from scratch.
		let after = lines.next_of("data").await.unwrap();
		assert_eq!(after["dashboard"], "overview");
		assert!(after["history"].is_object());
		assert!(hub.wanted().is_some_and(|w| !w.processes));

		// Unpaired: the stream ends, and stops asking for readings.
		set_role(None);
		while lines.next().await.is_some() {}
		tokio::time::sleep(Duration::from_millis(50)).await;
		assert_eq!(hub.watchers(), 0);
		assert!(hub.streams.lock().unwrap().is_empty());
		remove_test_dir(&hub.dir);
	}

	/// The sources the clients have on screen are wanted while they are.
	#[tokio::test]
	async fn the_sources_on_screen_are_wanted_while_they_are() {
		let (hub, _tx) = hub(false);
		let heads = |ids: &[&str]| ids.iter().map(|s| s.to_string()).collect::<BTreeSet<String>>();
		let a = hub.want(Sources::default(), heads(&["app"]));
		let b = hub.want(Sources::default(), heads(&["job", "app"]));
		assert_eq!(hub.wanted_heads(), heads(&["app", "job"]));
		b.set(Sources::default(), heads(&["zone"]));
		assert_eq!(hub.wanted_heads(), heads(&["app", "zone"]));
		drop((a, b));
		assert!(hub.wanted_heads().is_empty() && hub.wanted().is_none());
		remove_test_dir(&hub.dir);
	}

	/// A stream wants read the sources its dashboard shows; on another dashboard, no more.
	#[tokio::test]
	async fn a_stream_wants_the_sources_its_dashboard_shows() {
		let (hub, tx) = hub(true);
		let text = format!(
			"control = true\n{SETTINGS}\n[sources.app]\nkind = \"http\"\nurl = \"http://localhost:8080/status\"\n[profiles.default]\ndashboards = [\"overview\", \"app\"]\n[dashboards.app]\ntitle = \"App\"\n[[dashboards.app.widgets]]\ntype = \"value\"\nvalue = \"app.state\"\n"
		);
		hub.set_config(crate::settings::read_over_defaults(&[crate::settings::Source::new("test.toml", text)]).unwrap());
		tick(&hub, &tx);
		let mut lines = Lines::open(&hub, "/api/v1/stream?dashboard=app", "t-monitor").await;
		let id = lines.next().await.unwrap()["stream"].as_str().unwrap().to_string();
		let _ticks = ticking(&hub, tx);
		assert_eq!(lines.next_of("data").await.unwrap()["dashboard"], "app");
		assert_eq!(hub.wanted_heads(), BTreeSet::from(["app".to_string()]));
		let (status, _) = call(&hub, "POST", &format!("/api/v1/stream/{id}"), "monitor", r#"{"dashboard":"overview"}"#).await;
		assert_eq!(status, StatusCode::OK);
		assert_eq!(lines.next_of("data").await.unwrap()["dashboard"], "overview");
		assert!(hub.wanted_heads().is_empty(), "{:?}", hub.wanted_heads());
		drop(lines);
		remove_test_dir(&hub.dir);
	}

	/// A graph the settings add to the dashboard on screen has its points so far, as one of a
	/// dashboard just opened: the stream has no other line to bring them.
	#[tokio::test]
	async fn a_changed_dashboard_comes_with_its_history_again() {
		let (hub, tx) = hub(true);
		let settings = |more: &str| {
			let text = format!(
				"control = true\n{SETTINGS}\n[profiles.default]\ndashboards = [\"mine\", \"other\"]\n[dashboards.mine]\ntitle = \"Mine\"\n[[dashboards.mine.widgets]]\nid = \"cpu\"\ntype = \"graph\"\nvalues = [\"cpu.usage\"]\n[dashboards.other]\ntitle = \"Other\"\n[[dashboards.other.widgets]]\ntype = \"value\"\nvalue = \"cpu.usage\"\n{more}"
			);
			crate::settings::read_over_defaults(&[crate::settings::Source::new("test.toml", text)]).unwrap()
		};
		let ids = |line: &serde_json::Value| line["history"].as_object().map(|h| h.keys().cloned().collect::<Vec<_>>());
		hub.set_config(settings(""));
		tick(&hub, &tx);
		let mut lines = Lines::open(&hub, "/api/v1/stream?interval=250", "t-admin").await;
		let _ticks = ticking(&hub, tx);
		assert_eq!(ids(&lines.next_of("data").await.unwrap()), Some(vec!["mine/cpu".to_string()]));
		assert_eq!(ids(&lines.next_of("data").await.unwrap()), None);
		// Another dashboard's change is a `ui` line alone.
		hub.set_config(settings("label = \"Now\"\n"));
		lines.next_of("ui").await.unwrap();
		assert_eq!(ids(&lines.next_of("data").await.unwrap()), None);
		// This one's: its history once more, the new graph's with it, and then points alone again.
		hub.set_config(settings("label = \"Now\"\n[[dashboards.mine.widgets]]\nid = \"mem\"\ntype = \"graph\"\nvalues = [\"memory.percent\"]\n"));
		lines.next_of("ui").await.unwrap();
		assert_eq!(ids(&lines.next_of("data").await.unwrap()), Some(vec!["mine/cpu".to_string(), "mine/mem".to_string()]));
		assert_eq!(ids(&lines.next_of("data").await.unwrap()), None);
		drop(lines);
		remove_test_dir(&hub.dir);
	}

	/// Points come in the client's units, so new units bring those so far again: nothing else tells
	/// the client that what it has is in the old ones.
	#[tokio::test]
	async fn new_units_come_with_the_history_in_them() {
		let (hub, tx) = hub(true);
		let settings = |fahrenheit: bool| {
			let text = format!(
				"control = true\n{SETTINGS}\n[profiles.default]\ndashboards = [\"mine\"]\nfahrenheit = {fahrenheit}\n[dashboards.mine]\ntitle = \"Mine\"\n[[dashboards.mine.widgets]]\nid = \"temp\"\ntype = \"graph\"\nvalues = [\"cpu.temp\"]\n"
			);
			crate::settings::read_over_defaults(&[crate::settings::Source::new("test.toml", text)]).unwrap()
		};
		hub.set_config(settings(false));
		hub.history.lock().unwrap().push_points(store::now() * 1000, [("cpu.temp".to_string(), Some(50.0))]);
		let mut lines = Lines::open(&hub, "/api/v1/stream?interval=250", "t-admin").await;
		let _ticks = ticking(&hub, tx);
		assert_eq!(lines.next_of("data").await.unwrap()["history"]["mine/temp"]["v"], serde_json::json!([[50.0]]));
		assert!(lines.next_of("data").await.unwrap()["history"].is_null());
		hub.set_config(settings(true));
		lines.next_of("ui").await.unwrap();
		assert_eq!(lines.next_of("data").await.unwrap()["history"]["mine/temp"]["v"], serde_json::json!([[122.0]]));
		assert!(lines.next_of("data").await.unwrap()["history"].is_null());
		drop(lines);
		remove_test_dir(&hub.dir);
	}

	/// A title that shows a value is another in most `ui`s: its graphs' points stay as they were.
	#[tokio::test]
	async fn a_title_with_a_value_brings_no_history_again() {
		let (hub, tx) = hub(true);
		let settings = |other: &str| {
			let text = format!(
				"control = true\n{SETTINGS}\n[profiles.default]\ndashboards = [\"mine\", \"other\"]\nheader = \"top\"\n[dashboards.mine]\ntitle = \"CPU {{cpu.usage}}\"\n[[dashboards.mine.widgets]]\nid = \"cpu\"\ntype = \"graph\"\nvalues = [\"cpu.usage\"]\n[dashboards.top]\ntitle = \"Top {{cpu.usage}}\"\n[[dashboards.top.widgets]]\ntype = \"value\"\nvalue = \"cpu.usage\"\n[dashboards.other]\ntitle = \"{other}\"\n[[dashboards.other.widgets]]\ntype = \"value\"\nvalue = \"cpu.usage\"\n"
			);
			crate::settings::read_over_defaults(&[crate::settings::Source::new("test.toml", text)]).unwrap()
		};
		// A reading with the processor `usage` per cent busy.
		let read = |usage: f64| {
			let mut f = frame(&hub.config(), tx.borrow().seq + 1);
			Arc::make_mut(&mut f.values).scalars.get_mut("cpu.usage").unwrap().v = crate::values::V::Float(usage);
			tx.send_replace(Arc::new(f));
		};
		let titles = |ui: &serde_json::Value| ["mine", "top"].map(|id| ui["dashboards"].as_array().unwrap().iter().find(|d| d["id"] == id).unwrap()["title"].clone());
		hub.set_config(settings("Other"));
		read(10.0);
		let before = titles(&call(&hub, "GET", "/api/v1/ui", "admin", "").await.1);
		let mut lines = Lines::open(&hub, "/api/v1/stream?interval=250", "t-admin").await;
		assert!(lines.next_of("data").await.unwrap()["history"].is_object());
		read(90.0);
		// Another dashboard's change, for a new `ui` now and not in a few seconds.
		hub.set_config(settings("Another"));
		read(90.0);
		lines.next_of("ui").await.unwrap();
		let after = titles(&call(&hub, "GET", "/api/v1/ui", "admin", "").await.1);
		assert!(before.iter().zip(&after).all(|(a, b)| a != b), "{before:?} {after:?}");
		tokio::time::sleep(Duration::from_millis(300)).await;
		read(90.0);
		let next = lines.next_of("data").await.unwrap();
		assert!(next["history"].is_null(), "{next}");
		drop(lines);
		remove_test_dir(&hub.dir);
	}

	/// Logs of the tests' journalctl (`journal::tests::fake`), each unit a link's: example.service's
	/// lines, one that prints how it was run, one that says nothing, one that fails, one that takes
	/// too long.
	fn log_hub() -> (Arc<Hub>, watch::Sender<Arc<Frame>>) {
		crate::journal::tests::fake();
		let (hub, tx) = hub_with(true, |h| h.journal.readable = || true);
		hub.set_config(log_settings("system"));
		tick(&hub, &tx);
		(hub, tx)
	}

	/// `log_hub`'s settings, the units of their links of `scope`.
	fn log_settings(scope: &str) -> store::Config {
		let mut text = format!("control = true\n{SETTINGS}\n[profiles.default]\ndashboards = [\"overview\", \"logs\", \"stuck\", \"pages\"]\n");
		for (dashboard, logs) in [("logs", &[("unit", "example"), ("args", "args")][..]), ("stuck", &[("hang", "hang")]), ("pages", &[("broken", "broken"), ("slow", "slow")])] {
			text += &format!("[dashboards.{dashboard}]\ntitle = \"{dashboard}\"\n");
			for (id, unit) in logs {
				text += &format!("[links.{id}]\nname = \"{unit}\"\nurl = \"http://{{host}}:8080\"\nunit = \"{unit}.service\"\nscope = \"{scope}\"\n");
				text += &format!("[[dashboards.{dashboard}.widgets]]\nid = \"{id}\"\ntype = \"log\"\nscope = \"unit\"\nunit = \"{unit}.service\"\n");
			}
		}
		text += "[[dashboards.stuck.widgets]]\nid = \"cpu\"\ntype = \"value\"\nvalue = \"cpu.usage\"\n";
		crate::settings::read_over_defaults(&[crate::settings::Source::new("test.toml", text)]).unwrap()
	}

	/// What a client has of each log of a stream, as its data lines leave it: a reset replaces it.
	#[derive(Default)]
	struct Have {
		lines: HashMap<String, Vec<String>>,
		resets: HashMap<String, usize>,
		last: HashMap<String, serde_json::Value>,
	}

	impl Have {
		/// Reads the stream until `done` says it has what it waits for.
		async fn until(&mut self, stream: &mut Lines, done: impl Fn(&Have) -> bool) {
			for _ in 0..80 {
				if done(self) {
					return;
				}
				let data = stream.next_of("data").await.unwrap();
				for (id, s) in data["widgets"].as_object().unwrap().iter().filter(|(_, s)| s.get("lines").is_some()) {
					let have = self.lines.entry(id.clone()).or_default();
					if s.get("reset").is_some() {
						have.clear();
						*self.resets.entry(id.clone()).or_default() += 1;
					}
					have.extend(s["lines"].as_array().unwrap().iter().map(|l| l["text"].as_str().unwrap().to_string()));
					self.last.insert(id.clone(), s.clone());
				}
			}
			panic!("never came; the logs have {:?}", self.lines);
		}

		fn resets(&self, id: &str) -> usize {
			self.resets.get(id).copied().unwrap_or(0)
		}

		fn texts(&self, id: &str) -> Vec<&str> {
			self.lines.get(id).into_iter().flatten().map(String::as_str).collect()
		}
	}

	#[tokio::test]
	async fn a_log_streams_its_journal_as_its_client_filters_it() {
		let (hub, tx) = log_hub();
		let mut lines = Lines::open(&hub, "/api/v1/stream?dashboard=logs&interval=250", "t-monitor").await;
		let id = lines.next().await.unwrap()["stream"].as_str().unwrap().to_string();
		let _ticks = ticking(&hub, tx);
		let change = |body: String| {
			let (hub, path) = (hub.clone(), format!("/api/v1/stream/{id}"));
			async move { call(&hub, "POST", &path, "monitor", &body).await }
		};
		// The lines of its journal that match, once journalctl has printed them; a journalctl each.
		let mut have = Have::default();
		have.until(&mut lines, |h| h.resets("logs/unit") == 1 && h.texts("logs/args").iter().any(|t| t.starts_with("pid "))).await;
		assert_eq!(have.texts("logs/unit"), ["Listening on port 8080", "Slow request: GET /status took 2.1 s", "Request served in 12 ms"]);
		assert!(have.last["logs/unit"].get("note").is_none());
		assert_eq!(hub.journal.followed(), 2);
		let pid: i32 = have.texts("logs/args")[1].strip_prefix("pid ").unwrap().parse().unwrap();
		// Another level, a search, its own back: each anew, at once.
		for (filter, want) in [
			(r#"{"level":"debug"}"#, vec!["Listening on port 8080", "Cache warmed with 120 entries", "Slow request: GET /status took 2.1 s", "Request served in 12 ms"]),
			(r#"{"search":"SLOW"}"#, vec!["Slow request: GET /status took 2.1 s"]),
			(r#"{"level":"warning","search":""}"#, vec!["Slow request: GET /status took 2.1 s"]),
			("null", vec!["Listening on port 8080", "Slow request: GET /status took 2.1 s", "Request served in 12 ms"]),
		] {
			let (status, v) = change(format!(r#"{{"log":{{"logs/unit":{filter}}}}}"#)).await;
			assert_eq!((status, v), (StatusCode::OK, json!({ "ok": true })), "{filter}");
			let resets = have.resets("logs/unit");
			have.until(&mut lines, |h| h.resets("logs/unit") > resets).await;
			assert_eq!(have.texts("logs/unit"), want, "{filter}");
		}
		// What names no log of the dashboard the request leaves the stream on, a level not of the six, a
		// search too long: refused, and none of it applied.
		let long = "x".repeat(limit::LOG_SEARCH_MAX + 1);
		for body in [
			r#"{"log":{"overview/cpu":null}}"#.to_string(),
			r#"{"log":{"stuck/hang":{}}}"#.to_string(),
			r#"{"log":{"logs/unit":{"level":"loud"}}}"#.to_string(),
			format!(r#"{{"log":{{"logs/unit":{{"search":"{long}"}}}}}}"#),
			r#"{"dashboard":"stuck","log":{"logs/unit":{"level":"error"}}}"#.to_string(),
		] {
			let (status, v) = change(body.clone()).await;
			assert_eq!((status, v["error"].as_str(), v["message"].as_str()), (StatusCode::BAD_REQUEST, Some("bad_param"), Some("log")), "{body}");
		}
		assert_eq!(lines.next_of("data").await.unwrap()["dashboard"], "logs");
		// A filter is kept by the widget's id, as an order is.
		assert_eq!(change(r#"{"log":{"logs/unit":{"search":"slow"}}}"#.into()).await.0, StatusCode::OK);
		// Another dashboard, a log of it asked for in the same request: the journals left behind let go
		// of; the one that says nothing holds up neither the stream nor the readings.
		let (status, _) = change(r#"{"dashboard":"stuck","log":{"stuck/hang":{"level":"error"}}}"#.into()).await;
		assert_eq!(status, StatusCode::OK);
		have.until(&mut lines, |h| h.resets("stuck/hang") == 1).await;
		assert_eq!(have.last["stuck/hang"], json!({ "lines": [], "reset": true }));
		assert!(crate::journal::tests::ended(pid).await, "journalctl {pid} left running");
		assert_eq!(hub.journal.followed(), 1);
		for _ in 0..3 {
			assert!(lines.next_of("data").await.unwrap()["widgets"]["stuck/cpu"]["v"].is_number());
		}
		// Back: each log anew, filtered as its client asked, its journalctl started again.
		let (unit, args) = (have.resets("logs/unit"), have.resets("logs/args"));
		assert_eq!(change(r#"{"dashboard":"logs"}"#.into()).await.0, StatusCode::OK);
		have.until(&mut lines, |h| h.resets("logs/unit") > unit && h.resets("logs/args") > args && h.texts("logs/args").len() == 2).await;
		assert_eq!(have.texts("logs/unit"), ["Slow request: GET /status took 2.1 s"]);
		let pid: i32 = have.texts("logs/args")[1].strip_prefix("pid ").unwrap().parse().unwrap();
		// Gone with the stream.
		drop(lines);
		assert!(crate::journal::tests::ended(pid).await, "journalctl {pid} left running");
		for _ in 0..50 {
			if hub.journal.followed() == 0 {
				break;
			}
			tokio::time::sleep(Duration::from_millis(100)).await;
		}
		assert_eq!(hub.journal.followed(), 0);
		remove_test_dir(&hub.dir);
	}

	/// A link's scope changed, its unit's log on an open stream reads the other journal, though the
	/// `ui` is the same.
	#[tokio::test]
	async fn a_log_reads_the_journal_its_links_scope_says() {
		let (hub, tx) = log_hub();
		let mut lines = Lines::open(&hub, "/api/v1/stream?dashboard=logs&interval=250", "t-monitor").await;
		lines.next().await.unwrap();
		let _ticks = ticking(&hub, tx);
		let mut have = Have::default();
		have.until(&mut lines, |h| h.texts("logs/args").len() == 2).await;
		assert!(have.texts("logs/args")[0].starts_with("-u args.service "), "{:?}", have.texts("logs/args"));
		let pid: i32 = have.texts("logs/args")[1].strip_prefix("pid ").unwrap().parse().unwrap();
		hub.set_config(log_settings("user"));
		have.until(&mut lines, |h| h.texts("logs/args").len() == 2 && h.texts("logs/args")[0].starts_with("--user -u args.service ")).await;
		assert!(crate::journal::tests::ended(pid).await, "journalctl {pid} left running");
		drop(lines);
		remove_test_dir(&hub.dir);
	}

	#[tokio::test]
	async fn older_lines_come_of_a_log_in_the_clients_ui_alone() {
		let (hub, _tx) = log_hub();
		let texts = |v: &serde_json::Value| -> Vec<String> { v["lines"].as_array().unwrap().iter().map(|l| l["text"].as_str().unwrap().to_string()).collect() };
		for phone in PHONES {
			let (status, v) = call(&hub, "GET", "/api/v1/log?widget=logs/unit", phone, "").await;
			if role_of(phone) < Role::Monitor {
				assert_eq!((status, v["error"].as_str()), (StatusCode::NOT_FOUND, Some("no_such_widget")), "{phone}: {v}");
				continue;
			}
			assert_eq!((status, &v["widget"], &v["before"]), (StatusCode::OK, &json!("logs/unit"), &json!(null)), "{phone}: {v}");
			assert_eq!(texts(&v), ["Listening on port 8080", "Slow request: GET /status took 2.1 s", "Request served in 12 ms"]);
		}
		let (_, v) = call(&hub, "GET", "/api/v1/log?widget=logs/unit&level=debug&search=CACHE", "monitor", "").await;
		assert_eq!(texts(&v), ["Cache warmed with 120 entries"]);
		// journalctl is asked for the lines before `before`, of the level asked.
		let (_, v) = call(&hub, "GET", "/api/v1/log?widget=logs/args&before=1699999995234567&level=error", "monitor", "").await;
		assert!(texts(&v)[0].ends_with("-r -n 2000 -p 0..3 --until=@1699999995.234566"), "{v}");
		// A parameter missing or not as it should be.
		let long = "x".repeat(limit::LOG_SEARCH_MAX + 1);
		for (query, which) in [
			("".to_string(), "widget"),
			("widget=logs/unit&before=soon".into(), "before"),
			("widget=logs/unit&before=0".into(), "before"),
			("widget=logs/unit&level=loud".into(), "level"),
			(format!("widget=logs/unit&search={long}"), "search"),
		] {
			let (status, v) = call(&hub, "GET", &format!("/api/v1/log?{query}"), "admin", "").await;
			assert_eq!((status, v["error"].as_str(), v["message"].as_str()), (StatusCode::BAD_REQUEST, Some("bad_param"), Some(which)), "{query}");
		}
		// Not a log, or none.
		for widget in ["overview/cpu", "nothing"] {
			let (status, v) = call(&hub, "GET", &format!("/api/v1/log?widget={widget}"), "admin", "").await;
			assert_eq!((status, v["error"].as_str()), (StatusCode::NOT_FOUND, Some("no_such_widget")), "{widget}");
		}
		// journalctl that fails, or takes too long.
		let (status, v) = call(&hub, "GET", "/api/v1/log?widget=pages/broken", "admin", "").await;
		assert_eq!((status, v["error"].as_str(), v["message"].as_str()), (StatusCode::BAD_GATEWAY, Some("failed"), Some("Failed to open the journal.")));
		let (status, v) = call(&hub, "GET", "/api/v1/log?widget=pages/slow", "admin", "").await;
		assert_eq!((status, v["error"].as_str(), v["message"].as_str()), (StatusCode::BAD_GATEWAY, Some("failed"), Some("timed_out")));
		// A snapshot has no lines of a log: they come from here, and from a stream.
		let (status, v) = call(&hub, "GET", "/api/v1/snapshot?dashboard=logs&history=0", "admin", "").await;
		assert_eq!((status, v["widgets"].as_object().map(|w| w.keys().any(|k| k.starts_with("logs/")))), (StatusCode::OK, Some(false)), "{v}");
		assert_eq!(hub.journal.followed(), 0);
		// A client that said it draws no logs has none.
		assert_eq!(call(&hub, "GET", "/api/v1/ui?widgets=value,text", "admin", "").await.0, StatusCode::OK);
		let (status, v) = call(&hub, "GET", "/api/v1/log?widget=logs/unit", "admin", "").await;
		assert_eq!((status, v["error"].as_str()), (StatusCode::NOT_FOUND, Some("no_such_widget")), "{v}");
		remove_test_dir(&hub.dir);
	}

	#[tokio::test]
	async fn a_client_holds_four_streams_and_a_fifth_ends_the_oldest() {
		let (hub, tx) = hub(true);
		let _ticks = ticking(&hub, tx);
		let mut streams = Vec::new();
		for _ in 0..limit::STREAMS_PER_CLIENT {
			let mut s = Lines::open(&hub, "/api/v1/stream?dashboard=control&interval=250", "t-admin").await;
			s.next().await.unwrap();
			streams.push(s);
		}
		// Another client's don't count.
		let mut other = Lines::open(&hub, "/api/v1/stream", "t-operate").await;
		other.next().await.unwrap();
		let mut fifth = Lines::open(&hub, "/api/v1/stream", "t-admin").await;
		fifth.next().await.unwrap();
		while streams[0].next().await.is_some() {}
		assert_eq!(streams[1].next_of("data").await.unwrap()["dashboard"], "control");
		assert!(other.next_of("data").await.is_some() && fifth.next_of("data").await.is_some());
		assert_eq!(hub.streams.lock().unwrap().len(), limit::STREAMS_PER_CLIENT + 1);
		remove_test_dir(&hub.dir);
	}

	#[tokio::test]
	async fn a_dashboard_comes_at_once_and_what_isnt_read_yet_follows() {
		let (hub, tx) = hub(true);
		// The CPU's page, and which of its widgets show the processes.
		let ui = call(&hub, "GET", "/api/v1/ui", "admin", "").await.1;
		let cpu = ui["dashboards"].as_array().unwrap().iter().find(|d| d["id"] == "cpu").unwrap().clone();
		fn ids(ws: &serde_json::Value, out: &mut Vec<(String, bool)>) {
			for w in ws.as_array().into_iter().flatten() {
				out.push((w["id"].as_str().unwrap().to_string(), w["source"] == "processes"));
				ids(&w["widgets"], out);
			}
		}
		let mut all = Vec::new();
		ids(&cpu["widgets"], &mut all);
		let procs: Vec<&str> = all.iter().filter(|(_, p)| *p).map(|(id, _)| id.as_str()).collect();
		assert!(!procs.is_empty(), "{cpu}");
		// Readings made before anyone looked at processes, then one with them.
		let reading = |seq: u64, processes: bool| {
			let mut f = frame(&hub.config(), seq);
			f.read.processes = processes;
			Arc::new(f)
		};
		tx.send_replace(reading(2, false));
		let mut lines = Lines::open(&hub, "/api/v1/stream?dashboard=cpu&interval=5000", "t-admin").await;
		lines.next().await.unwrap();
		// At once, with no reading in between: everything but what shows the processes.
		let first = lines.next().await.unwrap();
		assert_eq!((first["type"].as_str(), first["dashboard"].as_str()), (Some("data"), Some("cpu")));
		assert!(first["history"].is_object());
		let widgets = first["widgets"].as_object().unwrap();
		assert!(procs.iter().all(|id| !widgets.contains_key(*id)), "{first}");
		assert!(all.iter().filter(|(_, p)| !p).any(|(id, _)| widgets.contains_key(id)) && widgets.contains_key("header/os"), "{first}");
		assert!(hub.wanted().is_some_and(|w| w.processes));
		// Another reading still without them: nothing before the interval.
		tx.send_replace(reading(3, false));
		assert!(tokio::time::timeout(Duration::from_millis(300), lines.0.next()).await.is_err());
		// The first with them: a line at once, with them.
		tx.send_replace(reading(4, true));
		let next = lines.next().await.unwrap();
		assert!(procs.iter().all(|id| next["widgets"].get(*id).is_some()) && next.get("history").is_none(), "{next}");
		// Then at the interval again.
		tx.send_replace(reading(5, true));
		assert!(tokio::time::timeout(Duration::from_millis(300), lines.0.next()).await.is_err());
		remove_test_dir(&hub.dir);
	}

	#[tokio::test]
	async fn a_phone_that_opens_stream_after_stream_gets_a_first_line_at_once_now_and_then() {
		let (hub, tx) = hub(true);
		let mut first = Lines::open(&hub, "/api/v1/stream?interval=2000", "t-admin").await;
		first.next().await.unwrap();
		assert!(first.next().await.unwrap()["history"].is_object());
		// Another at once after: its first line with the next reading.
		let mut second = Lines::open(&hub, "/api/v1/stream?interval=2000", "t-admin").await;
		second.next().await.unwrap();
		assert!(tokio::time::timeout(Duration::from_millis(300), second.0.next()).await.is_err());
		tick(&hub, &tx);
		assert!(second.next().await.unwrap()["history"].is_object());
		// Another phone's isn't held up.
		let mut other = Lines::open(&hub, "/api/v1/stream?interval=2000", "t-operate").await;
		other.next().await.unwrap();
		assert_eq!(other.next().await.unwrap()["type"], "data");
		remove_test_dir(&hub.dir);
	}

	#[tokio::test]
	async fn a_change_goes_out_at_once_at_most_once_a_half_interval() {
		let (hub, tx) = hub(true);
		let mut lines = Lines::open(&hub, "/api/v1/stream?interval=2000", "t-admin").await;
		let id = lines.next().await.unwrap()["stream"].as_str().unwrap().to_string();
		// The stream's task looks at the readings before the next one comes.
		tokio::time::sleep(Duration::from_millis(50)).await;
		tick(&hub, &tx);
		assert_eq!(lines.next_of("data").await.unwrap()["dashboard"], "overview");
		let change = |dashboard: &str| {
			let (hub, path, body) = (hub.clone(), format!("/api/v1/stream/{id}"), format!(r#"{{"dashboard":"{dashboard}"}}"#));
			async move { call(&hub, "POST", &path, "admin", &body).await.0 }
		};
		// At once, with no reading in between.
		assert_eq!(change("control").await, StatusCode::OK);
		let now = lines.next().await.unwrap();
		assert_eq!((now["type"].as_str(), now["dashboard"].as_str()), (Some("data"), Some("control")));
		assert!(now["history"].is_object());
		// Again within half the interval: with the next reading, not at once.
		assert_eq!(change("overview").await, StatusCode::OK);
		assert!(tokio::time::timeout(Duration::from_millis(300), lines.0.next()).await.is_err());
		tick(&hub, &tx);
		assert_eq!(lines.next_of("data").await.unwrap()["dashboard"], "overview");
		remove_test_dir(&hub.dir);
	}

	#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
	async fn a_client_that_keeps_changing_dashboards_gets_a_line_a_reading_at_most() {
		let (hub, tx) = hub(true);
		let _ticks = ticking(&hub, tx);
		let mut lines = Lines::open(&hub, "/api/v1/stream?interval=1000", "t-admin").await;
		let id = lines.next().await.unwrap()["stream"].as_str().unwrap().to_string();
		lines.next_of("data").await.unwrap();
		let reader = tokio::spawn(async move {
			let (mut with_history, t0) = (0, Instant::now());
			while t0.elapsed() < Duration::from_millis(1500) {
				if let Ok(Some(chunk)) = tokio::time::timeout(Duration::from_millis(200), lines.0.next()).await {
					let l: serde_json::Value = serde_json::from_slice(&chunk.unwrap()).unwrap();
					with_history += l["history"].is_object() as u32;
				}
			}
			with_history
		});
		// A change every few milliseconds for a second: about 200 of them.
		let t0 = Instant::now();
		let mut changes = 0;
		while t0.elapsed() < Duration::from_secs(1) {
			let dashboard = if changes % 2 == 0 { "control" } else { "overview" };
			let (status, _) = call(&hub, "POST", &format!("/api/v1/stream/{id}"), "admin", &format!(r#"{{"dashboard":"{dashboard}"}}"#)).await;
			assert_eq!(status, StatusCode::OK);
			changes += 1;
			tokio::time::sleep(Duration::from_millis(5)).await;
		}
		let with_history = reader.await.unwrap();
		// A reading every 100 ms, and a line at once every half second at most.
		assert!(changes > 50 && (2..=20).contains(&with_history), "{changes} changes, {with_history} lines with history");
		remove_test_dir(&hub.dir);
	}

	#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
	async fn a_stream_its_client_doesnt_read_holds_one_change_and_still_ends() {
		let (hub, tx) = hub(true);
		let _ticks = ticking(&hub, tx);
		// Opened and never read: its task is held up once its lines fill what waits to be sent, a
		// line every 300 ms here.
		let mut stalled = Lines::open(&hub, "/api/v1/stream?interval=250", "t-admin").await;
		let id = stalled.next().await.unwrap()["stream"].as_str().unwrap().to_string();
		tokio::time::sleep(Duration::from_millis(2000)).await;
		let path = format!("/api/v1/stream/{id}");
		for i in 0..10_000 {
			let body = if i % 2 == 0 { r#"{"dashboard":"control","interval":1000}"# } else { r#"{"dashboard":"overview","interval":2000,"sort":{"processes/table":"mem"}}"# };
			assert_eq!(call(&hub, "POST", &path, "admin", body).await.0, StatusCode::OK);
		}
		// However many, one change waits: the last of each key.
		let waiting = hub.streams.lock().unwrap()[&id].waiting();
		let last = stream::Change { dashboard: Some("overview".into()), interval: Some(2000), sort: [("processes/table".to_string(), Some("mem".to_string()))].into(), log: Default::default() };
		assert_eq!(waiting, Some(last));
		// A fifth stream of the phone's ends it, held up as it is: what it needed read no longer is.
		let mut others = Vec::new();
		for _ in 0..limit::STREAMS_PER_CLIENT {
			let mut s = Lines::open(&hub, "/api/v1/stream", "t-admin").await;
			s.next().await.unwrap();
			others.push(s);
		}
		for _ in 0..100 {
			if hub.watchers() == limit::STREAMS_PER_CLIENT {
				break;
			}
			tokio::time::sleep(Duration::from_millis(20)).await;
		}
		assert_eq!(hub.watchers(), limit::STREAMS_PER_CLIENT);
		while stalled.next().await.is_some() {}
		assert_eq!(call(&hub, "POST", &path, "admin", "{}").await.1["error"], "no_such_stream");
		remove_test_dir(&hub.dir);
	}

	#[tokio::test]
	async fn a_dashboard_gone_from_the_settings_gives_way_to_the_first_tab() {
		let (hub, tx) = hub(true);
		let config = |extra: &str| {
			let text = format!("control = true\n{SETTINGS}\n{extra}");
			crate::settings::read_over_defaults(&[crate::settings::Source::new("test.toml", text)]).unwrap()
		};
		let mine = "[dashboards.mine]\ntitle = \"Mine\"\n[[dashboards.mine.widgets]]\ntype = \"value\"\nvalue = \"cpu.usage\"\n";
		hub.set_config(config(&format!("{mine}[profiles.default]\ndashboards = [\"mine\", \"overview\"]\n")));
		// One it doesn't get is the first tab.
		let mut lines = Lines::open(&hub, "/api/v1/stream?dashboard=nothing", "t-admin").await;
		lines.next().await.unwrap();
		let _ticks = ticking(&hub, tx);
		assert_eq!(lines.next_of("data").await.unwrap()["dashboard"], "mine");
		// New settings without the dashboard on screen: `ui`, then the first tab, from scratch.
		hub.set_config(config(""));
		lines.next_of("ui").await.unwrap();
		let after = lines.next_of("data").await.unwrap();
		assert_eq!(after["dashboard"], "overview");
		assert!(after["history"].is_object());
		remove_test_dir(&hub.dir);
	}

	#[tokio::test]
	async fn a_header_changed_comes_with_its_history_as_the_dashboard_shown_does() {
		let (hub, tx) = hub(true);
		let config = |header: &str| {
			let text = format!("control = true\n{SETTINGS}\n[dashboards.top]\ntitle = \"Top\"\n[[dashboards.top.widgets]]\n{header}\n[profiles.default]\nheader = \"top\"\n");
			crate::settings::read_over_defaults(&[crate::settings::Source::new("test.toml", text)]).unwrap()
		};
		hub.set_config(config("id = \"load\"\ntype = \"value\"\nvalue = \"cpu.usage\""));
		let mut lines = Lines::open(&hub, "/api/v1/stream?dashboard=overview", "t-admin").await;
		lines.next().await.unwrap();
		let _ticks = ticking(&hub, tx);
		assert!(lines.next_of("data").await.unwrap()["history"].is_object());
		hub.set_config(config("id = \"load\"\ntype = \"graph\"\nvalues = [\"cpu.usage\"]"));
		lines.next_of("ui").await.unwrap();
		let after = lines.next_of("data").await.unwrap();
		assert_eq!(after["dashboard"], "overview");
		assert!(after["history"]["top/load"].is_object(), "{after}");
		remove_test_dir(&hub.dir);
	}

	/// A phone's attempt at pairing from 192.0.2.7, answered on a task of its own: it may wait.
	fn pair_from(hub: &Arc<Hub>, code: &str, device: &str) -> tokio::task::JoinHandle<(StatusCode, serde_json::Value)> {
		pair_again(hub, code, device, None)
	}

	/// `pair_from` by a phone that says it is the entry `previous`, with that token.
	fn pair_again(hub: &Arc<Hub>, code: &str, device: &str, previous: Option<(&str, &str)>) -> tokio::task::JoinHandle<(StatusCode, serde_json::Value)> {
		let mut body = serde_json::json!({ "code": code, "device": device });
		if let Some((id, token)) = previous {
			body["previous"] = serde_json::json!({ "client_id": id, "token": token });
		}
		let (hub, body) = (hub.clone(), body.to_string());
		tokio::spawn(async move {
			let req = axum::http::Request::builder()
				.method(Method::POST)
				.uri("/api/v1/pair")
				.header(header::CONTENT_TYPE, "application/json")
				.extension(ConnectInfo(SocketAddr::from(([192, 0, 2, 7], 50000))))
				.body(Body::from(body))
				.unwrap();
			let resp = router(hub).oneshot(req).await.unwrap();
			let status = resp.status();
			let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap();
			(status, serde_json::from_slice(&bytes).unwrap_or_default())
		})
	}

	/// The phone waiting with the pending code, once there is one.
	async fn asked(dir: &std::path::Path) -> store::Ask {
		let wait = async {
			loop {
				if let Some(a) = store::read_pairing(dir).and_then(|p| p.ask) {
					return a;
				}
				tokio::time::sleep(Duration::from_millis(50)).await;
			}
		};
		tokio::time::timeout(Duration::from_secs(5), wait).await.expect("the phone's request in time")
	}

	#[tokio::test]
	async fn a_code_that_asks_no_one_lets_one_phone_in() {
		// G140: `elamond pair --yes`: two phones with the right code at once were both let in by it.
		let (hub, _tx) = hub(false);
		let before = store::load_clients_in(&hub.dir).unwrap().len();
		let p = store::new_pairing(&hub.dir, Role::Monitor, None, false).unwrap();
		let both: Vec<_> = (0..4).map(|i| pair_from(&hub, &p.code, &format!("Phone {i}"))).collect();
		let mut ok = 0;
		for h in both {
			let (status, v) = h.await.unwrap();
			match status {
				StatusCode::OK => ok += 1,
				_ => assert_eq!(v["error"], "no_pairing", "{status} {v}"),
			}
		}
		assert_eq!((ok, store::load_clients_in(&hub.dir).unwrap().len()), (1, before + 1));
		assert!(store::read_pairing(&hub.dir).is_none());
		remove_test_dir(&hub.dir);
	}

	#[tokio::test]
	async fn a_code_waiting_for_its_answer_stays_good_meanwhile() {
		// G141: a code given near its end still shows its request while the phone waits for the
		// answer (the page reads it by `load_pairing`, which hides a code past its time).
		let (hub, _tx) = hub(false);
		let _held = store::hold_pairing(&hub.dir, Duration::ZERO).unwrap().unwrap();
		let mut p = store::new_pairing(&hub.dir, Role::Monitor, None, true).unwrap();
		p.expires = store::now() + 2;
		store::save_pairing(&hub.dir, &p).unwrap();
		let waiting = pair_from(&hub, &p.code, "Late");
		let ask = asked(&hub.dir).await;
		assert!(store::load_pairing(&hub.dir).is_some_and(|q| q.expires >= store::now() + timeout::PAIR_APPROVAL_SECS));
		store::answer_pairing(&hub.dir, &p.code, &ask.id, true, None).unwrap();
		assert_eq!(waiting.await.unwrap().0, StatusCode::OK);
		remove_test_dir(&hub.dir);
	}

	#[tokio::test]
	async fn a_phone_with_the_right_code_waits_to_be_let_in() {
		let (hub, _tx) = hub(false);
		let declined = (StatusCode::FORBIDDEN, Some("pair_declined"));
		let paired = |hub: &Arc<Hub>, name: &str| store::load_clients_in(&hub.dir).unwrap().into_iter().find(|c| c.name == name);
		// `elamond pair` is there to answer while this is held.
		let held = store::hold_pairing(&hub.dir, Duration::ZERO).unwrap().unwrap();

		// Turned away: nothing added, the code gone.
		let p = store::new_pairing(&hub.dir, Role::Monitor, None, true).unwrap();
		let waiting = pair_from(&hub, &p.code, "Stranger\u{202e}");
		let ask = asked(&hub.dir).await;
		assert_eq!((ask.name.as_str(), ask.address.as_str(), ask.allow), ("Stranger", "192.0.2.7", None));
		// Meanwhile the code is spoken for, even the right one.
		let (status, v) = pair_from(&hub, &p.code, "Another").await.unwrap();
		assert_eq!((status, v["error"].as_str()), (StatusCode::FORBIDDEN, Some("no_pairing")));
		store::answer_pairing(&hub.dir, &p.code, &ask.id, false, None).unwrap();
		let (status, v) = waiting.await.unwrap();
		assert_eq!((status, v["error"].as_str()), declined);
		assert!(store::read_pairing(&hub.dir).is_none() && paired(&hub, "Stranger").is_none());

		// Let in, with the code's role.
		let p = store::new_pairing(&hub.dir, Role::Monitor, None, true).unwrap();
		let waiting = pair_from(&hub, &p.code, "Mine");
		let ask = asked(&hub.dir).await;
		store::answer_pairing(&hub.dir, &p.code, &ask.id, true, None).unwrap();
		let (status, v) = waiting.await.unwrap();
		// A profile of its own, which the settings have at once.
		assert_eq!((status, v["role"].as_str(), v["profile"].as_str()), (StatusCode::OK, Some("monitor"), Some("mine")), "{v}");
		assert_eq!(hub.config().profiles["mine"].base.as_deref(), Some("default"));
		assert_eq!(paired(&hub, "Mine").unwrap().role, Role::Monitor);
		assert!(store::read_pairing(&hub.dir).is_none());

		// With no one at `elamond pair` to answer, turned away.
		drop(held);
		let p = store::new_pairing(&hub.dir, Role::Admin, None, true).unwrap();
		let (status, v) = pair_from(&hub, &p.code, "Nobody asked").await.unwrap();
		assert_eq!((status, v["error"].as_str()), declined);
		assert!(paired(&hub, "Nobody asked").is_none() && store::read_pairing(&hub.dir).is_none());

		// `elamond pair --yes`: at once.
		let p = store::new_pairing(&hub.dir, Role::Glance, Some("owner"), false).unwrap();
		let (status, v) = pair_from(&hub, &p.code, "Scripted").await.unwrap();
		assert_eq!((status, v["role"].as_str(), v["profile"].as_str()), (StatusCode::OK, Some("glance"), Some("scripted")), "{v}");
		assert_eq!(paired(&hub, "Scripted").unwrap().profile.as_deref(), Some("scripted"));
		assert_eq!(hub.config().profiles["scripted"].base.as_deref(), Some("owner"));

		// No code, or a body far bigger than a code and a name.
		let (status, v) = pair_from(&hub, "123456", "Late").await.unwrap();
		assert_eq!((status, v["error"].as_str()), (StatusCode::FORBIDDEN, Some("no_pairing")));
		store::new_pairing(&hub.dir, Role::Glance, Some("owner"), false).unwrap();
		let (status, _) = pair_from(&hub, "123456", &"x".repeat(limit::BODY_MAX)).await.unwrap();
		assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
		remove_test_dir(&hub.dir);
	}

	/// What phones.toml holds now.
	fn phones_toml(hub: &Hub) -> String {
		std::fs::read_to_string(crate::phones::path(&hub.place)).unwrap_or_default()
	}

	#[tokio::test]
	async fn a_phone_that_pairs_again_keeps_its_profile_and_replaces_its_entry() {
		let (hub, _tx) = hub(false);
		let held = store::hold_pairing(&hub.dir, Duration::ZERO).unwrap().unwrap();
		let entry = |hub: &Arc<Hub>, id: &str| store::load_clients_in(&hub.dir).unwrap().into_iter().find(|c| c.id == id);
		// Paired with --yes and --profile owner: its own table, using owner.
		let p = store::new_pairing(&hub.dir, Role::Admin, Some("owner"), false).unwrap();
		let (_, first) = pair_from(&hub, &p.code, "Pixel 9").await.unwrap();
		let (id, token) = (first["client_id"].as_str().unwrap().to_string(), first["token"].as_str().unwrap().to_string());
		assert_eq!(first["profile"].as_str(), Some("pixel-9"));
		// Its owner gave it another profile since: that stays as well.
		{
			let _lock = store::lock_clients(&hub.dir).unwrap();
			let mut list = store::load_clients_in(&hub.dir).unwrap();
			list.iter_mut().find(|c| c.id == id).unwrap().profile = Some("owner".into());
			store::save_clients_in(&hub.dir, &list).unwrap();
		}

		// Again, from a new pairing link, as the same phone: the person is told, and the new entry
		// takes the old one's profiles, the old one unpaired in the same write.
		let p = store::new_pairing(&hub.dir, Role::Monitor, None, true).unwrap();
		let waiting = pair_again(&hub, &p.code, "Pixel 9", Some((&id, &token)));
		let ask = asked(&hub.dir).await;
		assert_eq!(ask.replaces, Some(store::Replaces { id: id.clone(), name: "Pixel 9".into(), profile: Some("pixel-9".into()) }));
		assert_eq!(ask.offer, None);
		store::answer_pairing(&hub.dir, &p.code, &ask.id, true, None).unwrap();
		let (status, again) = waiting.await.unwrap();
		assert_eq!((status, again["profile"].as_str(), again["role"].as_str()), (StatusCode::OK, Some("pixel-9"), Some("monitor")), "{again}");
		let new_id = again["client_id"].as_str().unwrap().to_string();
		let new = entry(&hub, &new_id).unwrap();
		assert_eq!((new.own_profile.as_deref(), new.profile.as_deref()), (Some("pixel-9"), Some("owner")));
		assert!(entry(&hub, &id).is_none(), "the old entry is unpaired");
		assert_eq!(call_as(&hub, "GET", "/api/v1/ui", &token, "").await.0, StatusCode::UNAUTHORIZED);
		let text = phones_toml(&hub);
		assert!(text.contains(&format!(", paired {} ({new_id})\n[profiles.pixel-9]", store::format_date(store::now()))) && !text.contains(&id), "{text}");

		// A previous whose token isn't its own, or of an entry not paired: nothing taken, nothing
		// unpaired, a table of its own as for any phone.
		let new_token = again["token"].as_str().unwrap().to_string();
		for previous in [(new_id.as_str(), "not-its-token"), ("ffffffff", new_token.as_str()), (new_id.as_str(), "t-admin")] {
			let p = store::new_pairing(&hub.dir, Role::Glance, None, false).unwrap();
			let (status, v) = pair_again(&hub, &p.code, "Pixel 9", Some(previous)).await.unwrap();
			assert_eq!(status, StatusCode::OK, "{v}");
			assert!(v["profile"].as_str().unwrap().starts_with("pixel-9-"), "{v}");
			assert!(entry(&hub, &new_id).is_some(), "{previous:?}");
		}
		assert_eq!(call_as(&hub, "GET", "/api/v1/ui", &new_token, "").await.0, StatusCode::OK);

		drop(held);
		remove_test_dir(&hub.dir);
	}

	#[tokio::test]
	async fn a_profile_left_by_a_phone_of_the_name_is_given_only_when_the_person_says_so() {
		let (hub, _tx) = hub(false);
		let held = store::hold_pairing(&hub.dir, Duration::ZERO).unwrap().unwrap();
		// A phone paired, given a look of its own, and unpaired: its table stays, offered by name.
		let p = store::new_pairing(&hub.dir, Role::Admin, None, false).unwrap();
		let (_, v) = pair_from(&hub, &p.code, "Pixel 9").await.unwrap();
		let gone = v["client_id"].as_str().unwrap().to_string();
		let path = crate::phones::path(&hub.place);
		std::fs::write(&path, phones_toml(&hub).replace("name = \"Pixel 9\"\n", "name = \"Pixel 9\"\ntheme = \"dark\"\n")).unwrap();
		{
			let _lock = store::lock_clients(&hub.dir).unwrap();
			let mut list = store::load_clients_in(&hub.dir).unwrap();
			let c = list.iter().find(|c| c.id == gone).unwrap().clone();
			list.retain(|c| c.id != gone);
			store::save_clients_in(&hub.dir, &list).unwrap();
			assert!(crate::phones::release(&hub.place, &c, &list, store::now(), false).unwrap().contains("stays"));
		}

		// --yes gives it none by name.
		let p = store::new_pairing(&hub.dir, Role::Admin, None, false).unwrap();
		let (_, v) = pair_from(&hub, &p.code, "Pixel 9").await.unwrap();
		assert_eq!(v["profile"].as_str(), Some("pixel-9-2"));
		// Asked and refused: a table of its own.
		let p = store::new_pairing(&hub.dir, Role::Admin, None, true).unwrap();
		let waiting = pair_from(&hub, &p.code, "pixel 9");
		let ask = asked(&hub.dir).await;
		assert_eq!((ask.offer.as_deref(), ask.replaces.is_none()), (Some("pixel-9"), true));
		store::answer_pairing(&hub.dir, &p.code, &ask.id, true, Some(false)).unwrap();
		assert_eq!(waiting.await.unwrap().1["profile"].as_str(), Some("pixel-9-3"));
		// Asked and given: that table, as it is.
		let p = store::new_pairing(&hub.dir, Role::Admin, None, true).unwrap();
		let waiting = pair_from(&hub, &p.code, "Pixel 9");
		let ask = asked(&hub.dir).await;
		assert_eq!(ask.offer.as_deref(), Some("pixel-9"));
		store::answer_pairing(&hub.dir, &p.code, &ask.id, true, Some(true)).unwrap();
		let (status, v) = waiting.await.unwrap();
		assert_eq!((status, v["profile"].as_str()), (StatusCode::OK, Some("pixel-9")), "{v}");
		let (_, doc) = call_as(&hub, "GET", "/api/v1/ui", v["token"].as_str().unwrap(), "").await;
		assert_eq!((doc["profile"]["id"].as_str(), doc["profile"]["theme"].as_str()), (Some("pixel-9"), Some("dark")));
		assert_eq!(doc["profile"]["source"]["file"].as_str(), Some("elamond.d/phones.toml"));
		drop(held);
		remove_test_dir(&hub.dir);
	}

	#[tokio::test]
	async fn a_phones_toml_that_is_a_link_is_left_alone_and_the_phone_pairs_without_a_table() {
		let (hub, _tx) = hub(false);
		let elsewhere = hub.dir.join("elsewhere.toml");
		std::fs::write(&elsewhere, "# not the service's\n").unwrap();
		std::fs::create_dir_all(hub.place.dropins()).unwrap();
		std::os::unix::fs::symlink(&elsewhere, crate::phones::path(&hub.place)).unwrap();
		let p = store::new_pairing(&hub.dir, Role::Admin, Some("owner"), false).unwrap();
		let (status, v) = pair_from(&hub, &p.code, "Pixel 9").await.unwrap();
		assert_eq!((status, v["profile"].as_str()), (StatusCode::OK, Some("owner")), "{v}");
		let c = store::load_clients_in(&hub.dir).unwrap().into_iter().find(|c| c.name == "Pixel 9").unwrap();
		assert_eq!((c.profile.as_deref(), c.own_profile), (Some("owner"), None));
		assert_eq!(std::fs::read_to_string(&elsewhere).unwrap(), "# not the service's\n");
		remove_test_dir(&hub.dir);
	}

	#[tokio::test]
	async fn hello_tells_a_stranger_which_service_it_is_and_no_more() {
		let (hub, _tx) = hub(true);
		let req = axum::http::Request::builder().uri("/api/v1/hello").body(Body::empty()).unwrap();
		let resp = router(hub.clone()).oneshot(req).await.unwrap();
		assert_eq!(resp.status(), StatusCode::OK);
		let v: serde_json::Value = serde_json::from_slice(&axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap()).unwrap();
		let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
		assert_eq!(keys, ["api", "app", "id", "min_app", "name", "version", "widgets"], "{v}");
		// What the computer can do, control among it, a paired phone learns in `ui`.
		assert_eq!(call(&hub, "GET", "/api/v1/ui", "glance", "").await.1["service"]["features"], serde_json::json!(["control", "processes"]));
		hub.set_config(settings(false));
		assert_eq!(call(&hub, "GET", "/api/v1/ui", "glance", "").await.1["service"]["features"], serde_json::json!(["processes"]));
		remove_test_dir(&hub.dir);
	}

	#[test]
	fn durations_are_told_in_words() {
		assert_eq!(duration_words(Duration::from_secs(45)), "45 s");
		assert_eq!(duration_words(Duration::from_secs(200)), "3 min 20 s");
		assert_eq!(duration_words(Duration::from_secs(7500)), "2 h 5 min");
	}
}
