import SwiftUI

struct AgentView: View {
  @ObservedObject var m: Workspace
  let agent: Record
  private var editable: Bool { !m.paired && agent["revision"].present }

  var body: some View {
    HStack(spacing: 13) {
      ProductMark(id: MarkBook.client(agent.id), size: 46, name: agent.title)
      VStack(alignment: .leading, spacing: 4) {
        Text(agent.title).font(.custom("Geist", size: 21).weight(.semibold))
          .accessibilityAddTraits(.isHeader)
        Text(agent.clientState).font(.callout).foregroundStyle(.secondary)
      }
    }
    if m.snapshot["agentError"].present {
      Text(m.snapshot.text("agentError")).foregroundStyle(.orange)
    }
    if agent["active"].flag {
      if editable {
        HStack(spacing: 14) {
          VStack(alignment: .leading, spacing: 4) {
            Text("Allow changes").fontWeight(.medium)
            Text("Connection permissions still apply.").font(.callout).foregroundStyle(.secondary)
          }
          Spacer()
          Toggle(
            "Allow changes",
            isOn: Binding(
              get: { !agent["readOnly"].flag },
              set: { m.chooseAgentGrant(agent, kind: "writes", key: "All services", on: $0) })
          ).labelsHidden().toggleStyle(.switch).disabled(m.busy).controlID("client-writes")
        }.padding(.horizontal, 14).padding(.vertical, 11)
          .background(.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 10))
      } else {
        Text(
          m.paired
            ? "Your workspace controls which connections this profile can use."
            : "This profile is managed outside client setup."
        ).foregroundStyle(.secondary)
      }
      VStack(alignment: .leading, spacing: 10) {
        let allowed = Set(agent["services"].strings)
        PaneHeader(
          title: "Connection access",
          caption: "\(m.services.filter { allowed.contains($0.id) }.count) of \(m.services.count)")
        if m.services.isEmpty {
          Text("No connections in this workspace.").foregroundStyle(.secondary)
        } else {
          Cluster(title: "") {
            ForEach(m.services) { s in
              if s.id != m.services.first?.id { Divider().padding(.leading, 56) }
              HStack(spacing: 11) {
                ProductMark(id: s.mark, size: 29, name: s.title, custom: m.customIcons[s.id])
                VStack(alignment: .leading, spacing: 2) {
                  Text(s.title).fontWeight(.medium)
                  Text(s.summaryLine).font(.callout).foregroundStyle(.secondary)
                }
                Spacer()
                if editable {
                  Toggle(
                    s.title,
                    isOn: Binding(
                      get: { allowed.contains(s.id) },
                      set: { m.chooseAgentGrant(agent, kind: "service", key: s.id, on: $0) })
                  )
                  .labelsHidden().toggleStyle(.switch).disabled(m.busy)
                  .accessibilityLabel("Access to " + s.title).controlID("toggle-service-" + s.id)
                } else {
                  Text(allowed.contains(s.id) ? "Allowed" : "No access").foregroundStyle(.secondary)
                }
              }.padding(.horizontal, 14).padding(.vertical, m.compactRows ? 7 : 11)
            }
          }
        }
      }
      Button {
        m.disconnect(agent)
      } label: {
        Label("Disconnect " + agent.title, systemImage: "minus.circle").foregroundStyle(.red)
      }.buttonStyle(QuietAction()).disabled(m.busy).controlID("disconnect-" + agent.id)
    } else {
      if agent["conflict"].flag {
        Label(
          "An existing Link entry belongs to another setup. Review it before connecting.",
          systemImage: "exclamationmark.triangle"
        ).foregroundStyle(.orange)
          .fixedSize(horizontal: false, vertical: true)
      }
      VStack(alignment: .leading, spacing: 8) {
        PaneHeader(title: "Connect to Link")
        Text(
          "Choose a connection to preview the configuration. Link tests the bridge before saving it."
        )
        .foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
        Button("Set up " + agent.title) {
          m.setup = Setup()
          m.setup.agent = agent.id
          m.setup.agentName = agent.title
          m.open(.setup(1))
        }.buttonStyle(QuietAction()).disabled(m.busy).controlID("configure-" + agent.id)
          .padding(.top, 5)
      }
    }
  }
}

struct ObservedClient: View {
  let event: Record
  var body: some View {
    HStack(spacing: 13) {
      ProductMark(id: event.mark, size: 44, fallback: "waveform.path.ecg")
      Heading(event.text("name", "Unknown client"), "Recent request")
    }
    DetailFacts(items: [
      ("Request", event.text("operation")), ("Transport", event.text("transport").uppercased()),
      ("Version", event.text("version")), ("When", seenTime(event)),
      ("Signed in as", event.text("subject", "Local")),
      ("Profile", event.text("profile", "Default")),
      ("Device", event.text("device")),
    ])
    Text("Client information is self-reported. It cannot grant access.")
      .font(.callout).foregroundStyle(.secondary)
  }
}
