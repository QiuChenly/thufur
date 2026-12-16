import SwiftUI

struct AgentConnectionRow: View {
  let agent: AgentConnection
  var detail: String? = nil
  let disconnect: () -> Void

  var body: some View {
    HStack {
      VStack(alignment: .leading, spacing: 2) {
        Text(agent.displayName).lineLimit(1)
        if let detail {
          Text(detail)
            .font(.caption)
            .foregroundStyle(.secondary)
        }
      }
      Spacer()
      Button(L10n.disconnectAgent.text, action: disconnect).fixedSize()
    }
  }
}
