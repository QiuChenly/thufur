import AppKit
import SwiftUI

struct LogsView: View {
  @ObservedObject var model: AppModel
  var id: String? = nil
  @State private var records: [LogRecord] = []
  @State private var shared: [SharedLog] = []
  @State private var error: String?
  @State private var loading = false
  @State private var search = ""

  var body: some View {
    VStack(spacing: 0) {
      if loading {
        ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
      } else if records.isEmpty {
        ContentUnavailableView(L10n.noLogs.text, systemImage: "doc.text")
      } else {
        LogBrowser(
          records: records.filter { search.isEmpty || $0.text.localizedStandardContains(search) }
        ).id(id)
      }
    }
    .frame(maxWidth: .infinity, maxHeight: .infinity)
    .navigationTitle(L10n.logs.text)
    .navigationSubtitle(id.flatMap { model.machine(id: $0)?.config.name } ?? "Thufur")
    .searchable(text: $search, placement: .toolbar)
    .toolbar {
      ToolbarGap(flexible: true)
      if let error {
        ToolbarItem(placement: .primaryAction) { SessionErrorButton(message: error) }
        ToolbarGap()
      }
      ToolbarItem(id: "share-log", placement: .primaryAction) {
        ShareLink(items: shared, preview: { SharePreview($0.name) }) {
          Label(L10n.share.text, systemImage: "square.and.arrow.up")
        }.disabled(shared.isEmpty || records.isEmpty || loading)
      }
    }
    .contextMenu {
      Button {
        Task { await clear() }
      } label: {
        Label(L10n.clear.text, systemImage: "trash")
      }.disabled(records.isEmpty || loading)
    }
    .background(WindowBehavior(excludeFromWindowMenu: true))
    .task(id: id) { await load() }
  }

  private func load() async {
    loading = true
    shared = []
    defer { loading = false }
    do {
      let sessions = try await model.logSessions(id: id)
      guard !Task.isCancelled else { return }
      var records: [LogRecord] = []
      for session in sessions.reversed() {
        let log = try await model.logText(id: id, session: session.id)
        records += LogRecord.parse(log.text, session: session.id)
      }
      guard !Task.isCancelled else { return }
      self.records = records
      shared = sessions.reversed().map { SharedLog(model: model, id: id, session: $0.id) }
      error = nil
    } catch {
      if !Task.isCancelled { self.error = error.localizedDescription }
    }
  }

  private func clear() async {
    do {
      try await model.clearLogs(id: id)
      records = []
      shared = []
      await load()
    } catch { self.error = error.localizedDescription }
  }
}

struct LogBrowser: View {
  let records: [LogRecord]
  @State private var selected: Set<String> = []
  @State private var last: String?

  var body: some View {
    LogPanes(records: records, selected: $selected, last: $last)
      .ignoresSafeArea(.container, edges: .top)
      .safeAreaInset(edge: .bottom, spacing: 0) {
        if let record = records.first(where: { $0.id == last }) {
          VStack(spacing: 0) {
            Divider()
            HStack {
              if let timestamp = record.timestamp {
                Text(timestamp.formatted(date: .numeric, time: .standard))
              }
              Spacer()
              if record.count > 1 { Text(L10n.logOccurrences(record.count).text) }
            }
            .font(.caption).foregroundStyle(.secondary).lineLimit(1)
            .frame(minHeight: 16).padding(.horizontal, 12).padding(.vertical, 6)
          }.background(.bar)
        }
      }
      .onChange(of: records.map(\.id)) { _, ids in
        selected.formIntersection(ids)
        if !ids.contains(last ?? "") { last = nil }
      }
  }
}

private struct LogPanes: NSViewRepresentable {
  let records: [LogRecord]
  @Binding var selected: Set<String>
  @Binding var last: String?

  // A split view that is its own delegate recurses forever when AppKit asks
  // it whether it takes the menu's Toggle Sidebar.
  func makeCoordinator() -> LogSplitLimits { LogSplitLimits() }
  func makeNSView(context: Context) -> LogSplitView {
    let split = LogSplitView()
    split.isVertical = false
    split.dividerStyle = .thin
    split.delegate = context.coordinator
    let rowsView = NSHostingView(rootView: rows)
    rowsView.safeAreaRegions = []
    split.addArrangedSubview(rowsView)
    split.addArrangedSubview(NSHostingView(rootView: contents))
    return split
  }
  private var rows: LogRows { LogRows(records: records, selected: $selected, last: $last) }
  private var contents: LogContents {
    LogContents(text: records.first { $0.id == last }?.detail)
  }
  func updateNSView(_ split: LogSplitView, context: Context) {
    (split.arrangedSubviews[0] as? NSHostingView<LogRows>)?.rootView = rows
    (split.arrangedSubviews[1] as? NSHostingView<LogContents>)?.rootView = contents
  }
}

private final class LogSplitView: NSSplitView {
  private var positioned = false
  override func layout() {
    super.layout()
    if !positioned && bounds.height > 220 {
      positioned = true
      setPosition(bounds.height * 0.8, ofDividerAt: 0)
    }
  }
}

@MainActor
private final class LogSplitLimits: NSObject, NSSplitViewDelegate {
  func splitView(
    _ splitView: NSSplitView, constrainMinCoordinate proposedMinimumPosition: CGFloat,
    ofSubviewAt dividerIndex: Int
  ) -> CGFloat { 140 }
  func splitView(
    _ splitView: NSSplitView, constrainMaxCoordinate proposedMaximumPosition: CGFloat,
    ofSubviewAt dividerIndex: Int
  ) -> CGFloat { splitView.bounds.height - 80 }
}

private struct LogRows: NSViewRepresentable {
  let records: [LogRecord]
  @Binding var selected: Set<String>
  @Binding var last: String?

  func makeCoordinator() -> Coordinator { Coordinator(self) }
  func makeNSView(context: Context) -> NSScrollView {
    let scroll = LogScrollView()
    scroll.hasVerticalScroller = true
    scroll.hasHorizontalScroller = true
    scroll.autohidesScrollers = true
    let table = LogTableView()
    table.headerView = nil
    table.allowsMultipleSelection = true
    table.rowHeight = 24
    table.intercellSpacing = NSSize(width: 0, height: 1)
    table.columnAutoresizingStyle = .noColumnAutoresizing
    table.addTableColumn(NSTableColumn(identifier: NSUserInterfaceItemIdentifier("record")))
    table.dataSource = context.coordinator
    table.delegate = context.coordinator
    table.selectionChanged = { context.coordinator.select($0) }
    table.selectedText = { indexes in
      indexes.compactMap { row in
        let records = context.coordinator.owner.records
        return records.indices.contains(row) ? records[row].detail : nil
      }.joined(separator: "\n")
    }
    scroll.documentView = table
    return scroll
  }
  func updateNSView(_ scroll: NSScrollView, context: Context) {
    let coordinator = context.coordinator
    let changed = coordinator.owner.records != records
    coordinator.owner = self
    guard let table = scroll.documentView as? LogTableView else { return }
    coordinator.updating = true
    defer { coordinator.updating = false }
    if changed || table.numberOfRows != records.count || table.contentWidth == nil {
      table.reloadData()
      let font = NSFont.log
      table.contentWidth =
        records.map { ($0.summary as NSString).size(withAttributes: [.font: font]).width }.max()
        ?? 0
      table.needsLayout = true
    }
    table.selectRowIndexes(
      IndexSet(records.indices.filter { selected.contains(records[$0].id) }),
      byExtendingSelection: false)
  }

  @MainActor
  final class Coordinator: NSObject, NSTableViewDataSource, NSTableViewDelegate {
    var owner: LogRows
    var updating = false
    init(_ owner: LogRows) { self.owner = owner }
    func numberOfRows(in tableView: NSTableView) -> Int { owner.records.count }
    func tableView(_ tableView: NSTableView, viewFor tableColumn: NSTableColumn?, row: Int)
      -> NSView?
    {
      let identifier = NSUserInterfaceItemIdentifier("record")
      let cell =
        tableView.makeView(withIdentifier: identifier, owner: self) as? NSTableCellView
        ?? NSTableCellView()
      cell.identifier = identifier
      if cell.textField == nil {
        let text = NSTextField(labelWithString: "")
        text.font = .log
        text.lineBreakMode = .byClipping
        text.translatesAutoresizingMaskIntoConstraints = false
        cell.addSubview(text)
        cell.textField = text
        let inset = 12 - tableView.frameOfCell(atColumn: 0, row: row).minX
        NSLayoutConstraint.activate([
          text.leadingAnchor.constraint(equalTo: cell.leadingAnchor, constant: inset),
          text.trailingAnchor.constraint(equalTo: cell.trailingAnchor, constant: -inset),
          text.centerYAnchor.constraint(equalTo: cell.centerYAnchor),
        ])
      }
      cell.textField?.stringValue = owner.records[row].summary
      return cell
    }
    func tableViewSelectionDidChange(_ notification: Notification) {
      guard !updating, let table = notification.object as? NSTableView else { return }
      let selected = Set(table.selectedRowIndexes.map { owner.records[$0].id })
      let added = selected.subtracting(owner.selected)
      owner.selected = selected
      if let row = table.selectedRowIndexes.last(where: { added.contains(owner.records[$0].id) }) {
        owner.last = owner.records[row].id
      } else if !selected.contains(owner.last ?? "") {
        owner.last = table.selectedRowIndexes.last.map { owner.records[$0].id }
      }
    }
    func select(_ row: Int) {
      guard owner.records.indices.contains(row) else { return }
      owner.last = owner.records[row].id
    }

  }
}

private final class LogScrollView: NSScrollView {
  override var scrollerStyle: NSScroller.Style {
    get { super.scrollerStyle }
    set { super.scrollerStyle = .legacy }
  }
}

private final class LogTableView: NSTableView {
  var selectionChanged: ((Int) -> Void)?
  var selectedText: ((IndexSet) -> String)?
  var contentWidth: CGFloat?
  @objc func copy(_ sender: Any?) {
    guard let text = selectedText?(selectedRowIndexes), !text.isEmpty else { return }
    NSPasteboard.general.copy(text)
  }
  override func layout() {
    if let column = tableColumns.first {
      let padding = frameOfCell(atColumn: 0, row: 0).minX * 2
      let width = max(
        (contentWidth ?? 0) + 24 - padding,
        (enclosingScrollView?.contentView.bounds.width ?? 0) - padding)
      if abs(column.width - width) > 0.5 { column.width = width }
    }
    super.layout()
  }
  override func mouseDown(with event: NSEvent) {
    window?.makeFirstResponder(self)
    let start = row(at: convert(event.locationInWindow, from: nil))
    guard start >= 0, !event.modifierFlags.contains(.command), !event.modifierFlags.contains(.shift)
    else {
      super.mouseDown(with: event)
      if start >= 0 && selectedRowIndexes.contains(start) { selectionChanged?(start) }
      return
    }
    selectRowIndexes(IndexSet(integer: start), byExtendingSelection: false)
    selectionChanged?(start)
    while let next = window?.nextEvent(matching: [.leftMouseDragged, .leftMouseUp]),
      next.type == .leftMouseDragged
    {
      let point = convert(next.locationInWindow, from: nil)
      let hit = row(at: point)
      let end = hit >= 0 ? hit : (point.y < bounds.minY ? 0 : numberOfRows - 1)
      selectRowIndexes(
        IndexSet(integersIn: min(start, end)...max(start, end)), byExtendingSelection: false)
      selectionChanged?(end)
      autoscroll(with: next)
    }
  }

}

struct LogContents: View {
  let text: String?
  var body: some View {
    if let text {
      LogTextView(text: text)
    } else {
      ContentUnavailableView {
        Label {
          Text(L10n.noLogSelection.text)
        } icon: {
          EmptyView()
        }
      }
    }
  }
}

private struct LogTextView: NSViewRepresentable {
  let text: String
  func makeNSView(context: Context) -> NSScrollView {
    let scroll = LogScrollView()
    scroll.hasVerticalScroller = true
    scroll.autohidesScrollers = true
    let view = NSTextView(frame: scroll.contentView.bounds)
    view.isEditable = false
    view.isSelectable = true
    view.usesFindBar = true
    view.textContainerInset = NSSize(width: 12, height: 8)
    view.textContainer?.lineFragmentPadding = 0
    view.font = .log
    view.textColor = .labelColor
    view.backgroundColor = .textBackgroundColor
    view.minSize = NSSize(width: 0, height: scroll.contentView.bounds.height)
    view.maxSize = NSSize(
      width: CGFloat.greatestFiniteMagnitude, height: CGFloat.greatestFiniteMagnitude)
    view.isVerticallyResizable = true
    view.isHorizontallyResizable = false
    view.autoresizingMask = [.width]
    view.textContainer?.widthTracksTextView = true
    view.textContainer?.containerSize = NSSize(
      width: scroll.contentView.bounds.width, height: CGFloat.greatestFiniteMagnitude)
    scroll.documentView = view
    return scroll
  }
  func updateNSView(_ scroll: NSScrollView, context: Context) {
    guard let view = scroll.documentView as? NSTextView, view.string != text else { return }
    view.string = text
    scroll.contentView.scroll(to: .zero)
    scroll.reflectScrolledClipView(scroll.contentView)
  }
}

extension NSFont {
  @MainActor fileprivate static let log = NSFont.monospacedSystemFont(
    ofSize: NSFont.systemFontSize, weight: .regular)
}
