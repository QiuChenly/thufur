import Foundation
import UniformTypeIdentifiers

enum DiskChoice { case keep, `import`, new, resize }

enum StorageDevice: Hashable {
  /// A disk in `Disks`, by its path in the bundle, `Disks/NAME`.
  case disk(String)
  /// An optical image in `Images`.
  case image(String)
  /// A floppy image in `Floppies`.
  case floppy(String)

  var entry: String {
    switch self {
    case .disk(let entry): entry
    case .image(let name): "Images/\(name)"
    case .floppy(let name): "Floppies/\(name)"
    }
  }

  init(entry: String) {
    if entry.hasPrefix("Disks/") {
      self = .disk(entry)
    } else if entry.hasPrefix("Floppies/") {
      self = .floppy(String(entry.dropFirst("Floppies/".count)))
    } else {
      self = .image(String(entry.dropFirst(entry.hasPrefix("Images/") ? 7 : 0)))
    }
  }

  var name: String {
    switch self {
    case .disk(let entry): String(entry.dropFirst(entry.hasPrefix("Disks/") ? 6 : 0))
    case .image(let name), .floppy(let name): name
    }
  }
  var isDisk: Bool { if case .disk = self { true } else { false } }
  var isFloppy: Bool { if case .floppy = self { true } else { false } }
  var title: String {
    switch self {
    case .disk: L10n.disk.text
    case .image: L10n.opticalDisc.text
    case .floppy: L10n.floppyDisk.text
    }
  }
  var symbol: String {
    switch self {
    case .disk: "internaldrive"
    case .image: "opticaldisc"
    case .floppy: "externaldrive"
    }
  }
}

enum MediaTypes {
  static let disk = types("qcow2", "vmdk", "vhd", "vhdx", "vdi", "img", "raw")
  static let optical = types("iso")
  static let floppy = types("img", "ima", "flp", "vfd")

  static func holds(_ url: URL) -> Bool {
    url.isFileURL
      && UTType(filenameExtension: url.pathExtension).map((optical + disk).contains) == true
  }

  private static func types(_ extensions: String...) -> [UTType] {
    extensions.compactMap { UTType(filenameExtension: $0) }
  }
}

struct StorageRow: Identifiable {
  let id: StorageDevice
}

/// One entry of the storage list: an optical image with the file it imports, or a disk with what
/// makes it.
struct EditorImage: Identifiable {
  let device: StorageDevice
  var file: SelectedFile?
  var mode: DiskChoice = .keep
  var size: Int?
  var id: String { device.entry }
}

struct StorageEdit {
  /// The storage list in boot order.
  var images: [EditorImage]
  var importFiles: [SelectedFile] = []
  var selection: Set<StorageDevice> = []
  /// The entries the VM has, which a removal sends to the Trash once saved.
  let saved: Set<String>

  /// The list `config` holds; a new machine makes each disk its template names, of `diskSize` GiB.
  init(config: VMConfig, creating: Bool, diskSize: Int?) {
    images = config.storage.media.map { entry in
      let device = StorageDevice(entry: entry)
      return creating && device.isDisk
        ? EditorImage(device: device, mode: .new, size: diskSize) : EditorImage(device: device)
    }
    selection = Set(images.prefix(1).map(\.device))
    saved = creating ? [] : Set(config.storage.media)
  }
  var opticalImages: [EditorImage] {
    images.filter { if case .image = $0.device { true } else { false } }
  }
  var floppyImages: [EditorImage] { images.filter(\.device.isFloppy) }
  var disks: [EditorImage] { images.filter(\.device.isDisk) }
  var hasNewDisk: Bool { disks.contains { $0.mode == .new } }
  var devices: [StorageRow] { images.map { StorageRow(id: $0.device) } }
  mutating func move(_ entries: [String], to index: Int) {
    let offsets = IndexSet(images.indices.filter { entries.contains(images[$0].id) })
    images.move(fromOffsets: offsets, toOffset: index)
  }
  func canSave(diskRange: ClosedRange<Int>) -> Bool {
    disks.allSatisfy { disk in
      ![.new, .resize].contains(disk.mode) || disk.size.map { diskRange.contains($0) } == true
    }
  }

  /// Adds a disk named after `file`, or a new one of `size` MiB, with a name no other disk has.
  mutating func addDisk(file: SelectedFile?, size: Int?) {
    // A new disk's file is named as the package's first disk is, whatever the app's language,
    // so a machine's files read the same wherever it opens.
    let base = file?.url.deletingPathExtension().lastPathComponent ?? "Disk"
    let taken = Set(disks.map { $0.id.lowercased() })
    var name = "\(base).qcow2"
    var number = 2
    while taken.contains("disks/\(name)".lowercased()) {
      name = "\(base) \(number).qcow2"
      number += 1
    }
    let device = StorageDevice.disk("Disks/\(name)")
    images.append(
      EditorImage(device: device, file: file, mode: file == nil ? .new : .import, size: size))
    selection = [device]
  }
  var imageRequests: [ImageSource] { Self.requests(opticalImages) }
  var floppyRequests: [ImageSource] { Self.requests(floppyImages) }
  private static func requests(_ images: [EditorImage]) -> [ImageSource] {
    images.map { ImageSource(name: $0.device.name, path: $0.file?.url.path) }
  }
  var diskRequests: [DiskEntry] {
    disks.map { disk in
      let source: DiskEntry.Source? =
        switch disk.mode {
        case .keep: nil
        case .new: .new(sizeMib: disk.size ?? 0)
        case .resize: .resize(sizeMib: disk.size ?? 0)
        case .import: .import(path: disk.file?.url.path ?? "")
        }
      return DiskEntry(name: disk.id, disk: source)
    }
  }

  mutating func add(
    _ files: [SelectedFile], disks chosen: [Int], images optical: [MediaSelection.Image],
    floppies: [MediaSelection.Image], limit: Int
  ) -> Bool {
    var fits = true
    for disk in chosen {
      if disks.count < limit {
        addDisk(file: files[disk], size: nil)
      } else {
        fits = false
      }
    }
    let named =
      optical.map { (StorageDevice.image($0.name), $0.index) }
      + floppies.map { (StorageDevice.floppy($0.name), $0.index) }
    for (device, index) in named {
      images.append(EditorImage(device: device, file: files[index]))
      selection = [device]
    }
    importFiles.append(contentsOf: files)
    return fits
  }

  mutating func remove(_ devices: Set<StorageDevice>) {
    images.removeAll { devices.contains($0.device) }
    selection = Set(images.prefix(1).map(\.device))
  }
}
