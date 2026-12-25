import SwiftUI

struct DeveloperView: View {
  @ObservedObject var m: Workspace
  var sections: [DeveloperSection] {
    m.paired ? [.playground, .health] : DeveloperSection.allCases
  }
  var body: some View {
    Heading("Developer Tools", "Inspect the current workspace and run tools with its permissions.")
    ViewThatFits(in: .horizontal) {
      chooser.labelsHidden().pickerStyle(.segmented).fixedSize(horizontal: true, vertical: false)
      chooser.pickerStyle(.menu)
    }.onAppear { if !sections.contains(m.developer) { m.developer = .playground } }
    if m.paired && m.developer != .playground {
      Facts(
        "Gateway",
        [
          ("Endpoint", m.endpoint), ("User", m.user), ("Profile", m.profileLine),
          ("Services", String(m.services.count)),
        ])
      Button("Open browser console") { m.openConsole() }
    } else {
      switch m.developer {
      case .playground: Playground(m: m)
      case .accounts: AppAccounts(m: m)
      case .health: Diagnostics(m: m)
      case .changes: ToolChanges(m: m)
      case .grants: Grants(m: m)
      }
    }
  }
  private var chooser: some View {
    Picker("View", selection: $m.developer) {
      ForEach(sections) { section in
        Text(section.rawValue + (section == .changes && m.foundChanges ? " •" : "")).tag(section)
      }
    }
  }
}

struct Playground: View {
  @ObservedObject var m: Workspace
  @State private var filter = ""
  private var tools: [Record] {
    let tools = m.desk["tools"].rows
    guard tools.count > 5 else { return tools }
    return tools.filter {
      filter.isEmpty || matchesTerms(filter, [$0.id, titleForTool($0.text("name"))])
        || $0.id == m.toolPath
    }
  }
  var body: some View {
    VStack(alignment: .leading, spacing: 16) {
      if m.desk["tools"].rows.count > 5 {
        ListSearch(prompt: "Search tools", text: $filter)
      }
      let options = tools
      HStack {
        Picker("Run", selection: $m.toolPath) {
          Text("JavaScript").tag("")
          ForEach(options.prefix(100)) { tool in Text(tool.id).tag(tool.id) }
          if !m.toolPath.isEmpty && !options.prefix(100).contains(where: { $0.id == m.toolPath }) {
            Text(m.toolPath).tag(m.toolPath)
          }
        }
        if !m.toolPath.isEmpty { Button("Inspect schema") { m.inspect(m.toolPath) } }
      }
      if options.count > 100 {
        Text("Showing the first 100 matches. Filter by path to narrow the list.").foregroundStyle(
          .secondary)
      }
      if m.toolPath.isEmpty {
        JSONEditor(title: "JavaScript", text: $m.code)
      } else {
        JSONEditor(title: "Input (JSON object)", text: $m.input)
      }
      HStack(spacing: 8) {
        Button("Run") { m.run() }.buttonStyle(.borderedProminent).disabled(m.busy)
          .controlID("playground-run")
        Button("Review pending") { m.open(.page(.approvals)) }
        Spacer()
        if !m.output.isEmpty { Button("Copy result") { m.copy(m.output) } }
      }.controlSize(.large)
      if m.output.isEmpty {
        Text("Run once. Reconnecting or refreshing will not repeat a request.").foregroundStyle(
          .secondary)
      } else {
        CodeBlock(text: m.output)
      }
    }
  }
}

struct AppAccounts: View {
  @ObservedObject var m: Workspace
  var body: some View {
    if m.desk["apps"].rows.isEmpty {
      Text("No deployed apps. Add a service or deploy an app with mlink apps.")
    } else {
      Picker(
        "App",
        selection: Binding(
          get: { m.appID },
          set: { name in
            if let item = m.desk["apps"].rows.first(where: { $0.text("slug") == name }) {
              m.chooseApp(item)
            }
          })
      ) {
        ForEach(m.desk["apps"].rows) { a in
          Text(a.title + " · " + a.text("slug")).tag(a.text("slug"))
        }
      }
      if let app = m.app {
        let req = app["requirements"].rows
        let accounts = m.desk["accounts"].rows
        Cluster(title: "Linked accounts") {
          VStack(alignment: .leading, spacing: 12) {
            if req.isEmpty {
              Text("No account requirements.")
            } else {
              Picker("Requirement", selection: $m.slot) {
                ForEach(req, id: \.requirementKey) { item in
                  Text(
                    item.text("scope") + " · " + item.text("name") + " · " + item.text("provider")
                  ).tag(item.requirementKey)
                }
              }
              if accounts.isEmpty {
                Text("No saved accounts. Add credentials with mlink accounts.").foregroundStyle(
                  .secondary)
              } else {
                Picker("Account", selection: $m.account) {
                  ForEach(accounts) { item in Text(item.title + " · " + item.id).tag(item.id) }
                }
                HStack {
                  Button("Link account") { m.linkAccount(true) }
                  Button("Unlink account") { m.linkAccount(false) }
                }.disabled(m.busy)
              }
              ForEach(app["links"].rows) { link in
                Text(
                  link.text("scope") + " · " + link.text("requirement") + " → "
                    + link.text("accountId")
                ).textSelection(.enabled)
              }
            }
          }.padding(16)
        }
        Cluster(title: "Deployments") {
          VStack(alignment: .leading, spacing: 12) {
            Text("Active · " + app.text("active", "None")).font(.body.monospaced()).textSelection(
              .enabled)
            let history = app["deployments"].rows
            if history.count > 1 {
              Picker("Restore", selection: $m.deployment) {
                ForEach(history.filter { $0.id != app.text("active") }) { version in
                  Text(shortTime(version.text("created")) + " · " + version.id).tag(version.id)
                }
              }
              Button("Roll back…") {
                let slug = m.appID
                let version = m.deployment
                m.decision = DecisionPrompt(
                  "Roll back \(slug)?", "Activate deployment " + version + ".", "Roll back",
                  destructive: true
                ) {
                  m.rollback(slug, to: version)
                }
              }.disabled(m.deployment.isEmpty || m.deployment == app.text("active") || m.busy)
            } else {
              Text("No earlier deployment.").foregroundStyle(.secondary)
            }
          }.padding(16)
        }
        DisclosureGroup("Requirements and deployment history") { CodeBlock(text: app.pretty) }
      }
      Cluster(title: "Saved accounts") {
        let accounts = m.desk["accounts"].rows
        if accounts.isEmpty { Text("No saved accounts.").padding(16) }
        ForEach(accounts) { account in
          LabeledContent(account.title, value: account.text("provider") + " · " + account.id)
            .padding(14).textSelection(.enabled)
        }
      }
    }
  }
}

struct Diagnostics: View {
  @ObservedObject var m: Workspace
  var body: some View {
    let health = m.desk["health"]
    Facts(
      "Gateway",
      [
        ("Endpoint", m.endpoint), ("Status", health.text("status")),
        ("Activity history", health["activityEnabled"].flag ? "Enabled" : "Disabled"),
        ("Gateway memory", String(format: "%.2f MiB", Double(m.memory) / 1024)),
      ])
    Cluster(title: "Services") {
      if health["servers"].rows.isEmpty { Text("No provider checks available.").padding(16) }
      ForEach(health["servers"].rows) { s in
        VStack(alignment: .leading, spacing: 6) {
          Text(s.id).font(.headline).textSelection(.enabled)
          Text(s.text("state")).foregroundStyle(.secondary)
          if s["lastSuccess"].present {
            Text(shortTime(s.text("lastSuccess")) + " · \(s["durationMs"].number) ms").font(
              .caption)
          }
        }.padding(14).frame(maxWidth: .infinity, alignment: .leading)
      }
    }
    Button("Refresh status") { m.loadDesk() }
    DisclosureGroup("Health and recent activity") { CodeBlock(text: health.pretty) }
  }
}

struct ToolChanges: View {
  @ObservedObject var m: Workspace
  var body: some View {
    let changes = m.desk["changes"].rows
    if changes.isEmpty { Text("No tool changes awaiting review.").foregroundStyle(.secondary) }
    ForEach(changes) { item in
      Heading(item.id, "Review the provider’s changes before applying a rule.")
      Cluster(title: "Previously approved") { CodeBlock(text: item["previous"].pretty) }
      Cluster(title: "Current definition") { CodeBlock(text: item["current"].pretty) }
      HStack {
        Button("Approve change") { m.edit = change(item, .approve) }
        Button("Block tool") { m.edit = change(item, .block) }
      }
    }
  }
  func change(_ item: Record, _ rule: Access) -> RuleEdit {
    var editor = RuleEdit(item)
    editor.choice = rule
    return editor
  }
}
struct Grants: View {
  @ObservedObject var m: Workspace
  var body: some View {
    Cluster(title: "Remembered approvals") {
      if m.desk["grants"].rows.isEmpty { Text("No remembered permissions.").padding(16) }
      ForEach(Array(m.desk["grants"].rows.enumerated()), id: \.offset) { _, v in
        LabeledContent(v.text("app") + " · " + v.text("tool"), value: v.text("scope")).padding(16)
      }
    }
    HStack {
      Button("Clear session") { clear("session") }
      Button("Clear all grants", role: .destructive) { clear("all") }
    }
  }
  func clear(_ which: String) {
    m.decision = DecisionPrompt(
      "Remove \(which) approvals?",
      "New calls may require review. This affects the gateway’s remembered permissions.", "Clear",
      destructive: true
    ) {
      m.perform("grants", ["clear": which]) { _ in m.loadDesk() }
    }
  }
}
