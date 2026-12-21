import SwiftUI

/// *Send feedback*: the mail app with an email to `supportEmail` filled in. The details say only which app, system,
/// device model and language it came from, never a node, room, key, place or message. The Android app writes the same
/// email (Feedback.kt), and both tests pin the same text.
struct FeedbackMail: Equatable {
    let subject: String, body: String, url: URL, text: String

    init(platform: String, version: String, build: String, os: String, device: String, language: String) {
        subject = "Mesh+ feedback (\(platform) \(version))"
        let details = [("App", "Mesh+ \(platform) \(version) (\(build))"), ("System", os), ("Device", device), ("Language", language)]
            .filter { !$0.1.isEmpty }
            .map { "\($0.0): \($0.1)\n" }
            .joined()
        body = "\n\n--\n\(details)"
        url = URL(string: "mailto:\(supportEmail)?subject=\(Self.encode(subject))&body=\(Self.encode(body.replacingOccurrences(of: "\n", with: "\r\n")))")!
        text = "To: \(supportEmail)\nSubject: \(subject)\n\n\(details)"
    }

    /// Percent-encodes all but RFC 3986's unreserved characters, which `mailto:` needs (`+` stays `%2B`, not a space).
    static func encode(_ s: String) -> String {
        s.utf8.map { b in
            switch b {
            case UInt8(ascii: "A")...UInt8(ascii: "Z"), UInt8(ascii: "a")...UInt8(ascii: "z"), UInt8(ascii: "0")...UInt8(ascii: "9"),
                 UInt8(ascii: "-"), UInt8(ascii: "."), UInt8(ascii: "_"), UInt8(ascii: "~"): return String(UnicodeScalar(b))
            default: return String(format: "%%%02X", b)
            }
        }.joined()
    }

    static var current: FeedbackMail {
        let info = Bundle.main.infoDictionary
        #if targetEnvironment(macCatalyst)
        let platform = "Mac", os = osName
        #else
        let platform = UIDevice.current.userInterfaceIdiom == .pad ? "iPad" : "iPhone"
        let os = "\(UIDevice.current.systemName) \(UIDevice.current.systemVersion)"
        #endif
        return FeedbackMail(platform: platform, version: info?["CFBundleShortVersionString"] as? String ?? "", build: info?["CFBundleVersion"] as? String ?? "",
                            os: os, device: hardware, language: Locale.preferredLanguages.first ?? "")
    }

    /// The model (`iPhone18,2`, `Mac15,3`), never the name the person gave the device.
    private static var hardware: String {
        if let sim = ProcessInfo.processInfo.environment["SIMULATOR_MODEL_IDENTIFIER"] { return sim }
        #if targetEnvironment(macCatalyst)
        var size = 0
        sysctlbyname("hw.model", nil, &size, nil, 0)
        var bytes = [UInt8](repeating: 0, count: size)
        sysctlbyname("hw.model", &bytes, &size, nil, 0)
        return String(decoding: bytes.prefix { $0 != 0 }, as: UTF8.self)
        #else
        var u = utsname()
        uname(&u)
        return withUnsafeBytes(of: &u.machine) { String(decoding: $0.prefix { $0 != 0 }, as: UTF8.self) }
        #endif
    }

    /// Opens the email; with no mail app, copies the address and details and says so. UI tests never open it: on the
    /// Mac that would leave a real compose window behind.
    static func send() {
        let mail = current
        let copy = {
            UIPasteboard.general.string = mail.text
            Toast.shared.show(String(localized: "No email app found. Copied the details for \(supportEmail)."))
        }
        // `mailto` is in Info.plist's LSApplicationQueriesSchemes: with Mail deleted and no other mail app, iOS offers
        // to restore Mail instead of failing the open, so ask first.
        if CommandLine.arguments.contains("-uitest") || !UIApplication.shared.canOpenURL(mail.url) { copy(); return }
        UIApplication.shared.open(mail.url) { ok in if !ok { copy() } }
    }
}

/// A short note at the bottom of the window that goes away by itself.
final class Toast: ObservableObject {
    static let shared = Toast()
    @Published private(set) var text: String?
    private var shown = 0

    func show(_ t: String) {
        shown += 1
        let id = shown
        withAnimation { text = t }
        UIAccessibility.post(notification: .announcement, argument: t)
        DispatchQueue.main.asyncAfter(deadline: .now() + 5) { [weak self] in if self?.shown == id { withAnimation { self?.text = nil } } }
    }
}

struct ToastOverlay: ViewModifier {
    @ObservedObject private var toast = Toast.shared
    func body(content: Content) -> some View {
        content.overlay(alignment: .bottom) {
            if let t = toast.text {
                Text(t).font(.callout).multilineTextAlignment(.center)
                    .padding(.horizontal, 16).padding(.vertical, 12)
                    .background(Color(.secondarySystemBackground), in: RoundedRectangle(cornerRadius: 16))
                    .shadow(color: .black.opacity(0.2), radius: 12, y: 4)
                    .padding(.horizontal, 24).padding(.bottom, 72)
                    .frame(maxWidth: 520)
                    .transition(.opacity)
                    .allowsHitTesting(false) // never in the way of what's under it
                    .accessibilityAddTraits(.isStaticText)
            }
        }
    }
}

/// The *Feedback* button in the main screen's navigation bar.
struct FeedbackButton: View {
    var body: some View {
        Button { FeedbackMail.send() } label: { Label("Send feedback", systemImage: "envelope").labelStyle(.iconOnly) }
            .accessibilityIdentifier("toolbarFeedback")
    }
}

/// The small *Send feedback* link under the first-run and connect screens, where people get stuck.
struct FeedbackLink: View {
    var body: some View {
        Button { FeedbackMail.send() } label: { Text("Send feedback").frame(minHeight: 44).contentShape(Rectangle()) }
            .buttonStyle(.borderless).font(.footnote).foregroundStyle(.secondary)
    }
}
