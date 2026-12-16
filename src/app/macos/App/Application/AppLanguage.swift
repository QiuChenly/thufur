import Foundation

enum AppLanguage: String, CaseIterable, Identifiable {
  case system = ""
  case english = "en"
  case simplifiedChinese = "zh-Hans"
  case traditionalChinese = "zh-Hant"
  case japanese = "ja"

  var id: Self { self }
  var label: String {
    if self == .system { return L10n.systemLanguage.text }
    return Locale(identifier: rawValue).localizedString(forIdentifier: rawValue) ?? rawValue
  }

  static func formatList(_ items: [String]) -> String {
    let locale = Bundle.main.preferredLocalizations.first.map { Locale(identifier: $0) } ?? .current
    return items.formatted(.list(type: .and).locale(locale))
  }

  static func current(
    in defaults: UserDefaults = .standard, domain: String? = Bundle.main.bundleIdentifier
  ) -> Self {
    guard let domain,
      let languages = defaults.persistentDomain(forName: domain)?["AppleLanguages"] as? [String],
      let language = languages.first
    else { return .system }
    return Self(rawValue: language) ?? .system
  }

  func save(in defaults: UserDefaults = .standard) {
    if self == .system {
      defaults.removeObject(forKey: "AppleLanguages")
    } else {
      defaults.set([rawValue], forKey: "AppleLanguages")
    }
  }
}
