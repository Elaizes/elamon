package io.github.elaizes.elamon

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonObject
import io.github.elaizes.elamon.data.EditorDashboard
import io.github.elaizes.elamon.data.EditorDescription
import io.github.elaizes.elamon.data.EditorProfile
import io.github.elaizes.elamon.data.Mistake

/** The editor's state as the draft changes and as what it opens is read again. */
class EditorStateTest {
	private fun obj(text: String): JsonObject = Json.parseToJsonElement(text).jsonObject

	@Test
	fun aWritesMistakesGoOnceTheDraftChanges() {
		val wrong = Mistake(file = "elamond.d/zz-editor.toml", line = 3, path = "dashboards.mine.widgets[0].max", message = "should be a number")
		val preview = Mistake(path = "dashboards.mine.title", message = "is needed")
		val s = EditorState(draft = obj("""{"title":"Mine"}"""), mistakes = listOf(wrong), previewMistakes = listOf(preview))
		val fixed = edited(s, obj("""{"title":"Mine","widgets":[]}"""))
		assertEquals(obj("""{"title":"Mine","widgets":[]}"""), fixed.draft)
		assertEquals(emptyList(), fixed.mistakes)
		// The preview's are the preview's own, until it finds none.
		assertEquals(listOf(preview), fixed.previewMistakes)
	}

	@Test
	fun aWritesOwnHashIsWhatTheNextOneNames() {
		// The description isn't read again yet, or couldn't be: a new dashboard, then its tab, then another save.
		val desc = EditorDescription(
			hash = "h0",
			profile = "phone",
			dashboards = listOf(EditorDashboard("cpu", def = obj("""{"title":"CPU"}"""))),
			profiles = listOf(EditorProfile("phone", def = obj("""{"dashboards":["cpu"]}"""))),
		)
		val board = written(desc, Editing.Board("mine", isNew = true), obj("""{"title":"Mine"}"""), "h1")
		assertEquals("h1", board.hash)
		assertEquals(obj("""{"title":"Mine"}"""), board.dashboard("mine")?.def)
		assertEquals("Mine", board.dashboard("mine")?.title)
		assertEquals(desc.dashboards, board.dashboards.dropLast(1))
		val tabs = written(board, Editing.Tabs("phone"), obj("""{"dashboards":["cpu","mine"]}"""), "h2")
		assertEquals("h2", tabs.hash)
		// The next dashboard's tab goes after this one's, not over it.
		assertEquals(obj("""{"dashboards":["cpu","mine"]}"""), tabs.profile("phone")?.def)
		// Written again: once in the list, in its place.
		assertEquals(listOf("cpu", "mine"), written(tabs, Editing.Board("cpu"), obj("""{"title":"Processor"}"""), "h3").dashboards.map { it.id })
	}

	@Test
	fun whatIsGoneFromTheSettingsIsSaid() {
		val why = Message.Text("“mine” isn't in this computer's settings")
		// Nothing open yet: the screen says it.
		val (first, said) = notInSettings(EditorState(loading = false), why)
		assertEquals(why, first.failed)
		assertNull(said)
		// Read again with something open: it stays as it was, and is said.
		val open = EditorState(loading = false, editing = Editing.Board("mine"), draft = obj("""{"title":"Mine"}"""), base = obj("""{"title":"Mine"}"""))
		val (again, told) = notInSettings(open, why)
		assertEquals(open, again)
		assertEquals(why, told)
	}
}
