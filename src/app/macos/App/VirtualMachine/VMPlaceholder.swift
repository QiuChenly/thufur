import SwiftUI

struct VMPlaceholder: View {
  let machine: Machine
  var body: some View {
    VStack(spacing: 12) {
      Image(systemName: machine.config.guest.kind.symbol).font(.system(size: 64))
      Text(machine.config.name).font(.title2)
    }.foregroundStyle(.secondary)
  }
}
