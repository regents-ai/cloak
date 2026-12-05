import CloakChat
import CloakControl
import SwiftUI

struct Sidebar: View {
    @Bindable var chat: Chat
    @State private var deleting: Conversation?
    @State private var hoveringNewChat = false
    @State private var hoveredRow: UUID?
    /// The search field's words; the list shows the chats they are in.
    @State private var query = ""
    @FocusState private var searching: Bool

    var body: some View {
        let selected = chat.conversations.first { $0.id == chat.selection }
        let isNewChatActive = selected.map {
            $0.turns.isEmpty && $0.id != chat.rewording?.conversation && $0.id != chat.autoStarting?.conversation
                && $0.id != chat.waitingQuestion?.conversation
        } ?? true
        let visibleConversations = chat.conversations.filter {
            !$0.turns.isEmpty || $0.id == chat.rewording?.conversation || $0.id == chat.autoStarting?.conversation
                || $0.id == chat.waitingQuestion?.conversation
        }
        let words = query.trimmingCharacters(in: .whitespacesAndNewlines)
        let shown = words.isEmpty ? visibleConversations : visibleConversations.filter { Self.holds($0, words) }
        let pins = chat.settings.pinnedChats
        let pinned = pins.compactMap { id in shown.first { $0.id == id } }
        let rest = shown.filter { !pins.contains($0.id) }
        VStack(spacing: 0) {
            Button {
                chat.newConversation(choosingModel: true)
            } label: {
                HStack(spacing: 7) {
                    Image(systemName: "square.and.pencil")
                        .font(.body.weight(.medium))
                        .foregroundStyle(Color.accentColor)
                        .accessibilityHidden(true)
                    Text("New Chat")
                        .font(.body.weight(.medium))
                        .foregroundStyle(.primary)
                    Spacer(minLength: 0)
                    Text("⌘N")
                        .font(.caption)
                        .foregroundStyle(.tertiary)
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 7)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .fill(Color.primary.opacity(hoveringNewChat ? 0.09 : 0.05)))
                .overlay(
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .strokeBorder(Color.primary.opacity(0.08), lineWidth: 0.75))
                .contentShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
            }
            .buttonStyle(.plain)
            .textSelection(.disabled)
            .disabled(!chat.isOpen)
            .onHover { hoveringNewChat = $0 }
            .tip("Start a new chat (⌘N)")
            .accessibilityLabel("New Chat")
            .accessibilityAddTraits(isNewChatActive ? .isSelected : [])
            .padding(.horizontal, 10)
            .padding(.top, 8)
            .padding(.bottom, 6)

            ProjectSwitcherRow(chat: chat)
                .padding(.horizontal, 10)
                .padding(.bottom, 6)

            List(selection: $chat.selection) {
                if !pinned.isEmpty {
                    Section("Pinned") {
                        ForEach(pinned) { row($0) }
                    }
                }
                Section {
                    ForEach(rest) { row($0) }
                    // Choosing one shows why it can't open; context menu lets users remove broken files.
                    if words.isEmpty {
                        ForEach(chat.unreadable, id: \.self) { id in
                            HStack {
                                Image(systemName: "lock")
                                    .imageScale(.small)
                                    .foregroundStyle(.secondary)
                                    .accessibilityHidden(true)
                                StatusPill("Can't open", .blocked)
                                Spacer(minLength: 0)
                            }
                            .sidebarHover(selected: chat.selection == id)
                            .tag(id)
                            .contextMenu {
                                Button("Delete", role: .destructive) { chat.deleteUnreadable(id) }
                                    .keyboardShortcut(.delete, modifiers: [.command, .shift])
                            }
                        }
                    }
                }
            }
            .overlay {
                if !words.isEmpty, shown.isEmpty {
                    Text("No chats found")
                        .foregroundStyle(.secondary)
                }
            }
            .onDeleteCommand {
                if let selected = chat.selected, !selected.turns.isEmpty {
                    deleting = selected
                }
            }
            Divider()
            ActiveGuaranteesView(chat: chat)
        }
        .searchable(text: $query, placement: .sidebar, prompt: "Search")
        .searchFocused($searching)
        .onChange(of: chat.searchFocus) { searching = true }
        .confirmationDialog(
            "Delete chat", isPresented: Binding(get: { deleting != nil }, set: { if !$0 { deleting = nil } }),
            presenting: deleting
        ) { conversation in
            Button("Delete", role: .destructive) { chat.delete(conversation.id) }
        } message: { _ in
            Text("It's removed from this Mac and can't be brought back.")
        }
    }

    /// One chat's row: its title and marks, and, under the pointer, Pin or
    /// Unpin in their place.
    @ViewBuilder
    private func row(_ conversation: Conversation) -> some View {
        let isEmpty = conversation.turns.isEmpty
        let agent = chat.isAgent(conversation)
        let mode = chat.kind(of: conversation)
        let unsaved = chat.unsaved.contains(conversation.id)
        let pinned = chat.settings.pinnedChats.contains(conversation.id)
        let pinWord = pinned ? "Unpin" : "Pin"
        HStack(spacing: 6) {
            if isEmpty {
                Image(systemName: "plus")
                    .imageScale(.small)
                    .foregroundStyle(.secondary)
                    .accessibilityHidden(true)
                Text(agent ? "New task" : "New chat")
                    .fontWeight(.medium)
                    .lineLimit(1)
                Spacer(minLength: 0)
            } else {
                Text(conversation.title)
                    .lineLimit(1)
                Spacer(minLength: 0)
                if hoveredRow == conversation.id {
                    Button {
                        chat.togglePin(conversation.id)
                    } label: {
                        Image(systemName: pinned ? "pin.slash" : "pin")
                            .imageScale(.small)
                            .foregroundStyle(.secondary)
                            .contentShape(.rect)
                    }
                    .buttonStyle(.plain)
                    .tip(pinWord)
                    .accessibilityLabel(pinWord)
                } else if unsaved {
                    Image(systemName: "externaldrive.badge.xmark")
                        .imageScale(.small)
                        .foregroundStyle(.tertiary)
                        .accessibilityLabel("Not saved")
                        .tip("Not saved. What's new here is gone when Cloak quits.")
                } else if agent {
                    Image(systemName: Chat.Kind.agentSymbol)
                        .imageScale(.small)
                        .foregroundStyle(.tertiary)
                        .accessibilityLabel("\(Chat.Kind.agentName) · \(mode.name)")
                        .tip("\(Chat.Kind.agentName) · \(mode.name)")
                } else {
                    if conversation.isNear, chat.nearMode.traces.isExported(conversation.id) {
                        Image(systemName: "arrow.up.doc")
                            .imageScale(.small)
                            .foregroundStyle(.green)
                            .accessibilityLabel("Trace exported")
                            .tip("Exported to Cloak's Traces folder")
                    }
                    Image(systemName: mode.symbol)
                        .imageScale(.small)
                        .foregroundStyle(mode.tint)
                        .accessibilityLabel(mode.name)
                        .tip("\(mode.name) chat")
                }
            }
        }
        .accessibilityElement(children: .combine)
        .accessibilityActions {
            if !isEmpty {
                Button(pinWord) { chat.togglePin(conversation.id) }
            }
        }
        .sidebarHover(selected: chat.selection == conversation.id)
        .onHover { inside in
            if inside {
                hoveredRow = conversation.id
            } else if hoveredRow == conversation.id {
                hoveredRow = nil
            }
        }
        .tag(conversation.id)
        .contextMenu {
            if !isEmpty {
                Button(pinWord) { chat.togglePin(conversation.id) }
                Divider()
            }
            if conversation.isNear, !chat.unsaved.contains(conversation.id),
                conversation.turns.contains(where: { $0.answer != nil })
            {
                if chat.nearMode.traces.isExported(conversation.id) {
                    Button("Remove Exported Trace") { chat.nearMode.traces.remove(conversation.id) }
                } else {
                    Button("Export Trace") { chat.nearMode.traces.export(conversation) }
                }
                Divider()
            }
            Button("Delete", role: .destructive) { chat.delete(conversation.id) }
                .keyboardShortcut(.delete, modifiers: [.command, .shift])
                .disabled(isEmpty)
        }
    }

    /// Whether the chat's title, or any of its messages as written or
    /// reworded or its answers, holds `words`. Read from the chats already
    /// open in memory; nothing is kept for it.
    private static func holds(_ conversation: Conversation, _ words: String) -> Bool {
        conversation.title.localizedStandardContains(words)
            || conversation.turns.contains {
                $0.original.localizedStandardContains(words)
                    || $0.reworded?.localizedStandardContains(words) == true
                    || $0.answer?.localizedStandardContains(words) == true
            }
    }
}

/// Compact 1-click Saved Project Profile switcher in Chat's sidebar.
private struct ProjectSwitcherRow: View {
    let chat: Chat
    /// The chevron, which grows with the caption beside it.
    @ScaledMetric(relativeTo: .caption) private var chevronSize: CGFloat = 9

    var body: some View {
        let active = chat.settings.activeProjectProfile
        let profiles = chat.settings.projectProfiles
        Menu {
            Button {
                chat.selectProjectProfile(nil)
            } label: {
                HStack {
                    Text("Default (No Project)")
                    if active == nil { Image(systemName: "checkmark") }
                }
            }
            if !profiles.isEmpty {
                Divider()
                ForEach(profiles) { profile in
                    Button {
                        chat.selectProjectProfile(profile.id)
                    } label: {
                        HStack {
                            Text(profile.name)
                            if active?.id == profile.id { Image(systemName: "checkmark") }
                        }
                    }
                }
            }
            Divider()
            Button("Manage Projects…") {
                AppDelegate.current.showLocalModelsSettings(.projects)
            }
        } label: {
            HStack(spacing: 6) {
                Image(systemName: "folder.badge.gearshape")
                    .font(.caption.weight(.medium))
                    .foregroundStyle(active != nil ? Color.accentColor : Color.secondary)
                    .accessibilityHidden(true)
                Text(active?.name ?? "No Project")
                    .font(.caption.weight(active != nil ? .semibold : .medium))
                    .foregroundStyle(active != nil ? Color.primary : Color.secondary)
                    .lineLimit(1)
                    .truncationMode(.tail)
                    .minimumScaleFactor(0.8)
                Spacer(minLength: 0)
                Image(systemName: "chevron.up.chevron.down")
                    .font(.system(size: chevronSize, weight: .semibold))
                    .foregroundStyle(.tertiary)
                    .accessibilityHidden(true)
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 5)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(
                RoundedRectangle(cornerRadius: 7, style: .continuous)
                    .fill(active != nil ? Color.accentColor.opacity(0.10) : Color.primary.opacity(0.03))
            )
            .overlay(
                RoundedRectangle(cornerRadius: 7, style: .continuous)
                    .strokeBorder(active != nil ? Color.accentColor.opacity(0.28) : Color.primary.opacity(0.07), lineWidth: 0.75)
            )
            .contentShape(RoundedRectangle(cornerRadius: 7, style: .continuous))
        }
        .menuStyle(.button)
        .buttonStyle(.plain)
        .menuIndicator(.hidden)
        .tip(active.map { "Project: \($0.name). Click to switch or manage projects." } ?? "Switch or create a project to keep its folders, private words and routes apart.")
    }
}
