import AppKit
import SwiftUI

/// The Mac's USB devices the user gave Thufur, each checked while it is on
/// this virtual machine. A device on another machine is left to that
/// machine's menu.
struct USBMenu: View {
  @ObservedObject var model: AppModel
  @ObservedObject var accessories: USBAccessories
  let machine: Machine
  var compact = false
  private var canChange: Bool {
    [.running, .paused].contains(machine.state.status) && !model.unavailable(id: machine.id)
  }

  var body: some View {
    Menu {
      if SystemVMM.local && !model.systemVMMReady {
        Text(L10n.systemVMMSetup.text)
      } else if SystemVMM.local && machine.state.directUsb != true {
        Text(L10n.directUSBNextStart.text)
      } else if !SystemVMM.local && !USBAccessories.available {
        Text(L10n.usbDevicesNeedMacOS27.text)
      } else if !SystemVMM.local && !Entitlements.usbAccessories {
        Text(L10n.usbDevicesNotPermitted.text)
      } else if let failure = accessories.failure {
        Text(failure)
      } else {
        ForEach(accessories.accessories) { accessory in
          let holder = accessories.machine(holding: accessory.id)?.id
          Toggle(
            accessory.name,
            isOn: Binding(
              get: { holder == machine.id },
              set: { on in
                if on && SystemVMM.local {
                  confirmCapture(accessory)
                } else if on {
                  accessories.attach(accessory, to: machine.id)
                } else {
                  accessories.detach(accessory.id, from: machine.id)
                }
              })
          ).disabled(!canChange || holder.map { $0 != machine.id } == true)
          if let problem = accessories.problems[accessory.id] {
            Text(problem)
          }
        }
        // A device the machine still holds after the Mac took it back.
        let listed = Set(accessories.accessories.map(\.id))
        ForEach(machine.state.usb.filter { !listed.contains($0.id) }) { device in
          Toggle(
            device.name,
            isOn: Binding(
              get: { true },
              set: { _ in accessories.detach(device.id, from: machine.id) })
          ).disabled(!canChange)
        }
        if !accessories.accessories.isEmpty || !machine.state.usb.isEmpty {
          Divider()
        }
        if SystemVMM.local {
          Button(L10n.refreshUSB.text) { accessories.refresh() }
        } else {
          Button(L10n.connectUSBDevice.text, action: explainConnecting)
        }
      }
    } label: {
      if compact {
        Image(systemName: "cable.connector")
          .overlay(alignment: .topTrailing) {
            if !machine.state.usb.isEmpty {
              Circle().fill(Color.accentColor).frame(width: 5, height: 5).offset(x: 3, y: -2)
            }
          }
          .accessibilityLabel(L10n.usbDevices.text)
      } else {
        Label(L10n.usbDevices.text, systemImage: "cable.connector")
      }
    }
    .menuIndicator(compact ? .hidden : .automatic)
    .help(L10n.usbDevices.text)
  }

  /// Exclusive access detaches macOS drivers, including mounted storage.
  private func confirmCapture(_ accessory: USBAccessory) {
    DispatchQueue.main.async {
      let alert = NSAlert()
      alert.messageText = accessory.name
      alert.informativeText = L10n.captureUSBNotice.text
      alert.addButton(withTitle: L10n.cancel.text)
      alert.addButton(withTitle: L10n.connectUSBDeviceTitle.text)
      if alert.runModal() == .alertSecondButtonReturn {
        accessories.attach(accessory, to: machine.id)
      }
    }
  }

  /// Says where the user gives Thufur a device: the menu bar's Virtual
  /// Machine Accessories, which no app can open.
  private func explainConnecting() {
    // The menu that asked finishes closing first.
    DispatchQueue.main.async {
      NSApp.activate(ignoringOtherApps: true)
      let alert = NSAlert()
      alert.messageText = L10n.connectUSBDeviceTitle.text
      alert.informativeText = L10n.connectUSBDeviceHint.text
      alert.icon = NSImage(
        systemSymbolName: "cable.connector", accessibilityDescription: nil)?
        .withSymbolConfiguration(.init(pointSize: 48, weight: .regular))
      alert.addButton(withTitle: L10n.ok.text)
      alert.runModal()
    }
  }
}
