import SwiftUI

struct HomeView: View {
  @ObservedObject var m: Workspace
  var issues: [Record] { m.attention }
  var message: String {
    let n = m.pending.count + issues.count
    if n == 0 {
      return m.services.isEmpty
        ? "Save and test a service. Client setup is optional." : "Everything is up to date."
    }
    if n == 1 { return "One thing needs your attention." }
    if n == 2 { return "Two things need your attention." }
    return "\(n) things need your attention."
  }
  var body: some View {
    Group {
      Heading(
        m.services.isEmpty && m.pending.isEmpty ? "Welcome to Link" : "Welcome back, " + m.user,
        message)
      if !m.pending.isEmpty || !issues.isEmpty {
        Cluster(title: "Needs attention") {
          ForEach(m.pending.prefix(4)) { r in
            if r.id != m.pending.first?.id { Divider().padding(.leading, 64) }
            let name = r.text("service")
            let art = serviceIcon(name)
            attention(
              art, name == "GitHub" ? "Review a GitHub request" : "Review a request for " + name,
              r.text("summary"), "Review", true,
              r.id == m.pending.first?.id ? "review-first" : "review-" + r.id
            ) {
              m.open(.review(r.id))
            }
          }
          if m.pending.count > 4 { Button("Show all requests") { m.go(.approvals) }.padding(12) }
          ForEach(issues) { item in
            if !m.pending.isEmpty || item.id != issues.first?.id { Divider().padding(.leading, 64) }
            let auth =
              item["auth"]["canRefresh"].flag
              && (item.loginNeeded || item["auth"]["pendingUntil"].present)
            let name = item.title
            let text = auth ? "Reconnect " + name : "Review " + name
            let note =
              auth
              ? (item["auth"]["pendingUntil"].present
                ? "Finish the sign-in in your browser."
                : "Your sign-in needs attention. \(name) tools are paused.")
              : "Check the tool changes and current access."
            attention(
              serviceIcon(item.text("integration")), text, note, auth ? "Sign in" : "Inspect",
              false, "attention-" + item.id
            ) {
              m.open(.service(item.id))
            }
          }
        }
      } else if m.services.isEmpty {
        if !m.paired {
          Button("Connect your first service") { m.beginSetup() }.buttonStyle(.borderedProminent)
            .controlSize(.large).controlID("start-setup")
        } else {
          Text("No services are visible to the paired profile.").foregroundStyle(.secondary)
        }
      } else {
        Cluster(title: "Latest update") {
          let item = m.events.first
          Jump(
            symbol: "checkmark.circle.fill", tint: .green,
            name: item.map(eventTitle) ?? "All clear",
            detail: item.map(eventSubtitle) ?? "View the activity for this workspace.", caption: ""
          ) { m.go(.activity) }
        }
      }
      if !m.setup.resumeAddress.isEmpty, let service = m.service(m.setup.resumeAddress),
        service["auth"].text("state") == "connected",
        let agent = m.agents.first(where: { $0.id == m.setup.agent })
      {
        Button("Finish connecting " + agent.title) { m.pick(agent) }.buttonStyle(.borderedProminent)
          .controlSize(.large).controlID("continue-setup")
      }
      Cluster(title: "What would you like to do?") {
        Jump(
          symbol: Page.connections.icon, tint: .blue, name: "Manage connections",
          detail: "Choose which services your agents can use.",
          caption: "\(m.services.count) " + (m.services.count == 1 ? "service" : "services")
        ) { m.go(.connections) }
        Divider().padding(.leading, 64)
        Jump(
          symbol: Page.skills.icon, tint: .purple, name: "Browse skills",
          detail: "Give agents reusable instructions.",
          caption: m.snapshot["skillsError"].present
            ? "Unavailable" : "\(m.skills.count) " + (m.skills.count == 1 ? "skill" : "skills")
        ) { m.go(.skills) }
        Divider().padding(.leading, 64)
        Jump(
          symbol: Page.activity.icon, tint: .teal, name: "Check recent activity",
          detail: "See what ran and who approved it.", caption: ""
        ) { m.go(.activity) }
      }
    }
  }
  func attention(
    _ art: (String, Color), _ title: String, _ detail: String, _ caption: String, _ primary: Bool,
    _ id: String, _ action: @escaping () -> Void
  ) -> some View {
    HStack(spacing: 14) {
      BadgeIcon(sf: art.0, tint: art.1)
      VStack(alignment: .leading, spacing: 4) {
        Text(title).font(.system(size: 14, weight: .semibold))
        Text(detail).foregroundStyle(.secondary).lineLimit(3)
      }
      Spacer()
      if primary {
        Button(caption, action: action).buttonStyle(.borderedProminent).controlSize(.large)
          .controlID(id)
      } else {
        Button(caption, action: action).buttonStyle(.bordered).controlSize(.large).controlID(id)
      }
    }.padding(.horizontal, 14).padding(.vertical, 14)

  }
}

struct SearchHitRow: View, Equatable {
  let m: Workspace
  let hit: SearchHit
  let active: Bool
  nonisolated static func == (a: Self, b: Self) -> Bool {
    a.m === b.m && a.hit.id == b.hit.id && a.hit.title == b.hit.title && a.hit.note == b.hit.note
      && a.hit.kind == b.hit.kind && a.hit.icon == b.hit.icon && a.hit.tint == b.hit.tint
      && a.active == b.active
  }
  var body: some View {
    Button {
      m.select(hit)
    } label: {
      HStack(spacing: 14) {
        BadgeIcon(sf: hit.icon, tint: hit.tint)
        VStack(alignment: .leading, spacing: 4) {
          Text(hit.title).font(.system(size: 14, weight: .semibold))
          Text(hit.note).foregroundStyle(.secondary).font(.system(size: 13))
        }
        Spacer()
        if !hit.kind.isEmpty { Text(hit.kind).foregroundStyle(.secondary) }
        Image(systemName: "chevron.right").foregroundStyle(.tertiary).font(.caption.bold())
      }.padding(.horizontal, 14).padding(.vertical, 13).contentShape(Rectangle())
    }.buttonStyle(.plain).selected(active)
  }
}

struct SearchResults: View {
  @ObservedObject var m: Workspace
  var body: some View {
    Cluster(title: "Results for “\(m.query)”") {
      if m.matches.isEmpty { Text("No matches. Try a service, tool or page name.").padding(16) }
      LazyVStack(spacing: 0) {
        ForEach(m.matches) { hit in
          SearchHitRow(m: m, hit: hit, active: m.selection == hit.id).equatable().id(hit.id)
        }
      }
      Button("Clear search") { m.query = "" }.buttonStyle(.link).padding(14)
    }
  }
}

struct SettingsView: View {
  @ObservedObject var m: Workspace
  var body: some View {
    Heading("Settings", "Workspace and display options on this computer.")
    Form {
      Section("Workspace") {
        Picker("Profile", selection: Binding(get: { m.target }, set: { m.switchTo($0) })) {
          Text("Personal").tag("local")
          ForEach(m.choices) { v in Text(v.title + " · " + v.text("profile")).tag(v.title) }
        }.disabled(m.busy)
        LabeledContent("Gateway", value: m.endpoint).textSelection(.enabled)
        if m.paired {
          LabeledContent("Member", value: m.user + " · " + m.accountRole + " · " + m.profileLine)
        }
        LabeledContent("Version", value: m.snapshot.text("version"))
        if !m.paired {
          Button("Add work access") { m.open(.panel(.pair)) }.controlID("pair-workspace")
          if !m.library["shared"].flag {
            ForEach(m.choices) { c in
              Button("Browse Personal + " + c.title) { m.browse(c.title) }.controlID(
                "browse-" + c.title
              ).disabled(m.busy)
            }
          }
        }
        if m.canAdmin { Button("Team administration") { m.openAdmin() }.controlID("open-admin") }
      }
      Section("Display") {
        Button("Artwork and font licenses") { m.open(.panel(.licenses)) }
        Picker("Appearance", selection: $m.theme) {
          ForEach(["System", "Light", "Dark"], id: \.self) { Text($0) }
        }
        Toggle(
          "Show technical details", isOn: Binding(get: { m.technical }, set: { m.setDetails($0) })
        ).disabled(m.busy)
      }
    }.formStyle(.grouped).frame(minHeight: 360)
    Facts(
      "Keyboard shortcuts",
      [
        ("Navigate", "1–7 · Arrows · Return · Esc"), ("Search", "⌘F · ⌘K · /"),
        ("Copy path", "⇧⌘C"),
        ("Access", "⌘P · 1–4 · Return"), ("Reload / refresh tools", "⌘R · ⇧⌘R"),
        (m.paired ? "Browser console" : "Developer Tools", "⌘J"),
      ])
  }
}

func eventTitle(_ r: Record) -> String {
  if r["title"].present { return r.text("title") }
  return r.text("appSlug") + " · " + titleForTool(r.text("tool"))
}
func eventSubtitle(_ r: Record) -> String {
  if r["note"].present { return r.text("note") }
  return "\(r.text("outcome")) · \(r["durationMs"].number) ms"
}
struct ActivityView: View {
  @ObservedObject var m: Workspace
  var body: some View {
    Cluster(title: "Recent activity") {
      if m.events.isEmpty {
        Text(
          m.paired
            ? "No updates in this session. Gateway history stays private." : "No recorded activity."
        ).padding(18)
      }
      LazyVStack(spacing: 0) {
        ForEach(m.events) { e in
          if e.id != m.events.first?.id { Divider().padding(.leading, 64) }
          let failed = e.text("outcome") == "failure"
          Jump(
            symbol: failed ? "exclamationmark.triangle" : "checkmark.circle",
            tint: failed ? .orange : .teal, name: eventTitle(e), detail: eventSubtitle(e),
            caption: shortTime(e.text("createdAt"))
          ) { m.open(.event(e.id)) }.selected(m.selection == e.id).id(e.id)
        }
      }
    }
  }
}
struct EventView: View {
  @ObservedObject var m: Workspace
  let id: String
  var body: some View {
    if let e = m.events.first(where: { $0.id == id }) {
      Heading(eventTitle(e), eventSubtitle(e))
      Facts(
        "Activity",
        [
          ("When", shortTime(e.text("createdAt"))), ("Tool", e.text("tool")),
          ("Outcome", e.text("outcome")), ("Failure", e.text("errorMessage")),
        ])
      if m.technical && e["inputJson"].present { CodeBlock(text: e.text("inputJson")) }
    } else {
      Text("This event is no longer available.")
    }
  }
}
