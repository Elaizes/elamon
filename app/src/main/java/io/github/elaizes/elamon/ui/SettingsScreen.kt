package io.github.elaizes.elamon.ui

import androidx.annotation.StringRes
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Info
import androidx.compose.material3.FilterChip
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Slider
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelStoreOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import dev.chrisbanes.haze.HazeState
import dev.chrisbanes.haze.hazeSource
import io.github.elaizes.elamon.Guarded
import io.github.elaizes.elamon.Intervals
import io.github.elaizes.elamon.Look
import io.github.elaizes.elamon.Own
import io.github.elaizes.elamon.Prefs
import io.github.elaizes.elamon.UnlockGrace
import io.github.elaizes.elamon.data.Machine
import io.github.elaizes.elamon.data.UiDoc
import io.github.elaizes.elamon.data.UnlockProfile
import kotlin.math.roundToInt
import android.os.Build
import io.github.elaizes.elamon.BuildConfig
import io.github.elaizes.elamon.R
import io.github.elaizes.elamon.Scale
import io.github.elaizes.elamon.Settings
import io.github.elaizes.elamon.ThemeMode
import io.github.elaizes.elamon.data.MachineStore
import io.github.elaizes.elamon.data.Profile
import io.github.elaizes.elamon.data.UiCache
import io.github.elaizes.elamon.data.withoutControls
import io.github.elaizes.elamon.tiles.actsOn
import io.github.elaizes.elamon.tiles.refreshTiles

/** How far Settings was scrolled when Help or the editor opened over it: there again on the way back. */
class SettingsPlace : ViewModel() {
	var item = 0
	var offset = 0
}

/**
 * How the app looks and feels on this phone, as it is now: as the computer's profile says, until it
 * is set here, for every computer ([Own]). Then what the computer alone decides, to read, and where
 * it is changed; the computer the tiles act on; help, source and licences. [onTabs] opens the
 * editor of what a computer shows this phone.
 */
@Composable
fun SettingsScreen(machine: String?, owner: ViewModelStoreOwner, onBack: () -> Unit, onHelp: () -> Unit, onTabs: (String) -> Unit) {
	val ctx = LocalContext.current
	val p = LocalPrefs.current
	val haze = remember { HazeState() }
	val place: SettingsPlace = viewModel(viewModelStoreOwner = owner)
	val list = rememberLazyListState(place.item, place.offset)
	DisposableEffect(list) {
		onDispose {
			place.item = list.firstVisibleItemIndex
			place.offset = list.firstVisibleItemScrollOffset
		}
	}
	var license by rememberSaveable { mutableStateOf(false) }
	val settings = remember { Settings.get(ctx) }
	val look by settings.look.collectAsStateWithLifecycle()
	val machines by MachineStore.get(ctx).machines.collectAsStateWithLifecycle()
	val profiles by UiCache.get(ctx).profiles.collectAsStateWithLifecycle()
	val tilesChosen by settings.tiles.collectAsStateWithLifecycle()
	// The computer Settings was opened from, or all of them from the home screen.
	val shown = machines.filter { machine == null || it.id == machine }.ifEmpty { machines.take(1) }

	CompositionLocalProvider(LocalHaze provides haze) {
		Box(Modifier.fillMaxSize()) {
			LazyColumn(
				Modifier.fillMaxSize().hazeSource(haze),
				state = list,
				contentPadding = listPadding(),
				verticalArrangement = Arrangement.spacedBy(Space.s),
			) {
				item { BigTitle(stringResource(R.string.settings), list = list) }
				item { GroupLabel(stringResource(R.string.settings_phone)) }
				item { PhoneGroup(p, look, settings) }
				item {
					Text(
						stringResource(R.string.settings_phone_body),
						style = MaterialTheme.typography.bodySmall,
						color = MaterialTheme.colorScheme.onSurfaceVariant,
						modifier = Modifier.padding(horizontal = Space.card),
					)
				}

				item { GroupLabel(stringResource(R.string.settings_computer)) }
				if (shown.isEmpty()) {
					item {
						Text(
							stringResource(R.string.settings_from_defaults),
							style = MaterialTheme.typography.bodyMedium,
							color = MaterialTheme.colorScheme.onSurfaceVariant,
							modifier = Modifier.padding(horizontal = Space.card, vertical = Space.xs),
						)
					}
				}
				items(shown, key = { it.id }) { m -> ComputerGroup(m, profiles[m.id]) { onTabs(m.id) } }

				// With several computers: which one the Quick Settings tiles act on (one alone, they act on it).
				if (machines.size > 1) {
					item { GroupLabel(stringResource(R.string.settings_tiles)) }
					item {
						val chosen = actsOn(tilesChosen, machines)
						ListGroup(Modifier.selectableGroup()) {
							machines.forEachIndexed { i, m ->
								if (i > 0) GroupDivider()
								ChoiceRow(m.name, ElIcons.Laptop, selected = m.id == chosen?.id) {
									settings.setTilesMachine(m.id)
									refreshTiles(ctx)
								}
							}
						}
					}
					item {
						Text(
							stringResource(R.string.settings_tiles_body),
							style = MaterialTheme.typography.bodySmall,
							color = MaterialTheme.colorScheme.onSurfaceVariant,
							modifier = Modifier.padding(horizontal = Space.card),
						)
					}
				}

				item { GroupLabel(stringResource(R.string.settings_about)) }
				item {
					ListGroup {
						ListRow(stringResource(R.string.help), stringResource(R.string.settings_help_summary), icon = ElIcons.Help, onClick = onHelp)
						GroupDivider()
						ListRow(stringResource(R.string.settings_source), Project.URL.removePrefix("https://"), icon = ElIcons.Globe, onClick = {
							openWebLink(ctx, Project.URL)
						})
						GroupDivider()
						ListRow(stringResource(R.string.settings_licences), stringResource(R.string.settings_licences_summary), icon = Icons.Default.Info, onClick = { license = true })
						GroupDivider()
						ListRow(stringResource(R.string.settings_version), BuildConfig.VERSION_NAME)
					}
				}
			}
			BottomGlass(Modifier.align(Alignment.BottomCenter))
			GlassTopBar(title = stringResource(R.string.settings), collapsed = rememberCollapsed(list), onBack = onBack)
		}
	}

	if (license) {
		val text = remember { runCatching { ctx.assets.open("licenses/inter-OFL.txt").bufferedReader().readText() }.getOrDefault("") }
		GlassDialog(
			onDismiss = { license = false },
			title = stringResource(R.string.settings_licences),
			text = {
				Column(Modifier.heightIn(max = Sizes.licenceMax).verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(Space.m)) {
					Text(stringResource(R.string.settings_licence_elamon))
					Text(stringResource(R.string.settings_licence_icons))
					Text(stringResource(R.string.settings_licence_inter), style = MaterialTheme.typography.titleSmall)
					Text(text, fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.bodySmall)
				}
			},
			confirm = DialogButton(stringResource(R.string.settings_close)) { license = false },
		)
	}
}

/** What this phone may set for itself: each as it is now ([p]), and, once something is set, back to what the computers say. */
@Composable
private fun PhoneGroup(p: Prefs, look: Look, settings: Settings) {
	val own = look.own
	ListGroup {
		ThemeModeRow(p.theme) { settings.setOwn(own.copy(theme = it)) }
		GroupDivider()
		SwitchRow(stringResource(R.string.settings_pure_black), stringResource(R.string.settings_pure_black_summary), p.pureBlack) { settings.setOwn(own.copy(pureBlack = it)) }
		GroupDivider()
		// Colours from the wallpaper are Android 12's.
		if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
			SwitchRow(stringResource(R.string.settings_dynamic_color), stringResource(R.string.settings_dynamic_color_summary), p.dynamicColor) { settings.setOwn(own.copy(dynamicColor = it)) }
			GroupDivider()
		}
		SwitchRow(stringResource(R.string.settings_animations), stringResource(R.string.settings_animations_summary), p.animations) { settings.setOwn(own.copy(animations = it)) }
		GroupDivider()
		if (p.blurAvailable) {
			SwitchRow(stringResource(R.string.settings_blur), stringResource(R.string.settings_blur_summary), p.blur) { settings.setOwn(own.copy(blur = it)) }
			GroupDivider()
		}
		SwitchRow(stringResource(R.string.settings_haptics), stringResource(R.string.settings_haptics_summary), p.haptics) { settings.setOwn(own.copy(haptics = it)) }
		GroupDivider()
		SwitchRow(stringResource(R.string.settings_keep_on), stringResource(R.string.settings_keep_on_summary), p.keepScreenOn) { settings.setOwn(own.copy(keepScreenOn = it)) }
		GroupDivider()
		ScaleRow(look.scale, settings::setScale)
		if (own.any) {
			GroupDivider()
			ListRow(stringResource(R.string.settings_use_computer), stringResource(R.string.settings_use_computer_summary), onClick = { settings.setOwn(Own()) })
		}
	}
}

/**
 * What the computer [m] decides for this phone, by the [profile] it gives it, to read: which one and
 * where it is set, how often readings come, their units, what is asked before an action; and the
 * editor of its tabs, widget and tiles, where the computer offers this phone one.
 */
@Composable
private fun ComputerGroup(m: Machine, profile: Profile?, onTabs: () -> Unit) {
	val ctx = LocalContext.current
	val ui by remember(m.id) { UiCache.get(ctx).uis(m.id) }.collectAsStateWithLifecycle(null)
	ListGroup {
		if (profile == null) {
			ListRow(stringResource(R.string.settings_from_unknown, m.name))
			return@ListGroup
		}
		ListRow(stringResource(R.string.settings_from_profile, profile.name.ifEmpty { profile.id }, m.name), profilePlaceText(profilePlace(profile)))
		GroupDivider()
		ListRow(stringResource(R.string.settings_interval), stringResource(R.string.settings_interval_every, Fmt.seconds(Intervals.effective(profile.intervalMs, ui?.service?.intervalMs))))
		GroupDivider()
		ListRow(
			stringResource(R.string.settings_units),
			stringResource(if (profile.networkBits) R.string.settings_units_bits else R.string.settings_units_bytes, if (profile.fahrenheit) Fmt.FAHRENHEIT else Fmt.CELSIUS),
		)
		GroupDivider()
		ListRow(stringResource(R.string.settings_confirm), stringResource(if (profile.confirmActions) R.string.settings_confirm_on else R.string.settings_confirm_off))
		GroupDivider()
		ListRow(stringResource(R.string.settings_unlock), unlockText(profile.unlock))
		GroupDivider()
		if (offersEditor(ui)) {
			ListRow(stringResource(R.string.editor_menu_tabs), stringResource(R.string.settings_tabs_edit), onClick = onTabs)
		} else {
			ListRow(stringResource(R.string.editor_menu_tabs), stringResource(R.string.settings_tabs_computer))
		}
	}
}

/** Whether the computer whose `ui` is [ui] offers this phone's role the dashboard editor. */
internal fun offersEditor(ui: UiDoc?): Boolean = ui != null && EDITOR_FEATURE in ui.service.features

/** What the phone is unlocked for first, and how long one unlock lasts: "Power, units · each time". */
@Composable
private fun unlockText(unlock: UnlockProfile): String {
	val kinds = unlockKinds(unlock).map { stringResource(it.label()) }
	if (kinds.isEmpty()) return stringResource(R.string.settings_unlock_none)
	val grace = UnlockGrace.of(unlock.grace)
	val named = kinds.joinToString(", ")
	return if (grace == UnlockGrace.EveryTime) stringResource(R.string.settings_unlock_each, named) else pluralStringResource(R.plurals.settings_unlock_grace, grace.minutes, named, grace.minutes)
}

/** The kinds of action [unlock] names, from what matters most; one this app doesn't know is left out. */
internal fun unlockKinds(unlock: UnlockProfile): List<Guarded> = Guarded.entries.filter { it.key in unlock.kinds }

@StringRes
private fun Guarded.label(): Int = when (this) {
	Guarded.Power -> R.string.settings_kind_power
	Guarded.Nut -> R.string.settings_kind_nut
	Guarded.Processes -> R.string.settings_kind_signal
	Guarded.Actions -> R.string.settings_kind_actions
	Guarded.Units -> R.string.settings_kind_units
	Guarded.Display -> R.string.settings_kind_display
	Guarded.Profile -> R.string.settings_kind_profile
	Guarded.Media -> R.string.settings_kind_media
}

/**
 * The app's scale ([Scale]): a slider in steps, its value beside the title, and back to 100%. It
 * changes once the finger lifts, so the slider doesn't grow under it.
 */
@Composable
private fun ScaleRow(scale: Int, onChange: (Int) -> Unit) {
	var dragged by remember { mutableStateOf<Float?>(null) }
	val shown = dragged?.let { Scale.of(it.roundToInt()) } ?: scale
	val describe = stringResource(R.string.settings_scale_slider)
	val large = largeText()
	val reset = @Composable {
		// Its words, not its own padding, end where the row's other text does.
		TextButton(onClick = { onChange(Scale.DEFAULT) }, enabled = scale != Scale.DEFAULT, contentPadding = PaddingValues(Space.none)) {
			Text(stringResource(R.string.settings_scale_reset, Fmt.percent(Scale.DEFAULT.toDouble())))
		}
	}
	Column(Modifier.fillMaxWidth().padding(horizontal = Space.card, vertical = Space.m)) {
		Row(verticalAlignment = Alignment.CenterVertically) {
			Column(Modifier.weight(1f)) {
				Text(stringResource(R.string.settings_scale), style = MaterialTheme.typography.bodyLarge)
				Text(
					stringResource(R.string.settings_scale_summary, Fmt.percent(shown.toDouble())),
					style = MaterialTheme.typography.bodySmall,
					color = MaterialTheme.colorScheme.onSurfaceVariant,
				)
				if (large) reset()
			}
			if (!large) {
				Spacer(Modifier.width(Space.s))
				reset()
			}
		}
		Slider(
			value = dragged ?: scale.toFloat(),
			onValueChange = { dragged = it },
			onValueChangeFinished = {
				dragged?.let { onChange(Scale.of(it.roundToInt())) }
				dragged = null
			},
			valueRange = Scale.MIN.toFloat()..Scale.MAX.toFloat(),
			steps = Scale.STOPS,
			modifier = Modifier.semantics { contentDescription = describe },
		)
	}
}

/** The theme's mode: the phone's day and night, light, or dark; a chip each. */
@Composable
private fun ThemeModeRow(mode: ThemeMode, onChange: (ThemeMode) -> Unit) {
	Column(Modifier.fillMaxWidth().padding(horizontal = Space.card, vertical = Space.m), verticalArrangement = Arrangement.spacedBy(Space.xs)) {
		Text(stringResource(R.string.settings_theme), style = MaterialTheme.typography.bodyLarge)
		ChipFlow {
			for (m in ThemeMode.entries) {
				FilterChip(
					selected = m == mode,
					onClick = { if (m != mode) onChange(m) },
					label = { Text(stringResource(themeLabel(m))) },
					shape = PillShape,
				)
			}
		}
	}
}

private fun themeLabel(mode: ThemeMode): Int = when (mode) {
	ThemeMode.System -> R.string.settings_theme_system
	ThemeMode.Light -> R.string.settings_theme_light
	ThemeMode.Dark -> R.string.settings_theme_dark
}

/** Where a profile is set on the computer, as a person finds it. */
internal sealed interface ProfilePlace {
	/** A file of the settings folder (~/.config/elamon), and the line of the profile's table there. */
	data class InFolder(val file: String, val line: Int) : ProfilePlace

	/** A file elsewhere, by its path. */
	data class AtPath(val file: String, val line: Int) : ProfilePlace

	/** Settings the NixOS or Home Manager module wrote into the Nix store: set in Nix, under [id]. */
	data class Nix(val id: String) : ProfilePlace

	/** Only its table: the computer tells admins alone where it is. */
	data class Table(val id: String) : ProfilePlace
}

/** Where [profile] is set, from what the computer says of it (`source`, for an admin). */
internal fun profilePlace(profile: Profile): ProfilePlace {
	val s = profile.source ?: return ProfilePlace.Table(profile.id)
	// Shown as it is: nothing in it may read as something else.
	val file = s.file.withoutControls()
	return when {
		file.startsWith(NIX_STORE) -> ProfilePlace.Nix(profile.id)
		file.startsWith("/") -> ProfilePlace.AtPath(file, s.line)
		else -> ProfilePlace.InFolder(file, s.line)
	}
}

@Composable
private fun profilePlaceText(place: ProfilePlace): String = when (place) {
	is ProfilePlace.InFolder -> stringResource(R.string.settings_profile_at, place.file, place.line)
	is ProfilePlace.AtPath -> stringResource(R.string.settings_profile_at_path, place.file, place.line)
	is ProfilePlace.Nix -> stringResource(R.string.settings_profile_nix, place.id)
	is ProfilePlace.Table -> stringResource(R.string.settings_profile_table, place.id)
}

/** Where Nix keeps what it builds: settings there are set in Nix, not in a file to edit. */
private const val NIX_STORE = "/nix/store/"
