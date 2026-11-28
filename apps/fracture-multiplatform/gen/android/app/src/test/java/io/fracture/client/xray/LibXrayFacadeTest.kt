package io.fracture.client.xray

import java.util.Base64
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Test

class LibXrayFacadeTest {
    private fun b64(json: String) = Base64.getEncoder().encodeToString(json.toByteArray())

    @Test
    fun missingSuccessFlagIsFailure() {
        assertNotNull(LibXrayFacade.decodeError(b64("{}")))
        assertNull(LibXrayFacade.decodeData(b64("""{"data":"x"}""")))
    }

    @Test
    fun explicitSuccessIsAccepted() {
        assertNull(LibXrayFacade.decodeError(b64("""{"success":true}""")))
        assertEquals("x", LibXrayFacade.decodeData(b64("""{"success":true,"data":"x"}""")))
    }

    @Test
    fun failureCarriesErrorText() {
        assertEquals("boom", LibXrayFacade.decodeError(b64("""{"success":false,"error":"boom"}""")))
        assertNotNull(LibXrayFacade.decodeError(null))
    }
}
