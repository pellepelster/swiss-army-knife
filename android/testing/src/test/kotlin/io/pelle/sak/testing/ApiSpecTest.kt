package io.pelle.sak.testing

import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class ApiSpecTest {
    @Test
    fun `knows the paths of the api with their parameters and methods`() {
        assertTrue(ApiSpec.has("GET", "/v1/grocery/lists/3/items"))
        assertTrue(ApiSpec.has("PUT", "/api/v1/todo/items/7/done"))
        assertTrue(ApiSpec.has("GET", "/.well-known/sak.json"))
        assertFalse(ApiSpec.has("DELETE", "/v1/info"))
        assertFalse(ApiSpec.has("GET", "/v1/grocery/lists/3/items/4"))
        assertFalse(ApiSpec.has("GET", "/v1/nothing"))
    }

    @Test
    fun `fails a request the api does not have with an error the models do not catch`() {
        assertThrows(AssertionError::class.java) { ApiSpec.check("GET", "/v1/nothing") }
    }
}
