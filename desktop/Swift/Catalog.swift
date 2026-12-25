import SwiftUI

enum ClientGroup: String, CaseIterable {
  case configured = "Configured"
  case detected = "Detected on this Mac"
  case available = "Available to set up"
}

extension Record {
  var clientGroup: ClientGroup {
    if self["active"].flag { return .configured }
    if self["conflict"].flag || self["detected"].flag { return .detected }
    return .available
  }
  var clientState: String {
    if self["active"].flag { return "Configured" }
    if self["conflict"].flag { return "Existing configuration" }
    return self["detected"].flag ? "Detected on this Mac" : "Setup available"
  }
  var skillTitle: String {
    if title.contains(" ") { return title }
    return titleForTool(title)
  }
  var skillSource: String {
    if self["app"].present { return self["app"].title }
    return text("source") == "standalone" ? "Standalone" : titleForTool(text("source"))
  }
}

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
          if !m.busy {
            Button {
              m.status = ""
              m.error = ""
            } label: {
              Image(systemName: "xmark").frame(width: 20, height: 20)
            }.buttonStyle(.plain).accessibilityLabel("Dismiss")
          }
        }.font(.callout).padding(.horizontal, 14).padding(.vertical, 8).background(
          .primary.opacity(0.035))
        Divider()
      }
      GeometryReader { g in
        if g.size.width < 645 {
          if m.route.isRecord { inspector } else { CatalogList(m: m) }
        } else {
          HSplitView {
            let rail = min(340, max(235, (g.size.width * 0.325).rounded(.down)))
            CatalogList(m: m).frame(minWidth: 222, idealWidth: rail, maxWidth: rail)
            inspector.frame(minWidth: 404, maxWidth: .infinity)
          }
        }
      }
    }
  }
  private var recordID: String {
    switch m.page {
    case .skills: return m.selectedSkill?.id ?? "empty-skills"
    case .agents:
      return m.recentClients ? String(describing: m.route) : m.selectedClient?.id ?? "empty-clients"
    default: return m.highlighted?.id ?? "empty-connections"
    }
  }
  private var inspector: some View {
    ScrollViewReader { proxy in
      ScrollView {
        VStack(alignment: .leading, spacing: 18) {
          switch m.page {
          case .skills:
            if let skill = m.selectedSkill {
              SkillView(m: m, skill: skill)
            } else if m.skills.isEmpty {
              EmptyPane(
                symbol: Page.skills.icon, title: "No skills yet",
                message: m.canPublish
                  ? "Create a skill to share reusable instructions."
                  : "This profile has no visible skills.")
            } else {
              noResults
            }
          case .agents:
            if m.recentClients {
              if case .panel(.activity) = m.route {
                ObservedClient(event: m.result)
              } else if let event = m.visibleEvents.first(where: {
                "observed-\($0.offset)" == m.selection
              }) ?? m.visibleEvents.first {
                ObservedClient(event: event.element)
              } else if m.localFilter.isEmpty {
                EmptyPane(
                  symbol: "clock", title: "No recent requests",
                  message: "Client requests will appear here when they reach Link.")
              } else {
                noResults
              }
            } else if let client = m.selectedClient {
              AgentView(m: m, agent: client)
            } else if m.agents.isEmpty {
              EmptyPane(
                symbol: Page.agents.icon, title: "No client entries",
                message: "Use manual setup for any MCP client.")
            } else {
              noResults
            }
          default:
            if let s = m.highlighted {
              ServiceView(m: m, id: s.id).equatable()
            } else if m.inspecting != nil {
              EmptyPane(
                symbol: "powerplug", title: "Connection no longer available",
                message: "Select another connection or return to the list.")
            } else {
              noResults
            }
          }
        }.frame(maxWidth: m.page == .skills ? 740 : 840, alignment: .leading)
          .padding(.horizontal, 23).padding(.top, 22).padding(.bottom, 32)
          .frame(maxWidth: .infinity, alignment: .top)
      }.id(recordID)
        .onChange(of: m.selection) { value in
          if m.page == .connections, !m.searching, let address = m.highlighted?.id,
            value.hasPrefix(address + ".")
          {
            proxy.scrollTo(value, anchor: .center)
          }
        }
    }
  }
  private var noResults: some View {
    VStack(spacing: 0) {
      EmptyPane(symbol: "magnifyingglass", title: "No matching " + m.page.rawValue.lowercased())
      Button("Clear filters") {
        m.onlyIssues = false
        m.filterCatalog("")
      }.buttonStyle(QuietAction())
    }.frame(maxWidth: .infinity)
  }
}

extension Workspace {
  var visibleEvents: [(offset: Int, element: Record)] {
    library["seen"].rows.enumerated().filter { _, row in
      matchesTerms(localFilter, [row.title, row.text("operation"), row.text("transport")])
    }
  }
  func viewRecent(_ index: Int, _ event: Record) {
    result = event
    open(.panel(.activity(index)))
    selection = "observed-\(index)"
  }
}

struct CatalogList: View {
  @ObservedObject var m: Workspace
  private var field: Binding<String> {
    Binding(get: { m.localFilter }, set: { m.filterCatalog($0) })
  }
  private var count: Int {
    switch m.page {
    case .skills: return m.visibleSkills.count
    case .agents: return m.recentClients ? m.visibleEvents.count : m.visibleClients.count
    default: return m.visible.count
    }
  }
  private var title: String {
    if m.page == .agents && m.recentClients { return "Recent activity" }
    if m.paired { return m.display }
    return m.library["shared"].flag ? "Workspace" : "Personal"
  }
  var body: some View {
    VStack(alignment: .leading, spacing: 0) {
      HStack(spacing: 8) {
        ListSearch(
          prompt: m.page == .agents && m.recentClients
            ? "Search activity" : "Search " + m.page.rawValue.lowercased(), text: field
        ).controlID("catalog-filter")
        if m.page == .connections {
          Button {
            m.onlyIssues.toggle()
            m.filterCatalog(m.localFilter)
          } label: {
            Image(
              systemName: m.onlyIssues
                ? "line.3.horizontal.decrease.circle.fill" : "line.3.horizontal.decrease"
            )
            .foregroundStyle(m.onlyIssues ? Color.accentColor : .secondary)
            .frame(width: 28, height: 30).contentShape(Rectangle())
          }.buttonStyle(.plain).help("Needs attention").accessibilityLabel("Needs attention")
            .accessibilityValue(m.onlyIssues ? "On" : "Off").controlID("needs-attention")
        }
      }.padding(.horizontal, 12).padding(.top, 15).padding(.bottom, 10)
      if m.page == .agents {
        HStack(spacing: 2) {
          listTab("Clients", recent: false)
          listTab("Recent", recent: true)
        }.padding(3).background(.primary.opacity(0.07), in: RoundedRectangle(cornerRadius: 8))
          .padding(.horizontal, 12).padding(.bottom, 8)
      }
      ScrollViewReader { proxy in
        ScrollView {
          LazyVStack(alignment: .leading, spacing: 0) {
            if m.page != .agents || m.recentClients { section(title, count: count) }
            if count == 0 {
              Text(m.localFilter.isEmpty ? "Nothing to show" : "No matches")
                .font(.callout).foregroundStyle(.secondary).padding(10)
            }
            rows
          }.padding(.horizontal, 9).padding(.bottom, 12)
        }.onChange(of: m.selection) { id in
          if !m.searching && !id.isEmpty { proxy.scrollTo(id) }
        }
      }
      if m.page == .skills, m.canPublish {
        footer("New skill", icon: "plus", id: "new-skill") { m.open(.panel(.newSkill)) }
      } else if m.page == .agents {
        footer("Manual setup", icon: "terminal", id: "manual-setup") { m.open(.panel(.manual)) }
      }
    }.frame(maxHeight: .infinity, alignment: .top)
  }
  private func section(_ name: String, count: Int) -> some View {
    HStack {
      Text(name).lineLimit(1)
      Spacer()
      Text(String(count)).monospacedDigit()
    }.font(.system(size: 12, weight: .medium)).foregroundStyle(.secondary)
      .padding(.horizontal, 9).frame(minHeight: 30)
  }
  private func listTab(_ title: String, recent: Bool) -> some View {
    let active = m.recentClients == recent
    return Button {
      m.recentClients = recent
      m.filterCatalog("")
    } label: {
      Text(title).font(.callout.weight(.medium)).frame(maxWidth: .infinity, minHeight: 24)
        .background(
          active ? Color(nsColor: .controlBackgroundColor) : .clear,
          in: RoundedRectangle(cornerRadius: 6)
        )
        .contentShape(Rectangle())
    }.buttonStyle(.plain).accessibilityAddTraits(active ? .isSelected : [])
      .controlID(recent ? "recent-clients" : "all-clients")
  }
  @ViewBuilder private func footer(
    _ title: String, icon: String, id: String, action: @escaping () -> Void
  ) -> some View {
    Divider()
    Button(action: action) {
      Label(title, systemImage: icon).frame(maxWidth: .infinity)
    }.buttonStyle(QuietAction()).controlID(id).padding(12)
  }
  @ViewBuilder private var rows: some View {
    switch m.page {
    case .skills:
      let current = m.selectedSkill?.id
      ForEach(m.visibleSkills) { skill in
        row(title: skill.skillTitle, note: skill.skillSource, active: current == skill.id) {
          Image(systemName: "doc.text").font(.system(size: 16, weight: .medium))
            .foregroundStyle(.purple).frame(width: 31, height: 31)
            .background(.purple.opacity(0.11), in: RoundedRectangle(cornerRadius: 8))
        } action: {
          m.open(.skill(skill.id))
        }
        .id(skill.id).controlID("skill-" + skill.id)
      }
    case .agents:
      if m.recentClients {
        let events = m.visibleEvents
        ForEach(events, id: \.offset) { i, event in
          let id = "observed-\(i)"
          row(
            title: event.title, note: event.text("operation") + " · " + seenTime(event),
            active: m.selection == id || (m.selection.isEmpty && events.first?.offset == i)
          ) {
            ProductMark(id: event.mark, size: 31, fallback: "waveform.path.ecg")
          } action: {
            m.viewRecent(i, event)
          }
          .id(id).controlID(id)
        }
      } else {
        let current = m.selectedClient?.id
        let groups = m.clientGroups
        ForEach(ClientGroup.allCases, id: \.self) { group in
          if let clients = groups[group] {
            section(group.rawValue, count: clients.count)
            ForEach(clients) { client in
              row(
                title: client.title, note: client["conflict"].flag ? "Existing configuration" : "",
                active: current == client.id
              ) {
                ProductMark(id: MarkBook.client(client.id), size: 29, name: client.title)
              } action: {
                m.open(.agent(client.id))
              }
              .id(client.id).controlID("client-" + client.id)
            }
          }
        }
      }
    default:
      let current = m.highlighted?.id
      ForEach(m.visible) { service in
        CatalogRow(m: m, service: service, active: current == service.id).equatable().id(service.id)
      }
    }
  }
  private func row<Icon: View>(
    title: String, note: String, active: Bool,
    @ViewBuilder icon: () -> Icon, action: @escaping () -> Void
  ) -> some View {
    Button(action: action) {
      HStack(spacing: 10) {
        icon()
        VStack(alignment: .leading, spacing: 3) {
          Text(title).font(.custom("Geist", size: 13).weight(.medium)).lineLimit(1)
          if !note.isEmpty { Text(note).font(.callout).foregroundStyle(.secondary).lineLimit(1) }
        }.frame(maxWidth: .infinity, alignment: .leading)
      }.padding(.horizontal, 10).frame(
        minHeight: note.isEmpty ? (m.compactRows ? 37 : 45) : (m.compactRows ? 46 : 58)
      )
      .contentShape(Rectangle())
    }.buttonStyle(.plain).help(note.isEmpty ? title : title + " · " + note)
      .background(
        Color.accentColor.opacity(active ? 0.14 : 0), in: RoundedRectangle(cornerRadius: 8)
      )
      .accessibilityAddTraits(active ? .isSelected : [])
  }
}
