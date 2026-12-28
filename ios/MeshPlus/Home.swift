import AVFoundation
import CoreImage.CIFilterBuiltins
import StoreKit
import SwiftUI

func nodeColor(_ num: Int64) -> Color { Color(hue: Double(UInt32(truncatingIfNeeded: num) % 360) / 360, saturation: 0.71, brightness: 0.74) }

func shortTime(_ ms: Double) -> String {
    let d = Date(timeIntervalSince1970: ms / 1000)
    return Calendar.current.isDateInToday(d) ? d.formatted(date: .omitted, time: .shortened) : d.formatted(date: .numeric, time: .omitted)
}

func heard(_ n: Node, _ now: Double) -> String {
    if n.lastHeard == 0 { return String(localized: "Never heard") }
    if now - n.lastHeard < 60_000 { return String(localized: "Heard just now") }
    let f = RelativeDateTimeFormatter()
    f.unitsStyle = .full
    let ago = f.localizedString(for: Date(timeIntervalSince1970: n.lastHeard / 1000), relativeTo: Date(timeIntervalSince1970: now / 1000))
    return String(localized: "Heard \(ago)")
}

func hops(_ n: Node) -> String? { n.hops.map { $0 == 0 ? String(localized: "Direct") : String(localized: "\($0) hops away") } }

let supportEmail = "support@borodutch.com"

struct StatusTitle: View {
    let title: String, subtitle: String, ok: Bool
    var body: some View {
        VStack(spacing: 1) {
            Text(title).font(.headline).lineLimit(1)
            HStack(spacing: 6) {
                Circle().fill(ok ? green : amber).frame(width: 8, height: 8)
                Text(subtitle).font(.caption).foregroundStyle(.secondary).lineLimit(1)
            }
        }
    }
}

struct StatusPill: View {
    let online: Bool
    var body: some View {
        let color = online ? green : Color.secondary
        HStack(spacing: 6) {
            Circle().fill(color).frame(width: 8, height: 8)
            Text(online ? String(localized: "Online") : String(localized: "Offline")).font(.caption.weight(.medium)).foregroundStyle(color)
        }
        .padding(.horizontal, 10).padding(.vertical, 4)
        .background(color.opacity(0.14), in: Capsule())
    }
}

// MARK: - Home: chats + nodes

enum HomeSheet: Identifiable {
    case settings, devices, newRoom, profile(Int64), invite(Int)
    var id: String {
        switch self { case .settings: "settings"; case .devices: "devices"; case .newRoom: "room"; case .profile(let n): "p\(n)"; case .invite(let i): "i\(i)" }
    }
}

/// Everything Home shows, kept above the compact/regular layout switch: folding or unfolding an iPhone Duo changes
/// the width size class while the app runs, and the layout that comes in must pick up the same open conversation,
/// sheet, prompt, drafts and keyboard.
final class HomeModel: ObservableObject {
    @Published var tab = 0
    // Portrait regular widths (Duo's inner display) would otherwise hide the list behind a button.
    @Published var listHidden = false
    @Published var path: [String] = [] // open conversations, newest last; the wide layout shows the last one next to the list
    @Published var sheet: HomeSheet?
    @Published var drafts: [String: String] = [:] // unsent text by conversation
    @Published var focused: String? // conversation whose composer has the keyboard
    var composer: UUID? // the composer that came on screen or took the keyboard last
    var afterSheet: String? // iOS 15: conversation to open once the sheet is gone (it can't push while one closes)
    @Published var leaving: Int? // room waiting for "Leave"
    @Published var reporting: Message?
    @Published var acting: Message? // tapped message whose actions are showing
    @Published var reported = false // "Report sent" is showing
    @Published var blocked = false // "Blocked" is showing

    /// Opens a conversation over the current one, or goes back to it if it's already open further down: the wide
    /// layout shows only the last one, so a second copy would pile up unseen.
    func open(_ convo: String) {
        if let i = path.firstIndex(of: convo) { path.removeSubrange((i + 1)...) } else { path.append(convo) }
    }

    /// Closes a conversation (and anything opened from it), as its back button would.
    func close(_ convo: String) { if let i = path.firstIndex(of: convo) { path.removeSubrange(i...) } }
}

struct HomeView: View {
    @StateObject private var model = HomeModel()
    @ObservedObject private var mesh = Mesh.shared
    @Environment(\.horizontalSizeClass) private var width

    private var unread: Int {
        return Set(mesh.messages.filter { !$0.mine }.map(\.convo)).map(mesh.unread).reduce(0, +)
    }

    var body: some View {
        Group {
            #if targetEnvironment(macCatalyst)
            split // the node's status sits above its tabs on the Mac; a narrow window collapses it by itself
            #else
            if width == .regular { split } else { stack }
            #endif
        }
        .environmentObject(model)
        .modifier(ConversationPrompts(model: model))
        .sheet(item: $model.sheet, onDismiss: { if let convo = model.afterSheet { model.afterSheet = nil; model.open(convo) } }) { s in
            switch s {
            case .settings: SettingsSheet().macSheetSize()
            case .devices: NavStack { DevicesView() }.macSheetSize()
            case .newRoom: NewRoomSheet { openFromSheet($0) }
            case .profile(let num): ProfileSheet(num: num) { openFromSheet(convoKey(0, num)) }
            case .invite(let index): if let room = mesh.rooms[index] { InviteSheet(room: room) }
            }
        }
        .onChanged(model.path) { old, new in if new.isEmpty && !old.isEmpty && RatingPrompt.ask() { requestReview() } }
        .onChanged(mesh.pendingConvo, initial: true) { _, convo in
            guard let convo else { return }
            model.sheet = nil
            model.leaving = nil
            model.reporting = nil
            model.path = [convo]
            mesh.pendingConvo = nil
        }
        // Set here rather than in the conversation's onAppear/onDisappear: while the layouts swap, the outgoing
        // conversation can disappear after the incoming one appeared.
        .onChanged(model.path.last, initial: true) { _, convo in
            mesh.openConvo = convo
            if model.focused != convo { model.focused = nil } // left it with the keyboard up: don't bring it back next time
        }
        .onDisappear { mesh.openConvo = nil }
    }

    private func openFromSheet(_ convo: String) {
        if #available(iOS 16, *) { model.open(convo) } else { model.afterSheet = convo }
    }

    /// Cover display and every other compact width: tabs, with conversations pushed over them.
    @ViewBuilder private var stack: some View {
        let tabs = TabView(selection: $model.tab) {
            ChatsTab().tabItem { Label("Chats", systemImage: "bubble.left.and.bubble.right") }.tag(0).badge(unread)
            NodesTab { model.sheet = .profile($0) }.tabItem { Label("Nodes", systemImage: "point.3.connected.trianglepath.dotted") }.tag(1)
            MapTab { model.sheet = .profile($0) }.tabItem { Label("Map", systemImage: "map") }.tag(2)
        }
        .navigationBarTitleDisplayMode(.inline)
        .toolbar { toolbar }
        if #available(iOS 16, *) {
            NavigationStack(path: $model.path) {
                tabs.navigationDestination(for: String.self) { ConversationView(convo: $0) }
            }
        } else {
            // ponytail: iOS 15 has no navigation path, so it pushes only the newest conversation and Back goes to the list.
            NavigationView {
                tabs.background(NavigationLink(isActive: Binding(get: { !model.path.isEmpty }, set: { if !$0 { model.path = [] } })) {
                    if let convo = model.path.last { ConversationView(convo: convo).id(convo).environmentObject(model) }
                } label: { EmptyView() })
            }
            .navigationViewStyle(.stack)
        }
    }

    /// Inner display and other regular widths: chats or nodes on the side, the conversation next to them.
    @ViewBuilder private var split: some View {
        let selection = Binding<String?>(get: { model.path.last }, set: { model.path = $0.map { [$0] } ?? [] })
        let list = VStack(spacing: 0) {
                #if targetEnvironment(macCatalyst)
                // The Mac's window toolbar leaves `.principal` items out, so the node's status sits above the tabs there.
                status.buttonStyle(.plain).padding(.bottom, 10)
                #endif
                Picker("", selection: $model.tab) {
                    (unread > 0 ? Text("Chats \(unread)") : Text("Chats")).tag(0) // the tab bar's unread badge
                    Text("Nodes").tag(1)
                    Text("Map").tag(2)
                }
                .pickerStyle(.segmented).labelsHidden().padding(.horizontal).padding(.bottom, 8)
                switch model.tab {
                case 0: ChatsTab(selection: selection)
                case 1: NodesTab { model.sheet = .profile($0) }
                default: MapTab { model.sheet = .profile($0) }
                }
                // *Send feedback* at the sidebar's foot too, on iPad, the Mac and Duo's inner display.
                Divider()
                Button { FeedbackMail.send() } label: { Label("Send feedback", systemImage: "envelope").frame(maxWidth: .infinity, alignment: .leading) }
                    .accessibilityIdentifier("sidebarFeedback")
                    .padding(.horizontal, 20).padding(.vertical, 12)
            }
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { toolbar }
        if #available(iOS 16, *) {
            NavigationSplitView(columnVisibility: Binding(get: { model.listHidden ? .detailOnly : .all }, set: { model.listHidden = $0 == .detailOnly })) {
                list.navigationSplitViewColumnWidth(min: 280, ideal: 340, max: 420)
            } detail: { detail }
            .navigationSplitViewStyle(.balanced)
        } else {
            NavigationView { list; detail.background(SidebarShown()) }.navigationViewStyle(.columns)
        }
    }

    // Nothing opens by itself: a conversation shown here is marked read and stays open through a fold.
    @ViewBuilder private var detail: some View {
        if let convo = model.path.last {
            ConversationView(convo: convo).id(convo)
        } else {
            Image(systemName: "bubble.left.and.bubble.right").font(.system(size: 56)).foregroundStyle(.tertiary)
                .accessibilityHidden(true)
        }
    }

    private var status: some View {
        Button { model.sheet = .devices } label: { StatusTitle(title: mesh.myLong, subtitle: mesh.status, ok: mesh.connected) }
            .foregroundStyle(.primary).accessibilityHint("Switch device")
    }

    @ToolbarContentBuilder private var toolbar: some ToolbarContent {
        ToolbarItem(placement: .navigationBarLeading) {
            Button { model.sheet = .settings } label: { Label("Settings", systemImage: "gearshape").labelStyle(.iconOnly) }
        }
        ToolbarItem(placement: .navigationBarLeading) { FeedbackButton() }
        #if !targetEnvironment(macCatalyst) // the Mac's window toolbar leaves it out: `split` shows it above the tabs
        ToolbarItem(placement: .principal) { status }
        #endif
        ToolbarItem(placement: .navigationBarTrailing) { // `if` around a toolbar item needs iOS 16
            if model.tab == 0 { Button { model.sheet = .newRoom } label: { Label("New room", systemImage: "plus").labelStyle(.iconOnly) } }
        }
    }
}

/// iOS 15: keeps the list next to the conversation in portrait too, as `columnVisibility: .all` does from iOS 16.
private struct SidebarShown: UIViewControllerRepresentable {
    func makeUIViewController(context: Context) -> UIViewController { Finder() }
    func updateUIViewController(_ c: UIViewController, context: Context) {}

    final class Finder: UIViewController {
        override func viewWillAppear(_ animated: Bool) {
            super.viewWillAppear(animated)
            splitViewController?.preferredDisplayMode = .oneBesideSecondary
        }
    }
}

/// Caps scrolling content at a readable width on wide windows; changes nothing on a phone-width one.
extension View {
    func readableWidth(_ max: CGFloat = 640) -> some View { frame(maxWidth: max).frame(maxWidth: .infinity) }
}

struct ConversationRow: View {
    let icon: String, title: String, convo: String
    @Environment(\.dynamicTypeSize) private var type
    @ObservedObject private var mesh = Mesh.shared

    var body: some View {
        let last = mesh.messages.last { $0.convo == convo }
        let unread = mesh.unread(convo)
        // Accessibility text sizes leave no room for the icon and a trailing column: the name would shrink to a letter.
        let big = type.isAccessibilitySize
        let name = HStack(spacing: 6) {
            Text(title).fontWeight(unread > 0 ? .semibold : .regular).lineLimit(big ? 2 : 1)
            if mesh.isMuted(convo) { Image(systemName: "bell.slash").font(.caption).foregroundStyle(.secondary).accessibilityLabel("Muted") }
        }
        let preview = Text(last.map { ($0.mine ? String(localized: "You") : $0.name) + ": " + clean($0.text) } ?? String(localized: "No messages yet"))
            .font(.subheadline).foregroundStyle(.secondary).lineLimit(big ? 2 : 1)
        let time = last.map { Text(shortTime($0.time)).font(.caption).foregroundStyle(.secondary) }
        let badge = unread > 0 ? Text(verbatim: "\(unread)").font(.caption2.bold()).foregroundStyle(.white)
            .padding(.horizontal, 7).padding(.vertical, 2).background(Color.accentColor, in: Capsule()) : nil
        if big {
            VStack(alignment: .leading, spacing: 2) {
                name
                preview
                HStack(spacing: 8) { time; badge }
            }
        } else {
            HStack(spacing: 14) {
                Image(systemName: icon).foregroundStyle(.secondary).frame(width: 24)
                VStack(alignment: .leading, spacing: 2) {
                    name
                    preview
                }
                Spacer()
                VStack(alignment: .trailing, spacing: 4) {
                    time
                    badge
                }
            }
        }
    }
}

struct ChatsTab: View {
    var selection: Binding<String?>? // the wide layout's open conversation; the compact one pushes instead
    @ObservedObject private var mesh = Mesh.shared
    @EnvironmentObject private var model: HomeModel

    var body: some View {
        let rooms = mesh.rooms.values.sorted { $0.index < $1.index }
        // DMs: everyone we've talked to, plus favorites so they're one tap away.
        var peers: [Int64] = []
        for p in mesh.messages.filter({ $0.peer != 0 }).sorted(by: { $0.time > $1.time }).map(\.peer) +
            mesh.nodes.values.filter({ $0.favorite && $0.num != mesh.myNum && !mesh.hidden($0.num) }).map(\.num) where !peers.contains(p) {
            peers.append(p)
        }
        return list {
            Section("Rooms") {
                ForEach(rooms, id: \.index) { r in
                    link(convoKey(r.index, 0)) {
                        ConversationRow(icon: r.isPublic ? "globe" : "lock", title: r.title, convo: convoKey(r.index, 0))
                    }
                }
            }
            Section("Direct messages") {
                if peers.isEmpty { Text("Open someone in Nodes to message them privately.").foregroundStyle(.secondary) }
                ForEach(peers, id: \.self) { num in
                    let n = mesh.nodes[num]
                    link(convoKey(0, num)) {
                        ConversationRow(icon: n?.favorite == true ? "star.fill" : "person", title: n?.name ?? hexId(num), convo: convoKey(0, num))
                    }
                }
            }
        }
    }

    @ViewBuilder private func link<Label: View>(_ convo: String, @ViewBuilder _ label: () -> Label) -> some View {
        if #available(iOS 16, *) { NavigationLink(value: convo, label: label) }
        else { Button { if let selection { selection.wrappedValue = convo } else { model.open(convo) } } label: { label() }.foregroundStyle(.primary) }
    }

    @ViewBuilder private func list(@ViewBuilder _ rows: () -> some View) -> some View {
        if let selection { List(selection: selection, content: rows) } else { List(content: rows) }
    }
}

struct NodesTab: View {
    let onProfile: (Int64) -> Void
    @ObservedObject private var mesh = Mesh.shared

    var body: some View {
        TimelineView(.periodic(from: .now, by: 30)) { ctx in
            let now = ctx.date.timeIntervalSince1970 * 1000
            let nodes = mesh.nodes.values.filter { $0.num != mesh.myNum }
                .sorted { a, b in a.online(now) != b.online(now) ? a.online(now) : a.lastHeard > b.lastHeard }
            if nodes.isEmpty {
                EmptyState(title: "No nodes yet", systemImage: "point.3.connected.trianglepath.dotted",
                           description: Text("Nodes show up here as your radio hears them."))
            } else {
                let favorites = nodes.filter(\.favorite), others = nodes.filter { !$0.favorite }
                List {
                    if !favorites.isEmpty {
                        Section("Favorites") { ForEach(favorites, id: \.num) { row($0, now) } }
                    }
                    Section(favorites.isEmpty ? "" : String(localized: "Everyone")) { ForEach(others, id: \.num) { row($0, now) } }
                }
            }
        }
    }

    private func row(_ n: Node, _ now: Double) -> some View {
        Button { onProfile(n.num) } label: {
            HStack {
                VStack(alignment: .leading, spacing: 2) {
                    Text(n.name).lineLimit(1)
                    Text(([heard(n, now), hops(n)].compactMap { $0 } + (mesh.blocked.contains(n.num) ? [String(localized: "Blocked")] : [])).joined(separator: " · "))
                        .font(.subheadline).foregroundStyle(.secondary)
                }
                Spacer()
                StatusPill(online: n.online(now))
            }
        }
        .foregroundStyle(.primary)
    }
}

// MARK: - Sheets

struct ProfileSheet: View {
    let num: Int64
    let onMessage: () -> Void
    @Environment(\.dismiss) private var dismiss
    @ObservedObject private var mesh = Mesh.shared

    var body: some View {
        let n = mesh.nodes[num] ?? Node(num: num)
        let blocked = mesh.blocked.contains(num)
        let now = nowMs()
        // Scrolls rather than squeezing its text in the half-height sheet (long translations, big text, small phones).
        ScrollView { VStack(alignment: .leading, spacing: 10) {
            HStack {
                VStack(alignment: .leading, spacing: 2) {
                    Text(n.name).font(.title2.weight(.semibold))
                    Text([n.short, hexId(num)].filter { !$0.isEmpty }.joined(separator: " · ")).foregroundStyle(.secondary)
                }
                Spacer()
                StatusPill(online: n.online(now))
            }
            .padding(.bottom, 6)
            Label(heard(n, now), systemImage: "clock")
            if let h = hops(n) { Label(h, systemImage: "point.3.connected.trianglepath.dotted") }
            if let snr = n.snr { Label { Text("Signal \(snr, specifier: "%.1f") dB SNR") } icon: { Image(systemName: "cellularbars") } }
            if let p = n.power { Label(p, systemImage: "battery.75percent") }
            if let lat = n.lat, let lon = n.lon {
                // Opens Apple Maps (directions, offline maps); the Map tab is the mesh view
                Link(destination: URL(string: "https://maps.apple.com/?ll=\(lat),\(lon)&q=\(n.name.addingPercentEncoding(withAllowedCharacters: .alphanumerics) ?? "")")!) {
                    Label(String(format: "%.5f, %.5f", lat, lon), systemImage: "mappin.and.ellipse")
                }
                .foregroundStyle(.primary)
            }
            HStack(spacing: 12) {
                Button { dismiss(); onMessage() } label: { Label("Message", systemImage: "bubble.left").frame(maxWidth: .infinity) }
                    .buttonStyle(.borderedProminent).disabled(blocked)
                Button { mesh.setFavorite(num, !n.favorite) } label: {
                    Label(n.favorite ? String(localized: "Favorited") : String(localized: "Favorite"), systemImage: n.favorite ? "star.fill" : "star").frame(maxWidth: .infinity)
                }
                .buttonStyle(.bordered).disabled(!mesh.connected)
            }
            .controlSize(.large).lineLimit(1).minimumScaleFactor(0.7).padding(.top, 14)
            Button(role: blocked ? nil : .destructive) { if blocked { mesh.setBlocked(num, false) } else { blockAndTell(num) } } label: {
                Label(blocked ? String(localized: "Unblock") : String(localized: "Block"), systemImage: "hand.raised").frame(maxWidth: .infinity)
            }
            .buttonStyle(.bordered).controlSize(.large)
            Text(blocked ? String(localized: "Their messages and DMs are hidden on this phone. The developer was notified and reviews it within 24 hours.")
                 : String(localized: "Blocking hides their messages and DMs on this phone, stops their notifications and tells the developer so they can review them."))
                .font(.footnote).foregroundStyle(.secondary)
        }
        .padding(24) }
        .halfSheet()
    }
}

struct SettingsSheet: View {
    @Environment(\.dismiss) private var dismiss
    @AppStorage("theme") private var theme = 0
    @ObservedObject private var mesh = Mesh.shared

    var body: some View {
        NavStack {
            List {
                Section {
                    NavigationLink { NameView(editing: true) } label: {
                        Labeled("Name", value: "\(mesh.myLong) (\(mesh.myShort))")
                    }
                    NavigationLink { RegionView(editing: true) } label: { Labeled("Region", value: regionName(mesh.region)) }
                    NavigationLink { NodeSettingsView() } label: {
                        VStack(alignment: .leading, spacing: 2) {
                            Text("Node settings")
                            Text([currentBoard()?.name, String(localized: "role, radio, Bluetooth")].compactMap { $0 }.joined(separator: " · "))
                                .font(.subheadline).foregroundStyle(.secondary)
                        }
                    }
                    NavigationLink { DevicesView() } label: {
                        VStack(alignment: .leading, spacing: 2) {
                            Text("Your devices")
                            Text(mesh.demo ? String(localized: "Connected to the demo node · tap to switch") : String(localized: "Connected over Bluetooth · tap to switch")).font(.subheadline).foregroundStyle(.secondary)
                        }
                    }
                }
                Section {
                    NavigationLink { BlockedView() } label: {
                        Labeled("Blocked nodes", value: mesh.blocked.isEmpty ? String(localized: "None") : "\(mesh.blocked.count)")
                    }
                    Toggle("Filter objectionable words", isOn: Binding(get: { mesh.filter }, set: { mesh.setFilter($0) }))
                    Picker("Theme", selection: $theme) {
                        Text("System").tag(0)
                        Text("Light").tag(1)
                        Text("Dark").tag(2)
                    }
                    Link("Terms of use", destination: URL(string: "https://meshplus.app/terms.html")!)
                    Link("Privacy policy", destination: URL(string: "https://meshplus.app/privacy.html")!)
                    Button("Send feedback") { dismiss(); FeedbackMail.send() } // its toast shows over the window, not this sheet
                }
                Section {
                    Button("Disconnect", role: .destructive) { dismiss(); mesh.forget() }
                } footer: {
                    Text(verbatim: "Mesh+ \(Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "") · \(supportEmail)")
                }
            }
            .navigationTitle("Settings")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
        }
    }
}

struct BlockedView: View {
    @ObservedObject private var mesh = Mesh.shared

    var body: some View {
        List {
            if mesh.blocked.isEmpty {
                Text("You haven't blocked anyone. To block someone, press and hold one of their messages, or open them in Nodes.")
                    .foregroundStyle(.secondary)
            }
            ForEach(mesh.blocked.sorted(), id: \.self) { num in
                HStack {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(mesh.nameOf(num))
                        Text(hexId(num)).font(.subheadline).foregroundStyle(.secondary)
                    }
                    Spacer()
                    Button("Unblock") { mesh.setBlocked(num, false) }.buttonStyle(.bordered)
                }
            }
        }
        .navigationTitle("Blocked nodes")
        .navigationBarTitleDisplayMode(.inline)
    }
}

/// Your devices: switch between nodes, forget them, or add one.
struct DevicesView: View {
    @Environment(\.dismiss) private var dismiss
    @State private var adding = false
    @ObservedObject private var mesh = Mesh.shared

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                if adding {
                    Text("Turn the node on and keep it close. Devices you already have aren't listed.").foregroundStyle(.secondary)
                    NearbyNodes { f in dismiss(); mesh.connectBle(f.peripheral) }
                    Button("Back to your devices") { adding = false }.padding(.top, 8)
                } else {
                    DeviceRows { key in dismiss(); mesh.connect(key) }
                    Button { adding = true } label: { Label("Add device", systemImage: "plus").frame(maxWidth: .infinity) }
                        .buttonStyle(.bordered).controlSize(.large)
                }
            }
            .padding(24)
        }
        .navigationTitle(adding ? String(localized: "Add a device") : String(localized: "Your devices"))
        .navigationBarTitleDisplayMode(.inline)
    }
}

struct NewRoomSheet: View {
    let onOpen: (String) -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var name = ""
    @State private var error = ""
    @State private var scanning = false
    @State private var scanned: String?
    @State private var joined = 0
    @State private var mismatch: Mismatch? // of the group just joined: its room opens once the user has read it
    @ObservedObject private var mesh = Mesh.shared

    private func join(_ link: String) {
        let (message, index) = Mesh.shared.join(link)
        guard let index else { error = message; return }
        joined = index
        mismatch = mesh.radioMismatch(link)
        if mismatch == nil { openJoined() }
    }

    private func openJoined() { dismiss(); onOpen(convoKey(joined, 0)) }

    private var mismatchTitle: String {
        switch mismatch {
        case .region: return String(localized: "The group is in another region")
        case .firmware: return String(localized: "Your node needs newer firmware")
        default: return String(localized: "Switch to the group's radio settings?")
        }
    }

    private var mismatchText: String {
        switch mismatch {
        case .radio(let mine, let theirs, _):
            return String(localized: "You've joined, but you can't hear each other yet: the group is on \(radioName(theirs)), and your node is on \(radioName(mine)). Switching takes your node off the mesh it's on now. You can change it back in Node settings.")
                + (theirs.inBand ? "" : "\n\n" + String(localized: "The group's frequency is outside your region's band. Switch only if you're allowed to use it."))
        case .firmware(let theirs):
            return String(localized: "You've joined, but you can't hear each other yet: the group is on \(radioName(theirs)), which your node's firmware doesn't support. Update the firmware, then open the invite again.")
        case .region(let code):
            func name(_ code: Int) -> String { REGIONS.first { $0.0 == code }?.1 ?? String(localized: "Region") + " \(code)" }
            return String(localized: "You've joined, but you may not hear each other: the group's region is \(name(Int(code))), and your node's is \(name(mesh.region)). The region has to match your country's rules. If your node's is wrong, change it in Node settings, then open the invite again.")
        case nil: return ""
        }
    }

    private func create() {
        if let index = Mesh.shared.createRoom(name.trimmingCharacters(in: .whitespaces)) { dismiss(); onOpen(convoKey(index, 0)) }
        else { error = String(localized: "Your node already has 8 rooms. Leave one first.") }
    }

    var body: some View {
        ScrollView { VStack(alignment: .leading, spacing: 8) {
            Text("Create a room").font(.title2.weight(.semibold))
            Text("Private and encrypted. Only people you invite can read it.").foregroundStyle(.secondary)
            HStack {
                TextField("Room name", text: Binding(get: { name }, set: { name = $0.replacingOccurrences(of: " ", with: "").fitBytes(11) }))
                    .textFieldStyle(.roundedBorder).submitLabel(.done).onSubmit { if !name.isEmpty { create() } }
                Button { create() } label: { Image(systemName: "plus") }.buttonStyle(.borderedProminent)
                    .disabled(name.isEmpty || !mesh.connected).accessibilityLabel("Create")
            }
            .padding(.top, 4)
            Text("Join a room").font(.title2.weight(.semibold)).padding(.top, 24)
            Text("Rooms are encrypted, so you can't browse them. Scan someone's invite QR code or paste their link.").foregroundStyle(.secondary)
            HStack(spacing: 12) {
                Button { scanning = true } label: { Label("Scan QR", systemImage: "qrcode.viewfinder").frame(maxWidth: .infinity) }
                    .buttonStyle(.bordered).controlSize(.large)
                if #available(iOS 16, *) {
                    PasteButton(payloadType: String.self) { strings in
                        DispatchQueue.main.async { join(strings.first ?? "") }
                    }
                    .buttonBorderShape(.roundedRectangle).controlSize(.large)
                } else {
                    Button { join(UIPasteboard.general.string ?? "") } label: { Label("Paste", systemImage: "doc.on.clipboard").frame(maxWidth: .infinity) }
                        .buttonStyle(.bordered).controlSize(.large)
                }
            }
            .lineLimit(1).minimumScaleFactor(0.7).padding(.top, 4)
            if !error.isEmpty { Text(error).foregroundStyle(.red).padding(.top, 8) }
        }
        .padding(24) }
        .halfSheet()
        // Never switched silently: that cuts the node off from the mesh it's on.
        .alert(mismatchTitle, isPresented: Binding(get: { mismatch != nil }, set: { if !$0 { mismatch = nil } })) {
            if case .radio(_, _, let change) = mismatch {
                Button("Switch") { mesh.saveSettings([6: change]); openJoined() }.disabled(!mesh.connected)
                Button("Don't switch", role: .cancel) { openJoined() }
            } else {
                Button("OK") { openJoined() }
            }
        } message: { Text(mismatchText) }
        // Joins once the scanner is gone: an alert can't come up while it closes.
        .sheet(isPresented: $scanning, onDismiss: { if let link = scanned { scanned = nil; join(link) } }) {
            NavStack {
                QRScanner { code in scanned = code; scanning = false }
                    .ignoresSafeArea()
                    .navigationTitle("Scan an invite")
                    .navigationBarTitleDisplayMode(.inline)
                    .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { scanning = false } } }
            }
        }
    }
}

func qrImage(_ text: String) -> UIImage? {
    let f = CIFilter.qrCodeGenerator()
    f.message = Data(text.utf8)
    guard let out = f.outputImage?.transformed(by: CGAffineTransform(scaleX: 12, y: 12)),
          let cg = CIContext().createCGImage(out, from: out.extent) else { return nil }
    return UIImage(cgImage: cg)
}

struct InviteSheet: View {
    let room: Room

    var body: some View {
        let link = Mesh.shared.inviteLink(room)
        VStack(spacing: 12) {
            Text("Invite to \(room.title)").font(.title2.weight(.semibold))
            Text("Anyone who scans this can read and write in the room.").foregroundStyle(.secondary).multilineTextAlignment(.center)
            if let qr = qrImage(link) {
                Image(uiImage: qr).interpolation(.none).resizable().scaledToFit().frame(width: 240, height: 240)
                    .padding(10).background(.white, in: RoundedRectangle(cornerRadius: 16)).accessibilityLabel("Invite QR code")
            }
            HStack(spacing: 12) {
                Group {
                    if #available(iOS 16, *) {
                        ShareLink(item: link) { Label("Share link", systemImage: "square.and.arrow.up").frame(maxWidth: .infinity) }
                    } else {
                        Button { share(link) } label: { Label("Share link", systemImage: "square.and.arrow.up").frame(maxWidth: .infinity) }
                    }
                }
                .buttonStyle(.borderedProminent)
                Button { UIPasteboard.general.string = link } label: { Label("Copy", systemImage: "doc.on.doc").frame(maxWidth: .infinity) }
                    .buttonStyle(.bordered)
            }
            .controlSize(.large).lineLimit(1).minimumScaleFactor(0.7)
        }
        .padding(24)
    }
}

/// Camera QR scanner for room invites.
struct QRScanner: UIViewControllerRepresentable {
    let onCode: (String) -> Void
    func makeUIViewController(context: Context) -> ScannerController { ScannerController(onCode: onCode) }
    func updateUIViewController(_ c: ScannerController, context: Context) {}
}

final class ScannerController: UIViewController, AVCaptureMetadataOutputObjectsDelegate {
    private var onCode: ((String) -> Void)?
    private let session = AVCaptureSession()
    private let preview = AVCaptureVideoPreviewLayer()
    private var rotation: AnyObject? // AVCaptureDevice.RotationCoordinator (iOS 17): keeps the picture upright as an iPad turns
    private var turning: NSKeyValueObservation?

    init(onCode: @escaping (String) -> Void) {
        self.onCode = onCode
        super.init(nibName: nil, bundle: nil)
    }

    required init?(coder: NSCoder) { nil }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .black
        AVCaptureDevice.requestAccess(for: .video) { granted in
            DispatchQueue.main.async { granted ? self.start() : self.say(String(localized: "Mesh+ needs the camera to scan invites. Allow it in Settings → Apps → Mesh+.")) }
        }
    }

    private func start() {
        guard let device = AVCaptureDevice.default(for: .video), let input = try? AVCaptureDeviceInput(device: device),
              session.canAddInput(input) else { return say(String(localized: "This device has no camera. Paste the invite link instead.")) }
        session.addInput(input)
        let output = AVCaptureMetadataOutput()
        guard session.canAddOutput(output) else { return }
        session.addOutput(output)
        // a Mac camera can lack QR detection, and setting it then throws
        guard output.availableMetadataObjectTypes.contains(.qr) else { return say(String(localized: "This device has no camera. Paste the invite link instead.")) }
        output.setMetadataObjectsDelegate(self, queue: .main)
        output.metadataObjectTypes = [.qr]
        #if !targetEnvironment(macCatalyst)
        if #available(iOS 16, *), session.isMultitaskingCameraAccessSupported { session.isMultitaskingCameraAccessEnabled = true } // iPad Split View
        #endif
        preview.session = session
        preview.videoGravity = .resizeAspectFill
        view.layer.addSublayer(preview)
        if #available(iOS 17, *) {
            let rotation = AVCaptureDevice.RotationCoordinator(device: device, previewLayer: preview)
            turning = rotation.observe(\.videoRotationAngleForHorizonLevelPreview, options: [.initial, .new]) { [weak self] r, _ in
                let angle = r.videoRotationAngleForHorizonLevelPreview
                DispatchQueue.main.async { self?.preview.connection?.videoRotationAngle = angle }
            }
            self.rotation = rotation
        }
        DispatchQueue.global(qos: .userInitiated).async { self.session.startRunning() }
    }

    private func say(_ text: String) {
        let label = UILabel()
        label.text = text
        label.textColor = .white
        label.numberOfLines = 0
        label.textAlignment = .center
        label.frame = view.bounds.insetBy(dx: 32, dy: 0)
        label.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        view.addSubview(label)
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        preview.frame = view.bounds
        // Before iOS 17: follow the window's orientation (the two enums share raw values).
        if #unavailable(iOS 17), let o = view.window?.windowScene?.interfaceOrientation, let v = AVCaptureVideoOrientation(rawValue: o.rawValue) {
            preview.connection?.videoOrientation = v
        }
    }

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        session.stopRunning()
    }

    func metadataOutput(_ output: AVCaptureMetadataOutput, didOutput objects: [AVMetadataObject], from c: AVCaptureConnection) {
        guard let code = (objects.first as? AVMetadataMachineReadableCodeObject)?.stringValue, let onCode else { return }
        self.onCode = nil
        session.stopRunning()
        onCode(code)
    }
}
