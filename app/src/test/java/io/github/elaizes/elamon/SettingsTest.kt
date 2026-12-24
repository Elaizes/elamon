package io.github.elaizes.elamon

import java.io.File
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull
import io.github.elaizes.elamon.data.AndroidProfile
import io.github.elaizes.elamon.data.Machine
import io.github.elaizes.elamon.data.Profile
import io.github.elaizes.elamon.data.ProtocolJson
import io.github.elaizes.elamon.data.UiDoc

/** How the app looks and behaves, from the computers' profiles; and the settings 0.5 kept, as one. */
class SettingsTest {
	private val fixtures = File(System.getProperty("elamon.fixtures") ?: error("elamon.fixtures isn't set; run the tests through Gradle"))

	@Test
	fun theDefaultProfileIsTheAppsDefaults() {
		// Without a computer's profile, the app is as the built-in `default` profile says.
		assertEquals(Prefs(), Prefs.of(Profile()))
	}

	@Test
	fun theFixturesProfile() {
		val ui = ProtocolJson.decodeFromString(UiDoc.serializer(), File(fixtures, "ui.json").readText())
		val p = Prefs.of(ui.profile)
		assertEquals(ThemeMode.Dark, p.theme)
		assertEquals(true, p.pureBlack)
		assertEquals(false, p.dynamicColor)
		assertEquals(true, p.blur)
	}

	@Test
	fun whatAProfileSays() {
		val p = Prefs.of(
			Profile(
				theme = "light", animations = false,
				android = AndroidProfile(dynamicColor = false, blur = false, haptics = false, keepScreenOn = true),
			),
		)
		assertEquals(ThemeMode.Light, p.theme)
		assertEquals(false, p.animations)
		assertEquals(false, p.dynamicColor)
		assertEquals(false, p.blur)
		assertEquals(false, p.haptics)
		assertEquals(true, p.keepScreenOn)
		// A theme this app doesn't know follows the phone.
		assertEquals(ThemeMode.System, Prefs.of(Profile(theme = "sepia")).theme)
	}

	@Test
	fun theHomeScreenLooksAsTheFirstPairedComputer() {
		val a = Machine("a".repeat(32), "deskpc", listOf("192.0.2.1"), 47823, "f")
		val b = Machine("b".repeat(32), "laptop", listOf("192.0.2.2"), 47823, "f")
		val profiles = mapOf(a.id to Profile(theme = "dark"), b.id to Profile(theme = "light"))
		assertEquals(ThemeMode.Dark, prefsFor(Screen.Home, listOf(a, b), profiles).theme)
		// A computer's screen, and the settings opened from it, look as that computer says.
		assertEquals(ThemeMode.Light, prefsFor(Screen.Machine(b.id), listOf(a, b), profiles).theme)
		assertEquals(ThemeMode.Light, prefsFor(Screen.Settings(b.id), listOf(a, b), profiles).theme)
		assertEquals(ThemeMode.Dark, prefsFor(Screen.Settings(), listOf(a, b), profiles).theme)
		// One never reached yet, or none paired: the defaults.
		assertEquals(Prefs(), prefsFor(Screen.Home, listOf(b, a), mapOf(a.id to Profile(theme = "dark"))))
		assertEquals(Prefs(), prefsFor(Screen.Home, emptyList(), profiles))
	}

	@Test
	fun whatThePhoneSetsGoesOverEveryProfile() {
		val a = Machine("a".repeat(32), "deskpc", listOf("192.0.2.1"), 47823, "f")
		val b = Machine("b".repeat(32), "laptop", listOf("192.0.2.2"), 47823, "f")
		val light = Profile(theme = "light", animations = false, android = AndroidProfile(haptics = false))
		val profiles = mapOf(a.id to light, b.id to Profile(theme = "system", pureBlack = true, android = AndroidProfile(keepScreenOn = true)))
		// Nothing set: the profile's.
		assertEquals(Prefs.of(light), prefsFor(Screen.Machine(a.id), listOf(a, b), profiles))
		// What is set, and that alone; the rest the profile's, as it changes.
		val own = Own(theme = ThemeMode.Dark, haptics = true)
		assertEquals(Prefs.of(light).copy(theme = ThemeMode.Dark, haptics = true), prefsFor(Screen.Machine(a.id), listOf(a, b), profiles, own))
		val changed = profiles + (a.id to light.copy(theme = "system", animations = true))
		assertEquals(Prefs.of(light).copy(theme = ThemeMode.Dark, haptics = true, animations = true), prefsFor(Screen.Machine(a.id), listOf(a), changed, own))
		// The same at home, on any computer, in the settings, and with none paired.
		for (top in listOf(Screen.Home, Screen.Machine(b.id), Screen.Settings(), Screen.Settings(a.id))) {
			val p = prefsFor(top, listOf(a, b), profiles, own)
			assertEquals(ThemeMode.Dark to true, p.theme to p.haptics, "$top")
		}
		assertEquals(Prefs().with(own), prefsFor(Screen.Home, emptyList(), emptyMap(), own))
		// Each of them can be set, turned off where the profile has it on too.
		val all = Own(ThemeMode.Light, pureBlack = true, dynamicColor = false, animations = false, blur = false, haptics = false, keepScreenOn = true)
		assertEquals(Prefs(ThemeMode.Light, pureBlack = true, dynamicColor = false, blur = false, animations = false, keepScreenOn = true, haptics = false), Prefs().with(all))
	}

	@Test
	fun whatThePhoneSetsIsKeptAsAValueOrNone() {
		assertEquals(emptyMap(), Own().kept())
		assertEquals(false, Own().any)
		val one = Own(blur = false)
		assertEquals(mapOf<String, Any>("own/blur" to false), one.kept())
		assertEquals(true, one.any)
		val all = Own(ThemeMode.System, pureBlack = false, dynamicColor = true, animations = false, blur = false, haptics = false, keepScreenOn = true)
		for (own in listOf(Own(), one, all)) assertEquals(own, Own.of(own.kept() + mapOf("scale" to 120, "last_machine" to "a")))
		assertEquals(Own.KEYS.toSet(), all.kept().keys)
	}

	@Test
	fun theOwnThemeOfAnAppBeforeIsWhatThePhoneSetsNow() {
		val was = mapOf("own_theme" to true, "own_theme/mode" to "light", "own_theme/pure_black" to true, "own_theme/dynamic_color" to false, "scale" to 120)
		assertEquals(Own(ThemeMode.Light, pureBlack = true, dynamicColor = false), Own.of(was))
		// Turned off, though its values were kept, or never on: nothing set.
		assertEquals(Own(), Own.of(was + ("own_theme" to false)))
		assertEquals(Own(), Own.of(was - "own_theme"))
		assertEquals(Own(), Own.of(emptyMap<String, Any>()))
		// None of what was kept then is kept on.
		assertEquals(emptySet(), Own.of(was).kept().keys intersect Own.OLD_KEYS.toSet())
	}

	@Test
	fun theAppStartsOnTheComputerOpenedLast() {
		val a = Machine("a".repeat(32), "deskpc", listOf("192.0.2.1"), 47823, "f")
		val b = Machine("b".repeat(32), "laptop", listOf("192.0.2.2"), 47823, "f")
		// The one opened last, over Home, whether or not it can be reached now.
		assertEquals(Screen.Machine(b.id), startScreen(b.id, listOf(a, b), link = false))
		// Forgotten, or paired again under a new id: Home.
		assertNull(startScreen("c".repeat(32), listOf(a, b), link = false))
		// Started by a link to pair: the pairing, over Home.
		assertNull(startScreen(b.id, listOf(a, b), link = true))
		// Nothing paired, or none opened yet: Home.
		assertNull(startScreen(b.id, emptyList(), link = false))
		assertNull(startScreen(null, listOf(a, b), link = false))
	}

	@Test
	fun pairedAgainUnderANewIdLeavesTheOldEntryToForget() {
		val old = "0123456789abcdef0123456789abcdef"
		val new = "fedcba9876543210fedcba9876543210"
		assertEquals(old, leftBehind(old, new))
		// The same computer paired again, or a new one: nothing left behind.
		assertNull(leftBehind(old, old))
		assertNull(leftBehind(null, new))
	}
}
