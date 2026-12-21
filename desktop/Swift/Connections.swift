import SwiftUI

struct CatalogSplit: View {
  @ObservedObject var m: Workspace
  var body: some View {
    VStack(spacing: 0) {
      if !m.error.isEmpty || !m.status.isEmpty || m.busy {
        HStack(spacing: 9) {
          if m.busy { ProgressView().controlSize(.small) }
          if !m.error.isEmpty {
            Label(m.error, systemImage: "exclamationmark.triangle").foregroundStyle(.orange)
              .textSelection(.enabled)
          } else if !m.status.isEmpty {
            Text(m.status).foregroundStyle(.secondary)
          }
          Spacer()
        }.font(.callout).padding(10).background(.primary.opacity(0.035))
        Divider()
      }
      GeometryReader { g in
        if g.size.width < 620 {
          if m.inspecting != nil { inspector } else { ConnectionsView(m: m) }
        } else {
          HSplitView {
            let rail = min(310, max(218, (g.size.width * 0.30).rounded(.down)))
            ConnectionsView(m: m).frame(minWidth: 204, idealWidth: rail, maxWidth: rail)
            inspector.frame(minWidth: 380, maxWidth: .infinity)
          }
        }
      }
    }
  }
  @ViewBuilder private var inspector: some View {
    if let s = m.highlighted {
      ScrollViewReader { proxy in
        ScrollView {
          ServiceView(m: m, id: s.id).equatable()
            .frame(maxWidth: 650, alignment: .leading).padding(.horizontal, 22).padding(
              .vertical, 27
            )
            .frame(maxWidth: .infinity, alignment: .top)
        }.id(s.id)
          .onChange(of: m.selection) { v in
            if !m.searching && v.hasPrefix(s.id + ".") { proxy.scrollTo(v, anchor: .center) }
          }
      }
    } else {
      VStack(spacing: 12) {
        Text("No matching connections").font(.headline)
        Button("Clear filters") {
          m.localFilter = ""
          m.onlyIssues = false
        }
      }.frame(maxWidth: .infinity, maxHeight: .infinity)
    }
  }
}
struct ConnectionsView: View {
  @ObservedObject var m: Workspace
  var body: some View {
    VStack(alignment: .leading, spacing: 11) {
      HStack(spacing: 10) {
        HStack(spacing: 6) {
          Image(systemName: "magnifyingglass").foregroundStyle(.secondary)
          TextField("Search connections", text: $m.localFilter).textFieldStyle(.plain)
            .onChange(of: m.localFilter) { _ in
              if m.inspecting != nil { m.back() }
              m.selection = m.visible.first?.id ?? ""
            }
          if !m.localFilter.isEmpty {
            Button {
              m.localFilter = ""
            } label: {
              Image(systemName: "xmark.circle.fill")
            }.buttonStyle(.plain).accessibilityLabel("Clear search")
          }
        }.padding(8).background(.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 8))
          .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.primary.opacity(0.10)))
        Button {
          if m.inspecting != nil { m.back() }
          m.onlyIssues.toggle()
          m.expanded = nil
          m.selection = m.visible.first?.id ?? ""
        } label: {
          Image(
            systemName: m.onlyIssues
              ? "line.3.horizontal.decrease.circle.fill" : "line.3.horizontal.decrease"
          )
          .frame(width: 26, height: 27)
        }.buttonStyle(.plain).help("Needs attention").accessibilityLabel("Needs attention")
          .controlID("needs-attention")
      }.padding(.horizontal, 14).padding(.top, 15)
      ScrollViewReader { proxy in
        ScrollView {
          let items = m.visible
          let current = m.highlighted?.id
          LazyVStack(alignment: .leading, spacing: 0) {
            Text(
              m.paired ? "From " + m.display : m.library["shared"].flag ? "Workspace" : "Personal"
            )
            .font(.system(size: 12, weight: .medium)).foregroundStyle(.secondary).padding(
              .horizontal, 8
            ).frame(minHeight: 28)
            if items.isEmpty { Text("No matches").foregroundStyle(.secondary).padding(12) }
            ForEach(items) { s in
              CatalogRow(m: m, service: s, active: current == s.id).equatable().id(s.id)
            }
          }.padding(.leading, 11).padding(.trailing, 10)
        }.onChange(of: m.selection) { id in
          if m.inspecting == nil && !m.searching && !id.isEmpty { proxy.scrollTo(id) }
        }
      }
      HStack {
        Text("\(m.visible.count) connection\(m.visible.count == 1 ? "" : "s")")
        Spacer()
        Button {
          m.refresh()
        } label: {
          Image(systemName: "arrow.clockwise")
        }.buttonStyle(.plain).help("Check access").accessibilityLabel("Check access")
      }.font(.caption).foregroundStyle(.secondary).padding(.horizontal, 17).padding(.bottom, 12)
    }.frame(maxHeight: .infinity, alignment: .top)
  }
}
/// An unrelated keypress or status update should not rebuild a row.
struct CatalogRow: View, Equatable {
  @Environment(\.colorScheme) private var scheme
  private var warningInk: Color {
    scheme == .dark ? .orange : Color(red: 0.55, green: 0.27, blue: 0)
  }
  let m: Workspace
  let service: Record, active: Bool
  private let expanded: Bool, selection: String, revision: String
  init(m: Workspace, service: Record, active: Bool) {
    self.m = m
    self.service = service
    self.active = active
    expanded = m.expanded == service.id
    selection = expanded ? m.selection : ""
    revision = m.snapshot.text("revision")
  }
  nonisolated static func == (a: Self, b: Self) -> Bool {
    a.m === b.m && a.revision == b.revision && a.service.id == b.service.id && a.active == b.active
      && a.expanded == b.expanded && a.selection == b.selection
  }
  var body: some View {
    let s = service
    VStack(alignment: .leading, spacing: 0) {
      HStack(spacing: 3) {
        Button {
          if m.inspecting != s.id { m.open(.service(s.id)) }
          m.selection = s.id
        } label: {
          HStack(spacing: 10) {
            ProductMark(id: s.mark, size: 31)
            VStack(alignment: .leading, spacing: 3) {
              Text(s.title).font(.custom("Geist", size: 13).weight(.medium)).lineLimit(1)
              Text(s.loginNeeded ? s.connectionState : s.providerIdentity).font(
                .custom("Geist", size: 12)
              )
              .foregroundStyle(s.loginNeeded ? warningInk : Color.secondary).lineLimit(1)
            }
            Spacer(minLength: 2)
          }.contentShape(Rectangle())
        }.buttonStyle(.plain).help(s.title + " · " + s.providerIdentity).controlID(
          "service-" + s.id
        )
        .accessibilityLabel(s.title + " · " + s.connectionState)
        Button {
          m.selection = s.id
          m.expanded = m.expanded == s.id ? nil : s.id
        } label: {
          Image(
            systemName: expanded
              ? "chevron.up" : s.needsAttention ? "exclamationmark.circle" : "checkmark.circle"
          )
          .foregroundStyle(s.needsAttention ? Color.orange : Color.secondary).frame(
            width: 21, height: 26)
        }.buttonStyle(.plain).accessibilityLabel("Expand " + s.title).help("Show tools inline")
          .controlID("expand-" + s.id)
      }.padding(.horizontal, 10).padding(.vertical, 11)
        .background(.primary.opacity(active ? 0.08 : 0), in: RoundedRectangle(cornerRadius: 8))
        .contextMenu { ServiceActions(m: m, s: s) }
      if expanded {
        ForEach(s["tools"].rows) { t in
          Button {
            m.selection = t.id
            m.inspect(t.id)
          } label: {
            HStack(spacing: 8) {
              Image(systemName: "wrench").font(.caption)
              Text(titleForTool(t.text("name"))).lineLimit(1)
              Spacer()
            }
            .padding(.leading, 27).padding(.vertical, 7).contentShape(Rectangle())
          }.buttonStyle(.plain).selected(selection == t.id).id(t.id)
            .contextMenu {
              Button("Copy path") { m.copy(t.id) }
              if !m.paired && s["capabilities"]["access"].flag {
                Button("Edit access…") { m.editAccess(t) }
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

struct ServiceView: View, Equatable {
  let m: Workspace
  let id: String
  private let revision: String, selection: String, filter: String
  private let technical: Bool, busy: Bool
  init(m: Workspace, id: String) {
    self.m = m
    self.id = id
    revision = m.snapshot.text("revision")
    selection = m.selection.hasPrefix(id + ".") ? m.selection : ""
    filter = m.toolFilter
    technical = m.technical
    busy = m.busy
  }
  nonisolated static func == (a: Self, b: Self) -> Bool {
    a.m === b.m && a.id == b.id && a.revision == b.revision && a.selection == b.selection
      && a.filter == b.filter && a.technical == b.technical && a.busy == b.busy
  }
  var body: some View {
    if let s = m.service(id) {
      VStack(alignment: .leading, spacing: 15) {
        HStack(spacing: 14) {
          ProductMark(id: s.mark, size: 47)
          VStack(alignment: .leading, spacing: 3) {
            Text(s.title).font(.custom("Geist", size: 22).weight(.semibold)).tracking(-0.6)
              .accessibilityAddTraits(.isHeader)
            Text(
              m.paired
                ? "From " + m.display
                : m.library["shared"].flag ? "Workspace service" : "Personal · Only you"
            )
            .font(.callout).foregroundStyle(.secondary)
          }
          Spacer()
          ServiceMenu(m: m, s: s)
        }.frame(minHeight: 54, alignment: .top)
        VStack(spacing: 0) {
          info("Runs as", s.providerIdentity)
          info(
            "Access",
            s.text("accountMode") == "shared"
              ? "Company account"
              : s.text("accountMode") == "individual"
                ? "Individual sign-in" : m.paired ? m.profileLine : "Personal")
          HStack {
            Text("Status").foregroundStyle(.secondary)
            Spacer()
            Circle().fill(s.connectionState == "Ready" ? Color.green : Color.orange).frame(
              width: 7, height: 7)
            Text(s.connectionState)
          }.frame(minHeight: 39.5)
          Divider()
          info(
            "Added by", s.text("addedBy") == "local" && !m.paired ? "You · " + m.user : s.creator)
        }
        let auth = s["auth"]
        if auth["canRefresh"].flag && (s.loginNeeded || auth["pendingUntil"].present) {
          let waiting = auth["pendingUntil"].present
          Button(waiting ? "Cancel sign-in" : "Sign in again") {
            m.renew(s, mode: waiting ? "cancel" : "browser")
          }
          .buttonStyle(.borderedProminent).controlSize(.large).controlID("reconnect")
        }
        if s.text("reviewState") == "quarantined" {
          Label(
            "Review this isolated provider before using it.",
            systemImage: "exclamationmark.triangle"
          ).foregroundStyle(.orange)
        }
        HStack(spacing: 8) { primaryActions(s) }.buttonStyle(QuietAction())
        VStack(alignment: .leading, spacing: 11) {
          HStack {
            Text("Tool permissions").font(.system(size: 14, weight: .semibold))
              .accessibilityAddTraits(.isHeader)
            Spacer()
            Text("\(s.availableCount) available").font(.callout).foregroundStyle(.secondary)
          }.frame(minHeight: 21).padding(.top, 6)
          let tools = s["tools"].rows
          if tools.count > 12 {
            TextField(
              "Filter this service",
              text: Binding(get: { m.toolFilter }, set: { m.toolFilter = $0 })
            ).textFieldStyle(.roundedBorder)
          }
          let items =
            filter.isEmpty
            ? tools : tools.filter { $0.id.localizedCaseInsensitiveContains(filter) }
          if items.isEmpty {
            Text("No visible tools. Check sign-in, filters and access.").foregroundStyle(.secondary)
          }
          LazyVStack(spacing: 0) {
            ForEach(items) { tool in
              ToolRow(m: m, s: s, t: tool).equatable().overlay(alignment: .bottom) { Divider() }.id(
                tool.id)
            }
          }
        }
        if !m.paired && s["capabilities"]["access"].flag {
          HStack {
            Text("Default access")
            Spacer()
            AccessPicker(m: m, target: s)
          }
        }
        DisclosureGroup("Technical details") {
          Facts(
            "",
            [
              ("Address", s.id), ("Host", s.text("host")),
              ("Transport", s.text("transport").uppercased()), ("Scope", s.text("scope")),
              ("Profile", m.profileLine),
              ("Sign-in", auth.text("state").replacingOccurrences(of: "_", with: " ")),
              ("Last refreshed", shortTime(auth.text("lastRefreshedAt"))),
              ("Last verified", shortTime(auth.text("lastVerifiedAt"))),
              ("Expires", shortTime(auth.text("expiresAt"))),
              ("Previous attempt", auth.text("lastFailure")),
            ])
          Text(
            "Explicit tool rules take precedence over the service default. Inherit clears a local override."
          ).font(.caption).foregroundStyle(.secondary)
        }
        HStack {
          Menu {
            ServiceActions(m: m, s: s)
          } label: {
            Label("Options", systemImage: "ellipsis")
          }.fixedSize()
          Button {
            m.open(.panel(.access(id)))
          } label: {
            Label("Test access", systemImage: "play")
          }
          .buttonStyle(.borderedProminent).controlID("test-access")
        }
        if m.paired {
          Text(
            "Access is managed by your workspace. Device restrictions and provider permissions apply."
          ).foregroundStyle(.secondary)
        }
      }.controlSize(.large)
    } else {
      Heading("Service unavailable", "Go back to check the current catalog.")
    }
  }
  func info(_ title: String, _ value: String) -> some View {
    VStack(spacing: 0) {
      HStack(alignment: .firstTextBaseline) {
        Text(title).foregroundStyle(.secondary)
        Spacer()
        Text(value).textSelection(.enabled).multilineTextAlignment(.trailing)
      }.frame(minHeight: 39.5)
      Divider()
    }
  }
  @ViewBuilder func primaryActions(_ s: Record) -> some View {
    Button {
      m.testConnection(s)
    } label: {
      Label("Test connection", systemImage: "arrow.clockwise").frame(minWidth: 125)
    }
    .disabled(m.busy || s.loginNeeded || s.text("reviewState") == "quarantined").controlID(
      "test-connection")
    Button {
      m.go(.agents)
    } label: {
      Label("Use Link", systemImage: "display").frame(minWidth: 80)
    }.controlID("use-link")
    if !m.paired && s["capabilities"]["refresh"].flag {
      Button {
        m.refreshTools(s)
      } label: {
        Image(systemName: "arrow.triangle.2.circlepath").frame(width: 16)
      }
      .help("Refresh and save tools").accessibilityLabel("Refresh tools").controlID("refresh-tools")
    }
    if !m.paired && s["capabilities"]["access"].flag {
      Button {
        m.open(.panel(.icon(s.id)))
      } label: {
        Image(systemName: "paintpalette").frame(width: 16)
      }
      .help("Change icon").accessibilityLabel("Change icon").controlID("change-icon")
    }
  }
}

struct ToolRow: View, Equatable {
  let m: Workspace
  let t: Record
  private let editable: Bool, technical: Bool, active: Bool, revision: String
  init(m: Workspace, s: Record, t: Record) {
    self.m = m
    self.t = t
    editable = !m.paired && s["capabilities"]["access"].flag
    technical = m.technical
    active = m.selection == t.id
    revision = m.snapshot.text("revision")
  }
  nonisolated static func == (a: Self, b: Self) -> Bool {
    a.m === b.m && a.revision == b.revision && a.t.id == b.t.id && a.editable == b.editable
      && a.technical == b.technical && a.active == b.active
  }
  var body: some View {
    let name = t.text("name", String(t.id.split(separator: ".").last ?? ""))
    let changed = t["changed"].flag
    HStack(spacing: 12) {
      Button {
        m.inspect(t.id)
      } label: {
        VStack(alignment: .leading, spacing: 3) {
          Text(titleForTool(name)).font(.custom("Geist", size: 13)).lineLimit(2)
          if changed {
            Text("Definition changed · Review before use").font(.caption).foregroundStyle(.orange)
          }
          if technical {
            Text(t.id).font(.caption.monospaced()).foregroundStyle(.secondary).lineLimit(2)
              .truncationMode(.middle)
          }
        }.frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
      }.buttonStyle(.plain).help("Inspect " + t.id).controlID("inspect-" + t.id)
      if editable {
        Button {
          m.editAccess(t)
        } label: {
          HStack(spacing: 5) {
            if t["override"].present {
              Circle().frame(width: 5, height: 5).foregroundStyle(.secondary)
            }
            PolicyPill(mode: t.text("policy"))
          }
        }.buttonStyle(.plain).help("Edit access · " + t.id)
          .accessibilityLabel("Change access for " + name + " · " + Access(t["policy"]).name)
      } else {
        PolicyPill(mode: t.text("policy"))
      }
    }.padding(.vertical, 10).frame(minHeight: 44).selected(active)
      .contextMenu {
        Button("Inspect tool") { m.inspect(t.id) }
        Button("Copy path") { m.copy(t.id) }
        Button("Open in Playground") {
          m.toolPath = t.id
          m.developer = .playground
          m.go(.developer)
        }
        if editable {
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
