import AppKit
import SwiftUI

enum Page: String, CaseIterable, Hashable {
  case home = "Home"
  case connections = "Connections"
  case skills = "Skills"
  case agents = "Clients"
  case approvals = "Approvals"
  case activity = "Activity"
  case settings = "Settings"
  case developer = "Developer Tools"
  var icon: String {
    switch self {
    case .home: return "house"
    case .connections: return "powerplug"
    case .skills: return "square.3.layers.3d"
    case .agents: return "display"
    case .approvals: return "checkmark.shield"
    case .activity: return "waveform.path.ecg"
    case .settings: return "slider.horizontal.3"
    case .developer: return "terminal"
    }
  }
}

enum LibraryPanel: Hashable {
  case manual, guides
  case activity(Int)
  case icon(String)
  case newSkill, pair
  case probe(String)
  case access(String)
  case licenses, administration
  case sharedCopy(String)
  case together(String)
}
enum Route: Hashable {
  case page(Page)
  case service(String)
  case review(String)
  case skill(String)
  case agent(String)
  case event(String)
  case setup(Int)
  case panel(LibraryPanel)
  var page: Page {
    switch self {
    case .page(let p): return p
    case .service, .setup: return .connections
    case .review: return .approvals
    case .skill: return .skills
    case .agent: return .agents
    case .event: return .activity
    case .panel(.manual), .panel(.guides), .panel(.activity): return .agents
    case .panel(.icon), .panel(.probe), .panel(.access), .panel(.together): return .connections
    case .panel(.newSkill), .panel(.sharedCopy): return .skills
    case .panel(.pair), .panel(.licenses), .panel(.administration): return .settings
    }
  }
}
struct PairingInput {
  var name = "", url = "", device = "", caFile = "", code = ""
}
struct Setup {
  var name = "", endpoint = "", agent = "", service = "", agentName = "", resumeAddress = ""
  var target: [String: Any] = [:]
  var preview = Record(), plan = Record(), saved = Record()
}

struct SearchHit: Identifiable {
  let id: String, title: String, note: String, kind: String, icon: String
  let tint: Color
  let route: Route
  var tool: String?
  var searchText = ""
}

enum DeveloperSection: String, CaseIterable, Identifiable {
  case playground = "Playground"
  case accounts = "Apps & accounts"
  case health = "Health"
  case changes = "Tool changes"
  case grants = "Grants"
  var id: String { rawValue }
}

@MainActor
final class Workspace: ObservableObject {
  @Published var route: Route = .page(.connections)
  @Published var localFilter = ""
  @Published var toolFilter = ""
  @Published var iconQuery = ""
  @Published var result = Record()
  @Published var copySource = Record()
  @Published var pairedCatalog = Record()
  @Published var draftName = ""
  @Published var draftDescription = ""
  @Published var draftInstructions = ""
  @Published var admin = Record()
  var library: Record { snapshot["library"] }
  var canPublish: Bool { library["publish"].flag }
  var canAdmin: Bool { library["admin"].flag }
  var showsCatalog: Bool {
    if !online || loading || services.isEmpty { return false }
    switch route {
    case .page(.connections), .service: return true
    default: return false
    }
  }
  var inspecting: String? {
    if case .service(let address) = route { return address }
    return nil
  }
  var highlighted: Record? {
    if let address = inspecting, let s = service(address) { return s }
    let items = visible
    if let s = items.first(where: { $0.id == selection || selection.hasPrefix($0.id + ".") }) {
      return s
    }
    return items.first
  }

  @Published var target: String
  @Published var snapshot = Record()
  @Published var choices: [Record] = []
  @Published var services: [Record] = []
  @Published var pending: [Record] = []
  @Published var skills: [Record] = []
  @Published var agents: [Record] = []
  @Published var events: [Record] = []
  @Published var online = false
  @Published var loading = true
  @Published var busy = false
  @Published var status = ""
  @Published var error = ""
  @Published var query = "" {
    didSet {
      if query != oldValue {
        if !query.isEmpty { status = "" }
        search()
      }
    }
  }
  @Published var matches: [SearchHit] = []
  @Published var focusSearch = false
  @Published var onlyIssues = false
  @Published var technical = false
  @Published var selection = ""
  @Published var expanded: String?
  @Published var inspector: Record?
  @Published var edit: RuleEdit?
  @Published var decision: DecisionPrompt?
  @Published var setup = Setup()
  @Published var pairing = PairingInput()
  @Published var detail = Record()
  @Published var input = "{}"
  @Published var developer = DeveloperSection.playground
  @Published var desk = Record()
  @Published var appID = ""
  @Published var account = ""
  @Published var slot = ""
  @Published var deployment = ""
  @Published var toolPath = ""
  @Published var code = "return await tools.search({query: 'list'})"
  @Published var output = ""
  @Published var foundChanges = false
  @Published var theme = UserDefaults.standard.string(forKey: "Link.appearance") ?? "System" {
    didSet { UserDefaults.standard.set(theme, forKey: "Link.appearance") }
  }
  private struct Location {
    let route: Route
    let query, selection: String
    let expanded: String?
    let onlyIssues: Bool
  }
  private var history: [Location] = []
  private var epoch = 0
  private var revision = 0
  private var checking = false
  private var reads: [String: Task<Void, Never>] = [:]
  var reading: Bool { !reads.isEmpty }
  private var updates: [Record] = []
  private var awaiting: String?
  var searchIndex: [SearchHit] = []
  var previousSearch: ([String], [SearchHit])?
  private(set) var attention: [Record] = []
  var memory = 0
  var started = false
  var monitor: Any?
  var clipboard = NSPasteboard.general
  var paired: Bool { target != "local" }
  var display: String { paired ? target : "Personal" }
  var user: String { snapshot.text("user", paired ? "Paired device" : "Local user") }
  var page: Page { route.page }
  var accountRole: String {
    paired ? snapshot["identity"].text("role", "Member").capitalized : "Local profile"
  }
  var visible: [Record] {
    let rows = onlyIssues ? attention : services
    let terms = localFilter.lowercased().split(whereSeparator: { $0.isWhitespace }).map(String.init)
    guard !terms.isEmpty else { return rows }
    return rows.filter { s in
      let label = ([s.title, s.id, s.providerIdentity, s.text("host")] + s["tools"].rows.map(\.id))
        .joined(separator: " ").lowercased()
      return terms.allSatisfy { label.contains($0) }
    }
  }
  var connected: [Record] { agents.filter { $0["active"].flag } }
  var searching: Bool { !query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
  var endpoint: String { snapshot.text("endpoint") }
  var app: Record? { desk["apps"].rows.first { $0.text("slug") == appID } }
  var routeID: String { searching ? "Search" : String(describing: route) }
  var profileLine: String {
    if !paired { return "This computer" }
    let id = snapshot["identity"]
    return [id.text("profile"), String(id.text("workspace").suffix(6))].filter { !$0.isEmpty }
      .joined(separator: " · ")
  }
  init() {
    target = ProcessInfo.processInfo.environment["LINK_DESKTOP_REMOTE"] ?? "local"
    if CommandLine.arguments.contains("--workspace") { route = .page(.developer) }
  }
  func service(_ address: String) -> Record? { services.first { $0.id == address } }
  func granted(_ address: String) -> [Record] {
    connected.filter { $0["services"].strings.contains(address) }
  }
  func brief(_ service: Record) -> String {
    let n = service["toolCount"].number
    let count = granted(service.id).count
    if technical { return service.id + " · " + service.text("transport").uppercased() }
    return "\(n) tool\(n==1 ? "":"s") · \(count) agent\(count==1 ? "":"s")"
  }
  func go(_ page: Page) {
    history.removeAll()
    localFilter = ""
    show(.page(page))
  }
  func open(_ next: Route) {
    if route != next {
      if history.count >= 32 { history.removeFirst() }
      history.append(
        Location(
          route: route, query: query, selection: selection, expanded: expanded,
          onlyIssues: onlyIssues))
    }
    show(next)
  }
  func back() {
    if edit != nil {
      edit = nil
      return
    }
    if inspector != nil {
      inspector = nil
      return
    }
    if searching || focusSearch {
      query = ""
      focusSearch = false
      return
    }
    if route == .page(.connections), let expanded {
      selection = expanded
      self.expanded = nil
      return
    }
    if route == .page(.connections) && onlyIssues {
      onlyIssues = false
      return
    }
    guard let previous = history.popLast() else {
      go(.connections)
      return
    }
    show(previous.route)
    onlyIssues = previous.onlyIssues
    expanded = previous.expanded
    query = previous.query
    selection = previous.selection
    focusSearch = searching
  }
  func filterConnections() {
    if inspecting != nil {
      let issues = onlyIssues
      history.removeAll()
      show(.page(.connections))
      onlyIssues = issues
    }
    expanded = nil
    selection = visible.first?.id ?? ""
  }
  private func show(_ next: Route) {
    cancelReads()
    if route == .panel(.pair) || next == .panel(.pair) { pairing = PairingInput() }
    if case .panel(.together) = next {} else { pairedCatalog = Record() }
    if case .panel(.sharedCopy) = next {} else { copySource = Record() }
    query = ""
    focusSearch = false
    if case .service = next {} else { onlyIssues = false }
    toolFilter = ""
    iconQuery = ""
    detail = Record()
    expanded = nil
    selection = ""
    error = ""
    status = ""
    input = "{}"
    route = next
    switch next {
    case .page(.developer): loadDesk()
    case .service(let address): selection = address
    case .skill(let key):
      guard let skill = skills.first(where: { $0.id == key }) else { return }
      read("skills", ["key": key, "revision": skill.text("revision")]) { [weak self] v in
        guard let self,
          skills.contains(where: {
            $0.id == key && $0.text("revision") == skill.text("revision")
          })
        else { return }
        detail = v
      }
    default: break
    }
  }
  func clear() {
    cancelReads()
    snapshot = Record()
    admin = Record()
    result = Record()
    copySource = Record()
    pairedCatalog = Record()
    pairing = PairingInput()
    localFilter = ""
    toolFilter = ""
    iconQuery = ""
    draftName = ""
    draftDescription = ""
    draftInstructions = ""
    services = []
    agents = []
    skills = []
    pending = []
    updates = []
    events = []
    matches = []
    searchIndex = []
    previousSearch = nil
    attention = []
    memory = 0
    detail = Record()
    desk = Record()
    output = ""
    input = "{}"
    toolPath = ""
    appID = ""
    slot = ""
    deployment = ""
    account = ""
    edit = nil
    inspector = nil
    decision = nil
    selection = ""
    expanded = nil
    setup = Setup()
    query = ""
    awaiting = nil
    code = "return await tools.search({query: 'list'})"
    history = []
    technical = false
    foundChanges = false
    status = ""
  }
  func browse(_ alias: String) {
    guard online, !paired, !library["shared"].flag else { return }
    let current = route
    read("browse", ["remote": alias]) { [weak self] catalog in
      guard let self, route == current, online, !paired, !library["shared"].flag,
        catalog.text("remote") == alias
      else { return }
      pairedCatalog = catalog
      open(.panel(.together(alias)))
    }
  }

  func switchTo(_ newTarget: String, inspect: Route? = nil, expected: Record = Record()) {
    guard !busy else { return }
    epoch += 1
    checking = false
    online = false
    clear()
    target = newTarget
    route = .page(.connections)
    loading = true
    error = ""
    let context = epoch
    Task {
      await reload()
      guard let inspect, epoch == context, online, target == newTarget, route == .page(.connections)
      else { return }
      let identity = snapshot["identity"]
      guard
        ["workspace", "deviceId", "profile", "subject"].allSatisfy({
          !expected.text($0).isEmpty && expected.text($0) == identity.text($0)
        })
      else {
        error = "The workspace changed. Select the item again."
        return
      }
      switch inspect {
      case .service(let address) where service(address) != nil: open(inspect)
      case .skill(let key) where skills.contains(where: { $0.id == key }):
        go(.skills)
        open(inspect)
      default: error = "This item is no longer available."
      }
    }
  }
  func start() async {
    guard !started else { return }
    started = true
    installKeys()
    await reload()
    if page == .developer { loadDesk() }
    while !Task.isCancelled {
      do { try await Task.sleep(nanoseconds: paired ? 5_000_000_000 : 3_000_000_000) } catch {
        return
      }
      if !busy { await reload(silent: true) }
    }
  }
  func refresh() {
    guard !busy else { return }
    Task {
      await reload()
      if page == .developer { loadDesk() }
    }
  }
  func reload(silent: Bool = false) async {
    if checking && silent { return }
    checking = true
    revision += 1
    let tick = revision
    let context = epoch
    defer {
      if tick == revision {
        if loading { loading = false }
        checking = false
      }
    }
    do {
      let reply = try await Gateway(target: target).send(
        "home", ["ifCurrent": snapshot.text("revision")])
      guard epoch == context, tick == revision else { return }
      if !silent || !online { error = "" }
      if !online { online = true }
      memory = reply["memory"].number
      if !reply["unchanged"].flag { accept(reply) }
    } catch {
      guard epoch == context, tick == revision, !Task.isCancelled else { return }
      online = false
      pairedCatalog = Record()
      if paired {
        clear()
        route = .page(.connections)
      }
      self.error = error.localizedDescription
      if let local = try? Gateway(target: "local"), let list = try? await local.send("workspaces"),
        context == epoch
      {
        choices = list.rows
      }
    }
  }
  private func accept(_ data: Record) {
    snapshot = data
    if !canAdmin { admin = Record() }
    choices = data["workspaces"].rows
    technical = data["technical"].flag
    pending = data["pending"].rows
    services = data["services"].rows
    skills = data["skills"].rows
    agents = data["agents"].rows
    attention = services.filter(\.needsAttention)
    foundChanges = services.contains { $0["tools"].rows.contains { $0["changed"].flag } }
    if let address = awaiting, let item = service(address),
      item["auth"]["state"].string == "connected"
    {
      awaiting = nil
      record("Reconnected " + item.title, "The gateway confirmed sign-in.")
      if route == .service(address) {
        if !setup.resumeAddress.isEmpty { go(.home) } else { status = "Reconnected " + item.title }
      }
    }
    events = updates + data["activity"].rows
    searchIndex = []
    previousSearch = nil
    if searching { search() }
    if case .skill(let key) = route, detail["revision"].present,
      !skills.contains(where: { $0.id == key && $0.text("revision") == detail.text("revision") })
    {
      detail = Record()
      self.error = "This skill changed. Open it again to see the latest version."
    }
    if case .review(let id) = route, !pending.contains(where: { $0.id == id }) { decision = nil }
  }
  private func cancelReads() {
    for task in reads.values { task.cancel() }
    reads.removeAll()
  }

  // Reads can overlap a home refresh or a write. Only the latest request
  // for an operation on the current screen may update its details.
  func read(
    _ op: String, _ body: [String: Any] = [:], done: @escaping (Record) -> Void
  ) {
    let context = epoch
    let screen = route
    let workspace = target
    reads[op]?.cancel()
    reads[op] = Task { [weak self] in
      defer {
        if !Task.isCancelled { self?.reads[op] = nil }
      }
      do {
        let reply = try await Gateway(target: workspace).send(op, body)
        guard let self, !Task.isCancelled, context == epoch, route == screen else { return }
        done(reply)
      } catch {
        guard let self, !Task.isCancelled, context == epoch, route == screen else { return }
        self.error = error.localizedDescription
      }
    }
  }

  func perform(
    _ op: String, _ body: [String: Any] = [:], reload: Bool = true,
    done: @escaping (Record) -> Void = { _ in }
  ) {
    guard !busy else { return }
    busy = true
    error = ""
    status = ""
    revision += 1
    checking = false
    let context = epoch
    Task {
      do {
        let reply = try await Gateway(target: target).send(op, body)
        guard epoch == context else { return }
        if reload { await self.reload() }
        guard epoch == context else { return }
        busy = false
        if reload && !online { return }
        done(reply)
      } catch {
        guard epoch == context else { return }
        busy = false
        self.error = error.localizedDescription
        if paired { await self.reload(silent: true) }
      }
    }
  }
  func record(_ title: String, _ note: String) {
    let item = Record([
      "id": "event-\(UUID().uuidString)", "title": title, "note": note,
      "createdAt": ISO8601DateFormatter().string(from: Date()),
    ])
    updates.insert(item, at: 0)
    updates = Array(updates.prefix(50))
    events = updates + snapshot["activity"].rows
  }
  func copy(_ text: String) {
    let paste = clipboard
    paste.clearContents()
    status = paste.setString(text, forType: .string) ? "Copied" : "Could not copy"
  }
  func setDetails(_ on: Bool) { perform("appearance", ["technical": on]) }
  func renew(_ item: Record, mode: String) {
    perform("auth", ["address": item.id, "mode": mode]) { [weak self] reply in
      guard let self else { return }
      if mode == "cancel" {
        awaiting = nil
        status = "Sign-in cancelled"
      } else if reply["pending"].flag {
        awaiting = item.id
        status = "Continue in your browser."
      } else if reply.text("state") == "connected" {
        record("Reconnected " + item.title, "Sign-in confirmed.")
        status = "Connection updated"
      } else {
        status = "Check the provider’s current sign-in status."
      }
    }
  }
}
