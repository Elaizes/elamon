package io.github.elaizes.elamon

import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import kotlin.test.AfterTest
import kotlin.test.BeforeTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain

/** What a screen's snackbar says: only while the screen is in front, and nothing lost while it isn't. */
@OptIn(ExperimentalCoroutinesApi::class)
class LinesTest {
	private val main = StandardTestDispatcher()

	@BeforeTest fun mainThread() = Dispatchers.setMain(main)
	@AfterTest fun noMainThread() = Dispatchers.resetMain()

	private class Screen : LifecycleOwner {
		override val lifecycle = LifecycleRegistry.createUnsafe(this)
	}

	@Test
	fun aLineSaidWhileTheAppIsAwayIsShownOnceItIsBack() = runTest(main) {
		val screen = Screen()
		val lines = Lines<String>()
		val shown = mutableListOf<String>()
		val gone = CompletableDeferred<Unit>()
		val job = launch {
			lines.showIn(screen.lifecycle) {
				shown += it
				if (it == "cut short" && shown.count { s -> s == it } == 1) gone.await()
			}
		}
		// Paused: seen, maybe, but not in front any more.
		screen.lifecycle.currentState = Lifecycle.State.STARTED
		lines.say("done")
		runCurrent()
		assertEquals(emptyList(), shown)
		screen.lifecycle.currentState = Lifecycle.State.RESUMED
		runCurrent()
		assertEquals(listOf("done"), shown)
		// On screen as the app goes home: said again once it is back, each line once else.
		lines.say("cut short")
		runCurrent()
		screen.lifecycle.currentState = Lifecycle.State.STARTED
		runCurrent()
		screen.lifecycle.currentState = Lifecycle.State.RESUMED
		runCurrent()
		assertEquals(listOf("done", "cut short", "cut short"), shown)
		job.cancel()
	}
}
