import Foundation
import IOKit
import XPC

#if canImport(AccessoryAccess)
  import AccessoryAccess
#endif

struct USBAccessory: Identifiable, Encodable, Sendable {
  /// Its registry ID, which also names it to the manager. A device that
  /// enumerates again, as after its reset, gets a new one.
  let id: UInt64
  let name: String
  let vendor: UInt16
  let product: UInt16
  /// `low`, `full`, `high` or `super`.
  let speed: String
  /// What stays the same when the device enumerates again: its vendor and
  /// product with its serial number, or with where it is plugged in.
  let identity: String
  /// The accessory's XPC representation, which the virtual machine's
  /// process opens for itself.
  let representation: [UInt8]
  private enum CodingKeys: String, CodingKey {
    case id, name, vendor, product, speed
    case representation = "accessory"
  }
}

/// The USB devices the user gives Thufur with “Use with Thufur” in the menu
/// bar's Virtual Machine Accessories, on macOS 27 and later. A device given
/// while a virtual machine's window is in front, or while only one machine
/// runs, goes to that machine; the USB Devices menu gives the others. A
/// device returns to the machine it was on when it enumerates again, as
/// after its reset, and when that machine runs again, as after a restore.
/// Requests go one after another, so a device leaves a machine before it
/// returns.
@MainActor
final class USBAccessories: ObservableObject {
  @Published private(set) var accessories: [USBAccessory] = [] {
    didSet {
      // Enumerating host devices grants no USB access to automation clients.
      if !SystemVMM.local { share() }
    }
  }
  /// Why the system did not take the listener, if it refused it.
  @Published private(set) var failure: String?
  /// Why a device the app gave a machine on its own did not go there, by
  /// device, until it goes or leaves.
  @Published private(set) var problems: [UInt64: String] = [:]
  private weak var model: AppModel?
  private var listener: AnyObject?
  private var assigned: [String: String] = [:]
  /// Each machine's process when last seen, to find one that runs again.
  private var processes: [String: Int] = [:]
  /// The last request, which the next one waits for.
  private var requests: Task<Void, Never>?
  /// The last list sent to the manager, which the next one waits for, so
  /// an older list never arrives after a newer one.
  private var sharing: Task<Void, Never>?

  /// Older SDKs cannot register a listener even on a newer system.
  nonisolated static var available: Bool {
    #if canImport(AccessoryAccess)
      if #available(macOS 27, *) { true } else { false }
    #else
      false
    #endif
  }

  /// Keep the model for detach requests even when discovery is unavailable.
  func start(model: AppModel) {
    self.model = model
    if SystemVMM.local {
      refresh()
      return
    }
    #if canImport(AccessoryAccess)
      guard #available(macOS 27, *), Entitlements.usbAccessories, listener == nil else { return }
      let listener = Listener(
        connected: { [weak self] accessory in
          Task { @MainActor in self?.connected(accessory, given: true) }
        },
        disconnected: { [weak self] id in
          Task { @MainActor in self?.disconnected(id) }
        })
      self.listener = listener
      AAUSBAccessoryManager.shared.registerListener(listener, matchingCriteria: []) {
        [weak self] connected, error in
        let accessories = connected.compactMap(USBAccessory.init)
        let failure = error?.localizedDescription
        Task { @MainActor in
          guard let self else { return }
          self.failure = failure
          for accessory in accessories { self.connected(accessory, given: false) }
        }
      }
    #endif
  }

  /// List external devices on demand. Only an explicit selection captures a device.
  func refresh() {
    guard SystemVMM.local else { return }
    guard model?.systemVMMReady == true else {
      if !accessories.isEmpty { accessories = [] }
      return
    }
    var iterator: io_iterator_t = 0
    guard
      IOServiceGetMatchingServices(
        kIOMainPortDefault, IOServiceMatching("IOUSBHostDevice"), &iterator) == KERN_SUCCESS
    else {
      accessories = []
      return
    }
    defer { IOObjectRelease(iterator) }
    var devices: [USBAccessory] = []
    while case let service = IOIteratorNext(iterator), service != 0 {
      defer { IOObjectRelease(service) }
      let property = { (name: String) in
        IORegistryEntryCreateCFProperty(service, name as CFString, kCFAllocatorDefault, 0)?
          .takeRetainedValue()
      }
      var id: UInt64 = 0
      guard IORegistryEntryGetRegistryEntryID(service, &id) == KERN_SUCCESS, id != 0,
        (property("Built-In") as? Bool) != true,
        let deviceClass = property("bDeviceClass") as? NSNumber, deviceClass.intValue != 9,
        let vendor = property("idVendor") as? NSNumber,
        let product = property("idProduct") as? NSNumber
      else { continue }
      let name = (property("USB Product Name") as? String) ?? L10n.unnamedDevice.text
      let speed = (property("Device Speed") as? NSNumber)?.intValue ?? 2
      let label = String(format: "%@ (%04X:%04X)", name, vendor.uint16Value, product.uint16Value)
      // The registry ID uniquely names this insertion, including for identical devices.
      let bytes = withUnsafeBytes(of: id.littleEndian) { Array("TUSB".utf8) + $0 }
      devices.append(
        USBAccessory(
          id: id, name: label, vendor: vendor.uint16Value,
          product: product.uint16Value, speed: [0: "low", 1: "full", 2: "high"][speed] ?? "super",
          identity: String(id), representation: bytes))
    }
    accessories = devices.sorted { $0.id < $1.id }
  }

  func machine(holding id: UInt64) -> Machine? {
    model?.machines.first { $0.state.usb.contains { $0.id == id } }
  }

  func attach(_ accessory: USBAccessory, to id: String) {
    attach(accessory, to: id, user: true)
  }

  /// Takes device `device` off machine `id` at the user's request, where it
  /// stays off.
  func detach(_ device: UInt64, from id: String) {
    if let identity = accessories.first(where: { $0.id == device })?.identity {
      assigned[identity] = nil
    }
    request(
      .usbDetach, machine: id, fields: USBDetachRequest(device: device), device: device, user: true)
  }

  /// Follows the machines' devices, and gives a device back to the machine
  /// it was on once that machine runs again.
  func machinesChanged(_ machines: [Machine]) {
    // A local capture is authorized for one running instance only.
    guard !SystemVMM.local else { return }
    for machine in machines {
      for device in machine.state.usb {
        if let identity = accessories.first(where: { $0.id == device.id })?.identity {
          assigned[identity] = machine.id
        }
      }
      let pid = machine.state.status == .running ? machine.state.pid : nil
      guard let pid, processes.updateValue(pid, forKey: machine.id) != pid else { continue }
      for accessory in accessories
      where assigned[accessory.identity] == machine.id && self.machine(holding: accessory.id) == nil
      {
        attach(accessory, to: machine.id, user: false)
      }
    }
  }

  private func attach(_ accessory: USBAccessory, to id: String, user: Bool) {
    let fields = USBAttachRequest(
      device: accessory.id, name: accessory.name, accessory: accessory.representation)
    request(.usbAttach, machine: id, fields: fields, device: accessory.id, user: user)
  }

  /// Sends a request after the last one. A failure at the user's request
  /// is the console's error; one the app made on its own stays by the
  /// device, and the manager logs it.
  private func request(
    _ operation: Operation, machine id: String, fields: some Encodable & Sendable, device: UInt64,
    user: Bool
  ) {
    let previous = requests
    requests = Task { [weak self] in
      await previous?.value
      guard let self, let model = self.model else { return }
      do {
        try await model.usb(operation, id: id, fields: fields)
        self.problems[device] = nil
      } catch {
        if user {
          model.controlErrors[id] = error.localizedDescription
        } else if operation == .usbAttach {
          self.problems[device] = error.localizedDescription
        }
      }
    }
  }

  private func connected(_ accessory: USBAccessory, given: Bool) {
    accessories = accessories.filter { $0.id != accessory.id } + [accessory]
    let running = { (id: String) in
      [.running, .paused].contains(self.model?.machine(id: id)?.state.status)
    }
    if let id = assigned[accessory.identity], running(id) {
      attach(accessory, to: id, user: false)
    } else if given, let target = target() {
      attach(accessory, to: target, user: false)
    }
  }

  /// Takes a device that left the Mac off its machine, which it returns to
  /// should it come back.
  private func disconnected(_ device: UInt64) {
    accessories.removeAll { $0.id == device }
    problems[device] = nil
    if let machine = machine(holding: device) {
      request(
        .usbDetach, machine: machine.id, fields: USBDetachRequest(device: device), device: device,
        user: false)
    }
  }

  /// The machine a device just given goes to: the one whose window is in
  /// front, or the only one running.
  private func target() -> String? {
    guard let model else { return nil }
    let running = model.machines.filter { [.running, .paused].contains($0.state.status) }
    if let id = WindowFocus.shared.console?.consoleID, running.contains(where: { $0.id == id }) {
      return id
    }
    return running.count == 1 ? running[0].id : nil
  }

  /// Tells the manager the devices, for the app's agents.
  private func share() {
    let devices = USBDevicesRequest(devices: accessories)
    let previous = sharing
    sharing = Task { [weak self] in
      await previous?.value
      try? await self?.model?.usb(.usbDevices, fields: devices)
    }
  }
}

#if canImport(AccessoryAccess)
  @available(macOS 27, *)
  extension USBAccessory {
    init?(_ accessory: AAUSBAccessory) {
      let representation = accessory.createXPCRepresentation()
      guard let bytes = xpc_data_get_bytes_ptr(representation) else { return nil }
      self.representation = Array(
        UnsafeRawBufferPointer(start: bytes, count: xpc_data_get_length(representation)))
      id = accessory.registryID
      let descriptor = [UInt8](accessory.deviceDescriptorData)
      let word = { (at: Int) in
        descriptor.count > at + 1 ? UInt16(descriptor[at]) | UInt16(descriptor[at + 1]) << 8 : 0
      }
      (vendor, product) = (word(8), word(10))
      let service = IOServiceGetMatchingService(kIOMainPortDefault, IORegistryEntryIDMatching(id))
      defer { if service != 0 { IOObjectRelease(service) } }
      let property = { (keys: [String]) -> Any? in
        keys.lazy.compactMap {
          IORegistryEntryCreateCFProperty(service, $0 as CFString, kCFAllocatorDefault, 0)?
            .takeRetainedValue()
        }.first
      }
      let title = property(["USB Product Name", "kUSBProductString"]) as? String
      name = title.flatMap { $0.isEmpty ? nil : $0 } ?? L10n.unnamedDevice.text
      // kUSBDeviceSpeedLow through kUSBDeviceSpeedSuper and above.
      speed =
        switch (property(["Device Speed"]) as? NSNumber)?.intValue {
        case 0: "low"
        case 1: "full"
        case 2, nil: "high"
        default: "super"
        }
      let serial = property(["USB Serial Number", "kUSBSerialNumberString"]) as? String
      let location = (property(["locationID"]) as? NSNumber)?.uint32Value ?? 0
      let place = serial.flatMap { $0.isEmpty ? nil : $0 } ?? "@\(String(location, radix: 16))"
      identity = "\(String(vendor, radix: 16)):\(String(product, radix: 16)) \(place)"
    }
  }

  @available(macOS 27, *)
  private final class Listener: NSObject, AAUSBAccessoryListener, Sendable {
    let connected: @Sendable (USBAccessory) -> Void
    let disconnected: @Sendable (UInt64) -> Void

    init(
      connected: @escaping @Sendable (USBAccessory) -> Void,
      disconnected: @escaping @Sendable (UInt64) -> Void
    ) {
      self.connected = connected
      self.disconnected = disconnected
    }

    func usbAccessoryDidConnect(_ accessory: AAUSBAccessory) {
      if let accessory = USBAccessory(accessory) { connected(accessory) }
    }

    func usbAccessoryDidDisconnect(_ accessory: AAUSBAccessory) {
      disconnected(accessory.registryID)
    }
  }
#endif
