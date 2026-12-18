import Foundation

#if THUFUR_LOCAL
  import CryptoKit
  import Security
#endif

extension SystemVMM {
  /// Only an explicit action in local settings can add or remove the system job.
  @MainActor static func configure(enable: Bool) throws {
    #if THUFUR_LOCAL
      guard local, getuid() >= 501 else { throw CocoaError(.fileWriteNoPermission) }
      let setup = enable ? try activation() : removal
      // No VM name, path or guest-controlled field participates in this command.
      let literal = setup.replacingOccurrences(of: "\\", with: "\\\\")
        .replacingOccurrences(of: "\"", with: "\\\"")
      let script = NSAppleScript(
        source: "do shell script \"\(literal)\" with administrator privileges")
      var error: NSDictionary?
      guard script?.executeAndReturnError(&error) != nil, error == nil else {
        throw NSError(
          domain: NSOSStatusErrorDomain, code: error?[NSAppleScript.errorNumber] as? Int ?? -1,
          userInfo: [
            NSLocalizedDescriptionKey: error?[NSAppleScript.errorMessage] as? String
              ?? L10n.systemVMMSetup.text
          ])
      }
    #else
      throw CocoaError(.featureUnsupported)
    #endif
  }

  #if THUFUR_LOCAL
    private static let service = "moe.zhs.thufur.local.vmm"
    private static let directory = "/Library/PrivilegedHelperTools/moe.zhs.thufur.local"
    private static let plist = "/Library/LaunchDaemons/\(service).plist"
    private static let stop = """
      if /bin/launchctl print system/\(service) >/dev/null 2>&1; then
        /bin/launchctl bootout system/\(service)
      fi
      """
    private static let removal = """
      set -eu
      \(stop)
      /bin/rm -f '\(plist)'
      if [ -d '\(directory)' ] && [ ! -L '\(directory)' ]; then
        /bin/rm -f '\(directory)/thufur' '\(directory)/thufur-launcher' '\(directory)/libthufur_render_metal.dylib'
        /bin/rmdir '\(directory)'
      fi
      """

    /// Match the running GUI to its sealed bundle before asking for authorization.
    private static func identity() throws -> String {
      var running: SecCode?
      var disk: SecStaticCode?
      var info: CFDictionary?
      let flags = SecCSFlags(rawValue: kSecCSSigningInformation)
      guard SecCodeCopySelf([], &running) == errSecSuccess, let running,
        SecCodeCopyStaticCode(running, [], &disk) == errSecSuccess, let disk,
        SecStaticCodeCheckValidity(disk, SecCSFlags(rawValue: kSecCSCheckNestedCode), nil)
          == errSecSuccess,
        SecCodeCopySigningInformation(disk, flags, &info) == errSecSuccess,
        let bytes = (info as? [String: Any])?[kSecCodeInfoUnique as String] as? Data,
        bytes.count == 20
      else { throw CocoaError(.fileReadCorruptFile) }
      return bytes.map { String(format: "%02x", $0) }.joined()
    }

    /// Stage in a root-only directory and verify each copy before making it executable.
    /// The service takes its client identity from the root-owned launchd definition.
    private static func activation() throws -> String {
      let hash = try identity()
      let contents = Bundle.main.bundleURL.appendingPathComponent("Contents")
      let files = [
        "Helpers/thufur", "Helpers/thufur-launcher", "Frameworks/libthufur_render_metal.dylib",
      ]
      var steps = [
        """
        set -eu
        umask 077
        base='/Library/PrivilegedHelperTools'
        stage=$(/usr/bin/mktemp -d "$base/.thufur.XXXXXXXX")
        trap '/bin/rm -rf "$stage"' EXIT
        """
      ]
      for file in files {
        let url = contents.appendingPathComponent(file)
        let name = url.lastPathComponent
        let checksum = SHA256.hash(data: try Data(contentsOf: url)).map {
          String(format: "%02x", $0)
        }.joined()
        let source = url.path.replacingOccurrences(of: "'", with: "'\\''")
        steps.append(
          """
          /usr/bin/install -o root -g wheel -m 0555 '\(source)' "$stage/\(name)"
          test "$(/usr/bin/shasum -a 256 < "$stage/\(name)" | /usr/bin/cut -d ' ' -f 1)" = '\(checksum)'
          /usr/bin/codesign --verify --strict "$stage/\(name)"
          """)
      }
      // Verify the seal again after reading the copies to reject a concurrent rebuild.
      guard try identity() == hash else { throw CocoaError(.fileReadCorruptFile) }
      steps.append(
        """
        /bin/cat > "$stage/service.plist" <<'PLIST'
        <?xml version="1.0" encoding="UTF-8"?>
        <plist version="1.0"><dict>
        <key>Label</key><string>\(service)</string>
        <key>ProgramArguments</key><array><string>\(directory)/thufur-launcher</string><string>\(getuid())</string><string>\(hash)</string></array>
        <key>MachServices</key><dict><key>\(service)</key><true/></dict>
        <key>UserName</key><string>root</string>
        <key>EnableTransactions</key><true/>
        </dict></plist>
        PLIST
        /usr/bin/plutil -lint "$stage/service.plist"
        test ! -L '\(directory)'
        \(stop)
        /usr/bin/install -d -o root -g wheel -m 0755 '\(directory)'
        for file in thufur thufur-launcher libthufur_render_metal.dylib; do
          /bin/mv -f "$stage/$file" "\(directory)/$file"
        done
        /usr/bin/install -o root -g wheel -m 0644 "$stage/service.plist" '\(plist)'
        /bin/launchctl bootstrap system '\(plist)'
        """)
      return steps.joined(separator: "\n")
    }
  #endif
}
