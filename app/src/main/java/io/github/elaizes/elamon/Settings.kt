package io.github.elaizes.elamon

import android.content.Context
import android.content.SharedPreferences
import android.os.Build
import androidx.core.content.edit
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import io.github.elaizes.elamon.data.MachineStore
import io.github.elaizes.elamon.data.Profile
import io.github.elaizes.elamon.data.UiCache
import io.github.elaizes.elamon.tiles.chosenAfter
import io.github.elaizes.elamon.widget.WidgetStore
import io.github.elaizes.elamon.widget.machinesChanged

enum class ThemeMode(val key: String) {
	System("system"),
	Light("light"),
	Dark("dark");

	companion object {
		fun of(key: String?): ThemeMode = entries.find { it.key == key } ?: System
	}
}

/**
 * How the app looks and behaves: the profile the computer gives this phone (docs/config.md,
 * "Profiles"), read into the app's terms, with what the phone sets for itself over it ([Own],
 * [prefsFor]). Immutable, so the UI can take it as one state. The app's scale is apart ([Look]).
 */
data class Prefs(
	val theme: ThemeMode = ThemeMode.System,
	/** Black instead of dark grey in dark mode; saves power on OLED screens. */
	val pureBlack: Boolean = false,
	/** Colours from the wallpaper (Android 12+). */
	val dynamicColor: Boolean = true,
	/** Frosted-glass bars and dialogs (Android 12+). */
	val blur: Boolean = true,
	/**
	 * Whether anything moves: numbers rolling, gauges and bars going to their values, screens, tabs
	 * and pages coming in, the top bar turning to glass, a tab's or a choice's highlight moving, the
	 * reconnecting note coming and going. Off, each is at once as it ends; a spinner still turns.
	 */
	val animations: Boolean = true,
	val keepScreenOn: Boolean = false,
	val haptics: Boolean = true,
) {
	val blurAvailable: Boolean get() = Build.VERSION.SDK_INT >= 31
	val useBlur: Boolean get() = blur && blurAvailable

	companion object {
		/** [p], the profile a computer gives this phone, as the app takes it. */
		fun of(p: Profile): Prefs = Prefs(
			theme = ThemeMode.of(p.theme),
			pureBlack = p.pureBlack,
			dynamicColor = p.android.dynamicColor,
			blur = p.android.blur,
			animations = p.animations,
			keepScreenOn = p.android.keepScreenOn,
			haptics = p.android.haptics,
		)
	}
}

/**
 * The app's own scale, in percent, over the phone's display size and font size: one for the whole
 * app, not a computer's, so it is kept on the phone (MainActivity applies it, scaledConfiguration).
 */
object Scale {
	const val MIN = 80
	const val MAX = 140
	const val STEP = 5
	const val DEFAULT = 100

	/** The stops a slider has between its ends. */
	const val STOPS = (MAX - MIN) / STEP - 1

	/** [percent] as one of the scales there are: the nearest step, within the bounds. */
	fun of(percent: Int): Int = (Math.round(percent.toFloat() / STEP) * STEP).coerceIn(MIN, MAX)

	/** What the phone's density is multiplied by at [percent]. */
	fun factor(percent: Int): Float = of(percent) / PERCENT

	/** The phone's density, [phone] dpi, at [percent]: more pixels to a dp. */
	fun dpi(phone: Int, percent: Int): Int = Math.round(phone * factor(percent))

	/** A length of the screen, [phone] dp on the phone, at [percent]: as many fewer dp as each is larger. */
	fun dp(phone: Int, percent: Int): Int = (phone / factor(percent)).toInt()

	private const val PERCENT = 100f
}

/**
 * What this phone sets for itself, over whatever the computers' profiles say, the same with every
 * computer; null where it sets nothing and the profile's stands.
 */
data class Own(
	val theme: ThemeMode? = null,
	val pureBlack: Boolean? = null,
	val dynamicColor: Boolean? = null,
	val animations: Boolean? = null,
	val blur: Boolean? = null,
	val haptics: Boolean? = null,
	val keepScreenOn: Boolean? = null,
) {
	/** Whether the phone sets anything. */
	val any: Boolean get() = this != Own()

	/** As it is kept, by the keys [of] reads; nothing for what isn't set. */
	fun kept(): Map<String, Any> = listOfNotNull(
		theme?.let { THEME to it.key },
		pureBlack?.let { PURE_BLACK to it },
		dynamicColor?.let { DYNAMIC_COLOR to it },
		animations?.let { ANIMATIONS to it },
		blur?.let { BLUR to it },
		haptics?.let { HAPTICS to it },
		keepScreenOn?.let { KEEP_SCREEN_ON to it },
	).toMap()

	companion object {
		private const val THEME = "own/theme"
		private const val PURE_BLACK = "own/pure_black"
		private const val DYNAMIC_COLOR = "own/dynamic_color"
		private const val ANIMATIONS = "own/animations"
		private const val BLUR = "own/blur"
		private const val HAPTICS = "own/haptics"
		private const val KEEP_SCREEN_ON = "own/keep_screen_on"
		val KEYS = listOf(THEME, PURE_BLACK, DYNAMIC_COLOR, ANIMATIONS, BLUR, HAPTICS, KEEP_SCREEN_ON)

		/** What was kept by an app before 1.0: a theme of the phone's own, whole, and whether it was on. */
		private const val WAS_ON = "own_theme"
		private const val WAS_THEME = "own_theme/mode"
		private const val WAS_BLACK = "own_theme/pure_black"
		private const val WAS_DYNAMIC = "own_theme/dynamic_color"
		val OLD_KEYS = listOf(WAS_ON, WAS_THEME, WAS_BLACK, WAS_DYNAMIC)

		/**
		 * What the phone sets, from what it [kept]. An app before 1.0 kept a theme of its own, on or
		 * off: on, its three values are the phone's now; off, it set nothing.
		 */
		fun of(kept: Map<String, *>): Own {
			if (kept[WAS_ON] == true) {
				return Own(ThemeMode.of(kept[WAS_THEME] as? String), kept[WAS_BLACK] as? Boolean ?: false, kept[WAS_DYNAMIC] as? Boolean ?: true)
			}
			return Own(
				theme = (kept[THEME] as? String)?.let(ThemeMode::of),
				pureBlack = kept[PURE_BLACK] as? Boolean,
				dynamicColor = kept[DYNAMIC_COLOR] as? Boolean,
				animations = kept[ANIMATIONS] as? Boolean,
				blur = kept[BLUR] as? Boolean,
				haptics = kept[HAPTICS] as? Boolean,
				keepScreenOn = kept[KEEP_SCREEN_ON] as? Boolean,
			)
		}
	}
}

/** How the app looks whatever the computers' profiles say, kept on the phone: its [scale], and what the phone sets of the rest, [own]. */
data class Look(val scale: Int = Scale.DEFAULT, val own: Own = Own())

/** [this] with what the phone sets for itself, [own], over the profile's. */
fun Prefs.with(own: Own): Prefs = copy(
	theme = own.theme ?: theme,
	pureBlack = own.pureBlack ?: pureBlack,
	dynamicColor = own.dynamicColor ?: dynamicColor,
	animations = own.animations ?: animations,
	blur = own.blur ?: blur,
	haptics = own.haptics ?: haptics,
	keepScreenOn = own.keepScreenOn ?: keepScreenOn,
)

/** How often to ask for readings, in milliseconds. */
object Intervals {
	const val DEFAULT_MS = 1000
	const val MAX_MS = 60_000

	/** How often readings really come: the service never sends faster than it reads. */
	fun effective(profileMs: Int, serviceMs: Int?): Int = maxOf(profileMs, serviceMs ?: 0).coerceAtMost(MAX_MS)
}

/**
 * What the app keeps of its own: the state of what is on screen (folded sections, the last tab of
 * each computer, the computer opened last) and its [look]: the scale, and what the phone sets for
 * itself. How it looks and behaves otherwise comes from the computers' profiles.
 */
class Settings private constructor(context: Context) {
	private val state: SharedPreferences = context.getSharedPreferences(UI_STATE, Context.MODE_PRIVATE)

	private val _look = MutableStateFlow(Look(scale = Scale.of(state.getInt(SCALE, Scale.DEFAULT)), own = Own.of(state.all)))

	init {
		// Kept by an app before 1.0: once, as it is kept now.
		if (Own.OLD_KEYS.any(state::contains)) setOwn(_look.value.own)
	}

	/** The app's own look, which the whole app follows at once. */
	val look: StateFlow<Look> = _look.asStateFlow()

	fun setScale(percent: Int) {
		val scale = Scale.of(percent)
		state.edit { putInt(SCALE, scale) }
		_look.update { it.copy(scale = scale) }
	}

	/** What the phone sets for itself, changed to [own]; `Own()` leaves all of it to the computers' profiles. */
	fun setOwn(own: Own) {
		state.edit {
			for (k in Own.KEYS + Own.OLD_KEYS) remove(k)
			for ((k, v) in own.kept()) if (v is Boolean) putBoolean(k, v) else putString(k, v.toString())
		}
		_look.update { it.copy(own = own) }
	}

	/** Whether the group or table [widget] of the computer [machine] is folded; [initial] until it was folded or opened. */
	fun folded(machine: String, widget: String, initial: Boolean): Boolean = state.getBoolean("$FOLDED$machine/$widget", initial)

	fun setFolded(machine: String, widget: String, folded: Boolean) = state.edit { putBoolean("$FOLDED$machine/$widget", folded) }

	fun lastTab(machine: String): String? = state.getString("$TAB$machine", null)

	fun setLastTab(machine: String, tab: String) = state.edit { putString("$TAB$machine", tab) }

	/** The computer whose screen was opened last: the app opens it again when it starts. */
	fun lastMachine(): String? = state.getString(LAST, null)

	fun setLastMachine(machine: String) {
		if (lastMachine() != machine) state.edit { putString(LAST, machine) }
	}

	/** The computer the home-screen widget [appWidgetId] was set to show; null for none chosen (one computer isn't asked for). */
	fun widgetMachine(appWidgetId: Int): String? = state.getString("$WIDGET$appWidgetId", null)

	fun setWidgetMachine(appWidgetId: Int, machine: String) {
		state.edit { putString("$WIDGET$appWidgetId", machine) }
		_widgets.update { it + 1 }
	}

	private val _widgets = MutableStateFlow(0)

	/** Counts the widgets set to another computer, for what draws them to read [widgetMachine] again. */
	val widgets: StateFlow<Int> = _widgets.asStateFlow()

	/** Widgets taken off the home screen: what they were set to goes with them. */
	fun forgetWidgets(appWidgetIds: IntArray) = state.edit { for (id in appWidgetIds) remove("$WIDGET$id") }

	/** The computer the Quick Settings tiles act on, as chosen in the settings or left by a computer forgotten ([chosenAfter]); null for none. One forgotten since stays here, for the tiles to act on no other in its place. */
	fun tilesMachine(): String? = state.getString(TILES, null)

	fun setTilesMachine(machine: String?) {
		state.edit { putString(TILES, machine) }
		_tiles.value = machine
	}

	private val _tiles = MutableStateFlow(tilesMachine())

	/** [tilesMachine], as the settings screen shows it. */
	val tiles: StateFlow<String?> = _tiles.asStateFlow()

	/** A computer forgotten: what was kept of its screen goes too, and the app no longer starts on it. */
	fun forget(machine: String) = state.edit {
		for (k in state.all.keys) if (k.startsWith("$FOLDED$machine/") || k == "$TAB$machine") remove(k)
		if (state.getString(LAST, null) == machine) remove(LAST)
	}

	companion object {
		private const val UI_STATE = "ui_state"
		private const val FOLDED = "folded/"
		private const val TAB = "tab/"
		private const val LAST = "last_machine"
		private const val WIDGET = "widget/"
		private const val TILES = "tiles_machine"
		private const val SCALE = "scale"

		@Volatile private var instance: Settings? = null
		fun get(context: Context): Settings =
			instance ?: synchronized(this) { instance ?: Settings(context.applicationContext).also { instance = it } }
	}
}

/**
 * Forgets the computer [id]: its pairing and all the phone kept of it. What the tiles act on after
 * it is settled first, so none of them acts on another computer in between.
 */
fun forgetMachine(context: Context, id: String) {
	val store = MachineStore.get(context)
	val settings = Settings.get(context)
	settings.setTilesMachine(chosenAfter(id, settings.tilesMachine(), store.machines.value))
	store.remove(id)
	forgetKept(context, id)
}

/**
 * What the phone kept of the computer [id] (its ui and readings, its folded cards and last tab),
 * gone: the computer was forgotten, or paired again under a new id (its service was reset).
 */
fun forgetKept(context: Context, id: String) {
	UiCache.get(context).remove(id)
	Settings.get(context).forget(id)
	WidgetStore.get(context).remove(id)
	machinesChanged(context)
}

/** The entry a pairing that [replaces] one, of the computer [paired], leaves behind: none when it is the same. */
fun leftBehind(replaces: String?, paired: String): String? = replaces?.takeIf { it != paired }
