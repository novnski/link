import AppKit
import SwiftUI

extension Workspace {
  var toolRows: [Record] {
    if case .service(let address) = route { return service(address)?["tools"].rows ?? [] }
    return []
  }
  var keyboardRows: [Record] {
    switch route {
    case .page(.connections):
      return visible.flatMap { service -> [Record] in
        [service] + (expanded == service.id ? service["tools"].rows : [])
      }
    case .service: return toolRows
    case .page(.skills): return skills
    case .page(.agents): return connected
    case .page(.approvals): return pending
    case .page(.activity): return events
    default: return []
    }
  }
  func key(_ value: String) -> Bool {
    if value == "escape" {
      if decision != nil { decision = nil } else { back() }
      return true
    }
    if decision != nil { return false }
    if var editing = edit {
      if let n = Int(value), (1...4).contains(n) {
        editing.choice = Access.allCases[n - 1]
        edit = editing
        return true
      }
      if value == "return" {
        commit(editing)
        return true
      }
      return false
    }
    if value == "cmd-shift-c" {
      if let inspector {
        copy(inspector.pretty)
        return true
      }
      if !selection.isEmpty {
        copy(selection)
        return true
      }
    }
    if inspector != nil { return false }
    switch value {
    case "cmd-f", "cmd-k", "/":
      focusSearch = true
      return true
    case "cmd-v":
      guard let text = clipboard.string(forType: .string) else { return false }
      focusSearch = true
      query = String(text.prefix(4096))
      return true
    case "cmd-r":
      refresh()
      return true
    case "cmd-j":
      if paired { openConsole() } else { go(.developer) }
      return true
    case "cmd-p":
      if let target = keyboardRows.first(where: { $0.id == selection }) ?? service(selection) {
        editAccess(target)
      }
      return true
    case "cmd-shift-r":
      if let s = services.first(where: { $0.id == selection || selection.hasPrefix($0.id + ".") }) {
        refreshTools(s)
      }
      return true
    default: break
    }
    if let n = Int(value), (1...7).contains(n) {
      go(Page.allCases[n - 1])
      return true
    }
    let rows = keyboardRows
    let ids = searching ? matches.map(\.id) : rows.map(\.id)
    if ["first", "last", "page-up", "page-down"].contains(value) && !ids.isEmpty {
      let i = ids.firstIndex(of: selection) ?? 0
      switch value {
      case "first": selection = ids[0]
      case "last": selection = ids[ids.count - 1]
      case "page-up": selection = ids[max(0, i - 8)]
      default: selection = ids[min(ids.count - 1, i + 8)]
      }
      return true
    }
    if value == "up" || value == "down" {
      guard !ids.isEmpty else { return false }
      let i = ids.firstIndex(of: selection) ?? (value == "up" ? ids.count : -1)
      selection = ids[min(max(i + (value == "down" ? 1 : -1), 0), ids.count - 1)]
      return true
    }
    if value == "return" && searching {
      if let result = matches.first(where: { $0.id == selection }) ?? matches.first {
        select(result)
      }
      return true
    }
    if case .service = route, value == "left" {
      back()
      return true
    }
    if !rows.isEmpty, ["return", "right", "left", "tab"].contains(value) {
      let row = rows.first(where: { $0.id == selection }) ?? rows[0]
      switch page {
      case .connections:
        if let s = service(row.id) {
          if value == "left" {
            expanded = nil
            selection = s.id
          } else if value == "right" || value == "tab" {
            expanded = s.id
            selection = s["tools"].rows.first?.id ?? s.id
          } else {
            open(.service(s.id))
          }
        } else if value == "left" || value == "tab" {
          selection = expanded ?? ""
        } else {
          inspect(row.id)
        }
      case .skills: open(.skill(row.id))
      case .agents: open(.agent(row.id))
      case .approvals: open(.review(row.id))
      case .activity: open(.event(row.id))
      default: return false
      }
      return true
    }
    if value == "return", page == .home, let p = pending.first {
      open(.review(p.id))
      return true
    }
    return false
  }
  func openConsole() {
    guard online, var c = URLComponents(string: paired ? endpoint : library.text("console")),
      c.scheme == "https",
      c.host != nil
    else { return }
    c.path = "/console"
    c.query = nil
    c.fragment = nil
    if let url = c.url { NSWorkspace.shared.open(url) }
  }
  func installKeys() {
    guard monitor == nil else { return }
    monitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
      guard let self else { return event }
      let editor = NSApp.keyWindow?.firstResponder is NSTextView
      let mods = event.modifierFlags.intersection([.command, .control, .shift, .option])
      if mods.contains(.option) { return event }
      var k = event.charactersIgnoringModifiers?.lowercased() ?? ""
      switch event.keyCode {
      case 53: k = "escape"
      case 125: k = "down"
      case 126: k = "up"
      case 123: k = "left"
      case 124: k = "right"
      case 36, 76: k = "return"
      case 48: k = "tab"
      case 115: k = "first"
      case 119: k = "last"
      case 116: k = "page-up"
      case 121: k = "page-down"
      default: break
      }
      if mods.contains(.command) || mods.contains(.control) {
        // Selectable SwiftUI Text may have no NSTextView first responder.
        if k == "c" && !mods.contains(.shift) { return event }
        if editor && ["a", "c", "v", "x", "z"].contains(k) { return event }
        k = (mods.contains(.shift) ? "cmd-shift-" : "cmd-") + k
      } else if editor && k != "escape" && !(searching && ["up", "down", "return"].contains(k)) {
        return event
      }
      if key(k) { return nil }
      if !editor, !mods.contains(.command), !mods.contains(.control), decision == nil, edit == nil,
        inspector == nil, page == .connections, let chars = event.characters,
        chars.unicodeScalars.allSatisfy({
          !CharacterSet.controlCharacters.contains($0)
            && !CharacterSet.illegalCharacters.contains($0)
        }),
        chars.first?.isLetter == true
      {
        focusSearch = true
        query += chars
        return nil
      }
      return event
    }
  }
}
