import Security

/// What this copy of the app may do, read from its own signature, so that a
/// feature its provisioning profile does not grant shows as unavailable
/// rather than failing when used.
enum Entitlements {
  static let bridgedNetworking = granted("com.apple.vm.networking") || SystemVMM.ready
  /// The USB devices the user gives Thufur in Virtual Machine Accessories.
  static let usbAccessories = granted("com.apple.developer.accessory-access.usb")

  private static func granted(_ name: String) -> Bool {
    guard let task = SecTaskCreateFromSelf(nil),
      let value = SecTaskCopyValueForEntitlement(task, name as CFString, nil)
    else { return false }
    return value as? Bool == true
  }
}
