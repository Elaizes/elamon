package io.github.elaizes.elamon

import androidx.lifecycle.Lifecycle
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.channels.Channel
import io.github.elaizes.elamon.data.Limits

/**
 * One-line results and errors for a screen's snackbar, kept until the screen has shown them: across
 * a rotation, and while the app is away.
 */
class Lines<T> {
	private val channel = Channel<T>(capacity = Limits.MESSAGES_KEPT, onBufferOverflow = BufferOverflow.DROP_OLDEST)

	fun say(line: T) {
		channel.trySend(line)
	}

	/**
	 * Shows each line with [show], one after another, for as long as [lifecycle]'s screen lives, and
	 * taken only while it is in front: Home pauses a screen at once, but it is stopped only seconds
	 * later, and a line said in between went unseen (G211). One cut short as the screen goes is
	 * given back, and said once it is there again.
	 */
	suspend fun showIn(lifecycle: Lifecycle, show: suspend (T) -> Unit) = lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
		for (line in channel) {
			try {
				show(line)
			} catch (e: CancellationException) {
				say(line)
				throw e
			}
		}
	}
}
