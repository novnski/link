import AppKit
import SwiftUI

private let toolBoundary = try? NSRegularExpression(pattern: "([a-z0-9])([A-Z])")
func titleForTool(_ value: String) -> String {
  let words =
    toolBoundary?.stringByReplacingMatches(
      in: value, range: NSRange(value.startIndex..., in: value), withTemplate: "$1 $2") ?? value
  let spaced =
    words
    .replacingOccurrences(of: "_", with: " ").replacingOccurrences(of: "-", with: " ")
  return spaced.prefix(1).uppercased() + spaced.dropFirst().lowercased()
}

extension Workspace {
  private func makeSearchIndex() -> [SearchHit] {
    var results: [SearchHit] = []
    func append(_ hit: SearchHit, _ more: String = "") {
      var hit = hit
      hit.searchText = "\(hit.kind) \(hit.title) \(hit.note) \(more)".lowercased()
      results.append(hit)
    }
    for r in pending {
      append(
        SearchHit(
          id: r.id, title: r.text("title"), note: r.text("summary"), kind: "Approval",
          icon: "checkmark.shield", tint: .orange, route: .review(r.id)))
    }
    var titles: [String: String] = [:]
    for s in services {
      let transport = s.text("transport")
      let serviceID = s.id
      let serviceName = s.title
      append(
        SearchHit(
          id: serviceID, title: serviceName, note: brief(s), kind: "Connection", icon: "link",
          tint: .blue, route: .service(serviceID)), serviceID + " " + transport)
      for t in s["tools"].rows {
        let path = t.id
        let name = t.text("name", path)
        let title = titles[name] ?? labelForTool(name)
        titles[name] = title
        append(
          SearchHit(
            id: path, title: title + " · " + serviceName, note: path, kind: "Tool",
            icon: "wrench.and.screwdriver", tint: .blue, route: .service(serviceID), tool: path),
          transport)
      }
    }
    for s in skills {
      append(
        SearchHit(
          id: s.id, title: s.skillTitle, note: s.text("description"), kind: "Skill",
          icon: Page.skills.icon, tint: .purple, route: .skill(s.id)), s.id)
    }
    for c in agents {
      append(
        SearchHit(
          id: "client:" + c.id, title: c.title, note: c.clientState, kind: "Client", icon: "cpu",
          tint: .blue, route: .agent(c.id)))
    }
    for p in Page.allCases {
      append(
        SearchHit(
          id: "page:" + p.rawValue, title: p.rawValue, note: "Open " + p.rawValue, kind: "Page",
          icon: p.icon, tint: .blue, route: .page(p)))
    }
    return results
  }
  func search() {
    let words = query.lowercased().split(whereSeparator: { $0.isWhitespace }).map(String.init)
    guard !words.isEmpty else {
      // Release the full catalog between searches. Only the last hits may be reused.
      searchIndex = []
      matches = []
      selection = ""
      return
    }
    // Extending every existing term can only narrow the last result set.
    // Backspace or a replacement term needs the full catalog again.
    let candidates: [SearchHit]
    if let (prior, list) = previousSearch, words.count >= prior.count,
      zip(words, prior).allSatisfy({ $0.hasPrefix($1) })
    {
      if prior == words {
        matches = list
        selection = list.first?.id ?? ""
        return
      }
      candidates = list
    } else {
      if searchIndex.isEmpty { searchIndex = makeSearchIndex() }
      candidates = searchIndex
    }
    matches = candidates.filter { hit in
      words.allSatisfy { hit.searchText.contains($0) }
    }
    previousSearch = (words, matches)
    selection = matches.first?.id ?? ""
  }
  func select(_ hit: SearchHit) {
    let path = hit.tool
    open(hit.route)
    if let path {
      selection = path
      inspect(path)
    }
  }
  func inspect(_ path: String) {
    selection = path
    read("describe", ["path": path]) { [weak self] value in
      guard self?.selection == path else { return }
      guard let item = value["items"].rows.first, item.text("path") == path else {
        self?.error = "Tool no longer available."
        return
      }
      self?.inspector = item
    }
  }
  func editAccess(_ target: Record) {
    guard !paired, online,
      let s = services.first(where: { $0.id == target.id || target.id.hasPrefix($0.id + ".") }),
      s["capabilities"]["access"].flag
    else { return }
    edit = RuleEdit(target)
  }
  func commit(_ value: RuleEdit) {
    guard !paired, online else { return }
    let old = value.target["override"].value
    perform("access", ["target": value.id, "expected": old, "action": value.choice.rawValue]) {
      [weak self] _ in
      self?.edit = nil
      self?.record("Access updated", value.id + " · " + value.choice.name)
      self?.status = "Access saved"
      if self?.page == .developer { self?.loadDesk() }
    }
  }
  func refreshTools(_ s: Record) {
    guard !paired, !busy else { return }
    connectionCheck = nil
    perform("refresh", ["address": s.id]) { [weak self] _ in self?.status = "Tools refreshed" }
  }
  func ask(_ r: Record, action: String = "accept", scope: String = "once") {
    guard !paired else { return }
    let fields: Any
    do {
      fields =
        action == "accept" && r.text("status") == "input-required"
        ? try object(input) : [String: Any]()
    } catch {
      self.error = error.localizedDescription
      return
    }
    let label =
      action == "cancel"
      ? "Cancel request"
      : action == "decline"
        ? "Decline request"
        : r.text("status") == "input-required"
          ? "Submit answer"
          : scope == "always"
            ? "Always allow" : scope == "session" ? "Allow for session" : "Allow once"
    let scopeNote =
      action != "accept"
      ? "This request will stop."
      : scope == "once"
        ? "This applies to this request only."
        : scope == "session"
          ? "Later calls in this profile can run until the session grant expires."
          : "Later calls in this profile can run until the grant is cleared or the deployment changes."
    decision = DecisionPrompt(
      "\(label)?", r.text("title") + "\n" + r.text("summary") + "\n" + scopeNote, label,
      destructive: action != "accept"
    ) { [weak self] in
      self?.decide(r, action: action, scope: scope, fields: fields)
    }
  }
  func decide(_ r: Record, action: String, scope: String, fields: Any) {
    guard !paired else { return }
    perform("decide", ["requestId": r.id, "action": action, "scope": scope, "content": fields]) {
      [weak self] reply in
      guard let self else { return }
      if ["unavailable", "busy"].contains(reply.text("status")) {
        error = "Already resolved or expired. Reload to continue."
        return
      }
      if action == "accept" && reply["failed"].flag {
        error = "The tool failed. Review activity before retrying."
        return
      }
      let event =
        action == "accept"
        ? (scope == "once" ? "Approved once" : "Approved · " + scope)
        : action == "decline" ? "Declined" : "Cancelled"
      record(event, r.text("summary"))
      go(.home)
    }
  }

  func chooseAgentGrant(_ agent: Record, kind: String, key: String, on: Bool) {
    guard !paired, agent["revision"].present else { return }
    let verb =
      kind == "skill"
      ? (on ? "Enable skill" : "Disable skill")
      : kind == "writes"
        ? (on ? "Allow changes" : "Make read only") : (on ? "Grant access" : "Remove access")
    let warning = kind == "writes" && on ? "\nSome tools can make changes without a prompt." : ""
    decision = DecisionPrompt(
      verb + "?", agent.title + " · " + key + warning, verb, destructive: !on
    ) { [weak self] in
      self?.perform(
        "agent",
        [
          "action": kind, "agent": agent.id, "key": key, "revision": agent.text("revision"),
          "add": on,
        ]
      ) { [weak self] _ in
        self?.record(verb, agent.title + " · " + key)
        self?.status = "Access saved"
      }
    }
  }
  func disconnect(_ agent: Record) {
    decision = DecisionPrompt(
      "Disconnect \(agent.title)?", "Remove only the Link entry managed on this computer.",
      "Disconnect", destructive: true
    ) { [weak self] in
      self?.perform("agent", ["action": "disconnect", "agent": agent.id]) { [weak self] _ in
        self?.go(.agents)
      }
    }
  }
  func beginSetup() {
    setup = Setup()
    open(.setup(1))
  }
  func discover(_ data: [String: Any], name: String) {
    perform("discover", data, reload: false) { [weak self] preview in
      guard let self else { return }
      setup.service = name
      setup.target = data
      setup.preview = preview
      open(.setup(data["address"] == nil ? 4 : 2))
      if data["address"] != nil, !setup.agent.isEmpty,
        let chosen = agents.first(where: { $0.id == self.setup.agent })
      {
        pick(chosen)
      }
    }
  }
  func pick(_ a: Record) {
    var body = setup.target
    body["agent"] = a.id
    body["preview"] = setup.preview.value
    perform("plan", body, reload: false) { [weak self] plan in
      self?.setup.agent = a.id
      self?.setup.agentName = a.title
      self?.setup.plan = plan
      self?.open(.setup(3))
    }
  }
  func connect() {
    var body = setup.target
    body["agent"] = setup.agent
    body["preview"] = setup.preview.value
    body["plan"] = setup.plan.value
    perform("connect", body) { [weak self] reply in
      guard let self else { return }
      if reply["needsSignIn"].flag {
        setup.resumeAddress = reply.text("address")
        setup.target = ["address": setup.resumeAddress]
        setup.preview = Record()
        go(.home)
        open(.service(setup.resumeAddress))
        status = "Sign in before connecting your client."
        return
      }
      guard reply["verified"].flag else {
        error = "Could not verify the client."
        return
      }
      setup.resumeAddress = ""
      record(
        "Configured " + setup.service,
        setup.agentName + " inspected " + reply.text("path") + " through Link.")
      go(.home)
    }
  }
  func object(_ text: String) throws -> [String: Any] {
    guard let data = text.data(using: .utf8),
      let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
    else { throw GatewayError("Invalid JSON. Enter an object.") }
    return obj
  }
  func loadDesk() {
    if paired {
      desk = Record(["tools": services.flatMap { $0["tools"].rows.map(\.value) }])
      return
    }
    read("desk") { [weak self] v in
      guard let self else { return }
      desk = v
      if self.app == nil, let first = v["apps"].rows.first { chooseApp(first) }
      if !toolPath.isEmpty && !v["tools"].rows.contains(where: { $0.id == self.toolPath }) {
        toolPath = ""
      }
    }
  }
  func chooseApp(_ item: Record) {
    appID = item.text("slug")
    slot = item["requirements"].rows.first?.requirementKey ?? ""
    account = desk["accounts"].rows.first?.id ?? ""
    deployment = item["deployments"].rows.first(where: { $0.id != item.text("active") })?.id ?? ""
  }
  func linkAccount(_ attach: Bool) {
    guard let app,
      let requirement = app["requirements"].rows.first(where: { $0.requirementKey == slot }),
      !account.isEmpty
    else {
      error = "Select an account and requirement."
      return
    }
    perform(
      attach ? "link" : "unlink",
      [
        "app": appID, "scope": requirement.text("scope"), "requirement": requirement.text("name"),
        "account": account,
      ]
    ) { [weak self] _ in self?.loadDesk() }
  }
  func rollback(_ slug: String, to version: String) {
    perform("rollback", ["slug": slug, "deployment": version]) { [weak self] _ in self?.loadDesk() }
  }
  func run() {
    let op: String
    let body: [String: Any]
    if toolPath.isEmpty {
      op = "execute"
      body = ["code": code]
    } else {
      do {
        op = "call"
        body = ["calls": ["path": toolPath, "input": try object(input)]]
      } catch {
        self.error = error.localizedDescription
        return
      }
    }
    perform(op, body) { [weak self] v in
      let text = v.pretty
      self?.output =
        String(text.prefix(32_000))
        + (text.count > 32_000 ? "\n… Output limited to 32,000 characters." : "")
      self?.status =
        v["requestId"].present
        ? "Paused. Choose Review pending to respond."
        : v["execution"]["ok"].present && !v["execution"]["ok"].flag
          ? "Tool failed. Review the result." : "Finished. Reload will not repeat the request."
    }
  }
}
