import SwiftUI

struct ToolbarGap: ToolbarContent {
  var flexible = false
  var body: some ToolbarContent {
    if #available(macOS 26, *) {
      ToolbarSpacer(flexible ? .flexible : .fixed, placement: .primaryAction)
    }
  }
}
