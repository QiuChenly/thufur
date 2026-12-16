import Foundation

struct AgentStatus: Decodable, Equatable, Sendable {
  var enabled = false
  var connected: [AgentConnection] = []
  /// The current runs agents started, which outlast the agents' connections.
  var started: [AgentStart] = []

  func agent(using machine: Machine) -> AgentConnection? { agent(using: machine.id) }
  func agent(using id: String) -> AgentConnection? {
    connected.first { $0.machines.contains(id) }
  }
}

protocol AgentNamed {
  var name: String? { get }
}

extension AgentNamed {
  var displayName: String { name ?? L10n.unnamedAgent.text }
  var quotedName: String { name.map { L10n.quotedAgentName($0).text } ?? displayName }
}

struct AgentConnection: AgentNamed, Decodable, Equatable, Identifiable, Sendable {
  let id: UUID
  let name: String?
  let machines: Set<String>

  var usage: String { L10n.usedByAgent(quotedName).text }
}

struct AgentStart: AgentNamed, Decodable, Hashable, Sendable {
  let machine: String
  let pid: Int
  let name: String?
  let show: Bool
}
