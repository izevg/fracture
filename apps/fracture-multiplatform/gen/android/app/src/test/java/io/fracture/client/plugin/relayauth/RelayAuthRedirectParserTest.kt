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
        assertTrue(parsed.isBlankRedirect)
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
        val url = "https://oauth.vk.ru/blank.html#error=access_denied"
        val parsed = RelayAuthRedirectParser.parse(url)!!
        assertNull(parsed.accessToken)
        assertEquals("access_denied", parsed.error)
        assertTrue(parsed.isBlankRedirect)
    }
}
