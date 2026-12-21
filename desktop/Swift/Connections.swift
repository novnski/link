import SwiftUI

struct ConnectionsView: View {
  @ObservedObject var m: Workspace
  var body: some View {
    Group {
      HStack {
        Heading("Your services", "Inspect tools, sign-in and agent access.")
        Spacer()
        if !m.paired || !m.services.isEmpty {
          Button {
            m.beginSetup()
          } label: {
            Label("Add connection", systemImage: "plus")
          }
          .buttonStyle(.borderedProminent).controlSize(.large).controlID("add-connection")
        }
      }
      Toggle("Needs attention", isOn: $m.onlyIssues).toggleStyle(.button).controlID(
        "needs-attention")
      Cluster(title: "Services") {
        let items = m.visible
        if items.isEmpty {
          Text(m.onlyIssues ? "No services need attention." : "No services yet.").padding(18)
        }
        LazyVStack(spacing: 0) {
          ForEach(items) { s in
            if s.id != items.first?.id { Divider().padding(.leading, 64) }
            let art = serviceIcon(s.text("integration"))
            HStack(spacing: 0) {
              Jump(symbol: art.0, tint: art.1, name: s.title, detail: m.brief(s), caption: s.status)
              {
                m.open(.service(s.id))
              }.controlID("service-" + s.id)
              Button {
                m.selection = s.id
                m.expanded = (m.expanded == s.id ? nil : s.id)
              } label: {
                Image(systemName: m.expanded == s.id ? "chevron.up" : "chevron.down").frame(
                  width: 22, height: 24)
              }
              .buttonStyle(.plain).accessibilityLabel("Expand " + s.title).help("Show tools inline")
              .controlID("expand-" + s.id)
              ServiceMenu(m: m, s: s).padding(.trailing, 10)
            }
            .contextMenu { ServiceActions(m: m, s: s) }
            .selected(m.selection == s.id).id(s.id)
            if m.expanded == s.id {
              ForEach(s["tools"].rows) { t in
                ToolRow(m: m, s: s, t: t).padding(.leading, 30).id(t.id)
              }
            }
          }
        }
      }
    }
  }
}

struct ServiceActions: View {
  @ObservedObject var m: Workspace
  let s: Record
  var body: some View {
    Button("Copy namespace") { m.copy(s.id) }
    if !m.paired && s["capabilities"]["access"].flag {
      Button("Default access…") { m.editAccess(s) }
    }
    if !m.paired && s["capabilities"]["refresh"].flag {
      Button("Refresh tools") { m.refreshTools(s) }
    }
    let auth = s["auth"]
    if auth["canRefresh"].flag {
      if auth["pendingUntil"].present {
        Button("Cancel sign-in") { m.renew(s, mode: "cancel") }
      } else {
        Button("Refresh token") { m.renew(s, mode: "auto") }
        Button("Sign in again") { m.renew(s, mode: "browser") }
      }
    }
  }
}
struct ServiceMenu: View {
  @ObservedObject var m: Workspace
  let s: Record
  var body: some View {
    Menu {
      ServiceActions(m: m, s: s)
    } label: {
      Image(systemName: "ellipsis.circle")
    }
    .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize().help("Actions for " + s.title)
    .accessibilityLabel("Actions for " + s.title)
  }
}

struct ServiceView: View {
  @ObservedObject var m: Workspace
  let id: String
  @State private var filter = ""
  var body: some View {
    if let s = m.service(id) {
      VStack(alignment: .leading, spacing: 21) {
        HStack {
          Heading(s.title, s.status + " · " + m.display)
          Spacer()
          ServiceMenu(m: m, s: s)
        }
        let auth = s["auth"]
        if auth["canRefresh"].flag && (s.needsAttention || auth["pendingUntil"].present) {
          let waiting = auth["pendingUntil"].present
          Button(waiting ? "Cancel sign-in" : "Sign in again") {
            m.renew(s, mode: waiting ? "cancel" : "browser")
          }
          .buttonStyle(.borderedProminent).controlSize(.large).controlID("reconnect")
        }
        if s.text("reviewState") == "quarantined" {
          Label(
            "This provider is quarantined. The operator needs to review it before use.",
            systemImage: "exclamationmark.triangle"
          ).foregroundStyle(.orange)
        }
        let tools = s["tools"].rows
        if tools.count > 12 {
          TextField("Filter this service", text: $filter).textFieldStyle(.roundedBorder)
        }
        Cluster(title: "Tool access") {
          let items =
            filter.isEmpty ? tools : tools.filter { $0.id.localizedCaseInsensitiveContains(filter) }
          if items.isEmpty {
            Text("No visible tools. Check sign-in, filters and access.").padding(16)
          }
          LazyVStack(spacing: 0) {
            ForEach(items) { t in
              if t.id != items.first?.id { Divider().padding(.leading, 64) }
              ToolRow(m: m, s: s, t: t).id(t.id)
            }
          }
        }
        if m.paired {
          Text("Access is managed by your team. Only permitted tools appear here.").foregroundStyle(
            .secondary)
        } else if s["capabilities"]["access"].flag {
          HStack {
            Text("Default access").font(.headline)
            Spacer()
            AccessPicker(m: m, target: s)
          }
          Text(
            "An explicit tool rule takes precedence over the service default. Inherit removes the selected override."
          ).foregroundStyle(.secondary)
        } else {
          Text("The app defines its own tool permissions.").foregroundStyle(.secondary)
        }
        HStack {
          if !m.paired && s["capabilities"]["refresh"].flag {
            Button {
              m.refreshTools(s)
            } label: {
              Label("Refresh tools", systemImage: "arrow.clockwise")
            }.controlID("refresh-tools")
          }
          Button("Manage agents") { m.go(.agents) }
          Button("Copy namespace") { m.copy(s.id) }
        }
        DisclosureGroup("Connection details") {
          Facts(
            "",
            [
              ("Address", s.id), ("Transport", s.text("transport").uppercased()),
              ("Scope", s.text("scope")), ("Account", s.text("account")),
              ("Sign-in", auth.text("state").replacingOccurrences(of: "_", with: " ")),
              ("Last refreshed", shortTime(auth.text("lastRefreshedAt"))),
              ("Last verified", shortTime(auth.text("lastVerifiedAt"))),
              ("Expires", shortTime(auth.text("expiresAt"))),
              ("Previous attempt", auth.text("lastFailure")),
            ])
        }
      }
    } else {
      Heading("Service unavailable", "Go back to check the current catalog.")
    }
  }
}

struct ToolRow: View {
  @ObservedObject var m: Workspace
  let s: Record, t: Record
  var body: some View {
    let read = t.text("kind") == "query"
    let name = t.text("name", String(t.id.split(separator: ".").last ?? ""))
    let changed = t["changed"].flag
    HStack {
      Button {
        m.inspect(t.id)
      } label: {
        HStack {
          Image(
            systemName: changed
              ? "exclamationmark.triangle" : read ? "magnifyingglass" : "square.and.pencil"
          ).frame(width: 35)
          VStack(alignment: .leading, spacing: 3) {
            Text(titleForTool(name)).font(.headline)
            Text(
              m.technical
                ? t.id
                : changed
                  ? "Definition changed · Review before use" : read ? "Read only" : "Makes a change"
            ).foregroundStyle(changed ? Color.orange : Color.secondary).lineLimit(2)
          }
          Spacer()
        }.contentShape(Rectangle())
      }.buttonStyle(.plain).controlID("inspect-" + t.id)
      if !m.paired && s["capabilities"]["access"].flag {
        AccessPicker(m: m, target: t)
      } else {
        Text(Access(t["policy"]).name).foregroundStyle(.secondary)
      }
    }.padding(13).selected(m.selection == t.id)
      .contextMenu {
        Button("Inspect tool") { m.inspect(t.id) }
        Button("Copy path") { m.copy(t.id) }
        Button("Open in Playground") {
          m.toolPath = t.id
          m.developer = .playground
          m.go(.developer)
        }
        if !m.paired && s["capabilities"]["access"].flag {
          Button("Edit access…") { m.editAccess(t) }
        }
      }
  }
}
struct AccessPicker: View {
  @ObservedObject var m: Workspace
  let target: Record
  var body: some View {
    HStack(spacing: 4) {
      if target["override"].present {
        Image(systemName: "circle.fill").font(.system(size: 6)).foregroundStyle(.secondary).help(
          "Explicit override")
      }
      Picker(
        "Access",
        selection: Binding(
          get: { Access(target["override"]) },
          set: { next in
            var candidate = RuleEdit(target)
            candidate.choice = next
            m.edit = candidate
          })
      ) {
        ForEach(Access.allCases) { a in Text(a.name).tag(a) }
      }.labelsHidden().frame(width: 150)
        .accessibilityLabel("Access for " + target.id)
        .help("Effective access · " + Access(target["policy"]).name)
    }
  }
}

struct PolicyView: View {
  @ObservedObject var m: Workspace
  var body: some View {
    if let item = m.edit {
      VStack(alignment: .leading, spacing: 18) {
        Heading("Edit access", item.id)
        if !m.error.isEmpty { Text(m.error).foregroundStyle(.orange) }
        Picker(
          "Policy",
          selection: Binding(get: { m.edit?.choice ?? item.choice }, set: { m.edit?.choice = $0 })
        ) {
          ForEach(Array(Access.allCases.enumerated()), id: \.element) { i, v in
            Text("\(i+1)   \(v.name)").tag(v)
          }
        }.pickerStyle(.radioGroup)
        Text("Inherit restores the service or provider rule. A tool override takes precedence.")
          .foregroundStyle(.secondary)
        if item.target["inherited"].present {
          Text("Inherited access · " + Access(item.target["inherited"]).name)
        }
        HStack {
          Spacer()
          Button("Cancel") { m.edit = nil }.keyboardShortcut(.cancelAction)
          Button("Save") { m.commit(item) }.keyboardShortcut(.defaultAction).disabled(m.busy)
            .controlID("save-policy")
        }
      }.padding(26).frame(width: 492)
    }
  }
}
struct InspectorView: View {
  @ObservedObject var m: Workspace
  let tool: Record
  var body: some View {
    VStack(alignment: .leading, spacing: 16) {
      Heading("Tool details", tool.text("path"))
      ScrollView {
        VStack(alignment: .leading, spacing: 14) {
          Text(tool.text("description")).textSelection(.enabled)
          CodeBlock(text: tool.pretty)
        }
      }
      HStack {
        Button("Copy details") { m.copy(tool.pretty) }
        Button("Copy path") { m.copy(tool.text("path")) }
        Spacer()
        Button("Open in Playground") {
          m.inspector = nil
          m.toolPath = tool.text("path")
          m.developer = .playground
          m.go(.developer)
        }
        Button("Done") { m.inspector = nil }.keyboardShortcut(.defaultAction)
      }
    }.padding(24).frame(minWidth: 570, idealWidth: 650, minHeight: 380, idealHeight: 510)
  }
}
