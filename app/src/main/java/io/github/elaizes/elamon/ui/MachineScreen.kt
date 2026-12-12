package io.github.elaizes.elamon.ui

import android.app.Application
import android.content.res.Resources
import androidx.activity.compose.BackHandler
import androidx.annotation.StringRes
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleIn
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SnackbarDuration
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.SnackbarResult
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextAlign
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelStoreOwner
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.repeatOnLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import dev.chrisbanes.haze.HazeState
import dev.chrisbanes.haze.hazeSource
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import io.github.elaizes.elamon.BuildConfig
import io.github.elaizes.elamon.Compat
import io.github.elaizes.elamon.Conn
import io.github.elaizes.elamon.MIN_ELAMOND
import io.github.elaizes.elamon.MachineState
import io.github.elaizes.elamon.MachineViewModel
import io.github.elaizes.elamon.Message
import io.github.elaizes.elamon.PhoneRole
import io.github.elaizes.elamon.R
import io.github.elaizes.elamon.Settings
import io.github.elaizes.elamon.allWidgets
import io.github.elaizes.elamon.forgetKept
import io.github.elaizes.elamon.pairingScope
import io.github.elaizes.elamon.readingsLive
import io.github.elaizes.elamon.data.Machine
import io.github.elaizes.elamon.data.MachineStore
import io.github.elaizes.elamon.data.PairTarget
import io.github.elaizes.elamon.data.UiDoc
import io.github.elaizes.elamon.data.Widget
import io.github.elaizes.elamon.data.WidgetState
import io.github.elaizes.elamon.data.tabsShown
import io.github.elaizes.elamon.data.unpair

/**
 * A computer's screen: its tabs and the pages their widgets open, as the computer describes them
 * (`ui`), filled in from one stream that is told what is on screen.
 */
@Composable
fun MachineScreen(
	machine: Machine,
	owner: ViewModelStoreOwner,
	onBack: () -> Unit,
	onPairAgain: (PairTarget) -> Unit,
	/** With the computer's name when it couldn't be told to unpair the phone. */
	onForgotten: (untold: String?) -> Unit,
	onHelp: () -> Unit,
	onSettings: () -> Unit,
	/** Opens the dashboard editor (elamond 0.11): on [dashboard] as the screen names it, a new one without, or with [tabs] the profile's tabs. */
	onEdit: (dashboard: String?, tabs: Boolean) -> Unit,
) {
	val ctx = LocalContext.current
	// Its own store, cleared when the computer is left for good, forgotten or paired again.
	val vm: MachineViewModel = viewModel(
		viewModelStoreOwner = owner,
		factory = MachineViewModel.Factory(ctx.applicationContext as Application, machine.id),
	)
	val state by vm.state.collectAsStateWithLifecycle()
	val want by vm.dashboard.collectAsStateWithLifecycle()
	val actionsState by vm.actions.collectAsStateWithLifecycle()
	val prefs = LocalPrefs.current
	val ui = state.ui
	// A row's sheet, an action's form and the forgetting, kept through a rotation as the confirmation is;
	// and the tab, the pages open over it and how far each list is scrolled, kept while another
	// screen (Settings, Help, the editor) is over this one and through a rotation (A141).
	val kept: MachineDialogs = viewModel(viewModelStoreOwner = owner)
	// The last tab shown here, as kept for this computer, until another is chosen: once, as the
	// screen first shows (startOn does nothing after).
	kept.startOn(want.dashboard)
	var tab by kept.tab
	var pages by kept.pages
	val tabs = tabsShown(ui)
	val shownTab = tab?.takeIf { it in tabs } ?: tabs.firstOrNull()
	// A page whose dashboard is gone from the ui (the role changed) closes.
	val shownPages = pages.filter { ui?.dashboard(it) != null }
	val current = shownPages.lastOrNull() ?: shownTab
	LaunchedEffect(current) { current?.let(vm::show) }
	var confirmForget by rememberSaveable { mutableStateOf(false) }
	val haze = remember { HazeState() }
	val snackbar = remember { SnackbarHostState() }
	// The lists' states are this screen's own; how far each was scrolled is kept as the screen
	// leaves, for when it shows again (A141, A160).
	val lists = remember { mutableMapOf<OnScreen, LazyListState>() }
	DisposableEffect(kept) { onDispose { kept.keep(lists) } }
	val shapes = remember { Kept() }
	val folds = remember(machine.id) { Folds(Settings.get(ctx), machine.id) }
	val tables = kept.tables
	val form = kept.form

	// Stream only while the screen can be seen: no data, battery or network use in the background.
	val lifecycle = LocalLifecycleOwner.current.lifecycle
	DisposableEffect(lifecycle) {
		val observer = LifecycleEventObserver { _, e ->
			when (e) {
				Lifecycle.Event.ON_START -> vm.setVisible(true)
				Lifecycle.Event.ON_STOP -> vm.setVisible(false)
				else -> {}
			}
		}
		lifecycle.addObserver(observer)
		if (lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED)) vm.setVisible(true)
		onDispose {
			lifecycle.removeObserver(observer)
			vm.setVisible(false)
		}
	}
	val res by rememberUpdatedState(resources())
	// Kept while the app is away, and said once it is back: what an action left running said as it ended (G211).
	// Taken only while the screen is in front: Home pauses it at once, but it is stopped only seconds
	// later, and a line said in between went unseen. One cut short as the app goes is given back.
	LaunchedEffect(lifecycle) {
		lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
			vm.messages.collect { m ->
				// A command done: its output a tap away, for longer than a line alone stays.
				val button = m.output?.let { res.getString(R.string.control_output) }
				val shown = try {
					snackbar.showSnackbar(m.message.text(res), actionLabel = button, duration = if (button != null) SnackbarDuration.Long else SnackbarDuration.Short)
				} catch (e: CancellationException) {
					vm.sayAgain(m)
					throw e
				}
				if (shown == SnackbarResult.ActionPerformed) m.output?.let(vm::showActionResult)
			}
		}
	}
	// Why unlocking the phone for an action failed, when it wasn't just cancelled.
	val guard = LocalGuard.current
	LaunchedEffect(guard) {
		guard.messages.collect { snackbar.showSnackbar(it) }
	}

	val view = LocalView.current
	DisposableEffect(prefs.keepScreenOn) {
		view.keepScreenOn = prefs.keepScreenOn
		onDispose { view.keepScreenOn = false }
	}

	val name = ui?.service?.name?.ifEmpty { null } ?: machine.name
	val connStatus = connText(state.conn, want.intervalMs)
	val updating = stringResource(R.string.conn_updating)
	// Live once the readings on screen are the stream's, not those kept from an earlier look at the dashboard.
	val liveOn = { d: String? -> state.conn == Conn.Live && d != null && readingsLive(state.data, d, want.intervalMs) }
	val statusOf = { d: String? -> if (state.conn == Conn.Live && d != null && !liveOn(d)) updating else connStatus }
	// Unpaired, another certificate, refused or not understood: the screen is a notice, with no
	// tabs to switch between and no old numbers coming back.
	val turnedAway = turnsAway(state.conn)
	// The page open over the tabs while it is on screen: the bar names it, and Back closes it. Under
	// a notice the bar is the computer's, and Back leaves it.
	val page = pageShown(current, shownPages, turnedAway)
	BackHandler(enabled = page != null) { pages = shownPages.dropLast(1) }
	val currentList = lists.getOrPut(OnScreen(current ?: "", page != null)) { kept.listAt(OnScreen(current ?: "", page != null)) }
	val collapsed = rememberCollapsed(currentList)
	val haptics = LocalHapticFeedback.current
	val launcher = ui?.let {
		ActionLauncher(
			guard, vm::run, it, name, res,
			tap = { if (prefs.haptics) haptics.performHapticFeedback(HapticFeedbackType.ContextClick) },
			form = form,
			running = actionsState,
		)
	}

	// From when it couldn't be found until it answers: each look for it in between isn't a change.
	var lost by rememberSaveable { mutableStateOf(false) }
	LaunchedEffect(state.conn) {
		if (state.conn == Conn.Offline) lost = true else if (state.conn == Conn.Live) lost = false
	}
	val tabBar = ui != null && shownPages.isEmpty() && !turnedAway && tabs.size > 1

	CompositionLocalProvider(LocalHaze provides haze) {
		// The tab bar is measured first: the lists, the glass and the snackbar keep clear of what it covers.
		BottomBarLayout(
			Modifier.fillMaxSize(),
			bar = {
				if (ui != null && tabBar) {
					FloatingNavBar(
						items = tabs.map { id -> ui.dashboard(id).let { NavItem(it?.title ?: id, icon(it?.icon)) } },
						selected = tabs.indexOf(shownTab),
						onSelect = { tab = tabs[it] },
					)
				}
			},
		) {
			// What the tab bar covers, kept for the tabs' lists while a page is open and the bar is gone:
			// without its room, one scrolled to its end would move down as it left, and come back moved.
			val covered = bottomReserve()
			var underTabs by remember { mutableStateOf(covered) }
			// Old numbers stay while the connection comes back, marked as such under the title, big or small.
			val away = ui != null && state.conn != Conn.Live && !turnedAway
			val awayText = stringResource(if (state.conn == Conn.Offline) R.string.machine_offline_retrying else R.string.conn_reconnecting)
			SideEffect { if (shownPages.isEmpty()) underTabs = covered }
			Box(Modifier.fillMaxSize()) {
				Box(Modifier.fillMaxSize().hazeSource(haze)) {
					when {
						state.conn == Conn.Unauthorized -> Centered {
							Notice(Icons.Default.Warning, stringResource(R.string.machine_unpaired_title), stringResource(if (state.keyLost) R.string.machine_key_lost_body else R.string.machine_unpaired_body)) {
								Button(onClick = { onPairAgain(machine.toTarget()) }) { Text(stringResource(R.string.machine_pair_again)) }
							}
						}
						state.conn == Conn.CertificateChanged -> Centered {
							Notice(Icons.Default.Warning, stringResource(R.string.machine_cert_title), stringResource(R.string.machine_cert_body)) {
								// A reset service has a new certificate and a new id: pair with whatever answers, checked by eye, in this entry's place.
								Button(onClick = { onPairAgain(machine.toTarget().copy(fingerprint = null, id = null)) }) { Text(stringResource(R.string.machine_pair_again)) }
							}
						}
						state.conn == Conn.Refused -> Centered {
							Notice(Icons.Default.Warning, stringResource(R.string.machine_refused_title), state.refused?.text(resources())) {
								Button(onClick = { vm.retry() }) { Text(stringResource(R.string.retry)) }
							}
						}
						state.conn == Conn.Unreadable -> Centered {
							Column(verticalArrangement = Arrangement.spacedBy(Space.gap)) {
								Notice(Icons.Default.Warning, stringResource(R.string.machine_unreadable_title), state.refused?.text(resources())) {
									Button(onClick = { vm.retry() }) { Text(stringResource(R.string.retry)) }
								}
								// The likely why, when the computer asks for a newer app (A163).
								if (state.compat != Compat.Ok) CompatBanner(state.compat, state.hello?.version.orEmpty())
							}
						}
						state.conn == Conn.Incompatible -> Centered {
							val app = state.compat == Compat.UpdateApp
							Notice(
								Icons.Default.Warning,
								stringResource(if (app) R.string.compat_app_title else R.string.compat_service_title, MIN_ELAMOND),
								stringResource(if (app) R.string.compat_app_body else R.string.compat_service_body, state.hello?.version.orEmpty(), BuildConfig.VERSION_NAME),
							) {
								Button(onClick = { vm.retry() }) { Text(stringResource(R.string.retry)) }
								TextButton(onClick = { onHelp() }) { Text(stringResource(R.string.help)) }
							}
						}
						ui == null && state.conn == Conn.Offline -> Centered {
							Notice(ElIcons.Laptop, stringResource(R.string.machine_unreachable_title, name), stringResource(R.string.machine_unreachable_body)) {
								if (state.tried.isNotEmpty()) Tried(state.tried)
								Button(onClick = { vm.retry() }) { Text(stringResource(R.string.retry)) }
								TextButton(onClick = { onHelp() }) { Text(stringResource(R.string.help)) }
							}
						}
						// The computer answers, but this phone's role or profile has no tab there.
						ui != null && current == null -> Centered {
							Notice(ElIcons.Eye, stringResource(R.string.machine_nothing_title), stringResource(R.string.machine_nothing_body, name)) {
								TextButton(onClick = { onHelp() }) { Text(stringResource(R.string.help)) }
							}
						}
						ui == null || current == null || launcher == null -> Centered { CircularProgressIndicator() }
						else -> AnimatedContent(
							// As a tab or as a page, kept with it as it leaves: closing, a page is still one.
							targetState = OnScreen(current, page = page != null),
							transitionSpec = {
								when {
									!prefs.animations -> fadeIn(tween(0)) togetherWith fadeOut(tween(0))
									initialState.page || targetState.page -> (fadeIn(tween(Motion.DETAIL_IN)) + scaleIn(tween(Motion.DETAIL_IN), initialScale = Motion.DETAIL_SCALE)) togetherWith fadeOut(tween(Motion.DETAIL_OUT))
									else -> fadeIn(tween(Motion.TAB_IN)) togetherWith fadeOut(tween(Motion.TAB_OUT))
								}
							},
							label = "dashboard",
						) { shown ->
							val (d, isPage) = shown
							val list = lists.getOrPut(shown) { kept.listAt(shown) }
							val scope = DashScope(
								machine.id, ui, d, state.data[d]?.widgets.orEmpty(), vm, state, name,
								open = { target -> if (target != d && ui.dashboard(target) != null) pages = shownPages + target },
								actions = launcher,
								folds = folds,
								tables = tables,
								sorts = want.sorts,
								logs = want.logs,
								kept = shapes,
							)
							CompositionLocalProvider(LocalBottomReserve provides if (isPage) covered else maxOf(covered, underTabs)) {
								DashboardList(scope, list) {
									Column(verticalArrangement = Arrangement.spacedBy(Space.gap)) {
										MachineHeader(
											if (isPage) ui.dashboard(d)?.title ?: d else name,
											state,
											if (away) awayText else if (isPage) name else statusOf(d),
											list,
											headerPills(ui, state),
											ui.role,
											live = !isPage && liveOn(d),
											away = away,
										)
										if (state.compat != Compat.Ok) CompatBanner(state.compat, state.hello?.version.orEmpty())
										// What is on screen is old: where the computer was looked for, as the screen without any says.
										if (lost) {
											Banner(
												ElIcons.Laptop,
												Metric.colors.warn,
												if (state.tried.isEmpty()) stringResource(R.string.machine_unreachable_body) else stringResource(R.string.machine_tried_at, state.tried.joinToString(", ")),
												title = stringResource(R.string.machine_unreachable_title, name),
											)
										}
									}
								}
							}
						}
					}
				}

				GlassTopBar(
					title = page?.let { ui?.dashboard(it)?.title } ?: name,
					// No big title on a notice: the bar says whose it is.
					collapsed = collapsed || ui == null || turnedAway || current == null,
					onBack = { if (page != null) pages = shownPages.dropLast(1) else onBack() },
					subtitle = if (away) awayText else if (page != null) name else statusOf(current),
					subtitleColor = if (away) ink(Metric.colors.warn) else MaterialTheme.colorScheme.onSurfaceVariant,
					actions = {
						OverflowMenu { item ->
							// The editor, where the computer offers it to this phone's role.
							if (ui != null && !turnedAway && EDITOR_FEATURE in ui.service.features) {
								current?.let { d -> item(stringResource(R.string.editor_menu_edit)) { onEdit(d, false) } }
								item(stringResource(R.string.editor_menu_new)) { onEdit(null, false) }
								item(stringResource(R.string.editor_menu_tabs)) { onEdit(null, true) }
							}
							item(stringResource(R.string.settings)) { onSettings() }
							item(stringResource(R.string.help)) { onHelp() }
							item(stringResource(R.string.machine_forget)) { confirmForget = true }
						}
					},
				)

				if (ui != null && !turnedAway) BottomGlass(Modifier.align(Alignment.BottomCenter))

				Messages(snackbar, Modifier.align(Alignment.BottomCenter))
			}
		}
	}

	// The sheets and the form over the screen: a table's row, what a command printed, an action's values.
	if (ui != null && current != null && launcher != null) {
		// A row's action may open a page (the row's journal).
		val open = { target: String -> if (target != current && ui.dashboard(target) != null) pages = shownPages + target }
		val scope = DashScope(machine.id, ui, current, state.data[current]?.widgets.orEmpty(), vm, state, name, open, launcher, folds, tables, want.sorts, want.logs)
		TableSheet(scope)
	}
	ActionOutput(vm, ui, actionsState)
	form.value?.let { req ->
		ParamForm(req, onDismiss = { form.value = null }) { params -> launcher?.submit(req, params) }
	}

	if (confirmForget) {
		val forgetting = kept.forgetting
		GlassDialog(
			onDismiss = { if (!forgetting) confirmForget = false },
			title = stringResource(R.string.machine_forget_title, machine.name),
			text = stringResource(R.string.machine_forget_body),
			confirm = DialogButton(stringResource(R.string.machine_forget_confirm), busy = forgetting) {
				// The computer asked to unpair this phone, a few seconds at most; forgotten here whatever it says.
				if (kept.startForgetting()) pairingScope.launch {
					val store = MachineStore.get(ctx)
					val token = withContext(Dispatchers.Default) { store.token(machine) }
					val told = token != null && unpair(machine, token)
					store.remove(machine.id)
					forgetKept(ctx, machine.id)
					onForgotten(machine.name.takeUnless { told })
				}
			},
			dismiss = DialogButton(stringResource(R.string.cancel), enabled = !forgetting) { confirmForget = false },
		)
	}
}

/** The dashboard on screen: one of the computer's tabs, or a page open over them. */
internal data class OnScreen(val dashboard: String, val page: Boolean)

/**
 * What is open over a computer's screen: a table's row sheet (with the tables' searches), the form
 * of an action's values, and the computer being forgotten. In the screen's own store, so a rotation,
 * or the app's scale making the activity again, keeps them as it keeps the confirmation ([GuardState])
 * and the lambdas they hold stay the screen's; not past the process, so nothing comes back stuck.
 */
class MachineDialogs : ViewModel() {
	val tables = TableStates()
	val form = mutableStateOf<FormRequest?>(null)

	/** The tab shown, null until the screen first starts. */
	val tab = mutableStateOf<String?>(null)
	/** The pages open over the tab, the last on top. */
	val pages = mutableStateOf(listOf<String>())
	/**
	 * How far each list was scrolled as the screen left it: the first item and its offset, not the
	 * lists' states, which hold on to the activity they were last drawn in (A160).
	 */
	private val scrolled = mutableMapOf<OnScreen, Pair<Int, Int>>()

	/** A list's state where it was left, or at its top. */
	internal fun listAt(k: OnScreen): LazyListState = scrolled[k]?.let { (i, o) -> LazyListState(i, o) } ?: LazyListState()

	/** Where each of [lists] is scrolled, as the screen leaves. */
	internal fun keep(lists: Map<OnScreen, LazyListState>) {
		for ((k, s) in lists) scrolled[k] = s.firstVisibleItemIndex to s.firstVisibleItemScrollOffset
	}
	private var started = false

	/** The tab the screen starts on, the first time only: [last], the one this computer showed last. */
	fun startOn(last: String?) {
		if (started) return
		started = true
		tab.value = last
	}

	/** The computer is being forgotten: its request runs on in pairingScope, the dialog waits for it. */
	var forgetting by mutableStateOf(false)
		private set

	/** Whether forgetting starts now: once, however often Forget is tapped before the dialog knows. */
	fun startForgetting(): Boolean {
		if (forgetting) return false
		forgetting = true
		return true
	}
}

/** A computer forgotten here that couldn't be told to unpair the phone: how to remove the phone there. */
@Composable
fun ForgottenUntold(name: String, onDismiss: () -> Unit) {
	GlassDialog(
		onDismiss = onDismiss,
		title = stringResource(R.string.machine_forgotten_untold_title, name),
		text = stringResource(R.string.machine_forgotten_untold_body),
		confirm = DialogButton(stringResource(R.string.ok), onClick = onDismiss),
	)
}

/** The pills under the computer's name: the header dashboard's widgets with their states. */
private fun headerPills(ui: UiDoc, state: MachineState): List<Pair<Widget, WidgetState?>> {
	val id = ui.header ?: return emptyList()
	val dash = ui.dashboard(id) ?: return emptyList()
	val states = state.data[id]?.widgets.orEmpty()
	return allWidgets(dash.widgets).filter { it.type != "group" }.map { it to states[it.id] }
}

/** The big title: the computer's name (or a page's), how it's doing, the header's pills, and what this phone may do there. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun MachineHeader(
	title: String,
	state: MachineState,
	status: String,
	list: LazyListState,
	pills: List<Pair<Widget, WidgetState?>>,
	role: String?,
	live: Boolean,
	away: Boolean,
) {
	BigTitle(
		title,
		list = list,
		subtitle = {
			Text(
				status,
				style = MaterialTheme.typography.titleSmall,
				color = when {
					away -> ink(Metric.colors.warn)
					live && state.conn == Conn.Live -> ink(Metric.colors.good)
					else -> MaterialTheme.colorScheme.onSurfaceVariant
				},
			)
		},
		extra = if (pills.isEmpty() && role == null) null else ({
			FlowRow(horizontalArrangement = Arrangement.spacedBy(Space.s), verticalArrangement = Arrangement.spacedBy(Space.s)) {
				for ((w, s) in pills) HeaderPill(w, s)
				role?.let { RolePill(it) }
			}
		}),
	)
}

/** One of the header's widgets as a pill: its text, coloured by its level (with a dot) or its colour. */
@Composable
private fun HeaderPill(w: Widget, s: WidgetState?) {
	val text = s?.text ?: Fmt.format(s?.v, w.format, w.unit) ?: w.text ?: return
	if (text.isBlank()) return
	val level = levelColor(s?.level ?: w.level, s?.blend, Metric.colors.good)
	Pill(text, level ?: if (w.color != null) accent(w.color) else MaterialTheme.colorScheme.secondary, dot = level != null)
}

/** This phone's role on the computer, small among the other pills; a screen reader also hears what it allows. */
@Composable
private fun RolePill(role: String) {
	val name = roleName(role)
	val known = PhoneRole.of(role)
	val description = if (known != null) stringResource(R.string.a11y_role, name, stringResource(known.about())) else stringResource(R.string.a11y_role_unknown, name)
	Pill(name, MaterialTheme.colorScheme.primary, Modifier.clearAndSetSemantics { contentDescription = description })
}

/** A role by the name `elamond clients role` takes, which a newer service's may be. */
@Composable
fun roleName(role: String): String = when (PhoneRole.of(role)) {
	PhoneRole.Glance -> stringResource(R.string.role_glance)
	PhoneRole.Monitor -> stringResource(R.string.role_monitor)
	PhoneRole.Operate -> stringResource(R.string.role_operate)
	PhoneRole.Admin -> stringResource(R.string.role_admin)
	PhoneRole.Owner -> stringResource(R.string.role_owner)
	null -> role.replaceFirstChar { it.uppercase() }
}

@StringRes
private fun PhoneRole.about(): Int = when (this) {
	PhoneRole.Glance -> R.string.role_glance_about
	PhoneRole.Monitor -> R.string.role_monitor_about
	PhoneRole.Operate -> R.string.role_operate_about
	PhoneRole.Admin -> R.string.role_admin_about
	PhoneRole.Owner -> R.string.role_owner_about
}

/**
 * In the middle of what the bars leave: under the top bar, above whatever covers the bottom. What
 * is taller than that, in large type, scrolls.
 */
@Composable
internal fun Centered(content: @Composable () -> Unit) {
	Box(
		Modifier.fillMaxSize().statusBarsPadding().padding(start = sideInset(), end = sideInset(), top = topBarHeight(), bottom = bottomReserve()),
		contentAlignment = Alignment.Center,
	) {
		Box(Modifier.verticalScroll(rememberScrollState()), contentAlignment = Alignment.Center) { content() }
	}
}

/** The addresses and names a computer was looked for at, in vain: small, in monospace, wrapping between them. */
@Composable
private fun Tried(hosts: List<String>) {
	Column(horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(Space.xs)) {
		Text(stringResource(R.string.machine_unreachable_tried), style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
		Text(
			hosts.joinToString(", "),
			style = MaterialTheme.typography.bodySmall,
			fontFamily = FontFamily.Monospace,
			color = MaterialTheme.colorScheme.onSurfaceVariant,
			textAlign = TextAlign.Center,
		)
	}
}

/** Whether the computer turned this phone away (unpaired, another certificate, refused, not understood): its screen is a notice then. */
internal fun turnsAway(conn: Conn): Boolean = conn in TURNED_AWAY

private val TURNED_AWAY = setOf(Conn.Unauthorized, Conn.CertificateChanged, Conn.Refused, Conn.Incompatible, Conn.Unreadable)

/** What `service.features` says when the computer offers this phone's role the dashboard editor (elamond 0.11). */
const val EDITOR_FEATURE = "editor"

/**
 * The page the top bar names and Back closes: [current], when it is one of the open [pages] and on
 * screen. Turned away, the screen is the computer's notice whatever page was open: none.
 */
internal fun pageShown(current: String?, pages: List<String>, turnedAway: Boolean): String? =
	current?.takeIf { !turnedAway && it in pages }

@Composable
private fun connText(conn: Conn, intervalMs: Int): String = when (conn) {
	Conn.Live -> stringResource(R.string.conn_live, Fmt.seconds(intervalMs))
	Conn.Connecting -> stringResource(R.string.conn_connecting)
	Conn.Reconnecting -> stringResource(R.string.conn_reconnecting)
	Conn.Offline -> stringResource(R.string.offline)
	Conn.Unauthorized -> stringResource(R.string.conn_unauthorized)
	Conn.CertificateChanged -> stringResource(R.string.conn_certificate_changed)
	Conn.Refused -> stringResource(R.string.conn_refused)
	Conn.Incompatible -> stringResource(R.string.conn_incompatible)
	Conn.Unreadable -> stringResource(R.string.conn_unreadable)
}

fun Message.text(res: Resources): String = when (this) {
	is Message.Res -> res.getString(id, *args.toTypedArray())
	is Message.Text -> text
}

/** A note under the title when the app or the service is older than the other likes; it works either way. */
@Composable
private fun CompatBanner(compat: Compat, version: String) {
	var dismissed by rememberSaveable { mutableStateOf(false) }
	if (dismissed) return
	Banner(
		Icons.Default.Warning,
		Metric.colors.warn,
		if (compat == Compat.UpdateApp) stringResource(R.string.compat_update_app) else stringResource(R.string.compat_update_elamond, version, MIN_ELAMOND),
		trailing = { IconButton(onClick = { dismissed = true }) { Icon(Icons.Default.Close, stringResource(R.string.compat_dismiss)) } },
	)
}

/** Pairing this computer again, in its entry's place. */
fun Machine.toTarget() = PairTarget(hosts = hostsToTry(), port = port, name = name, id = id, fingerprint = fingerprint, replaces = id)
