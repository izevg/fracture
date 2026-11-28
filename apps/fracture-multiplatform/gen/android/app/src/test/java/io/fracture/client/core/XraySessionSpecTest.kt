package io.fracture.client.core

import io.fracture.client.vpn.store.DeferredApplySharedPreferences
import io.fracture.client.vpn.store.VpnStatusStore
import java.io.File
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

class XraySessionSpecTest {
    private lateinit var dir: File

    @Before
    fun setUp() {
        dir = File(System.getProperty("java.io.tmpdir"), "spec-test-${System.nanoTime()}").apply { mkdirs() }
        VpnStatusStore.resetForTests(DeferredApplySharedPreferences())
    }

    @After
    fun tearDown() {
        dir.deleteRecursively()
        VpnStatusStore.resetForTests(null)
    }

    private val valid = """
        {"configJson":"{}","preflightConfigJson":"{}","metricsPort":12434,"inboundTag":"tun-in",
         "mtu":9000,"dnsServers":["1.1.1.1"],"tunAddressV4":"10.8.0.2","tunAddressV6":null,
         "logLevel":"info","sessionId":"s1","activeOutbound":"proxy"}
    """.trimIndent()

    @Test
    fun validFileParses() {
        val file = File(dir, "s1.json").apply { writeText(valid) }
        val spec = XraySessionSpec.read(file.path)!!
        assertEquals(9000, spec.mtu)
        assertEquals(FractureConsts.TUNNEL_INBOUND_TAG, spec.inboundTag)
        assertNull(spec.tunAddressV6)
        assertNull(spec.relayEgressBudget)
        assertNull(XraySessionSpec.rejectionCode(file.path))
    }

    @Test
    fun rustRelayBudgetIsReadWithTheSessionSpec() {
        val budget = JSONObject().put("totalMs", 45_000).put("perTargetMs", 24_000)
        val json = JSONObject(valid).put("relayEgressBudget", budget).toString()

        val spec = XraySessionSpec.parse(json)

        assertEquals(RelayEgressBudget(45_000, 24_000), spec?.relayEgressBudget)
    }

    @Test
    fun relayBudgetRejectsTargetDeadlineLongerThanTotal() {
        val budget = JSONObject().put("totalMs", 8_000).put("perTargetMs", 24_000)
        val json = JSONObject(valid).put("relayEgressBudget", budget).toString()

        val spec = XraySessionSpec.parse(json)

        assertNull(spec)
    }

    @Test
    fun relayIntentReadsTheRustRecoveryGrantAndMatchesItsSession() {
        val expiresAt = 2_000_000_000L
        val specPath = File(dir, "s-relay.json").path
        val grant = recoveryGrantJson(expiresAt)
        val intent = recoveryIntentJson(expiresAt).put("recoveryGrant", grant)
        File(dir, "s-relay.intent.json").writeText(intent.toString())

        val loaded = RelaySessionIntent.readForSpec(specPath)
        val verified = loaded?.recoveryGrantFor("s-relay", 3L, 9L)

        assertEquals("a".repeat(64), verified?.subscriptionUrlHash)
        assertEquals("b".repeat(64), verified?.subscriptionDigest)
        assertEquals("c".repeat(64), verified?.profileIdentity)
        assertEquals("d".repeat(64), verified?.outboundDigest)
        assertEquals("relay_v1-2", verified?.bindingId)
        assertEquals("e".repeat(64), verified?.bindingDigest)
        assertEquals(expiresAt, verified?.expiresAtUnixSecs)
        assertNull(loaded?.recoveryGrantFor("other", 3L, 9L))
        assertNull(loaded?.recoveryGrantFor("s-relay", 4L, 9L))
        assertNull(loaded?.recoveryGrantFor("s-relay", 3L, 10L))
    }

    @Test
    fun malformedOrLegacyGrantRetainsRelayRequirementWithoutAuthorizingRecovery() {
        val expiresAt = 2_000_000_000L
        val specPath = File(dir, "s-relay.json").path
        val intentFile = File(dir, "s-relay.intent.json")
        val malformed = listOf(
            recoveryGrantJson(expiresAt).put("subscriptionUrlHash", "A".repeat(64)),
            recoveryGrantJson(expiresAt).put("subscriptionDigest", 123),
            recoveryGrantJson(expiresAt).put("profileIdentity", "c".repeat(63)),
            recoveryGrantJson(expiresAt).put("outboundDigest", "g".repeat(64)),
            recoveryGrantJson(expiresAt).put("bindingId", "a".repeat(65)),
            recoveryGrantJson(expiresAt).put("bindingId", "не-ascii"),
            recoveryGrantJson(expiresAt).put("bindingDigest", JSONObject.NULL),
            recoveryGrantJson(expiresAt).put("expiresAtUnixSecs", 1.5),
            recoveryGrantJson(expiresAt).put("expiresAtUnixSecs", "$expiresAt"),
            recoveryGrantJson(expiresAt).put("expiresAtUnixSecs", 0),
        )

        for (grant in listOf(null, JSONObject.NULL, true) + malformed) {
            intentFile.writeText(recoveryIntentJson(expiresAt).put("recoveryGrant", grant).toString())
            val loaded = RelaySessionIntent.readForSpec(specPath)

            assertEquals(true, loaded?.relayRequired)
            assertNull(loaded?.recoveryGrant)
        }
    }

    @Test
    fun recoveryGrantMustAgreeWithThePairedIntentBindingAndDeadline() {
        val expiresAt = 2_000_000_000L
        val specPath = File(dir, "s-relay.json").path
        val intentFile = File(dir, "s-relay.intent.json")
        val mismatches = listOf(
            recoveryIntentJson(expiresAt).put("bindingId", "other"),
            recoveryIntentJson(expiresAt + 1L),
            recoveryIntentJson(expiresAt).put("attemptId", 9.5),
            recoveryIntentJson(expiresAt).put("relayRequired", false),
        )

        for (intent in mismatches) {
            intentFile.writeText(intent.put("recoveryGrant", recoveryGrantJson(expiresAt)).toString())
            val result = RelaySessionIntent.readForSpec(specPath)?.recoveryGrantFor("s-relay", 3L, 9L)

            assertNull(result)
        }
    }

    @Test
    fun removingTheOldLeaseIntentLeavesTheCurrentRecoveryGrantAvailable() {
        val specPath = File(dir, "s-relay.json").path
        val intentFile = File(dir, "s-relay.intent.json")
        val expiresAt = Long.MAX_VALUE
        val intent = recoveryIntentJson(expiresAt).put("recoveryGrant", recoveryGrantJson(expiresAt))
        intentFile.writeText(intent.toString())
        val verified = requireNotNull(RelaySessionIntent.readForSpec(specPath)?.recoveryGrantFor("s-relay", 3L, 9L))
        val desireSeq = VpnStatusStore.persistDesiredConnection(specPath)
        check(VpnStatusStore.promoteRelayRecoveryGrant(desireSeq, specPath, "s-relay", verified))

        RelaySessionIntent.invalidateForSpec(specPath)
        val saved = VpnStatusStore.readRelayRecoveryGrant(desireSeq, specPath, "s-relay")

        assertNull(RelaySessionIntent.readForSpec(specPath))
        assertEquals(verified, saved)
    }

    private fun recoveryIntentJson(expiresAt: Long) = JSONObject()
        .put("version", 1)
        .put("sessionId", "s-relay")
        .put("relayRequired", true)
        .put("bindingId", "relay_v1-2")
        .put("attemptId", 9)
        .put("generation", 3)
        .put("deadlineUnixSecs", expiresAt)

    private fun recoveryGrantJson(expiresAt: Long) = JSONObject()
        .put("subscriptionUrlHash", "a".repeat(64))
        .put("subscriptionDigest", "b".repeat(64))
        .put("profileIdentity", "c".repeat(64))
        .put("outboundDigest", "d".repeat(64))
        .put("bindingId", "relay_v1-2")
        .put("bindingDigest", "e".repeat(64))
        .put("expiresAtUnixSecs", expiresAt)

    @Test
    fun missingBlankOrGarbageFilesAreSpecMissing() {
        assertEquals("spec_missing", XraySessionSpec.rejectionCode(File(dir, "none.json").path))
        assertEquals("spec_missing", XraySessionSpec.rejectionCode(""))
        assertEquals("spec_missing", XraySessionSpec.rejectionCode(null))
        val garbage = File(dir, "g.json").apply { writeText("not json") }
        assertEquals("spec_missing", XraySessionSpec.rejectionCode(garbage.path))
        val partial = File(dir, "p.json").apply { writeText("""{"configJson":"{}"}""") }
        assertEquals("spec_missing", XraySessionSpec.rejectionCode(partial.path))
    }

    @Test
    fun serviceSideMissingSpecEntersErrorAndClearsDesire() {
        val seq = VpnStatusStore.persistDesiredConnection(File(dir, "gone.json").path)
        assertTrue(VpnStatusStore.isReconnectDesired())
        VpnStatusStore.markSpecMissing(seq)
        val current = VpnStatusStore.current()
        assertEquals(VpnStatusStore.State.ERROR, current.state)
        assertEquals("Session spec missing", current.message)
        assertEquals(false, VpnStatusStore.isReconnectDesired())
    }

    @Test
    fun detectsLoopbackRelayPatchedSpecsForStickyRestartSafety() {
        val relaySpec = XraySessionSpec(
            configJson = """{"outbounds":[{"tag":"proxy-1","protocol":"vless","settings":{"vnext":[{"address":"127.0.0.1","port":43210}]}},{"tag":"direct","protocol":"freedom"}]}""",
            preflightConfigJson = "{}",
            inboundTag = "tun-in",
            mtu = 9000,
            dnsServers = listOf("1.1.1.1"),
            tunAddressV4 = "10.8.0.2",
            tunAddressV6 = null,
            logLevel = "info",
            sessionId = "s-relay",
            activeOutbound = "proxy-1",
        )
        assertTrue(relaySpec.hasLoopbackProxyOutbound())

        val directSpec = relaySpec.copy(
            configJson = """{"outbounds":[{"tag":"proxy-1","protocol":"vless","settings":{"vnext":[{"address":"relay.example.invalid","port":443}]}},{"tag":"direct","protocol":"freedom"}]}""",
        )
        assertEquals(false, directSpec.hasLoopbackProxyOutbound())
    }

    @Test
    fun relaySessionIntentDistinguishesRelayRequiredFromDirectWithUnusedLoopback() {
        val specFile = File(dir, "direct-pool.json").apply {
            writeText(
                """{"configJson":"{\"outbounds\":[{\"tag\":\"proxy-1\",\"protocol\":\"vless\",\"settings\":{\"vnext\":[{\"address\":\"127.0.0.1\",\"port\":1080}]}}]}","preflightConfigJson":"{}","inboundTag":"tun-in","mtu":9000,"dnsServers":["1.1.1.1"],"tunAddressV4":"10.8.0.2","tunAddressV6":null,"logLevel":"info","sessionId":"direct-pool","activeOutbound":"proxy-2"}""",
            )
        }
        val directIntentFile = File(dir, "direct-pool.intent.json").apply {
            writeText("""{"version":1,"sessionId":"direct-pool","relayRequired":false}""")
        }
        val intent = RelaySessionIntent.readForSpec(specFile.path)!!
        assertEquals(false, intent.relayRequired)
        assertEquals("direct-pool", intent.sessionId)

        directIntentFile.writeText(
            """{"version":1,"sessionId":"direct-pool","relayRequired":true,"bindingId":"vk-1","attemptId":9,"generation":3}""",
        )
        val relayIntent = RelaySessionIntent.readForSpec(specFile.path)!!
        assertTrue(relayIntent.relayRequired)
        assertEquals(9L, relayIntent.attemptId)
        assertEquals(3L, relayIntent.generation)

        RelaySessionIntent.invalidateForSpec(specFile.path)
        assertNull(RelaySessionIntent.readForSpec(specFile.path))
    }
}
