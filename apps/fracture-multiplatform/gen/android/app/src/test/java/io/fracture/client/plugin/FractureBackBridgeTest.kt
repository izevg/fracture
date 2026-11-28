package io.fracture.client.plugin

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class FractureBackBridgeTest {
  @Test
  fun consumeResult_handlesJsonQuotedHandled() {
    assertTrue(FractureBackBridge.consumeResult("\"handled\""))
  }

  @Test
  fun consumeResult_handlesBareHandled() {
    assertTrue(FractureBackBridge.consumeResult("handled"))
  }

  @Test
  fun consumeResult_unhandledAndNullAreFalse() {
    assertFalse(FractureBackBridge.consumeResult("\"unhandled\""))
    assertFalse(FractureBackBridge.consumeResult("null"))
    assertFalse(FractureBackBridge.consumeResult(null))
    assertFalse(FractureBackBridge.consumeResult(""))
  }

  @Test
  fun fallback_historyThenBackground() {
    assertEquals(BackFallback.WEBVIEW_HISTORY, FractureBackBridge.fallback(canGoBack = true))
    assertEquals(BackFallback.BACKGROUND_APP, FractureBackBridge.fallback(canGoBack = false))
  }
}
