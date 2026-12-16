import SwiftUI

extension View {
  func errorAlert(_ message: Binding<String?>) -> some View {
    alert(
      L10n.errorTitle.text,
      isPresented: Binding(
        get: { message.wrappedValue != nil }, set: { if !$0 { message.wrappedValue = nil } })
    ) {
      Button(L10n.ok.text) { message.wrappedValue = nil }
    } message: {
      Text(message.wrappedValue ?? "")
    }
  }
}
