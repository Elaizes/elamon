package io.github.elaizes.elamon.tiles

import java.io.File
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import io.github.elaizes.elamon.Message
import io.github.elaizes.elamon.data.Dashboard
import io.github.elaizes.elamon.data.Machine
import io.github.elaizes.elamon.data.ProtocolJson
import io.github.elaizes.elamon.data.UiDoc
import io.github.elaizes.elamon.data.Widget
import io.github.elaizes.elamon.data.WidgetState
import io.github.elaizes.elamon.ui.tapOf

/** The Quick Settings tiles: what each of the four runs, from the profile's `tiles` dashboard (fixtures/0.10). */
class TileSlotsTest {
	private val fixtures = File(System.getProperty("elamon.fixtures") ?: error("elamon.fixtures isn't set; run the tests through Gradle"))
	private val ui = ProtocolJson.decodeFromString(UiDoc.serializer(), File(fixtures, "0.10/ui-displays.json").readText())

	@Test
	fun theFirstFourButtonsAndTogglesInOrder() {
		val slots = tileSlots(ui)
		assertEquals(listOf("tiles/server", "tiles/desktop", "tiles/saver", "tiles/panel"), slots.map { it.widget.id })
		// Named and drawn as the widget, else as its action.
		assertEquals(listOf("Server", "Desktop", "Power saver", "Panel"), slots.map { it.label })
		assertEquals(listOf("leaf", "laptop", "bolt", "monitor"), slots.map { it.icon })
		assertEquals(listOf(false, false, true, true), slots.map { it.toggle })
	}

	@Test
	fun noDashboardNoActions() {
		assertEquals(emptyList(), tileSlots(ui.copy(profile = ui.profile.copy(android = ui.profile.android.copy(tiles = "")))))
		// Named, but not one this phone's role sees.
		assertEquals(emptyList(), tileSlots(ui.copy(dashboards = ui.dashboards.filter { it.id != "tiles" })))
	}

	@Test
	fun aPageToOpenOrAnActionNotOfferedIsNoTile() {
		val more = listOf(
			Widget("t/open", "button", label = "More", open = "control"),
			Widget("t/gone", "button", label = "Gone", action = "nothing.here"),
			Widget("t/g", "group", widgets = listOf(Widget("t/lock", "button", label = "Lock", action = "power.lock"))),
		) + (1..4).map { Widget("t/$it", "button", label = "Extra $it", action = "power.suspend") }
		val doc = ui.copy(dashboards = ui.dashboards.map { if (it.id == "tiles") Dashboard("tiles", widgets = more) else it })
		// Groups opened out in place; four at most.
		assertEquals(listOf("t/lock", "t/1", "t/2", "t/3"), tileSlots(doc).map { it.widget.id })
	}

	@Test
	fun aForgottenComputersTilesActOnNoOther() {
		val (a, b, c) = listOf("a", "b", "c").map { Machine(it.repeat(32), it, listOf("192.0.2.1"), 47823, "f") }
		assertEquals(b, actsOn(b.id, listOf(a, b)))
		// None chosen yet: the first paired.
		assertEquals(a, actsOn(null, listOf(a, b)))
		// The chosen one forgotten: none of those left, until one is chosen.
		assertNull(actsOn(c.id, listOf(a, b)))
		// One left, or the only one there ever was: the tiles are its.
		assertEquals(a, actsOn(c.id, listOf(a)))
		assertEquals(a, actsOn(null, listOf(a)))
		assertNull(actsOn(a.id, emptyList()))
	}

	@Test
	fun forgettingTheTilesComputerNeverHandsThemToAnother() {
		val (a, b, c) = listOf("a", "b", "c").map { Machine(it.repeat(32), it, listOf("192.0.2.1"), 47823, "f") }
		val all = listOf(a, b, c)
		// What the tiles act on once [gone] are forgotten one by one, and then [added] paired.
		fun after(chosen: String?, vararg gone: Machine, added: List<Machine> = emptyList()): Machine? {
			var kept = chosen
			var paired = all
			for (m in gone) {
				kept = chosenAfter(m.id, kept, paired)
				paired = paired - m
			}
			return actsOn(kept, paired + added)
		}
		// The one they acted on, chosen or only the first: none of the several left.
		assertNull(after(b.id, b))
		assertNull(after(null, a))
		// Another one: as it was.
		assertEquals(b, after(b.id, a))
		assertEquals(a, after(null, b))
		// One left: the tiles are its, and stay so as another is paired.
		assertEquals(c, after(null, a, b))
		assertEquals(c, after(b.id, b, a, added = listOf(a)))
		// None left: as before the first was paired.
		assertEquals(b, after(null, a, b, c, added = listOf(b, a)))
	}

	@Test
	fun theTilesComputerPairedAgainUnderANewIdKeepsThem() {
		val (a, b, c) = listOf("a", "b", "c").map { Machine(it.repeat(32), it, listOf("192.0.2.1"), 47823, "f") }
		// Its service reset, [b] is [c] now, in its place in the list.
		assertEquals(c, actsOn(chosenOnceReplaced(b.id, c.id, b.id), listOf(a, c)))
		// Another's, or none chosen: as it was, and nothing replaced is no choice.
		assertEquals(a, actsOn(chosenOnceReplaced(b.id, c.id, a.id), listOf(a, c)))
		assertNull(chosenOnceReplaced(b.id, c.id, null))
		assertNull(chosenOnceReplaced(null, c.id, null))
		assertEquals(b.id, chosenOnceReplaced(null, c.id, b.id))
	}

	@Test
	fun aComputerOutOfReachIsWaitedForOnce() = runTest {
		var clock = 0L
		var asks = 0
		val shared = Shared<String> { clock }
		// The panel opens on four tiles; the computer is given up on after eight seconds.
		suspend fun tile(of: String = "a", answer: String? = null) = shared.read(of) { asks++; clock += 8_000; answer }
		repeat(4) { assertNull(tile()) }
		assertEquals(1, asks)
		// Another computer, or one that long ago: asked again.
		assertEquals("b", tile("b", "b"))
		clock += 5_000
		assertEquals("later", tile("b", "later"))
		assertEquals(3, asks)
		// An action ended, before or while the answer was on its way: asked again.
		shared.forget()
		shared.read("b") { asks++; shared.forget(); "from before" }
		assertEquals("after", tile("b", "after"))
		assertEquals(5, asks)
	}

	@Test
	fun aReadingFromBeforeAnActionDoesntTurnItsToggleBack() {
		val a = "a".repeat(32)
		val key = tileKey(a, "tiles/panel")
		// One computer's toggle is never another's, the same dashboard as it may be.
		assertNotEquals(key, tileKey("b".repeat(32), "tiles/panel"))
		assertTrue(TileMemory.readable(key, 100))
		// While its action runs, and from a reading begun before it ended, its state isn't taken.
		TileMemory.running += key
		assertFalse(TileMemory.readable(key, 100))
		TileMemory.running -= key
		TileMemory.notes[key] = TileNote(Message.Res(0), at = 200)
		assertFalse(TileMemory.readable(key, 150))
		assertTrue(TileMemory.readable(key, 250))
		TileMemory.notes.remove(key)
	}

	@Test
	fun aToggleWithoutAValueIsTurnedOnByEveryTap() {
		val panel = tileSlots(ui)[3]
		val key = tileKey("a".repeat(32), panel.widget.id)
		// What a tap sends, run and done.
		fun tap(): String {
			val on = TileMemory.on[key] == true
			return tapOf(panel.widget, panel.action, on).params.getValue(panel.widget.param!!).toString().also { TileMemory.turned(key, !on) }
		}
		val (turnOn, turnOff) = listOf(false, true).map { tapOf(panel.widget, panel.action, it).params.getValue(panel.widget.param!!).toString() }
		try {
			TileMemory.read(key, panel.widget, WidgetState())
			assertEquals(listOf(turnOn, turnOn, turnOn), List(3) { tap() })
			// One with a value goes from one to the other, read again meanwhile or not.
			TileMemory.read(key, panel.widget, WidgetState(v = panel.widget.on ?: JsonPrimitive(true)))
			assertEquals(listOf(turnOff, turnOn, turnOff), List(3) { tap() })
			// Its value taken out of the settings since.
			TileMemory.read(key, panel.widget, WidgetState())
			assertEquals(listOf(turnOn, turnOn), List(2) { tap() })
		} finally {
			TileMemory.on.remove(key)
		}
	}

	@Test
	fun whatAsksFirstOpensTheAppsAskingTheRestRunsAtOnce() {
		val (server, _, saver, panel) = tileSlots(ui)
		// The mode is confirmed and unlocked for, as the computer says.
		assertTrue(asksFirst(server, tapOf(server.widget, server.action, on = false).params))
		// The power profile asks nothing: it runs from the tile.
		assertFalse(asksFirst(saver, tapOf(saver.widget, saver.action, on = false).params))
		// Turning a monitor off or on is confirmed.
		assertTrue(asksFirst(panel, tapOf(panel.widget, panel.action, on = true).params))
		// Values the widget leaves open are asked for.
		val open = server.copy(widget = server.widget.copy(params = null))
		assertTrue(asksFirst(open.copy(action = open.action.copy(confirm = false, unlock = false)), JsonObject(emptyMap())))
		assertFalse(asksFirst(open.copy(action = open.action.copy(confirm = false, unlock = false)), JsonObject(mapOf("mode" to JsonPrimitive("server")))))
	}
}
