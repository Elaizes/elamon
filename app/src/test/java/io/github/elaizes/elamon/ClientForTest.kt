package io.github.elaizes.elamon

import java.net.InetAddress
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import io.github.elaizes.elamon.data.APP_API
import io.github.elaizes.elamon.data.ElamondException
import io.github.elaizes.elamon.data.GcmTokenCipher
import io.github.elaizes.elamon.data.Limits
import io.github.elaizes.elamon.data.Machine
import io.github.elaizes.elamon.data.MachineStore
import io.github.elaizes.elamon.data.MemoryFile
import io.github.elaizes.elamon.data.MemoryKeys
import io.github.elaizes.elamon.data.ServiceStandIn

/** Where a computer's screen sends an action, a cover's or a range's request. */
class ClientForTest {
	@Test
	fun awayFromTheAddressTheLastReadingCameFromTheComputerIsLookedFor() = runBlocking {
		ServiceStandIn("a".repeat(Limits.ID_HEX), InetAddress.getByName("127.0.0.1")).use { s ->
			s.api = APP_API
			val store = MachineStore(MemoryFile(), GcmTokenCipher(MemoryKeys()))
			// Read last at 127.0.0.9, where nothing answers now; it does at another of its addresses.
			store.put(Machine(id = s.id, name = "Desk", hosts = listOf("127.0.0.9", "127.0.0.1"), port = s.port, fingerprint = s.fingerprint, lastHost = "127.0.0.9"), "t0ken")
			val machine = store.get(s.id)!!
			val state = MachineState(conn = Conn.Live, host = "127.0.0.9")
			withTimeout(30_000) {
				// Live: the address the stream is on, without asking.
				assertEquals("127.0.0.9", clientFor(machine, store, state.liveHost).host)
				assertEquals(emptyList(), s.asked)
				for (conn in listOf(Conn.Reconnecting, Conn.Connecting, Conn.Offline)) {
					assertEquals("127.0.0.1", clientFor(machine, store, state.copy(conn = conn).liveHost).host)
				}
			}
			s.close()
			assertEquals(ElamondException.Kind.Unreachable, assertFailsWith<ElamondException> { clientFor(machine, store, null) }.kind)
		}
	}
}
