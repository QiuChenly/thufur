import AppKit
import SwiftUI

struct NoticeView: View {
  @Environment(\.dismiss) private var dismiss
  private let text: String

  init(resource: String) {
    text =
      Bundle.main.url(forResource: resource, withExtension: "txt")
      .flatMap { try? String(contentsOf: $0, encoding: .utf8) } ?? ""
  }

  var body: some View {
    VStack(spacing: 0) {
      NoticeText(text: text)
      Divider()
      HStack {
        Spacer()
        Button(L10n.done.text) { dismiss() }
          .keyboardShortcut(.defaultAction)
      }
      .padding()
    }
    .frame(width: 640, height: 480)
  }
}

/// AppKit's text view, as SwiftUI's `Text` lays out the long notices whole instead of lazily.
private struct NoticeText: NSViewRepresentable {
  let text: String

  func makeNSView(context: Context) -> NSScrollView {
    let scrollView = NSTextView.scrollableTextView()
    if let textView = scrollView.documentView as? NSTextView {
      textView.isEditable = false
      textView.font = .monospacedSystemFont(ofSize: NSFont.smallSystemFontSize, weight: .regular)
      textView.textContainerInset = NSSize(width: 12, height: 12)
      textView.string = text
    }
    return scrollView
  }

  func updateNSView(_ nsView: NSScrollView, context: Context) {}
}
