// Included only in the --journey build. Operates on windows in this process.
#if LINK_JOURNEY
  import AppKit
  import SwiftUI
  import ScreenCaptureKit

  struct ControlProbe: NSViewRepresentable {
    let name: String
    final class Anchor: NSView {
      var identifierForJourney = ""
      override func hitTest(_ point: NSPoint) -> NSView? { nil }
    }
    func makeNSView(context: Context) -> Anchor {
      let view = Anchor()
      view.identifierForJourney = name
      return view
    }
    func updateNSView(_ view: Anchor, context: Context) {
      view.identifierForJourney = name
    }
  }

  @MainActor final class Journey {
    let m: Workspace
    let root: URL
    let window: NSWindow
    var legacyTab = 0
    var rollbackID = ""
    var legacyReview = Record()
    var legacyText = ""
    init(_ m: Workspace, _ root: URL, _ window: NSWindow) {
      self.m = m
      self.root = root
      self.window = window
    }
    // Install before SwiftUI launches. A sheet can appear long after startup,
    // so apply the same ordering and mouse policy to each window as it updates.
    static func prepareBackground() {
      guard CommandLine.arguments.contains("--background") else { return }
      let center = NotificationCenter.default
      center.addObserver(
        forName: NSApplication.didBecomeActiveNotification, object: nil, queue: .main
      ) { _ in
        FileHandle.standardError.write(Data("Background journey took focus".utf8))
        exit(12)
      }
      center.addObserver(forName: NSWindow.didUpdateNotification, object: nil, queue: .main) {
        note in
        guard let w = note.object as? NSWindow else { return }
        let belowNormal = NSWindow.Level(rawValue: NSWindow.Level.normal.rawValue - 1)
        if w.level != belowNormal { w.level = belowNormal }
        if !w.ignoresMouseEvents { w.ignoresMouseEvents = true }
      }
    }
    static func start(_ m: Workspace) {
      let env = ProcessInfo.processInfo.environment
      guard
        let p = env["LINK_DESK_JOURNEY"] ?? env["LINK_CONSOLE_SNAPSHOT"]
          ?? env["LINK_WINDOW_JOURNEY"], p.hasPrefix("/")
      else { return }
      Task {
        try? await Task.sleep(nanoseconds: 400_000_000)
        guard let w = NSApp.windows.first(where: { $0.isVisible && $0.frame.width >= 700 }) else {
          exit(9)
        }
        m.clipboard = NSPasteboard.withUniqueName()
        w.setFrame(
          NSRect(x: w.frame.minX, y: w.frame.minY, width: 1050, height: 704), display: true)
        let runner = Journey(m, URL(fileURLWithPath: p), w)
        await runner.settle()
        if env["LINK_WINDOW_JOURNEY"] != nil || env["LINK_CONSOLE_SNAPSHOT"] != nil {
          guard let dir = env["LINK_DATA_DIR"],
            (try? String(contentsOfFile: dir + "/fixture", encoding: .utf8)) == "link-window-test",
            p == dir + (env["LINK_WINDOW_JOURNEY"] == nil ? "/console-proof" : "/journey")
          else { exit(10) }
          if env["LINK_WINDOW_JOURNEY"] != nil {
            do {
              try await runner.benchmark(
                frames: min(10000, Int(env["LINK_BENCH_FRAMES"] ?? "") ?? 0))
            } catch {
              FileHandle.standardError.write(Data(error.localizedDescription.utf8))
              exit(11)
            }
            return
          }
          m.go(.connections)
          m.expanded = "tools.notes"
          await runner.settle()
          let proof: [String: Any] = [
            "subject": m.user, "profile": m.profileLine, "services": m.services.map(\.title),
            "tools": m.services.flatMap { $0["tools"].rows.map(\.id) },
          ]
          try? JSONSerialization.data(withJSONObject: proof).write(
            to: runner.root, options: .atomic)
          NSApp.terminate(nil)
          return
        }
        await runner.run()
      }
    }
    func settle() async {
      try? await Task.sleep(nanoseconds: 110_000_000)
      for _ in 0..<290 {
        if !m.loading && !m.busy && !m.reading { break }
        try? await Task.sleep(nanoseconds: 40_000_000)
      }
      try? await Task.sleep(nanoseconds: 110_000_000)
    }
    func benchmark(frames: Int) async throws {
      guard let service = m.services.first, let tool = service["tools"].rows.first, m.online else {
        throw GatewayError("Catalog missing")
      }
      m.go(.connections)
      await settle()
      try press("expand-" + service.id)
      await settle()
      guard m.expanded == service.id else { throw GatewayError("Expansion failed") }
      try press("inspect-" + tool.id)
      await settle()
      guard m.inspector?.id == tool.id else { throw GatewayError("Inspector missing") }
      m.inspector = nil
      await settle()
      for rule in [Access.ask, Access.inherit] {
        guard let current = m.service(service.id)?["tools"].rows.first else {
          throw GatewayError("Row missing")
        }
        var edit = RuleEdit(current)
        edit.choice = rule
        m.commit(edit)
        await settle()
        guard m.error.isEmpty, let confirmed = m.service(service.id)?["tools"].rows.first,
          Access(confirmed["override"]) == rule
        else { throw GatewayError("Policy did not persist") }
      }
      m.refreshTools(service)
      await settle()
      for mode in ["browser", "cancel", "auto"] {
        m.renew(service, mode: mode)
        await settle()
        guard m.error.isEmpty else { throw GatewayError("Authentication check failed") }
      }
      for size in [
        NSSize(width: 715, height: 501), NSSize(width: 1096, height: 792),
        NSSize(width: 1640, height: 1000), NSSize(width: 970, height: 714),
      ] {
        window.setFrame(NSRect(origin: window.frame.origin, size: size), display: true)
        await settle()
        guard let view = window.contentView, abs(view.bounds.width - size.width) < 2,
          view.bounds.height > size.height - 96
        else { throw GatewayError("Content did not resize") }
      }
      m.query = "atlas project"
      guard m.matches.contains(where: { $0.tool == tool.id }) else {
        throw GatewayError("Search missed tool")
      }
      m.query = ""
      key("down")
      key("right")
      await settle()
      if m.inspector != nil {
        key("escape")
        await settle()
      }
      for i in 0..<frames {
        switch i % 5 {
        case 0: m.query = "project"
        case 1:
          m.query = ""
          m.selection = service.id
        case 2: m.onlyIssues.toggle()
        case 3:
          m.onlyIssues = false
          m.expanded = service.id
        default: m.selection = tool.id
        }
        try await Task.sleep(nanoseconds: 26_000_000)
      }
      guard m.inspector == nil, window.attachedSheet == nil else {
        throw GatewayError("Inspector still open on close")
      }
      try "completed".write(to: root, atomically: true, encoding: .utf8)
      window.performClose(nil)
    }
    func run() async {
      let file = root.appendingPathComponent("action.json")
      let result = root.appendingPathComponent("result.json")
      while !Task.isCancelled {
        try? await Task.sleep(nanoseconds: 25_000_000)
        guard let bytes = try? Data(contentsOf: file),
          let data = try? JSONSerialization.jsonObject(with: bytes)
        else { continue }
        try? FileManager.default.removeItem(at: file)
        let v = Record(data)
        if v["quit"].flag {
          m.clipboard.releaseGlobally()
          window.performClose(nil)
          return
        }
        var reply = [String: Any]()
        do {
          if CommandLine.arguments.contains("--workspace") {
            try await legacy(v)
          } else {
            try await drive(v)
          }
          await settle()
          reply = [
            "services": m.services.map(\.title), "subject": m.user, "workspace": m.target,
            "pending": m.pending.map(\.id), "online": m.online,
            "canEditPolicy": m.online && !m.paired,
            "width": window.frame.width, "height": window.frame.height, "page": m.page.rawValue,
            "status": m.error.isEmpty ? m.status : m.error, "selected": m.selection,
            "details": m.inspector != nil,
            "background": !NSApp.isActive && NSApp.activationPolicy() == .accessory
              && window.ignoresMouseEvents
              && window.level.rawValue < NSWindow.Level.normal.rawValue,
            "confirming": m.decision != nil, "editing": m.edit != nil,
            "clipboard": m.clipboard.string(forType: .string) ?? "", "expanded": m.expanded ?? "",
            "filtered": m.onlyIssues, "matches": m.matches.count, "busy": m.busy, "theme": m.theme,
            "compactRows": m.compactRows, "rawToolNames": m.rawToolNames,
            "attentionFirst": m.attentionFirst, "technical": m.technical,
            "toolFilterEmpty": m.toolFilter.isEmpty, "startPage": m.startPage.rawValue,
            "visible": m.visible.map(\.title), "hasSkill": m.detail["content"].present,
            "observedCount": m.library["seen"].rows.count,
            "observedMark": m.result.text("brand"), "hasReportedName": m.result["reported"].flag,
          ]
          if v["accessibility"].flag {
            // SwiftUI builds its accessibility tree lazily in an inactive app.
            // Request only this process's windows, then let it publish the tree.
            var windows: CFTypeRef?
            _ = AXUIElementCopyAttributeValue(
              AXUIElementCreateApplication(getpid()), kAXWindowsAttribute as CFString, &windows)
            await settle()
            reply["accessibility"] = accessibility()
          }
          if let keys = v["layout"].value as? [String] {
            var geometry = [String: [CGFloat]]()
            for key in keys {
              guard let node = control(key), node.window == window
              else { continue }
              let rect = node.convert(node.bounds, to: nil)
              geometry[key] = [rect.minX, window.frame.height - rect.maxY, rect.width, rect.height]
            }
            reply["layout"] = geometry
          }
          if CommandLine.arguments.contains("--workspace") {
            reply["text"] = legacyText
          }
        } catch { reply["error"] = error.localizedDescription }
        reply["ticket"] = v.text("ticket")
        try? JSONSerialization.data(withJSONObject: reply).write(to: result, options: .atomic)
      }
    }
    // Inspect the mounted hierarchy at click time. When an inspector changes
    // services, SwiftUI may update a departing view after its replacement.
    func control(_ key: String) -> NSView? {
      func find(_ node: NSView) -> NSView? {
        guard !node.isHidden else { return nil }
        if let anchor = node as? ControlProbe.Anchor, anchor.identifierForJourney == key,
          !anchor.bounds.isEmpty
        {
          return anchor
        }
        for subview in node.subviews.reversed() {
          if let found = find(subview) { return found }
        }
        return nil
      }
      for w in [window.attachedSheet, window] {
        if let view = w?.contentView, let found = find(view.superview ?? view), found.window == w {
          return found
        }
      }
      return nil
    }
    func press(_ key: String) throws {
      guard let v = control(key), let w = v.window else {
        throw GatewayError("Missing control \(key) on \(m.page.rawValue). " + m.error)
      }
      v.scrollToVisible(v.bounds)
      w.contentView?.layoutSubtreeIfNeeded()
      let point = v.convert(NSPoint(x: v.bounds.midX, y: v.bounds.midY), to: nil)
      let stamp = ProcessInfo.processInfo.systemUptime
      func make(_ type: NSEvent.EventType) -> NSEvent {
        NSEvent.mouseEvent(
          with: type, location: point, modifierFlags: [], timestamp: stamp,
          windowNumber: w.windowNumber, context: nil, eventNumber: 1, clickCount: 1, pressure: 1)!
      }
      NSApp.postEvent(make(.leftMouseUp), atStart: true)
      // Deliver the synthetic click inside this process without asking the
      // application to activate or to order its window in front.
      w.sendEvent(make(.leftMouseDown))
    }
    func key(_ key: String) {
      let w = NSApp.keyWindow ?? window
      let code: [String: UInt16] = [
        "down": 125, "up": 126, "left": 123, "right": 124, "return": 36, "escape": 53, "tab": 48,
      ]
      let chars = String(key.split(separator: "-").last ?? "")
      var modifiers: NSEvent.ModifierFlags = []
      if key.contains("cmd-") { modifiers.insert(.command) }
      if key.contains("shift-") { modifiers.insert(.shift) }
      if let event = NSEvent.keyEvent(
        with: .keyDown, location: .zero, modifierFlags: modifiers,
        timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: w.windowNumber, context: nil,
        characters: chars, charactersIgnoringModifiers: chars, isARepeat: false,
        keyCode: code[key] ?? 0)
      {
        NSApp.sendEvent(event)
      }
    }
    // Traverse only our own window. Return aggregate roles, never raw field values.
    func accessibility() -> [String: Int] {
      var counts = [String: Int]()
      var seen = Set<ObjectIdentifier>()
      func property(_ object: NSObject, _ name: String) -> AnyObject? {
        let selector = NSSelectorFromString(name)
        guard object.responds(to: selector) else { return nil }
        return object.perform(selector)?.takeUnretainedValue()
      }
      func inspect(_ obj: NSObject, depth: Int) {
        guard depth < 32, seen.count < 2500, seen.insert(ObjectIdentifier(obj)).inserted else {
          return
        }
        let role = property(obj, "accessibilityRole") as? String ?? ""
        if !role.isEmpty { counts[role, default: 0] += 1 }
        if property(obj, "accessibilitySubrole") as? String == "AXSearchField" {
          counts["search", default: 0] += 1
        }
        let label =
          (property(obj, "accessibilityLabel") as? String)
          ?? (property(obj, "accessibilityTitle") as? String) ?? ""
        if !label.isEmpty { counts["named", default: 0] += 1 }
        if let children = property(obj, "accessibilityChildren") as? [NSObject] {
          for child in children { inspect(child, depth: depth + 1) }
        }
      }
      inspect(window, depth: 0)
      return counts
    }
    func pressDecision(_ accept: Bool) throws {
      guard let prompt = m.decision else { throw GatewayError("Missing final confirmation") }
      let title = accept ? prompt.button : "Cancel"
      func button(_ view: NSView) -> NSButton? {
        if let b = view as? NSButton, b.title == title, b.isEnabled { return b }
        for child in view.subviews {
          if let b = button(child) { return b }
        }
        return nil
      }
      for parent in NSApp.windows where parent.isVisible || parent == window.attachedSheet {
        if let content = parent.contentView, let control = button(content) {
          control.performClick(nil)
          return
        }
      }
      throw GatewayError("No visible confirmation button for " + title)
    }
    func drive(_ v: Record) async throws {
      if let page = Page(rawValue: v.text("startPage")) { m.startPage = page }
      if let appearance = v["appearance"].value as? String { m.theme = appearance }
      if let target = v["switchTo"].value as? String { m.switchTo(target) }
      if let key = v["key"].value as? String { self.key(key) }
      if let mode = v["auth"].value as? String, let s = m.service(v.text("address")) {
        m.renew(s, mode: mode)
      }
      if let name = v["serviceName"].value as? String {
        m.setup.name = name
        m.setup.endpoint = v.text("endpoint")
      }
      if let fields = v["newSkill"].value as? [String], fields.count == 3 {
        m.draftName = fields[0]
        m.draftDescription = fields[1]
        m.draftInstructions = fields[2]
      }
      if let fields = v["invitation"].value as? [String], fields.count == 5,
        m.route == .panel(.pair)
      {
        m.pairing = PairingInput(
          name: fields[0], url: fields[1], device: fields[2], caFile: fields[3], code: fields[4])
      }
      if let text = v["iconQuery"].value as? String { m.iconQuery = text }
      if let text = v["listFilter"].value as? String { m.filterCatalog(text) }
      if let text = v["toolFilter"].value as? String { m.toolFilter = text }
      if let text = v["iconURL"].value as? String {
        m.clearIconDraft()
        m.iconDraft.url = text
      }
      if let file = v["iconFile"].value as? String {
        m.importIcon(file: URL(fileURLWithPath: file))
      }
      if let marker = v["press"].value as? String { try press(marker) }
      if let q = v["search"].value as? String {
        m.query = q
        m.focusSearch = !q.isEmpty
      }
      if v["cancelDecision"].flag || v["confirmDecision"].flag {
        try pressDecision(v["confirmDecision"].flag)
      }
      if let target = v["editPolicy"].value as? String {
        guard let tool = m.services.flatMap({ $0["tools"].rows }).first(where: { $0.id == target })
        else { throw GatewayError("Missing tool") }
        m.editAccess(tool)
      }
      if let choice = Access(rawValue: v.text("choosePolicy")) { m.edit?.choice = choice }
      if v["savePolicy"].flag {
        guard let rule = m.edit else { throw GatewayError("No rule editor") }
        m.commit(rule)
      }
      if let sizes = v["size"].value as? [Int], sizes.count == 2 {
        window.setFrame(
          NSRect(
            x: window.frame.minX, y: window.frame.minY, width: CGFloat(sizes[0]),
            height: CGFloat(sizes[1])), display: true)
        window.contentView?.layoutSubtreeIfNeeded()
      }
      if let name = v["capture"].value as? String {
        guard #available(macOS 26.0, *),
          name.range(of: "^[a-z0-9-]+$", options: .regularExpression) != nil
        else { throw GatewayError("Capture unsupported") }
        try await capture(name)
      }
      if let expected = v["waitFor"].value as? String, expected != m.page.rawValue {
        throw GatewayError("Unexpected page " + m.page.rawValue)
      }
    }

    @available(macOS 26.0, *)
    func capture(_ name: String) async throws {
      try await Task.sleep(nanoseconds: 310_000_000)
      let mine = try await SCShareableContent.currentProcess
      guard let win = mine.windows.first(where: { $0.windowID == CGWindowID(window.windowNumber) })
      else { throw GatewayError("No app window") }
      let cfg = SCStreamConfiguration()
      cfg.width = Int(window.frame.width) * 2
      cfg.height = Int(window.frame.height) * 2
      cfg.showsCursor = false
      cfg.ignoreShadowsSingleWindow = true
      let image = try await SCScreenshotManager.captureImage(
        contentFilter: SCContentFilter(desktopIndependentWindow: win), configuration: cfg)
      guard let png = NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:])
      else { throw GatewayError("Cannot encode screenshot") }
      try png.write(to: root.appendingPathComponent(name + ".png"), options: .atomic)
    }

    // Keep the original developer-window regression protocol for final_e2e.py.
    // Commands call the same model actions used by the SwiftUI controls.
    func legacy(_ v: Record) async throws {
      if v["tab"].present {
        legacyTab = v["tab"].number
        await m.reload()
        switch legacyTab {
        case 0:
          m.go(.approvals)
          legacyReview = m.pending.first ?? Record()
        case 1:
          m.developer = .accounts
          m.go(.developer)
        case 2:
          m.toolPath = ""
          m.developer = .playground
          m.go(.developer)
        case 3:
          m.developer = .health
          m.go(.developer)
        case 4:
          m.developer = .changes
          m.go(.developer)
        default: break
        }
        await settle()
      }
      if let target = v["target"].value as? String {
        if legacyTab == 1, let app = m.desk["apps"].rows.first(where: { $0.text("slug") == target })
        {
          m.chooseApp(app)
          rollbackID = ""
        } else if legacyTab == 2 {
          m.toolPath = target
          m.input = "{}"
          m.inspect(target)
          await settle()
          legacyText = m.inspector?.pretty ?? ""
          m.inspector = nil
          return
        }
      }
      if v["version"].present { m.deployment = v.text("version") }
      if v["input"].present {
        if m.toolPath.isEmpty && legacyTab == 2 {
          m.code = v.text("input")
        } else {
          m.input = v.text("input")
        }
      }
      if v["click"].present {
        let n = v["click"].number
        if legacyTab == 0 {
          m.decide(legacyReview, action: n == 0 ? "accept" : "decline", scope: "once", fields: [:])
        } else if legacyTab == 1 {
          if n == 2 {
            if rollbackID == m.deployment && !rollbackID.isEmpty {
              m.rollback(m.appID, to: rollbackID)
            } else {
              rollbackID = m.deployment
            }
          } else {
            m.linkAccount(n == 0)
          }
        } else if legacyTab == 2 {
          if n == 1 {
            m.go(.approvals)
            legacyTab = 0
            legacyReview = m.pending.first ?? Record()
          } else {
            m.run()
          }
        }
        await settle()
      }
      switch legacyTab {
      case 0: legacyText = m.error.isEmpty ? legacyReview.pretty : m.error
      case 1: legacyText = m.app?.pretty ?? ""
      case 2: legacyText = m.output
      case 3: legacyText = m.desk["health"].pretty
      default: legacyText = m.desk["changes"].pretty
      }
    }
  }
#endif
