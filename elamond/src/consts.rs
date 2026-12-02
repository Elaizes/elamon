//! The numbers the service runs by, grouped so they can be found and changed in one place.

/// Names and sizes other programs rely on: changing one breaks paired phones or the app.
pub mod protocol {
	/// The API clients speak. Fields are only ever added; a change that breaks clients raises it.
	pub const API_VERSION: u32 = 2;
	/// The dictionary of widget types and their keys (`hello`'s `widgets`): it grows, a type or a
	/// key added, never changed.
	pub const WIDGETS_VERSION: u32 = 3;
	/// The oldest app that understands this service; an older one asks to be updated.
	pub const MIN_APP: &str = "0.6.0";
	/// The header a client says what it is in: `Elamon-Client: android/0.6.0`.
	pub const CLIENT_HEADER: &str = "elamon-client";
	/// The port the service listens on unless the settings say otherwise.
	pub const DEFAULT_PORT: u16 = 47823;
	/// What the service announces itself as over mDNS.
	pub const SERVICE_TYPE: &str = "_elamon._tcp.local.";
	/// Hex digits of the certificate's fingerprint in the mDNS record, enough to tell computers apart.
	pub const MDNS_FINGERPRINT: usize = 16;
	/// Bus names of media players start with this; nothing else may be asked to play or show art.
	pub const MPRIS_PREFIX: &str = "org.mpris.MediaPlayer2.";
	/// Random bytes in the service's id (shown as hex).
	pub const SERVICE_ID_BYTES: usize = 16;
	/// Random bytes in a phone's token (shown as base64).
	pub const TOKEN_BYTES: usize = 32;
	/// Random bytes in a paired phone's id (shown as hex).
	pub const CLIENT_ID_BYTES: usize = 4;
	/// Digits in a pairing code.
	pub const PAIRING_DIGITS: u32 = 6;
	/// Addresses and names in a pairing link: the app reads no more than these.
	pub const PAIR_HOSTS_MAX: usize = 8;
	/// The cookie a browser's token is in: `__Host-` keeps it to this origin, over HTTPS, at `/`.
	pub const COOKIE: &str = "__Host-elamon";
}

/// How often things are read, as time rather than ticks: `Ticks` turns them into ticks of the
/// service's interval, so the same settings mean the same thing at 250 ms and at 10 s.
pub mod cadence {
	use std::time::Duration;

	/// Disk usage, display modes, user names and network addresses; sensors and the battery too
	/// while no app is connected.
	pub const SLOW: Duration = Duration::from_secs(5);
	/// A look for new sensors (a plugged-in drive, a GPU driver loaded late).
	pub const RESCAN: Duration = Duration::from_secs(60);
	/// Links and power profiles while an app is connected.
	pub const LINKS: Duration = Duration::from_secs(5);
	/// The volume, which costs running a command.
	pub const VOLUME: Duration = Duration::from_secs(2);
	/// The facts (the CPU's and the GPUs' names) are read again: GPU names improve once NVML has
	/// been read.
	pub const INFO: Duration = Duration::from_secs(10);
	/// A client's `ui` is built again at least this often while the strings it fills in may have
	/// changed; at once when anything else it depends on does.
	pub const UI_REBUILD: Duration = Duration::from_secs(5);
	/// A `ui` no client has asked for in this long is forgotten.
	pub const UI_FORGET: Duration = Duration::from_secs(60);
	/// How long the admin API keeps what `elamond setup --check` said before asking again.
	pub const ADMIN_SETUP_CHECK: Duration = Duration::from_secs(60);
	/// The app a phone says it is (`Elamon-Client`) and the address it comes from are written to
	/// clients.json at once when they change, then at most this often for the phone: `elamond
	/// clients` may be as late as this with a phone that keeps saying another, or roaming.
	pub const APP_NOTE: Duration = Duration::from_secs(300);
	/// The settings files, and `elamond control off`'s file, are looked at for edits; SIGHUP
	/// rereads them at once. Acting requests look at `control off`'s file themselves.
	pub const SETTINGS_POLL: Duration = Duration::from_secs(5);
	/// The network interfaces are looked at for addresses to listen and announce on, and the
	/// data directory for a certificate from `elamond rotate-cert`; SIGHUP looks at once.
	pub const NETWORK_POLL: Duration = Duration::from_secs(5);
	/// `elamond pair` looks for the new phone.
	pub const PAIR_POLL: Duration = Duration::from_millis(500);
	/// A short command (wpctl, pactl) is checked for having finished.
	pub const COMMAND_POLL: Duration = Duration::from_millis(10);
	/// The service's own interval is kept within these, whatever the settings say.
	pub const INTERVAL_MIN: Duration = Duration::from_millis(250);
	pub const INTERVAL_MAX: Duration = Duration::from_secs(10);
	/// The slowest a stream may ask to be.
	pub const STREAM_INTERVAL_MAX: Duration = Duration::from_secs(60);
	/// Ticks a snapshot, or a stream's first line of a dashboard, waits for a reading made for it.
	pub const FIRST_FRAME_TICKS: u32 = 3;
	/// What `elamond snapshot` measures rates over.
	pub const CLI_SNAPSHOT: Duration = Duration::from_secs(1);
	/// The long history is written to disk this often, and as the service stops; never more often.
	pub const HISTORY_FLUSH: Duration = Duration::from_secs(300);
	/// Its files are trimmed to their windows this often, at a flush.
	pub const HISTORY_TRIM: Duration = Duration::from_secs(86_400);
	/// A UPS source is asked this often, in milliseconds, while nobody looks at its values, unless
	/// its `background_ms` says otherwise (or its `interval_ms` is longer).
	pub const NUT_BACKGROUND_MS: u64 = 10_000;
	/// A `command`, `http` or `file` source is read this often, in seconds, while it is needed,
	/// unless its `interval` says otherwise.
	pub const FEED_INTERVAL_SECS: u64 = 10;
	/// A `journalctl` that follows the journal for a `log` and ends is started again no sooner than
	/// this after it last started, while a client shows the log.
	pub const JOURNAL_RESTART: Duration = Duration::from_secs(10);
	/// How often Hyprland is looked for again while none is found, and how long the monitors are
	/// still read after the last client that showed them.
	pub const HYPRLAND_LOOK: Duration = Duration::from_secs(30);
	pub const DISPLAYS_LINGER: Duration = Duration::from_secs(3);
	/// How often a monitor's action looks whether Hyprland did it.
	pub const DISPLAYS_VERIFY: Duration = Duration::from_millis(200);
	/// How long an NVIDIA card found idle is let be, NVML closed, before it is asked again (G15).
	pub const NVML_REST: Duration = Duration::from_secs(60);
	/// How far back a timeline reaches unless its `range` says, in seconds: a day.
	pub const TIMELINE_RANGE: u64 = 86_400;
	/// What of a recorder's journal a source starts from, as if it had read it, in seconds: its
	/// estimates and events go on from there.
	pub const WARM_UP: u64 = 3600;
	/// A time more than this many seconds before one taken earlier is the clock set back (one that
	/// ran ahead from the boot until NTP set it), not two moments read out of order: what was taken
	/// after it is of a time that hasn't come, and is dropped rather than kept ahead of all that
	/// follows.
	pub const CLOCK_BACK_SECS: u64 = 5;

	/// The cadences above in ticks of one interval, rounded, and at least every tick.
	#[derive(Clone, Copy, Debug, PartialEq, Eq)]
	pub struct Ticks {
		pub slow: u32,
		pub rescan: u32,
		pub links: u32,
		pub volume: u32,
		pub info: u32,
	}

	impl Ticks {
		pub fn new(interval: Duration) -> Self {
			let step = interval.as_millis().max(1);
			let n = |d: Duration| ((d.as_millis() + step / 2) / step).clamp(1, u32::MAX as u128) as u32;
			Ticks { slow: n(SLOW), rescan: n(RESCAN), links: n(LINKS), volume: n(VOLUME), info: n(INFO) }
		}
	}
}

/// How long things may take before the service gives up on them.
pub mod timeout {
	use std::time::Duration;

	/// One D-Bus round trip, and a whole read of logind, profiles, a unit or the players.
	pub const CALL: Duration = Duration::from_secs(3);
	/// One media player's answer (all it is asked at once), and how long one that didn't answer in
	/// time is left out before it is asked again.
	pub const PLAYER: Duration = Duration::from_millis(500);
	pub const PLAYER_AGAIN: Duration = Duration::from_secs(60);
	/// First wait before connecting to a bus again after it failed; it doubles up to the next.
	pub const BUS_RETRY_MIN: Duration = Duration::from_secs(1);
	pub const BUS_RETRY_MAX: Duration = Duration::from_secs(60);
	/// A short command run for the volume.
	pub const COMMAND: Duration = Duration::from_secs(1);
	/// An action's own `timeout` in the settings is kept within these.
	pub const ACTION_MIN: Duration = Duration::from_secs(1);
	pub const ACTION_MAX: Duration = Duration::from_secs(3600);
	/// An action's timeout when the settings don't give one, in seconds.
	pub const ACTION_DEFAULT_SECS: u64 = 60;
	/// After an action's command exits, how long to keep reading what it left running.
	pub const ACTION_DRAIN: Duration = Duration::from_secs(1);
	/// A link's port is tried for this long to tell whether it answers.
	pub const PROBE: Duration = Duration::from_millis(250);
	/// `elamond pair` tries the service's port for this long to tell whether it runs.
	pub const SERVICE_CHECK: Duration = Duration::from_millis(300);
	/// `elamond pair` waits this long for `tailscale status`, for the computer's Tailscale name.
	pub const TAILSCALE: Duration = Duration::from_millis(1500);
	/// Open connections get this long to finish when the service stops.
	pub const SHUTDOWN: Duration = Duration::from_secs(2);
	/// The service waits this long for the data directory while `elamond restore` writes to it,
	/// looking every `DATA_DIR_LOCK_POLL`, and then gives up: another service holds it.
	pub const DATA_DIR_LOCK: Duration = Duration::from_secs(10);
	pub const DATA_DIR_LOCK_POLL: Duration = Duration::from_millis(100);
	/// A pairing attempt without a pending code is answered after this, a wrong code after the next.
	pub const NO_PAIRING_DELAY: Duration = Duration::from_millis(500);
	pub const WRONG_CODE_DELAY: Duration = Duration::from_secs(1);
	/// A pairing code is good for this long after `elamond pair` prints it, in seconds.
	pub const PAIRING_TTL_SECS: u64 = 300;
	/// A phone that gave the right code waits this long, in seconds, for the person at
	/// `elamond pair` to let it in; then it is turned away. The app waits a little longer.
	pub const PAIR_APPROVAL_SECS: u64 = 90;
	/// A new `elamond pair` waits this long for one it replaced to let go of its lock.
	pub const PAIR_TAKE_OVER: Duration = Duration::from_secs(5);
	/// An idle connection is probed after this, then every `KEEPALIVE_INTERVAL`, and dropped
	/// after `KEEPALIVE_PROBES` unanswered probes: a phone that vanished stops counting as
	/// watching within about a minute.
	pub const KEEPALIVE_IDLE: Duration = Duration::from_secs(30);
	pub const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(10);
	pub const KEEPALIVE_PROBES: u32 = 3;
	/// The same bound for data sent and never acknowledged, which keepalive doesn't cover.
	pub const UNACKED: Duration = Duration::from_secs(60);
	/// A new connection's TLS handshake, then its first request, then the headers of each request
	/// (an idle connection between requests included): a client that says nothing, or says it a
	/// byte at a time, doesn't hold a connection for longer.
	pub const TLS_HANDSHAKE: Duration = Duration::from_secs(10);
	pub const FIRST_REQUEST: Duration = Duration::from_secs(15);
	pub const HEADER_READ: Duration = Duration::from_secs(15);
	/// Connecting to upsd and each of its answers, for a source and for `elamond values <source>`.
	pub const NUT: Duration = Duration::from_secs(5);
	/// A station's command or setting is answered within this, once given to upsd, or has timed out.
	pub const NUT_ACTION: Duration = Duration::from_secs(25);
	/// Connecting to a source's recorder, and each of its answers as the source starts; the start
	/// waits no longer than `RECORDER_START` for the last hour of its journal, and while its history is
	/// filled in, a line of the journal may take `RECORDER_LINE`.
	pub const RECORDER: Duration = Duration::from_secs(5);
	pub const RECORDER_START: Duration = Duration::from_secs(10);
	pub const RECORDER_LINE: Duration = Duration::from_secs(60);
	/// A read of a `command`, `http` or `file` source, in seconds, unless its `timeout` says
	/// otherwise.
	pub const FEED_SECS: u64 = 5;
	/// A source stopped as the service stops gets this long for its read to end.
	pub const FEED_STOP: Duration = Duration::from_secs(1);
	/// As the service stops, what still runs on a thread of the blocking pool gets this long to end:
	/// a source's file read that hangs is left there, not waited for.
	pub const RUNTIME_STOP: Duration = Duration::from_secs(3);
	/// A call of `hyprctl`, which answers at once unless Hyprland hangs.
	pub const HYPRCTL: Duration = Duration::from_secs(3);
	/// A call of `ddcutil`, which waits on the monitor's I²C bus.
	pub const DDCUTIL: Duration = Duration::from_secs(10);
	/// A `journalctl` that follows the journal has printed the journal's last lines once it has
	/// said nothing for `JOURNAL_QUIET` since it began printing, or printed them all, or run for
	/// `JOURNAL_START`: from then on its `log`s have a state.
	pub const JOURNAL_QUIET: Duration = Duration::from_millis(250);
	pub const JOURNAL_START: Duration = Duration::from_secs(3);
	/// A `journalctl` run for older lines (`GET /api/v1/log`) is killed after this.
	pub const JOURNAL_PAGE: Duration = Duration::from_secs(5);
}

/// Sizes and counts that keep one phone, process or file from costing too much.
pub mod limit {
	/// Output kept from an action: its start and its end, so a chatty command can't flood the phone.
	pub const OUTPUT_MAX: usize = 16 * 1024;
	/// Of `OUTPUT_MAX`, the part kept from the start; the rest is the end.
	pub const OUTPUT_HEAD: usize = OUTPUT_MAX / 4;
	/// The largest cover image sent: the app takes no larger.
	pub const ART_MAX: usize = 4 * 1024 * 1024;
	/// A process's command line is cut to this many bytes.
	pub const CMD_MAX: usize = 400;
	/// History is kept within these many readings, whatever the settings say.
	pub const HISTORY_MIN: usize = 10;
	pub const HISTORY_MAX: usize = 7200;
	/// Characters in a phone's or a link's name.
	pub const NAME_MAX: usize = 64;
	/// Bytes in a systemd unit's name.
	pub const UNIT_MAX: usize = 256;
	/// Wrong guesses, from anywhere, before a pairing code is thrown away.
	pub const PAIRING_ATTEMPTS: u32 = 20;
	/// Entries kept in the activity log, in memory and in its file.
	pub const ACTIVITY_MAX: usize = 500;
	/// Of those, the most one phone's family (it and the keys of its own it asked for) keeps:
	/// its newest push out its oldest, never another phone's.
	pub const ACTIVITY_PER_FAMILY: usize = 100;
	/// Phones paired at once, keys of their own included; pairing and `rekey` refuse more.
	pub const PHONES_MAX: usize = 64;
	/// Where the computer is (`endpoints`), addresses then names, as paired phones are told it.
	pub const ENDPOINTS_MAX: usize = 16;
	/// Lines the activity log's file grows to before it is rewritten with the last `ACTIVITY_MAX`.
	pub const ACTIVITY_FILE_LINES: usize = 2 * ACTIVITY_MAX;
	/// Characters in what an activity log entry says was asked, and in its message.
	pub const WHAT_MAX: usize = 200;
	/// Processes shown by `elamond snapshot`.
	pub const SNAPSHOT_TOP: usize = 10;
	/// Addresses `elamond pair` tries, to tell whether the service runs.
	pub const SERVICE_CHECK_ADDRS: usize = 3;
	/// Bytes in the body of a request: `pair`, `rekey`, an action's parameters, a stream's change,
	/// the admin API's but those that carry a settings file.
	pub const BODY_MAX: usize = 4 * 1024;
	/// Bytes in a request of the admin API that carries a settings file (or a draft for the editor),
	/// and in a settings file it reads or writes.
	pub const SETTINGS_BODY_MAX: usize = 1024 * 1024;
	/// Entries the admin API lists of the activity log and of the events, unless asked for fewer.
	pub const ADMIN_LIST_MAX: usize = 500;
	/// Streams one client holds open at once; a new one beyond these ends its oldest.
	pub const STREAMS_PER_CLIENT: usize = 4;
	/// `ui` documents kept built at once (one for each role, profile, kind of client and set of
	/// widget types asked for); beyond these the least lately asked for is forgotten.
	pub const UIS_KEPT: usize = 64;
	/// What the UPS sources said that waits for the rules, which take it every tick.
	pub const NUT_HEARD_MAX: usize = 1000;
	/// A UPS source's variables made values at most; any more are left out, said once.
	pub const NUT_VARS_MAX: usize = 256;
	/// Changes of a UPS source's power kept at most, in memory and in its timeline's file (which may hold
	/// twice as many before it is written anew with these): the oldest go.
	pub const TIMELINE_CHANGES: usize = 10_000;
	/// Segments of a timeline's state past which a short `none` alone is taken as the segment
	/// before it: a link that flaps all day would make hundreds of them, in every line of a stream.
	pub const TIMELINE_SEGMENTS: usize = 100;
	/// Points made of a recorder's journal kept in memory before they are written.
	pub const BACKFILL_POINTS: usize = 500_000;
	/// What a `command`, `http` or `file` source reads at most, in bytes: more fails the read.
	pub const FEED_OUTPUT_MAX: usize = 64 * 1024;
	/// What of a command's stderr is kept, its first line saying why it failed.
	pub const FEED_STDERR_MAX: usize = 4 * 1024;
	/// Characters in a source's text value, `…` included.
	pub const FEED_TEXT_MAX: usize = 1000;
	/// Values a read of a source gives at most, and levels deep in its JSON; the rest are left out.
	pub const FEED_VALUES_MAX: usize = 256;
	pub const FEED_DEPTH_MAX: usize = 8;
	/// Addresses a source has had since it started that are kept (`values.known`), besides its own
	/// `.age`, `.exit` and `.error`.
	pub const FEED_KNOWN_MAX: usize = 256;
	/// Bytes of a token file read, for its first line.
	pub const TOKEN_FILE_MAX: u64 = 64 * 1024;
	/// The journal's last lines a tail keeps, however fast it grows: what it prints as it starts,
	/// and what a `log`'s state is made of.
	pub const JOURNAL_KEPT: usize = 1000;
	/// Bytes in a line `journalctl` prints; a longer one is skipped.
	pub const JOURNAL_LINE_MAX: usize = 64 * 1024;
	/// Characters in a journal line's text, `…` included.
	pub const LOG_TEXT_MAX: usize = 2000;
	/// The lines a client keeps of a `log` unless its `lines` says.
	pub const LOG_LINES: u64 = 200;
	/// Bytes of lines in a `log`'s state that replaces what the client has (`reset`).
	pub const LOG_RESET_BYTES: usize = 64 * 1024;
	/// New lines in a `log`'s state of one `data` line at most, and their bytes; the rest are `more`.
	pub const LOG_NEW_LINES: usize = 50;
	pub const LOG_NEW_BYTES: usize = 16 * 1024;
	/// Characters in a `log`'s search.
	pub const LOG_SEARCH_MAX: usize = 100;
	/// `GET /api/v1/log` answers this many lines at most, of this many it looks at, and runs this
	/// many `journalctl`s at once (the rest wait their turn).
	pub const LOG_PAGE: usize = 100;
	pub const LOG_PAGE_SCAN: usize = 2000;
	pub const LOG_PAGES_AT_ONCE: usize = 2;
}

/// `elamond backup` and `elamond restore`.
pub mod backup {
	/// The largest file `elamond restore` reads: far more than the state ever takes.
	pub const FILE_MAX: u64 = 64 * 1024 * 1024;
}

#[cfg(test)]
mod tests {
	use super::cadence::Ticks;
	use std::time::Duration;

	#[test]
	fn cadences_follow_the_interval() {
		let t = Ticks::new(Duration::from_secs(1));
		assert_eq!((t.slow, t.rescan, t.links, t.volume, t.info), (5, 60, 5, 2, 10));
		let t = Ticks::new(Duration::from_millis(250));
		assert_eq!((t.slow, t.volume), (20, 8));
		// Slower than a cadence: every tick.
		let t = Ticks::new(Duration::from_secs(10));
		assert_eq!((t.slow, t.rescan, t.volume, t.info), (1, 6, 1, 1));
	}
}
