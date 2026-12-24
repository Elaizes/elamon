package io.github.elaizes.elamon

import androidx.lifecycle.SavedStateHandle
import androidx.lifecycle.ViewModel
import io.github.elaizes.elamon.data.DEFAULT_PORT
import io.github.elaizes.elamon.data.Machine
import io.github.elaizes.elamon.data.PairTarget
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

/** A14: the screen stack in the activity's saved state, through the process dying in the background. */
class NavTest {
	private val target = PairTarget(hosts = listOf("192.0.2.7"), port = DEFAULT_PORT, name = "Desk", id = null, fingerprint = "ab".repeat(32), code = "123456")

	/** The saved state as a process brought back has it: what the first Nav left. */
	private fun cameBack(saved: SavedStateHandle) = Nav(SavedStateHandle(saved.keys().associateWith { saved.get<Any>(it) }))

	@Test
	fun theStackComesBackAsItWasLeft() {
		val saved = SavedStateHandle()
		val nav = Nav(saved)
		nav.push(Screen.Machine("a"))
		nav.push(Screen.Settings("a"))
		assertEquals(listOf(Screen.Home, Screen.Machine("a"), Screen.Settings("a")), cameBack(saved).stack.toList())
		// Back on the computer, then its editor of a dashboard.
		nav.pop()
		nav.push(Screen.Editor("a", "cpu"))
		assertEquals(Screen.Editor("a", "cpu"), cameBack(saved).top)
		// Nothing kept: home alone.
		assertEquals(listOf<Screen>(Screen.Home), Nav(SavedStateHandle()).stack.toList())
	}

	@Test
	fun anEditorOpenedFromHomesSettingsKeepsItsComputer() {
		val nav = Nav(SavedStateHandle())
		var cleared = false
		val settings = Screen.Settings()
		val editor = Screen.Editor("a", tabs = true)
		nav.push(settings)
		nav.attach(settings)
		nav.push(editor)
		nav.attach(editor)
		// The editor draws with the computer's view model, whose own screen isn't open.
		nav.owner(Screen.Machine("a")).viewModelStore.put("vm", object : ViewModel() {
			override fun onCleared() {
				cleared = true
			}
		})
		// Settings has gone from the screen: the editor still has it. Left, it goes too.
		nav.detach(settings)
		assertFalse(cleared)
		nav.pop()
		nav.detach(editor)
		assertTrue(cleared)
	}

	@Test
	fun aPairingComesBackWithoutItsCodeAndNotOnceDone() {
		val saved = SavedStateHandle()
		Nav(saved).push(Screen.Pair(target))
		val back = cameBack(saved)
		assertEquals(Screen.Pair(target.copy(code = null)), back.top)
		// Paired meanwhile (the request went on as the app was gone): not shown again.
		back.cameBack(listOf(Machine(id = "a", name = "Desk", hosts = listOf("192.0.2.7"), port = DEFAULT_PORT, fingerprint = "AB".repeat(32))))
		assertEquals(listOf<Screen>(Screen.Home), back.stack.toList())
	}

	@Test
	fun aTurnOfThePhoneKeepsAPairingAgainOpen() {
		// A158: the activity made anew, the same Nav: pairing again with a computer already paired stays.
		val nav = Nav(SavedStateHandle())
		nav.push(Screen.Pair(target))
		nav.cameBack(listOf(Machine(id = "a", name = "Desk", hosts = listOf("192.0.2.7"), port = DEFAULT_PORT, fingerprint = target.fingerprint!!)))
		assertEquals(Screen.Pair(target), nav.top)
	}
}
