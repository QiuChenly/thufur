import Foundation

typealias L10n = LocalizedStringResource

extension LocalizedStringResource {
  var text: String { String(localized: self) }
}
