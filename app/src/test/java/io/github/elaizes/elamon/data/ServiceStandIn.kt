package io.github.elaizes.elamon.data

import java.io.File
import java.io.IOException
import java.net.InetAddress
import java.net.InetSocketAddress
import java.nio.file.Files
import java.security.KeyStore
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.TimeUnit
import javax.net.ssl.KeyManagerFactory
import javax.net.ssl.SSLContext
import javax.net.ssl.SSLServerSocket
import kotlin.concurrent.thread

/**
 * An elamond stand-in: TLS with its own self-signed certificate, answering hello, unpair as [unpair]
 * says and an action as [action] says.
 */
internal class ServiceStandIn(val id: String, address: InetAddress, port: Int = 0) : AutoCloseable {
	private val keys = File(Files.createTempDirectory("elamon-test").toFile(), "key.p12")
	private val socket: SSLServerSocket
	val fingerprint: String

	/** Its answer to unpair, a status line and a body; null as before 0.6.2, which hasn't it. */
	@Volatile var unpair: Pair<String, String>? = null

	/** Its answer to an action, as [unpair]'s; null hangs up once it has read the request, as a connection lost on the way does. */
	@Volatile var action: Pair<String, String>? = null

	/** The API it says it speaks. */
	@Volatile var api = 1

	/** Paths it hangs up on once it has read the request, as [action] when null. */
	@Volatile var silent: Set<String> = emptySet()

	/** The requests it had: the method, the path, and the token when one came. */
	val asked = CopyOnWriteArrayList<String>()

	init {
		// keytool comes with the JDK the tests run on.
		val keytool = File(System.getProperty("java.home"), "bin/keytool").path
		val p = ProcessBuilder(
			keytool, "-genkeypair", "-alias", "elamond", "-keyalg", "EC", "-groupname", "secp256r1",
			"-dname", "CN=elamond", "-validity", "2", "-storetype", "PKCS12",
			"-keystore", keys.path, "-storepass", PASSWORD, "-keypass", PASSWORD,
		).redirectErrorStream(true).start()
		p.inputStream.readBytes()
		check(p.waitFor(60, TimeUnit.SECONDS) && p.exitValue() == 0) { "keytool failed" }
		val store = KeyStore.getInstance("PKCS12").apply { keys.inputStream().use { load(it, PASSWORD.toCharArray()) } }
		fingerprint = ElamondClient.sha256Hex(store.getCertificate("elamond").encoded)
		val kmf = KeyManagerFactory.getInstance(KeyManagerFactory.getDefaultAlgorithm()).apply { init(store, PASSWORD.toCharArray()) }
		val tls = SSLContext.getInstance("TLS").apply { init(kmf.keyManagers, null, null) }
		socket = (tls.serverSocketFactory.createServerSocket() as SSLServerSocket).apply { bind(InetSocketAddress(address, port)) }
		thread(isDaemon = true) { serve() }
	}

	val port: Int get() = socket.localPort

	private fun serve() {
		try {
			while (true) {
				val s = socket.accept()
				thread(isDaemon = true) {
					runCatching {
						s.use {
							val reader = s.inputStream.bufferedReader()
							val request = reader.readLine()?.split(' ').orEmpty()
							val headers = generateSequence { reader.readLine()?.ifEmpty { null } }.toList()
							asked += (request.take(2) + headers.filter { it.startsWith("Authorization:") }).joinToString(" ")
							// The body read too (JSON, a character a byte), so that closing cuts no answer short.
							val length = headers.firstOrNull { it.startsWith("Content-Length:", ignoreCase = true) }?.substringAfter(':')?.trim()?.toInt() ?: 0
							repeat(length) { reader.read() }
							val path = request.getOrNull(1).orEmpty()
							val (status, body) = when {
								path in silent -> return@use
								path == "/api/v1/hello" -> "200 OK" to """{"app":"elamon","api":$api,"id":"$id","name":"Computer $id","version":"0.5.0","min_app":"0.5.0"}"""
								path.startsWith("/api/v1/actions/") -> action ?: return@use
								else -> unpair?.takeIf { path == "/api/v1/unpair" } ?: ("404 Not Found" to """{"error":"not_found"}""")
							}
							val bytes = body.toByteArray()
							s.outputStream.write("HTTP/1.1 $status\r\nContent-Type: application/json\r\nContent-Length: ${bytes.size}\r\nConnection: close\r\n\r\n".toByteArray() + bytes)
							s.outputStream.flush()
						}
					}
				}
			}
		} catch (_: IOException) {
			// Closed at the end of the test.
		}
	}

	override fun close() {
		socket.close()
		keys.parentFile.deleteRecursively()
	}

	private companion object {
		const val PASSWORD = "elamon-test"
	}
}
