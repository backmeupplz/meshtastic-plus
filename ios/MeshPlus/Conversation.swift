import SwiftUI

struct DayChip: View {
    let ms: Double
    var body: some View {
        let d = Date(timeIntervalSince1970: ms / 1000)
        let cal = Calendar.current
        Text(cal.isDateInToday(d) ? String(localized: "Today") : cal.isDateInYesterday(d) ? String(localized: "Yesterday") : d.formatted(date: .abbreviated, time: .omitted))
            .font(.caption.weight(.medium))
            .padding(.horizontal, 12).padding(.vertical, 4)
            .background(Color(.secondarySystemBackground), in: Capsule())
            .frame(maxWidth: .infinity)
            .padding(.vertical, 8)
    }
}

struct Bubble: View {
    let m: Message, showName: Bool
    var onTap: () -> Void = {} // someone else's message: its actions, for pointers that can't long-press
    @ObservedObject private var mesh = Mesh.shared

    var body: some View {
        let failed = m.mine && m.status == "✗"
        let (icon, label) = m.status == "✓✓" ? ("checkmark", String(localized: "Delivered"))
            : m.status == "✓" ? ("checkmark", String(localized: "Relayed by the mesh"))
            : failed ? ("exclamationmark.circle", m.peer != 0 ? String(localized: "Not delivered") : String(localized: "Not confirmed"))
            : ("clock", String(localized: "Sending"))
        VStack(alignment: m.mine ? .trailing : .leading, spacing: 2) {
            if !m.mine && showName {
                Text(mesh.nodes[m.from]?.name ?? m.name).font(.caption.weight(.semibold)).foregroundStyle(nodeColor(m.from)).padding(.leading, 4)
            }
            VStack(alignment: .trailing, spacing: 2) {
                Text(clean(m.text)).multilineTextAlignment(.leading)
                HStack(spacing: 4) {
                    Text(Date(timeIntervalSince1970: m.time / 1000).formatted(date: .omitted, time: .shortened))
                    if m.mine {
                        HStack(spacing: -5) {
                            Image(systemName: icon).accessibilityLabel(label)
                            if m.status == "✓✓" { Image(systemName: icon).accessibilityHidden(true) }
                        }
                    }
                }
                .font(.caption2).opacity(0.7)
            }
            .padding(.horizontal, 14).padding(.top, 8).padding(.bottom, 6)
            .foregroundStyle(m.mine ? Color.white : .primary)
            .background(m.mine ? Color("Bubble") : Color(.secondarySystemBackground), in: RoundedRectangle(cornerRadius: 20))
            .frame(maxWidth: 290, alignment: m.mine ? .trailing : .leading)
            .onTapGesture { if failed && mesh.connected { mesh.retry(m) } else if !m.mine { onTap() } }
            if failed {
                // Room messages have no delivery receipts, only "someone relayed it"; missing that isn't proof of failure.
                Text(m.peer != 0 ? String(localized: "Not delivered · Tap to retry") : String(localized: "Not confirmed · Tap to resend")).font(.caption2).foregroundStyle(.red)
                if let why = failReason(m.error, dm: m.peer != 0) {
                    Text(why).font(.caption2).foregroundStyle(.secondary).multilineTextAlignment(.trailing).frame(maxWidth: 290, alignment: .trailing)
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: m.mine ? .trailing : .leading)
        .padding(.top, showName ? 6 : 0)
    }
}

/// A room or DM. Its draft, sheets and prompts live in `HomeModel`, so folding the phone, which swaps Home's layout
/// and rebuilds this view, keeps them.
struct ConversationView: View {
    let convo: String
    @EnvironmentObject private var model: HomeModel
    @ObservedObject private var mesh = Mesh.shared
    @FocusState private var typing: Bool
    @State private var instance = UUID()
    @State private var lastShown = false // the newest message's bubble is on screen
    @State private var tapClosed = false // a tap on the messages is closing the keyboard
    @State private var more = false // iOS 15: the ⋯ actions are showing

    private var peer: Int64 { convo.hasPrefix("dm:") ? Int64(convo.dropFirst(3)) ?? 0 : 0 }
    private var channel: Int { convo.hasPrefix("ch:") ? Int(convo.dropFirst(3)) ?? 0 : 0 }

    var body: some View {
        let room = peer == 0 ? mesh.rooms[channel] : nil
        let node = mesh.nodes[peer]
        let messages = mesh.messages.filter { $0.convo == convo }
        let text = model.drafts[convo] ?? ""
        let tooLong = text.trimmingCharacters(in: .whitespacesAndNewlines).utf8.count > 200 // firmware text payload limit
        let canSend = mesh.connected && !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && !tooLong
        let title = peer != 0 ? node?.name ?? hexId(peer) : room?.title ?? String(localized: "Room")
        let subtitle = peer != 0 ? node.map { heard($0, nowMs()) } ?? ""
            : room?.isPublic != false ? String(localized: "Public room, anyone nearby can read it") : String(localized: "Private room")
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(spacing: 4) {
                    ForEach(messages.indices, id: \.self) { i in
                        let m = messages[i]
                        let prev = i > 0 ? messages[i - 1] : nil
                        let newDay = prev.map { !Calendar.current.isDate(Date(timeIntervalSince1970: $0.time / 1000), inSameDayAs: Date(timeIntervalSince1970: m.time / 1000)) } ?? true
                        if newDay { DayChip(ms: m.time) }
                        Bubble(m: m, showName: peer == 0 && (newDay || prev?.from != m.from || prev?.mine != m.mine)) { model.acting = m }
                            .messageMenu(acting: { model.acting = m }) {
                                Button { UIPasteboard.general.string = m.text } label: { Label("Copy", systemImage: "doc.on.doc") }
                                if !m.mine {
                                    Button { model.reporting = m } label: { Label("Report", systemImage: "exclamationmark.bubble") }
                                    Button(role: .destructive) {
                                        blockAndTell(m.from); model.blocked = true
                                        if peer != 0 { model.close(convo) }
                                    } label: { Label("Block \(mesh.nameOf(m.from))", systemImage: "hand.raised") }
                                }
                            }
                            .id(i)
                            .onAppear { if i == messages.count - 1 { lastShown = true } }
                            .onDisappear { if i == messages.count - 1 { lastShown = false } }
                    }
                }
                .padding(12)
                .readableWidth(720)
            }
            .modifier(StartAtBottom(proxy: proxy, last: messages.count - 1))
            .onTapGesture { tapClosed = typing; typing = false }
            .onChanged(messages.count) { _, n in
                mesh.markRead(convo)
                withAnimation { proxy.scrollTo(n - 1, anchor: .bottom) }
            }
            // Closing the keyboard with a tap can leave a short conversation shifted down, its newest message behind the
            // message field (#249, on iPhone Duo's cover display): put that message back above the field if it was on screen.
            // Not after a drag, which closes it too: that's someone scrolling through the history.
            .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardDidHideNotification)) { _ in
                if tapClosed && lastShown && !messages.isEmpty { withAnimation { proxy.scrollTo(messages.count - 1, anchor: .bottom) } }
                tapClosed = false
            }
        }
        .overlay {
            if messages.isEmpty {
                EmptyState(title: "No messages yet", systemImage: "bubble.left.and.bubble.right",
                           description: Text(peer != 0 ? String(localized: "Messages here are end-to-end encrypted.")
                                           : String(localized: "Say hi! Everyone in this room will see it.")))
            }
        }
        .safeAreaInset(edge: .bottom) {
            VStack(alignment: .leading, spacing: 4) {
                HStack(alignment: .bottom, spacing: 8) {
                    Composer(prompt: mesh.connected ? String(localized: "Message \(peer != 0 ? node?.name ?? "" : room?.title ?? "")") : String(localized: "Waiting for the node…"),
                             text: Binding(get: { model.drafts[convo] ?? "" }, set: { model.drafts[convo] = $0 }))
                        .focused($typing)
                        .padding(.horizontal, 14).padding(.vertical, 9)
                        .background(Color(.secondarySystemBackground), in: RoundedRectangle(cornerRadius: 20))
                    Button {
                        RatingPrompt.sent()
                        mesh.send(text.trimmingCharacters(in: .whitespacesAndNewlines), channel: channel, peer: peer)
                        model.drafts[convo] = nil
                    } label: { Image(systemName: "arrow.up.circle.fill").font(.system(size: 34)) }
                        .disabled(!canSend).accessibilityLabel("Send")
                        .keyboardShortcut(.return, modifiers: .command) // hardware keyboards; Return alone starts a new line
                }
                if tooLong { Text("Too long for one mesh message").font(.caption).foregroundStyle(.red).padding(.leading, 14) }
            }
            .readableWidth(720)
            .padding(.horizontal, 12).padding(.vertical, 8)
            .background(.bar)
        }
        .navigationBarTitleDisplayMode(.inline)
        #if targetEnvironment(macCatalyst)
        // The Mac's window toolbar leaves `.principal` items out and shows the window's title instead.
        .navigationTitle(title)
        .background(MacSubtitle(text: subtitle).frame(width: 0, height: 0))
        #endif
        .toolbar {
            #if !targetEnvironment(macCatalyst)
            ToolbarItem(placement: .principal) {
                if peer != 0 {
                    Button { model.sheet = .profile(peer) } label: {
                        StatusTitle(title: title, subtitle: subtitle, ok: node?.online(nowMs()) == true)
                    }
                    .foregroundStyle(.primary)
                } else {
                    VStack(spacing: 1) {
                        Text(title).font(.headline)
                        Text(subtitle).font(.caption).foregroundStyle(.secondary)
                    }
                }
            }
            #endif
            ToolbarItemGroup(placement: .navigationBarTrailing) {
                if let room, mesh.mqttOn { // dimmed globe = the room stays off the internet
                    let online = mesh.online(room)
                    Button { mesh.setOnline(room, !online) } label: {
                        Label(online ? String(localized: "Disconnect room from the internet") : String(localized: "Connect room to the internet"), systemImage: "globe")
                            .labelStyle(.iconOnly).foregroundStyle(online ? Color.accentColor : .secondary)
                    }
                    .disabled(!mesh.connected)
                }
                if room != nil { Button { model.sheet = .invite(channel) } label: { Label("Invite", systemImage: "qrcode").labelStyle(.iconOnly) } }
                // iOS 15 opens a toolbar menu with a lag (seen on an iPhone SE): there it's a dialog with the same actions
                if #available(iOS 16, *) {
                    Menu { moreActions(room, node) } label: { Image(systemName: "ellipsis.circle") }.accessibilityLabel("More")
                } else {
                    Button { more = true } label: { Image(systemName: "ellipsis.circle") }.accessibilityLabel("More")
                }
            }
        }
        .confirmationDialog("", isPresented: $more, titleVisibility: .hidden) {
            moreActions(room, node)
            Button("Cancel", role: .cancel) {}
        }
        .onAppear {
            mesh.markRead(convo)
            Notify.clear(convo)
            model.composer = instance
            // The keyboard was up in the layout this one replaced: bring it back once this one is on screen.
            if model.focused == convo { DispatchQueue.main.asyncAfter(deadline: .now() + 0.15) { typing = true } }
        }
        .onChanged(typing) { _, on in
            let model = model, me = instance
            if on { tapClosed = false; model.focused = convo; model.composer = me; return }
            // Folding takes the keyboard from the outgoing composer too, and that isn't the user closing it: forget it
            // only if no other composer came in meanwhile.
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.25) { if model.composer == me && model.focused == convo { model.focused = nil } }
        }
    }

    /// The ⋯ button's actions.
    @ViewBuilder private func moreActions(_ room: Room?, _ node: Node?) -> some View {
        // iOS 15's dialog is still closing when they run: their prompts wait for it, or they wouldn't show
        let prompt = { (show: @escaping () -> Void) in
            if #available(iOS 16, *) { show() } else { DispatchQueue.main.asyncAfter(deadline: .now() + 0.4, execute: show) }
        }
        Button { mesh.toggleMute(convo) } label: {
            mesh.isMuted(convo) ? Label("Unmute", systemImage: "bell") : Label("Mute", systemImage: "bell.slash")
        }
        #if targetEnvironment(macCatalyst)
        if peer != 0 { Button { prompt { model.sheet = .profile(peer) } } label: { Label("Node details", systemImage: "info.circle") } } // iOS: tap the title
        #endif
        if let node {
            Button { mesh.setFavorite(peer, !node.favorite) } label: {
                Label(node.favorite ? String(localized: "Remove from favorites") : String(localized: "Favorite"), systemImage: node.favorite ? "star.slash" : "star")
            }
            .disabled(!mesh.connected)
        }
        if peer != 0 {
            Button(role: .destructive) { blockAndTell(peer); model.close(convo); prompt { model.blocked = true } } label: {
                Label("Block \(mesh.nameOf(peer))", systemImage: "hand.raised")
            }
        }
        if let room, !room.primary {
            Button(role: .destructive) { prompt { model.leaving = room.index } } label: { Label("Leave room", systemImage: "rectangle.portrait.and.arrow.right") }
        }
    }
}

/// Blocks a node and tells the developer who was blocked, with their latest messages, so the developer can review
/// them and remove the node for everyone (meshplus.app/blocklist.json).
@MainActor func blockAndTell(_ num: Int64) {
    let mesh = Mesh.shared
    mesh.report("block", num, mesh.messages.filter { $0.from == num && !$0.mine }.suffix(5))
    mesh.setBlocked(num, true)
}

/// The conversation's prompts, presented from above Home's layout switch so folding the phone doesn't dismiss them.
struct ConversationPrompts: ViewModifier {
    @ObservedObject var model: HomeModel
    @ObservedObject private var mesh = Mesh.shared
    @Environment(\.openURL) private var openURL

    /// Sends the message, who sent it and when to the developer.
    private func report(_ m: Message) {
        Mesh.shared.report("report", m.from, [m])
        model.reported = true
    }

    func body(content: Content) -> some View {
        let room = model.leaving.flatMap { mesh.rooms[$0] }
        content
            // `presenting` hands the room to the action: dismissing the alert can clear `leaving` before the action runs.
            .alert(room.map { String(localized: "Leave \($0.title)?") } ?? String(localized: "Leave this room?"), isPresented: Binding(get: { model.leaving != nil }, set: { if !$0 { model.leaving = nil } }),
                   presenting: model.leaving) { index in
                Button("Leave", role: .destructive) { mesh.leaveRoom(index); model.close(convoKey(index, 0)) }
                Button("Cancel", role: .cancel) {}
            } message: { _ in Text("You'll need a new invite to come back.") }
            // A tap on someone's message: the long-press menu's actions, which pointers (AssistiveTouch) can't reach.
            // On iOS 15 a long press on any message opens it too (messageMenu).
            .confirmationDialog(model.acting.map { $0.mine ? "" : String(localized: "Message from \(mesh.nameOf($0.from))") } ?? "",
                                isPresented: Binding(get: { model.acting != nil }, set: { if !$0 { model.acting = nil } }),
                                titleVisibility: model.acting?.mine == true ? .hidden : .visible, presenting: model.acting) { m in
                if !m.mine {
                    Button("Report") { DispatchQueue.main.asyncAfter(deadline: .now() + 0.4) { model.reporting = m } }
                    Button("Block \(mesh.nameOf(m.from))", role: .destructive) {
                        blockAndTell(m.from); model.blocked = true
                        if m.peer != 0 { model.close(m.convo) }
                    }
                }
                Button("Copy") { UIPasteboard.general.string = m.text }
                Button("Cancel", role: .cancel) {}
            }
            .confirmationDialog("Report this message?", isPresented: Binding(get: { model.reporting != nil }, set: { if !$0 { model.reporting = nil } }),
                                titleVisibility: .visible, presenting: model.reporting) { m in
                Button("Report and block \(mesh.nameOf(m.from))", role: .destructive) {
                    report(m)
                    mesh.setBlocked(m.from, true)
                    if m.peer != 0 { model.close(m.convo) }
                }
                Button("Report only") { report(m) }
                Button("Cancel", role: .cancel) {}
            } message: { m in
                Text("Mesh+ sends this message, who sent it and when to the developer. Blocking also hides everything from \(mesh.nameOf(m.from)) on this phone.")
            }
            .alert("Report sent", isPresented: $model.reported) {
                Button("OK", role: .cancel) {}
            } message: { Text("The developer reviews every report within 24 hours and removes abusive users from Mesh+ for everyone. Offline, Mesh+ sends it once you're back online.") }
            .alert("Blocked", isPresented: $model.blocked) {
                Button("OK", role: .cancel) {}
            } message: { Text("You won't see anything from them on this phone. The developer was notified and reviews it within 24 hours.") }
    }
}

/// The message field: grows to 5 lines from iOS 16, one scrolling line before.
private struct Composer: View {
    let prompt: String
    @Binding var text: String

    var body: some View {
        if #available(iOS 16, *) { TextField(prompt, text: $text, axis: .vertical).lineLimit(1...5) } else { TextField(prompt, text: $text) }
    }
}

/// Opens at the newest message and lets a drag close the keyboard.
private struct StartAtBottom: ViewModifier {
    let proxy: ScrollViewProxy, last: Int

    func body(content: Content) -> some View {
        if #available(iOS 17, *) {
            content.defaultScrollAnchor(.bottom).scrollDismissesKeyboard(.immediately)
        } else if #available(iOS 16, *) {
            content.scrollDismissesKeyboard(.immediately).onAppear { DispatchQueue.main.async { proxy.scrollTo(last, anchor: .bottom) } }
        } else {
            content.onAppear { DispatchQueue.main.async { proxy.scrollTo(last, anchor: .bottom) } }
        }
    }
}

#if targetEnvironment(macCatalyst)
/// The window toolbar's subtitle under the title (macOS 26): `navigationSubtitle` doesn't reach it.
private struct MacSubtitle: UIViewControllerRepresentable {
    let text: String
    final class Controller: UIViewController {
        static weak var last: Controller? // the conversation that set a subtitle last
        var text = ""
        private var closed = false
        private weak var shown: UIViewController?
        // The first update comes before this controller is in the hierarchy, so it's applied again once it shows.
        override func viewDidAppear(_ animated: Bool) { super.viewDidAppear(animated); apply() }
        func apply() {
            guard #available(macCatalyst 26, *), !closed else { return } // a queued update must not set it after `clear`
            var screen: UIViewController = self // the screen the navigation controller shows, whose item the toolbar reads
            while let up = screen.parent, !(up is UINavigationController) { screen = up }
            guard screen.parent != nil else { return } // not under the navigation controller yet
            screen.navigationItem.subtitle = text
            shown = screen
            Self.last = self
        }
        // The empty detail that replaces a closed conversation shares its screen, so it would keep the subtitle.
        func clear() {
            closed = true
            // unless another conversation shows on this screen now (another window has its own)
            if #available(macCatalyst 26, *), Self.last === self || Self.last?.shown !== shown { shown?.navigationItem.subtitle = nil }
        }
    }
    func makeUIViewController(context: Context) -> Controller { Controller() }
    func updateUIViewController(_ c: Controller, context: Context) {
        c.text = text
        DispatchQueue.main.async { c.apply() }
    }
    static func dismantleUIViewController(_ c: Controller, coordinator: ()) { c.clear() }
}
#endif
