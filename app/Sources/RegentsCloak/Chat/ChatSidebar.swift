import CloakChat
import CloakControl
import SwiftUI

struct Sidebar: View {
    @Bindable var chat: Chat
    var poppedOutConversationID: UUID? = nil
    var onPopOutConversation: ((UUID) -> Void)? = nil
    @State private var deleting: Conversation?; @State private var deletingUnreadable: UUID?; @State private var hoveringNewChat = false
    @State private var query = ""; @FocusState private var searching: Bool

    var body: some View {
        let selected = chat.conversations.first { $0.id == chat.selection }
        let isNewChatActive = selected.map { $0.turns.isEmpty && $0.id != chat.rewording?.conversation && $0.id != chat.autoStarting?.conversation && $0.id != chat.waitingQuestion?.conversation } ?? true
        let visible = chat.conversations.filter { !$0.turns.isEmpty || $0.id == chat.rewording?.conversation || $0.id == chat.autoStarting?.conversation || $0.id == chat.waitingQuestion?.conversation }
        let words = query.trimmingCharacters(in: .whitespacesAndNewlines)
        let shown = words.isEmpty ? visible : visible.filter { Self.holds($0, words) }
        let pins = chat.settings.pinnedChats, pinSet = Set(pins)
        let pinned = pins.compactMap { id in shown.first { $0.id == id } }, rest = shown.filter { !pinSet.contains($0.id) }

        VStack(spacing: 0) {
            HStack(spacing: 6) {
                Image(systemName: "magnifyingglass").font(.caption).foregroundStyle(.secondary).accessibilityHidden(true)
                TextField("Search", text: $query)
                    .textFieldStyle(.plain)
                    .font(.callout)
                    .focused($searching)
                if !query.isEmpty {
                    Button { query = "" } label: { Image(systemName: "xmark.circle.fill").font(.caption).foregroundStyle(.tertiary).frame(width: 18, height: 18) }
                        .buttonStyle(.tactile(Circle(), pressScale: 0.90, hoverOpacity: 0.10))
                        .accessibilityLabel("Clear search")
                }
            }
            .padding(.horizontal, 9).padding(.vertical, 6)
            .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(Color.primary.opacity(0.06)))
            .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Color.primary.opacity(0.08), lineWidth: 0.75))
            .padding(.horizontal, 10).padding(.top, 10).padding(.bottom, 6)

            Button { chat.newConversation(choosingModel: true) } label: {
                HStack(spacing: 7) {
                    Image(systemName: "square.and.pencil").font(.body.weight(.medium)).foregroundStyle(Color.accentColor).accessibilityHidden(true)
                    Text("New Chat").font(.body.weight(.medium)).foregroundStyle(.primary); Spacer(minLength: 0)
                    Text("⌘N").font(.caption).foregroundStyle(.tertiary)
                }
                .padding(.horizontal, 10).padding(.vertical, 7).frame(maxWidth: .infinity, alignment: .leading)
                .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(Color.primary.opacity(hoveringNewChat ? 0.09 : 0.05)))
                .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Color.primary.opacity(0.08), lineWidth: 0.75))
                .contentShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
            }
            .buttonStyle(.tactile(cornerRadius: 8, pressScale: 0.98, hoverOpacity: 0.05)).textSelection(.disabled).disabled(!chat.isOpen).onHover { hoveringNewChat = $0 }
            .tip("Start a new chat (⌘N)").accessibilityLabel("New Chat").accessibilityAddTraits(isNewChatActive ? .isSelected : [])
            .padding(.horizontal, 10).padding(.bottom, 6)

            ProjectSwitcherRow(chat: chat).padding(.horizontal, 10).padding(.bottom, 6)

            List(selection: $chat.selection) {
                if !pinned.isEmpty {
                    Section("Pinned") {
                        ForEach(pinned) {
                            SidebarConversationRow(
                                chat: chat, conversation: $0, pinned: true,
                                isPoppedOut: poppedOutConversationID == $0.id,
                                onPopOut: onPopOutConversation,
                                requestDelete: { deleting = $0 }
                            )
                        }
                    }
                }
                Section {
                    ForEach(rest) {
                        SidebarConversationRow(
                            chat: chat, conversation: $0, pinned: false,
                            isPoppedOut: poppedOutConversationID == $0.id,
                            onPopOut: onPopOutConversation,
                            requestDelete: { deleting = $0 }
                        )
                    }
                    if words.isEmpty {
                        ForEach(chat.unreadable, id: \.self) { id in
                            HStack {
                                Image(systemName: "lock").imageScale(.small).foregroundStyle(.secondary).accessibilityHidden(true)
                                StatusPill("Can't open", .blocked); Spacer(minLength: 0)
                            }.sidebarHover(selected: chat.selection == id).tag(id).contextMenu {
                                Button("Delete…", role: .destructive) { deletingUnreadable = id }.keyboardShortcut(.delete, modifiers: [.command, .shift])
                            }
                        }
                    }
                }
            }
            .listStyle(.sidebar)
            .scrollContentBackground(.hidden)
            .overlay { if !words.isEmpty, shown.isEmpty { Text("No chats found").foregroundStyle(.secondary) } }
            .onDeleteCommand { if let sel = chat.selected, !sel.turns.isEmpty { deleting = sel } }
            Divider()
            ActiveGuaranteesView(chat: chat)
        }
        .onChange(of: chat.searchFocus) { searching = true }
        .confirmationDialog("Delete chat", isPresented: Binding(get: { deleting != nil }, set: { if !$0 { deleting = nil } }), presenting: deleting) { conv in
            Button("Delete", role: .destructive) { chat.delete(conv.id) }
        } message: { _ in Text("It's removed from this Mac and can't be brought back.") }
        .confirmationDialog("Delete unreadable chat?", isPresented: Binding(get: { deletingUnreadable != nil }, set: { if !$0 { deletingUnreadable = nil } }), presenting: deletingUnreadable) { id in
            Button("Delete", role: .destructive) { chat.deleteUnreadable(id) }
        } message: { _ in Text("The unreadable file is removed from this Mac and can't be brought back.") }
    }

    private static func holds(_ c: Conversation, _ words: String) -> Bool {
        c.title.localizedStandardContains(words) || c.turns.contains {
            $0.original.localizedStandardContains(words) || $0.reworded?.localizedStandardContains(words) == true || $0.answer?.localizedStandardContains(words) == true
        }
    }
}

private struct SidebarConversationRow: View {
    let chat: Chat; let conversation: Conversation; let pinned: Bool
    var isPoppedOut = false
    var onPopOut: ((UUID) -> Void)? = nil
    let requestDelete: (Conversation) -> Void
    @State private var hovering = false

    var body: some View {
        let isEmpty = conversation.turns.isEmpty, agent = chat.isAgent(conversation), mode = chat.kind(of: conversation)
        let unsaved = chat.unsaved.contains(conversation.id), pinWord = pinned ? "Unpin" : "Pin"
        HStack(spacing: 6) {
            if isEmpty {
                Image(systemName: "plus").imageScale(.small).foregroundStyle(.secondary).accessibilityHidden(true)
                Text(agent ? "New task" : "New chat").fontWeight(.medium).lineLimit(1); Spacer(minLength: 0)
            } else {
                Text(conversation.title).lineLimit(1); Spacer(minLength: 0)
                if isPoppedOut {
                    Image(systemName: "rectangle.portrait.and.arrow.right").imageScale(.small).foregroundStyle(Color.accentColor)
                        .accessibilityLabel("Open in separate window").tip("Open in separate window")
                }
                if hovering {
                    Button { chat.togglePin(conversation.id) } label: { Image(systemName: pinned ? "pin.slash" : "pin").imageScale(.small).foregroundStyle(.secondary).frame(width: 20, height: 20) }
                        .buttonStyle(.tactile(Circle(), pressScale: 0.90)).tip(pinWord).accessibilityLabel(pinWord)
                } else if unsaved {
                    Image(systemName: "externaldrive.badge.xmark").imageScale(.small).foregroundStyle(.tertiary)
                        .accessibilityLabel("Not saved").tip("Not saved. What's new here is gone when Cloak quits.")
                } else if agent {
                    Image(systemName: Chat.Kind.agentSymbol).imageScale(.small).foregroundStyle(.tertiary)
                        .accessibilityLabel("\(Chat.Kind.agentName) · \(mode.name)").tip("\(Chat.Kind.agentName) · \(mode.name)")
                } else {
                    if conversation.isNear, chat.nearMode.traces.isExported(conversation.id) {
                        Image(systemName: "arrow.up.doc").imageScale(.small).foregroundStyle(.green)
                            .accessibilityLabel("Trace exported").tip("Exported to Cloak's Traces folder")
                    }
                    Image(systemName: mode.symbol).imageScale(.small).foregroundStyle(mode.tint).accessibilityLabel(mode.name).tip("\(mode.name) chat")
                }
            }
        }
        .accessibilityElement(children: .combine)
        .accessibilityActions { if !isEmpty { Button(pinWord) { chat.togglePin(conversation.id) } } }
        .sidebarHover(selected: chat.selection == conversation.id).onHover { hovering = $0 }.tag(conversation.id)
        .contextMenu {
            if let onPopOut {
                Button("Open in New Window") { onPopOut(conversation.id) }
                Divider()
            }
            if !isEmpty {
                Button(pinWord) { chat.togglePin(conversation.id) }
                if conversation.turns.contains(where: { $0.answer != nil }) {
                    Button("Export Training Trace…") { chat.exportingTraceConversation = conversation }
                }
                Divider()
            }
            if conversation.isNear, !unsaved, conversation.turns.contains(where: { $0.answer != nil }) {
                if chat.nearMode.traces.isExported(conversation.id) { Button("Remove Exported Trace") { chat.nearMode.traces.remove(conversation.id) } }
                else { Button("Export Trace") { chat.nearMode.traces.export(conversation) } }
                Divider()
            }
            Button("Delete…", role: .destructive) { requestDelete(conversation) }.keyboardShortcut(.delete, modifiers: [.command, .shift]).disabled(isEmpty)
        }
    }
}

private struct ProjectSwitcherRow: View {
    let chat: Chat
    @ScaledMetric(relativeTo: .caption) private var chevronSize: CGFloat = 9

    var body: some View {
        let active = chat.settings.activeProjectProfile, profiles = chat.settings.projectProfiles
        Menu {
            Button { chat.selectProjectProfile(nil) } label: { HStack { Text("Default (No Project)"); if active == nil { Image(systemName: "checkmark") } } }
            if !profiles.isEmpty {
                Divider()
                ForEach(profiles) { p in
                    Button { chat.selectProjectProfile(p.id) } label: { HStack { Text(p.name); if active?.id == p.id { Image(systemName: "checkmark") } } }
                }
            }
            Divider()
            Button("Manage Projects…") { AppDelegate.current.showLocalModelsSettings(.projects) }
        } label: {
            HStack(spacing: 6) {
                Image(systemName: "folder.badge.gearshape").font(.caption.weight(.medium)).foregroundStyle(active != nil ? Color.accentColor : Color.secondary).accessibilityHidden(true)
                Text(active?.name ?? "No Project").font(.caption.weight(active != nil ? .semibold : .medium)).foregroundStyle(active != nil ? Color.primary : Color.secondary).lineLimit(1).truncationMode(.tail).minimumScaleFactor(0.8)
                Spacer(minLength: 0)
                Image(systemName: "chevron.up.chevron.down").font(.system(size: chevronSize, weight: .semibold)).foregroundStyle(.tertiary).accessibilityHidden(true)
            }
            .padding(.horizontal, 10).padding(.vertical, 5).frame(maxWidth: .infinity, alignment: .leading)
            .background(RoundedRectangle(cornerRadius: 7, style: .continuous).fill(active != nil ? Color.accentColor.opacity(0.10) : Color.primary.opacity(0.03)))
            .overlay(RoundedRectangle(cornerRadius: 7, style: .continuous).strokeBorder(active != nil ? Color.accentColor.opacity(0.28) : Color.primary.opacity(0.07), lineWidth: 0.75))
            .contentShape(RoundedRectangle(cornerRadius: 7, style: .continuous))
        }
        .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden).hover(RoundedRectangle(cornerRadius: 7, style: .continuous))
        .tip(active.map { "Project: \($0.name). Click to switch or manage projects." } ?? "Switch or create a project to keep its folders, private words and routes apart.")
    }
}
