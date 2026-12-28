import Foundation

// Just enough protobuf to speak Meshtastic's mesh.proto (field numbers from meshtastic/protobufs).
// A port of the Android app's Proto.kt.

struct Pb {
    private(set) var build: [UInt8] = []

    private mutating func varint(_ v: UInt64) {
        var x = v
        while x >= 0x80 { build.append(UInt8(x & 0x7F) | 0x80); x >>= 7 }
        build.append(UInt8(x))
    }

    func uint(_ field: Int, _ v: Int64) -> Pb { v == 0 ? self : set(field, v) }
    /// Like `uint` but also writes 0, to override an earlier value. Negative int32 works too (10-byte varint).
    func set(_ field: Int, _ v: Int64) -> Pb { var p = self; p.varint(UInt64(field << 3)); p.varint(UInt64(bitPattern: v)); return p }
    func fixed32(_ field: Int, _ v: Int64) -> Pb {
        var p = self
        p.varint(UInt64(field << 3 | 5))
        for i in 0..<4 { p.build.append(UInt8(truncatingIfNeeded: v >> (8 * i))) }
        return p
    }
    func bytes(_ field: Int, _ v: [UInt8]) -> Pb {
        var p = self
        p.varint(UInt64(field << 3 | 2)); p.varint(UInt64(v.count)); p.build += v
        return p
    }
    func str(_ field: Int, _ v: String) -> Pb { bytes(field, Array(v.utf8)) }
    func msg(_ field: Int, _ m: Pb) -> Pb { bytes(field, m.build) }
}

/// Parsed message: field number -> values (Int64 for varint/fixed, bytes for length-delimited). Nil when malformed.
struct Msg {
    enum Value { case int(Int64), bytes([UInt8]) }
    private(set) var fields: [Int: [Value]] = [:]

    init?(_ b: [UInt8]) {
        var i = 0
        func varint() -> UInt64? {
            var r: UInt64 = 0, s: UInt64 = 0
            while i < b.count {
                let x = b[i]; i += 1
                if s < 64 { r |= UInt64(x & 0x7F) << s }
                if x & 0x80 == 0 { return r }
                s += 7
            }
            return nil
        }
        func fixed(_ n: Int) -> UInt64? {
            guard i + n <= b.count else { return nil }
            var r: UInt64 = 0
            for k in 0..<n { r |= UInt64(b[i + k]) << (8 * k) }
            i += n
            return r
        }
        while i < b.count {
            guard let tag = varint(), tag >> 3 < 1 << 29 else { return nil }
            let v: Value
            switch tag & 7 {
            case 0: guard let x = varint() else { return nil }; v = .int(Int64(bitPattern: x))
            case 1: guard let x = fixed(8) else { return nil }; v = .int(Int64(bitPattern: x))
            case 2:
                guard let n = varint(), n <= UInt64(b.count - i) else { return nil }
                v = .bytes(Array(b[i..<i + Int(n)])); i += Int(n)
            case 5: guard let x = fixed(4) else { return nil }; v = .int(Int64(x))
            default: return nil
            }
            fields[Int(tag >> 3), default: []].append(v)
        }
    }

    func has(_ f: Int) -> Bool { fields[f] != nil }
    func long(_ f: Int) -> Int64 { if case .int(let x) = fields[f]?.last { return x }; return 0 }
    func bytes(_ f: Int) -> [UInt8]? { if case .bytes(let x) = fields[f]?.last { return x }; return nil }
    func str(_ f: Int) -> String { bytes(f).map { String(decoding: $0, as: UTF8.self) } ?? "" }
    func msg(_ f: Int) -> Msg? { bytes(f).flatMap(Msg.init) }
    /// Every value of a repeated length-delimited field.
    func all(_ f: Int) -> [[UInt8]] { (fields[f] ?? []).compactMap { if case .bytes(let x) = $0 { return x }; return nil } }
    /// A float field (fixed32 bits).
    func float(_ f: Int) -> Float? { has(f) ? Float(bitPattern: UInt32(truncatingIfNeeded: long(f))) : nil }
}

/// Position.latitude_i/longitude_i: sfixed32 in 1e-7 degrees. Nodes without a fix send none, or 0,0.
func latLon(_ p: Msg) -> (Double, Double)? {
    let lat = Double(Int32(truncatingIfNeeded: p.long(1))) * 1e-7
    let lon = Double(Int32(truncatingIfNeeded: p.long(2))) * 1e-7
    return lat == 0 && lon == 0 ? nil : (lat, lon)
}

func base64url(_ b: [UInt8]) -> String {
    Data(b).base64EncodedString().replacingOccurrences(of: "+", with: "-").replacingOccurrences(of: "/", with: "_")
        .replacingOccurrences(of: "=", with: "")
}

/// The ChannelSet in a meshtastic.org/e/#... invite link, base64url-encoded. Older official apps put `?add=true` after it.
private func channelSet(_ link: String) -> Msg? {
    let trimmed = link.trimmingCharacters(in: .whitespacesAndNewlines)
    guard let hash = trimmed.firstIndex(of: "#") else { return nil }
    var s = trimmed[trimmed.index(after: hash)...].prefix { $0 != "?" }.replacingOccurrences(of: "-", with: "+").replacingOccurrences(of: "_", with: "/")
    s += String(repeating: "=", count: (4 - s.count % 4) % 4)
    return Data(base64Encoded: s).flatMap { Msg(Array($0)) }
}

/// Channel settings inside an invite link.
func inviteRooms(_ link: String) -> [[UInt8]] { channelSet(link).map(rooms) ?? [] }

private func rooms(_ set: Msg) -> [[UInt8]] { set.all(1).filter { Msg($0) != nil } }

/// The LoRaConfig in an invite link and the name of the group's primary room, the first one in it. Nil when it has no
/// radio settings, or only adds rooms (`add=true`): the official apps leave the radio alone then.
func inviteRadio(_ link: String) -> (lora: [UInt8], primary: String)? {
    guard !link.contains("add=true"), let set = channelSet(link), let bytes = set.bytes(2), let lora = Msg(bytes), !lora.fields.isEmpty,
          let first = rooms(set).first.flatMap(Msg.init) else { return nil }
    // Mesh+ up to 0.8.18 shares any room alone and without the slot. A room made in it has no module_settings (7), unlike the
    // official apps' and the firmware's: it's a side room, and the primary one is most likely public, without a name.
    // ponytail: a side room from another app, shared from Mesh+ that old, still passes for the primary one.
    let side = rooms(set).count == 1 && !first.has(7) && lora.long(11) == 0 && lora.long(14) == 0
    return (bytes, side ? "" : first.str(3))
}
