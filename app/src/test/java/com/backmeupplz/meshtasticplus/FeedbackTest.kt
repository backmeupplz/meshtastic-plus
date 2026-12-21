package com.backmeupplz.meshtasticplus

import org.junit.Assert.assertEquals
import org.junit.Test

class FeedbackTest {
    @Test fun sameEmailAsTheIphoneApp() {
        val m = feedbackMail("Android", "0.8.16", "34", "Android 14 (API 34)", "Google Pixel 8", "en-US")
        assertEquals("Mesh+ feedback (Android 0.8.16)", m.subject)
        assertEquals("\n\n--\nApp: Mesh+ Android 0.8.16 (34)\nSystem: Android 14 (API 34)\nDevice: Google Pixel 8\nLanguage: en-US\n", m.body)
        assertEquals(
            "mailto:support@borodutch.com?subject=Mesh%2B%20feedback%20%28Android%200.8.16%29" +
                "&body=%0D%0A%0D%0A--%0D%0AApp%3A%20Mesh%2B%20Android%200.8.16%20%2834%29%0D%0ASystem%3A%20Android%2014%20%28API%2034%29" +
                "%0D%0ADevice%3A%20Google%20Pixel%208%0D%0ALanguage%3A%20en-US%0D%0A",
            m.url,
        )
        assertEquals("To: support@borodutch.com\nSubject: Mesh+ feedback (Android 0.8.16)\n\nApp: Mesh+ Android 0.8.16 (34)\nSystem: Android 14 (API 34)\nDevice: Google Pixel 8\nLanguage: en-US\n", m.text)
    }

    @Test fun encodesEverythingButUnreserved() {
        assertEquals("a-Z_0.~%2B%20%26%3D%3F%23%C3%A9", mailEncode("a-Z_0.~+ &=?#é"))
    }
}
