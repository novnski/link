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
              icon: s.mark, title: s.title, detail: s.providerIdentity, caption: s.connectionState,
              custom: m.customIcons[s.id]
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
          Text("Only the provider is saved now. Sign in before connecting the client.")
            .foregroundStyle(.secondary)
        } else {
          if m.paired {
            Text("The client can see every service granted to this paired profile.")
              .foregroundStyle(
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
