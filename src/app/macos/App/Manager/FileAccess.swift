import Foundation

/// Retain the picker URL's scope until the manager has opened the selected file.
@MainActor final class SelectedFile {
  let url: URL
  var path: String { url.resolvingSymlinksInPath().path }
  private let scoped: Bool

  init(url: URL) {
    self.url = url
    scoped = url.startAccessingSecurityScopedResource()
  }

  deinit {
    if scoped { url.stopAccessingSecurityScopedResource() }
  }
}

/// Persistent picker grants belong to this Mac, not to portable VM configurations.
@MainActor final class FileAccess {
  private let defaults: UserDefaults
  private var bookmarks: [String: [String: Data]]
  private var scopes: [String: [String: SelectedFile]] = [:]
  /// The packages opened where they are, by machine, which the library
  /// keeps across launches and while their disk is not connected.
  private var packages: [String: Data]
  private var packageScopes: [String: SelectedFile] = [:]
  private static let bookmarksKey = "fileAccessBookmarks"
  private static let packagesKey = "packageBookmarks"

  init(defaults: UserDefaults = .standard) {
    self.defaults = defaults
    packages = defaults.dictionary(forKey: Self.packagesKey) as? [String: Data] ?? [:]
    bookmarks =
      defaults.dictionary(forKey: Self.bookmarksKey) as? [String: [String: Data]] ?? [:]
    for (id, files) in bookmarks {
      for (path, data) in files {
        do {
          var stale = false
          let url = try URL(
            resolvingBookmarkData: data, options: [.withSecurityScope, .withoutUI],
            relativeTo: nil, bookmarkDataIsStale: &stale)
          let file = SelectedFile(url: url)
          scopes[id, default: [:]][path] = file
          if stale {
            bookmarks[id]?[path] = try Self.bookmark(url)
            saveBookmarks()
          }
        } catch {
          // Keep an unresolved grant so a disconnected volume can be selected again.
          continue
        }
      }
    }
  }

  func prepare(_ files: [SelectedFile], paths: Set<String>) throws -> [(SelectedFile, Data)] {
    try files.filter { paths.contains($0.path) }.map { ($0, try Self.bookmark($0.url)) }
  }

  func retain(_ grants: [(SelectedFile, Data)], id: String) {
    guard !grants.isEmpty else { return }
    for (file, data) in grants {
      bookmarks[id, default: [:]][file.path] = data
      scopes[id, default: [:]][file.path] = file
    }
    saveBookmarks()
  }

  func prune(id: String, paths: Set<String>) {
    guard let files = bookmarks[id], files.keys.contains(where: { !paths.contains($0) }) else {
      return
    }
    bookmarks[id] = files.filter { paths.contains($0.key) }
    scopes[id] = scopes[id]?.filter { paths.contains($0.key) }
    saveBookmarks()
  }

  func forget(id: String) {
    scopes[id] = nil
    bookmarks[id] = nil
    saveBookmarks()
    unlink(id: id)
  }

  /// Where each package opened elsewhere is now, as its bookmark finds it
  /// after it moved or its disk was connected again; those not found have
  /// no access until they are.
  func resolvePackages() -> [String: String] {
    var paths: [String: String] = [:]
    for (id, data) in packages {
      var stale = false
      guard
        let url = try? URL(
          resolvingBookmarkData: data, options: [.withSecurityScope, .withoutUI],
          relativeTo: nil, bookmarkDataIsStale: &stale)
      else {
        packageScopes[id] = nil
        continue
      }
      let file = SelectedFile(url: url)
      packageScopes[id] = file
      paths[id] = file.path
      if stale, let data = try? Self.bookmark(url) {
        packages[id] = data
        savePackages()
      }
    }
    return paths
  }

  func link(_ url: URL, id: String) throws {
    packages[id] = try Self.bookmark(url)
    savePackages()
    _ = resolvePackages()
  }

  func unlink(id: String) {
    guard packages[id] != nil else { return }
    packages[id] = nil
    packageScopes[id] = nil
    savePackages()
  }

  private static func bookmark(_ url: URL) throws -> Data {
    try url.bookmarkData(
      options: .withSecurityScope, includingResourceValuesForKeys: nil, relativeTo: nil)
  }

  private func saveBookmarks() { defaults.set(bookmarks, forKey: Self.bookmarksKey) }
  private func savePackages() { defaults.set(packages, forKey: Self.packagesKey) }
}
