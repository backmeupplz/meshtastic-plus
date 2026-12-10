import Foundation
import Network

/// Where the phone connects for a node in MQTT client proxy mode (the node has no internet of its own).
/// `clientId` gets a random suffix per connection, so two phones don't kick each other off.
struct MqttTarget: Equatable {
    let host: String, port: UInt16, tls: Bool, user: String, pass: String, clientId: String, topics: [String]
}

/// MQTT 3.1.1 packets, QoS 0 only: all the proxy needs.
enum MqttWire {
    static func str(_ s: String) -> [UInt8] { let b = Array(s.utf8); return [UInt8(b.count >> 8 & 0xFF), UInt8(b.count & 0xFF)] + b }

    static func packet(_ type: UInt8, _ body: [UInt8]) -> [UInt8] {
        var out = [type], n = body.count
        repeat { var d = UInt8(n % 128); n /= 128; if n > 0 { d |= 0x80 }; out.append(d) } while n > 0 // remaining length
        return out + body
    }

    static func connect(_ clientId: String, _ user: String, _ pass: String, keepAlive: Int) -> [UInt8] {
        let named = !user.isEmpty || !pass.isEmpty // a password needs a username in MQTT 3.1.1, even an empty one
        let flags: UInt8 = 0x02 | (named ? 0x80 : 0) | (pass.isEmpty ? 0 : 0x40) // clean session
        var body = str("MQTT") + [4, flags, UInt8(keepAlive >> 8 & 0xFF), UInt8(keepAlive & 0xFF)] + str(clientId)
        if named { body += str(user) }
        if !pass.isEmpty { body += str(pass) }
        return packet(0x10, body)
    }

    static func subscribe(_ id: Int, _ topics: [String]) -> [UInt8] {
        packet(0x82, [UInt8(id >> 8 & 0xFF), UInt8(id & 0xFF)] + topics.flatMap { str($0) + [0] })
    }

    static func publish(_ topic: String, _ payload: [UInt8], retain: Bool) -> [UInt8] { packet(0x30 | (retain ? 1 : 0), str(topic) + payload) }

    /// An incoming PUBLISH: topic, payload, retain.
    static func parsePublish(_ flags: UInt8, _ body: [UInt8]) -> (String, [UInt8], Bool)? {
        guard body.count >= 2 else { return nil }
        let len = Int(body[0]) << 8 | Int(body[1])
        let start = 2 + len + ((flags >> 1) & 3 > 0 ? 2 : 0) // QoS 1/2 carry a packet id
        guard body.count >= start else { return nil }
        return (String(decoding: body[2..<2 + len], as: UTF8.self), Array(body[start...]), flags & 1 == 1)
    }

    /// Queues a server message for the node; past `max` waiting, the oldest goes.
    static func push<T>(_ queue: inout [T], _ m: T, max: Int = 200) {
        // ponytail: over 10/s for a long while, the oldest go (an O(n) removeFirst on 200); filter the node's own echoes if that bites
        if queue.count >= max { queue.removeFirst() }
        queue.append(m)
    }
}

/// The phone's half of MQTT client proxy: connects to the node's MQTT server on the node's behalf, publishes what the
/// node hands over (FromRadio.mqttClientProxyMessage) and passes what the server sends back to the node.
final class Mqtt: ObservableObject {
    static let shared = Mqtt()
    @Published var state = "" // for Node settings; empty when the phone isn't connecting for the node

    private var target: MqttTarget?
    private var conn: NWConnection?
    private var session = 0 // bumps on every change, so an old connection's callbacks know to quit
    private var buffer: [UInt8] = []
    private var ping: Timer?
    private var up = false
    private var backoff = 5.0
    private var heard = Date() // last packet from the server
    private var down: [(String, [UInt8], Bool)] = [] // server messages waiting for the node
    private var draining = false

    /// Starts, restarts or stops the connection so it matches `t` (nil = none).
    func sync(_ t: MqttTarget?) {
        guard t != target else { return }
        target = t
        session += 1
        stop()
        down = []
        state = ""
        backoff = 5
        if let t { start(t, session) }
    }

    func publish(_ topic: String, _ payload: [UInt8], retain: Bool) {
        guard up, let conn else { return } // offline: the node keeps its own queue and the mesh doesn't wait for us
        conn.send(content: Data(MqttWire.publish(topic, payload, retain: retain)), completion: .contentProcessed { _ in })
    }

    /// To the node at up to 10/s, so a busy topic can't swamp the Bluetooth queue; the rest wait.
    private func drain() {
        guard !down.isEmpty else { draining = false; return }
        draining = true
        let (topic, payload, retain) = down.removeFirst()
        Mesh.shared.mqttDown(topic, payload, retained: retain)
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.1) { [weak self] in self?.drain() }
    }

    private func stop() {
        conn?.cancel(); conn = nil
        ping?.invalidate(); ping = nil
        buffer = []; up = false
    }

    private func start(_ t: MqttTarget, _ s: Int) {
        state = String(localized: "Connecting to \(t.host)…")
        let c = NWConnection(host: .init(t.host), port: .init(rawValue: t.port) ?? 1883, using: t.tls ? .tls : .tcp)
        conn = c
        // Only the current connection counts: a cancelled one still calls back (its read ends as closed) and mustn't retry again.
        c.stateUpdateHandler = { [weak self] st in
            guard let self, s == self.session, c === conn else { return }
            switch st {
            case .ready:
                let id = t.clientId + String(format: "_%04x", Int.random(in: 0...0xFFFF))
                c.send(content: Data(MqttWire.connect(id, t.user, t.pass, keepAlive: 60)), completion: .contentProcessed { _ in })
                heard = Date()
                ping = Timer.scheduledTimer(withTimeInterval: 15, repeats: true) { [weak self] _ in
                    guard let self, s == self.session, c === conn else { return }
                    // The login, or a ping's answer, overdue: after sleep or a network change the connection can look open for minutes.
                    if Date().timeIntervalSince(heard) >= 75 { return retry(t, s, String(localized: "the server stopped answering")) }
                    c.send(content: Data([0xC0, 0]), completion: .contentProcessed { _ in }) // PINGREQ
                }
                receive(c, t, s)
            case .failed(let e), .waiting(let e): retry(t, s, e.localizedDescription)
            default: break
            }
        }
        c.start(queue: .main)
    }

    private func retry(_ t: MqttTarget, _ s: Int, _ reason: String) {
        guard s == session else { return }
        stop()
        state = String(localized: "Can't reach \(t.host) (\(reason)). Trying again…")
        DispatchQueue.main.asyncAfter(deadline: .now() + backoff) { [weak self] in
            if let self, s == self.session { start(t, s) }
        }
        backoff = min(backoff * 2, 60)
    }

    private func receive(_ c: NWConnection, _ t: MqttTarget, _ s: Int) {
        c.receive(minimumIncompleteLength: 1, maximumLength: 65536) { [weak self] data, _, done, error in
            guard let self, s == self.session, c === conn else { return }
            if let data { heard = Date(); buffer += data; parse(c, t) }
            if s != session || c !== conn { return } // parse retried
            if done || error != nil { retry(t, s, error?.localizedDescription ?? String(localized: "the server closed the connection")) }
            else { receive(c, t, s) }
        }
    }

    private func parse(_ c: NWConnection, _ t: MqttTarget) {
        while buffer.count >= 2 {
            var len = 0, mul = 1, i = 1
            while true {
                guard i < buffer.count, i <= 4 else { return } // length not all here yet
                len += Int(buffer[i] & 127) * mul; mul *= 128
                i += 1
                if buffer[i - 1] & 128 == 0 { break }
            }
            if len > 1 << 20 { return retry(t, session, String(localized: "packet too big")) } // our packets are under 1 KB; don't let a bad server exhaust memory
            guard buffer.count >= i + len else { return }
            let type = buffer[0], body = Array(buffer[i..<i + len])
            buffer.removeFirst(i + len)
            switch type >> 4 {
            case 2: // CONNACK
                guard body.count >= 2, body[1] == 0 else { return retry(t, session, String(localized: "the server refused the login")) }
                if !t.topics.isEmpty { c.send(content: Data(MqttWire.subscribe(1, t.topics)), completion: .contentProcessed { _ in }) }
                up = true
                backoff = 5
                state = String(localized: "Connected to \(t.host) through this phone")
            // PUBLISH (always QoS 0: that's what we subscribe with). Skips anything over 64 KB: a mesh packet is under 1 KB, and 200 wait.
            case 3 where len <= 1 << 16:
                guard let m = MqttWire.parsePublish(type & 15, body) else { continue }
                MqttWire.push(&down, m)
                if !draining { drain() }
            default: break
            }
        }
    }
}
