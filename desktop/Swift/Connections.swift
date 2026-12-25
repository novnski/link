import SwiftUI

/// An unrelated keypress or status update should not rebuild a row.
struct CatalogRow: View, Equatable {
  @Environment(\.colorScheme) private var scheme
  private var warningInk: Color {
    scheme == .dark ? .orange : Color(red: 0.55, green: 0.27, blue: 0)
  }
  let m: Workspace
  let service: Record, active: Bool
  private let compact: Bool, rawNames: Bool
  private let expanded: Bool, selection: String, revision: String
  init(m: Workspace, service: Record, active: Bool) {
    self.m = m
    self.service = service
    self.active = active
    compact = m.compactRows
    rawNames = m.rawToolNames
    expanded = m.expanded == service.id
    selection = expanded ? m.selection : ""
    revision = m.snapshot.text("revision")
  }
  nonisolated static func == (a: Self, b: Self) -> Bool {
    a.m === b.m && a.revision == b.revision && a.service.id == b.service.id && a.active == b.active
      && a.expanded == b.expanded && a.selection == b.selection && a.compact == b.compact
      && a.rawNames == b.rawNames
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
            ProductMark(id: s.mark, size: 31, name: s.title, custom: m.customIcons[s.id])
            VStack(alignment: .leading, spacing: 3) {
              Text(s.title).font(.custom("Geist", size: 13).weight(.medium)).lineLimit(1)
              Text(s.summaryLine).font(
                .custom("Geist", size: 12)
              )
              .foregroundStyle(s.needsAttention ? warningInk : Color.secondary).lineLimit(1)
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
          Image(systemName: expanded ? "chevron.down" : "chevron.right")
            .font(.system(size: 11, weight: .semibold)).foregroundStyle(.secondary)
            .frame(width: 22, height: 30).contentShape(Rectangle())
        }.buttonStyle(.plain).accessibilityLabel((expanded ? "Collapse " : "Expand ") + s.title)
          .help(expanded ? "Hide tools" : "Show tools inline")
          .controlID("expand-" + s.id)
      }.padding(.leading, 10).padding(.trailing, 6).frame(minHeight: compact ? 46 : 58)
        .background(
          Color.accentColor.opacity(active ? 0.14 : 0), in: RoundedRectangle(cornerRadius: 8)
        )
        .accessibilityAddTraits(active ? .isSelected : [])
      if expanded {
        ForEach(s["tools"].rows) { t in
          Button {
            m.selection = t.id
            m.inspect(t.id)
          } label: {
            HStack(spacing: 8) {
              Image(systemName: "wrench").font(.caption)
              Text(m.labelForTool(t.text("name"))).lineLimit(1)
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

struct ToolRow: View, Equatable {
  let m: Workspace
  let t: Record
  private let editable: Bool, technical: Bool, active: Bool, revision: String, rawNames: Bool,
    compact: Bool
  init(m: Workspace, s: Record, t: Record) {
    self.m = m
    self.t = t
    rawNames = m.rawToolNames
    compact = m.compactRows
    editable = !m.paired && s["capabilities"]["access"].flag
    technical = m.technical
    active = m.selection == t.id
    revision = m.snapshot.text("revision")
  }
  nonisolated static func == (a: Self, b: Self) -> Bool {
    a.m === b.m && a.revision == b.revision && a.t.id == b.t.id && a.editable == b.editable
      && a.technical == b.technical && a.active == b.active && a.rawNames == b.rawNames
      && a.compact == b.compact
  }
  var body: some View {
    let name = t.text("name", String(t.id.split(separator: ".").last ?? ""))
    let changed = t["changed"].flag
    HStack(spacing: 12) {
      Button {
        m.inspect(t.id)
      } label: {
        VStack(alignment: .leading, spacing: 3) {
          Text(m.labelForTool(name)).font(.custom("Geist", size: 13)).lineLimit(2).truncationMode(
            .middle)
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
    }.padding(.horizontal, 12).padding(.vertical, compact ? 5 : 8).frame(
      minHeight: compact ? 33 : 41
    ).selected(active)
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
      }.labelsHidden().controlSize(.regular).fixedSize()
        .accessibilityLabel("Access for " + target.id)
        .help("Tool-specific rules take precedence over this default.")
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

extension Record {
  func filteredTools(_ query: String) -> [Record] {
    let tools = self["tools"].rows
    guard tools.count > 5, !query.isEmpty else { return tools }
    return tools.filter { matchesTerms(query, [$0.id, titleForTool($0.text("name"))]) }
  }
}

struct ServiceView: View, Equatable {
  let m: Workspace
  let id: String
  private let revision: String, selection: String, filter: String
  private let technical: Bool, busy: Bool, compact: Bool, rawNames: Bool
  @State private var showingDetails = false
  init(m: Workspace, id: String) {
    self.m = m
    self.id = id
    revision = m.snapshot.text("revision")
    selection = m.selection.hasPrefix(id + ".") ? m.selection : ""
    filter = m.toolFilter
    technical = m.technical
    busy = m.busy
    compact = m.compactRows
    rawNames = m.rawToolNames
  }
  nonisolated static func == (a: Self, b: Self) -> Bool {
    a.m === b.m && a.id == b.id && a.revision == b.revision && a.selection == b.selection
      && a.filter == b.filter && a.technical == b.technical && a.busy == b.busy
      && a.compact == b.compact && a.rawNames == b.rawNames
  }
  var body: some View {
    if let s = m.service(id) {
      VStack(alignment: .leading, spacing: 15) {
        header(s)
        actions(s)
        ConnectionResult(m: m, service: s)
        if s.text("reviewState") == "quarantined" {
          Label(
            "Review this isolated provider before using it.",
            systemImage: "exclamationmark.triangle"
          )
          .foregroundStyle(.orange)
        }
        metadata(s)
        if m.paired {
          Text("Your workspace manages tool access for this profile.")
            .font(.callout).foregroundStyle(.secondary)
        }
        if s["toolCount"].number == 0 { UncachedTools(m: m, service: s) } else { tools(s) }
      }
    } else {
      EmptyPane(
        symbol: "powerplug", title: "Connection unavailable", message: "Select another connection.")
    }
  }

  private func header(_ s: Record) -> some View {
    HStack(spacing: 13) {
      let mark = ProductMark(id: s.mark, size: 46, name: s.title, custom: m.customIcons[id])
      if !m.paired && s["capabilities"]["access"].flag {
        Button {
          m.open(.panel(.icon(id)))
        } label: {
          mark.overlay(alignment: .bottomTrailing) {
            Image(systemName: "pencil.circle.fill").font(.system(size: 15))
              .symbolRenderingMode(.palette).foregroundStyle(.white, Color.accentColor)
              .background(Circle().fill(.background).padding(-1)).offset(x: 3, y: 3)
          }
        }.buttonStyle(.plain).help("Change icon").accessibilityLabel("Change icon").controlID(
          "change-icon")
      } else {
        mark
      }
      VStack(alignment: .leading, spacing: 4) {
        Text(s.title).font(.custom("Geist", size: 21).weight(.semibold)).tracking(-0.5)
          .fixedSize(horizontal: false, vertical: true).accessibilityAddTraits(.isHeader)
        HStack(spacing: 6) {
          Image(
            systemName: s.connectionState == "Ready"
              ? "checkmark.circle.fill" : "exclamationmark.circle.fill"
          )
          .foregroundStyle(s.connectionState == "Ready" ? Color.green : .orange)
          Text(s.connectionState)
          if s["toolCount"].number > 0 {
            Text("·")
            Text(s.toolCountLabel)
          }
        }.font(.callout).foregroundStyle(.secondary)
      }.frame(maxWidth: .infinity, alignment: .leading)
      if s["auth"]["canRefresh"].flag && !s.loginNeeded && !s["auth"]["pendingUntil"].present {
        Menu {
          Button("Copy namespace") { m.copy(id) }
          Divider()
          Button("Refresh token") { m.renew(s, mode: "auto") }
          Button("Sign in again") { m.renew(s, mode: "browser") }
        } label: {
          Image(systemName: "ellipsis.circle").font(.title2).frame(width: 30, height: 30)
        }.menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
          .accessibilityLabel("Actions for " + s.title).help("More actions")
      } else {
        Button {
          m.copy(id)
        } label: {
          Image(systemName: "doc.on.doc").font(.system(size: 14))
            .frame(width: 28, height: 28).contentShape(Rectangle())
        }.buttonStyle(.plain).foregroundStyle(.secondary).help("Copy namespace")
          .accessibilityLabel("Copy namespace")
      }
    }.padding(.bottom, 2)
  }

  private func actions(_ s: Record) -> some View {
    let waiting = s["auth"]["pendingUntil"].present
    let needsLogin = s.loginNeeded || waiting
    return HStack(spacing: 8) {
      if needsLogin && s["auth"]["canRefresh"].flag {
        Button(waiting ? "Cancel sign-in" : "Sign in again") {
          m.renew(s, mode: waiting ? "cancel" : "browser")
        }.buttonStyle(.borderedProminent).controlID("reconnect")
      } else {
        TestConnectionButton(m: m, service: s)
      }
      if !needsLogin && s.text("reviewState") != "quarantined" {
        Button {
          m.setup = Setup()
          m.discover(["address": id], name: s.title)
        } label: {
          Label("Connect client", systemImage: "display")
        }.controlID("use-link")
      }
      if !m.paired && s["capabilities"]["refresh"].flag && !needsLogin {
        Button {
          m.refreshTools(s)
        } label: {
          Image(systemName: "arrow.clockwise").frame(width: 16)
        }.help("Refresh and save the provider’s tool list")
          .accessibilityLabel("Refresh tools").controlID("refresh-tools")
      }
    }.buttonStyle(QuietAction()).disabled(m.busy)
  }

  private func metadata(_ s: Record) -> some View {
    let auth = s["auth"]
    let access =
      s.text("accountMode") == "shared"
      ? "Company account"
      : s.text("accountMode") == "individual"
        ? "Individual"
        : m.paired ? m.profileLine : m.library["shared"].flag ? "Workspace" : "Personal"
    return VStack(alignment: .leading, spacing: 10) {
      HStack(alignment: .top, spacing: 14) {
        attribute(s.signInLabel, s.providerIdentity)
        attribute("Access", access)
        if !m.paired && s["capabilities"]["access"].flag {
          VStack(alignment: .trailing, spacing: 4) {
            Text("Default access").font(.callout).foregroundStyle(.secondary)
            AccessPicker(m: m, target: s).controlID("default-access")
          }
        }
      }
      Divider()
      DisclosureGroup(isExpanded: $showingDetails) {
        DetailFacts(items: [
          ("Address", s.id), ("Host", s.text("host")),
          ("Transport", s.text("transport").uppercased()), ("Process scope", s.text("scope")),
          ("Profile", m.profileLine),
          (
            "Added by",
            s.text("addedBy") == "local" && !m.paired ? "You · " + m.user : s.text("addedBy")
          ),
          (
            "Sign-in",
            ["unavailable", "local", "shared"].contains(auth.text("state"))
              ? "" : titleForTool(auth.text("state"))
          ),
          ("Last refreshed", shortTime(auth.text("lastRefreshedAt"))),
          ("Last verified", shortTime(auth.text("lastVerifiedAt"))),
          ("Expires", shortTime(auth.text("expiresAt"))),
          ("Previous attempt", auth.text("lastFailure")),
        ]).padding(.top, 8)
      } label: {
        Text("Technical details").font(.callout.weight(.medium))
      }.controlID("technical-details")
    }.padding(.horizontal, 14).padding(.vertical, 12).frame(
      maxWidth: .infinity, alignment: .leading
    )
    .background(.primary.opacity(0.035), in: RoundedRectangle(cornerRadius: 10))
    .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(.primary.opacity(0.08)))
    .onAppear { showingDetails = technical }
    .onChange(of: technical) { showingDetails = $0 }
  }
  private func attribute(_ label: String, _ value: String) -> some View {
    VStack(alignment: .leading, spacing: 5) {
      Text(label).font(.callout).foregroundStyle(.secondary)
      Text(value).fontWeight(.medium).textSelection(.enabled).fixedSize(
        horizontal: false, vertical: true)
    }.frame(maxWidth: .infinity, alignment: .leading)
  }
  private func tools(_ s: Record) -> some View {
    let all = s["tools"].rows
    let rows = s.filteredTools(filter)
    return VStack(alignment: .leading, spacing: 10) {
      PaneHeader(
        title: "Tool permissions",
        caption: rows.count == all.count
          ? "\(s.availableCount) available" : "\(rows.count) of \(all.count)")
      if all.count > 5 {
        ListSearch(
          prompt: "Search tools", text: Binding(get: { m.toolFilter }, set: { m.toolFilter = $0 })
        )
        .controlID("tool-filter")
      }
      if rows.isEmpty {
        Text("No tools match this search.").font(.callout).foregroundStyle(.secondary)
          .padding(.vertical, 8)
      } else {
        LazyVStack(spacing: 0) {
          ForEach(rows) { tool in
            ToolRow(m: m, s: s, t: tool).equatable().id(tool.id)
            if tool.id != rows.last?.id { Divider().padding(.horizontal, 12) }
          }
        }.background(.primary.opacity(0.022), in: RoundedRectangle(cornerRadius: 10))
          .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(.primary.opacity(0.09)))
          .clipShape(RoundedRectangle(cornerRadius: 10))
      }
    }.padding(.top, 4)
  }
}
