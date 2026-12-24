package io.github.elaizes.elamon

import androidx.compose.runtime.mutableStateOf
import android.app.Application
import android.content.Context
import android.os.Build
import androidx.annotation.StringRes
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import io.github.elaizes.elamon.data.ElamondClient
import io.github.elaizes.elamon.data.ElamondException
import io.github.elaizes.elamon.data.Hello
import io.github.elaizes.elamon.data.KeystoreException
import io.github.elaizes.elamon.data.Limits
import io.github.elaizes.elamon.data.PairTarget
import io.github.elaizes.elamon.data.Machine
import io.github.elaizes.elamon.data.MachineStore
import io.github.elaizes.elamon.data.cleanName
import io.github.elaizes.elamon.data.isServiceId
import io.github.elaizes.elamon.data.pairedId
import io.github.elaizes.elamon.data.previousPairing
import io.github.elaizes.elamon.data.withEndpoints
import io.github.elaizes.elamon.tiles.chosenOnceReplaced
import io.github.elaizes.elamon.widget.machinesChanged

/** Where the pairing screen is: finding the computer, then asking it for a token. */
sealed interface PairStep {
	data object Connecting : PairStep
	data class Ready(val host: String, val hello: Hello, val fingerprint: String) : PairStep
	data class Failed(@StringRes val message: Int) : PairStep
}

data class PairState(
	val step: PairStep = PairStep.Connecting,
	/** The request for a token is out. */
	val busy: Boolean = false,
	/** It has been out a while: the computer is asking whether to allow this phone. */
	val confirmOnComputer: Boolean = false,
	@StringRes val codeError: Int? = null,
	/** Paired and saved: the screen moves on to the computer. */
	val paired: Machine? = null,
)

/**
 * The computer adds the phone as it answers the pairing request, so that request and saving its
 * answer run here, past the screen: rotating the phone or leaving can't lose the token.
 */
internal val pairingScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)

class PairViewModel(app: Application, private val target: PairTarget) : AndroidViewModel(app) {
	private val _state = MutableStateFlow(PairState())
	val state: StateFlow<PairState> = _state.asStateFlow()

	private var probe: Job? = null

	/** The code typed so far: kept through a rotation, never saved (the process gone, it is asked again). */
	val code = mutableStateOf(target.code.orEmpty())

	init {
		connect()
	}

	/** Finds the computer on one of its addresses and reads the certificate it presents. */
	fun connect() {
		probe?.cancel()
		_state.update { it.copy(step = PairStep.Connecting, codeError = null) }
		probe = viewModelScope.launch {
			val step = try {
				val reached = ElamondClient.firstReachable(target.hosts, target.port, target.fingerprint, target.id)
				if (reached == null) {
					PairStep.Failed(R.string.pair_unreachable)
				} else {
					val (client, hello) = reached
					val fp = client.seenCertificate.get().orEmpty()
					// An empty announcement is none: the digits are compared by eye instead.
					val prefix = target.fingerprintPrefix?.takeIf { it.isNotEmpty() }
					when {
						// Kept under it, and compared with what the computer answers to pairing.
						!isServiceId(hello.id) -> PairStep.Failed(R.string.pair_bad_id)
						fp.length != Limits.FINGERPRINT_HEX -> PairStep.Failed(R.string.pair_unreachable)
						prefix != null && !fp.startsWith(prefix.lowercase()) -> PairStep.Failed(R.string.pair_cert_mismatch)
						else -> PairStep.Ready(client.host, hello, fp)
					}
				}
			} catch (e: CancellationException) {
				throw e
			} catch (e: ElamondException) {
				PairStep.Failed(if (e.kind == ElamondException.Kind.CertificateChanged) R.string.pair_cert_mismatch else R.string.pair_unreachable)
			}
			_state.update { it.copy(step = step) }
		}
	}

	/**
	 * Asks for a token with [code]; only ever on the user's word, never by itself. A computer here
	 * under the same id with another certificate is replaced by the pairing.
	 */
	fun pair(code: String) {
		val s = _state.value
		val ready = s.step as? PairStep.Ready ?: return
		if (s.busy || s.paired != null || !isServiceId(ready.hello.id)) return
		val digits = code.filter { it in '0'..'9' }
		if (digits.length != Limits.PAIRING_DIGITS) return
		val app = getApplication<Application>()
		val store = MachineStore.get(app)
		_state.update { it.copy(busy = true, confirmOnComputer = false, codeError = null) }
		val device = deviceName(app)
		pairingScope.launch {
			// elamond holds the answer until the computer allows the phone: said after a moment.
			val slow = launch {
				delay(Limits.PAIR_APPROVAL_HINT_MS)
				_state.update { if (it.busy) it.copy(confirmOnComputer = true) else it }
			}
			// Sent the proof of the pairing before: once the computer lets the phone in, that one has ended.
			var sentPrevious = false
			try {
				// Pinned to the certificate just seen, so it can't be swapped between the two requests.
				val client = ElamondClient(ready.host, target.port, ready.fingerprint)
				// Pairing again with a computer it trusts, the phone proves it is the one paired before: the
				// computer gives the new entry the old one's profile, and unpairs the old.
				val existing = store.get(ready.hello.id)
				val token = existing?.let { withContext(Dispatchers.Default) { store.token(it) } }
				val previous = previousPairing(ready.hello.id, ready.fingerprint, existing, token)
				sentPrevious = previous != null
				val resp = client.pair(digits, device, previous)
				// The answer is the computer's that said hello, or nothing of it is kept.
				val id = pairedId(ready.hello.id, resp.id)
				if (id == null) {
					_state.update { it.copy(busy = false, confirmOnComputer = false, codeError = R.string.pair_other_id) }
					return@launch
				}
				val machine = Machine(
					id = id,
					name = cleanName(resp.name).ifEmpty { ready.hello.name },
					// Where the computer says it is now, too: a phone paired on one network finds it on another.
					hosts = withEndpoints(target.hostsToKeep(ready.host), ready.host, resp.endpoints),
					port = target.port,
					fingerprint = ready.fingerprint,
					lastHost = ready.host,
					clientId = resp.clientId.ifEmpty { null },
				)
				// Written to disk before the screen moves on.
				withContext(Dispatchers.IO) { store.put(machine, resp.token, replacing = target.replaces) }
				Settings.get(app).run { setTilesMachine(chosenOnceReplaced(target.replaces, machine.id, tilesMachine())) }
				// A widget without a computer of its own shows the first paired.
				machinesChanged(app)
				// Paired again under a new id (its service was reset): nothing of the entry it replaced stays.
				leftBehind(target.replaces, machine.id)?.let { forgetKept(app, it) }
				_state.update { it.copy(busy = false, confirmOnComputer = false, paired = machine) }
			} catch (e: CancellationException) {
				throw e
			} catch (e: Exception) {
				val error = if ((e as? ElamondException)?.code == "too_many_phones") R.string.pair_too_many_phones else when ((e as? ElamondException)?.kind) {
					ElamondException.Kind.WrongCode -> R.string.pair_wrong_code
					ElamondException.Kind.NoPairing -> R.string.pair_no_pairing
					ElamondException.Kind.PairDeclined -> R.string.pair_declined
					// Paired on the computer, but the token couldn't be kept (the key store, or the disk): nothing was saved.
					// Pairing again, the pairing before may have ended with it: then only pairing anew helps.
					else -> when (e) {
						is KeystoreException -> if (sentPrevious) R.string.pair_again_not_kept else R.string.pair_keystore
						is ElamondException -> if (sentPrevious) R.string.pair_again_unreachable else R.string.pair_unreachable
						else -> if (sentPrevious) R.string.pair_again_not_kept else R.string.pair_not_saved
					}
				}
				_state.update { it.copy(busy = false, confirmOnComputer = false, codeError = error) }
			} finally {
				slow.cancel()
			}
		}
	}

	class Factory(private val app: Application, private val target: PairTarget) : ViewModelProvider.Factory {
		@Suppress("UNCHECKED_CAST")
		override fun <T : ViewModel> create(modelClass: Class<T>): T = PairViewModel(app, target) as T
	}
}

/** What the computer's list of paired phones will call this one, when it pairs. */
fun deviceName(context: Context): String =
	runCatching { android.provider.Settings.Global.getString(context.contentResolver, "device_name") }.getOrNull()
		?.takeIf { it.isNotBlank() }
		?: listOf(Build.MANUFACTURER.replaceFirstChar { it.uppercase() }, Build.MODEL).distinct().joinToString(" ")
