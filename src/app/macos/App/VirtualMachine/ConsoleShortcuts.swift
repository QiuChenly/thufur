import AppKit
import SwiftUI

/// Use native toolbar items so macOS can move them into the window's overflow.
struct ConsoleDeviceToolbar: ToolbarContent {
  let model: AppModel
  let machine: Machine

  var body: some ToolbarContent {
    ToolbarItem(id: "console-status", placement: .primaryAction) { ConsoleStatus(machine: machine) }
    if machine.config.network.enabled {
      ToolbarItem(id: "console-network", placement: .primaryAction) {
        ConsoleNetwork(model: model, machine: machine)
      }
    }
    ToolbarGap()
    ToolbarItem(id: "console-usb", placement: .primaryAction) {
      USBMenu(model: model, accessories: model.usb, machine: machine, compact: true)
    }
    ToolbarItem(id: "console-shortcuts", placement: .primaryAction) {
      ConsoleShortcuts(model: model, machine: machine)
    }
    ToolbarGap()
  }
}

/// A compact state chip. Hardware details are available on demand without
/// taking more room away from the device shortcuts or the window title.
struct ConsoleStatus: View {
  let machine: Machine
  @State private var showing = false

  private var status: String {
    machine.state.asleep ? L10n.consoleSleeping.text : machine.state.status.label
  }
  private var tint: Color {
    switch machine.state.status {
    case .running: machine.state.asleep ? .indigo : .green
    case .paused: .orange
    case .starting, .saving, .stopping: .blue
    case .stopped, .saved: .secondary
    }
  }

  var body: some View {
    Button {
      showing.toggle()
    } label: {
      HStack(spacing: 5) {
        Circle().fill(tint).frame(width: 6, height: 6)
          .accessibilityHidden(true)
        Text(status).font(.system(size: 11, weight: .semibold)).lineLimit(1)
      }
      .padding(.horizontal, 8)
      .padding(.vertical, 4)
      .background(tint.opacity(0.12), in: .capsule)
      .overlay(Capsule().strokeBorder(tint.opacity(0.22), lineWidth: 1))
      .fixedSize()
    }
    .buttonStyle(.plain)
    .accessibilityIdentifier("console-status")
    .help(machine.config.name)
    .popover(isPresented: $showing, arrowEdge: .bottom) {
      PopoverPanel(title: machine.config.name, width: 245) {
        VStack(spacing: 8) {
          row(L10n.hardware.text, value: machine.config.hardware.architecture.name)
          row(L10n.consoleProcessors.text, value: machine.config.hardware.cpus.formatted())
          row(L10n.memory.text, value: VMFormat.memory(machine.config.hardware.memory))
          if let address = machine.state.guestAddress {
            row(L10n.ipAddress.text, value: address)
          }
        }
      }
    }
  }

  /// Use a consistent label alignment even when localized labels grow.
  private func row(_ label: String, value: String) -> some View {
    LabeledContent(label, value: value).font(.callout)
  }
}

/// Keep secondary actions available on narrow windows as a single menu.
struct ConsoleShortcuts: View {
  let model: AppModel
  let machine: Machine
  @Environment(\.openWindow) private var openWindow
  @AppStorage(AppPreference.keepAspectRatio.rawValue) private var keepAspectRatio = false
  @AppStorage(AppPreference.physicalResolution.rawValue) private var physicalResolution = false

  var body: some View {
    Menu {
      DiskMenu(model: model, machine: machine)
      Divider()
      if machine.config.graphics.enabled {
        Menu(L10n.display.text, systemImage: "display") {
          Button(L10n.consoleCopyImage.text, systemImage: "camera") { copyImage() }
            .disabled(model.frame(id: machine.id) == nil)
          Toggle(L10n.keepAspectRatio.text, isOn: $keepAspectRatio)
          Toggle(L10n.physicalResolution.text, isOn: $physicalResolution)
          if model.canBeSeamless(machine) || model.seamlessIDs.contains(machine.id) {
            let seamless = model.seamlessIDs.contains(machine.id)
            Button((seamless ? L10n.exitSeamlessMode : L10n.enterSeamlessMode).text) {
              model.setSeamless(!seamless, id: machine.id)
            }
          }
        }
      }
      Button(L10n.showLogs.text, systemImage: "doc.text.magnifyingglass") {
        openWindow(id: "machine-logs", value: machine.id)
      }
      if machine.state.status == .running || machine.state.status == .paused {
        Button(L10n.saveState.text, systemImage: "square.and.arrow.down") {
          model.perform(.saveState, id: machine.id)
        }.disabled(model.unavailable(id: machine.id))
      }
    } label: {
      Label(L10n.more.text, systemImage: "ellipsis")
    }
    .menuIndicator(.hidden)
    .help(L10n.more.text)
    .accessibilityIdentifier("console-shortcuts")
  }

  /// Copy the guest frame at its own resolution so resizing the window has no effect.
  private func copyImage() {
    guard let frame = model.frame(id: machine.id) else { return }
    let size = CGSize(width: frame.width, height: frame.height)
    guard let image = frame.snapshot(size: size) else { return }
    let pasteboard = NSPasteboard.general
    pasteboard.clearContents()
    pasteboard.writeObjects([NSImage(cgImage: image, size: size)])
  }
}
