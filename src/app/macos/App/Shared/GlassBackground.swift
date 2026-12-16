import SwiftUI

extension View {
  /// Liquid Glass where the Mac has it, and the nearest material elsewhere.
  @ViewBuilder func glassBackground(in shape: some Shape) -> some View {
    if #available(macOS 26, *) {
      glassEffect(.regular, in: shape)
    } else {
      background(.regularMaterial, in: shape)
    }
  }
}
