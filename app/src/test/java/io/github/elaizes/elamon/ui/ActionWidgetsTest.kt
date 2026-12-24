package io.github.elaizes.elamon.ui

import java.io.File
import io.github.elaizes.elamon.R
import io.github.elaizes.elamon.data.Action
import io.github.elaizes.elamon.data.ActionResult
import io.github.elaizes.elamon.data.Params
import io.github.elaizes.elamon.data.ProtocolJson
import io.github.elaizes.elamon.data.UiDoc
import io.github.elaizes.elamon.data.Widget
import io.github.elaizes.elamon.data.WidgetState
import io.github.elaizes.elamon.runKey
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive

class ActionWidgetsTest {
	private val fixtures = File(System.getProperty("elamon.fixtures") ?: error("elamon.fixtures isn't set; run the tests through Gradle"))

	@Test
	fun aSliderOfManyStepsHasNoTicks() {
		assertEquals(19, sliderSteps(0.0, 100.0, 5.0))
		assertEquals(100, sliderSteps(0.0, 101.0, 1.0))
		assertEquals(0, sliderSteps(0.0, 100.0, null))
		// 0–1000 by 1: a hundred ticks reached only every tenth value; without them it reaches each.
		assertEquals(0, sliderSteps(0.0, 1000.0, 1.0))
	}

	@Test
	fun aButtonWhoseActionRunsTakesNoTap() {
		assertTrue(takesTap(enabled = true, running = false))
		assertFalse(takesTap(enabled = false, running = false))
		// Tapped again while it runs, it would ask again, and the run would be dropped.
		assertFalse(takesTap(enabled = true, running = true))
	}

	@Test
	fun aButtonShowsHowItEndedOnlyOnceItHas() {
		val done = ActionResult(exitCode = 0, output = "hello")
		assertEquals(done, shownResult(running = false, result = done))
		// Run again: the spinner in the icon's place says so, and the last outcome isn't shown meanwhile.
		assertNull(shownResult(running = true, result = done))
		assertNull(shownResult(running = false, result = null))
	}

	@Test
	fun widgetsOfOneActionRunEachOnItsOwn() {
		// Two buttons of a station's command, each with its own: one running doesn't stop the other, nor shows its end.
		fun cmd(c: String) = JsonObject(mapOf("cmd" to JsonPrimitive(c), "arg" to JsonPrimitive(1)))
		val on = runKey("nut.command.eco", cmd("load.on"))
		assertNotEquals(on, runKey("nut.command.eco", cmd("load.off")))
		// The same values are the same run, whatever their order: the same button on another dashboard.
		assertEquals(on, runKey("nut.command.eco", JsonObject(mapOf("arg" to JsonPrimitive(1), "cmd" to JsonPrimitive("load.on")))))
		// A switch and a slider of one action, each setting a parameter of its own.
		assertNotEquals(runKey("fan", null, "on"), runKey("fan", null, "speed"))
		assertEquals("mode", runKey("mode", JsonObject(emptyMap())))
		assertEquals("mode", runKey("mode", null))
	}

	@Test
	fun aSettingWithoutAValueWorksUnlessTheComputerSaysItCant() {
		val mode = Action("mode", "Mode", kind = "actions")
		for ((type, v) in listOf("toggle" to JsonPrimitive("off"), "select" to JsonPrimitive("fast"), "slider" to JsonPrimitive(40))) {
			val w = Widget("w", type, action = "mode", param = "state")
			assertTrue(settable(w, mode, WidgetState(v = v, enabled = true), control = true), type)
			// The settings name no value: nothing to show, and it works.
			assertTrue(settable(w, mode, WidgetState(enabled = true), control = true), type)
			// The value it names is gone: the computer says so.
			assertFalse(settable(w, mode, WidgetState(enabled = false), control = true), type)
			// Not read yet, control off, no action for this phone's role, no parameter to set.
			assertFalse(settable(w, mode, null, control = true), type)
			assertFalse(settable(w, mode, WidgetState(v = v, enabled = true), control = false), type)
			assertFalse(settable(w, null, WidgetState(v = v, enabled = true), control = true), type)
			assertFalse(settable(w.copy(param = null), mode, WidgetState(v = v, enabled = true), control = true), type)
		}
		// A switch without a value is drawn off, and a tap sets it on.
		val w = Widget("w", "toggle", action = "mode", param = "state", on = JsonPrimitive("go"), off = JsonPrimitive("stop"))
		val s = WidgetState(enabled = true)
		assertFalse(toggledOn(w, s))
		assertEquals(JsonObject(mapOf("state" to JsonPrimitive("go"))), tapOf(w, mode, toggledOn(w, s)).params)
	}

	@Test
	fun aSliderWithoutAValueStaysWhereItWasLeft() {
		assertEquals(40.0, sliderAt(40.0, left = 70.0, min = 10.0, enabled = true))
		assertEquals(10.0, sliderAt(null, left = null, min = 10.0, enabled = true))
		assertEquals(70.0, sliderAt(null, left = 70.0, min = 10.0, enabled = true))
		assertEquals(10.0, sliderAt(null, left = 70.0, min = 10.0, enabled = false))
	}

	@Test
	fun whatTheFormGaveIsNamedInWhatAsksNext() {
		// A107: a button that leaves the mode open asked "Mode?", where a select asks "Mode: Server?".
		val ui = ProtocolJson.decodeFromString(UiDoc.serializer(), File(fixtures, "ui.json").readText())
		val mode = ui.action("mode")!!
		val asked = Params.asked(mode, JsonObject(emptyMap()))
		assertEquals("Mode: Server", phraseWith("Mode", asked, JsonObject(mapOf("mode" to JsonPrimitive("server")))))
		// A number with its unit; several, each by its name; nothing given, the phrase alone.
		val fan = ui.action("fan")!!
		assertEquals("Fan speed: 50%", phraseWith("Fan speed", Params.asked(fan, JsonObject(emptyMap())), JsonObject(mapOf("speed" to JsonPrimitive(50)))))
		val both = JsonObject(mapOf("mode" to JsonPrimitive("desktop"), "speed" to JsonPrimitive(25)))
		assertEquals("Run: Mode Desktop, Speed 25%", phraseWith("Run", mode.params + fan.params, both))
		assertEquals("Mode", phraseWith("Mode", asked, JsonObject(emptyMap())))
		assertEquals("Mode", phraseWith("Mode", emptyList(), JsonObject(mapOf("mode" to JsonPrimitive("server")))))
		assertNull(valueWords(mode.params.single(), JsonNull))
	}

	@Test
	fun aToggleNamesTheChoiceItTurnsTo() {
		val ui = ProtocolJson.decodeFromString(UiDoc.serializer(), File(fixtures, "0.10/ui-displays.json").readText())
		val state = ui.action("display.output.DP-1")!!.params.single()
		assertEquals("DP-1: Off", togglePhrase("DP-1", state, JsonPrimitive("off")))
		assertEquals("DP-1: On", togglePhrase("DP-1", state, JsonPrimitive("on")))
		// A choice called as the toggle is, said once; a parameter that isn't a choice, the label alone.
		val profile = ui.action("profile.set")!!.params.single()
		assertEquals("Power saver", togglePhrase("Power saver", profile, JsonPrimitive("power-saver")))
		assertEquals("Power saver: Balanced", togglePhrase("Power saver", profile, JsonPrimitive("balanced")))
		assertEquals("Mute", togglePhrase("Mute", null, JsonPrimitive(true)))
	}

	@Test
	fun controlOffForAReasonOfALaterServiceIsOnlyNamed() {
		assertEquals(R.string.control_off_other to null, controlOffWords("later"))
		for (known in listOf(null, "settings")) assertEquals(R.string.control_off_body to "control = true", controlOffWords(known))
		assertEquals("elamond control on", controlOffWords("held_off").second)
		assertEquals("elamond check", controlOffWords("settings_unreadable").second)
	}
}
