package io.github.elaizes.elamon

import java.io.File
import java.io.IOException
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotEquals
import kotlin.test.assertTrue
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.int
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import io.github.elaizes.elamon.data.ElamondException
import io.github.elaizes.elamon.data.ElamondException.Kind

class ErrorsTest {
	private fun answer(status: Int, code: String, message: String? = null): ElamondException =
		ElamondException.fromResponse(status, if (message == null) """{"error":"$code"}""" else """{"error":"$code","message":"$message"}""")

	@Test
	fun kindsFromAnswers() {
		assertEquals(Kind.Unauthorized, answer(401, "unauthorized").kind)
		assertEquals(Kind.ControlDisabled, answer(403, "control_disabled").kind)
		assertEquals(Kind.NotPermitted, answer(403, "not_permitted").kind)
		assertEquals(Kind.WrongCode, answer(403, "wrong_code").kind)
		assertEquals(Kind.NoPairing, answer(403, "no_pairing").kind)
		// A 0.6.1 service limits wrong codes per address; the pairing screen tells it apart by status and code.
		assertEquals(429, answer(429, "too_many_requests").status)
		assertEquals("too_many_requests", answer(429, "too_many_requests").code)
		// elamond asks at the computer, which said no or nothing.
		assertEquals(Kind.PairDeclined, answer(403, "pair_declined").kind)
		assertEquals(Kind.Forbidden, answer(403, "something_new").kind)
		assertEquals(Kind.NotAllowed, answer(403, "not_allowed").kind)
		// A station's command without its typed text: the text comes beside the code.
		assertEquals("outlet.1.load.off", answer(403, "confirm_required", "outlet.1.load.off").detail)
		assertEquals(Kind.Conflict, answer(409, "process_changed").kind)
		for (code in listOf("not_found", "no_such_process", "no_such_action", "no_art", "no_such_dashboard", "no_such_widget", "no_such_stream")) {
			assertEquals(Kind.NotFound, answer(404, code).kind, code)
		}
		for (code in listOf("unknown_signal", "bad_param", "bad_sort")) {
			assertEquals(Kind.BadRequest, answer(400, code).kind, code)
		}
		assertEquals(Kind.Failed, answer(500, "storage").kind)
		assertEquals(Kind.Failed, answer(502, "failed", "boom").kind)
		assertEquals(Kind.Protocol, ElamondException.fromResponse(418, "not json").kind)
		assertEquals(Kind.Failed, ElamondException.fromResponse(503, "").kind)
	}

	@Test
	fun theAdminApisAnswers() {
		// elamond/fixtures/0.11/admin-save.json: the answers to writing the settings, by case.
		val dir = File(System.getProperty("elamon.fixtures") ?: error("elamon.fixtures isn't set; run the tests through Gradle"))
		val cases = Json.parseToJsonElement(File(dir, "0.11/admin-save.json").readText()).jsonObject
		val kinds = mapOf(
			"changed_on_disk" to Kind.Conflict,
			"bad_settings" to Kind.BadRequest,
			"read_only" to Kind.Forbidden,
			"writes_off" to Kind.Forbidden,
			"bad_name" to Kind.BadRequest,
			"not_allowed" to Kind.NotAllowed,
			"admin_off" to Kind.Forbidden,
			"at_computer" to Kind.Forbidden,
		)
		for ((name, kind) in kinds) {
			val case = cases.getValue(name).jsonObject
			val e = ElamondException.fromResponse(case.getValue("status").jsonPrimitive.int, case.getValue("body").toString())
			assertEquals(kind, e.kind, name)
			assertEquals(name, e.code)
			// What else the answer carries stays with it: the mistakes, the file's hash now.
			assertEquals<JsonElement?>(case.getValue("body"), e.body, name)
		}
		// A read-only file's answer says why in its message; the words are the app's.
		assertEquals(Message.Res(R.string.err_read_only), messageFor(ElamondException.fromResponse(403, cases.getValue("read_only").jsonObject.getValue("body").toString())))
		// Plain text, as for a body over the limit: no body to keep.
		assertEquals(null, ElamondException.fromResponse(413, "too large").body)
	}

	@Test
	fun answerKeepsCodeAndStatus() {
		val e = answer(404, "no_such_process")
		assertEquals("no_such_process", e.code)
		assertEquals(404, e.status)
		assertEquals("boom", answer(502, "failed", "boom").message)
		assertEquals("HTTP 418", ElamondException.fromResponse(418, "").message)
	}

	@Test
	fun everyCodeHasItsOwnWords() {
		val expected = mapOf(
			(401 to "unauthorized") to R.string.err_unauthorized,
			(403 to "control_disabled") to R.string.err_control_disabled,
			(403 to "not_permitted") to R.string.err_not_permitted,
			(403 to "wrong_code") to R.string.err_wrong_code,
			(403 to "no_pairing") to R.string.err_no_pairing,
			(403 to "pair_declined") to R.string.err_pair_declined,
			(404 to "not_found") to R.string.err_not_found,
			(404 to "no_such_process") to R.string.err_no_such_process,
			(404 to "no_such_action") to R.string.err_no_such_action,
			(404 to "no_art") to R.string.err_no_art,
			(400 to "unknown_signal") to R.string.err_unknown_signal,
			(500 to "storage") to R.string.err_storage,
			(403 to "not_allowed") to R.string.err_not_allowed,
			(409 to "process_changed") to R.string.err_process_changed,
			(403 to "too_many_phones") to R.string.err_too_many_phones,
			(403 to "rekey_refused") to R.string.err_rekey_refused,
			(404 to "no_such_dashboard") to R.string.err_no_such_dashboard,
			(404 to "no_such_stream") to R.string.err_no_such_stream,
			(400 to "bad_sort") to R.string.err_bad_sort,
			(404 to "no_such_widget") to R.string.err_no_such_widget,
			(403 to "confirm_required") to R.string.err_confirm_required,
			// elamond 0.11: the admin API and the dashboard editor.
			(403 to "bad_origin") to R.string.err_bad_origin,
			(403 to "admin_off") to R.string.err_admin_off,
			(403 to "writes_off") to R.string.err_writes_off,
			(403 to "read_only") to R.string.err_read_only,
			(403 to "at_computer") to R.string.err_at_computer,
			(400 to "bad_name") to R.string.err_bad_name,
			(409 to "changed_on_disk") to R.string.err_changed_on_disk,
			(422 to "bad_settings") to R.string.err_bad_settings,
		)
		for ((sent, id) in expected) {
			assertEquals(Message.Res(id), messageFor(answer(sent.first, sent.second)), sent.second)
		}
		assertEquals(expected.values.size, expected.values.toSet().size, "two codes share their words")
	}

	@Test
	fun everyCodeTheServiceHasIsKnown() {
		// elamond/fixtures/errors.json: the service's own list of codes with their statuses.
		val dir = File(System.getProperty("elamon.fixtures") ?: error("elamon.fixtures isn't set; run the tests through Gradle"))
		val list = Json.parseToJsonElement(File(dir, "errors.json").readText()).jsonArray
		assertTrue(list.isNotEmpty())
		val generic = setOf(R.string.err_code, R.string.err_refused, R.string.err_protocol, R.string.err_unknown)
		for (item in list) {
			val code = item.jsonObject.getValue("error").jsonPrimitive.content
			val status = item.jsonObject.getValue("status").jsonPrimitive.int
			val e = answer(status, code)
			assertNotEquals(Kind.Protocol, e.kind, code)
			val m = messageFor(e)
			assertTrue(m is Message.Res && m.id !in generic, "$code ($status) has no words of its own: $m")
		}
	}

	@Test
	fun failedShowsTheComputersWords() {
		assertEquals(Message.Text("unit not found"), messageFor(answer(502, "failed", "unit not found")))
		assertEquals(Message.Res(R.string.err_failed), messageFor(answer(502, "failed")))
		assertEquals(Message.Res(R.string.err_failed), messageFor(answer(502, "failed", " ")))
	}

	@Test
	fun aBadParameterIsNamed() {
		// The service says which parameter it didn't take.
		assertEquals(Message.Res(R.string.err_bad_param, listOf("speed")), messageFor(answer(400, "bad_param", "speed")))
		assertEquals("speed", answer(400, "bad_param", "speed").detail)
		assertEquals(Message.Res(R.string.err_bad_param, listOf("?")), messageFor(answer(400, "bad_param")))
	}

	@Test
	fun connectionProblems() {
		assertEquals(Message.Res(R.string.err_unauthorized), messageFor(ElamondException(Kind.Unauthorized)))
		assertEquals(Message.Res(R.string.err_certificate_changed), messageFor(ElamondException(Kind.CertificateChanged)))
		assertEquals(Message.Res(R.string.err_unreachable), messageFor(ElamondException(Kind.Unreachable, "timeout")))
		// An action sent, its answer lost on the way: it may have run, the computer was reached (G211).
		assertEquals(Message.Res(R.string.err_unanswered), messageFor(ElamondException(Kind.Unanswered, "Connection reset")))
		assertEquals(Message.Res(R.string.err_protocol), messageFor(ElamondException(Kind.Protocol, "Unexpected JSON token")))
		assertNotEquals(messageFor(ElamondException(Kind.Unauthorized)), messageFor(ElamondException(Kind.CertificateChanged)))
	}

	@Test
	fun codesFromNewerServicesShowAsTheyAre() {
		assertEquals(Message.Res(R.string.err_code, listOf("rate_limited")), messageFor(answer(403, "rate_limited")))
		assertEquals(Message.Res(R.string.err_code, listOf("too_long")), messageFor(answer(400, "too_long")))
		assertEquals(Message.Res(R.string.err_refused), messageFor(ElamondException.fromResponse(403, "")))
		// A code from a newer service.
		assertEquals(Message.Res(R.string.err_code, listOf("pid_reused")), messageFor(answer(409, "pid_reused")))
	}

	@Test
	fun otherFailures() {
		assertEquals(Message.Res(R.string.err_unknown), messageFor(IOException("x")))
		assertEquals(Message.Res(R.string.err_unknown), messageFor(IllegalStateException()))
	}
}
