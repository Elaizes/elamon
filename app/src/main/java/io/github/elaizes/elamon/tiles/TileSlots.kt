package io.github.elaizes.elamon.tiles

import android.content.ComponentName
import android.content.Context
import android.service.quicksettings.TileService
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonObject
import io.github.elaizes.elamon.Message
import io.github.elaizes.elamon.Outside
import io.github.elaizes.elamon.Settings
import io.github.elaizes.elamon.afterRun
import io.github.elaizes.elamon.allWidgets
import io.github.elaizes.elamon.data.Action
import io.github.elaizes.elamon.data.Machine
import io.github.elaizes.elamon.data.MachineStore
import io.github.elaizes.elamon.data.Params
import io.github.elaizes.elamon.data.UiCache
import io.github.elaizes.elamon.data.UiDoc
import io.github.elaizes.elamon.data.Widget
import io.github.elaizes.elamon.data.WidgetState
import io.github.elaizes.elamon.messageFor
import io.github.elaizes.elamon.runAction
import io.github.elaizes.elamon.ui.toggledOn

/** How many Quick Settings tiles the app offers: as many as the manifest declares. */
const val TILES = 4

/** What a Quick Settings tile runs: a `button` or `toggle` of the profile's `tiles` dashboard, and its action. */
data class TileSlot(val widget: Widget, val action: Action) {
	/** Named as the widget, else as its action. */
	val label: String get() = widget.label?.ifEmpty { null } ?: action.name

	/** Drawn as the widget, else as its action. */
	val icon: String? get() = widget.icon ?: action.icon

	val toggle: Boolean get() = widget.type == "toggle"
}

/** The dashboard the tiles take their actions from: the profile's `tiles`, where the ui has it. */
fun tilesDashboard(ui: UiDoc): String? = ui.profile.android.tiles.takeIf { it.isNotEmpty() && ui.dashboard(it) != null }

/**
 * The tiles' actions in [ui]: the buttons and toggles of the profile's `tiles` dashboard, in order,
 * those in its groups too, each whose action this phone may run there; the first [TILES] of them.
 * A button that only opens a page has no action for a tile.
 */
fun tileSlots(ui: UiDoc): List<TileSlot> {
	val dashboard = tilesDashboard(ui)?.let(ui::dashboard) ?: return emptyList()
	return allWidgets(dashboard.widgets)
		.filter { (it.type == "button" || (it.type == "toggle" && it.param != null)) && it.action != null }
		.mapNotNull { w -> ui.action(w.action)?.let { TileSlot(w, it) } }
		.take(TILES)
}

/**
 * Whether a tap on [slot] asks before it runs, in a window over whatever is on screen: what the
 * computer says to confirm or to unlock for, a choice typed in, or values its widget leaves open.
 * The asking itself is the app's ([io.github.elaizes.elamon.ui.Guard]), with its grace.
 */
fun asksFirst(slot: TileSlot, params: JsonObject): Boolean =
	slot.action.confirm || slot.action.unlock || Params.typedText(slot.action, params) != null || Params.asked(slot.action, params).isNotEmpty()

/** The computer the tiles act on ([actsOn]): the one chosen in the settings, or none. */
fun tilesMachine(context: Context): Machine? = actsOn(Settings.get(context).tilesMachine(), MachineStore.get(context).machines.value)

/**
 * The computer the tiles act on among the [paired]: the one [chosen] for them, the only one there
 * is, or, none ever chosen, the first. The one they acted on forgotten and several left
 * ([chosenAfter]), none until another is chosen: a tile that shut one computer down never does it
 * to another by itself (the widget, which only shows, takes the first:
 * [io.github.elaizes.elamon.widget.shownMachine]).
 */
fun actsOn(chosen: String?, paired: List<Machine>): Machine? =
	paired.find { it.id == chosen } ?: paired.firstOrNull()?.takeIf { chosen == null || paired.size == 1 }

/**
 * The computer kept as [chosen] for the tiles as [forgotten], one of the [paired], is forgotten:
 * the one left alone, from then on the tiles' own; with several left, the forgotten one if the
 * tiles acted on it, chosen or only the first ([actsOn] then gives none), else [chosen] as it was.
 * None left, none chosen, as before the first was paired.
 */
fun chosenAfter(forgotten: String, chosen: String?, paired: List<Machine>): String? {
	val left = paired.filter { it.id != forgotten }
	return when {
		left.size < 2 -> left.firstOrNull()?.id
		actsOn(chosen, paired)?.id == forgotten -> forgotten
		else -> chosen
	}
}

/** The computer kept as [chosen] for the tiles once the entry [replaced] was paired again as [by] (its service was reset): that same computer still, under its new id. */
fun chosenOnceReplaced(replaced: String?, by: String, chosen: String?): String? =
	if (chosen != null && chosen == replaced) by else chosen

/** What a tile shows of what it ran last, for a while. */
data class TileNote(val text: Message, val at: Long)

/**
 * What the tiles know between their listening, each by its computer and widget ([tileKey]): a
 * toggle's state as last read, whether the computer says the widget is disabled, and how the last
 * run of its action ended. For as long as the app runs; read again when a tile starts listening.
 */
object TileMemory {
	/** A toggle's state; none of one the computer gives no value of, which every tap turns on. */
	val on = ConcurrentHashMap<String, Boolean>()

	/** Takes the state [s], as just read, of the toggle [w]. */
	fun read(key: String, w: Widget, s: WidgetState) {
		if (s.v == null) on.remove(key) else on[key] = toggledOn(w, s)
	}

	/** An action of the tile's was done: a toggle whose state is known is turned [to] on or off. */
	fun turned(key: String, to: Boolean) {
		on.computeIfPresent(key) { _, _ -> to }
	}

	/** Widgets the computer says are disabled now (a monitor's picture, the monitor being off). */
	val disabled: MutableSet<String> = ConcurrentHashMap.newKeySet()

	/** How the last run of each ended. */
	val notes = ConcurrentHashMap<String, TileNote>()

	/** Those whose action runs now. */
	val running: MutableSet<String> = ConcurrentHashMap.newKeySet()

	/** How long what a tile ran stays said under its name. */
	const val NOTE_MS = 10 * 60_000L

	/** Counts the changes to what the tiles show, for a tile that listens to draw itself again. */
	val changes = MutableStateFlow(0)

	fun changed() = changes.update { it + 1 }

	fun note(key: String, now: Long): TileNote? = notes[key]?.takeIf { now - it.at < NOTE_MS }

	/**
	 * Whether a reading begun at [since] may say what [key] is now: not while its action runs, nor
	 * once one ended after the reading began (the reading may be from before it).
	 */
	fun readable(key: String, since: Long): Boolean = key !in running && (notes[key]?.at ?: 0L) < since
}

/** What tells a tile's widget apart: its computer's id and its own. One computer's toggle is never another's. */
fun tileKey(machine: String, widget: String): String = "$machine/$widget"

/** The tiles' services, slot by slot. */
private val SERVICES = listOf(Tile1::class.java, Tile2::class.java, Tile3::class.java, Tile4::class.java)

/**
 * Asks every tile to draw itself again: their computer, or what its profile names, changed. A tile
 * that isn't listening draws itself anew as the panel opens anyway.
 */
fun refreshTiles(context: Context) {
	TileMemory.changed()
	for (s in SERVICES) runCatching { TileService.requestListeningState(context, ComponentName(context, s)) }
}

/**
 * Runs [action] of [machine], a tile's ([widget]), once whatever asks before it has been answered:
 * outside any screen, so it goes on after the panel closes. How it ended is the tile's to show; a
 * toggle's, done, [turnsTo] on or off. Refused as the `ui` changed, the next reading reads it anew.
 */
fun runForTile(context: Context, machine: Machine, widget: String, action: Action, params: JsonObject, typed: String?, turnsTo: Boolean) {
	val ctx = context.applicationContext
	val key = tileKey(machine.id, widget)
	if (!TileMemory.running.add(key)) return
	refreshTiles(ctx)
	Outside.scope.launch {
		val note = try {
			val r = runAction(machine, MachineStore.get(ctx), UiCache.get(ctx), action, params, typed)
			TileMemory.turned(key, turnsTo)
			TileNote(afterRun(action, params, r) ?: Message.Res(io.github.elaizes.elamon.R.string.control_done), System.currentTimeMillis())
		} catch (e: CancellationException) {
			throw e
		} catch (e: Exception) {
			TileNote(messageFor(e), System.currentTimeMillis())
		}
		TileMemory.notes[key] = note
		TileMemory.running.remove(key)
		TileReading.forget()
		refreshTiles(ctx)
	}
}
