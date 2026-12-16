import Foundation

/// What seamless mode follows of each running guest's desktop. It changes as
/// often as the guest's windows move, so only the views that show it observe
/// it, apart from the app's model.
@MainActor
final class GuestDesktops: ObservableObject {
  @Published private(set) var values: [String: GuestDesktop] = [:]

  subscript(id: String) -> GuestDesktop? { values[id] }

  func set(_ desktop: GuestDesktop?, id: String) {
    if values[id] != desktop { values[id] = desktop }
  }
}
