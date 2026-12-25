import SwiftUI

var panelFill: AnyShapeStyle {
  if #available(macOS 14, *) { return AnyShapeStyle(.background.secondary) }
  return AnyShapeStyle(Color(nsColor: .controlBackgroundColor))
}

struct BadgeIcon: View {
  var sf: String
  var tint: Color
  var body: some View {
    Image(systemName: sf).font(.system(size: 17, weight: .medium))
      .foregroundStyle(tint).frame(width: 36, height: 36)
      .background(tint.opacity(0.13), in: RoundedRectangle(cornerRadius: 10))
  }
}
struct Jump: View {
  var symbol: String
  var tint: Color
  var name: String
  var detail: String
  var caption: String
  var action: () -> Void
  @State private var hover = false
  var body: some View {
    Button(action: action) {
      HStack(spacing: 14) {
        BadgeIcon(sf: symbol, tint: tint)
        VStack(alignment: .leading, spacing: 4) {
          Text(name).font(.system(size: 14, weight: .semibold))
          Text(detail).foregroundStyle(.secondary).font(.system(size: 13))
        }
        Spacer()
        if !caption.isEmpty { Text(caption).foregroundStyle(.secondary) }
        Image(systemName: "chevron.right").foregroundStyle(.tertiary).font(.caption.bold())
      }.padding(.horizontal, 14).padding(.vertical, 13).contentShape(Rectangle())
    }.buttonStyle(.plain).background(.primary.opacity(hover ? 0.055 : 0)).onHover { hover = $0 }
  }
}
struct Cluster<Content: View>: View {
  let title: String
  @ViewBuilder var content: () -> Content
  var body: some View {
    VStack(alignment: .leading, spacing: 9) {
      if !title.isEmpty { Text(title).font(.headline).padding(.leading, 2) }
      VStack(spacing: 0) { content() }.frame(maxWidth: .infinity, alignment: .leading)
        .background(panelFill, in: RoundedRectangle(cornerRadius: 15))
        .overlay(
          RoundedRectangle(cornerRadius: 15).strokeBorder(.primary.opacity(0.075), lineWidth: 1)
        )
        .clipShape(RoundedRectangle(cornerRadius: 15))
    }
  }
}

struct Heading: View {
  var title: String
  var note: String
  init(_ title: String, _ note: String) {
    self.title = title
    self.note = note
  }
  var body: some View {
    VStack(alignment: .leading, spacing: 5) {
      Text(title).font(.system(size: 25, weight: .bold)).tracking(-0.6).accessibilityAddTraits(
        .isHeader)
      if !note.isEmpty {
        Text(note).foregroundStyle(.secondary).font(.system(size: 14)).fixedSize(
          horizontal: false, vertical: true)
      }
    }
  }
}

struct Facts: View {
  let title: String
  let pairs: [(String, String)]
  init(_ title: String, _ pairs: [(String, String)]) {
    self.title = title
    self.pairs = pairs.filter { !$0.1.isEmpty }
  }
  var body: some View {
    if !pairs.isEmpty {
      Cluster(title: title) {
        VStack(spacing: 13) {
          ForEach(Array(pairs.enumerated()), id: \.offset) { index, item in
            if index > 0 { Divider() }
            HStack(alignment: .firstTextBaseline, spacing: 24) {
              Text(item.0).foregroundStyle(.secondary)
              Spacer()
              Text(item.1).multilineTextAlignment(.trailing).textSelection(.enabled).fixedSize(
                horizontal: false, vertical: true)
            }
          }
        }.padding(16)
      }
    }
  }
}
struct CodeBlock: View {
  var text: String
  var body: some View {
    Text(text).font(.system(.body, design: .monospaced)).textSelection(.enabled)
      .frame(maxWidth: .infinity, alignment: .leading).padding(16)
      .background(panelFill, in: RoundedRectangle(cornerRadius: 13))
  }
}
struct JSONEditor: View {
  let title: String
  @Binding var text: String
  var body: some View {
    VStack(alignment: .leading, spacing: 8) {
      Text(title).font(.headline)
      TextEditor(text: $text).font(.system(.body, design: .monospaced)).disableAutocorrection(true)
        .padding(8).frame(minHeight: 100, maxHeight: 210)
        .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(.quaternary))
        .accessibilityLabel(title)
    }
  }
}
extension View {
  @ViewBuilder func controlID(_ name: String) -> some View {
    #if LINK_JOURNEY
      accessibilityIdentifier(name).background(ControlProbe(name: name))
    #else
      accessibilityIdentifier(name)
    #endif
  }
  func selected(_ active: Bool) -> some View {
    background(active ? Color.accentColor.opacity(0.13) : Color.clear)
  }
}
func shortTime(_ raw: String) -> String {
  if raw.isEmpty { return "" }
  let format = Date.ISO8601FormatStyle(includingFractionalSeconds: raw.contains("."))
  guard let date = try? format.parse(raw) else { return raw }
  return date.formatted(date: .abbreviated, time: .standard)
}

/// A one-point inside stroke keeps both edges on the pixel grid at 1x and 2x.
struct QuietAction: ButtonStyle {
  @Environment(\.isEnabled) private var enabled
  @Environment(\.colorScheme) private var scheme
  @Environment(\.colorSchemeContrast) private var contrast
  func makeBody(configuration: Configuration) -> some View {
    let shape = RoundedRectangle(cornerRadius: 7, style: .continuous)
    let stroke: Double = contrast == .increased ? 0.68 : (scheme == .dark ? 0.22 : 0.16)
    return configuration.label
      .font(.custom("Geist", size: 13).weight(.medium)).foregroundStyle(.primary)
      .padding(.horizontal, 10).frame(minHeight: 29)
      .background(
        shape.fill(.primary.opacity(configuration.isPressed ? 0.12 : scheme == .dark ? 0.045 : 0))
      )
      .overlay(shape.strokeBorder(.primary.opacity(stroke), lineWidth: 1)).contentShape(shape)
      .opacity(enabled ? 1 : 0.5)
  }
}

func matchesTerms(_ query: String, _ fields: [String]) -> Bool {
  let terms = query.split(whereSeparator: \.isWhitespace)
  if terms.isEmpty { return true }
  let text = fields.joined(separator: " ")
  return terms.allSatisfy { text.localizedCaseInsensitiveContains(String($0)) }
}

struct ListSearch: View {
  let prompt: String
  @Binding var text: String
  @FocusState private var focused: Bool
  var body: some View {
    HStack(spacing: 7) {
      Image(systemName: "magnifyingglass").foregroundStyle(.secondary).accessibilityHidden(true)
      TextField(prompt, text: $text).textFieldStyle(.plain).focused($focused)
        .accessibilityLabel(prompt)
      if !text.isEmpty {
        Button {
          text = ""
          focused = true
        } label: {
          Image(systemName: "xmark.circle.fill").foregroundStyle(.secondary)
        }.buttonStyle(.plain).accessibilityLabel("Clear search")
      }
    }.font(.system(size: 13)).padding(.horizontal, 9).frame(height: 31)
      .background(.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 7))
      .overlay(
        RoundedRectangle(cornerRadius: 7).strokeBorder(
          focused ? Color.accentColor : .primary.opacity(0.12), lineWidth: focused ? 2 : 1))
  }
}

struct PaneHeader: View {
  let title: String
  var caption = ""
  var body: some View {
    HStack(alignment: .firstTextBaseline) {
      Text(title).font(.system(size: 14, weight: .semibold)).accessibilityAddTraits(.isHeader)
      Spacer(minLength: 6)
      if !caption.isEmpty { Text(caption).foregroundStyle(.secondary).font(.callout) }
    }.frame(maxWidth: .infinity, alignment: .leading)
  }
}

struct EmptyPane: View {
  let symbol: String
  let title: String
  var message = ""
  var body: some View {
    VStack(spacing: 9) {
      Image(systemName: symbol).font(.system(size: 25)).foregroundStyle(.secondary)
      Text(title).font(.headline)
      if !message.isEmpty {
        Text(message).foregroundStyle(.secondary).font(.callout)
          .fixedSize(horizontal: false, vertical: true)
      }
    }.multilineTextAlignment(.center).padding(22).frame(maxWidth: .infinity)
  }
}

struct DetailFacts: View {
  let items: [(String, String)]
  var body: some View {
    Grid(alignment: .leading, horizontalSpacing: 18, verticalSpacing: 7) {
      ForEach(Array(items.filter { !$0.1.isEmpty }.enumerated()), id: \.offset) { _, row in
        GridRow(alignment: .firstTextBaseline) {
          Text(row.0).foregroundStyle(.secondary)
          Text(row.1).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
      }
    }.font(.callout).frame(maxWidth: .infinity, alignment: .leading)
  }
}
