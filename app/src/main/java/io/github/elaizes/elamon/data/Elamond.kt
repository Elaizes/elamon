package io.github.elaizes.elamon.data

import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest
import java.security.cert.CertificateException
import java.security.cert.X509Certificate
import java.util.concurrent.atomic.AtomicReference
import javax.net.ssl.HttpsURLConnection
import javax.net.ssl.SSLContext
import javax.net.ssl.SSLSocketFactory
import javax.net.ssl.X509TrustManager
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.flowOn
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.selects.select
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.serializer

class ElamondException(
	val kind: Kind,
	message: String? = null,
	cause: Throwable? = null,
	/** The service's error code, like "no_such_process", when it gave one. */
	val code: String? = null,
	/** The HTTP status, when the service answered at all. */
	val status: Int = 0,
	/** What the service said beside its code: the parameter of a `bad_param`, what `failed`. */
	val detail: String? = null,
	/**
	 * The error answer whole, where it was a JSON object: what else it carries beside its code, like
	 * the `mistakes` of a `bad_settings` or the `hash` of a `changed_on_disk` (elamond 0.11).
	 */
	val body: JsonObject? = null,
) : IOException(message, cause) {
	enum class Kind {
		Unreachable, Unauthorized, WrongCode, NoPairing, CertificateChanged, NotElamond, Protocol, ControlDisabled, NotPermitted,
		NotAllowed, Conflict, Forbidden, NotFound, BadRequest, Failed,

		/** The computer was asked whether to allow the phone, and said no or didn't answer. */
		PairDeclined,

		/** An action was sent, and the connection was lost before its answer came: it may have run. */
		Unanswered,
	}

	companion object {
		/** An error answer: its status and the body, {"error": code} or {"error": "failed", "message": text}. */
		fun fromResponse(status: Int, body: String): ElamondException {
			val obj = runCatching { ProtocolJson.parseToJsonElement(body).jsonObject }.getOrNull()
			val error = runCatching { obj?.get("error")?.jsonPrimitive?.content }.getOrNull()
			val message = runCatching { obj?.get("message")?.jsonPrimitive?.content }.getOrNull()
			val kind = when {
				status == 401 || error == "unauthorized" -> Kind.Unauthorized
				error == "wrong_code" -> Kind.WrongCode
				error == "no_pairing" -> Kind.NoPairing
				error == "pair_declined" -> Kind.PairDeclined
				error == "control_disabled" -> Kind.ControlDisabled
				error == "not_permitted" -> Kind.NotPermitted
				error == "not_allowed" -> Kind.NotAllowed
				// A signal's process isn't the one that has its pid now (process_changed).
				status == 409 -> Kind.Conflict
				status == 403 -> Kind.Forbidden
				status == 404 -> Kind.NotFound
				status == 400 -> Kind.BadRequest
				// Settings that wouldn't read with a change (bad_settings): the request was read, and refused.
				status == 422 -> Kind.BadRequest
				error == "failed" || status >= 500 -> Kind.Failed
				else -> Kind.Protocol
			}
			// A failed command carries the computer's own words; anything else is known by its code.
			val text = if (error == "failed") message else error ?: "HTTP $status"
			return ElamondException(kind, text, code = error, status = status, detail = message, body = obj)
		}
	}
}

/**
 * Runs [block], which blocks on I/O that ignores coroutine cancellation, and calls [close] (closing
 * the connection) as soon as the coroutine is cancelled, so the block ends at once; [close] also
 * runs when the block ends by itself. Whatever the block throws once cancelled, like the read that
 * failed because the socket was closed under it, comes out as the cancellation it is: an error
 * escaping a cancelled coroutine would fail its parent instead of letting it carry on. Run it on a
 * dispatcher with threads to spare (Dispatchers.IO): the closing runs beside the blocked block.
 */
internal suspend fun <T> closeOnCancel(close: () -> Unit, block: suspend CoroutineScope.() -> T): T = coroutineScope {
	// Started at once: a closer cancelled before it ever ran would never close anything.
	val closer = launch(start = CoroutineStart.UNDISPATCHED) {
		try {
			awaitCancellation()
		} finally {
			close()
		}
	}
	try {
		block()
	} catch (e: Throwable) {
		currentCoroutineContext().ensureActive()
		throw e
	} finally {
		closer.cancel()
	}
}

/**
 * Talks to elamond at [host]:[port] over HTTPS.
 *
 * Its certificate is self-signed, so instead of a certificate authority the app trusts
 * exactly one certificate: [pin], its SHA-256. Without a pin (pairing by code) any certificate is
 * accepted and remembered in [seenCertificate] for the user to compare with the computer's.
 */
class ElamondClient(
	val host: String,
	val port: Int,
	/** The certificate this client accepts alone; null takes any, as pairing by code does. */
	val pin: String?,
	private val token: String? = null,
) {
	val seenCertificate = AtomicReference<String?>(null)

	private val socketFactory: SSLSocketFactory by lazy {
		val trust = object : X509TrustManager {
			override fun checkClientTrusted(chain: Array<out X509Certificate>?, authType: String?) =
				throw CertificateException("no client certificates")

			override fun checkServerTrusted(chain: Array<out X509Certificate>?, authType: String?) {
				val leaf = chain?.firstOrNull() ?: throw CertificateException("no certificate")
				val fp = sha256Hex(leaf.encoded)
				seenCertificate.set(fp)
				if (pin != null && !pin.equals(fp, ignoreCase = true)) throw CertificateException("certificate changed")
			}

			override fun getAcceptedIssuers(): Array<X509Certificate> = emptyArray()
		}
		SSLContext.getInstance("TLS").apply { init(null, arrayOf(trust), null) }.socketFactory
	}

	private fun url(path: String): URL {
		val h = if (host.contains(':') && !host.startsWith("[")) "[$host]" else host
		return URL("https://$h:$port$path")
	}

	private fun open(path: String, readTimeoutMs: Int): HttpsURLConnection {
		val c = url(path).openConnection() as HttpsURLConnection
		c.sslSocketFactory = socketFactory
		// The pin replaces name checks: the certificate is this service's or the handshake failed.
		c.hostnameVerifier = javax.net.ssl.HostnameVerifier { _, _ -> true }
		c.connectTimeout = Limits.CONNECT_TIMEOUT_MS
		c.readTimeout = readTimeoutMs
		c.useCaches = false
		// elamond never redirects; an answer that tries is not followed anywhere.
		c.instanceFollowRedirects = false
		for ((name, value) in requestHeaders(token)) c.setRequestProperty(name, value)
		return c
	}

	private fun <T> call(block: () -> T): T = try {
		block()
	} catch (e: ElamondException) {
		throw e
	} catch (e: javax.net.ssl.SSLHandshakeException) {
		if (pin != null && seenCertificate.get()?.equals(pin, ignoreCase = true) == false) {
			throw ElamondException(ElamondException.Kind.CertificateChanged, cause = e)
		}
		throw ElamondException(ElamondException.Kind.Unreachable, e.message, e)
	} catch (e: kotlinx.serialization.SerializationException) {
		throw ElamondException(ElamondException.Kind.Protocol, e.message, e)
	} catch (e: IllegalArgumentException) {
		throw ElamondException(ElamondException.Kind.Protocol, e.message, e)
	} catch (e: IOException) {
		throw ElamondException(ElamondException.Kind.Unreachable, e.message, e)
	}

	private fun checkStatus(c: HttpURLConnection) {
		val code = c.responseCode
		if (code in 200..299) return
		val body = runCatching { c.errorStream?.use { it.reader().readText() } }.getOrNull().orEmpty()
		throw ElamondException.fromResponse(code, body)
	}

	/**
	 * Opens [path] and runs [block] on the connection, on Dispatchers.IO. Connecting and reading
	 * ignore coroutine cancellation, so a cancelled exchange closes the connection at once rather
	 * than wait out its timeout: an address given up on (another one answered first) costs nothing
	 * more. With [finishOnCancel] it is left open to finish instead, for a request the service undoes
	 * when it goes away (an action, by a service before 0.11.7).
	 */
	private suspend fun <T> exchange(path: String, readTimeoutMs: Int, finishOnCancel: Boolean = false, block: (HttpsURLConnection) -> T): T =
		withContext(Dispatchers.IO) {
			val c = call { open(path, readTimeoutMs) }
			if (finishOnCancel) {
				try {
					call { block(c) }
				} finally {
					c.disconnect()
				}
			} else {
				closeOnCancel(close = { c.disconnect() }) { call { block(c) } }
			}
		}

	private fun send(c: HttpURLConnection, body: String) {
		c.doOutput = true
		c.setRequestProperty("Content-Type", "application/json")
		c.outputStream.use { it.write(body.toByteArray()) }
	}

	private fun readBody(c: HttpURLConnection): String = c.inputStream.use { it.reader().readText() }

	/**
	 * The answer to an action sent on [c], connected: its status checked and its body read. The
	 * connection lost meanwhile is [ElamondException.Kind.Unanswered], not a computer out of reach.
	 */
	private fun answer(c: HttpURLConnection): String = try {
		checkStatus(c)
		readBody(c)
	} catch (e: ElamondException) {
		throw e
	} catch (e: IOException) {
		throw ElamondException(ElamondException.Kind.Unanswered, e.message, e)
	}


	/**
	 * A request with an optional JSON body; returns the response body.
	 * [finishOnCancel] keeps the connection when the caller is cancelled, as [exchange] says.
	 */
	suspend fun request(
		method: String,
		path: String,
		body: String? = null,
		timeoutMs: Int = Limits.REQUEST_TIMEOUT_MS,
		finishOnCancel: Boolean = false,
	): String = exchange(path, timeoutMs, finishOnCancel) { c ->
		c.requestMethod = method
		if (body != null) send(c, body)
		checkStatus(c)
		readBody(c)
	}

	suspend inline fun <reified T> get(path: String): T =
		decode(request("GET", path))

	suspend inline fun <reified B, reified T> post(
		path: String,
		body: B,
		timeoutMs: Int = Limits.REQUEST_TIMEOUT_MS,
		finishOnCancel: Boolean = false,
	): T = decode(request("POST", path, ProtocolJson.encodeToString(body), timeoutMs, finishOnCancel))

	/**
	 * An answer read as [T], off the main thread whoever asks (a `ui` or a snapshot with a table of
	 * processes is large), as [decodeChecked] reads it: a broken one is a protocol error.
	 */
	suspend inline fun <reified T> decode(text: String): T = withContext(Dispatchers.Default) { decodeChecked(serializer<T>(), text) }

	/** Raw bytes, for album art. */
	suspend fun bytes(path: String): ByteArray = exchange(path, Limits.BYTES_TIMEOUT_MS) { c ->
		checkStatus(c)
		c.inputStream.use { it.readBytes() }
	}

	suspend fun hello(): Hello = exchange("/api/v1/hello", Limits.HELLO_TIMEOUT_MS) { c ->
		checkStatus(c)
		val h = ProtocolJson.decodeFromString<Hello>(readBody(c))
		if (h.app != "elamon") throw ElamondException(ElamondException.Kind.NotElamond)
		// Shown on the pairing screen: a name that can't pass for another, or reorder what follows it.
		h.copy(name = cleanName(h.name))
	}

	suspend fun pair(code: String, device: String, previous: PreviousPairing? = null): PairResponse = exchange("/api/v1/pair", Limits.PAIR_TIMEOUT_MS) { c ->
		c.requestMethod = "POST"
		send(c, ProtocolJson.encodeToString(PairRequest.serializer(), PairRequest(code, device, previous)))
		checkStatus(c)
		ProtocolJson.decodeFromString<PairResponse>(readBody(c))
	}

	/** What this phone shows here, described with the widget types it draws ([WIDGET_TYPES]). */
	suspend fun ui(): UiDoc = get<UiDoc>("$UI_PATH?widgets=" + WIDGET_TYPES.joinToString(",")).let { ui ->
		// The computer's name is shown and kept: one that can't pass for another, or reorder what follows it.
		ui.copy(service = ui.service.copy(name = cleanName(ui.service.name)))
	}

	/**
	 * One reading of [dashboard], after the service has waited for one that has everything: with its
	 * graphs' and sparks' history, or without it ([history] false: `history=0`), as the widget reads it.
	 */
	suspend fun snapshot(dashboard: String, history: Boolean = true): DataLine = get(snapshotPath(dashboard, history))

	/** The long history of the graph [widget] over [range] (`1h`…`all`); a service before 0.7 answers 404. */
	suspend fun graphHistory(widget: String, range: String): GraphHistory = get(historyPath(widget, range))

	/** The same of the timeline [widget]. */
	suspend fun timelineHistory(widget: String, range: String): TimelineHistory = get(historyPath(widget, range))

	/**
	 * Lines of the log [widget] older than [before] (Unix µs; the newest without it), by [level] and
	 * [search] (the widget's own level and none without them); a service before 0.8 answers 404.
	 */
	suspend fun log(widget: String, before: Long?, level: String?, search: String?): LogPage = get(logPath(widget, before, level, search))

	/** Changes what the open stream [stream] sends, from its next line, without reconnecting. */
	suspend fun subscribe(stream: String, change: Subscribe) {
		post<Subscribe, Ok>("$STREAM_PATH/" + query(stream), change)
	}

	/**
	 * Runs the action [id] with [params]. A service before 0.11.7 kills an action whose request goes
	 * away, so leaving the screen lets it finish. Sent, and its answer lost on the way, it may have
	 * run ([answer]).
	 */
	suspend fun action(id: String, params: kotlinx.serialization.json.JsonObject, confirmText: String? = null): ActionResult {
		val body = ProtocolJson.encodeToString(ActionRequest(params, confirmText)).toByteArray()
		return decode(
			exchange("$ACTIONS_PATH/" + query(id), Limits.ACTION_TIMEOUT_MS, finishOnCancel = true) { c ->
				c.requestMethod = "POST"
				c.doOutput = true
				c.setRequestProperty("Content-Type", "application/json")
				// Sent as it is written, not kept: a request kept is sent again by the platform on
				// its own when the connection is lost before the answer, and the action runs twice.
				c.setFixedLengthStreamingMode(body.size)
				// A computer not reached, or a body not sent whole, is said as before: nothing ran.
				c.connect()
				c.outputStream.use { it.write(body) }
				answer(c)
			},
		)
	}

	/**
	 * The stream of [dashboard] (null: the first tab), a line every [intervalMs]: open first, then
	 * data, and ui whenever what this phone is shown changes; until cancelled.
	 */
	fun stream(dashboard: String?, intervalMs: Int): Flow<StreamLine> = flow {
		val query = listOfNotNull(dashboard?.let { "dashboard=" + query(it) }, "interval=$intervalMs").joinToString("&")
		// A silent service is a dead connection after a few missed lines.
		val c = call { open("$STREAM_PATH?$query", Limits.streamReadTimeoutMs(intervalMs)) }
		// Socket reads ignore coroutine cancellation; closing the connection ends a blocked one, and
		// the failed read that follows is that cancellation, not a lost computer.
		closeOnCancel(close = { c.disconnect() }) {
			call { checkStatus(c) }
			val reader = call { c.inputStream.bufferedReader() }
			while (true) {
				currentCoroutineContext().ensureActive()
				val line = call { reader.readLine() } ?: throw ElamondException(ElamondException.Kind.Unreachable, "closed")
				if (line.isBlank()) continue
				// A kind of line from a newer service is skipped; a broken one ends the stream.
				val msg = call { decodeStreamLine(line) } ?: continue
				emit(msg)
			}
		}
	}.flowOn(Dispatchers.IO)

	companion object {
		/** A path's or a query's part, as the service reads it back. */
		fun query(s: String): String = java.net.URLEncoder.encode(s, "UTF-8").replace("+", "%20")

		fun sha256Hex(data: ByteArray): String =
			MessageDigest.getInstance("SHA-256").digest(data).joinToString("") { "%02x".format(it) }

		/** The same grouping `elamond pair` prints, for comparing by eye. */
		fun prettyFingerprint(fp: String): String =
			fp.take(Limits.FINGERPRINT_SHOWN).uppercase().chunked(Limits.FINGERPRINT_GROUP).joinToString(" ")

		/**
		 * Tries every address at once and returns the first that answers as the expected elamond.
		 * A computer has several (Wi-Fi, cable, VPN) and only some are reachable from where the phone is.
		 */
		suspend fun firstReachable(
			hosts: List<String>,
			port: Int,
			pin: String?,
			expectId: String?,
		): Pair<ElamondClient, Hello>? {
			if (hosts.isEmpty()) return null
			var certificateChanged = false
			val result = firstAnswer(hosts.distinct()) { h ->
				try {
					val client = ElamondClient(h, port, pin)
					val hello = client.hello()
					if (expectId != null && hello.id != expectId) null else client to hello
				} catch (e: ElamondException) {
					// Another certificate counts only from the computer itself: an address it had once may
					// belong to another computer now, another Elamon service among them. Asked unpinned,
					// with no token, which one it says it is.
					if (e.kind == ElamondException.Kind.CertificateChanged && (expectId == null || saysItIs(h, port, expectId))) {
						certificateChanged = true
					}
					null
				}
			}
			// Reached, but presenting another certificate: worth telling apart from "offline".
			if (result == null && certificateChanged) throw ElamondException(ElamondException.Kind.CertificateChanged)
			return result
		}

		/** Whether the service at [host] says it is the computer [id], asked without a pin or a token. */
		private suspend fun saysItIs(host: String, port: Int, id: String): Boolean =
			try {
				ElamondClient(host, port, pin = null).hello().id == id
			} catch (e: ElamondException) {
				false
			}
	}
}

/**
 * [ElamondClient.firstReachable] for the paired [machine], under the certificate pinned for it: any
 * other the computer itself presents is CertificateChanged, and only pairing again trusts it.
 */
suspend fun reachPaired(machine: Machine): Pair<ElamondClient, Hello>? =
	ElamondClient.firstReachable(machine.hostsToTry(), machine.port, machine.fingerprint, machine.id)

/**
 * Asks the paired [machine] to unpair this phone, whose [token] it is, as the phone forgets it: once,
 * on the first of its addresses that answers, over the certificate pinned for it, in
 * [Limits.UNPAIR_MS] in all. True when the computer has it unpaired: it did, or had already (401);
 * false when it couldn't be told: not reached, a service before 0.6.2 (404), any other answer.
 */
suspend fun unpair(machine: Machine, token: String): Boolean = withTimeoutOrNull(Limits.UNPAIR_MS) {
	try {
		val host = reachPaired(machine)?.first?.host ?: return@withTimeoutOrNull false
		ElamondClient(host, machine.port, machine.fingerprint, token).request("POST", UNPAIR_PATH)
		true
	} catch (e: ElamondException) {
		e.kind == ElamondException.Kind.Unauthorized
	}
} ?: false

const val UI_PATH = "/api/v1/ui"
const val STREAM_PATH = "/api/v1/stream"
const val SNAPSHOT_PATH = "/api/v1/snapshot"
const val ACTIONS_PATH = "/api/v1/actions"
const val ART_PATH = "/api/v1/media/art"
const val UNPAIR_PATH = "/api/v1/unpair"
const val HISTORY_PATH = "/api/v1/history"
const val LOG_PATH = "/api/v1/log"

/** `GET /api/v1/snapshot` of [dashboard], with its history or (`history=0`) without. */
fun snapshotPath(dashboard: String, history: Boolean): String =
	"$SNAPSHOT_PATH?dashboard=" + ElamondClient.query(dashboard) + if (history) "" else "&history=0"

/** `GET /api/v1/history` of the graph or timeline [widget] over the range [range] (`1h`, `24h`, `7d`, `30d`, `1y`, `all`). */
fun historyPath(widget: String, range: String): String =
	"$HISTORY_PATH?widget=" + ElamondClient.query(widget) + "&range=" + ElamondClient.query(range)

/** `GET /api/v1/log` of the log [widget]: lines before [before], at [level] or worse, holding [search]; each left out when null. */
fun logPath(widget: String, before: Long?, level: String?, search: String?): String =
	LOG_PATH + "?widget=" + ElamondClient.query(widget) +
		listOfNotNull(
			before?.let { "&before=$it" },
			level?.let { "&level=" + ElamondClient.query(it) },
			search?.takeIf { it.isNotEmpty() }?.let { "&search=" + ElamondClient.query(it) },
		).joinToString("")

/**
 * The widget types this app draws, as it tells the service (`GET /api/v1/ui?widgets=`): it
 * describes the dashboards with these alone, replacing any other by the nearest of them.
 */
val WIDGET_TYPES = listOf(
	"value", "gauge", "meter", "status", "graph", "bars", "list", "table",
	"button", "toggle", "select", "slider", "text", "group", "media", "timeline", "log",
)

/**
 * Runs [probe] on all of [hosts] at once and returns the first answer that isn't null, or null when
 * none gives one. The slower probes are cancelled, and not waited for: a name being looked up in DNS
 * can't be stopped, and one that doesn't resolve (a LAN without the internet) would hold up the
 * address that answered for seconds (A143). They run in a scope of their own for that, cancelled
 * when this ends however it ends.
 */
internal suspend fun <T : Any> firstAnswer(hosts: List<String>, probe: suspend (String) -> T?): T? {
	val probes = CoroutineScope(currentCoroutineContext().minusKey(Job) + SupervisorJob())
	try {
		val pending = hosts.map { h -> probes.async { probe(h) } }.toMutableList()
		var result: T? = null
		while (pending.isNotEmpty() && result == null) {
			val (done, value) = select {
				pending.forEach { d -> d.onAwait { d to it } }
			}
			pending.remove(done)
			result = value
		}
		return result
	} finally {
		probes.cancel()
	}
}
