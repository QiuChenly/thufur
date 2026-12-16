enum LibraryItem: Identifiable {
  case machine(Machine)
  case unavailable(UnavailableMachine)

  var id: String {
    switch self {
    case .machine(let machine): machine.id
    case .unavailable(let machine): machine.id
    }
  }
  var name: String {
    switch self {
    case .machine(let machine): machine.config.name
    case .unavailable(let machine): machine.name
    }
  }
  var machine: Machine? {
    if case .machine(let machine) = self { machine } else { nil }
  }
}
