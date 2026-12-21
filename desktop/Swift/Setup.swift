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
    HStack(spacing: 9) {
      ForEach(1...3, id: \.self) { i in
        if i > 1 { Rectangle().fill(.quaternary).frame(height: 1) }
        Image(systemName: i < step ? "checkmark.circle.fill" : "\(i).circle.fill").font(.title2)
          .foregroundStyle(i <= max(step, 1) ? Color.accentColor : Color.secondary)
        Text(["Choose a service", "Pick an agent", "Test connection"][i - 1]).fontWeight(
          i == max(step, 1) ? .semibold : .regular
        ).fixedSize()
      }
    }
    if step == 0 {
      Heading(
        "Custom server", "Use an HTTPS MCP address or an absolute path to a trusted local program.")
      Cluster(title: "Service") {
        VStack(alignment: .leading, spacing: 12) {
          TextField("Name", text: $m.setup.name).textFieldStyle(.roundedBorder)
          TextField("MCP address or executable", text: $m.setup.endpoint).textFieldStyle(
            .roundedBorder)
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
        m.services.isEmpty ? "Connect your first service" : "Connect a service",
        "Choose what you want your agent to work with.")
      if !m.services.isEmpty {
        Cluster(title: "Your services") {
          ForEach(m.services) { s in
            let art = serviceIcon(s.text("integration"))
            if s.id != m.services.first?.id { Divider().padding(.leading, 64) }
            Jump(symbol: art.0, tint: art.1, name: s.title, detail: m.brief(s), caption: s.status) {
              if s.needsAttention {
                m.open(.service(s.id))
              } else {
                m.discover(["address": s.id], name: s.title)
              }
            }.controlID("existing-" + s.id)
          }
        }
      }
      if !m.paired {
        let list = presets
        Cluster(title: "") {
          ForEach(list) { p in
            if p.id != list.first?.id { Divider().padding(.leading, 64) }
            let art = serviceIcon(p.title)
            Jump(
              symbol: art.0, tint: art.1, name: p.title, detail: p.text("description"), caption: ""
            ) {
              m.discover(["slug": p.title.lowercased(), "preset": p.title], name: p.title)
            }
          }
          if !list.isEmpty { Divider().padding(.leading, 64) }
          Jump(
            symbol: "plus", tint: .blue, name: "Custom server",
            detail: "Use an MCP address or a local command.", caption: "Advanced"
          ) {
            m.open(.setup(0))
          }.controlID("custom-server")
        }
        Text(
          "Link checks provider metadata before saving. Some services require OAuth registration."
        ).foregroundStyle(.secondary)
      } else {
        Text("Your workspace controls which services are available.").foregroundStyle(.secondary)
      }
    } else if step == 2 {
      Heading("Pick an agent", "Which agent should use \(m.setup.service)?")
      Cluster(title: "") {
        ForEach(m.agents) { agent in
          if agent.id != m.agents.first?.id { Divider().padding(.leading, 64) }
          Jump(
            symbol: "cpu", tint: .blue, name: agent.title,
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
    Heading("Paired agents", "Choose which agents can use this workspace.")
    Cluster(title: "Access") {
      ForEach(m.agents) { agent in
        if agent.id != m.agents.first?.id { Divider().padding(.leading, 14) }
        HStack {
          let active = agent["active"].flag
          Button {
            if active { m.open(.agent(agent.id)) } else { m.beginSetup() }
          } label: {
            HStack {
              Text(agent.title).font(.headline)
              if active { Image(systemName: "chevron.right").foregroundStyle(.tertiary) }
            }
          }.buttonStyle(.plain)
          Spacer()
          if agent["conflict"].flag { Text("Managed elsewhere").foregroundStyle(.secondary) }
          Toggle(
            agent.title,
            isOn: Binding(
              get: { active },
              set: { on in
                if on {
                  m.setup = Setup()
                  m.setup.agent = agent.id
                  m.setup.agentName = agent.title
                  m.open(.setup(1))
                } else {
                  m.disconnect(agent)
                }
              })
          ).labelsHidden().toggleStyle(.switch).disabled(agent["conflict"].flag || m.busy)
        }.padding(15).selected(m.selection == agent.id).id(agent.id)
      }
    }
    Text(
      "Select an active agent to review its services. Connecting shows the plan before changing client files."
    ).foregroundStyle(.secondary)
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
    Heading("Shared skills", "Reusable instructions for your agents.")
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
      if m.detail["content"].present { CodeBlock(text: m.detail.text("content")) }
      if m.technical {
        Facts(
          "Source",
          [
            ("Key", id), ("Revision", skill.text("revision")),
            ("Files", m.detail["files"].strings.joined(separator: ", ")),
          ])
      }
      if !skill["agents"].rows.isEmpty {
        Cluster(title: "Agent access") {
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
