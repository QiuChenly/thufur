import Foundation
import ThufurManager
import XPC
import os

/// The local app can use a system launcher pinned to this build. An unchanged
/// session never switches worker identity in the middle of a guest's lifetime.
enum SystemVMM {
  static let usbKey = "DirectUSBForNewMachines"
  static let usb = UserDefaults.standard.bool(forKey: usbKey)
  static let local = Bundle.main.bundleIdentifier == "moe.zhs.thufur.local"
  static let ready: Bool = {
    guard local, request(nil) == 1 else { return false }
    thufur_register_launcher(
      { control, log, lifetime, translate in
        request((control, log, lifetime, translate))
      }, usb)
    return true
  }()

  /// Only a bridged session or an explicit USB opt-in needs a system worker.
  static func direct(_ machine: Machine) -> Bool {
    ready && (usb || (machine.config.network.enabled && machine.config.network.mode == .bridged))
  }

  /// A privileged Mach lookup cannot resolve a user job with the same name.
  /// Neither a filename nor a shell command crosses the launcher connection.
  private static func request(_ launch: (Int32, Int32, Int32, Bool)?) -> Int32 {
    let connection = xpc_connection_create_mach_service(
      "moe.zhs.thufur.local.vmm", nil, UInt64(XPC_CONNECTION_MACH_SERVICE_PRIVILEGED))
    defer { xpc_connection_cancel(connection) }
    xpc_connection_set_event_handler(connection) { _ in }
    xpc_connection_activate(connection)
    let message = xpc_dictionary_create(nil, nil, 0)
    if let (control, log, lifetime, translate) = launch {
      var port = mach_port_t()
      guard task_get_special_port(mach_task_self_, TASK_BOOTSTRAP_PORT, &port) == KERN_SUCCESS
      else { return -EIO }
      xpc_dictionary_set_mach_send(message, "bootstrap", port)
      mach_port_deallocate(mach_task_self_, port)
      xpc_dictionary_set_fd(message, "control", control)
      xpc_dictionary_set_fd(message, "log", log)
      xpc_dictionary_set_fd(message, "lifetime", lifetime)
      xpc_dictionary_set_bool(message, "translate", translate)
    } else {
      xpc_dictionary_set_bool(message, "probe", true)
    }
    let result = OSAllocatedUnfairLock(initialState: -EACCES)
    let done = DispatchSemaphore(value: 0)
    xpc_connection_send_message_with_reply(connection, message, nil) { reply in
      if xpc_get_type(reply) == XPC_TYPE_DICTIONARY {
        let value = Int32(clamping: xpc_dictionary_get_int64(reply, "result"))
        result.withLock { $0 = value }
      }
      done.signal()
    }
    guard done.wait(timeout: .now() + (launch == nil ? 2 : 10)) == .success else {
      return -ETIMEDOUT
    }
    return result.withLock { $0 }
  }
}
