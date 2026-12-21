import AppKit
import CoreText
import SwiftUI

/// Fixed bundle assets only. App names, URLs and unverified client metadata
/// never supply an image, a file path or a network location.
enum MarkBook {
  static let index: Record = read("index")
  private static let marks = read("marks")
  private static let images: NSCache<NSString, NSImage> = {
    let cache = NSCache<NSString, NSImage>()
    cache.countLimit = 64
    return cache
  }()

  static func installFont() {
    if let url = Bundle.main.url(forResource: "Geist-Variable", withExtension: "ttf") {
      CTFontManagerRegisterFontsForURL(url as CFURL, .process, nil)
    }
  }
  private static func read(_ name: String) -> Record {
    guard let url = Bundle.main.url(forResource: name, withExtension: "json"),
      let bytes = try? Data(contentsOf: url, options: .mappedIfSafe),
      let value = try? JSONSerialization.jsonObject(with: bytes)
    else { return Record() }
    return Record(value)
  }
  static func load(_ id: String) -> NSImage? {
    guard index["names"][id].present else { return nil }
    if let image = images.object(forKey: id as NSString) { return image }
    guard let data = Data(base64Encoded: marks.text(id)), let image = NSImage(data: data) else {
      return nil
    }
    images.setObject(image, forKey: id as NSString)
    return image
  }
  static func client(_ id: String) -> String {
    switch id {
    case "claude-code": return "claudecode"
    case "claude-desktop": return "claude"
    case "gemini": return "geminicli"
    default: return id
    }
  }
  static func recognize(_ raw: String) -> String {
    guard let url = URLComponents(string: raw), url.scheme?.lowercased() == "https",
      url.user == nil, url.password == nil, url.port == nil || url.port == 443,
      var host = url.host?.lowercased()
    else { return "generic" }
    if host.hasSuffix(".") { host.removeLast() }
    if host.hasPrefix("www.") { host.removeFirst(4) }
    let path = url.percentEncodedPath.lowercased().split(separator: "/").prefix(2)
    for n in (0...path.count).reversed() {
      let key = ([host] + path.prefix(n).map(String.init)).joined(separator: "/")
      if let id = index["hosts"][key].value as? String { return id }
    }
    if host.hasSuffix(".slack.com") && host.split(separator: ".").count == 3 { return "slack" }
    return "generic"
  }
}

struct ProductMark: View {
  let id: String
  var size: CGFloat = 32
  var fallback = "server.rack"
  var body: some View {
    Group {
      if let picture = MarkBook.load(id) {
        Image(nsImage: picture).resizable().interpolation(.high).scaledToFit().padding(size * 0.18)
          .background(Color.white)
      } else {
        Image(systemName: fallback).font(.system(size: size * 0.46, weight: .medium))
          .foregroundStyle(.secondary).frame(width: size, height: size).background(
            .primary.opacity(0.05))
      }
    }.frame(width: size, height: size).clipShape(RoundedRectangle(cornerRadius: size * 0.26))
      .overlay(RoundedRectangle(cornerRadius: size * 0.26).strokeBorder(.primary.opacity(0.11)))
      .accessibilityHidden(true)
  }
}
extension Record {
  var mark: String { text("brand", "generic") }
  var providerIdentity: String {
    if let name = self["providerAccount"].value as? String { return name }
    if text("accountMode") == "individual" {
      return loginNeeded ? "Sign in required" : "Your provider account"
    }
    switch self["auth"].text("state") {
    case "unavailable": return "No sign-in needed"
    case "local": return "Local app"
    case "shared": return "Workspace connection"
    case "sign_in_required", "expired", "failed": return "Sign in required"
    default: return "Identity unavailable"
    }
  }
  var loginNeeded: Bool {
    ["sign_in_required", "failed", "expired"].contains(self["auth"].text("state"))
  }
  var connectionState: String {
    if status == "Connected" {
      return self["tools"].rows.contains(where: { $0["changed"].flag }) ? "Review changes" : "Ready"
    }
    return status
  }
  var creator: String {
    switch text("addedBy") {
    case "": return "Not recorded"
    case "local": return "Gateway owner"
    default: return text("addedBy")
    }
  }
  var availableCount: Int {
    self["tools"].rows.reduce(0) { $0 + ($1.text("policy") == "block" ? 0 : 1) }
  }
}

struct IdentityRow: View {
  let icon: String, title: String, detail: String
  var caption = ""
  var fallback = "server.rack"
  let action: () -> Void
  var body: some View {
    Button(action: action) {
      HStack(spacing: 13) {
        ProductMark(id: icon, size: 34, fallback: fallback)
        VStack(alignment: .leading, spacing: 3) {
          Text(title).font(.system(size: 14, weight: .semibold)).lineLimit(2)
          Text(detail).font(.callout).foregroundStyle(.secondary).lineLimit(3)
        }
        Spacer()
        if !caption.isEmpty { Text(caption).font(.callout).foregroundStyle(.secondary) }
        Image(systemName: "chevron.right").font(.caption.bold()).foregroundStyle(.tertiary)
      }.padding(14).contentShape(Rectangle())
    }.buttonStyle(.plain)
  }
}
