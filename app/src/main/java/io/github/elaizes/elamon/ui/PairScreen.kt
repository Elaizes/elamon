package io.github.elaizes.elamon.ui

import android.app.Application
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.lifecycle.ViewModelStoreOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import io.github.elaizes.elamon.PairState
import io.github.elaizes.elamon.PairStep
import io.github.elaizes.elamon.PairViewModel
import io.github.elaizes.elamon.R
import io.github.elaizes.elamon.data.ElamondClient
import io.github.elaizes.elamon.data.Limits
import io.github.elaizes.elamon.data.PairTarget
import io.github.elaizes.elamon.data.Machine

@Composable
fun PairScreen(target: PairTarget, owner: ViewModelStoreOwner, onBack: () -> Unit, onPaired: (Machine) -> Unit, onHelp: () -> Unit) {
	val ctx = LocalContext.current
	val vm: PairViewModel = viewModel(
		viewModelStoreOwner = owner,
		factory = PairViewModel.Factory(ctx.applicationContext as Application, target),
	)
	val state by vm.state.collectAsStateWithLifecycle()
	// Kept through a rotation, not through the process gone: the code is the pairing's secret (A157).
	var code by vm.code

	val paired by rememberUpdatedState(onPaired)
	state.paired?.let { machine -> LaunchedEffect(machine) { paired(machine) } }

	Box(Modifier.fillMaxSize()) {
		// What there is to wait for or read, in the middle; what there is to do, from the top, above the
		// keyboard too, so the code and the button can be scrolled into sight while typing.
		val step = state.step
		Column(
			Modifier.fillMaxSize().statusBarsPadding().padding(top = topBarHeight()).imePadding().verticalScroll(rememberScrollState()).overSystemBar()
				.padding(horizontal = Space.screen + sideInset(), vertical = Space.l),
			horizontalAlignment = Alignment.CenterHorizontally,
			verticalArrangement = Arrangement.spacedBy(Space.l, if (step is PairStep.Ready) Alignment.Top else Alignment.CenterVertically),
		) {
			when (step) {
				PairStep.Connecting -> {
					Text(stringResource(R.string.pair_connecting, target.name ?: target.hosts.first()), textAlign = TextAlign.Center)
					CircularProgressIndicator()
				}
				is PairStep.Failed -> Notice(Icons.Default.Warning, stringResource(R.string.pair_failed), stringResource(step.message)) {
					Button(onClick = { vm.connect() }) { Text(stringResource(R.string.retry)) }
					TextButton(onClick = onHelp) { Text(stringResource(R.string.help)) }
				}
				is PairStep.Ready -> {
					IconBadge(ElIcons.Laptop, MaterialTheme.colorScheme.primary, Sizes.badgeNotice)
					Ready(target, step, state, code, onCode = { code = it }) { vm.pair(code) }
				}
			}
		}
		GlassTopBar(stringResource(R.string.pair_title), collapsed = true, onBack = onBack)
	}
}

@Composable
private fun Ready(target: PairTarget, s: PairStep.Ready, state: PairState, code: String, onCode: (String) -> Unit, onPair: () -> Unit) {
	Text(
		stringResource(R.string.pair_with, s.hello.name),
		style = MaterialTheme.typography.headlineSmall,
		fontWeight = FontWeight.SemiBold,
		textAlign = TextAlign.Center,
	)
	Text(
		"${s.host}:${target.port}",
		style = MaterialTheme.typography.bodyMedium,
		color = MaterialTheme.colorScheme.onSurfaceVariant,
	)
	// A link carries the certificate and the code; anything else is paired by code, and the
	// person first checks that the certificate is their computer's.
	val fromLink = target.fingerprint != null && target.code != null
	val byCode = target.fingerprint == null
	// The certificate whose digits were checked: asked again for another (the computer found anew
	// after a retry, or after the process was gone), which rememberSaveable's key alone doesn't
	// do for a value it brings back (A157).
	var matched by rememberSaveable { mutableStateOf<String?>(null) }
	val digitsMatch = matched != null && matched == s.fingerprint
	val codeOpen = !byCode || digitsMatch
	if (!fromLink) {
		if (byCode) {
			Text(stringResource(R.string.pair_compare), textAlign = TextAlign.Center, style = MaterialTheme.typography.bodyMedium)
			Fingerprint(s.fingerprint)
			if (!digitsMatch) {
				FilledTonalButton(onClick = { matched = s.fingerprint }, modifier = Modifier.fillMaxWidth()) { Text(stringResource(R.string.pair_digits_match)) }
			}
		}
		OutlinedTextField(
			value = code,
			onValueChange = { v -> onCode(v.filter { it in '0'..'9' }.take(Limits.PAIRING_DIGITS)) },
			label = { Text(stringResource(R.string.pair_code)) },
			enabled = codeOpen,
			singleLine = true,
			isError = state.codeError != null,
			supportingText = { Text(stringResource(state.codeError ?: if (codeOpen) R.string.pair_code_hint else R.string.pair_code_after_digits)) },
			keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.NumberPassword, imeAction = ImeAction.Done),
			keyboardActions = KeyboardActions(onDone = { if (code.length == Limits.PAIRING_DIGITS) onPair() }),
			textStyle = MaterialTheme.typography.headlineSmall.copy(textAlign = TextAlign.Center, fontFamily = FontFamily.Monospace),
			modifier = Modifier.fillMaxWidth(),
		)
	} else {
		// Any web page can open such a link, not only the QR code elamond pair prints.
		Text(stringResource(R.string.pair_from_link, s.hello.name), textAlign = TextAlign.Center, style = MaterialTheme.typography.bodyMedium)
		state.codeError?.let { Text(stringResource(it), color = MaterialTheme.colorScheme.error, textAlign = TextAlign.Center) }
	}
	if (state.confirmOnComputer) {
		Column(
			Modifier.fillMaxWidth().background(MaterialTheme.colorScheme.surfaceContainerHigh, InnerShape).padding(Space.l).semantics { liveRegion = LiveRegionMode.Polite },
			horizontalAlignment = Alignment.CenterHorizontally,
			verticalArrangement = Arrangement.spacedBy(Space.xs),
		) {
			Text(stringResource(R.string.pair_confirm_title), style = MaterialTheme.typography.titleMedium, textAlign = TextAlign.Center)
			Text(stringResource(R.string.pair_confirm_body), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, textAlign = TextAlign.Center)
		}
	}
	val busy = state.busy || state.paired != null
	Button(onClick = onPair, enabled = !busy && codeOpen && code.length == Limits.PAIRING_DIGITS, modifier = Modifier.fillMaxWidth()) {
		if (busy) Spinner() else Text(stringResource(R.string.pair))
	}
}

/** The first [Limits.FINGERPRINT_SHOWN] hex digits of a certificate, grouped as `elamond pair` prints them. */
@Composable
private fun Fingerprint(fp: String) {
	Text(
		ElamondClient.prettyFingerprint(fp),
		fontFamily = FontFamily.Monospace,
		style = MaterialTheme.typography.titleMedium,
		textAlign = TextAlign.Center,
		modifier = Modifier
			.fillMaxWidth()
			.background(MaterialTheme.colorScheme.surfaceContainerHigh, InnerShape)
			.padding(Space.l),
	)
}
