import MapKit
import SwiftUI

/// Every node that has shared a position, on Apple Maps. Tapping one opens its profile.
struct MapTab: View {
    let onProfile: (Int64) -> Void
    @ObservedObject private var mesh = Mesh.shared

    var body: some View {
        TimelineView(.periodic(from: .now, by: 30)) { ctx in
            let now = ctx.date.timeIntervalSince1970 * 1000
            let placed = mesh.nodes.values.filter { $0.lat != nil && $0.lon != nil && !mesh.blocked.contains($0.num) }
                .sorted { $0.num < $1.num }
            if placed.isEmpty {
                EmptyState(title: "No locations yet", systemImage: "map",
                           description: Text("Nodes show up here once they share their location."))
            } else if #available(iOS 17, *) {
                Map(initialPosition: .automatic) { // .automatic fits every node in view
                    ForEach(placed, id: \.num) { n in
                        Annotation(n.name, coordinate: n.coordinate) { pin(n, now) }
                    }
                }
            } else {
                OldMap(placed: placed) { pin($0, now) }
            }
        }
    }

    private func pin(_ n: Node, _ now: Double) -> some View {
        Button { onProfile(n.num) } label: {
            Text(n.short.isEmpty ? initials(n.name) : n.short)
                .font(.caption.weight(.bold)).foregroundStyle(.white).lineLimit(1).minimumScaleFactor(0.6)
                .frame(width: 40, height: 40)
                .background(nodeColor(n.num), in: Circle())
                .overlay(Circle().stroke(.white, lineWidth: 2.5))
                .opacity(n.num == mesh.myNum || n.online(now) ? 1 : 0.5)
        }
        .accessibilityLabel(n.name)
    }
}

private extension Node {
    var coordinate: CLLocationCoordinate2D { CLLocationCoordinate2D(latitude: lat!, longitude: lon!) }
}

/// iOS 15 and 16: the older Map, opened on a region that fits every node.
private struct OldMap<Pin: View>: View {
    let placed: [Node]
    let pin: (Node) -> Pin
    @State private var region: MKCoordinateRegion

    init(placed: [Node], pin: @escaping (Node) -> Pin) {
        self.placed = placed
        self.pin = pin
        let lats = placed.map { $0.lat! }, lons = placed.map { $0.lon! }
        let center = CLLocationCoordinate2D(latitude: (lats.min()! + lats.max()!) / 2, longitude: (lons.min()! + lons.max()!) / 2)
        // ponytail: plain min/max box, wrong for nodes on both sides of the 180° meridian
        _region = State(initialValue: MKCoordinateRegion(center: center, span: MKCoordinateSpan(
            latitudeDelta: max((lats.max()! - lats.min()!) * 1.4, 0.02), longitudeDelta: max((lons.max()! - lons.min()!) * 1.4, 0.02))))
    }

    var body: some View {
        Map(coordinateRegion: $region, annotationItems: placed.map(Pinned.init)) { p in MapAnnotation(coordinate: p.node.coordinate) { pin(p.node) } }
    }

    private struct Pinned: Identifiable {
        let node: Node
        var id: Int64 { node.num }
    }
}
