package com.backmeupplz.meshtasticplus

import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import androidx.core.net.toUri
import android.os.Build
import android.widget.Toast

/**
 * *Send feedback*: the email app with an email to [SUPPORT] filled in. The details say only which app, system, device
 * model and language it came from, never a node, room, key, place or message. The iPhone app writes the same email.
 */
data class FeedbackMail(val subject: String, val body: String, val url: String, val text: String)

fun feedbackMail(platform: String, version: String, build: String, os: String, device: String, language: String): FeedbackMail {
    val subject = "Mesh+ feedback ($platform $version)"
    val details = listOf("App" to "Mesh+ $platform $version ($build)", "System" to os, "Device" to device, "Language" to language)
        .filter { it.second.isNotBlank() }
        .joinToString("") { "${it.first}: ${it.second}\n" }
    val body = "\n\n--\n$details"
    val url = "mailto:$SUPPORT?subject=${mailEncode(subject)}&body=${mailEncode(body.replace("\n", "\r\n"))}"
    return FeedbackMail(subject, body, url, "To: $SUPPORT\nSubject: $subject\n\n$details")
}

/** Percent-encodes all but RFC 3986's unreserved characters, which `mailto:` needs (`+` stays `%2B`, not a space). */
fun mailEncode(s: String): String = s.toByteArray().joinToString("") { b ->
    val c = b.toInt() and 0xFF
    if (c < 128 && (c.toChar().isLetterOrDigit() || c.toChar() in "-._~")) c.toChar().toString() else "%%%02X".format(c)
}

/** Opens the email; with no email app, copies the address and details and says so. */
fun sendFeedback(ctx: Context) {
    val info = ctx.packageManager.getPackageInfo(ctx.packageName, 0)
    val mail = feedbackMail(
        "Android", info.versionName.orEmpty(), info.longVersionCode.toString(),
        "Android ${Build.VERSION.RELEASE} (API ${Build.VERSION.SDK_INT})", "${Build.MANUFACTURER} ${Build.MODEL}",
        ctx.resources.configuration.locales[0].toLanguageTag(),
    )
    try {
        ctx.startActivity(Intent(Intent.ACTION_SENDTO, mail.url.toUri()))
    } catch (_: ActivityNotFoundException) {
        ctx.getSystemService(ClipboardManager::class.java).setPrimaryClip(ClipData.newPlainText("Mesh+ feedback", mail.text))
        Toast.makeText(ctx, ctx.getString(R.string.feedback_copied, SUPPORT), Toast.LENGTH_LONG).show()
    }
}
