package io.github.elaizes.elamon.data

import java.io.File
import java.nio.file.Files
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive

/** The last ui of each computer, its readings and its profile, kept to start with and to show while offline. */
class UiCacheTest {
	private val fixtures = File(System.getProperty("elamon.fixtures") ?: error("elamon.fixtures isn't set; run the tests through Gradle"))
	private val ui = ProtocolJson.decodeFromString(UiDoc.serializer(), File(fixtures, "ui.json").readText())
	private val data = ProtocolJson.decodeFromString(StreamLine.serializer(), File(fixtures, "stream-data.json").readText()) as DataLine
	private val id = "0123456789abcdef0123456789abcdef"

	private fun dir(): File = Files.createTempDirectory("ui-cache").toFile().also { it.deleteOnExit() }

	@Test
	fun keptAndReadBack() = runTest {
		val d = dir()
		val cache = UiCache(d)
		assertNull(cache.ui(id))
		assertEquals(emptyMap(), cache.data(id))
		cache.putUi(id, ui)
		cache.putData(id, mapOf("home" to data))
		assertEquals(ui, cache.ui(id))
		// The readings without their history (the graphs ask for theirs again).
		val kept = cache.data(id).getValue("home")
		assertEquals(data.copy(history = null), kept)
		assertEquals(ui.profile, cache.profiles.value[id])
		// Another run reads the profiles at once, before anything is asked.
		assertEquals(mapOf(id to ui.profile), UiCache(d).profiles.value)
	}

	@Test
	fun aForgottenComputerLeavesNothing() = runTest {
		val d = dir()
		val cache = UiCache(d)
		cache.putUi(id, ui)
		cache.putData(id, mapOf("home" to data))
		cache.remove(id)
		assertNull(cache.ui(id))
		assertEquals(emptyMap(), cache.data(id))
		assertEquals(emptyMap(), cache.profiles.value)
		assertTrue(d.listFiles().orEmpty().isEmpty())
	}

	@Test
	fun anAnswerFromBeforeTheComputerWasForgottenIsntKept() = runTest {
		val d = dir()
		val cache = UiCache(d)
		// Asked before Forget computer, answered after it: the screen's ui, the readings it kept going away.
		val before = cache.ticket(id)
		cache.remove(id)
		cache.putUi(id, ui, before)
		cache.putData(id, mapOf("home" to data), before)
		assertTrue(d.listFiles().orEmpty().isEmpty())
		assertNull(cache.ui(id))
		assertEquals(emptyMap(), cache.profiles.value)
		// Paired again: what is asked from now on is kept again.
		cache.putUi(id, ui, cache.ticket(id))
		assertEquals(ui, cache.ui(id))
	}

	@Test
	fun aUiIsReadFromItsFileOnce() = runTest {
		val d = dir()
		UiCache(d).putUi(id, ui)
		val cache = UiCache(d)
		val first = cache.ui(id)
		assertEquals(ui, first)
		// Every look after the first is the document already read, not the file decoded again.
		File(d, "$id.ui.json").writeText("{broken")
		assertTrue(first === cache.ui(id))
		cache.remove(id)
		assertNull(cache.ui(id))
	}

	@Test
	fun aUiKeptWithTheSameProfileIsTold() = runTest {
		val d = dir()
		UiCache(d).putUi(id, ui)
		val cache = UiCache(d)
		val told = Channel<UiDoc?>(Channel.UNLIMITED)
		val telling = launch { cache.uis(id).collect { told.send(it) } }
		assertEquals(ui, told.receive())
		// The computer's own interval changed, or the editor taken from the phone's role: the profile is as it was.
		val changed = ui.copy(version = "later", service = ui.service.copy(intervalMs = 9_000, features = emptyList()))
		cache.putUi(id, changed)
		assertEquals(changed, withTimeoutOrNull(1_000) { told.receive() })
		cache.remove(id)
		assertNull(told.receive())
		telling.cancel()
	}

	@Test
	fun whatNoLongerReadsIsAskedForAgain() = runTest {
		val d = dir()
		File(d, "$id.ui.json").writeText("{broken")
		File(d, "$id.profile.json").writeText("[]")
		val cache = UiCache(d)
		assertNull(cache.ui(id))
		assertEquals(emptyMap(), cache.profiles.value)
	}

	@Test
	fun onlyAServicesIdNamesAFile() = runTest {
		val d = dir()
		val cache = UiCache(d)
		cache.putUi("../escape", ui)
		assertNull(cache.ui("../escape"))
		assertTrue(d.listFiles().orEmpty().isEmpty())
		assertTrue(!File(d.parentFile, "escape.ui.json").exists())
	}
}
