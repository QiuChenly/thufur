import AppKit

extension NSPasteboard {
  func copy(_ text: String) {
    clearContents()
    setString(text, forType: .string)
  }
}
