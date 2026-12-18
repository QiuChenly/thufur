import AppKit
import SwiftUI

/// Keep live traffic updates inside this toolbar item so the guest display and
/// the library do not redraw with every sample.
struct ConsoleNetwork: View {
  let model: AppModel
  let machine: Machine
  @State private var snapshot: Snapshot?
  @State private var changingCable = false
  @State private var showing = false
  @State private var selection: NetworkSelectionRequest?

  private struct Snapshot {
    let stats: VMNetworkStats
    let date: ContinuousClock.Instant
    let download: Double?
    let upload: Double?
  }

  private var canChange: Bool {
    [.running, .paused, .stopped].contains(machine.state.status)
      && !model.unavailable(id: machine.id) && !changingCable
  }
  private var running: Bool { [.running, .paused].contains(machine.state.status) }
  private var linkSymbol: String { snapshot?.stats.linked == false ? "network.slash" : "network" }
  private var interfaces: [String] {
    model.presets[machine.config.guest.kind]?.bridgeInterfaces ?? []
  }

  var body: some View {
    Button {
      showing.toggle()
    } label: {
      HStack(spacing: 7) {
        Image(systemName: linkSymbol)
          .font(.system(size: 13, weight: .medium))
          .foregroundStyle(snapshot?.stats.linked == true ? Color.accentColor : .secondary)
        VStack(alignment: .leading, spacing: 2) {
          rate(snapshot?.download, direction: .download)
          rate(snapshot?.upload, direction: .upload)
        }.foregroundStyle(.secondary)
      }
      .padding(.horizontal, 6)
      .padding(.vertical, 3)
      .background(.quaternary.opacity(0.35), in: .rect(cornerRadius: 6))
      .fixedSize()
      .accessibilityElement(children: .ignore)
      .accessibilityLabel(L10n.network.text)
      .accessibilityValue(accessibilityRates)
    }
    .buttonStyle(.plain)
    .help([machine.config.network.mode.name.text, accessibilityRates].joined(separator: " · "))
    .accessibilityIdentifier("console-network")
    .task(id: machine.state.pid) { await monitor() }
    .popover(isPresented: $showing, arrowEdge: .bottom) { controls }
  }

  /// Use a popover so the toolbar can keep both traffic rows visible.
  private var controls: some View {
    PopoverPanel(title: L10n.network.text, width: 260) {
      VStack(alignment: .leading, spacing: 10) {
        if let snapshot, running {
          Toggle(
            L10n.virtualCable.text,
            isOn: Binding(
              get: { snapshot.stats.connected }, set: { changeCable($0) })
          )
          .disabled(!canChange)
          if let address = machine.state.guestAddress {
            LabeledContent(L10n.ipAddress.text) {
              Button(address, systemImage: "document.on.document") {
                NSPasteboard.general.copy(address)
              }.buttonStyle(.borderless)
            }
          }
          Divider()
        }
        Picker(
          L10n.networkMode.text,
          selection: Binding(
            get: { machine.config.network.mode }, set: { choose($0, interface: nil) })
        ) {
          ForEach(NetworkMode.allCases) { mode in
            Text(mode.name).tag(mode)
              .disabled(mode == .bridged && !model.bridgedNetworking)
          }
        }.disabled(!canChange)
        if machine.config.network.mode == .bridged {
          Picker(
            L10n.networkInterface.text,
            selection: Binding(
              get: { machine.config.network.interface }, set: { choose(.bridged, interface: $0) })
          ) {
            Text(L10n.automatic.text).tag(String?.none)
            ForEach(interfaces, id: \.self) { name in
              Text(BridgeInterface.label(name)).tag(Optional(name))
            }
            if let selected = machine.config.network.interface, !interfaces.contains(selected) {
              Text(selected).tag(Optional(selected)).disabled(true)
            }
          }.disabled(!canChange || !model.bridgedNetworking)
        }
      }
      .pickerStyle(.menu)
    }
    .confirmationDialog(
      L10n.networkChangeTitle.text,
      isPresented: Binding(
        get: { selection != nil }, set: { if !$0 { selection = nil } }
      ), titleVisibility: .visible, presenting: selection
    ) { selection in
      Button(L10n.networkChangeAction.text) {
        showing = false
        model.changeNetwork(selection.mode, interface: selection.interface, id: machine.id)
      }
      Button(L10n.cancel.text, role: .cancel) {}
    } message: { selection in
      Text(
        selection.mode == .bridged && !machine.config.network.portMappings.isEmpty
          ? L10n.networkChangeForwards.text : L10n.networkChangeMessage.text)
    }
  }

  private enum Direction { case download, upload }

  private var accessibilityRates: String {
    [
      L10n.networkDownload(rateText(snapshot?.download)).text,
      L10n.networkUpload(rateText(snapshot?.upload)).text,
    ].joined(separator: ", ")
  }

  /// Stack the rates in a stable width so changes do not move the buttons.
  private func rate(_ bytes: Double?, direction: Direction) -> some View {
    HStack(spacing: 3) {
      Image(systemName: direction == .download ? "arrow.down" : "arrow.up")
        .font(.system(size: 8, weight: .semibold))
        .foregroundStyle(direction == .download ? Color.teal : Color.indigo)
        .accessibilityHidden(true)
      Text(rateText(bytes)).font(.system(size: 9, weight: .medium, design: .monospaced))
        .lineLimit(1).minimumScaleFactor(0.85)
        .frame(width: 62, alignment: .leading)
    }
  }

  /// Let the system choose readable byte units and localize the rate suffix.
  private func rateText(_ bytes: Double?) -> String {
    guard let bytes else { return "—" }
    let count = ByteCountFormatter.string(
      fromByteCount: Int64(min(bytes, Double(Int64.max).nextDown)),
      countStyle: .decimal)
    return L10n.networkPerSecond(count).text
  }

  /// Use elapsed monotonic time so a slow reply does not exaggerate throughput.
  private func record(_ stats: VMNetworkStats) {
    let now = ContinuousClock.now
    var download: Double?
    var upload: Double?
    if let sample = snapshot, sample.stats.linked, stats.linked {
      let elapsed = (now - sample.date).components
      let interval = Double(elapsed.seconds) + Double(elapsed.attoseconds) / 1e18
      if interval >= 0.1, stats.received >= sample.stats.received, stats.sent >= sample.stats.sent {
        download = Double(stats.received - sample.stats.received) / interval
        upload = Double(stats.sent - sample.stats.sent) / interval
      }
    }
    snapshot = Snapshot(stats: stats, date: now, download: download, upload: upload)
  }

  /// A window that closes or changes workers discards its last sample immediately.
  private func monitor() async {
    snapshot = nil
    let id = machine.id
    guard let pid = machine.state.pid else { return }
    while !Task.isCancelled, let state = model.machine(id: id)?.state, state.pid == pid {
      if [.running, .paused].contains(state.status), !model.unavailable(id: id), !changingCable {
        do {
          let stats = try await model.networkStats(id: id)
          if !Task.isCancelled && !changingCable && model.machine(id: id)?.state.pid == pid {
            record(stats)
          }
        } catch {
          if !Task.isCancelled { snapshot = nil }
        }
      }
      do { try await Task.sleep(for: .seconds(1)) } catch { return }
    }
  }

  /// Apply a cable change to this session and show the VMM's acknowledged state.
  private func changeCable(_ connected: Bool) {
    guard canChange, running else { return }
    changingCable = true
    Task {
      defer { changingCable = false }
      do {
        let stats = try await model.setNetworkConnected(connected, id: machine.id)
        if model.machine(id: machine.id)?.state.pid == machine.state.pid { record(stats) }
      } catch { model.controlErrors[machine.id] = error.localizedDescription }
    }
  }

  /// Switching backends takes effect after a normal guest shutdown.
  private func choose(_ mode: NetworkMode, interface: String?) {
    guard canChange,
      mode != machine.config.network.mode || interface != machine.config.network.interface,
      mode != .bridged || model.bridgedNetworking
    else { return }
    if running || (mode == .bridged && !machine.config.network.portMappings.isEmpty) {
      selection = NetworkSelectionRequest(mode: mode, interface: interface)
    } else {
      model.changeNetwork(mode, interface: interface, id: machine.id)
    }
  }
}
