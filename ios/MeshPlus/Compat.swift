import StoreKit
import SwiftUI

// iOS 15 and 16 stand-ins for the newer SwiftUI the app is written in. Newer iOS still gets the real thing.

extension View {
    /// `onChange(of:initial:_:)` (iOS 17), with the old and the new value.
    @ViewBuilder func onChanged<V: Equatable>(_ value: V, initial: Bool = false, _ action: @escaping (V, V) -> Void) -> some View {
        if #available(iOS 17, *) {
            onChange(of: value, initial: initial, action)
        } else {
            onChange(of: value) { [value] new in action(value, new) }.onAppear { if initial { action(value, value) } }
        }
    }

    /// A message's press-and-hold menu. iOS 15's context menu hides the message for a moment after it closes (seen on an
    /// iPhone SE), so there a long press opens the same actions as a dialog (`acting`) instead.
    @ViewBuilder func messageMenu<Items: View>(acting: @escaping () -> Void, @ViewBuilder _ items: () -> Items) -> some View {
        if #available(iOS 16, *) { contextMenu(menuItems: items) } else { onLongPressGesture(perform: acting) }
    }

    /// Mac: taller sheets than the default form sheet, which cuts long settings off after a few rows. They still shrink to fit a smaller window (macOS 15).
    @ViewBuilder func macSheetSize() -> some View {
        #if targetEnvironment(macCatalyst)
        if #available(macCatalyst 18, *) { frame(idealWidth: 560, idealHeight: 700).presentationSizing(.fitted) } else { self }
        #else
        self
        #endif
    }

    /// Sheets that open half-height and pull up to full height (iOS 16); full height before.
    @ViewBuilder func halfSheet() -> some View {
        if #available(iOS 16, *) { presentationDetents([.medium, .large]) } else { self }
    }
}

/// `ContentUnavailableView` (iOS 17).
struct EmptyState: View {
    let title: LocalizedStringKey, systemImage: String, description: Text

    var body: some View {
        if #available(iOS 17, *) {
            ContentUnavailableView(title, systemImage: systemImage, description: description)
        } else {
            VStack(spacing: 8) {
                Image(systemName: systemImage).font(.system(size: 44)).foregroundStyle(.secondary).padding(.bottom, 8)
                Text(title).font(.title2.bold())
                description.foregroundStyle(.secondary)
            }
            .multilineTextAlignment(.center).padding().frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }
}

/// `LabeledContent` (iOS 16).
struct Labeled<Label: View, Content: View>: View {
    @ViewBuilder let content: Content
    @ViewBuilder let label: Label

    var body: some View {
        if #available(iOS 16, *) {
            LabeledContent { content } label: { label }
        } else {
            HStack { label; Spacer(); content.foregroundStyle(.secondary) }
        }
    }
}

extension Labeled where Label == Text, Content == Text {
    init(_ title: LocalizedStringKey, value: String) { self.init { Text(value) } label: { Text(title) } }
}

/// `NavigationStack` (iOS 16), for stacks that only push with `NavigationLink { destination }`.
struct NavStack<Root: View>: View {
    @ViewBuilder let root: Root

    var body: some View {
        if #available(iOS 16, *) { NavigationStack { root } } else { NavigationView { root }.navigationViewStyle(.stack) }
    }
}

private var keyWindow: UIWindow? {
    UIApplication.shared.connectedScenes.compactMap { ($0 as? UIWindowScene)?.keyWindow }.first
}

/// The App Store's rating prompt (`requestReview` in the environment is iOS 16+).
@MainActor func requestReview() {
    guard let scene = keyWindow?.windowScene else { return }
    if #available(iOS 16, *) { AppStore.requestReview(in: scene) } else { SKStoreReviewController.requestReview(in: scene) }
}

/// The share sheet for `ShareLink` (iOS 16).
func share(_ text: String) {
    guard var top = keyWindow?.rootViewController else { return }
    while let next = top.presentedViewController { top = next }
    let sheet = UIActivityViewController(activityItems: [text], applicationActivities: nil)
    sheet.popoverPresentationController?.sourceView = top.view // iPad shows it as a popover
    sheet.popoverPresentationController?.sourceRect = CGRect(x: top.view.bounds.midX, y: top.view.bounds.midY, width: 0, height: 0)
    sheet.popoverPresentationController?.permittedArrowDirections = []
    top.present(sheet, animated: true)
}

#if targetEnvironment(macCatalyst)
let osName = "macOS " + { let v = ProcessInfo.processInfo.operatingSystemVersion; return "\(v.majorVersion).\(v.minorVersion)" }()
#else
let osName = "iOS " + UIDevice.current.systemVersion
#endif
