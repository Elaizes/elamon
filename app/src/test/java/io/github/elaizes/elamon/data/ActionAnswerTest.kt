package io.github.elaizes.elamon.data

import java.net.InetAddress
import java.net.ServerSocket
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import kotlinx.serialization.json.JsonObject

/**
 * An action whose request reached the computer, and whose answer was lost on the way, may have run:
 * it isn't said to be a computer not reached (G211).
 */
class ActionAnswerTest {
	private val none = JsonObject(emptyMap())

	@Test
	fun nothingIsSentAgainOnItsOwn() = runBlocking {
		// An editor's write, a pairing's code or a stream's change, its connection lost before the answer.
		val write = "/api/v1/admin/editor/dashboards/mine"
		ServiceStandIn("a".repeat(Limits.ID_HEX), InetAddress.getByName("127.0.0.1")).use { s ->
			s.silent = setOf(write, "/api/v1/pair")
			val client = ElamondClient("127.0.0.1", s.port, s.fingerprint, "t0ken")
			withTimeout(30_000) {
				assertEquals(ElamondException.Kind.Unreachable, assertFailsWith<ElamondException> { client.editorWrite(write, none) }.kind)
				assertEquals(1, s.asked.count { it.startsWith("POST $write") }, "${s.asked}")
				assertEquals(ElamondException.Kind.Unreachable, assertFailsWith<ElamondException> { client.pair("123456", "Pixel 9") }.kind)
				assertEquals(1, s.asked.count { it.startsWith("POST /api/v1/pair") }, "${s.asked}")
			}
		}
	}

	@Test
	fun anAnswerLostOnTheWayIsNotAComputerNotReached() = runBlocking {
		ServiceStandIn("a".repeat(Limits.ID_HEX), InetAddress.getByName("127.0.0.1")).use { s ->
			val client = ElamondClient("127.0.0.1", s.port, s.fingerprint, "t0ken")
			withTimeout(30_000) {
				// Answered: how the command ended, or why the computer refused it.
				s.action = "200 OK" to """{"ok":true,"exit_code":3,"timed_out":false,"output":"no"}"""
				assertEquals(ActionResult(exitCode = 3, output = "no"), client.action("hello", none))
				s.action = "404 Not Found" to """{"error":"no_such_action"}"""
				assertEquals("no_such_action", assertFailsWith<ElamondException> { client.action("hello", none) }.code)
				// Sent, and the connection closed before an answer: sent once, not again on its own.
				val sent = s.asked.count { it.startsWith("POST /api/v1/actions/") }
				s.action = null
				assertEquals(ElamondException.Kind.Unanswered, assertFailsWith<ElamondException> { client.action("hello", none) }.kind)
				assertEquals(sent + 1, s.asked.count { it.startsWith("POST /api/v1/actions/") }, "${s.asked}")
			}
		}
		// Nothing there to send it to: not reached, as before.
		val closed = ServerSocket(0).use { it.localPort }
		val e = assertFailsWith<ElamondException> { ElamondClient("127.0.0.1", closed, pin = null).action("hello", none) }
		assertEquals(ElamondException.Kind.Unreachable, e.kind)
	}
}
