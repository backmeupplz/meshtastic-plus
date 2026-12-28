package com.backmeupplz.meshtasticplus

import kotlin.math.abs
import kotlin.math.floor
import kotlin.math.roundToLong

// Which frequency, bandwidth and spreading factor a node's LoRa settings put it on, worked out as the firmware does
// (RadioInterface.cpp), and whether an invite's radio settings would let two nodes hear each other. A port of the
// desktop app's radio.rs.

class Preset(val name: String, val khz: Double, val sf: Long)

/**
 * Config.LoRaConfig.ModemPreset → the firmware's name for it (it names the unnamed primary room, so it picks its frequency
 * and its MQTT topic; none for the retired VERY_LONG_SLOW), bandwidth in kHz and spreading factor.
 */
val PRESETS = listOf(
    Preset("LongFast", 250.0, 11), Preset("LongSlow", 125.0, 12), Preset("", 0.0, 0), Preset("MediumSlow", 250.0, 10),
    Preset("MediumFast", 250.0, 9), Preset("ShortSlow", 250.0, 8), Preset("ShortFast", 250.0, 7), Preset("LongMod", 125.0, 11),
    Preset("ShortTurbo", 500.0, 7), Preset("LongTurbo", 500.0, 11), Preset("LiteFast", 125.0, 9), Preset("LiteSlow", 125.0, 10),
    Preset("NarrowFast", 62.5, 7), Preset("NarrowSlow", 62.5, 8), Preset("TinyFast", 15.6, 7), Preset("TinySlow", 15.6, 8),
    Preset("MediumTurbo", 500.0, 9),
)
private const val LORA_24 = 13L

/**
 * A region's band in MHz, the gap between its slots, the padding on both sides of each, and the slot it uses whatever the
 * primary room is called (0 = the name picks it).
 */
private class Band(val start: Double, val end: Double, val gap: Double = 0.0, val padding: Double = 0.0, val usual: Long = 0)

private val BANDS = mapOf(
    1L to Band(902.0, 928.0), 2L to Band(433.0, 434.0), 3L to Band(869.4, 869.65), 4L to Band(470.0, 510.0), 5L to Band(920.5, 923.5),
    6L to Band(915.0, 928.0), 7L to Band(920.0, 923.0), 8L to Band(920.0, 925.0), 9L to Band(868.7, 869.2), 10L to Band(865.0, 867.0),
    11L to Band(864.0, 868.0), 12L to Band(920.0, 925.0), LORA_24 to Band(2400.0, 2483.5), 14L to Band(433.0, 434.7), 15L to Band(868.0, 868.6),
    16L to Band(433.0, 435.0), 17L to Band(919.0, 924.0), 18L to Band(917.0, 925.0), 19L to Band(433.0, 434.7), 20L to Band(868.0, 869.4),
    21L to Band(915.0, 918.0), 22L to Band(433.05, 434.79), 23L to Band(433.075, 434.775), 24L to Band(863.0, 868.0), 25L to Band(865.0, 868.0),
    26L to Band(902.0, 907.5),
    27L to Band(144.0, 146.0, padding = 0.0022, usual = 26), 28L to Band(144.0, 148.0, padding = 0.0022, usual = 51),
    29L to Band(865.6, 867.6, gap = 0.4, padding = 0.0375), 32L to Band(869.4, 869.65, padding = 0.0104, usual = 1),
    33L to Band(144.0, 148.0, padding = 0.0022, usual = 33), 34L to Band(430.0, 440.0, padding = 0.01875, usual = 37),
    35L to Band(420.0, 450.0, padding = 0.01875, usual = 137), 36L to Band(430.0, 450.0, padding = 0.01875, usual = 37),
    37L to Band(220.0, 225.0, padding = 0.01875, usual = 37),
)

/** LoRaConfig.bandwidth in kHz: the ones radios have, below 1 GHz and on 2.4 GHz. */
private val BANDWIDTHS = mapOf(0L to 250.0, 8L to 7.8, 10L to 10.4, 16L to 15.6, 21L to 20.8, 31L to 31.25, 42L to 41.7, 62L to 62.5,
    125L to 125.0, 250L to 250.0, 500L to 500.0)
private val WIDE_BANDWIDTHS = mapOf(200L to 203.125, 400L to 406.25, 800L to 812.5, 1600L to 1625.0)

/** Whether the region has this preset. Firmware 2.8 replaces any other, and may even change the region for it. */
private fun fits(region: Long, preset: Long): Boolean {
    val ofRegion = when (region) { 29L -> 1; 32L, in 34L..37L -> 2; 27L, 28L, 33L -> 3; else -> 0 }
    val ofPreset = when (preset) { 10L, 11L -> 1; 12L, 13L -> 2; 14L, 15L -> 3; else -> 0 }
    return ofRegion == ofPreset
}

/** [firmware] (a version, "" when not known) is [version] or later. */
private fun since(version: String, firmware: String) = firmware.isEmpty() || !isNewer(version, firmware)

/** What a radio in this region can tune to, in MHz: the firmware takes any number, and the radio fails on a wrong one. */
fun tunable(region: Long) = if (region == LORA_24) 2400f..2500f else 137f..1020f

/** What a node's radio is tuned to: [preset] null = custom settings, [slot] 0 = on an exact frequency, which can be outside the region's band. */
class Radio(val preset: Long?, val khz: Double, val sf: Long, val slot: Long, val mhz: Double, val inBand: Boolean) {
    /** The first firmware that can run these settings, "" for any. */
    internal val needs get() = when {
        (preset ?: 0) >= 10 || khz < 62 && khz != 31.25 -> "2.8.0"
        sf < 7 -> "2.7.23"
        preset == 9L -> "2.7.17"
        else -> ""
    }

    /** Coding rate doesn't matter (each message says its own), nor does the frequency offset (it corrects a node's crystal). */
    fun hears(other: Radio) = khz == other.khz && sf == other.sf && abs(mhz - other.mhz) < 0.005
}

/**
 * [lora] is a LoRaConfig, [primary] the primary room's name. [firmware] is this node's, for an invite too, which doesn't say
 * the sender's: before 2.8 some bands had fewer slots. Null for settings no radio has, or a region that isn't set.
 */
fun radio(lora: Msg, primary: String, firmware: String): Radio? {
    val old = !since("2.8.0", firmware)
    val region = lora.long(7)
    val band = BANDS[region] ?: return null
    val number = if (lora.long(1) == 1L) lora.long(2) else null
    val preset = when (number) {
        null -> Preset("Custom", (if (region == LORA_24) WIDE_BANDWIDTHS else BANDWIDTHS)[lora.long(3)] ?: return null, lora.long(4).takeIf { it in 5L..12L } ?: 11)
        !in PRESETS.indices.first.toLong()..PRESETS.indices.last -> return null
        else -> PRESETS[number.toInt()].takeIf { it.name.isNotEmpty() && fits(region, number) } ?: return null
    }
    val khz = if (number != null && region == LORA_24) preset.khz * 3.25 else preset.khz
    if (khz / 1000 > band.end - band.start + 1e-6) return null
    val exact = Float.fromBits(lora.long(14).toInt())
    if (exact != 0f) {
        if (exact !in tunable(region)) return null // an invite can carry anything
        return Radio(number, khz, preset.sf, 0, exact.toDouble(), exact.toDouble() in band.start..band.end)
    }
    val width = band.gap + band.padding * 2 + khz / 1000
    val count = (band.end - band.start + band.gap) / width
    val slots = (if (old) floor(count + 1e-4).toLong() else count.roundToLong()).coerceAtLeast(1)
    val set = lora.long(11).let { if (old && it > 0) (it - 1) % slots + 1 else it } // 2.8 ignores one past the last
    val slot = set.takeIf { it in 1..slots } ?: band.usual.takeIf { it in 1..slots }
        ?: (primary.ifEmpty { preset.name }.toByteArray().fold(5381u) { h, b -> h * 33u + b.toUByte() }.toLong() % slots + 1)
    return Radio(number, khz, preset.sf, slot, band.start + khz / 2000 + band.padding + (slot - 1) * width, true)
}

/** Why the node won't hear the group it was invited to. */
sealed interface Mismatch {
    /** The group is in another region ([code]). Only the user can tell which region is legal where they are. */
    class Region(val code: Long) : Mismatch
    /** The group's settings need a later firmware than this node's. */
    class Firmware(val theirs: Radio) : Mismatch
    /** [change]: the LoRaConfig fields that put this node on the group's frequency and preset. */
    class Settings(val mine: Radio, val theirs: Radio, val change: Pb) : Mismatch
}

/**
 * Compares an invite's LoRaConfig and primary room name ([inviteRadio]) with this node's. Null when they'd hear each other,
 * or it can't tell.
 */
fun mismatch(invite: Pair<ByteArray, String>, lora: ByteArray, primary: String, firmware: String): Mismatch? {
    val own = Msg(lora)
    val mine = radio(own, primary, firmware) ?: return null
    var group = Msg(invite.first)
    if (group.long(7) == 0L) group = Msg(invite.first + Pb().uint(7, own.long(7)).build()) // sent without a region
    val theirs = radio(group, invite.second, firmware)
    val old = theirs != null && !since(theirs.needs, firmware)
    if (!old && theirs?.hears(mine) == true) return null
    if (group.long(7) != own.long(7)) return Mismatch.Region(group.long(7))
    if (theirs == null) return null
    if (old) return Mismatch.Firmware(theirs)
    val preset = theirs.preset
    val change = if (preset != null) Pb().set(1, 1).set(2, preset)
        else Pb().set(1, 0).set(3, group.long(3).takeIf { it != 0L } ?: 250).set(4, theirs.sf).set(5, group.long(5).takeIf { it in 5L..8L } ?: 5)
    change.set(11, 0).fixed32(14, if (theirs.slot == 0L) group.long(14) else 0)
    // This node keeps its own primary room, whose name may pick another slot than the group's: then the slot is set.
    if (radio(Msg(lora + change.build()), primary, firmware)?.hears(theirs) == false) change.set(11, theirs.slot)
    return Mismatch.Settings(mine, theirs, change)
}

/** [lora] with the slot this node is on written out, for an invite to a room whose name wouldn't lead there. */
fun withSlot(lora: ByteArray, primary: String, firmware: String) = lora + Pb().uint(11, radio(Msg(lora), primary, firmware)?.slot ?: 0).build()
