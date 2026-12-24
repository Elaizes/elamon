package io.github.elaizes.elamon

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue
import kotlinx.serialization.json.JsonObject
import io.github.elaizes.elamon.data.Action
import io.github.elaizes.elamon.data.ActionResult

/** What the app says once an action is done, by its kind. */
class ActionDoneTest {
	private val none = JsonObject(emptyMap())

	@Test
	fun theSettingsAndAStationsSayDone() {
		assertEquals(Message.Res(R.string.done_ran, listOf("Mode")), done(Action("mode", "Mode", kind = "actions"), none))
		// A station's command or setting: it answers once the station did it, which may take a while.
		assertEquals(Message.Res(R.string.done_ran, listOf("Charge limit (percent)")), done(Action("nut.set.eco.experimental.battery.charge.max", "Charge limit (percent)", kind = "nut"), none))
		// The volume shows by itself.
		assertNull(done(Action("volume.set", "Volume", kind = "media"), none))
		assertEquals(Message.Res(R.string.done_restarting), done(Action("power.reboot", "Restart", kind = "power"), none))
	}

	@Test
	fun aCommandIsSaidAsTheTilesSayIt() {
		val mode = Action("mode", "Mode", kind = "actions")
		assertEquals(Message.Res(R.string.done_ran, listOf("Mode")), afterRun(mode, none, ActionResult(exitCode = 0, output = "mode fast")))
		assertEquals(Message.Res(R.string.control_exit_code, listOf("3")), afterRun(mode, none, ActionResult(exitCode = 3)))
		assertEquals(Message.Res(R.string.control_timed_out), afterRun(mode, none, ActionResult(exitCode = null, timedOut = true)))
		// Ended by a signal (killed, crashed): no exit code, and not done.
		assertEquals(Message.Res(R.string.done_signalled, listOf("Mode")), afterRun(mode, none, ActionResult(exitCode = null, output = "as far as it got")))
	}

	@Test
	fun aCommandsOutputOpensByItselfOnlyWhereItFailed() {
		// Done: its output a tap away (G211).
		assertFalse(opensOutput(ActionResult(exitCode = 0, output = "mode fast")))
		// Ended by a signal: it didn't get to its end.
		assertTrue(opensOutput(ActionResult(exitCode = null, output = "")))
		assertTrue(opensOutput(ActionResult(exitCode = 3, output = "no such disk")))
		assertTrue(opensOutput(ActionResult(exitCode = null, timedOut = true, output = "still at it")))
	}
}
