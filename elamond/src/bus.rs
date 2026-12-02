//! D-Bus: logind for power, systemd for units, power-profiles-daemon, MPRIS players.
//!
//! elamond runs as a user service outside any login session, so polkit treats it as
//! "inactive": power actions, profile switching and system units come back as
//! "challenge" unless a polkit rule allows them (the NixOS module can add one).

use std::collections::HashMap;
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde::Serialize;
use zbus::proxy::{Builder, CacheProperties};
use zbus::zvariant::{OwnedObjectPath, OwnedValue};
use zbus::{Connection, Proxy};

use crate::consts::{limit, protocol, timeout};
use crate::errors::{reason, ErrorCode};

/// The two buses, each connected on first use and again after its connection broke.
pub struct Bus {
	system: Link,
	session: Link,
	/// Players that didn't answer in time, and when: not asked again for a while (G164).
	slow: Mutex<HashMap<String, Instant>>,
}

struct Link {
	name: &'static str,
	/// What a call answers while there is no connection.
	unavailable: &'static str,
	state: Mutex<LinkState>,
}

#[derive(Default)]
struct LinkState {
	conn: Option<Connection>,
	/// After a failed attempt, no new one before this; the wait doubles each time.
	retry_at: Option<Instant>,
	wait: Duration,
}

impl Link {
	fn new(name: &'static str, unavailable: &'static str) -> Self {
		Link { name, unavailable, state: Mutex::new(LinkState::default()) }
	}

	fn state(&self) -> std::sync::MutexGuard<'_, LinkState> {
		self.state.lock().unwrap_or_else(PoisonError::into_inner)
	}
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scope {
	User,
	System,
}

impl Scope {
	pub fn parse(s: Option<&str>) -> Scope {
		if s == Some("system") { Scope::System } else { Scope::User }
	}
}

#[derive(Serialize, Clone, Debug)]
pub struct PowerCaps {
	/// logind's answers: "yes", "challenge" (needs a password), "no" or "na".
	pub poweroff: String,
	pub reboot: String,
	pub suspend: String,
	pub lock: bool,
}

/// What the app sees when logind can't be asked (control off, or no answer).
impl Default for PowerCaps {
	fn default() -> Self {
		PowerCaps { poweroff: "na".into(), reboot: "na".into(), suspend: "na".into(), lock: false }
	}
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct Profiles {
	pub active: String,
	pub available: Vec<String>,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct Player {
	/// The bus name, which also identifies the player in requests.
	pub id: String,
	pub name: String,
	/// "Playing", "Paused" or "Stopped".
	pub status: String,
	pub title: Option<String>,
	pub artist: Option<String>,
	pub album: Option<String>,
	/// Microseconds.
	pub length: Option<i64>,
	pub position: Option<i64>,
	pub volume: Option<f64>,
	pub has_art: bool,
	pub can_next: bool,
	pub can_previous: bool,
	pub can_play: bool,
	pub can_pause: bool,
	pub can_seek: bool,
	#[serde(skip)]
	pub art_url: Option<String>,
	#[serde(skip)]
	pub track: Option<OwnedObjectPath>,
}

fn err(e: impl std::fmt::Display) -> String {
	let s = e.to_string();
	// polkit's refusal reads like an internal error otherwise.
	if s.contains("Interactive authentication required") || s.contains("AccessDenied") || s.contains("not authorized") {
		ErrorCode::NotPermitted.as_str().into()
	} else {
		s
	}
}

/// A player's bus name, checked before it goes anywhere near the bus or the log.
pub fn is_player(id: &str) -> bool {
	id.strip_prefix(protocol::MPRIS_PREFIX)
		.is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)))
}

impl Bus {
	pub fn new() -> Self {
		Bus { system: Link::new("system", reason::NO_SYSTEM_BUS), session: Link::new("session", reason::NO_SESSION_BUS), slow: Mutex::new(HashMap::new()) }
	}

	fn link(&self, scope: Scope) -> &Link {
		match scope {
			Scope::User => &self.session,
			Scope::System => &self.system,
		}
	}

	/// The scope's connection, made now if there is none. Every method call on it gives up
	/// after `timeout::CALL`.
	async fn conn(&self, scope: Scope) -> Result<Connection, String> {
		let link = self.link(scope);
		{
			let s = link.state();
			if let Some(c) = &s.conn {
				return Ok(c.clone());
			}
			if s.retry_at.is_some_and(|t| Instant::now() < t) {
				return Err(link.unavailable.into());
			}
		}
		let made = tokio::time::timeout(timeout::CALL, async {
			let builder = match scope {
				Scope::User => zbus::connection::Builder::session()?,
				Scope::System => zbus::connection::Builder::system()?,
			};
			builder.method_timeout(timeout::CALL).build().await
		})
		.await;
		let mut s = link.state();
		match made {
			Ok(Ok(c)) => {
				if !s.wait.is_zero() {
					eprintln!("{} bus: connected", link.name);
				}
				*s = LinkState { conn: Some(c.clone()), ..Default::default() };
				Ok(c)
			}
			failed => {
				let why = match failed {
					Ok(Err(e)) => e.to_string(),
					_ => reason::TIMED_OUT.into(),
				};
				s.wait = (s.wait * 2).clamp(timeout::BUS_RETRY_MIN, timeout::BUS_RETRY_MAX);
				s.retry_at = Some(Instant::now() + s.wait);
				eprintln!("{} bus: {why}; trying again in {} s", link.name, s.wait.as_secs());
				Err(link.unavailable.into())
			}
		}
	}

	/// Turns a failed call into the text the app gets. A connection that broke (the bus
	/// restarted, say) is dropped, so the next call makes a new one.
	fn failed(&self, scope: Scope, e: zbus::Error) -> String {
		if let zbus::Error::InputOutput(io) = &e
			&& io.kind() != std::io::ErrorKind::TimedOut
		{
			let link = self.link(scope);
			if link.state().conn.take().is_some() {
				eprintln!("{} bus: {e}; connecting again", link.name);
			}
		}
		err(e)
	}

	async fn proxy<'a>(conn: &Connection, dest: &'a str, path: &'a str, iface: &'a str) -> Result<Proxy<'a>, String> {
		Builder::new(conn)
			.destination(dest)
			.map_err(err)?
			.path(path)
			.map_err(err)?
			.interface(iface)
			.map_err(err)?
			.cache_properties(CacheProperties::No)
			.build()
			.await
			.map_err(err)
	}

	async fn logind(&self) -> Result<Proxy<'static>, String> {
		let c = self.conn(Scope::System).await?;
		Self::proxy(&c, "org.freedesktop.login1", "/org/freedesktop/login1", "org.freedesktop.login1.Manager").await
	}

	// ---- power ------------------------------------------------------------

	pub async fn power_caps(&self) -> PowerCaps {
		let run = async {
			let p = self.logind().await?;
			let ask = |m: &'static str| {
				let p = p.clone();
				async move {
					match p.call::<_, _, String>(m, &()).await {
						Ok(answer) => answer,
						Err(e) => {
							self.failed(Scope::System, e);
							"na".into()
						}
					}
				}
			};
			Ok::<_, String>(PowerCaps {
				poweroff: ask("CanPowerOff").await,
				reboot: ask("CanReboot").await,
				suspend: ask("CanSuspend").await,
				lock: !self.own_sessions().await.unwrap_or_default().is_empty(),
			})
		};
		tokio::time::timeout(timeout::CALL, run).await.ok().and_then(Result::ok).unwrap_or_default()
	}

	/// The logind method behind each power action the app may ask for.
	pub fn power_method(action: &str) -> Option<&'static str> {
		Some(match action {
			"poweroff" => "PowerOff",
			"reboot" => "Reboot",
			"suspend" => "Suspend",
			"lock" => "Lock",
			_ => return None,
		})
	}

	pub async fn power(&self, action: &str) -> Result<(), String> {
		let method = Self::power_method(action).ok_or(reason::UNKNOWN_ACTION)?;
		if method == "Lock" {
			return self.lock().await;
		}
		let p = self.logind().await?;
		// false: don't ask for a password interactively; there's nobody to ask.
		p.call::<_, _, ()>(method, &(false,)).await.map_err(|e| self.failed(Scope::System, e))
	}

	/// The paths of this user's login sessions.
	async fn own_sessions(&self) -> Result<Vec<OwnedObjectPath>, String> {
		let uid = std::fs::metadata("/proc/self").map(|m| m.uid()).map_err(err)?;
		let p = self.logind().await?;
		let sessions: Vec<(String, u32, String, String, OwnedObjectPath)> =
			p.call("ListSessions", &()).await.map_err(|e| self.failed(Scope::System, e))?;
		Ok(sessions.into_iter().filter(|s| s.1 == uid).map(|s| s.4).collect())
	}

	/// Sets a backlight's brightness through logind, which lets the user of a session with a seat do
	/// it: on the user's graphical session (its `Display`), else the first of theirs logind takes it
	/// for. The service runs outside any session; logind looks at the caller's user only.
	pub async fn set_brightness(&self, subsystem: &str, name: &str, raw: u32) -> Result<(), String> {
		let c = self.conn(Scope::System).await?;
		let uid = std::fs::metadata("/proc/self").map(|m| m.uid()).map_err(err)?;
		let p = self.logind().await?;
		let mut sessions = Vec::new();
		if let Ok(user) = p.call::<_, _, OwnedObjectPath>("GetUser", &(uid,)).await
			&& let Ok(u) = Self::proxy(&c, "org.freedesktop.login1", user.as_str(), "org.freedesktop.login1.User").await
			&& let Ok((_, display)) = u.get_property::<(String, OwnedObjectPath)>("Display").await
			&& display.as_str() != "/"
		{
			sessions.push(display);
		}
		sessions.extend(self.own_sessions().await?);
		if sessions.is_empty() {
			return Err(reason::NO_SESSION.into());
		}
		let mut last = String::new();
		for path in sessions {
			let s = Self::proxy(&c, "org.freedesktop.login1", path.as_str(), "org.freedesktop.login1.Session").await?;
			match s.call::<_, _, ()>("SetBrightness", &(subsystem, name, raw)).await {
				Ok(()) => return Ok(()),
				Err(e) => last = self.failed(Scope::System, e),
			}
		}
		Err(last)
	}

	/// Locks every session of this user; the desktop's locker reacts to logind's Lock signal.
	async fn lock(&self) -> Result<(), String> {
		let c = self.conn(Scope::System).await?;
		let sessions = self.own_sessions().await?;
		if sessions.is_empty() {
			return Err(reason::NO_SESSION.into());
		}
		for path in sessions {
			let s = Self::proxy(&c, "org.freedesktop.login1", path.as_str(), "org.freedesktop.login1.Session").await?;
			s.call::<_, _, ()>("Lock", &()).await.map_err(|e| self.failed(Scope::System, e))?;
		}
		Ok(())
	}

	// ---- power profiles -------------------------------------------------------

	async fn ppd(&self) -> Result<Proxy<'static>, String> {
		let c = self.conn(Scope::System).await?;
		// The daemon took a freedesktop name in 0.20 and keeps the old one as an alias.
		for (dest, path) in [
			("org.freedesktop.UPower.PowerProfiles", "/org/freedesktop/UPower/PowerProfiles"),
			("net.hadess.PowerProfiles", "/net/hadess/PowerProfiles"),
		] {
			let Ok(p) = Self::proxy(&c, dest, path, dest).await else { continue };
			match p.get_property::<String>("ActiveProfile").await {
				Ok(_) => return Ok(p),
				Err(e) => {
					self.failed(Scope::System, e);
				}
			}
		}
		Err(reason::NO_POWER_PROFILES.into())
	}

	pub async fn profiles(&self) -> Option<Profiles> {
		let run = async {
			let p = self.ppd().await.ok()?;
			let active: String = p.get_property("ActiveProfile").await.map_err(|e| self.failed(Scope::System, e)).ok()?;
			let list: Vec<HashMap<String, OwnedValue>> =
				p.get_property("Profiles").await.map_err(|e| self.failed(Scope::System, e)).ok()?;
			let available = list
				.iter()
				.filter_map(|m| m.get("Profile").and_then(|v| String::try_from(v.clone()).ok()))
				.collect();
			Some(Profiles { active, available })
		};
		tokio::time::timeout(timeout::CALL, run).await.ok().flatten()
	}

	pub async fn set_profile(&self, profile: &str) -> Result<(), String> {
		let p = self.ppd().await?;
		p.set_property("ActiveProfile", profile).await.map_err(|e| self.failed(Scope::System, e.into()))
	}

	// ---- systemd units ---------------------------------------------------------

	async fn systemd(&self, scope: Scope) -> Result<Proxy<'static>, String> {
		let c = self.conn(scope).await?;
		Self::proxy(&c, "org.freedesktop.systemd1", "/org/freedesktop/systemd1", "org.freedesktop.systemd1.Manager").await
	}

	/// "active", "inactive", "failed", "activating"… or "missing" when no such unit exists.
	pub async fn unit_state(&self, scope: Scope, name: &str) -> Option<String> {
		let run = async {
			let m = self.systemd(scope).await.ok()?;
			let path: OwnedObjectPath = m.call("LoadUnit", &(name,)).await.map_err(|e| self.failed(scope, e)).ok()?;
			let c = self.conn(scope).await.ok()?;
			let u = Self::proxy(&c, "org.freedesktop.systemd1", path.as_str(), "org.freedesktop.systemd1.Unit").await.ok()?;
			let load: String = u.get_property("LoadState").await.map_err(|e| self.failed(scope, e)).ok()?;
			if load == "not-found" {
				return Some("missing".to_string());
			}
			u.get_property::<String>("ActiveState").await.map_err(|e| self.failed(scope, e)).ok()
		};
		tokio::time::timeout(timeout::CALL, run).await.ok().flatten()
	}

	/// The systemd method behind each operation the app may ask for on a unit.
	pub fn unit_method(op: &str) -> Option<&'static str> {
		Some(match op {
			"start" => "StartUnit",
			"stop" => "StopUnit",
			"restart" => "RestartUnit",
			_ => return None,
		})
	}

	pub async fn unit_op(&self, scope: Scope, name: &str, op: &str) -> Result<(), String> {
		let method = Self::unit_method(op).ok_or(reason::UNKNOWN_OPERATION)?;
		let m = self.systemd(scope).await?;
		m.call::<_, _, OwnedObjectPath>(method, &(name, "replace")).await.map(|_| ()).map_err(|e| self.failed(scope, e))
	}


	// ---- media players -------------------------------------------------------------

	/// The players on the session bus, asked all at once, each with a time of its own: one that
	/// doesn't answer (stopped, frozen) is left out, and not asked again for a while, rather than
	/// holding up the others and the reading with them (G164).
	pub async fn players(&self) -> Vec<Player> {
		let run = async {
			let c = self.conn(Scope::User).await.ok()?;
			let dbus = Self::proxy(&c, "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus").await.ok()?;
			let names: Vec<String> = dbus.call("ListNames", &()).await.map_err(|e| self.failed(Scope::User, e)).ok()?;
			let now = Instant::now();
			let names: Vec<String> = {
				let mut slow = self.slow.lock().unwrap_or_else(PoisonError::into_inner);
				slow.retain(|_, at| now.duration_since(*at) < timeout::PLAYER_AGAIN);
				names.into_iter().filter(|n| is_player(n) && !slow.contains_key(n)).collect()
			};
			let asked = names.iter().map(|n| tokio::time::timeout(timeout::PLAYER, Self::player(&c, n)));
			let answers = futures_util::future::join_all(asked).await;
			let mut out = Vec::new();
			for (n, a) in names.into_iter().zip(answers) {
				match a {
					Ok(Some(p)) => out.push(p),
					Ok(None) => {}
					Err(_) => {
						self.slow.lock().unwrap_or_else(PoisonError::into_inner).insert(n, Instant::now());
					}
				}
			}
			// Playing first, then paused, then the rest.
			out.sort_by_key(|p| match p.status.as_str() {
				"Playing" => 0,
				"Paused" => 1,
				_ => 2,
			});
			Some(out)
		};
		tokio::time::timeout(timeout::CALL, run).await.ok().flatten().unwrap_or_default()
	}

	async fn player(c: &Connection, bus_name: &str) -> Option<Player> {
		let root = Self::proxy(c, bus_name, "/org/mpris/MediaPlayer2", "org.mpris.MediaPlayer2").await.ok()?;
		let props = Self::proxy(c, bus_name, "/org/mpris/MediaPlayer2", "org.freedesktop.DBus.Properties").await.ok()?;
		let name: String = root
			.get_property("Identity")
			.await
			.unwrap_or_else(|_| bus_name.trim_start_matches(protocol::MPRIS_PREFIX).to_string());
		// The player's properties in one call, rather than one each.
		let all: HashMap<String, OwnedValue> = props.call("GetAll", &("org.mpris.MediaPlayer2.Player",)).await.unwrap_or_default();
		let get = |k: &str| all.get(k).cloned();
		let meta: HashMap<String, OwnedValue> = get("Metadata").and_then(|v| v.try_into().ok()).unwrap_or_default();
		let text = |k: &str| meta.get(k).and_then(|v| String::try_from(v.clone()).ok()).filter(|s| !s.is_empty());
		let artist = meta
			.get("xesam:artist")
			.and_then(|v| <Vec<String>>::try_from(v.clone()).ok())
			.map(|a| a.join(", "))
			.filter(|s| !s.is_empty())
			.or_else(|| text("xesam:artist"));
		let length = meta.get("mpris:length").and_then(|v| {
			i64::try_from(v.clone()).ok().or_else(|| u64::try_from(v.clone()).ok().map(|u| u as i64))
		});
		let art_url = text("mpris:artUrl");
		let flag = |k: &str| get(k).and_then(|v| bool::try_from(v).ok()).unwrap_or(false);
		Some(Player {
			id: bus_name.to_string(),
			name,
			status: get("PlaybackStatus").and_then(|v| String::try_from(v).ok()).unwrap_or_else(|| "Stopped".into()),
			title: text("xesam:title"),
			artist,
			album: text("xesam:album"),
			length: length.filter(|l| *l > 0),
			position: get("Position").and_then(|v| i64::try_from(v).ok()),
			volume: get("Volume").and_then(|v| f64::try_from(v).ok()),
			has_art: art_url.as_deref().and_then(art_path).is_some(),
			can_next: flag("CanGoNext"),
			can_previous: flag("CanGoPrevious"),
			can_play: flag("CanPlay"),
			can_pause: flag("CanPause"),
			can_seek: flag("CanSeek"),
			art_url,
			track: meta.get("mpris:trackid").and_then(|v| OwnedObjectPath::try_from(v.clone()).ok()),
		})
	}

	pub async fn player_op(&self, id: &str, op: &str, value: Option<f64>) -> Result<(), String> {
		if !is_player(id) {
			return Err(reason::UNKNOWN_PLAYER.into());
		}
		let c = self.conn(Scope::User).await?;
		let p = Self::proxy(&c, id, "/org/mpris/MediaPlayer2", "org.mpris.MediaPlayer2.Player").await?;
		let failed = |e: zbus::Error| self.failed(Scope::User, e);
		match op {
			"play_pause" => p.call::<_, _, ()>("PlayPause", &()).await.map_err(failed),
			"next" => p.call::<_, _, ()>("Next", &()).await.map_err(failed),
			"previous" => p.call::<_, _, ()>("Previous", &()).await.map_err(failed),
			"volume" => {
				let v = value.ok_or(reason::NO_VALUE)?.clamp(0.0, 1.0);
				p.set_property("Volume", v).await.map_err(|e| failed(e.into()))
			}
			"seek" => {
				// SetPosition wants the current track's id; seconds come in, microseconds go out.
				let target = (value.ok_or(reason::NO_VALUE)?.max(0.0) * 1e6) as i64;
				let player = Self::player(&c, id).await.ok_or(reason::UNKNOWN_PLAYER)?;
				let track = player.track.ok_or(reason::NO_TRACK)?;
				p.call::<_, _, ()>("SetPosition", &(track, target)).await.map_err(failed)
			}
			_ => Err(reason::UNKNOWN_OPERATION.into()),
		}
	}

	/// The cover of what a player plays, when it's a local file.
	pub async fn player_art(&self, id: &str) -> Option<(Vec<u8>, &'static str)> {
		if !is_player(id) {
			return None;
		}
		let c = self.conn(Scope::User).await.ok()?;
		let player = tokio::time::timeout(timeout::CALL, Self::player(&c, id)).await.ok()??;
		read_image(&art_path(player.art_url.as_deref()?)?).await
	}
}

/// The file a `file://` URL names: `file:///a/b` or `file://localhost/a/b`, other hosts not.
/// The path is percent-decoded as bytes, since file names needn't be UTF-8.
fn art_path(url: &str) -> Option<PathBuf> {
	let rest = url.strip_prefix("file://")?;
	let path = rest.strip_prefix("localhost").unwrap_or(rest);
	if !path.starts_with('/') {
		return None;
	}
	Some(PathBuf::from(OsString::from_vec(percent_decode(path))))
}

/// A cover image, if the path is a regular file no larger than `limit::ART_MAX`.
async fn read_image(path: &Path) -> Option<(Vec<u8>, &'static str)> {
	use tokio::io::AsyncReadExt;
	// Only a regular file is opened at all: opening a device can do something by itself.
	if !tokio::fs::metadata(path).await.ok()?.is_file() {
		return None;
	}
	// Non-blocking, so a FIFO put in its place since can't hang the open; it is then refused.
	let file = tokio::fs::OpenOptions::new()
		.read(true)
		.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
		.open(path)
		.await
		.ok()?;
	if !file.metadata().await.ok()?.is_file() {
		return None;
	}
	let mut bytes = Vec::new();
	file.take(limit::ART_MAX as u64 + 1).read_to_end(&mut bytes).await.ok()?;
	if bytes.len() > limit::ART_MAX {
		return None;
	}
	let kind = image_kind(&bytes)?;
	Some((bytes, kind))
}

fn image_kind(bytes: &[u8]) -> Option<&'static str> {
	if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
		Some("image/png")
	} else if bytes.starts_with(&[0xff, 0xd8]) {
		Some("image/jpeg")
	} else if bytes.len() > 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
		Some("image/webp")
	} else {
		None
	}
}

fn percent_decode(s: &str) -> Vec<u8> {
	let b = s.as_bytes();
	let mut out = Vec::with_capacity(b.len());
	let mut i = 0;
	while i < b.len() {
		if b[i] == b'%'
			&& i + 2 < b.len()
			&& let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok())
		{
			out.push(v);
			i += 3;
			continue;
		}
		out.push(b[i]);
		i += 1;
	}
	out
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::os::unix::ffi::OsStrExt;

	/// A player that answers: playing, with a next track.
	struct Answers;

	#[zbus::interface(name = "org.mpris.MediaPlayer2.Player")]
	impl Answers {
		#[zbus(property)]
		fn playback_status(&self) -> String {
			"Playing".into()
		}

		#[zbus(property)]
		fn can_go_next(&self) -> bool {
			true
		}
	}

	/// A player that never answers (stopped with Ctrl+Z, frozen).
	struct Frozen;

	#[zbus::interface(name = "org.mpris.MediaPlayer2.Player")]
	impl Frozen {
		#[zbus(property)]
		async fn playback_status(&self) -> String {
			tokio::time::sleep(Duration::from_secs(3600)).await;
			"Playing".into()
		}
	}

	#[tokio::test]
	async fn a_frozen_player_holds_up_neither_the_others_nor_the_reading() {
		// G164: on a session bus of the test's own, if there is a dbus-daemon to make one.
		struct Daemon(std::process::Child, std::path::PathBuf);
		impl Drop for Daemon {
			fn drop(&mut self) {
				let _ = self.0.kill();
				let _ = self.0.wait();
				let _ = std::fs::remove_dir_all(&self.1);
			}
		}
		// A bus of its own, as the build's sandbox has no /etc/dbus-1/session.conf for --session.
		let dir = std::env::temp_dir().join(format!("elamond-bus-{}", data_encoding::HEXLOWER.encode(&crate::store::random_bytes::<6>())));
		std::fs::create_dir_all(&dir).unwrap();
		let conf = dir.join("bus.conf");
		std::fs::write(
			&conf,
			format!(
				"<busconfig><type>session</type><listen>unix:path={}</listen><auth>EXTERNAL</auth><policy context=\"default\"><allow send_destination=\"*\" eavesdrop=\"true\"/><allow eavesdrop=\"true\"/><allow own=\"*\"/></policy></busconfig>",
				dir.join("bus").display()
			),
		)
		.unwrap();
		let Ok(mut daemon) = std::process::Command::new("dbus-daemon")
			.arg(format!("--config-file={}", conf.display()))
			.args(["--nofork", "--print-address=1"])
			.stdout(std::process::Stdio::piped())
			.stderr(std::process::Stdio::null())
			.spawn()
			.map(|c| Daemon(c, dir.clone()))
		else {
			let _ = std::fs::remove_dir_all(&dir);
			eprintln!("no dbus-daemon here: the players' test is skipped");
			return;
		};
		let mut address = String::new();
		std::io::BufRead::read_line(&mut std::io::BufReader::new(daemon.0.stdout.take().unwrap()), &mut address).unwrap();
		assert!(!address.trim().is_empty(), "dbus-daemon gave no address");
		let on_it = || zbus::connection::Builder::address(address.trim()).unwrap();
		let path = "/org/mpris/MediaPlayer2";
		let _good = on_it().name("org.mpris.MediaPlayer2.good").unwrap().serve_at(path, Answers).unwrap().build().await.unwrap();
		let _frozen = on_it().name("org.mpris.MediaPlayer2.frozen").unwrap().serve_at(path, Frozen).unwrap().build().await.unwrap();
		let bus = Bus::new();
		bus.session.state().conn = Some(on_it().method_timeout(timeout::CALL).build().await.unwrap());
		let started = Instant::now();
		let players = bus.players().await;
		let took = started.elapsed();
		let seen: Vec<(&str, &str, bool)> = players.iter().map(|p| (p.id.as_str(), p.status.as_str(), p.can_next)).collect();
		assert_eq!(seen, [("org.mpris.MediaPlayer2.good", "Playing", true)]);
		assert!(took < timeout::CALL / 2, "the players took {took:?}");
		// The frozen one is left out for a while, not waited for again.
		let started = Instant::now();
		assert_eq!(bus.players().await.len(), 1);
		assert!(started.elapsed() < timeout::PLAYER, "asked the frozen player again");
	}

	#[test]
	fn scopes() {

		assert_eq!(Scope::parse(Some("system")), Scope::System);
		assert_eq!(Scope::parse(Some("user")), Scope::User);
		assert_eq!(Scope::parse(None), Scope::User);
		assert_eq!(Scope::parse(Some("System")), Scope::User);
	}

	#[test]
	fn percent_decoding_keeps_bytes() {
		assert_eq!(percent_decode("/a%20b/%E2%9C%93"), "/a b/✓".as_bytes());
		assert_eq!(percent_decode("%FF%fe"), [0xff, 0xfe]);
		// Not escapes: left as they are.
		assert_eq!(percent_decode("100%"), b"100%");
		assert_eq!(percent_decode("%zz%4"), b"%zz%4");
	}

	#[test]
	fn art_urls() {
		let path = |u: &str| art_path(u).map(|p| p.as_os_str().as_bytes().to_vec());
		assert_eq!(path("file:///home/a/b%20c.jpg").unwrap(), b"/home/a/b c.jpg");
		assert_eq!(path("file://localhost/tmp/x.png").unwrap(), b"/tmp/x.png");
		assert_eq!(path("file:///m/%FF.jpg").unwrap(), b"/m/\xff.jpg");
		assert_eq!(path("file://otherhost/x.png"), None);
		assert_eq!(path("file://localhostx/x.png"), None);
		assert_eq!(path("file://relative.png"), None);
		assert_eq!(path("https://example.org/x.png"), None);
	}

	#[test]
	fn image_kinds() {
		assert_eq!(image_kind(b"\x89PNG\r\n\x1a\n"), Some("image/png"));
		assert_eq!(image_kind(b"\xff\xd8\xff\xe0"), Some("image/jpeg"));
		assert_eq!(image_kind(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
		assert_eq!(image_kind(b"GIF89a"), None);
	}

	#[test]
	fn player_ids() {
		assert!(is_player("org.mpris.MediaPlayer2.spotify"));
		assert!(is_player("org.mpris.MediaPlayer2.firefox.instance_1_42"));
		assert!(!is_player("org.mpris.MediaPlayer2."));
		assert!(!is_player("org.freedesktop.login1"));
		assert!(!is_player("org.mpris.MediaPlayer2.x\ny"));
	}

	#[tokio::test]
	async fn only_regular_files_are_read_as_art() {
		let dir = std::env::temp_dir().join(format!("elamond-art-{}", std::process::id()));
		std::fs::create_dir_all(&dir).unwrap();
		let png = dir.join("cover.png");
		std::fs::write(&png, b"\x89PNG\r\n\x1a\nrest").unwrap();
		assert_eq!(read_image(&png).await.map(|(_, k)| k), Some("image/png"));
		assert!(read_image(&dir).await.is_none());
		assert!(read_image(Path::new("/dev/zero")).await.is_none());
		let fifo = dir.join("fifo");
		let c = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
		// SAFETY: mkfifo with a valid C string.
		assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
		assert!(read_image(&fifo).await.is_none());
		let big = dir.join("big.png");
		let mut data = b"\x89PNG".to_vec();
		data.resize(limit::ART_MAX + 1, 0);
		std::fs::write(&big, &data).unwrap();
		assert!(read_image(&big).await.is_none());
		// 4 MiB, the most the app takes, is sent.
		assert_eq!(limit::ART_MAX, 4 * 1024 * 1024);
		std::fs::write(&big, &data[..limit::ART_MAX]).unwrap();
		assert_eq!(read_image(&big).await.map(|(b, k)| (b.len(), k)), Some((limit::ART_MAX, "image/png")));
		std::fs::remove_dir_all(dir).unwrap();
	}
}
