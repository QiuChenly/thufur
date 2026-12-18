import Foundation

/// The app and its helper must agree on both the access setting and socket.
enum AgentAccess: String, CaseIterable, Identifiable {
  case always, whileOpen, never
  #if THUFUR_LOCAL
    private static var defaults: UserDefaults? { .standard }
  #else
    private static let group = "Q6778FGCPH.moe.zhs.thufur"
    private static var defaults: UserDefaults? { UserDefaults(suiteName: group) }
  #endif

  /// Only a provisioned app can write in the App Group. Keep the local
  /// endpoint private to the login user, even with a permissive umask.
  static func socket() throws -> String {
    let manager = FileManager.default
    #if THUFUR_LOCAL
      let directory = try manager.url(
        for: .applicationSupportDirectory, in: .userDomainMask,
        appropriateFor: nil, create: true
      ).appendingPathComponent("moe.zhs.thufur.local/MCP")
      try manager.createDirectory(
        at: directory, withIntermediateDirectories: true,
        attributes: [.posixPermissions: 0o700])
      let info = try manager.attributesOfItem(atPath: directory.path)
      guard info[.type] as? FileAttributeType == .typeDirectory,
        (info[.ownerAccountID] as? NSNumber)?.uint32Value == getuid(),
        let mode = info[.posixPermissions] as? NSNumber, mode.intValue & 0o077 == 0
      else { throw CocoaError(.fileWriteNoPermission) }
    #else
      guard let directory = manager.containerURL(forSecurityApplicationGroupIdentifier: group)
      else { throw CocoaError(.fileWriteNoPermission) }
    #endif
    return directory.appendingPathComponent("agents.sock").path
  }
  private static let key = "agentAccess"
  var id: Self { self }
  var label: String {
    switch self {
    case .always: L10n.agentsAlways.text
    case .whileOpen: L10n.agentsWhileOpen.text
    case .never: L10n.agentsNever.text
    }
  }
  static var stored: AgentAccess {
    defaults?.string(forKey: key).flatMap(AgentAccess.init) ?? .never
  }
  /// The helper consults this same setting before launching a closed app.
  func store() { Self.defaults?.set(rawValue, forKey: Self.key) }

  static let command = Bundle.main.bundleURL.appendingPathComponent(
    "Contents/Helpers/thufur-mcp"
  ).path

  /// In English, since an agent reads it.
  static let prompt =
    "Add Thufur as a local stdio MCP server named thufur, with the command `\(command)`. "
    + "Then reconnect or start a new session so its tools load."
}
