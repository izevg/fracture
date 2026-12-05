package io.fracture.client.plugin.relayauth

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class RelayAuthRedirectParserTest {

    @Test
    fun parsesFragmentTokenFromBlankHtml() {
        val url =
            "https://oauth.vk.ru/blank.html#access_token=vk1.a.test_tok&expires_in=86400&user_id=777"
        val parsed = RelayAuthRedirectParser.parse(url)!!
        assertEquals("vk1.a.test_tok", parsed.accessToken)
        assertEquals("777", parsed.userId)
        assertEquals(86400L, parsed.expiresIn)
        assertNull(parsed.error)
        assertEquals(RelayAuthRedirectAction.COMPLETE, parsed.action)
    }

    @Test
    fun fragmentOverridesQueryParameter() {
        val url = "https://oauth.vk.com/blank.html?access_token=old#access_token=new&user_id=42"
        val parsed = RelayAuthRedirectParser.parse(url)!!
        assertEquals("new", parsed.accessToken)
        assertEquals("42", parsed.userId)
    }

    @Test
    fun rejectsNonVkHost() {
        assertFalse(RelayAuthRedirectParser.isVkHost("evil.example"))
        assertFalse(RelayAuthRedirectParser.isVkHost("fakevk.ru"))
        assertNull(RelayAuthRedirectParser.parse("https://evil.example/blank.html#access_token=abc"))
    }

    @Test
    fun capturesErrorOnBlankRedirect() {
        val errors = mapOf("error" to "access_denied", "error_code" to "5")
        for ((key, value) in errors) {
            val parsed = RelayAuthRedirectParser.parse("https://oauth.vk.ru/blank.html#$key=$value")!!
            assertNull(parsed.accessToken)
            assertEquals(value, parsed.error)
            assertEquals(RelayAuthRedirectAction.REJECT, parsed.action)
        }
    }

    @Test
    fun silentResponsesRequestRetryWithoutCompletingTheLogin() {
        val urls = listOf(
            "https://oauth.vk.ru/blank.html#silent_token=fixture",
            "https://id.vk.ru/blank.html?payload=%7B%22type%22%3A%22silent_token%22%7D",
            "https://oauth.vk.ru/blank.html?type=silent_token&expires_in=3600",
        )

        for (url in urls) {
            val parsed = RelayAuthRedirectParser.parse(url)!!
            assertNull(parsed.accessToken)
            assertEquals(RelayAuthRedirectAction.RETRY, parsed.action)
        }
    }

    @Test
    fun ignoresIntermediatePagesWithOAuthLikeParameters() {
        assertNull(RelayAuthRedirectParser.parse("https://id.vk.ru/blank.html?error=123"))
        assertNull(RelayAuthRedirectParser.parse("https://id.vk.ru/auth#access_token=fixture"))
        assertNull(RelayAuthRedirectParser.parse("https://oauth.vk.ru/blank.html?next=fixture"))
        assertNull(RelayAuthRedirectParser.parse("http://oauth.vk.ru/blank.html#access_token=fixture"))
        assertNull(RelayAuthRedirectParser.parse(
            "https://oauth.vk.ru:443@evil.example/blank.html#access_token=fixture",
        ))
    }

    @Test
    fun stripsWebViewMarkersFromTheMobileUserAgent() {
        val webViewUa = "Mozilla/5.0 (Linux; Android 15; Pixel 8; wv) AppleWebKit/537.36 " +
            "(KHTML, like Gecko) Version/4.0 Chrome/131.0.0.0 Mobile Safari/537.36"
        val chromeUa = "Mozilla/5.0 (Linux; Android 15; Pixel 8) AppleWebKit/537.36 " +
            "(KHTML, like Gecko) Chrome/131.0.0.0 Mobile Safari/537.36"

        assertEquals(chromeUa, chromeLikeUserAgent(webViewUa))
        assertEquals(chromeUa, chromeLikeUserAgent(chromeUa))
    }

    @Test
    fun startsInTokenPhaseOnlyWithAnExistingSession() {
        assertEquals(RelayAuthPhase.LOGIN, RelayAuthFlow(hasSession = false).phase)
        assertEquals(RelayAuthPhase.TOKEN, RelayAuthFlow(hasSession = true).phase)
    }

    @Test
    fun transitionsOnlyAfterSessionCookieAndPostLoginNavigation() {
        val flow = RelayAuthFlow(hasSession = false)

        assertFalse(flow.onPageVisited("https://id.vk.ru/auth", hasSession = true))
        assertFalse(flow.onPageVisited("https://m.vk.ru/login", hasSession = true))
        assertFalse(flow.onPageVisited("https://m.vk.ru/", hasSession = false))
        assertFalse(flow.onPageVisited("https://m.vk.ru.example/feed", hasSession = true))
        assertEquals(RelayAuthPhase.LOGIN, flow.phase)
        assertTrue(flow.onPageVisited("https://m.vk.ru/feed?section=all", hasSession = true))
        assertEquals(RelayAuthPhase.TOKEN, flow.phase)
        assertFalse(flow.onPageVisited("https://m.vk.ru/", hasSession = true))
        assertTrue(RelayAuthFlow(hasSession = false).onPageVisited("https://vk.ru/", hasSession = true))
    }

    @Test
    fun retriesTokenAuthorizationAtMostTwice() {
        val flow = RelayAuthFlow(hasSession = true)

        assertFalse(RelayAuthFlow(hasSession = false).retryToken())
        assertTrue(flow.retryToken())
        assertTrue(flow.retryToken())
        assertFalse(flow.retryToken())
    }
}
