import AppKit
import SwiftUI

enum VESButton: String, CaseIterable, Identifiable {
  case volumeDown = "volume_down"
  case volumeUp = "volume_up"
  case playPause = "play_pause"
  case end, back, menu
  static let volume: [Self] = [.volumeDown, .playPause, .volumeUp]
  static func primary(for device: BlackBerryDevice?) -> [Self] {
    device == .classic720x720 ? [.back, .end, .menu] : [.volumeDown, .volumeUp]
  }
  static func secondary(for device: BlackBerryDevice?) -> [Self] {
    volume.filter { !primary(for: device).contains($0) }
  }
  var id: Self { self }
  var requiresClassic: Bool { self == .back || self == .end || self == .menu }
  var label: String {
    switch self {
    case .volumeDown: L10n.volumeDown.text
    case .volumeUp: L10n.volumeUp.text
    case .playPause: L10n.playPause.text
    case .end: L10n.home.text
    case .back: L10n.back.text
    case .menu: L10n.menu.text
    }
  }
  var symbol: String {
    switch self {
    case .volumeDown: "speaker.minus"
    case .volumeUp: "speaker.plus"
    case .playPause: "playpause"
    case .end: "house"
    case .back: "arrow.backward"
    case .menu: "line.3.horizontal"
    }
  }
}

struct VESButtons: View {
  @ObservedObject var model: AppModel
  let id: String
  let buttons: [VESButton]
  var glassNamespace: Namespace.ID?
  var body: some View {
    ForEach(
      buttons.filter {
        !$0.requiresClassic
          || model.machine(id: id)?.config.guest.blackberryDevice == .classic720x720
      }
    ) { button in
      Button {
        model.input(
          .ves, id: id,
          fields: VESRequest(control: .button(button)))
      } label: {
        let label = Label(button.label, systemImage: button.symbol)
          .frame(
            width: glassNamespace == nil ? nil : 44,
            height: glassNamespace == nil ? nil : 44
          )
          .contentShape(.rect)
        if let glassNamespace, #available(macOS 26, *) {
          label.glassEffect(.regular.interactive(), in: .capsule)
            .glassEffectUnion(
              id: VESButton.volume.contains(button) ? "volume" : "keys",
              namespace: glassNamespace)
        } else {
          label
        }
      }
      .help(button.label)
      .accessibilityIdentifier("ves-\(button.rawValue)")
      .disabled(
        model.machine(id: id)?.state.canControlVES != true || model.unavailable(id: id)
      )
    }
  }
}

struct VESMore: View {
  @ObservedObject var model: AppModel
  let id: String
  @Namespace private var glassNamespace
  var body: some View {
    Group {
      if #available(macOS 26, *) {
        GlassEffectContainer(spacing: 12) { controls }
      } else {
        controls
      }
    }.accessibilityIdentifier("ves-more")
  }

  private var controls: some View {
    let group = HStack(spacing: 0) {
      VESButtons(
        model: model, id: id,
        buttons: VESButton.secondary(for: model.machine(id: id)?.config.guest.blackberryDevice),
        glassNamespace: glassNamespace)
    }.buttonStyle(.plain).labelStyle(.iconOnly)
    return Group {
      if #available(macOS 26, *) {
        group
      } else {
        group.background(.regularMaterial, in: .capsule)
      }
    }.padding(16)
  }
}

enum VESSensor: String, CaseIterable, Identifiable {
  case light, temperature, pressure, altitude, proximity, face, holster
  var id: Self { self }
  var binary: Bool { self == .proximity || self == .holster || self == .face }
  var unit: String {
    switch self {
    case .light: "lx"
    case .temperature: "°C"
    case .pressure: "Pa"
    case .altitude: "m"
    default: ""
    }
  }
  // The vendor controller sends zero for Near and one for Far.
  var onValue: Double { self == .proximity ? 0 : 1 }
  var label: String {
    switch self {
    case .proximity: L10n.proximity.text
    case .light: L10n.light.text
    case .altitude: L10n.altitude.text
    case .holster: L10n.holster.text
    case .face: L10n.face.text
    case .temperature: L10n.temperature.text
    case .pressure: L10n.pressure.text
    }
  }
  var initialValue: Double {
    switch self {
    case .light: 300
    case .temperature: 22
    case .pressure: 101325
    case .proximity: 1
    default: 0
    }
  }
}

struct VESSensors: View {
  @ObservedObject var model: AppModel
  let id: String
  @State private var values = Dictionary(
    uniqueKeysWithValues: VESSensor.allCases.map { ($0, $0.initialValue) })
  @State private var pitch = 0.0
  @State private var roll = 0.0
  @State private var yaw = 0.0

  var body: some View {
    VStack(spacing: 0) {
      Form {
        Section(L10n.sensor.text) {
          ForEach(VESSensor.allCases.filter { !$0.binary }) { sensor in
            LabeledContent(sensor.label) {
              HStack {
                TextField(
                  sensor.label,
                  value: Binding(
                    get: { values[sensor] ?? sensor.initialValue },
                    set: { setValue($0, for: sensor) }), format: .number.grouping(.never)
                )
                .labelsHidden().multilineTextAlignment(.trailing)
                .accessibilityIdentifier("sensor-\(sensor.rawValue)")
                Text(sensor.unit).foregroundStyle(.secondary)
              }
            }
          }
          ForEach(VESSensor.allCases.filter(\.binary)) { sensor in
            Toggle(
              sensor.label,
              isOn: Binding(
                get: { values[sensor] == sensor.onValue },
                set: { setValue($0 ? sensor.onValue : 1 - sensor.onValue, for: sensor) })
            )
            .accessibilityIdentifier("sensor-\(sensor.rawValue)")
          }
        }
        Section(L10n.orientation.text) {
          angle(L10n.pitch.text, value: $pitch)
          angle(L10n.roll.text, value: $roll)
          angle(L10n.yaw.text, value: $yaw)
        }
      }.formStyle(.grouped)
      HStack {
        Spacer()
        Button(L10n.reset.text, action: reset).accessibilityIdentifier("sensors-reset")
      }.padding([.horizontal, .bottom], 20)
    }.frame(width: 360, height: 610)
      .background(SensorPopoverFocus().allowsHitTesting(false))
      .disabled(
        model.machine(id: id)?.state.canControlVES != true || model.unavailable(id: id))
  }

  private func setValue(_ value: Double, for sensor: VESSensor) {
    values[sensor] = value
    guard value.isFinite, abs(value) <= 1e6,
      !((sensor == .light || sensor == .pressure) && value < 0)
    else { return }
    model.input(
      .ves, id: id,
      fields: VESRequest(control: .sensor(sensor, value: value)))
  }

  private func sendOrientation() {
    model.input(
      .ves, id: id,
      fields: VESRequest(control: .orientation(pitch: pitch, roll: roll, yaw: yaw)))
  }

  private func angle(_ name: String, value: Binding<Double>) -> some View {
    IntegerSlider(
      name,
      value: Binding(
        get: { Int(value.wrappedValue) },
        set: {
          value.wrappedValue = Double($0)
          sendOrientation()
        }),
      range: -180...180, step: nil, format: VMFormat.angle)
  }

  private func reset() {
    for sensor in VESSensor.allCases {
      setValue(sensor.initialValue, for: sensor)
    }
    pitch = 0
    roll = 0
    yaw = 0
    sendOrientation()
  }
}

private struct SensorPopoverFocus: NSViewRepresentable {
  func makeNSView(context: Context) -> FocusView { FocusView() }
  func updateNSView(_ view: FocusView, context: Context) {}

  final class FocusView: NSView {
    override func viewDidMoveToWindow() {
      super.viewDidMoveToWindow()
      guard let window else { return }
      // Clear AppKit's initial field selection once, without disturbing later edits.
      DispatchQueue.main.async { [weak self, weak window] in
        guard let self, let window, self.window === window else { return }
        window.makeFirstResponder(nil)
      }
    }
  }
}
