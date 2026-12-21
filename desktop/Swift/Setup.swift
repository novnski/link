import SwiftUI

struct SetupView: View {
  @ObservedObject var m: Workspace
  let step: Int
  private var presets: [Record] {
    m.snapshot["presets"].rows.filter { p in
      !m.services.contains(where: { $0.text("integration") == p.title.lowercased() })
    }
  }
  var body: some View {
    if step == 2 || step == 3 {
      HStack(spacing: 9) {
        ForEach(1...3, id: \.self) { i in
          if i > 1 { Rectangle().fill(.quaternary).frame(height: 1) }
          Image(systemName: i < step ? "checkmark.circle.fill" : "\(i).circle.fill").font(.title2)
            .foregroundStyle(i <= step ? Color.accentColor : Color.secondary)
          Text(["Service", "Client", "Test & connect"][i - 1]).fontWeight(
            i == step ? .semibold : .regular)
        }
      }
    }
    if step == 4 {
      SaveProvider(m: m)
    } else if step == 5 {
      SavedProvider(m: m)
    } else if step == 0 {
      Heading(
        "Custom server", "Use an HTTPS MCP address or an absolute path to a trusted local program.")
      Cluster(title: "Service") {
        VStack(alignment: .leading, spacing: 12) {
          TextField("Name", text: $m.setup.name).textFieldStyle(.roundedBorder)
          TextField("MCP address or executable", text: $m.setup.endpoint).textFieldStyle(
            .roundedBorder)
          if !m.setup.endpoint.isEmpty {
            let key = MarkBook.recognize(m.setup.endpoint)
            HStack {
              ProductMark(id: key, size: 28)
              Text(MarkBook.index["names"].text(key, "Custom MCP server"))
              Spacer()
              Text("Verify the server address").font(.caption).foregroundStyle(.secondary)
            }
          }
          Text(
            "For arguments, enter a JSON array beginning with the absolute program path. Keep credentials out of both fields."
          ).foregroundStyle(.secondary)
        }.padding(16)
      }
      Button("Continue") {
        m.discover(["slug": m.setup.name, "endpoint": m.setup.endpoint], name: m.setup.name)
      }.buttonStyle(.borderedProminent).controlSize(.large).disabled(
        m.setup.name.isEmpty || m.setup.endpoint.isEmpty || m.busy
      ).controlID("discover")
    } else if step == 1 {
      Heading(
        m.setup.agent.isEmpty ? "Add a connection" : "Choose a service",
        "Set up services independently or use an existing connection in a client.")
      if !m.paired && m.setup.agent.isEmpty {
        IdentityRow(
          icon: "", title: "Custom server",
          detail: "Paste an MCP address or use a trusted local command.", fallback: "link"
        ) {
          m.open(.setup(0))
        }.controlID("custom-server").background(panelFill, in: RoundedRectangle(cornerRadius: 10))
        let list = presets
        if !list.isEmpty {
          Text("Popular services").font(.headline)
          LazyVGrid(columns: [GridItem(.adaptive(minimum: 175), spacing: 12)], spacing: 12) {
            ForEach(list) { p in ProviderShortcut(m: m, provider: p) }
          }
        }
      }
      if !m.services.isEmpty {
        Cluster(title: "Client setup · Existing services") {
          ForEach(m.services) { s in
            if s.id != m.services.first?.id { Divider().padding(.leading, 60) }
            IdentityRow(
              icon: s.mark, title: s.title, detail: s.providerIdentity, caption: s.connectionState
            ) {
              if s.loginNeeded {
                m.open(.service(s.id))
              } else {
                m.discover(["address": s.id], name: s.title)
              }
            }.controlID("existing-" + s.id)
          }
        }
      } else if !m.setup.agent.isEmpty {
        Text(
          "Add a connection first. This guide won’t change your client until you confirm its configuration."
        )
        Button("Add a connection") { m.beginSetup() }
      }
      Text(
        m.paired
          ? "Services are provided by your workspace."
          : "Link checks metadata without calling a tool."
      ).foregroundStyle(.secondary)
    } else if step == 2 {
      Heading("Pick a client", "Which client should use \(m.setup.service)?")
      Cluster(title: "") {
        ForEach(m.agents) { agent in
          if agent.id != m.agents.first?.id { Divider().padding(.leading, 64) }
          IdentityRow(
            icon: MarkBook.client(agent.id), title: agent.title,
            detail: agent["conflict"].flag
              ? "An existing entry needs review." : "Use \(m.setup.service) in \(agent.title).",
            caption: agent["active"].flag ? "Already paired" : ""
          ) { m.pick(agent) }
          .controlID("pick-" + agent.id)
        }
      }
      if m.snapshot["agentError"].present {
        Text(m.snapshot.text("agentError")).foregroundStyle(.orange)
      }
      Text("Link will preview the client entry before saving it.").foregroundStyle(.secondary)
    } else {
      let signIn = m.setup.preview["needsSignIn"].flag
      let manual = m.setup.preview.text("registration") == "manual"
      Heading(
        "Try a read-only request", "Check what \(m.setup.agentName) can see before connecting.")
      Facts(
        "Connection preview",
        [
          ("Service", m.setup.service),
          ("Read access", signIn ? "Sign-in required" : "Inspect a tool description"),
          (
            "Changes",
            m.paired
              ? "Granted workspace permissions"
              : m.setup.plan["readOnly"].flag ? "Read only" : "Service policies apply"
          ), ("Issuer", m.setup.preview.text("issuer")),
          ("Registration", m.setup.preview.text("registration")),
        ])
      if let value = m.setup.target["endpoint"] as? String {
        Text(value).font(.body.monospaced()).textSelection(.enabled)
        if !value.hasPrefix("https://") && !value.hasPrefix("http://") {
          Label(
            "Continuing runs this program on the gateway. Only run trusted programs.",
            systemImage: "exclamationmark.triangle"
          ).foregroundStyle(.orange)
        }
      }
      if manual {
        Text(
          "Register your OAuth client privately with mlink connection add --registration-file, then select the saved service."
        )
      } else {
        Button(signIn ? "Save for sign-in" : "Test & connect") { m.connect() }
          .buttonStyle(.borderedProminent).controlSize(.large).disabled(m.busy).controlID(
            "test-connect")
        if signIn {
          Text("Only the provider is saved now. Sign in before connecting the agent.")
            .foregroundStyle(.secondary)
        } else {
          if m.paired {
            Text("The agent can see every service granted to this paired profile.").foregroundStyle(
              .secondary)
          }
          Text("Link tests the bridge before and after updating " + m.setup.plan.text("file")).font(
            .callout
          ).foregroundStyle(.secondary).textSelection(.enabled)
        }
      }
    }
  }
}

struct AgentsView: View {
  @ObservedObject var m: Workspace
  var body: some View {
    HStack {
      Heading("Clients", "Use Link from any compatible MCP client. Setup is optional.")
      Spacer()
      Button {
        m.open(.panel(.guides))
      } label: {
        Label("Setup guides", systemImage: "book")
      }.controlSize(.large).controlID("setup-guides")
    }
    Cluster(title: "") {
      IdentityRow(
        icon: "", title: "Any MCP client",
        detail: "Launch Link over stdio or use its HTTP address.", caption: "Manual setup",
        fallback: "terminal"
      ) {
        m.open(.panel(.manual))
      }.controlID("manual-setup")
    }
    Cluster(title: "Configured on this computer") {
      if m.connected.isEmpty {
        Text("No configuration entries. Your services still work in Link.").foregroundStyle(
          .secondary
        ).padding(15)
      }
      ForEach(m.connected) { client in
        if client.id != m.connected.first?.id { Divider() }
        HStack {
          IdentityRow(
            icon: MarkBook.client(client.id), title: client.title,
            detail: "Setup entry saved on this Mac", caption: "Configured", fallback: "display"
          ) {
            m.open(.agent(client.id))
          }.selected(m.selection == client.id).id(client.id).controlID("manage-" + client.id)
          Toggle(
            "Configured",
            isOn: Binding(get: { client["active"].flag }, set: { if !$0 { m.disconnect(client) } })
          )
          .labelsHidden().toggleStyle(.switch).accessibilityLabel("Disconnect " + client.title)
          .disabled(m.busy)
          .padding(.trailing, 14)
        }
      }
    }
    if m.snapshot["agentError"].present {
      Text(m.snapshot.text("agentError")).foregroundStyle(.orange)
    }
    if m.agents.contains(where: { $0["conflict"].flag }) {
      Text(
        "Some client entries are unmanaged or target another workspace. Review them in Setup guides."
      ).foregroundStyle(.secondary)
    }
    let events = m.library["seen"].rows
    Cluster(title: "Recent client activity") {
      if events.isEmpty {
        Label("No requests seen", systemImage: "clock").foregroundStyle(.secondary).padding(15)
      }
      ForEach(Array(events.enumerated()), id: \.offset) { i, event in
        if i > 0 { Divider() }
        IdentityRow(
          icon: event.mark, title: event.text("name"),
          detail: event.text("operation") + " · " + event.text("transport")
            + (event["reported"].flag ? " · Self-reported" : ""), caption: seenTime(event),
          fallback: "waveform.path.ecg"
        ) {
          m.result = event
          m.open(.panel(.activity(i)))
        }.controlID("observed-" + String(i))
      }
    }
    Text("A saved setup is separate from recent activity. Client names never grant access.")
      .foregroundStyle(.secondary)
  }
}
struct AgentView: View {
  @ObservedObject var m: Workspace
  let id: String
  var body: some View {
    if let agent = m.connected.first(where: { $0.id == id }) {
      let editable = agent["revision"].present
      Heading(
        agent.title,
        editable
          ? "Choose which services this agent can use."
          : "This profile is managed outside the agent setup.")
      Cluster(title: "Service access") {
        ForEach(m.services) { s in
          if s.id != m.services.first?.id { Divider().padding(.leading, 14) }
          Toggle(
            s.title,
            isOn: Binding(
              get: { agent["services"].strings.contains(s.id) },
              set: { m.chooseAgentGrant(agent, kind: "service", key: s.id, on: $0) })
          )
          .toggleStyle(.switch).padding(15).disabled(!editable || m.busy).controlID(
            "toggle-service-" + s.id)
        }
      }
      if editable {
        Toggle(
          "Allow changes",
          isOn: Binding(
            get: { !agent["readOnly"].flag },
            set: { m.chooseAgentGrant(agent, kind: "writes", key: "All services", on: $0) })
        ).toggleStyle(.switch)
      }
      Button("Disconnect agent", role: .destructive) { m.disconnect(agent) }
    } else {
      Text("This agent is no longer connected.")
    }
  }
}

struct SkillsView: View {
  @ObservedObject var m: Workspace
  var body: some View {
    HStack {
      Heading("Skills", "Reusable instructions, available on demand.")
      Spacer()
      if m.canPublish {
        Button {
          m.open(.panel(.newSkill))
        } label: {
          Label("New skill", systemImage: "plus")
        }.buttonStyle(.borderedProminent).controlSize(.large).controlID("new-skill")
      }
    }
    if m.snapshot["skillsError"].present {
      Text(m.snapshot.text("skillsError")).foregroundStyle(.orange)
    }
    Cluster(title: "Available instructions") {
      if m.skills.isEmpty { Text("No skills available.").padding(16) }
      LazyVStack(spacing: 0) {
        ForEach(m.skills) { s in
          if s.id != m.skills.first?.id { Divider().padding(.leading, 14) }
          HStack {
            Button {
              m.open(.skill(s.id))
            } label: {
              VStack(alignment: .leading, spacing: 4) {
                Text(s.title).font(.headline)
                Text(s.text("description")).foregroundStyle(.secondary).lineLimit(3)
                if m.technical { Text(s.id).font(.caption.monospaced()) }
              }.frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
            }.buttonStyle(.plain).controlID("skill-" + s.id)
            if s["agents"].rows.count == 1, let row = s["agents"].rows.first,
              let agent = m.connected.first(where: { $0.id == row.id })
            {
              Toggle(
                s.title,
                isOn: Binding(
                  get: { row["enabled"].flag },
                  set: { m.chooseAgentGrant(agent, kind: "skill", key: s.id, on: $0) })
              )
              .toggleStyle(.switch).labelsHidden().help(agent.title).controlID(
                "toggle-skill-" + s.id)
            } else {
              Image(systemName: "chevron.right").foregroundStyle(.tertiary)
            }
          }.padding(16).selected(m.selection == s.id).id(s.id)
        }
      }
    }
    Text("A skill cannot grant permission to use a tool.").foregroundStyle(.secondary)
  }
}
struct SkillView: View {
  @ObservedObject var m: Workspace
  let id: String
  var body: some View {
    if let skill = m.skills.first(where: { $0.id == id }) {
      Heading(skill.title, skill.text("description"))
      if m.detail["content"].present {
        CodeBlock(text: m.detail.text("content"))
        if !m.paired && !m.choices.isEmpty && id.hasPrefix("standalone/")
          && !m.library["shared"].flag
        {
          Button("Share a copy") {
            m.copySource = m.detail
            m.open(.panel(.sharedCopy(id)))
          }.controlID("share-skill")
        }
      }
      if m.technical {
        Facts(
          "Source",
          [
            ("Key", id), ("Revision", skill.text("revision")),
            ("Files", m.detail["files"].strings.joined(separator: ", ")),
          ])
      }
      if !skill["agents"].rows.isEmpty {
        Cluster(title: "Optional client access") {
          ForEach(skill["agents"].rows) { row in
            if let agent = m.connected.first(where: { $0.id == row.id }) {
              Toggle(
                agent.title,
                isOn: Binding(
                  get: { row["enabled"].flag },
                  set: { m.chooseAgentGrant(agent, kind: "skill", key: id, on: $0) })
              ).toggleStyle(.switch).padding(15)
            }
          }
        }
      } else {
        Text("Skill access is determined by your current profile.").foregroundStyle(.secondary)
      }
    } else {
      Text("This skill is no longer available.")
    }
  }
}
