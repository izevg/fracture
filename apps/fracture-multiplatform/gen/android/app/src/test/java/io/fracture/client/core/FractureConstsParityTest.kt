package io.fracture.client.core

import java.lang.reflect.Modifier
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/** Asserts [FractureConsts] equals the Rust-generated `consts.json` (name and value). */
class FractureConstsParityTest {
    private val expected: JSONObject =
        JSONObject(
            requireNotNull(javaClass.classLoader?.getResourceAsStream("consts.json")) {
                "consts.json test resource missing"
            }.bufferedReader().use { it.readText() },
        )

    private val declared =
        FractureConsts::class.java.declaredFields.filter {
            Modifier.isStatic(it.modifiers) && Modifier.isFinal(it.modifiers) &&
                it.name != "INSTANCE" && it.name == it.name.uppercase()
        }

    @Test
    fun everyGeneratedConstHasMatchingKotlinValue() {
        val keys = expected.keys().asSequence().toList()
        assertTrue("consts.json is empty", keys.isNotEmpty())
        for (name in keys) {
            val field = declared.firstOrNull { it.name == name }
            assertTrue("FractureConsts.$name missing", field != null)
            field!!.isAccessible = true
            assertEquals("FractureConsts.$name", expected.get(name), field.get(null))
        }
    }

    @Test
    fun kotlinDeclaresNoConstOutsideGeneratedTable() {
        val keys = expected.keys().asSequence().toSet()
        assertEquals(keys, declared.map { it.name }.toSet())
    }
}
