import AppKit
import CoreImage
import SwiftUI

/// Live icon renderer for Dynamic (macOS Tahoe native), Classic, Stealth (monochrome), and Obsidian app icons.
@MainActor
enum CloakAppIconRenderer {
    private static let ciContext = CIContext(options: [.useSoftwareRenderer: false])
    private static var cache: [CloakAppIconStyle: NSImage] = [:]

    private static var baseIcon: NSImage {
        if let named = Bundle.main.infoDictionary?["CFBundleIconFile"] as? String,
           let img = Bundle.main.image(forResource: named) { return img }
        if let img = NSImage(named: NSImage.applicationIconName) { return img }
        return NSApp?.applicationIconImage ?? NSImage(size: NSSize(width: 128, height: 128))
    }

    static func previewImage(for style: CloakAppIconStyle) -> NSImage {
        if let cached = cache[style] { return cached }
        let base = baseIcon
        let rendered: NSImage = switch style {
        case .dynamic, .classic: base
        case .stealth: filter(base, saturation: 0.0, brightness: 0.02, contrast: 1.12) ?? base
        case .obsidian: filter(base, saturation: 0.14, brightness: -0.22, contrast: 1.28) ?? base
        }
        cache[style] = rendered
        return rendered
    }

    static func apply(style: CloakAppIconStyle) {
        guard let app = NSApp else { return }
        switch style {
        case .dynamic: app.applicationIconImage = nil
        case .classic, .stealth, .obsidian: app.applicationIconImage = previewImage(for: style)
        }
    }

    private static func filter(_ image: NSImage, saturation: Double, brightness: Double, contrast: Double) -> NSImage? {
        guard let tiff = image.tiffRepresentation, let ci = CIImage(data: tiff),
              let f = CIFilter(name: "CIColorControls") else { return nil }
        f.setValue(ci, forKey: kCIInputImageKey)
        f.setValue(saturation, forKey: kCIInputSaturationKey)
        f.setValue(brightness, forKey: kCIInputBrightnessKey)
        f.setValue(contrast, forKey: kCIInputContrastKey)
        guard let out = f.outputImage, let cg = ciContext.createCGImage(out, from: ci.extent) else { return nil }
        return NSImage(cgImage: cg, size: image.size)
    }
}

extension CloakSurfaceTheme {
    func canvasColor(for scheme: ColorScheme) -> Color {
        let rgb = scheme == .dark ? darkDefaultCanvas : previewCanvas
        return Color(red: rgb.r, green: rgb.g, blue: rgb.b)
    }
    var accentColor: Color { Color(red: accentRGB.r, green: accentRGB.g, blue: accentRGB.b) }
    var dotPalette: [Color] {
        switch self {
        case .neutral: [.primary.opacity(0.6), .red, .orange, .yellow, .green, .blue, .purple, .gray]
        case .warmPaper: [.brown, .red, .orange, .yellow, .green, .teal, .indigo, .gray]
        case .coastalLinen: [.teal, .blue, .cyan, .mint, .indigo, .orange, .pink, .gray]
        case .highContrast: [.primary, .blue, .green, .orange, .red, .purple, .teal, .secondary]
        case .abyssalSlate: [.mint, .teal, .cyan, .blue, .indigo, .purple, .orange, .gray]
        case .warmCharcoal: [.orange, .yellow, .red, .brown, .mint, .teal, .purple, .gray]
        case .oledMidnight: [.blue, .cyan, .purple, .pink, .green, .orange, .yellow, .gray]
        }
    }
}

/// Applies the chosen Light/Dark surface theme, Classic vs Glass chrome, and optional accent tinting.
struct CloakThemeSurfaceModifier: ViewModifier {
    var settings: AppSettings = .standard
    @Environment(\.colorScheme) private var colorScheme

    func body(content: Content) -> some View {
        let active = colorScheme == .dark ? settings.darkTheme : settings.lightTheme
        let tintedAccent: Color? = (settings.tintWithTheme && active != .neutral) ? active.accentColor : nil
        let showOpaqueCanvas = settings.interfaceStyle == .classic || active != .neutral
        content
            .background {
                if showOpaqueCanvas {
                    active.canvasColor(for: colorScheme)
                        .opacity(settings.interfaceStyle == .classic ? 1.0 : (colorScheme == .dark ? 0.55 : 0.45))
                        .ignoresSafeArea()
                }
            }
            .tint(tintedAccent)
    }
}

extension View {
    func cloakThemeSurface(_ settings: AppSettings = .standard) -> some View { modifier(CloakThemeSurfaceModifier(settings: settings)) }

    @ViewBuilder func scrollEdgeEffectStyleSoftIfAvailable() -> some View {
        if #available(macOS 26.0, *) { self.scrollEdgeEffectStyle(.soft, for: .all) } else { self }
    }
}

/// System Settings / Rex-style colored rounded-square sidebar icon.
struct RexSquircleIcon: View {
    let symbol: String; let topColor: Color; let bottomColor: Color; var size: CGFloat = 22
    init(_ symbol: String, _ top: Color, _ bottom: Color? = nil, size: CGFloat = 22) {
        self.symbol = symbol; self.topColor = top; self.bottomColor = bottom ?? top.opacity(0.78); self.size = size
    }
    var body: some View {
        RoundedRectangle(cornerRadius: size * 0.27, style: .continuous)
            .fill(LinearGradient(colors: [topColor, bottomColor], startPoint: .top, endPoint: .bottom))
            .overlay(RoundedRectangle(cornerRadius: size * 0.27, style: .continuous).strokeBorder(Color.white.opacity(0.18), lineWidth: 0.5))
            .overlay(Image(systemName: symbol).font(.system(size: size * 0.54, weight: .semibold)).foregroundStyle(.white))
            .frame(width: size, height: size).accessibilityHidden(true)
    }
}

/// Rex-style centered empty-state card with optional trailing capsule CTA directly below.
struct RexEmptyStateCard: View {
    let symbol: String; let title: String; let message: String
    var actionTitle: String? = nil; var actionDisabled = false; var action: (() -> Void)? = nil

    var body: some View {
        VStack(alignment: .trailing, spacing: 10) {
            VStack(spacing: 8) {
                Image(systemName: symbol).font(.system(size: 32, weight: .light)).foregroundStyle(.secondary.opacity(0.75)).accessibilityHidden(true)
                Text(title).font(.headline)
                Text(message).font(.callout).foregroundStyle(.secondary).multilineTextAlignment(.center).fixedSize(horizontal: false, vertical: true).frame(maxWidth: 340)
            }
            .frame(maxWidth: .infinity).padding(.vertical, 26).padding(.horizontal, 16)
            .background(Color.primary.opacity(0.045), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Color.primary.opacity(0.08), lineWidth: 0.75))
            if let actionTitle, let action {
                Button(actionTitle, action: action).controlSize(.regular).buttonStyle(.bordered).clipShape(Capsule()).disabled(actionDisabled)
            }
        }
    }
}

/// Search index across all Cloak Settings panes for instant sidebar search.
struct SettingsSearchEntry: Identifiable, Hashable {
    let id: String; let title: String; let subtitle: String; let tab: SettingsView.GeneralSubTab; let keywords: [String]
    func matches(_ query: String) -> Bool {
        let q = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !q.isEmpty else { return true }
        return title.lowercased().contains(q) || subtitle.lowercased().contains(q)
            || tab.title.lowercased().contains(q) || keywords.contains { $0.contains(q) }
    }
}

enum SettingsSearchIndex {
    static let all: [SettingsSearchEntry] = [
        .init(id: "upd", title: "Software Updates & Channel", subtitle: "Check for signed updates, auto-check, and Stable/Beta channel", tab: .preferences, keywords: ["sparkle", "beta", "stable", "version", "update"]),
        .init(id: "conn", title: "Connections (Security Profile) & Tor", subtitle: "Switch between Local only, Anon only, and All modes or start/stop Tor", tab: .preferences, keywords: ["tor", "onion", "start tor", "stop tor", "local", "anon", "cloud", "profile", "security"]),
        .init(id: "fw", title: "Firewall Preset", subtitle: "Standard, Strict, or Custom disclosure rules for connected apps", tab: .preferences, keywords: ["secrets", "pii", "mask", "rules", "tripwire"]),
        .init(id: "label", title: "Device Label", subtitle: "Name this Mac for Companion pairing, Darkbloom, and Taskmarket", tab: .preferences, keywords: ["client", "hostname", "device", "name", "companion"]),
        .init(id: "remctl", title: "Remote Control", subtitle: "Allow paired phones and external links to run actions in Cloak", tab: .preferences, keywords: ["phone", "handoff", "kill switch", "external", "remote"]),
        .init(id: "icon", title: "App Icon & Dock Visibility", subtitle: "Pick Dynamic/Alternate icons and Dock or Menu Bar visibility", tab: .preferences, keywords: ["dock", "menu bar", "stealth", "obsidian", "icon"]),
        .init(id: "login", title: "Launch at Login & Chat History", subtitle: "Start Cloak on login and choose whether chats save on disk", tab: .preferences, keywords: ["startup", "ephemeral", "history", "save"]),
        .init(id: "voice", title: "Offline Voice & Read Aloud", subtitle: "Speak replies aloud and manage offline Kokoro voice downloads", tab: .preferences, keywords: ["tts", "speech", "audio", "kokoro"]),
        .init(id: "regents", title: "Regents Account", subtitle: "Sign in to sync Regents account features", tab: .preferences, keywords: ["account", "login", "sync"]),
        .init(id: "rhost", title: "Remote Hosts", subtitle: "Connect to a Mac Studio or Linux GPU box over HTTP, HTTPS, or SSH", tab: .remoteHosts, keywords: ["ollama", "lan", "tailscale", "ssh", "server", "studio"]),
        .init(id: "otherdev", title: "Use Cloak on Other Devices", subtitle: "Install iOS/Android Companion or Mac, Linux, and Windows builds", tab: .remoteHosts, keywords: ["ios", "android", "iphone", "linux", "windows", "companion", "qr"]),
        .init(id: "sshag", title: "SSH Agent", subtitle: "Choose where SSH tunnel hosts look up keys", tab: .remoteHosts, keywords: ["ssh", "keys", "agent"]),
        .init(id: "appear", title: "Appearance (Auto / Light / Dark)", subtitle: "Override system light or dark appearance for Cloak", tab: .interface, keywords: ["dark mode", "light mode", "color scheme"]),
        .init(id: "glass", title: "Interface Style (Classic / Glass)", subtitle: "Choose crisp opaque Classic surfaces or Tahoe Liquid Glass", tab: .interface, keywords: ["liquid glass", "translucency", "material", "classic"]),
        .init(id: "rail", title: "Sidebar Behavior & Customize Tabs", subtitle: "Auto-collapse on narrow windows and hide unused spheres", tab: .interface, keywords: ["tabs", "rail", "hide", "private", "work", "narrow"]),
        .init(id: "density", title: "Pane Style (Comfortable / Compact)", subtitle: "Tighten chat and list spacing for split-screen coding", tab: .interface, keywords: ["compact", "comfortable", "spacing", "density"]),
        .init(id: "themes", title: "Light & Dark Surface Themes", subtitle: "Curated reading palettes with independent Light/Dark picks", tab: .themes, keywords: ["palette", "warm paper", "oled", "slate", "tint", "theme"]),
        .init(id: "quickbar", title: "Quick Bar & Command Wheel Shortcuts", subtitle: "Global hotkeys, navigation ⌘⌥1–6, and macOS Services", tab: .shortcuts, keywords: ["hotkey", "keyboard", "radial", "services", "command wheel"]),
        .init(id: "notif", title: "Notification Categories & Sound", subtitle: "Per-category alerts for security, downloads, replies, and Work", tab: .notifications, keywords: ["alerts", "sound", "tripwire", "downloads", "taskmarket", "bell"]),
        .init(id: "status", title: "Status & Proofs", subtitle: "Live Tor circuits, model status, receipts, and cryptographic proofs", tab: .status, keywords: ["tor", "proof", "health", "attestation", "receipts"]),
        .init(id: "cover", title: "Cover Traffic", subtitle: "Background Tor cover fetches to blur prompt timing", tab: .advanced, keywords: ["tor", "decoy", "timing", "privacy"]),
        .init(id: "mem", title: "Free Memory & Encrypted KV Cache", subtitle: "Auto-unload idle models and control encrypted prefix cache", tab: .advanced, keywords: ["ram", "unload", "kv", "cache", "shred", "near", "venice"]),
        .init(id: "restore", title: "Restore Defaults", subtitle: "Reset preferences without touching wallets, keys, or models", tab: .advanced, keywords: ["reset", "factory", "defaults"]),
        .init(id: "port", title: "Incognito Port", subtitle: "Configure localhost port for connected coding agents", tab: .developer, keywords: ["8742", "localhost", "proxy", "api", "incognito"]),
        .init(id: "logs", title: "Launch Commands & Session Log", subtitle: "Inspect spawned subprocess commands and redacted OSLog output", tab: .developer, keywords: ["oslog", "debug", "diagnostics", "commands", "log"]),
        .init(id: "fb", title: "Send Feedback & Bug Report", subtitle: "Share diagnostics or report an issue", tab: .feedback, keywords: ["bug", "report", "support"]),
    ]
    static func search(_ query: String) -> [SettingsSearchEntry] { all.filter { $0.matches(query) } }
}
