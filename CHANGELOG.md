# Changelog

All notable changes to Cloak are documented in this file.

## Unreleased

- Coding Agents has three prompts to copy into each agent’s chat. Open Technical details for files and backups.

## v0.12.0-beta.10 (macOS Beta) — 2027-01-02

- In **Money → Coinbase for Agents**, pending requests appear first. Scroll to reach older requests. The agent inbox shows requests for the same profile.
- When several agents send requests at once, each stays in the queue. If you switch profiles while an approved action finishes, its receipt stays with the original profile.
- Quill reuses formatted replies when you scroll through a chat. **Local → Models** draws only the visible rows in long lists.
- Cloak can index several files from a local folder at once. It also starts independent services in parallel when you open the app.

## v0.12.0-beta.9 (macOS Beta) — 2027-01-02

- Quill can read the first sentence of a local reply while it writes the rest. Say “Wait” to interrupt, then ask your follow-up. Say “Stop listening” to end the call.
- Ask Quill which tools it can use. Choose a control by name or position to highlight it. Connected agents can search for tools in English or Spanish and see which actions need approval.
- Give Nanocode a spoken task in your open, approved project and ask for a local second opinion. You still review changes.
- On macOS 26 or later, open **Quill → Agents → Agent controls → Start voice control** to press named buttons in one window. Say “Cancel” to drop a pending action or “Stop” to end control.
- On Apple silicon, share a local Nanocode model between Terminal and Quill. Start the separately installed engine with `nanocode --model offline`, approve it in **Local → Models → Engines** and choose **Use in Chat**.
- In **Regents → Predictions**, switch between Coinbase Markets and **Cloak {Predict}** without losing your search. Browse public Kalshi markets without a Coinbase account and compare evidence from Chainagent.
- Choose which chats to match and set separate limits for your words and model replies. Try the H100 example and review estimates based on current offers. Predict places no orders.
- In **Money**, gallery actions stay visible and Coinbase shows the next step for your profile. You can check balances and spending limits when you open Cloak from Finder.
- Quill keeps typed edits and punctuation as dictation finishes. Local Qwen chats respect the selected reasoning limit. Choose sounds for new chats, pins and switches in **Settings → Notifications**.
- The welcome window keeps its size when you change modes. Hover over a row or tab to its button to see **Use** or **Selected**. In Money, the welcome screen is centered and Monerium shows one tooltip.

## v0.12.0-beta.8 (macOS Beta) — 2027-01-01

- In **Local → Voice → Speech to Text**, download **TinyASR** to transcribe WAV files offline. On macOS 26 or later, the same pack handles live dictation in English, Spanish, Italian and Portuguese.
- In Quill, small tiles follow your voice as words appear. You can keep typing where dictation ended. Turn on **Reduce Motion** to hide the animation.
- In **Apps → Agent Firewall**, new connections keep tool results on this device by default. Existing connections keep their settings. Choose **Text replies only** to block tool calls for an app.
- Cloak checks each tool call against the tools offered in that request. Look for **Reply blocked** in **Live Activity**. Codex stops retrying when Cloak blocks a tool call or keeps a tool result local.
- When you update **from** this build, **Install and Restart** reopens the profile you chose. If you start from beta 7 with a separate profile, use the disk image and reopen that profile explicitly.

## v0.12.0-beta.7 (macOS Beta) — 2026-12-31

- Expand **Team** under a Quill reply to see Nanocode reviews, requests to connected agents and the results that came back.
- Follow two requests to the same agent even if the replies arrive out of order. Open a result and edit a follow-up before sending it.
- Open **Review** to see the matching request in Agents. Declining one request keeps results from other agents available.
- In **Apps → Live Activity**, filter by permission or status. Each blocked request appears once in Routing. Receipts show the full request ID and keep Back in reach on small screens.
- In **Apps & Rules**, preview private words on their own or in a message. The preview now shows the complete example, including matches near the end.
- In local Voice and dictation, two ribbons follow your speech and form an icon when you name a supported integration.
- Cloak does less work when listing saved knowledge, browsing the Library and importing an AI profile.

## v0.12.0-beta.6 (macOS Beta) — 2026-12-28

- Correct a question as you speak. Quill waits for the correction and ignores brief taps during a pause.
- In **Local → Voice**, say “Show me the language.” Choose “From” or “To” by voice, then try “The other one.”
- In **Quill → Agents → Agent controls**, guide a local task by voice and see why it paused. Expand its steps to check an uncertain result.
- Model downloads show the last byte count while waiting for the server. Resume appears only for saved data.
- Cancelling clears stale download progress. If a file fails verification, Cloak suggests trying the download again.
- Fixed a Mac audio routing issue that could leave Voice listening to a silent channel.
- Collapse the sidebar for more space. Small windows keep the page names and controls within reach.
- Compare Cloud receipts by amount and see activity over the past 24 hours. The chart respects Reduce Motion.
- Open Connection Settings from local model setup and Money. Opening Monerium no longer closes Cloak.

## v0.12.0-beta.5 (macOS Beta) — 2026-12-27

- Set up a model from Quick Bar without losing your draft. Return to the same search and comparison.
- Rename a Quill chat without sending your draft, even during a reply. Search stays active when you open a result.
- Follow requests in Apps → Live Activity. If the connection port is busy, free the port and choose Retry.
- Find pages and models from Settings or Quick Bar. Local shows disk space and memory requirements separately.
- Reach the last row of long Visa and Yukon lists in narrow windows. Money shows Tacit setup before advanced controls.
- Independent Surplus API key requests can run in parallel across chats and connected apps. Wallet payments still run one at a time.

## v0.12.0-beta.4 (macOS Beta) — 2026-12-26

On beta 3 or beta 4 build 2670, choose **Cloak → Check for Updates → Download → Install and Restart**.
On beta 1 or 2, open the verified installer, quit Cloak and replace the app in Applications.

### Build 2682 · Voice and search

- On macOS 26 or later, open Local → Voice with a local model running. Click the microphone to talk, interrupt a reply or ask a follow-up. Read the conversation as it grows.
- Switching apps keeps the microphone on. Stop the call from the Mac menu bar or press Escape in Cloak.
- Hold Control+Shift+Space to dictate a draft. Release the keys, check the text and choose Send.
- Voice Notes waits for final corrections. If recording stops early, you can still edit the transcript. Keep the original when a summary fails.
- Review tasks separately from summaries in the transcript’s language. Translate offline between English, French, German, Italian, Portuguese and Spanish. Read Aloud follows the reply language where supported.
- Find Chinese and Japanese terms inside sentences in approved folders. Cloak refreshes the search index on first use.
- Compact controls and shorter labels leave more room for your work. The [download table](README.md) lists microphone support for each desktop version.

### Quill and Local · since build 2670

- Quill’s feather uses the same 13 squares as the Regents crown. Look for it in the sidebar and Customize Sidebar.
- In dark mode, blue buttons have white labels. Selected icons, links and focus rings use a deeper blue. Custom teal and orange tints stay the same.
- Quill keeps drafts when an attachment needs attention. Preview files with matching names, remove the right one and review files on a queued question.
- Chat opens with your preferences and project changes. Memory opens AI Profile on the first click. Granting folder access keeps the draft and clears the reminder. If saving fails, you can keep the chat open.
- Model suggestions check free disk space. Downloads distinguish a full drive, denied access and a busy host. Qwen4 35B BaseQuant V1 is an option on machines with at least 48 GB of memory.
- In Local → Benchmarks, the optional HorizonKV lab compares memory and speed across matched trials.
- Replay illustrated guides to folder search, recipes and LoRA training. Short examples also cover chat, NEAR AI, signing review, an IMD watchlist and phone pairing. The guides adapt to larger text, narrow panes and Reduce Motion.

### Apps and Cloud

- From the Mac menu bar, pause app requests, turn on Incognito, switch providers and review spending limits. Codex profiles pick up your Connected Apps port and flag missing setup before you run a command.
- The ZDR filter includes eligible Boundless models on Base, Tempo and API key connections. The empty Unlinkable filter is gone.
- Cloud Activity shows the upfront Boundless payment until the final cost is known. Check an interrupted payment sooner and supply the transaction hash if Base needs it.
- Open Connections from the Settings badge or a paused download. Offline Packs explains when Tor is needed and lets you remove partial downloads. Use Normal Web to resume updates if you choose.

### Money and recovery

- Choose an EVM account for each app in [Wallets & Recovery](docs/shared-wallet.md). Add addresses, import separate seeds and archive accounts without deleting them. Existing keys stay in place.
- The first connection works without restarting Connected Apps. OpenRouter no longer blocks setup of unrelated wallets. Keep a separate `.cloakseed` for each shared wallet.
- Changing the Boundless payer ends its spending session for both Base and Tempo. Queued wallet payments recheck the payer before signing. Antseed looks up only the selected balance. Bridge fee previews omit both wallet addresses.
- Allow a local agent to read a selected address or prepare unsigned Base USDC drafts for 24 hours. Revoke access or dismiss a proposal from Wallets.
- In [Money → Tacit](docs/tacit.md), create or restore a Starfish wallet, or verify an existing EVM account and Tacit identity. Independent wallets require a separate encrypted backup. Existing Starfish wallets stay separate.
- Scan over Tor, open address cards or offline reports, and review deposits, sends, withdrawals and emergency exits. Approve private proof exports locally. Cloak does not sign or broadcast the transfer. The separate Ziren block prover requires a supported build.
- Check a Tacit Pay address and ETH amount offline. Compare codes with a local agent’s Inbox draft. Each tool requires its own permission. Redrawing the wallet keeps work running, Cancel shows when work is stopping and losing Tor stops the scan.
- Check Status finds completed Privacy Pools transfers after they leave the pending list.

### Work and Regents

- Money and Work open the same Coinbase for Agents account. Existing links and shortcuts still work.
- Pin a Yukon result offline and compare it on refresh. Search local reports across challenges and follow several agents in Runs.
- Preview a skill edit with `cloak_regents_skill_check`. Check for sensitive text and compare changes before requesting a paid evaluation.
- In Regents → All Apps → Predictions, compare Coinbase and Chainagent on one topic. Ask a model or desktop assistant to refine a draft. Positions stay on paper.

### Other builds

Development builds keep their icons when moved. Windows command startup uses less stack space, and Windows packaging checks Tor and retains default downloads alongside optional packs. Windows and Linux packaging defaults now use beta 2. Both platforms publish separately.

## v0.12.0-beta.3 (macOS Beta) — 2026-12-26

On beta 1 or 2, choose **Settings → Updates → Beta → Check Now → Download & Verify**.
Open the verified installer, quit Cloak, replace the copy in Applications and reopen it.
Once beta 3 is installed, future Mac updates can install in place.

### Your data and settings

- Upgrading from Cloak 0.11.12 on Mac keeps Inbox notes, AI Profile items, Voice Notes, spending totals and connection preferences. Review encrypted history and saved connections in **Local → Backup & Restore**. Restored apps start paused.
- Macs that passed through beta.1 or beta.2 with untouched defaults recover earlier privacy restrictions and lower spending limits.
- If the first launch is interrupted, Cloak retries the Mac settings import and keeps offline mode and Connected Apps pauses.
- Restore selected parts of an encrypted library backup, or return to a saved version of your memory and projects.
- In Local Access, choose when on-device answers can use Calendar, Reminders and Contacts. On supported Macs, Quick Bar can also use Apple Intelligence.

### Quill and Cloud

- Drop a receipt, a scanned PDF or a document into Quill. Review text extracted on your Mac before sending it.
- Keep drafts while switching providers. Choose a Venice API key or Base USDC in Cloud. Chat, Nanocode and connected apps now apply the same Tempo spending limits.
- Compare a local answer with a cloud answer to the same question. The cloud draft leaves out your local attachments and earlier messages.
- Check a deposit’s expiry, fees and automatic withdrawal setting in Anonymous Inference. Review the destination before confirming a withdrawal.
- Switch between model downloads without losing sight of the first model’s saved progress when the list refreshes.

### Mac updates and shortcuts

- Restore Mac text Services and the widget extension for supported Macs. Opening Cloak from a disk image offers to move it to Applications.
- For the next Mac update, choose **Check for Updates → Download → Install and Restart** in Settings. Cloak replaces the app in place. Open **Checksum Verified** to compare the download with GitHub.
- Cloak remembers your update channel and checks on launch or return when **Check automatically** is on.
- Cloak’s crown is about 30% larger in the Mac menu bar.

## v0.12.0-beta.2 (macOS Beta) — 2026-12-25

On Apple silicon, choose Beta in Updates, then select **Check Now**. If you have 0.11.x, use **Check for Updates**.

### Quill

- Open [Quill](docs/quill.md) in Chat. Check Today for recent work, review requests in Agents and browse projects in Research.
- Return a detached chat to its window and keep typing without losing your draft.
- Opt in to Predict for individual chats. Compare forecasts from messages and model replies, try fictional markets offline or load Coinbase events. Paper sizing never places an order.
- Search, correct or erase saved forecasts in Memory. A correction made in another window survives an older edit.
- Read the full source and time on narrow screens. Scroll through long journals and request lists with larger text.

### Connected agents

- Choose Connect Agents during setup to give selected coding agents access to Cloak tools while keeping their current models.
- Use separate MCP settings for Antigravity, Grok Build and Cursor. Factory Droid, Gemini CLI, VS Code and T3 also support setup.
- Remove a tools-only connection to revoke its key. Other model connections keep their settings.
- Copy a task prompt from Coding Agents. Choose local inference, one cloud model or a rotation of approved models for new tasks. Reviews stay on the chosen route.
- Follow each subagent in Chat. Open a result, review a request or stop one worker. Late replies stay with the original task.
- In Quill → Agents, check who started a task and which route it uses. Open Agent controls to pause, redirect, step through a model call or stop.
- Inspect tool permissions or request a second opinion. The reviewer gets a separate question without tools or project files.
- Review proposed edits before applying them. Pending changes survive restarts. Stalled workers stop at the approved time limit.
- Choose Ask about this page in Agents to prepare a local draft. Review it before sending.

### Providers and wallets

- Find providers by logo or name in Connected Apps. Choose a payment method before changing routes. Selecting a provider leaves cloud routing off if it was off.
- Use Fluence or OffRouter in Chat, Nanocode and Connected Apps. Browse models before adding a key. Fluence requires zero retention. OffRouter uses prepaid credits and retention varies by host.
- Check supported payment methods separately from provider connection status. Restrict OpenRouter to a named host and review the total before approval.
- In Work → Antseed, check the buyer address and network before funding. Use the QR code for USDC on Base or review an x402 top-up.
- In Private → Coinbase CLI, check device sign-in, review account access and inspect agent proposals.
- Save an encrypted backup for supported Cloud and Work wallets and Zama and SEAL Sepolia signers. Restore selected accounts without replacing existing keys.

### Everyday controls

- Type as soon as the model picker opens. Escape clears the search, then closes the picker and returns focus to Chat.
- Dragging across the edge of Quick Bar keeps your draft. A separate click outside closes it.
- Keep selected tabs visible in narrow windows. Find every heading in Help and read controls more easily in either theme.
- Open ⓘ on an integration card for a short introduction and example. Reduce Motion keeps the illustrations still.
- Open an agent’s details for configuration paths. Hover or tab to reveal Connect or Disconnect. Pauses and errors stay visible.
- Hover for short labels. Turn on Show agent controls in Advanced settings to copy technical details.
- Buttons and cards respond to hover and press. Suggestions in new chats pause while you read them.

## v0.12.0-beta.1 (macOS Beta) — 2026-12-23

On Mac, select Beta in Updates and check for updates. Keep your 0.11.x data while you check the import.

- Compare two models in Chat and review which app made a request in Apps.
- Pause a local agent, let it take one more step and stop it from Skycloak.
- Copy chat history from Local → Archive. Reopen a conversation to check the result.

### Detailed changes

- Taskmarket and Yukon use Work approval rules. Private Funds and Guardian still require an unlocked Private wallet.
- Show when a local engine has stopped after restart and open model setup from an empty Chat picker.
- Clear old Antseed replies when changing offers or verification settings. Keep chat import progress tied to the actual import.
- Report Fireworks connectivity separately from key acceptance. Keep Swarm and cover traffic status in sync with connection settings.
- Let people retry a failed Gnosis VPN status check without repeatedly contacting the helper.
- Keep Skycloak redirects with their task and show when a pause takes effect in Chat and pop-outs.
- Retain the transaction hash when verifying a Boundless receipt after restart.
- Keep phone handoffs active through Refresh and Guardian actions. Refresh Tacit bookmarks with the local journal.
- Count approved AI Profile entries separately from pending suggestions. Clear the selected local route if MLX stops unexpectedly.
- Keep the Mac update compatible with 0.11.12’s signed download and application checks.
- Fixed cloud requests stopping when the local rewriter returned empty thinking tags.
- Fixed a Mac and Linux startup issue that could stop the payment helper before a quote appeared.
- In Boundless, copy your full Base and Tempo address or verify your identity to export the private key.
- Connect a local app from Apps, allow a single request, or pause and disconnect that app independently.
- Connected Apps shows the current port and uses it when connecting tools after a port change.
- Send local agent tasks to the model selected in Cloak. Check pending requests from the command wheel.
- Open Engines and Model Studio directly from Local. Install TensorFold 1.4.9 or mlx-serve on supported devices.
- Fixed a Linux launch setting that prevented TensorFold from starting in confidential mode.
- Run mlx-serve on Apple Silicon or a supported Windows or Linux NVIDIA system. Use GLP vectors on compatible models.
- Stream experts from disk on Apple Silicon with compatible models.
- See when Tor is saved but disconnected. Downloads keep the current privacy settings.
- Browse Boundless models by payment method. Set up the shared wallet from either Base or Tempo.
- Opening Private from Mobile or drafting from Keyfleet no longer closes the app.
- Stage an encrypted Guardian backup in Mobile with owner approval. Check phone pairing separately.
- Manage Pearl in Cloud. Connection settings, models, the playground, spending limits, receipts and coding apps now share one page. Saved Work links open Cloud → Pearl.
- Keep folder access and file reviews with the chat you chose, even when another window is open.
- Refresh expired reviews before saving. Undo now shows which changes were restored, and review messages stay in their chat.
- Reopen an existing Zcash testnet wallet with its 24 words. Setup now follows the installed pack’s verification status.
- Keep the original wallet key when two windows start setup together.
- Keep new preference suggestions in memory until you save them. A note marked “Just this chat” stays with the chat you picked.
- Import encrypted chats without closing Cloak. Repeating an import skips existing chats and preserves your history setting.
- Use the optional Aztec helper named in the device’s package manifest. The production app ships without the preview tools.
- Keep the Chat model picker usable after a reply and in narrow windows. Clear comparisons across chats, skip unavailable providers in the tray, and refresh Private after reconnecting.
- Switch between installed local models in Chat without manually unloading the last one. Ask and Agent use the selected model even when an external server is configured.
- Keep a Private wallet review separate from a dry run if the wallet is unavailable. Refresh Tor-dependent views after a disconnect, hide stale amounts and distinguish verified tools from files present on disk.
- Keep provider selection separate from turning Cloud on, including while another window turns it off. Collapse long model source URLs under Details and close search with a second Escape.
- Search across model providers in Chat and compare two choices side by side. First-run setup now shows a compatible download or an import, and wide Work pages keep the navigation in reach.
- Switch the default cloud provider without replacing app-specific models or providers. Pausing cloud routing preserves these choices. Linux tray clicks open the selected controls.
- See the first three providers from App backups in the menu bar. Stop a session or review spending limits separately. Restored the Linux tray menu on GTK desktops.
- Find conversations, Settings and Help from Edit or the keyboard. Escape clears a Help search first.
- Keep another window’s saved App backups intact when a settings change is interrupted.
- Record shortcuts in the active Settings window, protect common menu keys and keep New Chat accessible from other windows. Locked drafts have a way back to Cloak.
- Set backup providers for unpinned Connected Apps in Cloud. Priority and weighted order follow the saved tiers and provider cooldowns. Pinned apps keep their chosen provider and model.
- Keep daily, monthly and per-request limits visible while editing Connected App spending.
- MCP Hub opens setup and import forms in view, focuses pasted JSON, and lets the desktop import selected servers into its own profile. Attached read-only profiles stay protected.
- Nanocode finishes stopping its worker even when the window or task that requested Stop closes. A second Stop waits for the same run.
- Linux packages now include runtime pack descriptions and use one copy of Tor.
- MCP imports preview connection type and protected fields, skip existing server names, and keep previous tools, access and credentials separate.
- Connected Apps shows shared spending separately from each app. Presets fill a draft before applying daily caps, and local or paused apps keep their own limits.
- Local Models and Settings now share live progress for model downloads, cache reuse, partial files and verification. Cancelling also interrupts large file checks.
- Work keeps unfinished Arkhai forms when changing tabs. Regents keeps drafts with the correct app, and leaving a tab cancels obsolete reads without forgetting submitted work.
- Chat accepts the next draft immediately after Return. Queued questions stay separate, and long replies save in the background while you type or press Stop.
- Connected Apps now checks coding tool settings and backups through bounded, read-only file access before proposing a change.
- Connected Apps previews the files a coding tool will change and preserves edits made outside Cloak. Codex and Claude Code can apply and restore their own subagent settings independently.
- Apple silicon builds list the published Linux guest, Privacy Pools and Orbio downloads. Private verifies the same installation it will launch, and Privacy Pools can install its full archive.
- Stop returns an unsent local question and its files to the draft or Waiting. A newer draft stays intact, and Cloak keeps any response that already started.
- Chat shortcuts respect preview mode. Settings shows the installed Cloak version, and local Muse Glimmer uses the selected reasoning level throughout tool calls.
- Use native window and chat menus, inspect peer handoffs separately from approvals, and try masking locally. Model sources and wallet and Antseed status now reflect the selected items.
- Recover interrupted reservations when the app starts so opening Nanocode later cannot reclassify an active request.
- Local model pickers now share one flow across platforms. Linux explains when Agent isolation is unavailable and keeps the draft.
- Added Dolphin to Cloud, Chat and Connected Apps, including its model list and network activity.
- Connecting a coding app now leaves other apps’ routes and pause settings alone. Beginner Mode has a Show All shortcut.
- Added the optional Peer Bridge pack. Handoffs require an enabled project. Approvals are recorded before delivery so an interrupted handoff stays under review.
- Chat puts installed models first and lets you keep the current conversation when switching. Regents can open an isolated local draft. Coding agents have one list, and Work clears stale Antseed actions on return. Windows packaging respects the selected Tor folder.
- Model Studio can inspect and import local GGUF files in Local Only. Chat remembers titles after interruption and formats completed replies, with code copying and confirmation before opening links.
- Closing Settings or returning a chat to its main window now keeps the right editor and respects an unfinished quit.
- Saved chats remember the selected model after an interrupted first answer. Viewing history no longer checks the keyring on every refresh.
- Retry save now remembers a failed request to start saving a chat. You can retry without resending the question.

- Fixed a crash when the first local answer finished. Chat now groups tools, model details and conversation actions in menus.
- Browse Cloud providers offline and find larger icons in Private, Work and Regents. Settings search now matches Color and Colour.
- Fixed Windows tray initialization and corrected the Tor status shown to local clients.

- Leaving Private clears sensitive details and lets you keep using Cloak. Lock still protects the entire app.
- Yukon asks you to verify the submission you reviewed. Antseed keeps memory reserved until its worker stops.
- The desktop can now run with or without the Private, Work, local sharing, notebook and Regents packs.

- In Work on the GPUI desktop, Visa now opens the relevant connection setting, distinguishes a saved agent from card verification and marks incomplete task searches. Activity lets you check a submission before continuing it. Purchases remain off.

- The README now walks through an offline document review and explains cloud sharing, wallet backups and how to verify the installer for your release.

- On Mac, the toolbar now refreshes after a Shortcut starts or pauses connected apps or changes cover traffic.
- When offline media search stops on Windows Server, Cloak suggests searching indexed text in Library or opening the collection on Windows 11.
- Settings now reads startup registration on Windows and Linux. The expiry test alert reports blocked notifications without changing receipts.
- Apps shows requests and permission decisions together. Phone Companion asks before clearing a staged Guardian backup.
- Translate a note with a running local model, keep the original, and open the model overrides file from Local.
- On Mac, Quick Bar toggles on repeat. Unload Local Models now stops the active managed model and prompt rewriter.

- The Rust desktop app can download, cancel, open and remove individual offline datasets, and export and remove redacted NEAR chat traces.
- Saved chats now show agent activity on the correct thread. Local model pins survive a restart, and two chats starting the same model share one process.
- Device links expire when cancelled or replaced. Browser actions respect offline mode, and Tor shows when it is still connecting.
- Quitting and preparing an update now stop imports and close active sessions.
- In the Rust desktop app, edit local profile and memory notes, review a Hermes import before saving, and open the workspace’s memory folder.
- Saving the same website preview twice now keeps a single offline copy.
- On Mac, AppleScript can bring Chat forward from Settings. Start and pause also refresh the menu bar status.

## v0.11.12 (macOS Stable) — 2026-12-22

- Added direct Arcium Blackthorn access and updated the privacy information for Boundless.
- Improved Antseed Colony imports and back navigation on Mac.

## v0.11.11 (macOS Stable + Beta) — 2026-12-21

Synchronized macOS Stable + Beta release (`main` == `beta`) shipping 17 audited integration, privacy, local-inference, and native wallet-signer lanes alongside cross-OS `/break-ui` fixes and a 70x Yukon 1,000-row virtualization speedup. Windows and Linux installers remain on their published tracks.

- **Mac & Core · Arcium Blackthorn Confidential Cloud & Monerium SEPA/EURe Rail.** Shipped Arcium Blackthorn GPU-only Confidential Computing + 3-party MPC provider with offline Sigstore Fulcio/Rekor verification, managed local CLI bridge, and receipts; shipped Monerium API v2 self-custody SEPA Instant ↔ EURe rail across Gnosis, Base, Ethereum, and Polygon with OAuth 2.0 PKCE (`cloak://` + `127.0.0.1:47814` loopback), EIP-4361 SIWE linking, 1-click Cloak Wallet EIP-191 clear-signing (`ApprovalBindingV3` + live `PolicyEpochStore`), per-rail Tor routing, and durable daily EUR outflow caps.
- **Mac & Core · Adaptive Local Inference, Frontier Models & NostrFace Model Swarm.** Added adaptive encrypted KV-cache spill with bounded SSD throughput probing, speculative decoding speed-guard caching, frontier local catalog & video-capable external server support (`oMLX` / `muse-inference`), and NostrFace decentralized BIP-340 / BEP-52 model catalog with relay discovery and optional BitTorrent DHT opt-in.
- **Mac & Core · Native Wallet-Signer Phase 2 & Cloak Agent v1 Hardening.** Hardened USB HID Ledger/Trezor clear-signing (including verified hardware signer address checks and Windows HID timeout safety), Gnosis Safe v1.4.1 Secure Enclave P-256 passkey signing, agent wallet proposal review queues, and Cloak Agent v1 structured tool execution.
- **Mac & Core · Private Rails (Aztec, Zama, SEAL) & Work Suite Upgrades.** Shipped Aztec/zk.money Revolut zkTLS handoff & Pack 8/9 hardening, Zama v1 Sepolia confidential tokens & native EIP-712 decryption, SEAL Phase 3 Sepolia single-flight Tor launcher & Linux child reaping, Taskmarket 500 MiB media staging & Action Queue polish, Darkbloom/NEAR broker & Secrets Broker upgrades, and desktop workflow upgrades across Visa, Pearl, Bio/Molecule, IMD, POIDH, and Yukon.
- **Mac, Windows & Linux · 10-Screen `/break-ui` Polish & 70x Faster Yukon Lists.** Eliminated narrow `320px` horizontal overflows on Monerium (`AdaptiveSegmentedPicker` + wrapping action rows), Taskmarket (`TMFlowLayout` mode filter chips), Zama (wrapping token actions), and Settings → Advanced; virtualized Yukon track & public submission lists with `YukonBoundedList` (1,000-row render latency reduced from `3,729ms` to `53ms`); and fixed React wrapping, singular/plural labels, and copy-button accessibility across Monerium, Blackthorn, Wallet-Signer, and Model Swarm.

## v0.11.10 (macOS Stable + Beta) — 2026-12-21

Synchronized macOS Stable + Beta release (`main` == `beta`) shipping Multi-Tier Cloud Waterfall orchestration with Weighted Round Robin and automatic cooldowns, GPT-6.3 Astra Persistent Mode readiness, 1-click subagent delegation (`Codex`, `Claude Code`, `Pi`), the 7-chapter Beginner Mode Quickstart Gallery, and Network Watcher leak alert toasts. Windows and Linux installers remain on their published tracks.

- **Mac · Multi-Tier Cloud Waterfall, Drag-to-Reorder, Weighted Round Robin & Automatic Cooldowns.** Replaced flat priority ordering with visual multi-tier routing (`Tier 1 → Tier 2 → … → optional Local AI ($0) fallback`) supporting drag-and-drop across/within tiers, **Fill first**, **Round robin**, and smooth **Weighted round robin (`1x–10x`)**, per-row mute (`Hide disabled`), and exponential per-provider cooldowns (`15s → 60s → 180s`) with live `Cooling Xs` indicators and **Reset cooldowns**. Fixed 10 waterfall and session-affinity state-machine edge cases: atomic `WaterfallPolicy` + `configEpoch` invalidation, subagent-safe conversation-root affinity keys (so parallel subagents spread across Tier 1 while multi-turn threads stay pinned for prompt caching), strict read-only `GET /v1/models`, and immediate failure eviction + `Local AI ($0)` fallthrough on exhausted or quarantined spend caps.
- **Mac & Core · GPT-6.3 Astra Persistent Mode & 1-Click Subagent Delegation.** Hardened long-running 9h+ autonomous worker sessions with true incremental local SSE streaming, App Nap sleep prevention while connected apps run, 600s timeouts, `cloak-local` aliases, and multi-turn reasoning/schema translation in `cloak-door/src/responses.rs`. Added 1-click **Subagents…** configuration in Connected Apps (`core/crates/cloak-core/src/agents.rs` + `SubagentDelegationSheet.swift`) writing `[agents]` to `~/.codex/config.toml`, `CLAUDE_CODE_SUBAGENT_MODEL` to `~/.claude/settings.json`, and worker entries to `~/.pi/agent/models.json` with owner-only backups and restore.
- **Mac · Unified Connected Apps, Clean Menu Bar & 1 USDC Base x402 Default Cap.** Combined Coding Agents and Connected Apps into one unified **Connect to Cloak** list with provider-neutral copy outside the Cloud Waterfall, removed promotional `20% Off` and `$1,000` cap text from the menu bar popover, displayed up to the top 3 enabled waterfall providers plus a settings gear drawer, and changed the default Base `x402` per-request cap to `1 USDC`.
- **Mac · Beginner Mode Quickstart Gallery.** Added an interactive 7-chapter **Beginner Mode** Table of Contents (`Local Models`, `Private Cloud AI`, `Nanocode Chat`, `Connect Agents`, `P2P Serving`, `P2P Work`, and `SkyCloak`) inside the Welcome Tour, accessible anytime from **Settings → General → Start Beginner Mode** or **Actions → Start Beginner Mode…**, with a prominent upper-right **Exit Beginner Mode** button.
- **Mac, Windows & Linux · Network Watcher Leak Alert Toast & Pre-Filled Bug Report.** Added real-time privacy tripwire leak alert toasts (`PrivacyTripwireHUD.swift`, `NetworkLeakToast.tsx`) linked to `NetworkTrafficSigil` with one-click pre-filled bug reporting (`FeedbackBugReport.swift`, `FeedbackBugReportModal.tsx`) across macOS, Windows, and Linux.
- **Cross-OS CI Fixes.** Cleared the Linux Rust Clippy `needless_borrow` error in `windows/src-tauri/src/phone_companion.rs` and fixed the Windows frontend test regression in `windows/tests/science.test.ts`.

## v0.11.9 (macOS Stable + Beta) — 2026-12-21

Synchronized macOS Stable + Beta release (`main` == `beta`) promoting all `0.11.8` / `0.11.9` Beta hardening and Boundless + Coding-Agent UX upgrades to Stable. Windows and Linux installers remain on their published tracks.

- **Mac · Extensible Menu Bar Cloud Routing, 1-Click Coding-Agent Connect & New Wirers.** Added a master **Cloud Routing** ON/OFF toggle in the Mac top menu bar popover and classic status menu supporting Boundless (`Tempo`, `Base x402`, `API key`) and every cloud provider in Cloak, with inline **Tor vs. Cloud Direct** switching and per-app spending allowances (`Standard`, `$1`/`$5`/`$10`/`$25`, or custom USD); added a 1-click **Quick Connect · Coding Agents** section in Connected Apps plus native wirers for **Claude Desktop** (Code tab + `cloak mcp-bridge`), **Oh My Pi (`omp`)**, **T3 Desktop**, and **Codex.app** alongside Claude Code CLI, Pi, and Antigravity.
- **Mac · Custom 1-Hour Boundless Caps, Nanocode Boundless Sessions & 20% Off Plans.** Replaced fixed sub-dollar Boundless caps with presets + custom USD 1-hour Base `x402` and Tempo per-app budgets bounded by active `SpendPolicy` limits (lifting hardcoded `$0.05`/`$0.25` per-request ceilings), enabled 1-hour Boundless sessions for **Nanocode** (`project: true`), and added a **"20% Discount on Boundless LLM Plans"** row with posture/Tor-aware **Open Web** modal (`Switch to Cloud Mode`, Tor toggle, copy link for Tor Browser).
- **Mac · Base x402 Confirmation, Refund & Keychain Fixes.** Added Base mainnet RPC failover (`mainnet.base.org`, BlockPI, PublicNode, dRPC; dropped broken `1rpc.io/base`), OP Stack `safe` block confirmation (keeping `finalized` for expired authorizations), widened 1,000-block log scanning, automatic single-flight pending receipt and refund reconciliation across restarts with idempotent `SpendLedger` refund credits, 15s post-`[DONE]` refund trailer settlement, interactive Keychain unlock on user-approved payments (keeping unattended Connected App sessions non-interactive), and plain-English Keychain error messages.
- **Mac & Cross-OS · Chat, Guarantees, Boundless, Tour, Apps & Settings Truthfulness.** Hid the local-model setup pill in Cloud chat when Paranoid Mode is off; updated Guarantees to show amber **Direct HTTPS** when Tor is off, truthful **Account** attribution for API-key providers, and no false **Rewrite: Review first** on Direct Boundless Base; fixed duplicate `USDC.e` bridge tickers, quote countdown clamping, Chat header truncation, raw template URLs in model pickers, empty API-key section row, duplicate Connected Apps list, offline/Paranoid mode download and local-model readiness states, and `Route through Tor` copy (`Providers can not see your IP address`); added inline Tempo Refresh, Base **Export Private Key…**, Boundless Tour session preservation, and docs routing through `regents.sh/docs/cloak/cloud/boundless`.
- **Core · Dual Human/Agent Settings, OpenFace Hardening, Nemotron Cascade 3 & Bounded Stores.** Backported dual human/agent `SettingSpec` metadata exposed via `/v1/context/capabilities` (`uiSettings`), `cloak-model-share` download speed/MCP fixes, OpenFace Batch 3 `SafePinnedDnsResolver` SSRF protection, auxiliary `-imatrix.gguf` filtering, Packing Standard v1.1 support, tiered `nvidia/Nemotron-Labs-Cascade-3-30B-A3B` (`nemotron_h` / `nemotron_h_moe`) local model catalog entries, and bounded 16 MiB store reads with symlink rejection.
- **Security & Dependencies (Merged from `main`).** Upgraded Sparkle to `2.9.6` and enforced the pinned ML-DSA-65 release signing key across all three update verification stages (preserving `.delta` URL verification), upgraded `rustls` (`0.23.49`, `aws_lc_rs`), `time` (`0.3.55`), `serde_with` (`3.25.0`), `serde_json` (`1.0.157`), `katex` (`0.18.10`), patched wallet dependency advisories (`ark-crypto-primitives`, `quinn`, `rustls-webpki`, `url`, `tokio`), and added `THREAT_MODEL.md` plus `.github/workflows/security-review.yml`.

## v0.11.8 (macOS Beta) — 2026-12-20

Mac Stable stays at `0.11.7 (1636)`. Windows and Linux downloads are unchanged.

- **Mac · Interactive Boundless Tour (`Base x402` & `Tempo MPP`).** Hover or click **Tour** in Cloud → Boundless, Private Funds → Boundless, or Chat to walk across live UI highlights for Base x402 (rail & models, upfront quote, connected-app 1-hour task caps, Base USDC wallet & daily cap, receipts & recovery) or Tempo MPP (prepaid channel, per-app allowances, fast multi-turn chat, and instant privacy teardown).
- **Mac · Boundless, Visa, Antseed, Darkbloom, Yukon & Pearl 10x Upgrades.** Hardened Base x402 quote/edit/refund accounting (`SpendLedger` refund credits, `⌘H` survival for 1-hour task sessions, `503 boundless_busy` handling, BaseScan confirmation sheet), added `@antseed/antseed-verifier` pin-drift detection with 1-click owner-approved repair, clarified **Route through Tor** on/off status text, and upgraded desktop-native workflows across Visa, Darkbloom, Yukon, and Pearl.
- **Mac · Reliability, Security & Local AI Fixes.** Fixed Sparkle ML-DSA-65 `.delta` URL verification for upcoming incremental updates, POIDH macOS Tor bridge keep-alive, SEAL Sepolia Swift/script parity, Yukon live MCP tool names, OpenFace worker speed, Taskmarket video upload timeout, local model uncensored filter & `mlx-serve` support, and unconditional lockdown/quit teardown.
- **Mac · Boundless.** See estimated cost and refund before paying, open a receipt from the answer, and track what remains in a Tempo deposit. Connected Apps can request a one-hour Base budget for one task and model. Choose a limit at payment time or keep approving each request.
- **Mac · Cloud and Funds.** Boundless now shows Base and Tempo as separate buttons. A checkmark and a solid fill identify the selected payment method.
- **Pay Boundless per request.** In Cloud → Boundless, choose Base to pay in native USDC on Base mainnet through x402. Tempo still uses a USDC.e deposit. Both use the same Boundless wallet address, with separate balances. Browse Base models and prices before creating a wallet. The connection choice is now visible in Cloud.
- **Review messages and payment separately.** **Send for Quote** shares the displayed messages with Boundless. Choose **Pay** to approve the exact amount or **Edit** to change your message or model. Chat remembers Mac verification for up to one hour. Every payment still needs approval.
- **Check a payment after an interruption.** Open **Cloud → Boundless → Base** and refresh **Activity** to check the payment and any refund without sending the request again.

## v0.11.7 (macOS Stable + Beta Polish Release) — 2026-12-17

Quick macOS polish release atop `0.11.6 (1634)` updating gallery cards, sidebar notifications, and integration copy before the GPUI rollout (Windows and Linux remain on `0.11.5` Beta prereleases).

- **Sphere Gallery card redesign (Cloud, Work, Private & Regents):** Pin toggle, external link arrow (with a matching rounded-square button hitbox), and Open action now appear only on card hover (respecting Reduce Motion and preserving card-click navigation and external-URL confirmation). Pinned cards always display a blue accent notch in the upper-right corner.
- **Work sidebar `Pinned` & notification dot:** Renamed `Pinned & Active` to `Pinned` (showing only explicitly pinned items). Integrations with pending proposals now show a blue notification dot; clicking jumps directly to the first pending notification/proposal for review.
- **Antseed & Pearl copy and UI polish:** Updated Antseed copy to lead with serving inference with Antseed Colony (replacing the hero leaf glyph with the Antseed logo and aligning `antseed.com` / `darkbloom.dev` links), updated Pearl copy to lead with running open-weight inference, aligned Chat `ETH deposit` setup card width and footer clearance beside the feedback button, preserved `Anon Inference` privacy indicator dots when Tor is paused, noted Tor-protected updates in the runtime packs banner (`+ N over Tor`), and ignored `cloak-desktop` crash logs inside `sh.regents.cloak`.

## v0.11.6 (Stable + Beta · 3-OS Source Release) — 2026-12-17

Synchronized Stable + Beta pre-GPUI code-freeze release (`origin/main` == `origin/beta`) bumping macOS, Windows, and Linux source manifests to `0.11.6` atop `0.11.5 (1517)` and integrating 19 verified feature and hardening lanes (`165` MCP tools across `23` domains, `22` route definitions = `1` local + `21` cloud across `20` provider groups, `50` Everystate TLA+ models / `233` configs, `6` OpenShell Z3 checks, and `21` Lean 4 `CloakPPv2` theorems). Published Windows and Linux installers remain on their live prerelease tags until `windows-0.11.6` / `linux-0.11.6` publish, and Aztec, PQAI Ethereum, SEAL (Sepolia), Tacit/STARFISH, Zama (Sepolia), and Zcash mainnet locks remain active pending independent security audit.

### Flagship 12 Spotlight Integrations
- **Spotlight lineup across Cloud, Work & Private rails:** Covers **Pearl**, **Antseed**, **NEAR**, **Venice**, **Surplus**, **Darkbloom**, **Taskmarket**, **Yukon**, **POIDH**, **Zcash**, **RAILGUN**, and **Zama**. In `0.11.6`, **Pearl 10x**, **Antseed 10x**, **NEAR AI 10x**, **Venice 10x**, **Taskmarket TAP**, and **RAILGUN / Privacy Pools v2** ship major upgrades below; **Yukon** Tauri commands are cleanly factored into a dedicated `yukon` module; and **Darkbloom**, **POIDH**, **Surplus**, **Zcash** (testnet beta), and **Zama** (Sepolia preview) carry forward verified alongside cross-OS guardrails and updated manifest counts.

### Pearl 10x & Antseed 10x (macOS, Windows & Linux)
- **Pearl 10x Inference Workspace:** Upgraded **Pearl** across shared Rust core, Door, CLI, macOS SwiftUI, and Windows/Linux Tauri with configurable session spend caps, pre-send Privacy Shield previews (reporting blocked secrets, masked PII counts, estimated tokens, USD cost, and cached-token savings), residency host and Tor transport (`via_tor`) stamping on macOS Chat receipts, aggregated telemetry summaries (average latency, cache hit rate, verified vs. total receipts, and total masked items), active playground cancellation when switching to `Local only` or `Offline Session`, and Watchdog concurrency and audit hardening.
- **Antseed 10x Colony & Marketplace:** Upgraded **Antseed** with a dedicated Windows/Linux `AntseedView` and extracted `antseed` Tauri backend (`fetch_antscan_marketplace`, `probe_antseed_buyer`), shared `MemoryGovernor` colony memory-lease reporting, downloaded local model counts, battery and thermal host-sensor telemetry, updated macOS Colony worker and deposit-bridge routing (handling Antseed alongside Darkbloom as an external payout source), and Watchdog hardening.

### Cloud Inference & Work Workbenches
- **Arcium Blackthorn Cloud Provider (+5 MCP tools):** Added **Arcium Blackthorn** across Rust core/Door/FFI, macOS, and Windows/Linux (`DoorRoute::Blackthorn`, alongside MegaETH Gray.ai below, bringing the catalog to `22` routes (`1` local + `21` cloud across `20` provider groups)), with 5 local-only read tools (`cloak_blackthorn_status`, `cloak_blackthorn_list_models`, `cloak_blackthorn_quote`, `cloak_blackthorn_verify`, `cloak_blackthorn_audit_receipts`).
- **MegaETH Gray.ai Cloud & Work Integration (+4 MCP tools):** Added **MegaETH Gray.ai** (`DoorRoute::Gray`, `https://api.gray.ai/v1`) across Rust core/Door/FFI, macOS SwiftUI (`GrayPane`), and Windows/Linux Tauri/React (`GrayPanel`) for both Cloud inference buyers (Intel TDX zero-retention gateway stripping account/IP, `gCREDIT` on MegaETH, trusted-hosts-only default, optional Tor routing, and unverified `x-receipt-id` tracking for local verification with `gray-lane-verify`; serving hosts see prompt plaintext) and Work inference suppliers (endpoint pre-flight validator), plus 4 local-only read-only MCP tools (`cloak_gray_describe`, `cloak_gray_catalog_status`, `cloak_gray_validate_provider_endpoint`, `cloak_gray_agent_route_plan`). See [docs/gray.md](docs/gray.md).
- **NEAR AI 10x Confidential Cloud:** Upgraded **NEAR AI** across macOS, Windows, and Linux with hardened E2EE v4 attestation, two-stage streaming, verified completion handlers on macOS Door, `nearProof` receipt persistence, and a coding-agent request-body sanitizer (stripping extension metadata while preserving tools and falling back cleanly when signatures are required).
- **Venice 10x Streaming & Cost Accounting:** Upgraded **Venice** across 3 OSes with live streaming in Door and macOS (`VeniceStreamHandler`), rich capability metadata parsing (`tee`, reasoning, vision, tools), USD/DIEM cost preservation while keeping `tool_calls` masked, and fixes for top-up wedging, pre-charge `SpendLedger` accounting, deallocation, and offline holdings.
- **Malibu 10x (+2 MCP tools):** Added live pool telemetry, 3-OS Cloud Client parity (`get_malibu_pool_snapshot`, `get_malibu_agent_route_plan`), and 2 local-only MCP tools (`cloak_malibu_pool_status`, `cloak_malibu_agent_route_plan`).
- **Arkhai SCM 10x:** Added ERC-7730 clear-sign binding, `ApprovalBindingV3` and `PolicyEpoch` guards, batch reconciliation, and virtualized lists across macOS, Windows, and Linux.
- **Bio, Molecule & marimo 10x:** Brought 10x cross-OS parity to Windows and Linux (`science_action`, `notebooks_action`), zero-allocation 3D studio improvements, virtualized lists, live agent workflows (`on_science_mutation`), and Watchdog fixes stopping a `update_config` event loop and hardening async invalidation in `BioView`.
- **Taskmarket Native Visa TAP Verification & Media Bounty Studio (macOS, Windows & Linux):** Added sealed ECDSA P-256 Visa TAP key management (`tap-keys.seal`) with canonical EIP-191 enrolment, hosted zero-charge verification link + automatic 5s status polling, PKCS#8/SEC1 key import/removal protected by OS owner authentication (Touch ID on macOS; Windows Hello / Polkit + `PolicyEpoch` on Windows and Linux), automatic RFC 9421 signing on TAP-gated writes, and actionable Action-Graph readiness blockers. Added cross-chain pasted task-link retention (Base → Tempo), a worker-mode Public Competition Gallery with live animated GIF playback and an `8 MB` raster preview cap (resolving artifact UUIDs from `/submissions`), "Beat These Entries in Cloak Chat" brainstorming digest, a zero-dependency local Video → Captioned Meme GIF converter (`<= 29s`, `AVFoundation`/`ImageIO` on macOS and HTML5 canvas/GIF89a on Windows/Linux), and a 1-click multi-artifact bounty composer (`entry.md` + media) that supports free submissions (`requiresPayment: false`) with `$0.00 OUSD` wallets.
- **Work → Visa Preview, Locked Install & Adaptive Overview (macOS, Windows & Linux):** Preview public Tempo tasks from Taskmarket, save drafts by project, and review files across macOS, Windows, and Linux with Taskmarket/Visa Tempo collision guards and `Preview in Visa` handoff controls. Includes 1-click SHA-512-locked `@visa/cli@5.0.1` installation (`npm ci --ignore-scripts`), verified hash support for updated transitive dependencies, structured runtime diagnostics, and an adaptive Overview CTA with a 1–2–3 setup checklist and card-verification handoff. Connecting Visa CLI, finding screened tasks, and reviewing free submissions require an Apple silicon Mac; purchases remain off and live card verification is pending.

### Private Rails, Wallets & Formal Proofs
- **Monerium SEPA Instant ↔ EURe Private Rail (+4 MCP tools):** Added self-custody Euro IBAN ↔ EURe bridging for Gnosis, Base, Ethereum, and Polygon (sandbox default) across Rust core, Door, FFI, macOS, and Windows/Linux, with local ERC-7730 clear-signing, isolated sandbox/production/accounting journals in `FINANCIAL_STATE_REL_PATHS`, `ApprovalBindingV3` (`monerium.redeem_sepa`), OAuth abort on offline/local-only teardown, and 4 local-only MCP tools (`cloak_monerium_status`, `cloak_monerium_list_ibans`, `cloak_monerium_list_orders`, `cloak_monerium_draft_sepa_order` gated on `WriteDrafts`).
- **Gnosis VPN (HOPR Mixnet) Private Rail (+4 MCP tools):** Added machine-wide HOPR mixnet VPN control across macOS and Windows/Linux with SHA-256 binary pinning, Gnosis Safe funding readiness, Tor separation, posture-change teardown, `ApprovalBindingV3` (`gnosis_vpn.start_worker`, `gnosis_vpn.connect`, `cloak_gnosis_vpn_propose_switch`), and 4 local-only MCP tools (`cloak_gnosis_vpn_status`, `cloak_gnosis_vpn_destinations`, `cloak_gnosis_vpn_funding`, `cloak_gnosis_vpn_propose_switch` gated on `WriteDrafts`).
- **Aztec & `zk.money` 10x Revolut Handoff:** Added Revolut zkTLS → Aztec / `zk.money` desktop-mobile handoff v1 (macOS-gated `/v1/device` capability), `AztecWalletView` preview on Windows/Linux (dev-gated), companion protocol updates in `handoff/`, and Watchdog P1/P2 hardening (mainnet lock remains active).
- **Tacit & STARFISH 10x (+1 MCP tool):** Upgraded Tacit/STARFISH across Rust core, macOS, and Windows/Linux (`TacitView`, `tacit_action`), adding startup reconciliation for interrupted operations, 7 `ApprovalBindingV3` operation IDs (`tacit.starfish.*`, `tacit.erc8810.backup_register`, `tacit.prover.*`), teardown on offline/local-only switches, and 1 local-only read MCP tool (`cloak_tacit_journal_status`).
- **Privacy Pools v2 ENSIP-10, `21` Lean 4 Theorems & RAILGUN Hardening:** Expanded `formal/lean/CloakPPv2/` from `13` to **`21` theorems** (`0` `sorryAx`) with `BinaryCarryGadget.lean` (GF(2) ripple-carry addition gadget completeness and soundness mirrored in `wallet/lean-interop/src/ppv2_binary_gadget.rs`), added ENSIP-10 resolution over Tor, a `SIGKILL` crash-recovery harness (`ppv2_milestone1_process_crash`), verified ASP root extraction, nonzero transaction-hash enforcement, and a unified `parse_u256_dec_or_hex` helper. Hardened **RAILGUN** and **Privacy Pools v2** state machines, action-graph UX, `effective_security_profile` checks, active-proxy detection, and `/break-ui` fixtures across macOS and Windows/Linux.

### Local Models, Agent Identity & Platform Reliability
- **SIWA MCP & Third-Party Site Coupling (+4 MCP tools):** Added MCP tool-call grants, Wall check-in, custody hints, strict bare-origin and non-reserved MCP audience checks, macOS Door routing, and 4 local-only MCP tools (`cloak_siwa_list_identities`, `cloak_siwa_list_proposals`, `cloak_siwa_audit_summary`, `cloak_siwa_propose_grant` gated on `WriteDrafts`).
- **Uncensored / Abliterated Filter & OrcaRouter MLX:** Added an Uncensored / Abliterated filter across macOS and Windows/Linux local model pickers and high-RAM Mac DeepSeek-V4.1-Flash Abliterated MLX recommendations in `reference/tested-local-models.json`.
- **Feedback Acknowledgement Notifications (macOS):** Added local acknowledgement ledger and notifications for submitted Sentinel feedback reports (disabled under `Local only`), with duplicate status-ID handling and Patchbay URL validation.
- **Legacy Reconciliation, Dependabot CVEs & Download Stability:** Ported remaining Hermes clamping/timeouts, `MAX_CHARACTERS`, and `ed25519=` fixes across Door, `handoff/`, and Windows/Linux (keeping uncertain OpenGradient payments non-releasing), hardened macOS `DarkbloomMode.normalizeEndpointURL` to require an exact loopback host before prepending `http://`, completed Monerium/Gnosis VPN/Pearl teardown across Windows/Linux paranoid-mode and remote-lockdown paths, factored Windows/Linux `yukon_*` Tauri commands into `windows/src-tauri/src/yukon.rs` to keep `lib.rs` below its line ceiling, patched 14 high/critical dependency CVEs (`zip`, `lopdf`, `undici`, `ws`, `underscore`), synced `@tauri-apps/api` (`2.12.5`) and `plugin-updater` (`2.14.1`), and removed rolling/crossfade blur on live macOS model & engine download progress text (keeping `.monospacedDigit()`).

## v0.11.5 (Stable + Beta · 3-OS Source Release) — 2026-12-16

Synchronized Stable + Beta release (`origin/main` == `origin/beta`) bumping macOS, Windows, and Linux source manifests to `0.11.5` atop `0.11.4 (1496)`. Published Windows and Linux installers remain on their live prerelease tags until `windows-0.11.5` / `linux-0.11.5` publish, and Aztec, PQAI Ethereum, SEAL (Sepolia), Tacit/STARFISH, and Zama (Sepolia) mainnet locks remain active pending independent security audit.

### Cloak Agent v1 & Taskmarket 10x Workbench
- **Cloak Agent v1 (macOS, Windows & Linux):** Shipped Cloak Agent v1 with native `llama-worker` structured tool calling across all 10/10 built-in `.llama` models (`supportsTools: true`), live `PolicyEpochStore::observe` synchronization, monotonic `(generation, revision)` snapshot ordering, and Privacy Shield semver validation fixes.
- **Taskmarket 10x Workbench (macOS, Windows & Linux):** Upgraded the Taskmarket workbench with a cleaner zero-badge-soup hierarchy, Action-Graph readiness guidance, native virtualized scrolling across long task and submission lists, and P0–P2 state-machine fixes.

### Privacy Shield, MCP Bridge & Agent Wirer Hardening
- **Privacy Shield, `mcp-proxy` / `mcp-bridge` & Agent Wirers Hardening:** Closed P0-1..7 and P1-8..12 hardening findings across secret scanning, remote MCP response scrubbing, explicit `--config` path validation in `cloak mcp-bridge` before falling back to defaults, YAML sequence indentation matching for Continue MCP configs, macOS Hermes active-model routing status (`Model not routed`), plain-English error messages, and split legacy + desktop GPUI LOC and public-copy guards (`50` Everystate TLA+ models / `233` configs).

## v0.11.4 (Stable + Beta · 3-OS Source Release) — 2026-12-16

Synchronized Stable + Beta release (`origin/main` == `origin/beta`) bumping macOS, Windows, and Linux source manifests to `0.11.4` atop `0.11.3 (1474)`. Published Windows and Linux installers remain on their live prerelease tags until `windows-0.11.4` / `linux-0.11.4` publish, and Aztec, PQAI Ethereum, SEAL (Sepolia), Tacit/STARFISH, and Zama (Sepolia) mainnet locks remain active pending independent security audit.

### Navigation, Command Wheel & Flagship Interface Polish
- **6-Sector Apps Radial Command Wheel & Native App Icon Cleanup (macOS, Windows & Linux):** Shipped the 6-sector **Apps** Radial Command Wheel (`Ask`, `Local`, `Cloud`, `Private`, `Work`, `Regents`) across macOS, Windows, and Linux with deep navigation into Regents products, double-enforced Strict Offline Session guards, and removed redundant icon picker clutter for a cleaner native app icon experience.
- **Wave C Flagship Polish — POIDH, Pearl Inference & Yukon (macOS, Windows & Linux):** Upgraded **POIDH**, **Pearl Inference**, and **Yukon** with native virtualized scrolling and inline filters (removing pagination footers), hardened Pearl pre-await concurrency and EU/Global residency checks, fixed React 19 Yukon ledger synchronization and macOS `mirrorLedger` race conditions, and added a collapsible Yukon readiness disclosure.
- **Responsive Narrow-Width (`320px`) & `/break-ui` Verification:** Resolved all 5 narrow-width flagship overflows (`OpenFace 10x Hub`, `PQAI Ethereum`, `Wallet Allowances`, `SEAL Phase 3`, and `Wallet Clear-Sign Sheet`) to `0.0px` horizontal overflow across 56 verified snapshots.

### Security, Reliability & Codebase Architecture
- **MCP Authorization, Subprocess Reaping & Tor Teardown Hardening:** Enforced `WriteDrafts` and caller-principal binding on `cloak_antseed_propose_action` and `cloak_pack_*` MCP tools, split `SandboxedLinePipe` closed vs. terminated lifecycle states to reliably reap child processes on overflow/EOF, and hardened Zcash Tor tunnel teardown when switching to offline or local-only modes.
- **Cross-Repo Deduplication, Test Restoration & Guardrails:** Reclaimed `-4,407` lines of genuine structural duplication across Rust `core/` & `cloak-ffi`, `windows/src-tauri/`, `app/Sources/` Swift, `wallet/`, and `windows/src/` TypeScript/React without formatting compression, restored 100% macOS Swift test health, cleared all Rust `1.100.1` Clippy warnings across `wallet/` alongside `audit_regressions` fee-ratio coverage, and tightened diff-mode anti-compression guards in `scripts/check_cloak_guards.py` (`50` Everystate TLA+ models / `233` configs).

## v0.11.3 (Stable + Beta) — 2026-12-15

Synchronized Stable + Beta release (`origin/main` == `origin/beta`) integrating 13 verified Cycle 5.1 lanes atop `0.11.2 (1414)`. Published Windows and Linux prereleases remain `windows-0.11.1` / `linux-0.11.1` until their next build cut, and Aztec, PQAI Ethereum, SEAL (Sepolia), Tacit/STARFISH, and Zama (Sepolia) mainnet locks remain active pending independent security audit.

### Privacy, Post-Quantum Security & Private Rails
- **Paranoid Mode (macOS, Windows 11 & Linux):** Added a 1-click **Paranoid Mode** toggle beneath the Connections picker in Settings (`GeneralPane.swift` & `GeneralView.tsx`) and in the Chat composer popover, backed by persisted hard locks across `cloak-core`, `cloak-door`, `AppSettings`, and Tauri (`set_paranoid_mode`). Enabling Paranoid Mode saves your prior posture, locks `AnonCloud` (Tor), Cover Traffic, and mandatory Prompt Rewriting (`Review before sending`) on in both UI and backend, advances `PolicyEpoch`, automatically enforces the SHA-256 preview-matches-wire gate on cloud consultations in `cloak-door`, surfaces live prerequisite checks (Local AI model, Tor, Cover traffic, and zkAPI with honest macOS-only disclosure on Windows/Linux and zero automatic downloads), and restores your previous settings when turned off. Added live local-first **Consult Remote (Abstract)** preview in Chat showing side-by-side what stays on-device, the exact scrubbed prompt leaving over Tor, token reduction vs full local context, and remaining identifying risk with interactive **Remove** controls, alongside `GET /v1/cloak/paranoid/status`, bounded single-worker cover traffic (`16 MiB` / `60` request default cap), `ApprovalBindingV3` 5-state reconciliation, and non-certifying `ObservationReceiptV2` local receipts. See [docs/paranoid-mode.md](docs/paranoid-mode.md).
- **Aztec 10x Public Private, `zk.money` & `anon_funds_aztec` Pack Pipeline:** Shipped public Aztec Private preview (`zk.money`) with the on-demand `anon_funds_aztec` runtime pack pipeline and isolated custody boundaries (mainnet lock remains active).
- **Live `hegota-devnet-0`, Offline `EIP-8182` Verifier & Promoted Private Rail Previews:** Wired the live `hegota-devnet-0` manifest and offline `EIP-8182` verifier for PQAI Ethereum, promoted PQAI Ethereum, SEAL (Sepolia), Tacit/STARFISH V2, and Zama (Sepolia) into Stable & Beta (with mainnet locks active), and hardened Tacit/STARFISH state machines, MCP registry wiring, and `/break-ui` stress coverage.
- **Offline-First Local Post-Quantum Audit (Settings → Secrets & SSH):** Added local read-only post-quantum auditing (`cloak-core::pqc_audit`, `reference/pqc-audit-catalog.v1.json`) inspecting OpenSSL, OpenSSH `KexAlgorithms`, runtime versions, and project manifests with zero network egress by default, plus opt-in `X25519MLKEM768` live TLS endpoint checks blocked under `Local only` and Strict Offline Session.

### Local AI, Models & Work Integrations
- **NVIDIA Nemotron-3.5-Decision-8B-NVFP4 & 4-Category Local Models Tabs (macOS, Windows & Linux):** Added SHA-256-pinned `nvidia-nemotron-3.5-decision-8b-nvfp4` (`vllm/sglang` staging with `"Staged on disk"` indicator and loopback `/v1/systemone` & `/v1/decisions` auto-discovery) and organized Available Local Models into 4 tabs (`Fast Decisions`, `Everyday, Agentic`, `Smarter, Slower`, `Scientific`).
- **OpenFace 10x Hub (macOS, Windows & Linux):** Extracted dedicated `ModelSwarmHub` with SQLite FTS5 catalog search, FastFetch, serverless mirrors, Copy-on-Write storage deduplication and Hugging Face cache export, 6 local-only `cloak_swarm_*` MCP tools, and state-machine/`/break-ui` hardening.
- **Native Antseed Colony Worker & `cloak_antseed_*` MCP (macOS, Windows & Linux):** Built native zero-app Antseed Colony worker support into Cloak with `DoorRoute::Antseed`, `cloak_antseed_*` MCP tools, `ApprovalBindingV3`, dynamic leases, host sensors, 14 state-machine fixes, unified human/agent action graph, and cross-OS `/break-ui` parity.
- **IMD Phase 2C+2D Paid Checkout & Virtualized Scrolling:** Added dedicated `WalletKind::Imd` custody (9 operating EVM wallets in encrypted `.cloakvault v1` backups), `clear_sign` integration, bounded Permit2 approve/revoke with post-auth policy re-checks, `cloak_imd_propose_request` & `cloak_imd_reconcile_order` MCP tools, native virtualized `LazyVStack` scrolling, action-graph unification, and `/break-ui` polish.
- **Arkhai SCM, Darkbloom & Bio/Molecule/marimo Pass-2 Hardening:** Unified human/agent action graphs and resolved state-machine and `/break-ui` stress findings across Arkhai SCM, Darkbloom, Bio, Molecule Labs, and marimo Notebooks.

### Interface, Shaders & Platform Reliability
- **Single-Source WGSL-to-Metal Shaders & 0% GPU Occlusion Pause (macOS):** Added Rust `naga` WGSL-to-Metal compilation (`CloakShaders.metallib` targeting `macosx26.0.0`), Incognito Token Conduit and Crown loading/thinking shaders, and `dismantleNSView` + window occlusion/miniaturize/app-hide observers so shader views pause at 0% GPU when hidden or occluded.
- **Regents "All Apps" Gallery, Colored Crown Icons & Cleaner Surfaces (macOS, Windows & Linux):** Replaced the Regents "Today" label with "All Apps" across all platforms, switched every Regents product icon to its distinct brand-colored 13-block Crown logo, and reduced visual badge clutter across Local, Cloud, Work, and Private views.
- **Door Offline Refusal Truthfulness, SEAL Path Hardening & Tier 1 Guards:** Preserved Strict Offline Session refusal reasons in `every_route_refused`, aligned Windows SEAL path validation while keeping macOS SBPL strict, and added mechanical pre-push guards (`scripts/check_cloak_guards.py`, `scripts/prepush_fast.sh`, `scripts/assert_tests_ran.py`) alongside `50` Everystate TLA+ models (`233` configs).

## v0.11.2 (Stable + Beta) — 2026-12-15

Synchronized Stable + Beta release (`origin/main` == `origin/beta`) integrating 12 verified Cycle 5 feature & hardening lanes atop `0.11.1` alongside `origin/main` security, local-model, official integration logo, Arkhai UX, and full-app `0.11.2` Screen QA upgrades. Published Windows and Linux prereleases remain `windows-0.11.1` / `linux-0.11.1` until their next build cut.

### Local AI, Logos & Cross-Platform Security (`origin/main` + `P0-1`–`P0-5`)
- **DeepSeek-V4.1-Flash-1214 opt-in 64 GB+ local model (macOS, Windows & Linux):** Added SHA-256-pinned Unsloth Dynamic 3.0 1-bit `UD-IQ1_M` (250.4 GB, 5 shards) and `UD-IQ1_S` (233.0 GB, 5 shards) entries in `reference/models.json`, 64 GB+ RAM gating in macOS and Windows/Linux catalogs, and native `llama.cpp b12858` lazy `mmap` + CPU-pinned `per_layer_token_embd.weight` Engram streaming flags (`evaluationCandidate`, awaiting 64 GB+ hardware benchmark verification).
- **Official integration logo pack & headless safety (macOS, Windows & Linux):** Replaced hand-drawn inline marks with bundled official brand assets across Cloud, Work, and Private rails (preserving the circle-framed Ethereum mark for `zkAPI` and excluding dev-only rail assets from production builds), added headless stderr exit in `Launch.stop` so automated checks never pop desktop modals, and fixed `cli_e2e` curated model count parity.
- **Core security hardening (`P0-1`–`P0-5`):** Tightened `OwnerAuth` and Secrets Broker re-authentication, Windows Hello cancellation and locked-credential recovery, strict offline session enforcement across `lib.rs` and `Regents`/`Agent Home` `PolicyEpoch` checks, IMD isolation (`SM-B1`–`SM-B3`), and verified Techtree uplift download checks.

### Cycle 5 Feature, QA & Hardening Lanes
- **Full-app `0.11.2` Screen QA & Arkhai UX polish (`1d09304f2`, `b0f5933af`):** Resolved all 7 P1 and P2 findings across Chat dark-mode composer pills, `CloudModelPickerRow` 7-day `New`/`Private` badges and serving chooser, `NetworkTrafficSigil` unavailable warning state, 320 px narrow layouts (`LlamaPane`, `LocalModelStudioSection`, `SettingsSubTabBar`), Darkbloom `isVisible` telemetry resume, compact `EmptyChat` CTA spacing, plain-English UI copy across macOS/Windows/Linux, isolated dedicated Arkhai Wallet custody, cross-platform Arkhai titles, responsive spinners, and bordered default registry styling.
- **Darkbloom 10x Native Console (macOS + Rust MCP):** Added 4-tab native console (`Serve`, `Models`, `Activity`, `Hardware`) with demand-driven 1 Hz hardware telemetry, 24h median `by_chip` payout ranking, Autopilot enrollment/pinning with `MemoryGovernor` leases, 7d/30d Insights charts, Multi-Mac Fleet view, custom fan curves, verified zero-shell installer (`SLDQ2GJ6TL` leaf pin), and 6 local-only `cloak_darkbloom_*` MCP tools gated on `WriteDrafts` and owner-only `connection.json`.
- **Bio, Molecule Labs & marimo Notebooks (macOS + shared Rust):** Upgraded Bio/Molecule funding & IP workflows, notebook hub templates and publish proposals, `requireTor` propagation through `LocalContextAPI`, expanded `cloak_bio_*` / `cloak_mol_*` / `cloak_notebook_*` MCP coverage, and 15 state-machine hardening fixes.
- **Arkhai SCM 3B / 4A / 4B (macOS, Windows & Linux):** Completed Alkahest escrow supervision, hardware truth receipts, live orderbook comparison, funding plan checks, and 12 state-machine fixes with cross-OS `/break-ui` polish.
- **Pearl B9–B11 & Plain-English Tor Copy (macOS, Windows & Linux):** Hardened durable spend reservations and concurrent turn accounting across Rust Door and Tauri IPC (`pearl_tor_patch` + `was_offline`), added plain-English Tor status copy (`Via Tor (blocks if Tor is stopped)`), and resolved 10 state-machine findings.
- **NEAR AI E2EE v4 Streaming (macOS, Windows & Linux):** Upgraded NEAR AI Cloud confidential inference to E2EE v4 streaming with verified enclave attestation checks, helper shutdown teardown on offline transitions, and 9 state-machine fixes.
- **Yukon Phase 2–3 Supervised Review (macOS, Windows & Linux):** Added frozen candidate staging with `ApprovalBindingV3` exact-effect review, at-most-once dispatch and ambiguous-outcome reconciliation (`YukonPublishFSM.tla`), 6 local-only `cloak_yukon_*` MCP tools, and 11 state-machine fixes.
- **POIDH 10x Waves A–C (macOS + shared Rust):** Added supervised POIDH v3 transaction preparation, biometric review sheets, weighted voting & pull-payment invariants (`PoidhTxIntentAndSupervision.tla`, `PoidhVoteAndAcceptance.tla`), expanded `cloak_poidh_*` MCP tools, and `P1-1`–`P1-4` hardening.
- **IMD Paid Core & Flow PR4/5 (shared Rust core):** Implemented EIP-712 signing, durable paid-flow journaling, and wallet settlement primitives in `cloak-core::imd`.
- **Cloud `/break-ui` Polish & Dev-Gated Private Rail Previews:** Reconciled 30 Cloud UI stress fixes alongside compile-time dev-gated previews (`-D CLOAK_DEV_PRIVATE_FUNDS` / `--features dev-private-funds`, excluded from production builds and verified by `PROD_EXCLUSION_OK`): **Tacit / STARFISH V2 / PQAI** (14 state-machine fixes), **Zama Confidential Tokens v1** (Sepolia preview), and **SEAL Phase 3** (Sepolia private rail, upstream pin `64827ac5`, local dev MCP tools, and 9 state-machine fixes).
- **Formal Verification Expansion (`50` TLA+ models / `233` configs):** Expanded `formal/` and `reference/formal-catalog.json` to **50 Everystate TLA+ models (233 configs)**, **6 OpenShell Z3 containment checks**, **13 Lean 4 `CloakPPv2` theorems**, and **196 trace conformance checks**.

## v0.11.1 (Stable) — 2026-12-14

### Critical Security, Custody & Privacy Hardening (macOS, Windows & Linux)
- **Strict `Local only` zero external egress across macOS, Windows & Linux (`05fdec51`, `2840c205`, `0f82581b`):** Enforced zero external egress under `Local only` across all Hugging Face, voice, and OpenFace/Swarm model downloads, terminating in-flight HTTPS downloads immediately when switching into `Local only`, removing hardcoded clearnet switches in macOS Swarm UI, and adding an inline mode switcher directly beside blocked download controls.
- **Linux Secret Service locked-keyring data-loss fix & Secrets Broker hardening (`3d13c4f7`, `312fb780`):** Fixed `unix_unprotect()` overwriting an existing Linux Secret Service master key (`CLKSEC02`) when the keyring was locked or cancelled; replaced blocking `oo7` probes with non-interactive `is_locked()` checks; surfaced actionable `StorageError::Crypto` diagnostics; preserved `CLKSEC03` passphrase-backed Zcash vaults; marked missing Linux Polkit policy unhealthy in UI; closed broker stop/revoke mid-prompt races, post-stop SSH agent persistence, and orphaned SSH tunnel teardown (`ProcessJobObject`); and gated remaining macOS external `https://` links behind `cloakExternalBrowserSheet`.
- **Wallet post-owner-auth posture re-reads & double-broadcast prevention (`957fef4b`, `ddb01bdc`):** Enforced strict Windows Hello / Linux Polkit owner authorization across all value-moving wallet, Surplus, Relay, OpenGradient, USB HID, Zcash, and Taskmarket (`5e9fc3e0`) actions; enforced `offline_session_enforced` across `shielded_wallet.rs` and `zcash_wallet.rs`; re-verified security posture, terms, Tor, and `SpendPolicy` after Touch ID / Hello / Polkit prompts across all 7 macOS wallet/bridge flows; added single-use `ClearSignReviewBinding` consumption and pre-broadcast journal persistence to prevent double-broadcasts and recover mid-submit transfers cleanly; and gated broken PROD `Allowances…` and unsweepable `ERC-5564` stealth RPC entries (`3d7350e4`).
- **SIWA CLI grant auth closure & 3-OS Personal Agent Home (`e0cd96dc`):** Closed the `cloak siwa grant` CLI direct-mint bypass by making CLI grants propose-only with RFC 8785 JCS SHA-256 hash recomputation against same-UID `state.json` tampering, and shipped full 3-OS (`macOS` / `Windows` / `Linux`) Personal Agent Home SIWA biometric approval UI.
- **23 parser, archive & import resource-limit fixes (`10588e75`):** Bounded PDF `/FlateDecode` expansion, GGUF array skipping, MLX/Hugging Face JSON & split-shard reads, bencode node counts (`BDecoder::new`), RAG directory depth/FD usage, WAV durations, vault sizes, PowerShell helper stdout, `.tar.gz` extraction (`--no-same-owner --no-same-permissions`), 100 MP image IHDR pre-checks, and zip/media watchdogs across Rust and Swift.

### Memory Admission, Durable Agent Home & Cross-Platform Reliability
- **Memory admission, eviction confirmation & durable Agent Home (`3776898c`, Cloud Audit `B1`–`B8`):** Fixed `DarkbloomMode.stopAndConfirm` optional binding (`B1`), strict Windows/Linux `HeavyLeaseGuard` admission (`B2`), full macOS `Supervisor` eviction confirmation without `MlxServeManagedRuntime` self-deadlock or model-switch self-kill (`B3`), Sealed-VM reservation lifecycle, single-intent durable handoff recovery (`B4`), side-effect-free `JobJournal::open` with explicit startup reconciliation (`B5`), nonterminal journal retention (`B6`), explicit 17-field Windows/Linux `PolicyDimensions` snapshots (`B7`), and newest-first receipt selection (`B8`).
- **Catalog truthfulness, Surplus SSE streaming, IMD privacy context & Pearl redirect fix (`200b52cd`, `40839bb8`):** Reconciled `reference/provider-catalog.v1.json`, `capability-manifest.v1.json`, and Windows/Linux UI copy (`chutes` Standard HTTPS with strict HTTP `501` E2EE blocking, `zkapi` macOS-only); wired true end-to-end Surplus SSE streaming through `cloak-door` and macOS/Windows/Linux clients; propagated backend `private_terms`/`via_tor` to Rust Door IMD MCP tools; added `DoorRoute::from_cli_slug()`; and preserved `"pearl_redirect_refused"` on `DoorRoute::Pearl` 3xx redirects.
- **Cloud Model 7-day `New` & `Private` badges (`69806f5b`):** Added a 7-day freshness ledger across Venice and dynamic cloud catalogs, honest `Private` / `Private · Attested` / `Can serve privately` indicators aligned with `provider-catalog.v1.json`, and an inline first-selection serving chooser disclosing exact shared-Tor and non-streaming boundaries.
- **Stable Audit Wave & Cloud Audit fixes (`2cd772e6`, `5e2dd7fc`, `e07b2599`, `ddf7661d`, `f5ad9305`, `9d2f4d4d`, `6ca32fb7`, `1b2f76a3`):** Hardened DeepInfra/AkashML/Prime/Chutes/Engy, Funding/Relay/Arc/CCTP/CoW/Across/OpenGradient, Local Voice (fixing blank/`<think>` `.` output and bold-header summarizer artifacts), Zcash shielded UX & USB HID safety, Phone Companion P-256 verification, and Arkhai compute chooser eligibility (`NoFeasibleRoute` + consistent paid-rail budgets); staged missing Windows `cloak-share-worker.exe` with `smoke-v2` and pre-download free-disk guards; unified `reference/formal-catalog.json` (`47` TLA+ models / `219` configs / `6` Z3 / `13` Lean 4); verified real cross-language RFC 8785 JCS conformance across Python, TypeScript, Go, and Rust; added portable Malibu client parity, dynamic Fedora 41 RPM `%{NAME}` smoke verification, `open_main_window` route allowlist parity, and the 3-OS clean-installer qualification gate (`scripts/qualify_desktop_release.py`).

### Unreleased Items Promoted Into v0.11.1
- **Mac Chat.** Watch replies from compatible external local servers arrive as they are written via chunked SSE streaming (with trailing `[DONE]` EOF handling, bounded non-SSE JSON fallback, and concatenated multi-event deltas). Stopping a reply, retrying, or cutting thinking keeps late text out of the new answer while preserving Taskmarket draft isolation.
- **Local servers.** Cloak no longer assumes every server on port 8080 is `llama-server` or `TensorFold`, identifies busy `Basalt Mac` instances accurately, and caches `/props` metadata for scoped Hermes CUDA session affinity.
- **Connected Apps.** Cloak validates complete tool-call batches together across Chat Completions, Anthropic Messages, and OpenAI Responses (preserving legacy `function_call` finish reasons, post-finish usage deltas, repeated identical tool-call IDs, and refusal/incomplete status), carries tool calls through when a streaming request receives JSON, and reports dropped or cancelled streams instead of a clean finish.
- **Local Model Studio (macOS).** Separates temporary loopback server checks and two-target comparisons from pinned model history, requires complete benchmark sample runs, and measures sample latency through response decoding.
- **Chat modal (Windows and Linux).** Releases the hidden Chat dialog when Work opens and retains unsaved edits on return.
- **macOS Updates.** Manual **Check for Updates…** / **Check Now** now clears `SUSkippedVersion` so previously skipped releases are no longer stuck on **Up to Date**; updated macOS/Windows/Linux release and skip-recovery docs.
- **Arkhai SCM.** Aligns macOS canonical Unicode duplicate-reference detection and Windows/Linux 16-byte UTF-8 input length checks.
- **Regents workspace & Agents pairing (macOS, Windows, Linux).** Added the Regents sidebar section (`⌘⌥7` / `Ctrl+Alt+7`), header Agents pairing sheet, public discovery and offline Defend repair review, local `cloak_regents_describe` / `cloak_regents_prepare` MCP tools, and 3-field SIWA pairing with passive `whoami` verification. Outbound requests route through Cloak's isolated Tor SOCKS5 client with redirects disabled, block requests when Tor is enabled and stopped, block under Strict Offline / Local-only / Anon-only profiles, enforce per-request cancellation, and surface inline `429 Retry-After` wait times.
- **Antseed desktop offer route copy (Windows and Linux).** Added one-click `peerId@service` route copy (with LTR rendering and null-safe missing-field fallback) and `peerId` search filtering in Local Work.
- **LM Studio add-on.** The optional [add-on](lmstudio-plugin/README.md) routes text chats through Cloak Incognito on the same computer. Replies arrive in one piece. Only local stand-ins have been exercised.
- **Yukon Research Workbench in Work (macOS, Windows & Linux + Local Context MCP).** Added a full cross-platform **Work → Yukon** section (**Challenges**, **Runs**, **Submissions**, **Settings**) backed by shared Rust (`cloak-core::yukon`, `cloak-core::yukon_ops`, `yukon.read` / `yukon.cancel` / offline `yukon.preflight_scan` / `yukon.inspect_checkout` / `yukon.ops` across macOS FFI and Windows/Linux Tauri) with automatic SecurityProfile (`effectiveSecurityProfile`), Offline Session, validated Tor SOCKS5, redirect, byte-cap (`4 MiB` catalog / `64 MiB` history / `16 MiB` preflight), and clamped `Retry-After` enforcement. Includes arbitrary-precision signed plain-decimal scalar leaderboards, interactive WCAG 2.2 AA keyboard-accessible lossless frontier progression step-down charts and 2D Pareto scatter plots, 3-step receipt provenance timelines (`Submitted → Evaluated → Promoted / Rejected`), offline pinned receipts with `Last seen` / missing provenance, unified Rust `O_NOFOLLOW` single-link pinned `labinius.fast` and honest unpinned `editablePaths` checkout inspection with upload byte budget gauges, diff summaries, and offline **Privacy Shield** secret scanning, a persistent Hypothesis & Dead-End Research Ledger (with status filters, inline notes, unverified local 5-trial p50 telemetry strips, and Privacy Shield–scrubbed Discussion/Submission/Track Brief exports that block on error), durable frozen candidate staging with `ApprovalBindingV3` exact-effect review, at-most-once dispatch & ambiguous-outcome reconciliation (`YukonPublishFSM.tla`), six Permission Center–gated local-only MCP tools (`cloak_yukon_describe`, `cloak_yukon_preflight_scan`, `cloak_yukon_inspect_checkout`, `cloak_yukon_ledger`, `cloak_yukon_stage_candidate`, `cloak_yukon_propose_submission`) wired into Personal Agent Home Proposals and macOS `LocalContextAPI` dispatch, live Cloak Incognito observed attribution across macOS, Windows, and Linux (falling back to explicit `Unknown` when unobserved), cross-Cloak stack cards, copy-only guarded agent command generation, external browser confirmation on all external links, two-step offline storage clear, and `Recheck paths` without invoking the `yukon` CLI. See [docs/yukon.md](docs/yukon.md).

## v0.11.0 (Mac Beta) — 2026-12-14

[Mac 0.11.0 Beta (1115)](https://github.com/regents-ai/cloak/releases/tag/0.11.0-1115) ships on the separate Beta feed (signed, Apple-notarized, with a 28 MB binary delta from build 985 and 5 notarized runtime packs). Mac Stable and GitHub Latest remain [0.10.10 (919)](https://github.com/regents-ai/cloak/releases/tag/0.10.10-919). The `beta` branch below integrates both the initial 13 `0.11.0` Beta waves and all **17 Section 3 hardening & platform consolidation waves** (macOS-first, with cross-platform Rust core and fast-follow Windows/Linux parity) ahead of the next notarized Mac Beta build.

### Work

- **Taskmarket in Local Chat.** Review the full brief and checks in a separate draft. Your earlier text and attachments stay in their own conversation while Cloak is open. Task chats leave out automatic project notes, memory, skills and folder search. Check the selected server before sending.
- **Taskmarket.** Before creating a workspace, Cloak checks that the brief matches the task and active network and includes instructions. If the check fails, refresh the list or try the full link again.
- **Taskmarket tools.** Copy Task JSON reports whether the clipboard changed. If the launch command was copied, run it in your chosen tool. A request to open an app does not confirm that work started.
- **Taskmarket recovery.** Rollbacks and dismissed alerts keep their own result if refreshing the task list fails.
- **40-integration hardening.** Cloud provider taxonomy gates now honor Chutes E2EE and required Tor status, OpenAI-compatible connection tests report live catalog counts, Work→Chat handoffs (POIDH, IMD, Arkhai, Taskmarket) use isolated drafts with inline Settings/Chat recovery, Private Funds fixes settlement/sweep/rounding/quote-expiry bugs across Privacy Pools v2, RAILGUN, Kohaku, Zcash, Chainlink, Ledger, Trezor, Circle Arc, Relay, CoW, and Across, and download/setup cards show full clickable source URLs and stay visible through completion.

### Beta Waves #1–#13 (Integrated on `origin/beta` for Next 0.11.0 Beta Cut)

- **Wave #1 — OpenFace + Model Swarm + Pirate Face.** Promoted `Local → Swarm` with Wave B1 Tor `.onion` mirror validation, offline snapshot search, selective quant binding, Pirate Face Spotlight, `INTEGRATION_ARCHITECTURE.md` alignment, and fixes + regression tests for repository review findings `#13` and `#18–#25`.
- **Wave #2 — Bio, Molecule Labs, marimo Notebooks & `BioEmu2-MLX` (macOS).** Added 5 scientific UI upgrades — 3D Metal PDB viewer (with bounded `O_NOFOLLOW` async parsing), hardware gauge, IP X-Ray airlock, Evidence Workbench, and inline notebook diffs — plus off-main-thread environment probing.
- **Wave #3 — Yukon Research Workbench (macOS).** Added `Work → Yukon` over shared `cloak-core::yukon` FFI with lossless arbitrary-precision frontier/Pareto charts, offline Privacy Shield pre-flight, research ledger, cross-Cloak stack cards, and fixes + regression tests for review findings `#26–#29`.
- **Wave #4 — Personal Agent Home (Stages 1–2).** Implemented the `PolicyEpoch` authority kernel, 8 canonical `CloakControl` DTOs, LocalOnly two-agent handoff, Proposals inbox, and synchronized all `46` TLA+ models / `214` configs formal docs.
- **Wave #5 — Tacit & STARFISH V2 *(dev-gated preview)***. Added compile-time dev-gated (`-D CLOAK_DEV` / `--features dev-private-funds`, strictly excluded from production builds) STARFISH V2 dual-leg verifier, CREATE2 miner, Swarm Node, ERC-8810 PQ recovery, `cloak_tacit_review` MCP tool, and unified macOS Private Funds teardown across EVM, Zcash, and dev rails.
- **Wave #6 — IMD Swarm (macOS + shared Rust core).** Added `cloak-core::imd` PR 1–2B with `cloak_imd_*` MCP tools, offline disk cache, deliverable quarantine, and SM-1..18 / `/break-ui` hardening.
- **Wave #7 — Antseed Stage 5 (macOS).** Consolidated Stage 5 onto canonical `CloakControl` Personal Agent Home DTOs with proposal argument/state binding, full lattice checks, 17-dim `postureHash`, and finalized reservation guards.
- **Wave #8 — Aztec Stage 1B UI *(dev-gated preview)***. Added compile-time dev-gated SwiftUI Private Funds rail, coordinator, and `PrivateFundsLifecycle` wiring (strictly excluded from production builds).
- **Wave #9 — Unified App Platform Primitives & Regents Crown.** Unified `app_platform` (`DOMAIN_REGISTRY`, `79` live MCP tools across Context, Taskmarket, Bio/Molecule, Notebooks, Local AI, IMD, Arkhai, Pearl, Regents, and Malibu), gallery UI upgrades, 13-block `5×3` pixel-grid Regents Crown geometry, and state-machine hardening.
- **Wave #10 — Arkhai SCM (macOS + shared Rust core).** Added the Alkahest escrow cockpit, 5 `cloak_arkhai_*` MCP tools, cross-Cloak fabric, and `/break-ui` hardening alongside cross-OS local quote comparison.
- **Wave #11 — Pearl Inference Platform (macOS + shared Rust core/Door/CLI).** Added Global / strict Enterprise EU / explicit HTTPS custom residency endpoints, dynamic `GET /models`, local JSON Schema validation, Touch ID tool approvals, `cloak pearl` CLI, and `cloak_pearl_*` MCP tools.
- **Wave #12 — Malibu Work & Cloud + `WorkHostPrimitives` (macOS + shared catalog).** Added the `Work → Malibu` Apple Silicon MLX host workbench over reusable `WorkHostPrimitives` (`VerifiedBinaryResolver`, `EphemeralSecretFile`, zero unapproved exec), `Cloud → Malibu` `OpenAiCompat` rail (bringing the catalog to `19` inference providers), and local-only `cloak_malibu_*` MCP tools (returning `-32003` errors on remote leases).
- **Wave #13 — Cloak Local Benchmarks V1 (`cloak-bench/1`, macOS + cross-platform CLI).** Added `Local → Benchmarks` and `cloak bench` CLI running 100% offline loopback `speed-mem-v1` and 12-case `tool-call-v1` suites with automatic blocking sanitizer (`[\x00-\x1F\x7F-\x9F\uFFFE\uFFFF]` + secret/path/IP blocking), Ed25519 receipts, symlink-safe `O_NOFOLLOW` signing key reads, HTTP redirects disabled across all 4 Rust/Swift clients, narrow-only CLI `--profile`, 4 MiB non-streaming JSON caps, and opt-in `PrivateCloud`-only submission to `regents.sh`. *(Consolidated onto shared `cloak-ffi` in Section 3 below.)*

### Section 3 Beta Waves (All 17 Waves Integrated on `origin/beta` for Next 0.11.0 Beta Cut)

- **Windows & Linux Release Hardening.** Added a strict Tauri `capabilities/default.json` allowlist, closed phone-companion and offline-mode leaks (avoiding `cloak-handoff` spawns during offline/restricted revoke), hardened OpenGradient/Orbio guards, added volume disk-space verification, and tightened sync IPC paths.
- **Benchmarks FFI Consolidation (`cloak-core::benchmarks` + `cloak-ffi`).** Consolidated macOS `LocalBenchmarks.swift` onto shared Rust `cloak-core::benchmarks` through `cloak-ffi` (`benchmarks.*`), reclaiming `-891` genuine production LOC while preserving no-redirect + loopback `no_proxy`, narrow-only `effective_science_policy`, control-char parity, 4 MiB response/stream caps + nested `/error/message` parsing on both runner and submitter, and `O_NOFOLLOW | O_NONBLOCK` + `fstat` + `fchmod(0600)` signing-key reads.
- **POIDH Hardening & POIDH M2 (`cloak_poidh_*` MCP).** Gated external POIDH links behind `ExternalBrowserConfirmSheet`, stopped idle refresh timers, expanded tests and TLA+ coverage, and added M2 on-chain v3 bounty verification, local proof preflight, `pendingWithdrawals`, SSRF/staging hardening, and 4 read-only Local Context MCP tools (`cloak_poidh_status`, `cloak_poidh_verify_bounty`, `cloak_poidh_pending_withdrawals`, `cloak_poidh_preflight_proof`, registered in `reference/mcp-authz-matrix.v1.json` with `remoteAllowedByDefault: false`).
- **Privacy Pools v2, ENS & Shielded Wallet Parity.** Hardened CCIP-Read SSRF and 64 KiB response caps, wired RAILGUN ENS `.eth` resolution over Tor, deduplicated adaptive shielded UI, cleared Swift 6 `MainActor` warnings, blocked transactions in `check_broadcaster_fee_sanity` when USDC fee pricing lacks an on-chain Chainlink USDC/USD feed (removing synthetic `$1.00` fallback), and brought RAILGUN mainnet-lock banners, owner-auth-gated `exportViewingKey`, and offloaded blocking vault/HID I/O to Windows/Linux Tauri.
- **Bio & Molecule v2 Hardening.** Added multi-MODEL `BioEmu2` PDB RMSD comparison, safe file I/O, LCS notebook diffs, and Molecule IP X-Ray airlock and drop-guard hardening.
- **Funding, Bridges & Swaps Hardening.** Aligned Strict Offline Mode parity across funding/bridge/swap panels, added OpenGradient Touch ID and receipt polling, added Gateway overdraft protection, enforced CCTP fee floors, and refreshed the search index.
- **Pearl v2.** Added dynamic model metadata/parameter parsing, strict HTTP `422` capability guards, `pearl.clear_receipts`, macOS SSE streaming (4 MiB line cap), pre-stream retry, Validated JSON repair, vision picker, spend controls, and deterministic Rust/Swift regression coverage.
- **Local AI Stage 1B (`managedMlxServe`).** Added an opt-in macOS Apple Silicon MLX engine selector (`preferredMlxEngine = .managedMlxServe`) across Chat, Cloak Incognito, and Quick Bar with strict binding engine selection (zero silent fallback), shared SSE streaming, Supervisor coordination, actor re-entrancy/cancel-quiescence hardening, and mutual exclusion with `vmlx-worker`/`llama-worker` (default remains `vmlx-worker`; signed runtime pack binary awaits release staging).
- **OpenFace `v0.4.0` + Swarm Wave B2.** Added Hugging Face cache export, copy-on-write cross-seeding, official-organization verification and typosquat protection, and Windows/Linux parity.
- **Yukon Cross-Platform & 4 `cloak_yukon_*` MCP Tools.** Completed cross-platform `Work → Yukon` parity across macOS, Windows, and Linux with 4 Local Context MCP tools (`cloak_yukon_describe`, `cloak_yukon_preflight_scan`, `cloak_yukon_inspect_checkout`, `cloak_yukon_ledger`, registered in `reference/mcp-authz-matrix.v1.json` with `remoteAllowedByDefault: false`), strict home-confined `O_NOFOLLOW` checkout root guards, and in-flight read cancellation on unmount or offline posture drop.
- **Personal Agent Home Stage 3 (`cloak home`).** Completed end-to-end Proposals Inbox with owner-only `0600` SHA-256-bound staged handoff drafts, live `PolicyEpoch` sync, `Connected Apps → Agent Home` macOS workspace, `cloak home` CLI (`status`, `packs`, `proposals`, `draft`, `approve`, `deny`, `jobs`, `receipts` with explicit `--proposal-hash` + `--epoch` guards), Windows/Linux `agent_home_action` Tauri IPC parity, and `agent_home` `DOMAIN_REGISTRY` registration (`3` `cloak_pack_*` MCP tools, bringing live production MCP tools to `85` plus `2` local Regents helpers across `13` domains).
- **Windows AppContainer Sandbox (`cloak-win-sandbox`).** Added shared Windows AppContainer confinement (`core/crates/cloak-win-sandbox`, zero external crates beyond `windows-sys`) with per-worker AppContainer SIDs, WFP network scoping (`ZeroNetwork`, `P2pOutboundOnly`, `P2pClientAndServer`), handle-pinned non-reparse Modify-only NTFS ACLs with Drop revocation, pre-resume kernel token verification, kill-on-close Job Objects, and real-kernel breakout + WFP UDP drop verification across Privacy Pools v2, Orbio Incognito, Offline Media, and `cloak-share-worker`.
- **Cloak Consolidation Roadmap (`cloak capabilities`, `ApprovalBindingV3`, WP1–WP5).** Shipped machine-generated `reference/capability-manifest.v1.json`, `reference/contracts-manifest.v1.json`, `reference/mcp-authz-matrix.v1.json` (`13` domains), `cloak capabilities --json`, and `enforced` live memory sampling (`bench_memory.py --live-pid`) + Strict Offline Sparkle pause; also landed `implemented` (pending full runtime/caller cutover) contracts for RFC 8785 JCS authoritative policy hashing, cross-platform `ApprovalBindingV3` (Rust/Swift/Go/iOS/Android), `MemoryGovernor` 5-tier priority + auxiliary/resize bypass fixes, bounded `ObservationReceiptV2` / `CloudReceiptBundle` `ObservationBounds`, property-matched `route_eligibility.rs` failover, TUF pin-update metadata validation (`pin_updates.rs`), `privacy_watcher.rs`, and 7-decision eval harnesses (`scripts/evals/`), synchronized to **47 Everystate TLA+ models / 219 configs**.
- **Dev-gated private-funds previews *(compile-time `-D CLOAK_DEV` / `--features dev-private-funds`, strictly excluded from production builds)***: Added **Aztec Stage 1C** (send/inspect, encrypted backup/restore, lock/reconcile fixes, `CloakNoRedirectDelegate` 3xx refusal, DM-1 sandbox tests) and **Tacit & STARFISH Phase 2B** (Tor-only live STARFISH V2 & 4-chain ERC-8810 RPC, sandboxed Tacit Swarm runner, vanity salt miner, PQ audit, archive I/O, and `AnonCloud` clearnet/Tor policy gates).

## v0.11.0-beta.1 (Windows and Linux) — 2026-12-13

Published as prereleases: [windows-0.11.0-beta.1](https://github.com/regents-ai/cloak/releases/tag/windows-0.11.0-beta.1) (NSIS Setup + MSI with signed in-app update feed `windows/beta-update.json`) and [linux-0.11.0-beta.1](https://github.com/regents-ai/cloak/releases/tag/linux-0.11.0-beta.1) (x64 & arm64 DEB/RPM + x64 AppImage).

### Work

- **Taskmarket Earn (Windows and Linux).** Earn starts on All, including bounties. Browse Highlighted Tasks or paste a task page link into search. You can omit `https://` but need the site name and full task ID. If you switch networks, paste the link again to reopen the brief. Only eligible, open Claim tasks offer **Prepare Claim**.
- **Arkhai SCM (Windows and Linux).** Compare up to three quotes you supply for one fixed-term GPU rental, including fees and expiry. Keep a local review, estimate gross seller revenue or prepare an unsent Local Chat brief. No live offers, reservations, listings or payments.

### Models

- **Model checks (Windows and Linux).** Keep using the saved catalog after a failed refresh. Check Updates groups publisher changes by model and identifies incomplete comparisons.
- **OpenFace (Windows and Linux).** Review the source, full revision and files before downloading. If the listing changes, browse again.
- **OpenFace listings (Windows and Linux).** The signed label requires a recognized OpenFace signer on the official service. Cloak updates the verified filter, recognizes signed listings that include Python files and adjusts the padding it adds when packing files for sharing. Custom mirrors use HTTPS only.
- **Model transfers (Windows and Linux).** Checking model sharing progress no longer pauses a download. One Cloak process manages transfers per data folder. Others can read status. Windows and Linux keep active transfers above history, explain unavailable sharing and show how many transfers stopped.
- **Peer-to-peer transfers (Linux).** HTTPS remains the default. Linux requires the sharing helper and Landlock ABI 4 or later, available from Linux 6.7. Windows peer-to-peer transfers remain off. On Linux the helper communicates over standard input and output and opens shared files read-only.
- **Sharing limits (Linux).** Sharing requires permission recorded at install time. Reinstall older models missing that record before sharing. Cloak checks periodically and requests a stop when it detects 24 hours or 10 GiB uploaded, whichever comes first. Cloak asks affected transfers to stop when you go offline or tighten connection settings. Final file checks can take longer than the stop timeout. If Stop cannot confirm exit within three seconds, check transfer history and restart Cloak before sharing the same model again.
- **Model Check (Windows and Linux command line).** `cloak models check <file.gguf>` reports Verified for a matching file fingerprint. For other files it reports Flagged or Unsigned and explains any checks it skipped. This advisory scan does not block loading.
- **Phala (Windows and Linux).** Use your own Phala key in Private Cloud. Cloak checks the gateway proof before sending and the signed receipt before showing a reply. It follows the paid-provider Tor setting. If the receipt check fails, the reply stays hidden and the provider may already have charged for the request. Paid exchanges remain unverified.

### Desktop fixes

- **Linked Chat.** The model picker warns when a server can forward a request. A linked chat shows that folder search is off. Dismissing Review returns the keyboard to the draft.
- **Draft recovery.** Two drafts created in the same second have distinct labels. Starting a new chat after restoring empty history no longer shows “Draft undefined”.
- **Keyboard navigation.** Press Tab to reach **Skip to main content** in right-to-left windows without scrolling sideways.
- **Reading order.** Mixed-language answers and offline translations keep punctuation with each paragraph. Code and equations read left to right in right-to-left answers.
- **OpenFace.** A delayed download error identifies the earlier attempt and leaves refreshed results visible. Search errors and download errors appear separately.
- **Taskmarket review (Windows and Linux).** Changing tasks, submissions or project folders clears the previous preview. Delayed replies cannot restore it. Review the new preview before applying it.
- **Taskmarket search (Windows and Linux).** Refresh updates results for your last search without losing edits. Changing the search or network clears the old task brief.
- **Taskmarket handoff (Windows and Linux).** **Inspect Brief** opens the full task from either list. Review the instructions and checks in an editable Chat draft before sending. Taskmarket chats and their linked drafts leave out project context, memory and Local notes. If the task or network differs from the card, refresh and try again.
- **Local Chat photos (Windows and Linux).** Changing the model or server address leaves earlier images out of the next request. Chat shows the selected server and warns that it may forward requests. Earlier text can still follow the conversation.
- **Ask Again (Windows and Linux).** After a local server fails, you can retry a text-only question on an installed built-in model. Chat names the model before you retry. Unsent drafts stay with their conversations as you move around the app. Leaving Chat no longer turns Local notes back on.
- **Feedback (Windows and Linux).** Editing a report during Send keeps your newer draft. Cloak keeps the full draft when only the first 8,000 characters fit. The attachment limit includes the screen image.
- **Updates (Windows and Linux).** Windows reflects the saved automatic check preference and explains installation failures. Linux updates remain manual. Settings and both tray menus point to instructions for your package.
- **Connected Apps (Windows and Linux).** Windows separates WSL2 tools and explains manual setup. The filter resets when the last WSL2 entry disappears. Connection checks clear when Cloak Incognito stops or pauses. The remote bridge explains why it needs at least one capability.
- **Secrets & SSH Broker (Windows and Linux).** An old tunnel can no longer overwrite the next attempt’s status. Cloak distinguishes SSH startup from a verified connection. Windows and Linux save edits in order, preserve entries on failed host scans and confirm copying only after the clipboard accepts the prompt.
- **Cloak Incognito (Windows and Linux).** The app, command help, status output and connected-app errors use the gateway’s new name. The Hermes provider accepts `cloak`, `regents-cloak` and `cloak-incognito`.
- **40-integration hardening (Windows and Linux).** Adds read-only Antscan Network offer browsing under Local Work, exposes Tor ENS `.eth` recipient resolution in Privacy Pools v2, separates Windows vs WSL tool launches in Taskmarket, routes Zcash backup links directly to the Zcash rail, fixes Private Funds settlement/sweep/rounding/mainnet-preview/quote-expiry guards, and adds NEAR/Phala/Orbio/OpenRouter/Chutes/Trace Commons/Secrets Broker preflight and recovery improvements.

### Known issues in this candidate

- **Local Chat.** Cloak can misidentify photo support from the model name. Confirm support in the server before attaching photos. Start a new chat to leave earlier text and photos behind.
- **Offline translation.** A long translation can end early without a warning. Check the ending and translate shorter passages if needed.

## v0.10.10 (Mac Stable and Beta) — 2026-12-12

[Mac 0.10.10 (919)](https://github.com/regents-ai/cloak/releases/tag/0.10.10-919) first shipped on Beta. The Stable update uses the same signed and notarized build. On 0.10.8 (774), choose **Check for Updates…** in the Cloak menu in **All modes**. Already on 919? Keep **Beta** selected for [future previews](docs/release.md#updating-cloak-on-macos) or choose **Stable** for public releases. The Homebrew tap stays at 774. Windows and Linux downloads are unchanged.

### Fixes

- **Pinned models (macOS).** Pinning a second model now keeps the first model’s settings even when their IDs start with the same text. Updating can’t recover a lost profile. Pin the same variant from the original source again for default settings, or import a recipe saved before the loss.
- **Pinned model settings (macOS).** Reimporting a fully verified GGUF keeps your settings when the location and all detected files, including the vision projector, match. A check that finishes late no longer brings back a removed pin or overwrites newer settings.
- **Local Model Studio (macOS).** Pins with the same name show their full IDs. Cloak warns when reusing a pin can replace settings. Copy Recipe reports a failed copy so you can retry before changing the pin.
- **Recommended models (macOS).** Declining an install keeps your previous selection. Recommended and Installed Models explain when Chat needs the MLX engine or an adapter.
- **Hugging Face (macOS).** Local Model Studio keeps the repository ID and link when saving a GGUF model or MLX snapshot. This fixes a missing `repo_id` error that could prevent pinning after a download.
- **Taskmarket (Mac CLI and MCP).** The `inspect` and `workspace` commands, the `cloak_tm_get_task` tool, pasted links and highlighted tasks now reject results with a missing or different task ID.

## v0.10.9 (Beta) — 2026-12-12

[Mac 0.10.9 Beta (878)](https://github.com/regents-ai/cloak/releases/tag/0.10.9-878) introduced the separate Beta feed. At launch, Stable was 0.10.8 (774) and joining Beta from that version required a one-time manual install. See [current Mac update instructions](docs/release.md#updating-cloak-on-macos).

**Known issues in build 878.** Pinning or importing can replace saved settings. Save a recipe for each pin first. Model checks can credit a different model, and a Hugging Face download can finish without a pin. See [Local models on Mac beta 878](README.md#local-models-on-mac-beta-878) for recovery steps.

### Work

- **Taskmarket Earn (macOS).** Earn starts on All, including bounties. Look above Live Tasks for Highlighted Tasks. Paste `taskmarket.dev/tasks/<full-id>` with or without `https://` into Search and press Return. If no task is found, the link stays in Search so you can correct it. Switch to the task’s network before working. Prepare Claim is available for eligible open Claim tasks. Switching networks keeps your last submitted text search. Late replies no longer replace newer results.
- **Arkhai SCM (macOS).** Compare up to three quotes you supply for one fixed-term GPU rental, including fees and expiry. Keep a local review, estimate gross seller revenue or prepare an unsent Local Chat brief. No live offers, reservations, listings or payments.
- **POIDH (macOS).** Pin a proof bounty and compare requirements across Ethereum, Base and Arbitrum. If Chat needs to open first, return to the same review and choose whether to draft a checklist. Cloak uses indexed listings and issuer comments. It neither confirms them on chain nor submits proof.
- **IMD (macOS).** Inspect public workers, jobs and goals. Refresh to compare progress or retry a failed read while keeping the last dated snapshot. Draft an unsent status review in Local Chat. Cloak reads public data without linking a wallet or running jobs.
- **Antseed Network (macOS).** Browse offers before installing the Antseed tool. Compare up to three offers for one workload at advertised rates before fees. Pins stay in the same Work window as you switch providers. On a chat offer, choose Review in Use to check the route without sending a prompt. Returning to Use rechecks the selection and flags missing routes.
- **Antseed controls (macOS).** With All modes and the Antseed tool installed, try a model in Use, offer one in Serve or review positions in ANTS. Cancel stops waiting for a reply. A sent request may still incur charges. Retry Stop if stopping fails. Withdrawal checks follow the selected position.
- **Antseed Colony (macOS).** Choose Test Model in Colony. Sharing requires a separately installed worker and a pool you choose. Follow activity in Work or stop sharing there. Get Report signs a separate request for pool estimates. Colony cannot link payouts or claim earnings.

### Models

- **Model checks (macOS).** If Refresh List fails, keep browsing the saved or bundled catalog. Check Updates groups Publisher changes by model. Check incomplete means no files were compared or some publisher hashes were missing.
- **Local Models (macOS).** Open Local → Models from the menu bar to pause, resume or retry. Cancel Download discards partial files and keeps completed files. The picker distinguishes Installed, Loading and Ready. Changing the model or adapter returns a queued question to your draft.
- **Model repairs (macOS).** Verify checks installed files against this release. Repair keeps the existing files until the replacement passes verification. If a repair fails, choose Retry or Cancel Replacement.
- **OpenFace (macOS).** Review the source, full revision and files before downloading. If the listing changes, browse again. On Mac, reuse matching files from a verified archive. Use for Chat checks the installed copy before selecting it.
- **OpenFace listings (macOS).** Cloak requests verified listings automatically. P2P downloads require Approved OpenFace signatures. If you see Valid signature · Unapproved signer, use HTTPS. Custom mirrors use HTTPS only.
- **Model transfers (macOS).** Checking sharing progress no longer pauses a download. One Cloak process manages transfers per data folder. Other processes can read saved status.
- **Peer-to-peer transfers (macOS).** HTTPS remains the default. The sharing helper communicates over standard input and output and opens shared files read-only.
- **Sharing limits (macOS).** Sharing requires permission recorded at install time. Reinstall older models missing that record before sharing. Check the full bundle ID before confirming Seed (1 MiB/s). Transfers shows how much was uploaded from the read-only copy. Cloak checks periodically and requests a stop when it detects 24 hours or 10 GiB uploaded, whichever comes first. Stricter connection settings can also trigger a stop. Final checks may continue. If Stop cannot confirm exit within three seconds, check Transfers and restart Cloak before retrying.
- **Phala (macOS).** In All modes, open Cloud → Phala to use your own Phala API key. Check verifies the gateway and its public code. It cannot verify the model. Cloak follows the paid-provider Tor setting and checks the signed receipt before showing a reply. If that check fails, the reply stays hidden and the provider may still charge you. Paid exchanges remain unverified.
- **Cloud overview (macOS).** In All modes, the unfiltered Cloud → Overview gallery starts with Anon Inference, NEAR AI, Venice and Orbio.

### Desktop fixes

- **Local AI Tools (macOS).** Routines now reject out-of-range schedule fields and zero steps. Preview shows the plan without running it. Reloading the list or finishing a save keeps your latest edits. You can start another training run once the first has stopped.
- **Runtime packs (macOS).** A late check no longer restores a removed pack. Cancel during download or verification keeps the previous installation. After a failed download, Settings → Status & Proofs → Runtimes shows Retry with the pack size. Cloak tries to restore previous files if replacement fails. Keep any backup named in the error.
- **Antseed (macOS).** The Network refresh warning and Public address example fit in narrow windows. After a failed refresh, choose Refresh offers before Review in Use. Return to Serve to check an update in progress. Changing the Colony model clears its previous revision.
- **Local Access (macOS).** Open Library… now goes to folder search. The index catches up after you change folders, and loading or restoring Memory preserves unsaved edits.
- **Memory (macOS).** Local Access and Memory & Projects now explain that Time Machine can back up Memory files. Backup behavior is unchanged.
- **Taskmarket review (macOS).** Changing tasks, submissions or project folders clears the previous preview. Delayed replies cannot restore it. Review the new preview before applying it.
- **Download verification (macOS).** Checking the disk image against `SHA256SUMS.txt` no longer produces a formatting warning in `shasum`.
- **Feedback (macOS).** Draft attachments can total 25 MB. Send allows four images including the screen image, up to 4 MB each and 10 MB total. It sends up to 8,000 characters. Cloak keeps longer drafts and edits made while sending.
- **Settings (macOS).** Back, Forward and direct links clear Search Settings. In Remote Hosts, SSH offers Copy SSH Command. HTTP and HTTPS hosts offer Test. Each host has its own progress and clears outdated model results. The Incognito menu explains connection problems. Firewall Test clears stale results when inputs change.
- **Updates (macOS).** Build 878 separated the Stable and Beta feeds and added the build number in Settings. If Install on Quit appears, keep Cloak open until the channel check finishes. Reopen Runtime Pack Updates to check a pack download.
- **Secrets & SSH Broker (macOS).** An old tunnel can no longer overwrite the next attempt’s status. After Start Tunnel, Cloak reports when SSH starts. The connection remains unverified.
- **Private Inbox (macOS).** If Memory saved but the Inbox did not update, choose Retry Inbox Update. Cloak updates the Inbox without adding the note again. A separate warning tells you if a snapshot failed.
- **Job records (macOS).** Mac can save a signed Sealed VM job record with fingerprints of its input and output. If recording fails, the job result stands. To check a saved record offline, run `cloak record verify <file>` with the path to the JSON file.
- **Launch (macOS).** Cloak can start in more home folders with long names. Startup now uses the same path limit as the command line. Very long paths can still exceed the macOS limit.

## v0.10.8 (Beta) — 2026-12-11

- **Inkling 2 Mini (Fast) loads again (macOS).** Since 9 December every Local chat with this model ended in "The model couldn't load." on every Mac: Cloak handed it to the loader for picture models, which cannot open it. It opens as a text model again, and pictures attached to it are refused, as its listing says.
- **A model Cloak cannot open (macOS).** When a model's files are all in place and this version of Cloak still cannot open them, the chat says "Cloak can't open this model. This version of Cloak may not support it. Choose another model, or update Cloak." It said "The model couldn't load. Ask again.", and asking again could not help. No Start is offered for it (`model_unreadable`, [docs/state-machines.md](docs/state-machines.md)).
- **Menu bar panel (macOS).** The panel is titled Cloak. A Model row names the local model in memory and says Ready, Loading or Off, and a Cloak Incognito row shows its address and On, Paused or Off.
- **Cloak Incognito (macOS).** The local gateway for connected apps, called Cloak Door until now, is named Cloak Incognito wherever a person reads it: the app, the menu bar, the errors sent to connected apps, and the docs. The provider Cloak adds to Hermes answers to `cloak`, `regents-cloak` and `cloak-incognito`; `cloakdoor` is gone. Names inside the code are unchanged.
- **Rewritten light (macOS).** An agent task that ended before Cloak rewrote it no longer shows a green "Rewritten" light.
- **Clipboard warning (macOS).** Clear and Scrub act only on the copy the warning was about; if something new was copied since, they just close the warning.
- **Private Funds review (macOS).** The network fee, the tip and the "Visible on" lines name the wallet's own chain and coin, such as POL on Polygon, instead of always ETH and Ethereum. Only the words changed.
- **Privacy Pools signing message.** When signing on Base or Ethereum is not allowed yet, the message now says what is missing: a sync that checks the pool's verifier contracts and its list of approved deposits.

## v0.10.7 (Beta) — 2026-12-11

**Taskmarket in Windows and Linux 0.10.7-beta.1.** [Open the brief before starting work](README.md#windows-and-linux-0107-beta1). Starting from a list card can truncate the description and omit checks.

**Known issues in Windows and Linux 0.10.7-beta.1.** Check the pasted settings for each pin before making changes. Imports can replace settings, and Compare sends both requests to the same model. See [backup and recovery steps](README.md#windows-and-linux-0107-beta1).

- **Unified OpenFace & ModelTorrent Model Sharing (`cloak-model-share`, `cloak-share-worker`, `ModelDistributionLifecycle.tla`).** Added opt-in confined P2P model distribution alongside verified HTTPS across both **OpenFace** (Hybrid BitTorrent v1+v2 BEP-52 + BEP-47 `.pad` + Ed25519 witness-verified forkable catalogs) and **ModelTorrent** (`modeltorrent.json` / BitTorrent v1) backed by pinned `librqbit = "=9.1.0"` (`disable-upload`), a dedicated macOS Seatbelt-confined `cloak-share-worker` helper (`Contents/Helpers/cloak-share-worker`), dual-view zero-duplicate storage transactions, TUF trust verification & atomic catalog floors, ComputeArbiter QoS seeding controls, `NetworkTrafficMonitor` P2P telemetry verdicts, CLI/FFI/Tauri/SwiftUI Local Models inspection & sharing surfaces, state-machine hardening (`SM-01`–`SM-14`), and `ModelDistributionLifecycle.tla` (+ 5 planted-bug configs, bringing formal verification to **44 Everystate TLA+ models / 205 configs**).
- **Universal Outside-Click Modal Dismissal With `isEditing` & Busy Guards (macOS, Windows, Linux).** Clicking outside any idle modal sheet or dialog now dismisses it cleanly while automatically blocking accidental dismissal whenever text fields are dirty, IME composition is active, or an operation/signing flow is in flight (`CloakModalDismissGuardState`, `ModalOutsideClickMonitor`, `.modalEditingGuard(...)`, `.dismissOnSheetRequest()`, and Windows/Linux `modalDismissGuard.ts`).
- **Full 67-Screen macOS Modal `/break-ui` Hardening (`S1`–`S5`, 53 Broken, 39 Ugly).** Upgraded shared sheet primitives (`ActionSheetChrome` responsive `minWidth`/`minHeight` & `onDismissRequest`, `FundActionSheet` busy-cancel lock, `StatusPill` monospaced digits, `CopyableAddressRow`/`ProofBadgeRow` tooltips, zero-safe `CloakByteFormat` replacing `"Zero KB"`, and disambiguated colliding folder names), fixed live `ProjectProfile` notes space/newline stripping, lossless sub-cent `ArcUSDC` parsing & European comma-decimal handling, accurate `ShieldedActivityExportSheet` plain-text previews & lazy off-MainActor copy, inline `store.errorText` banners and `"Auction (TBD)"` rewards across Taskmarket sheets, all 6 macOS grouped-`Form` external label leaks, 15 `.dismissOnSheetRequest()` and 18 `.modalEditingGuard(...)` gaps, seed-sheet clipboard `.onDisappear` wipes, responsive `ScrollView`/`ViewThatFits` layouts, VoiceOver labels, and off-MainActor PDF/search/trace/diff processing.
- **Always-Open Chat Thread Drawer, Upgraded Cloud Provider Picker & Runtime-Pack Anchor UX.** Opened Chat with the thread drawer visible by default (with double-click Chat rail toggle), upgraded the Cloud provider picker across macOS, Windows, and Linux with live readiness dots, balances/credits, and 1-click Sign in / Fund / Top up / Configure actions, and anchored runtime-pack download progress and SHA-256 verification status in place without layout jumps.
- **SIWA Grant Slot Locking & Taskmarket Agent Documentation.** Locked native SIWA grant slot reservation before network dispatch with transport-error auditing and pause-time receipt purging, and documented the "Any Agent Can Use Cloak for Taskmarket" positioning and contract across `INTEGRATIONS.md`, `AGENTS.md`, and `README.md`.
- **Windows & Linux Parity With macOS 0.10.5–0.10.7 (Tauri shell).** Brought the macOS quick wins to Windows and Linux: a one-click Cloud provider **Test** probe (live key, latency, and model count), **Enable ZDR** and **Switch to Cloud allowed** actions in the Cloud filter bar, a **Chat** button on each installed Local model, **Get Testnet ZEC** for empty Zcash Testnet wallets, a Taskmarket **Net** profit pill with a header **Deposit into Private Funds** shortcut, and a **Wallet Backups** card in Settings. The Network Watcher now recognizes authorized model-sharing traffic (`P2P DL`, `Sharing`, and HTTPS model-sharing downloads as `Download`) instead of flagging it, and Verified Local Bundles gained a show-in-folder button (`show_model_share_install`). The shared core builds on Linux and Windows again: P2P model sharing now stays hard-disabled on Linux (as on Windows) until launcher-applied Landlock confinement is qualified, with verified HTTPS sharing unaffected (`cloak-model-share/src/sandbox.rs`), and the Windows helper-signature check imports `FreeLibrary` from its real module (`sidecar_integrity.rs`). Windows release checks now pick the Cloud AI provider by keyboard and find the rail Settings button by place (`verify-installed-guest.py`, `verify-windows-workspace.cjs`, `verify-win11-history.cjs`).

## v0.10.6 (Beta) — 2026-12-11

- **Security Hardening Pass (`P0-3`, `P0-4`, `P1-6`, `P1-9` — Darkbloom, Sidecar Integrity, Custody IPC, OS Keyring & CI SHA Pins).** Removed the remote `curl | bash` installer from `DarkbloomLive.swift` in favor of strict manual Apple-signed installation while keeping `SecStaticCode` verification; restricted release sidecar resolution to install directories adjacent to `current_exe()` with strict SHA-256 `manifest.json` verification and Windows `WinVerifyTrust` Authenticode checks (`sidecar_integrity.rs`); zeroized EVM private keys and IPC buffers in `guest/sender` and enforced per-session 256-bit `CLOAK_SENDER_AUTH_TOKEN` over `AUTH` frames plus `0700`/`0600` Unix sockets and `getpeereid`/`SO_PEERCRED` peer UID checks across `guest/sender`, `DirectSender`, `CloakHost`, and `cloak-door`; added macOS `LAContext` `OwnerAuth.authenticateForSigning` before wallet signing and `memset_s` zeroization of exported recovery key material; migrated Unix `SecretStore` master keys into macOS Keychain (auto-migrating and securely removing legacy `.cloak-secret-key`) and Linux Freedesktop Secret Service (`oo7` / `secret-tool`); and pinned all third-party GitHub Actions in `.github/workflows/*.yml` to immutable 40-char commit SHAs.
- **Cloak Native SIWA Identity, Pairing & Grant-Controlled Typed Signing (`cloak-core`, `cloak-cli`).** Added native Sign-In With Agents (`SIWA`) identity creation, pairing, and grant-controlled EIP-712 / typed signing in `core/crates/cloak-core/src/siwa_identity.rs` and `core/crates/cloak-cli` with end-to-end CLI tests (`cli_e2e.rs`) and updated `INTEGRATIONS.md`.
- **5 Desktop UX Quick Wins Across Local, Cloud, Private Funds, Work & Settings + Strict Zcash Pack Guard (macOS).**
  - **Strict Zcash Runtime-Pack Guard:** Hardened `ZcashWallet.hasLocalHelperBinary` to require verified `runtimePacks.state(for: .zcash).isReady` (catching `.stalePin` binaries on disk) and enforced blocking guards in `generateNewSeedForBackup()`, `saveVerifiedNewWallet()`, and `restoreWallet()` alongside `.stalePin` regression tests.
  - **Local:** Auto-installs/updates the `vmlx` runtime pack when downloading `.vmlx` models (`ModelRow` and **Recommended for This Mac**), shows an inline `vmlxRuntimeBanner` with progress and clickable GitHub `DownloadSourceLink`, and adds a 1-click **Chat** button on installed local model rows.
  - **Cloud:** Adds a 1-click live **Test** probe on `CompatKeyRow` (`GET /models` via `AppDelegate.compatDoorHTTP` reporting latency + model count or exact blocking error) plus 1-click **Enable ZDR** and **Switch to All modes** unlock buttons in `WalletsPane`'s privacy filter bar.
  - **Private Funds:** Embeds inline `anon_funds_ppv2` install/update progress + clickable GitHub `DownloadSourceLink` directly inside `PrivacyPoolsOpSheet` (auto-activating on completion), and adds a 1-click **Get Testnet ZEC** faucet button with explicit privacy confirmation alert on empty Zcash Testnet wallets.
  - **Work & Settings:** Adds a live **Net P&L** pill + 1-click **Deposit into Private Funds** CTA in `TaskmarketView.readinessHeaderBar`, a 1-click **Stop Darkbloom** kill-switch in `LocalWorkTabBar`, a single-click **Update All** stale-pin runtime-pack banner in `GeneralPane` and `Details`, and a zero-Keychain-prompt 3-boundary **Wallet Backup Boundaries** status card in `GeneralPane`.
- **Cross-OS Polish & Privacy Taxonomy Fix.** Formatted menu-bar/tray update banners cleanly as `Update Available vX.Y.Z` without parentheses or trailing ellipsis across macOS, Windows, and Linux (`Menu.swift`, `MenuPanel.swift`, `TrayPanelWindow.tsx`), and fixed Windows/Linux `providers.privacy_taxonomy` evaluation to read `token_tor`/`near_tor` from `firewall_snapshot` and `tor_manager.socks_addr` (`windows/src-tauri/src/lib.rs`).

## v0.10.5 (Beta) — 2026-12-10

- **6-Tag Mode-First Cloud Privacy Taxonomy, Existential Filters & macOS Compat Hooks.** Replaces coarse single-tier cloud labels with a 6-tag mode-first privacy taxonomy (`Unlinkable`, `Anon Net`, `E2EE`, `Attested`, `ZDR`, `Standard`) backed by shared Rust `providers.privacy_taxonomy` evaluation (`core/crates/cloak-core/src/provider_registry.rs`, `reference/provider-catalog.v1.json`) and existential mode filtering across macOS, Windows, and Linux so selecting a privacy tag only shows providers with a currently runnable mode that enforces that exact property (never false capability unions or upstream-only leakage). Adds strict compat hooks for OpenRouter, Engy, Prime, and Chutes (`compat_hooks_tests.rs`).
- **Zcash Private Funds Overhaul, 25 `/break-ui` Fixes, Inline Pack Download Modal, Notarized `anon_funds_zcash` Pack & Full Download Source URLs.** Ships comprehensive Zcash wallet documentation (`docs/zcash-wallet.md`, cross-linked across `README.md`, `docs/wallet-security.md`, `docs/shielded-wallet-privacy-model.md`, `docs/tech-stack.md`, `formal/README.md`, and Beta Terms), resolves all 25 `/break-ui` Zcash layout, copy, and state-machine issues across macOS and Windows/Linux, upgrades the pure-TS QR encoder to ISO/IEC 18004 Versions 1–16 (up to 450 UTF-8 bytes for long Zcash Unified Addresses), replaces the dead-end missing-pack error in the Zcash Create/Restore/Unlock modals with an inline download flow with live progress and auto-handoff, packages and Apple-notarizes the on-demand `anon_funds_zcash` runtime pack in macOS `0.10.5`, fixes the duplicate Tor traffic sigil on the Private Funds tab, and displays full untruncated clickable GitHub/source URLs (`DownloadSourceLink`) on every download surface across macOS, Windows, and Linux.
- **"Deposit into Private Funds" 2-Step Clarity & Darkbloom Direct Privacy Pools v2 Ephemeral Shielding.** Renamed all user-facing `"Send to Private Wallet"` controls across macOS, Windows, and Linux to **"Deposit into Private Funds"** with an explicit **Step 1 of 2 (Public transfer) → Step 2 of 2 (Shield into pool — required for privacy)** progress indicator so users never stop halfway thinking Step 1 already shielded their funds. Closed the Darkbloom Base ephemeral-address stranding gap by adding `PrivacyPoolsLiveSession::deposit_from_funding_signer`, cross-chain `ephemeral_vaults` / `sweep_ephemeral` polling with Base L2 gas thresholds, `chainId` / `destinationProtocol` protocol fields, and 1-click **"Step 2: Shield into PPv2 / 0zk"** recovery right inside `PrivateWalletDepositBridge` and `SendToPrivateModal`.
- **Settings Tor Migration, Round Menu-Bar Onion Toggle & Cloak Engine Main-Window Handoff.** Moved Tor configuration into **Settings → General**, added a round onion quick-toggle button in the menu bar popover, fixed macOS 26 Liquid Glass padding on Settings back/forward buttons, and enabled opening the main Cloak window directly from Cloak Engine.
- **Taskmarket Wave 2 (Requester & Privacy Moats) & Wave 3 (Sovereign Compute & Compounding Flywheel).** Adds the Wave 2 **Clean-Room Compiler** with drift-guarded re-integration and **Private Holdout Verifier**, plus the Wave 3 **LoRA Flywheel**, **4-Tier Compute Arbiter**, **`cloak-auto-economy`** local-first auto-escalation router, **Anti-Basin Dead-End Bus**, and **Cloud Scout** across `cloak-core`, `cloak-door`, `cloak-ffi`, macOS `LocalWorkWorkspaceView`, and Windows/Linux `LocalWorkView` (plus Clippy `manual_checked_ops` CI fix in `taskmarket_moats.rs`).
- **Experimental Dev-Gated `eip8182-draft` Profile (`cloak-lean-interop`).** Strictly dev-gated (`0` symbols in production `Cloak.app`, enforced by `verify_prod_exclusion.py`): adds the pinned `eip8182-draft` profile (`ethereum/EIPs @ da5347cd`) with byte-exact EIP-8250 keyed nullifier nonce codecs matching all 6 official transaction-hash vectors, byte-exact EIP-8272 recent-root frame codecs matching the official reference vector, and an EIP-8182 §5.2 6-frame private spend builder/validator.

## v0.10.4 (Beta) — 2026-12-10

- **Rex-Inspired Settings Overhaul, 4-Column Cloud Providers Gallery & 2-Part Chat Picker.** Ships all 20 Rex-inspired Settings & UI upgrades (Search Settings, back/forward history, visual color-scheme & Classic/Glass pickers, Light/Dark theme galleries + Ghostty/iTerm2 import, Shortcuts editor, Notifications, Updates in General with live spinner, Dock/Menu-Bar icon visibility, Remote Devices, and Feedback modal), a responsive 4-column Cloud Providers gallery with multi-type notch filter badges (`Private Cloud`, `ZK`, `Direct`, `Gateway`), unified `Private Funds Wallet` naming, 2-part Chat provider/model submenu with hover Download + free-space readout, diverse Coding/Reasoning/Quick-Replies suggestions, offline Surplus wallet create/import, click-to-focus API key fields, narrow/pop-out Chat header fixes, and all 23 `/break-ui` responsiveness & accessibility fixes.
- **Native Secrets & SSH Broker (`nearai/op-broker` MIT), `Qwen4-35B-A3B` Everyday Model & Best Local Models Onboarding.** Adds a cross-OS native Secrets & SSH Broker across macOS (`SecretsBroker` + Touch ID/Login Password), Windows (`Named Pipe` + Windows Hello), and Linux (`SO_PEERCRED` Unix sockets + Polkit/PAM) for 1Password secrets (`op-remote`) and OpenSSH 8.9+ hostbound timed SSH approvals with deny-by-default `policy.json` and rotating secret-free audit logs; adds the `Qwen4-35B-A3B` Everyday local model, hardware-matched **Best Local Models** onboarding, inline **Start/Stop Tor** controls, update/refresh spinners & `NEW` badges, and Windows/Linux Welcome Tour & paused parallel download parity.
- **Unified Connected Apps Containers, Rex Menu Bar/Tray & `Private Data Mask` Rename.** Groups Connected Apps into expandable unified app containers with automatic non-polluting health checks, a live-only grant badge, and a Rex-style menu bar / system tray panel across macOS, Windows, and Linux; renames **Secret Tripwire** to **Private Data Mask** across all surfaces; and fixes Orbio sealed PKCE and Direct vs. Tor OAuth transport handling.
- **Taskmarket Base Mainnet Default, First-Time Tour, Offline Combined ToS, Harness-Agnostic MCP Bridge & Margin Guard + Disclosure Firewall.** Switches Taskmarket to **Base Mainnet (`8453`)** default (with an explicit Base Sepolia testing toggle in Settings), adds the single-modal **First-Time Setup Tour** (wallet setup → enable → offline-cached SHA-256-verified combined 4-policy Legal ToS), adds the harness-agnostic local/cloud agent MCP bridge (`13` `cloak_tm_*` tools) with default harness launcher, submission quarantine, Wave 1 **Margin Guard** (live break-even & fee-adjusted P&L protection), **3-layer Two-Way Disclosure Firewall**, and gasless Tor Work → Private Funds deposit flow.
- **Private Funds Anti-Footgun Guardrails (`SM-1`–`SM-7`) & Full `0.10.4` Documentation Site.** Hardens Private Funds Wallet with 7 anti-footgun invariants (`EphemeralAllocationAndAck.tla` and `ShieldedGrantLedger.tla`, bringing the suite to **43 Everystate TLA+ models / 199 configs + 6 Z3 checks + 13 Lean 4 theorems**) and updates the complete 38-page `0.10.4` documentation site.

## v0.10.3 (Beta) — 2026-12-09

- **Real Cloud Provider Marks & zkAPI ETH Circle.** Replaced placeholder SF Symbols across macOS Chat pickers, empty states, toolbars, and Cloud activity rows with real company marks (`ProviderMarks`) and rendered Anon Inference (`zkAPI`) as an Ethereum diamond framed inside a circle (synced with Windows/Linux `ProviderLogos.tsx`).
- **macOS Rail & Settings Chrome Polish.** Replaced the unlabeled blue/green/purple dot above Settings in the left rail with a clickable labeled Security Profile pill (`● Local` / `● Anon` / `● All`), reverted the sidebar Chat button in Settings, moved `.buttonStyle(.cloakPush)` off `NavigationSplitView` onto the tab content panes so macOS 26 toolbar controls never inherit double rectangular bezels, and hid the mismatched Liquid Glass toolbar capsule around the Settings Tor/network traffic pill via `.sharedBackgroundVisibility(.hidden)`.
- **Windows & Linux `0.10.3 Beta` Parity & Sealed VM Panel Restoration.** Restored the Windows Sealed VM panel, bound Local form labels for accessibility, derived `Hash` on `HardwareTransport`, cleared Linux Tauri `dead_code` clippy lints, hardened Windows Server 2022 QA automation, and published `windows-0.10.3-beta.1` and `linux-0.10.3-beta.1`.

## v0.10.2 (Beta) — 2026-12-09

- **Cross-OS Desktop Release (macOS, Windows, and Linux) + Cloud-mode Update Badge & ML-DSA-65 Verification.** Ships unified `0.10.2 Beta` builds across macOS, Windows 11, and Linux (`x64`/`arm64`), adds a blue availability dot beside `Updates` in the macOS menu bar popover checked silently only in `All modes` (zero update network traffic under `Local only` or `Anon only`), adds the `?` local rewriter tooltip showing model name and disk size in Cloud AI overview, integrates `SparklePQVerifier` FIPS 204 ML-DSA-65 release verification, and clears Windows/Linux CI clippy and AppArmor userns test issues.
- **State-Machine Audit Waves 1–4, Taskmarket End-to-End MCP/UX & Companion API, and Unsloth Local AI Break-UI Fixes.** Merges 8 new TLA+ state-machine models (41 total, 190 configs), `StateMachineAuditRegressionTests` across spend guardrails, permissions, wallet sessions, model downloads, and Zcash/Privacy Pools reducers, end-to-end Taskmarket MCP tools (`cloak_tm_*`), Mobile Companion Taskmarket API & P-256 approval signing, and all 20 Unsloth Local AI Break-UI layout & UX fixes.
- **Unified Prime Agent Connector, Regents Account Schema Parity, and Privacy Pools v2 Live-Tor Relayer Rotation.** Ships unified `prime-agent` auto-wiring with active route metadata & qualification tests (`cloak-door` + Swift), aligns `regents_account` directory & inbox wire schemas with `regents.sh`, and adds automatic `IsolateSOCKSAuth` Tor-circuit rotation in `PrivacyPoolsBroker` when edge WAFs return HTML `403`/`429`/`503` on Tor exits (verified live over bundled Tor against Base Mainnet RPC, 0xbow ASP, and 0xbow Relayer v1.2.0).

## v0.10.1 (Beta) — 2026-12-09

- **Hermes Agent 1.0.0 1-click privacy (Phases 1–2) & Local AI Studio with Taskmarket bridges.** Shipped 1-click privacy wiring for Hermes Agent 1.0.0 across macOS, Windows, and Linux (`AgentsView+Hermes`, session affinity preserving `cache_control`, Phase 2 cached-token receipts, scrubbed local-to-cloud bundle export, and permissioned remote-to-desktop Context MCP bridge), Local AI Studio Milestones 0–3 (GGUF/MLX bounded Range inspection, pinning, loopback smoke/extended evals, offline readiness, staged workspaces, and Mobile/Web/Taskmarket bridges), 5 Unsloth-surpassing local AI features (`@skill`/`AGENTS.md` grounding, lossless compaction planner, security-gated tool-call healing, Lean Local Mode, privacy-scrubbed Data Recipes + Pareto GGUF ranking + MLX LoRA planner), and replaced the macOS `nettop` subprocess with an in-process `NetworkStatistics` watcher.
- **Audit Waves 1 & 2 high/medium hardening across Taskmarket, spend guardrails, wallets, workers, and companion sync.** Landed Wave 1 (`d8e949c8`), Wave 2 (`13aa984e`), and `spend-guard` crash-recovery reopen & clock-rollback fixes (`2d3dff49`) across `cloak-core`, `cloak-door`, `cloak-ffi`, `cloak-wallet`, `guest/sender`, `handoff`, `vmlx-worker`, `nano-worker`, macOS, Windows, and Linux (including Taskmarket `LocalWorkView` / wallet vault follow-ups, `WL10` PermissionCenter reload, `M20`/`M21`/`M23`/`M24`/`M25` macOS hardening, Linux `landlock_abi` build fix, and deferred Tauri startup-timer restoration).
- **Privacy Pools v2 inbound note discovery, Orbio & OpenGradient post-0.10.0 polish.** Shipped bulk inbound/seed-restore note discovery (`scanNotesForAccount`), smallest-sufficient note selection, macOS `ShieldedPrivacyPoolsView` polish, orthogonal `VerificationEvidence` + Lean 4.36 / 0xbow compatibility study, Orbio Unix Tor & Windows sandbox/spend-cap/failover fixes (`ae27c65f`), and OpenGradient Track 2 spend/x402, CLI-Auth loopback/CORS, macOS Tor/Keychain & Door parity fixes (`c25c4cd4`).

## v0.10.0 (Beta) — 2026-12-09

- **Privacy Pools v2 full cluster repair, inbound note discovery, macOS UX polish, & 0xbow compatibility study.** Fixed all 15 audited Privacy Pools v2 bugs (`M3`–`M5`, `M12`–`M16`, `M45`–`M46`, `M76`–`M78`, `A39`, `P4`) plus 7 live-protocol defects (`PoolVault.spentNullifiers` `uint256` ABI decode, `/withdrawal` relay endpoint, transfer & `PPRouter` processor validation, spender-pinned ERC-20 `approve`, `decryptNoteData`, and TOCTOU-guarded dropped-tx reconciliation), proven end-to-end on a live Base mainnet Anvil fork (`8453`). Added bulk inbound/seed-restore note discovery (`scanNotesForAccount`), explicit `note_commitment` & smallest-sufficient note selection, macOS `ShieldedPrivacyPoolsView` polish (Keystore registration status, copyable ASP root, active-first notes with per-note Withdraw/Transfer, multi-note Ragequit picker, EIP-55 + Tor `.eth` ENS resolution, in-place quote refresh, Reconcile all), orthogonal unforgeable `VerificationEvidence` in `cloak-lean-interop`, and the 0xbow `1x2` ETH compatibility study + Lean 4.36 models.
- **Full Orbio Suite (`orbio_incognito` + `orbio_gateway`, Tools & Infra, and notarized on-demand runtime pack).** Added OAuth 2.1 PKCE with single-authority serialized refresh, strict attestation check parsing for Phala `TranscriptLine` / NEAR `NearCheck` / ACI verifier objects, sandboxed zero-network Incognito worker packaged as an Apple-notarized on-demand runtime pack (`orbio_incognito`), 737-model Gateway, Tools & Infra controls, and break-ui layout polish across macOS, Windows, and Linux.
- **Pure-Rust dual-track OpenGradient (`opengradient_private` OHTTP + `opengradient_verified` Base `$OPG` x402).** Added RFC 9180 HPKE / chunked-OHTTP-08 confidential inference and direct TEERegistry-pinned Base `$OPG` Permit2 x402 inference (defaulting to `PRIVATE` settlement) with local RSA-PSS verification before plaintext release, isolated `WalletKind::OpenGradient`, hardened browser CLI-auth loopback callback (strict Origin allowlist + `supabase_url` & EVM registry address validation), and 7 Everystate TLA+ configs.
- **Taskmarket & cross-OS critical security hardening.** Landed all critical cross-OS fixes (`A1`/`A4` full PEM & multiline/numbered/comma seed scrubbing, `A2` strict JSONC agent config backups, `WL3` Permission Center gate on `cloak_tm_stage_and_check`, `M1` non-destructive fenced Hermes memory sync, `M2` live quote invalidation on custom recipient edits, `M8` non-crashing finite Taskmarket amount parsing, `M9` Carbon hotkey ID disambiguation, `M11`/`M12`/`M74` Touch ID lock preservation & session lifecycle guards, `WL13`/`WL14`/`WL17`/`WL1`/`W1`/`L1`), plus Taskmarket `M17` macOS Keychain secret-store custody migration, `A3` `.cloakvault` backup/restore inclusion for Taskmarket wallets, 402 asset-contract validation, shared spend-ledger alignment, and `verify_prod_exclusion.py` build gating.
- **Cloud AI gallery, Welcome 3-step tours, topbar Work menu, and motion polish.** Renamed Cloud AI with real provider marks, hover configure rows, external link confirmation modals, OS keyboard shortcuts, 3-step Welcome tours, topbar Work navigation, and break-ui fixes across macOS, Windows, and Linux.
- **Exact-target capability evidence, native local runtime probes, normalized routing outcomes, and non-transitive peer scope.** Added per-endpoint `TargetEvidence` (`Qualified`, `ProviderDeclared`, `NameInferred`, `Unknown`) and `ExecutionRequirements` across `cloak-door`, `cloak-ffi`, macOS `LocalServerDiscovery`, and Windows/Linux Tauri, with loopback-only zero-prompt native metadata reads (`Ollama /api/show`, `LM Studio /api/v0/models`, `llama-server /props`), media-blob-aware context budgeting, strict `422 unsupported_capability` blocking across fallback routes, a shared 7-variant `RoutingOutcomeKind` taxonomy wired through `failover.classify_outcome`, `Door`, `AppDelegate`, and `SurplusMode` (eliminating false 120s provider outages on auth failures or user cancellations and adding model-scoped busy cooldowns), and non-transitive `ApprovedDeviceScope` + RFC 2104 HMAC-SHA256 verification on `CloakMeshClient`.
- **Moved Singularity Layer (`sgl-network-node`) out of Local Work to its own branch/worktree (`feat/sgl-network-node-macos`).** Removed the SGL tab and integration hooks from desktop builds so Local Work focuses on Darkbloom Earn, Antseed (Soon), and Taskmarket; the full SGL Node implementation remains preserved on `feat/sgl-network-node-macos` if re-enabled later.

## v0.9.6 (Beta) — 2026-12-08

- **Singularity Layer (`sgl-network-node`) peer Earn provider on Apple Silicon.** Added **Local Work → SGL** alongside Darkbloom Earn and Taskmarket, verifying official `sgl-darwin-arm64` releases via a 4-layer gate (regular non-writable file, Apple Developer ID `cc.x402compute.node.sgl` / Team `YQ5K7S5VPQ`, GitHub `.sha256`, and live `grid.x402compute.cc/grid/allowed-binaries`), wrapping every `sgl` invocation in a POSIX-canonicalized macOS Seatbelt sandbox that isolates Cloak vaults/data/documents, forcing `SGL_HEARTBEAT_TELEMETRY=0`, using browser device-auth with an external Solana wallet (zero Solana keys in Cloak), and enforcing app-lifetime supervision with graceful `off-grid` shutdown across Security Profile drops, shared QoS auto-pause, sleep, Local Chat RAM yield, menu bar, widgets, and iOS Companion remote controls.
- **Taskmarket vault wallet, crash-recovery banner, requester studio, and window layout hardening.** Added dedicated vault-sealed Taskmarket wallet creation/import, x402 v2 EIP-3009 signing, interrupted-operation auto-recovery banner, requester Post Task / Review Submissions studio, adapter selector parity across macOS and Windows, and unbreakable minimum window size clamping preventing left-rail clipping.
- **Local recommended model hardware badges and UI polish.** Added explicit RAM + live Disk Free hardware badges to Local Recommended models, fixed undownloaded recommended checkmarks, removed the double capsule border around the Tor / live network watcher pill in macOS Liquid Glass toolbars and top bars, and refined Chat header/scroll, Settings overlay, Taskmarket controls, and Feedback layout.

## v0.9.5 (Beta) — 2026-12-08

- **Local Work workspace (`⌘⌥6` / `Ctrl+Alt+6`) with Darkbloom Earn, disabled Antseed preview, and native Taskmarket integration.** Moved Darkbloom Earn out of General Settings into the new **Local Work** sphere alongside a non-clickable **Antseed** placeholder and a full native **Taskmarket** client backed by a shared Rust controller, corrupt-ledger-blocking `SpendLedger` persistence, Direct HTTPS default with a 1-click **Disable Tor for Taskmarket (Faster)** banner, rich task cards & brief inspector, `PrivacyShield` pre-publication leak scan & prompt-injection fence, macOS Touch ID / Hold-to-Confirm financial approval gating, 1-click **Work in Isolated Cloak Chat**, read-and-propose CloakDoor MCP tools (`cloak_tm_*`), `cloak taskmarket` CLI commands, and local model/LoRA recommendations + Playbook P&L & JSONL export.
- **Always-on OS network telemetry wave sigil & Privacy Pools v2 refresh stall fix.** Added live OS-level network traffic monitoring (`NetworkTrafficMonitor` / `net_telemetry.rs`) with a continuous wave sigil that flags direct-egress leaks under Local-only and Anon-only modes, and resolved Privacy Pools v2 refresh stalls across macOS, Windows, and Linux.
- **Paused-update dialog UX & cross-device onboarding parity.** Updated paused Sparkle dialogs to `"Updates paused in Local-only Mode"` and `"Updates paused in Anon-only mode"` with a direct `"Settings"` button opening Settings → Preferences, and added optional Phone + Desktop + Web pairing guides and Windows/Linux parity updates.

## v0.9.4 (Beta) — 2026-12-08

- **Unified single-window workspace across macOS, Windows, and Linux (`CloakMainWindow` + 72pt compact rail).** Consolidated navigation into one primary window (`860×540` min, anti-squish clamping) with a fixed 72pt left rail (`Chat`, `Local`, `Cloud & Credits`, `Connected Apps`, `Private Funds`, plus bottom `Settings`), collapsible Chat drawer (`⌘⌥S` / `Ctrl+Alt+S`), single-conversation macOS Chat pop-out (`⌘⇧P`), cross-sphere Return breadcrumb, top-segmented `Local` workspace (`Models` first, `Files`, `Voice & Media`, `Inbox & Profile`, `Offline Packs`), tabbed `Cloud & Credits`, and slimmed `Settings` (`Preferences`, `Status & Proofs`, `Advanced`, `Feedback`, plus `Darkbloom Earn` on macOS).
- **zkAPI uniform sync, Privacy Pools v2 canonical spend & state-machine hardening, offline WebPKI TLS, and 4 new Everystate TLA+ models.** Backported uniform `/v1/tree/snapshot` sync + on-chain `currentRoot()` anchoring into `cloak-pay-walletd`, enforced offline WebPKI roots with TLS session resumption disabled across routed sender/cover traffic, enforced canonical PPv2 transact contexts + `isKnownRoot()` verification + strict volatile key checks, surfaced explicit external loopback locality badges, closed Private Funds Engine/macOS/Windows/Linux state-machine bugs (including runtime pack lifecycle, session coordinator, double terms-accept guard, and retry persistence), and expanded formal verification from 19 to **23 Everystate TLA+ models (109 configs)** + 6 OpenShell Z3 checks.
- **Tempo T14 (`tempo/v1.19.0`) configurable-account & owner-rotation support and live iOS Companion token streaming.** Added live `IConfigurableAccount` (`0xAACC000000000000000000000000000000000000`) commitment verification, stale-approver-free owner rotation detection, and `RootKeyRetired(address)` (`0x5eb7b977`) handling across `guest/sender`, `cloak-door`, and macOS Wallet UI (verified end-to-end on live Tempo Moderato testnet), and added live token-by-token `companion-stream-chunk` forwarding over stdio across macOS, Windows, and Linux.
- **Comprehensive `0.9.3 Beta` documentation & agentic-engineering docs refresh.** Updated `README.md`, `AGENTS.md`, `CLAUDE.md`, `docs/{dev-runbook,tech-stack,wallet-security,release,state-machines,windows-plan}.md`, `formal/{README,STATUS}.md`, `regents-ai/homebrew-tap/README.md`, and the `regents-ai/cloak` GitHub repository description.

## v0.9.3 (Beta) — 2026-12-07

- **Fixed Sealed Linux MicroVM boot OOM (`ENOSPC`) on macOS and Windows Hyper-V.** Restored `2048 MiB` demand-paged boot RAM (`Guest.defaultMemorySize = 2048 << 20` on macOS, `GUEST_MEMORY_MIB = 2048` with `AllowOvercommit: true` on Windows Hyper-V) so Linux's 50%-RAM `tmpfs` ceiling (`1024 MiB`) cleanly accommodates extracting and copying the `285.3 MiB` uncompressed initrd during `/init` `switch_root` (previously failing at `512 MiB` with `cloak-guest: cannot load vsock` / `ENOSPC`). Raised the macOS virtio-balloon idle floor from `256 MiB` to `512 MiB` (above the resident tmpfs rootfs) and wired automatic post-verification `guest.reclaimIdleMemory()` alongside permanent regression guards in `scripts/bench_memory.py` and `RamAndDiskHygieneTests`.
- **Windows/Linux `0.9.1 Beta` runtime & packaging alignment.** Integrated Linux `llama-server` shared library staging (`libllama-server-impl.so` + `--version` check), AppImage `linuxdeploy` Vulkan/LD_LIBRARY_PATH fixes, and Windows 11 Hyper-V `Library` sub-tab QA alignment (`6af0932a`, `c7cd849d`, `abbb5525`).

## v0.9.2 (Beta) — 2026-12-07

- **On-demand Privacy Pools v2 Runtime Pack, stale-pin update detection, and Cloak Private Funds usability polish.** Added slim-build Runtime Pack 3 (`anon_funds_ppv2` — Developer ID signed and Apple-notarized standalone arm64 Node.js + symlink-stripped `@0xbow/privacy-pools-v2-sdk` worker fetched on demand with SHA-256 verification and inline Install/Update/Progress/Cancel while keeping `Cloak.app` 100% free of JS/Node/ZK artifacts), added async SHA-256 stale runtime-pin detection (`stalePin` / `"Update required"` pill + prominent `Update` CTA + diagnostics), and completed the Cloak Private Funds & menu usability pass (collapsible EIP-7702 section, separated destructive `Forget wallet`, ERC-5564 stealth address shortening, centered segmented tabs, prominent pre-sync & inline `Sync now`, positive `Use Tor for Cloak Private Funds` confirmation toggle, deduplicated spinners, and menu label cleanup).
- **Per-feed Chainlink oracle heartbeats for live Mainnet & Base `privacyAudit` and quotes.** Split `OracleFeeds` into per-feed freshness caps (`1h` + 5m slack for `ETH/USD`, `24h` + 5m slack for `USDC/USD`) across Ethereum, Arbitrum, Polygon, and Base and propagated exact feed heartbeats to Swift `ChainlinkOracleReference.isStale` so live Mainnet and Base `USDC/USD` checks no longer stop as stale after 1 hour.
- **Compete on Yukon tile in Connected Apps (`YukonRunner` + `AgentsView+Yukon`).** Added an automatic-stopping idle-Mac `mlx.fast` runner section in Connected Apps that enforces CloakDoor localhost routing (`127.0.0.1:<port>`), Daily spend cap, Secret Tripwire, battery/thermal throttling, and overnight window gates, installs `regents-yukon/SKILL.md` atomically, and links any Keyfleet Personal Fleet for shared ActiveGraph `dead_end` logging.
- **Cross-platform Windows/Linux parity, `-42.35%` repo consolidation, `amd64` guest support, and `Majorana-1` catalog tracking.** Ported `amd64` x86-64 guest build support (`guest/build.sh`, `Dockerfile`, `build-initramfs.sh`), added Linux home-user parity (`systemd --user` expiry timers, Freedesktop D-Bus alerts, Linux Trust Proofs, `/proc` + `coredumpctl` telemetry, `glibc <= 2.39` floor check, and `linux-release.yml`), consolidated Windows/Linux codebases by `-9.2k` LOC (`216,296 / <= 225,097` total LOC), and added `SyzygyResearch/Majorana-1` as an evaluation candidate in the model catalog.

## v0.9.1 (Beta) — 2026-12-07
- **Cloak Private Funds (renamed from Anon Funds), interactive Pool Explorer, incremental sync, and 14 audited edge-case fixes.** Renamed user-facing **Anon Funds** to **Cloak Private Funds** across Settings, standalone window, Beta Terms, Command Wheel HUD, and diagnostics (preserving existing beta install keys/paths); added the interactive RAILGUN & Privacy Pools v2 Pool Explorer (tree/ASP context, exact-amount histogram, Common Amounts popover, inline Live Privacy Checks); persisted `.state2` sync checkpoints incrementally per chunk with pre-deployment block skipping and `Paused at block <N>` / `Resume`; upgraded `railoxide` (`0.3.0-rc.3`) offline TLS, mandatory `HTTPS_PROXY` enforcement, bounded `eth_feeHistory`, and EIP-7702 delegate self-call guards; and resolved 14 audited P0–P3 non-happy-path bugs (European/mixed-separator decimal parsing, `nan%` TVL share guard, histogram overflow/clipping, poll-bounded Tor bootstrap & dead-Tor auto-recovery, dual-window lifecycle tracking, live `SecurityProfile` reload, dead Privacy Pools worker eviction, Base network RAILGUN guards, and mid-flight modal/network-switch safety).
- **10× Local AI, Cloak Mesh & shared Rust FFI consolidation.** Added 8-way parallel model downloads, single-pass GGUF inspection badges, LRU/AutoFit/MoE engine tuning, pinned models, macOS 15 Metal BF16 stability guard, AEAD-encrypted KV prefix cache, System One `/v1/decisions` & `/v1/systemone`, local `/v1/embeddings`, OpenAI `/v1/responses` translation, Cloak Mesh SSE streaming with multi-device pairing and Tailscale persistence, and cross-platform macOS/Windows/Linux FFI and Tauri integration.
- **Direct Command Wheel landings, interactive Firewall Test, and app-wide UX polish.** Wired direct destinations with one-time arrival glow and HUD confirmation pills for all 16 radial actions, cleaned up the Command Wheel center hub (removed `"Release to run"` and `"Flick outward · 1–4"` hint text on macOS and Windows), added a live interactive `FirewallTestSheet` evaluated against the active firewall policy, and completed a 61-file spinner, confirmation, and tooltip pass across Settings, Chat, Local AI & Data, Connected Apps, and Shielded Wallet.
- **Direct Sentinel feedback & screenshot submission.** Added direct one-click **Send** controls for feedback, bug reports, and attached screenshots to Sentinel across macOS (`FeedbackSubmitter`) and Windows/Linux (`feedback.rs`) with automatic redaction.
- **Privacy Pools v2 fund-safety, Door/FFI/Companion v3 hardening, diagnostics & stall fixes.** Hardened Privacy Pools v2 fund safety, failover invariants, Companion v3 signed approvals, and Linux `bubblewrap`/Landlock sandbox wiring; preserved diagnostic log timestamps while redacting compressed IPv6 and scratch paths and filtering test logs/dev crashes; enriched v0.9 hardware/firewall posture diagnostics; and eliminated UI and model-download main-thread stalls.

## v0.9.0 (Beta) — 2026-12-07

- **Ungated Anon Funds & live Privacy Pools v2 (Base, Ethereum, Sepolia) in Settings.** Added the **Anon Funds** pane in macOS **Settings** (`Cloud AI` + `Anon Funds`) with a local beta Terms gate, bundled the sandboxed `cloak-wallet` engine and notices in production `Cloak.app` (keeping `cloak-wallet-testchain`, Node/Bun runtimes, and `.zkey`/`.wasm` artifacts excluded), wired all `ShieldedWallet` lifecycle hooks and Companion v3 status reporting, and raised Privacy Pools v2 deposit (`1.5M`) and ragequit (`1.0M`) gas limits to match live LeanIMT growth.
- **Companion v3 cross-platform control, Connected Apps Pi + native Antigravity MCP, and Windows/Linux post-refactor parity.** Added iOS Companion v3 CloakDoor pause, Darkbloom/Antseed earn, and emergency local lock; added Pi auto-wiring and native Antigravity Context MCP support; and landed Windows/Linux Command Wheel, OS memory pressure, Hyper-V VM ballooning, Rust 1.94+ / Linux keyring / MSVC manifest fixes.
- **Trust & Proofs v0.9.0 formal claim sync and residual bug fixes.** Updated `formal/{STATUS.md,TRUST.md,CLAIMS.json,README.md}` and Trust & Proofs dialogs for v0.9.0 Anon Funds, fixed `RegentsAccountLinkSheet` live security-profile downgrade cancellation and transient poll retries, fixed `UnifiedBalanceSummary.formatUSD` `UInt64.max` overflow on unlimited Permit2 allowances, and tightened boilerplate to stay below the `-40%` total LOC ceiling (`-40.44%` total / `-44.08%` prod).

## v0.8.0 (Beta) — 2026-12-07

- **Automatic Homebrew tap updates in the macOS release pipeline (`app/publish.sh` + `app/update-homebrew-tap.sh`).** Every `app/publish.sh` run now verifies the published DMG URL and SHA-256 (cross-checked against GitHub asset digests and `SHA256SUMS.txt`), validates Ruby cask syntax, and atomically updates `Casks/regents-cloak.rb` in `regents-ai/homebrew-tap` (with standalone `--latest`, `--tag`, and `--dry-run` recovery modes).
- **40%+ codebase consolidation (`-41.8%` total / `-46.3%` non-test prod LOC) and 50%+ cross-platform RAM reduction across all 4 operating regimes.** Added `MemoryGovernor` (`2m` default idle eviction, strict heavy-model mutual exclusion, immediate vision-projector release), `mmap` + `q8_0` KV cache (`llama-worker` / `llama-server`), macOS `512 MiB` ballooned VM & Windows Hyper-V dynamic memory (`256/512/1024 MiB`), lazy Windows/Linux Tauri windows with `30s` tray WebView hibernation, lazy-fetched `credits.json`, and `SandboxedPrivacyPoolsWorker` idle reaping — enforced in CI via `.github/workflows/budgets-and-memory.yml`, `scripts/check_budgets.py`, and `scripts/bench_memory.py`.
- **macOS ↔ Rust Core unification via `cloak-ffi` staticlib.** Delegated macOS `PrivacyShield`, `Firewall`, `MCPFirewall`, `Vault`, `RAG`, `SpendGuard`, Anthropic translation, and `RegentsAccount` signing/verification to shared `core/crates/cloak-ffi` (`libcloak_ffi.a`, zero forbidden prod symbols), and unified full 11-range invisible-Unicode smuggling stripping across macOS, Windows, and Linux.
- **Native macOS 2-ring Radial Command Wheel, Cloud & Funds / Library two-tier disclosure, Windows UI restraint, and 5-step animation polish.** Consolidated SwiftUI and React surfaces onto shared primitives while preserving all 19 Everystate TLA+ formal models (89 configs) and 6 OpenShell Z3 checks untouched.
- **Bidirectional macOS ↔ Windows/Linux v2 `.cloaklibrary` archive interop, Windows Permissions UI `write_drafts` + temporary inference spend caps, and Home Base CLI E2E coverage.** Aligned Rust `cloak-core::library_archive` v2 encoding/decoding with macOS `LibraryArchive` (supporting both Apple reference-date floats and ISO-8601 timestamps, `profile.items`/`entries`, `inboxItems[].body`/`content`, and `boundless`/`tempo` project routes), added `write_drafts` output-folder selection and optional temporary USD inference caps (`inferenceBudgetMicroUsd`) to Windows `PermissionsCenterPanel.tsx` and `grant_context_permission`, and added spawned-binary CLI E2E coverage for `cloak profile`, `cloak inbox`, `cloak permissions`, and `cloak demo firewall`.
- **Optional Regents Account via Privy QR code (macOS & shared Rust core).** Added an optional **Regents Account (Optional)** section in **Settings → General** (hard-gated to **All modes**, zero network traffic in Local Only or Anon Only) for single-use QR / browser PKCE device linking with Regents Web and iOS, read-only linked Privy wallet display isolated from Shielded Wallet, `zkAPI`, and `.cloaklibrary`, offline-safe local disconnect, and `RegentsAccountLink.tla` formal verification.
- **Trust & Proofs formal catalog sync (19 TLA+ models / 89 configs), `formal/` claims reconciliation, and live Regents Account honesty.** Reconciled `formal/{README.md,STATUS.md,TRUST.md,CLAIMS.json}` and updated Mac `FormalVerificationCatalog`, shared `cloak-core::trust_bundle`, Windows `TrustProofsDialog`, `cloak trust status`, and the Windows 11 CI walk to reflect all 19 Everystate TLA+ state machines (89 configs, adding `ShieldedWalletHardwareCustody`, `PrivacyPoolsV2Lifecycle`, `RegentsAccountLink`, experimental dev-only `PqFramesAccountLifecycle`, and synthetic non-ZK prototype `ShieldedWalletLeanPcs`) and 6 decisive OpenShell Z3 checks (`0` undecided), while wiring live zero-network Regents Account link status (*"needs no Regents account"* when disconnected; `"Regents account linked (All modes only)"` + Disconnect when linked) across macOS, Windows/Linux, and `cloak trust status`.
- **Windows on-device Smart masking (`NewmeanPII`), offline Supertonic 3 read-aloud voice, and Windows Funds verification harness.** Added the pure-C11/Rust `newmean-pii` (`1.7.2`) neural NER model to `cloak-core`, `cloak-door`, and the Windows desktop app with explicit ~12.1 MB SHA-256-verified Download/Retry/Remove controls and **Block cloud requests / Use basic checks** policy in **Apps & Firewall**, **Firewall · Unavailable** + **Send Regex-Only** recovery in Chat, and `X-Cloak-Privacy-Mode: degraded-regex-only` header on Connected Apps. Added opt-in offline **Supertonic 3** read-aloud (`Supertone/supertonic-3` pinned at `3cadd1ee`, 398.7 MB across 7 SHA-256-verified files, resumable `.part` download with Pause/Resume/Cancel/Remove, and 4-stage ONNX Runtime 44.1 kHz synthesis at 1.5× speed in **General → Local Voice**). Added end-to-end Windows Funds invariant tests and the auditable `windows/scripts/verify-funds-live.ps1` + manual `.github/workflows/windows-funds-live.yml` verification harness (`$0` preflight and explicit micro-capped live checklist for rows 77–82 and 132).
- **Mac development build only (`-DCLOAK_SHIELDED_WALLET_DEV`, 0 symbols in Production).** Open Shielded Wallet from the menu bar in dev builds to create or restore a RAILGUN wallet (phrase or viewing key), sync balances on Ethereum, Sepolia, or a local test chain, inspect per-UTXO notes and anonymity metrics, and test shielded deposits, private transfers, swaps, and withdrawals through the sandboxed `cloak-wallet` engine.

## v0.7.2 (Beta) — 2026-12-06

- **GitHub Changelog link in the "You're up to date!" window (macOS).** Restored the clickable **View Changelog on GitHub** link right below the concise 3-bullet release highlights in `UpdateStatusView`.
- **Single-message AI Profile quote provenance hardening (macOS).** `ConversationExportImporter` and `AppleFoundationEngine` now verify extracted quotes strictly within a single admitted user message, preventing assistant text or cross-message spans from entering Portable AI Profile candidates.
- **Expanded Trust & Proofs catalog (macOS & Windows).** Updated Trust & Proofs to reflect all 15 Everystate TLA+ state machines (66 configs) and 6 OpenShell Z3 checks (`0` undecided).
- **Cross-platform Windows & Linux 0.7.2 parity (verified 8/8 on real Windows 11 ARM64 & Windows Server 2025 Hyper-V VMs).** Shipped Surplus Intelligence (`@AskSurplus`), Home Base (`Private Inbox`, `Portable AI Profile`, `Knowledge Version History/Rollback`, `Unified Activity`, `Personal Permission Center`, `/v1/context/*` REST + MCP, floating Permission HUD), encrypted v2 `.cloaklibrary` intelligence archives, scoped `write_drafts` + `Door` temporary inference budgets, `cloak profile` / `inbox` / `permissions` / `demo firewall` CLI commands, structured receipt `Entry.usage`, Windows Venice API key 7d/1d expiry alerts (with WinRT `0x80070490` handling), Windows NEAR-own-Tor isolation, Windows Built-in Agent on Venice, and QVAC Windows offline media alignment.

## v0.7.1 (Beta) — 2026-12-06
- **Venice DIEM full cross-platform parity, Built-in Agent on Venice, live Cloud picker badges, 7-day key expiry alerts, and read-only Base `VVV`/`sVVV`/`DIEM` holdings.**
  - **Windows & shared Rust core parity (`cloak-core`, `cloak-door`, `windows/src-tauri`, `windows/src`).** Retain dual-currency `cost.diem` + `cost.usd` across streamed and non-streamed Venice replies, decode full `GET /api_keys/rate_limits` metadata (`bundledCredits`, `nextEpochBegins`, `keyExpiration`, per-model `rateLimits`), enforce Spend Guardrails on Venice API key and NEAR AI Connected Apps as `accountCredit` without requiring EVM networks, mark missing provider costs explicitly as `unknown` ambiguity instead of settling reservation ceilings, add pre-send token & cost estimates in Windows Chat Review, add the unified **Cloud Spend & Activity** dashboard with owner-only `0600` CSV/JSON exports (formula-hardened), separate Venice x402 Base USDC copy from Venice account DIEM credits, and add the rich Venice account credits card in Private Cloud.
  - **Built-in Agent on Venice (macOS & Windows).** The sandboxed built-in coding agent (`Chat` task mode) can now route through Venice (`Payment.venice` through `Door` on macOS and `DoorRoute::Venice` through `GuestDoor` / `start_agent_task` on Windows) using either Venice account DIEM/USD credits or Base USDC x402, while keeping existing Boundless agent threads pinned to Boundless.
  - **Live route readiness in Chat's Cloud picker & Venice API key expiry reminders (macOS).** Chat's toolbar mode picker surfaces zero-network live readiness and balances across all 5 cloud providers (Boundless, NEAR AI, Surplus, Venice, Anon Inference), and `ExpiryGuard` schedules local macOS notifications at 7 days and 1 day before a saved Venice API key expires (clearing automatically on key swap/removal).
  - **Read-only Base Mainnet `VVV` / `sVVV` / liquid `DIEM` holdings (macOS & Windows).** Check read-only Base Mainnet ERC-20 holdings for any public `0x` watch address over Tor (blocking requests when Tor is enabled and unavailable) or direct HTTPS via `VeniceTokenHoldingsClient` / `cloak-sender` (`op: "venice_tokens"`), kept strictly separate from Venice API daily DIEM credits.
  - **Updated Venice architecture docs (`docs/venice.md`).** Brought contract addresses, API metadata, dual-currency accounting, Built-in Agent routing, and Windows parity documentation up to date with `0.6.12`–`0.7.1`.
- **Quick Bar Inbox/Profile/Apple Intelligence, 1-Click Context MCP Wiring, and Scoped Agent Writes + Budgets.** Save drafts, clipboard notes, or generated answers straight from the floating Quick Bar (`⌥Space`) into **Private Inbox**, toggle **AI Profile** context for local Quick Bar answers, and answer directly via on-device Apple `FoundationModels` when enabled and ready. Wire or remove Cloak’s `cloak-context` Streamable HTTP MCP server in one click from Connected Apps with reversible config backups for Claude Code (`~/.claude.json`), OpenCode (`opencode.json`), Codex (`config.toml`), and owner-only `.json` profiles for other tools. Approve scoped **Write drafts to approved output** grants (`POST /v1/context/drafts` and MCP `cloak_write_draft`, writing new non-overwriting Markdown drafts into Private Inbox or a granted Library folder with automatic secret rejection) and enforce optional temporary inference spend budgets (e.g. up to $0.50) directly at `Door`’s execution boundary.
- **Paired iPhone screenshot search & Cloak handoff server.** Landed the local Go `cloak-handoff` server (`handoff/`), paired iPhone screenshot search, and cancel endpoints on `main`.
- **Cross-platform Trust & Proofs parity and `cloak trust` CLI.** Added shared `CloudReceiptBundle` verification (`core/crates/cloak-core/src/trust_bundle.rs`) and `cloak trust status` / `cloak trust verify <path>` CLI subcommands (with `--json` output and exit code `2` on tampered/invalid bundles). Fixed Windows receipt verification (`windows/src-tauri/src/trust_proofs.rs`) to preserve Mac `0.6.13+` `Entry.usage` (`CloudUsageReceipt`) in exact `.sortedKeys` canonical order so cross-platform Mac receipt bundles verify intact and detect usage tampering. Updated Windows **Trust & Proofs** (`TrustProofsDialog.tsx`) to reflect all 14 Everystate TLA+ models (61 configs) and 6 decisive OpenShell Z3 checks (`0` undecided), and wired verified Windows scheduled expiry reminder status (`$notifier.Setting` + `GetScheduledToastNotifications()` count verification) and Auto-withdraw state from `expiry_care.rs` directly into the **Expiry** card.
- **Concise in-app & Sparkle release notes.** Enforced 1–3 concise bullets (≤ 120 chars each, ≤ 360 chars total) in `app/release.sh` so Sparkle update dialogs and Cloak's What's New / Up-to-Date sheets stay crisp and readable.

## v0.7.0 (Beta) — 2026-12-06

- **Surplus Intelligence (`@AskSurplus`) in Private Cloud (Phases 1–4).** Route prompts to `api.surplusintelligence.ai` over Tor (or direct HTTPS when toggled) with either a Surplus buyer API key (`inf_...`) or keyless Base Mainnet USDC x402 payments — supporting both gasless EIP-3009 `exact` settlement and opt-in Permit2 `upto` exact-usage billing with bounded user-approved caps (`<= $1M`) and explicit revoke, strict `min_privacy` / `:zdr` no-downgrade policy checks (`NoZdrSilentDowngrade`), persisted anti-double-spend `SurplusPaymentGuard`, per-turn `X-SI-*` route/discount receipts and secret-free mismatch reports, `SurplusPaymentAndPrivacy.tla` formal verification, and cross-platform Rust core parity (`core/crates/cloak-core/src/surplus.rs`).
- **Zero-wait 120Hz Mac UI & startup optimizations.** Reduced cold menu-bar readiness from ~205 ms to ~128 ms, brought 40-step rich chat streaming under the 120Hz frame budget (~8 ms/frame avg), cut 30-turn rewritten thread switches from ~1,300 ms to ~90 ms via cached word diffs, added native `AppKitPaneDeck` warm pane caching across Settings and Local AI & Data, broadened isolated dev Keychain guards, and added `PerfZeroWaitTests`.
- **Private Inbox, Unified Activity Dashboard, and Firewall Verification (Demo 03).** Capture local notes, clipboard text, screenshots/images (Vision OCR), PDFs, documents, and offline voice recordings in one **Private Inbox** inside Local AI & Data, then triage them into your Portable AI Profile Review Queue (manually or via local AI extraction), local `MEMORY.md` (with Time Machine snapshots), or approved Library folders — with Private Inbox captures also included in encrypted v2 `.cloaklibrary` backups. Track requests (Local vs Cloud), Firewall masks and secret blocks, Context API grants/audits, and per-app spending in the new **Activity** view, run the zero-network **Test Secret Block** (Demo 03) verification from Activity or Connected Apps, copy pre-filled **Context API (MCP)** config directly when creating a Connected App key, and navigate Local AI & Data through grouped **Home**, **Knowledge**, **Work**, and **Control & Backup** sections.
- **Local Context API, Personal Permission Center, and Apple Intelligence.** Authorized Connected Apps can now query approved Library folders, selected Portable AI Profile categories, local Memory, and scoped Project context on `127.0.0.1:<port>/v1/context/*` (REST and Streamable HTTP MCP `/v1/context/mcp`). Every request is enforced at Cloak’s execution boundary through the new **Permissions** tab in Local AI & Data and a floating Liquid Glass permission prompt (**Deny**, **Allow once**, **Allow for 1 hour**), with hard-blocked financial and external publication boundaries and a structurally redacted local access log. On macOS 26+, you can also opt in to Apple’s built-in on-device `FoundationModels` for zero-download grounded Library answers, `@Generable` Portable AI Profile extraction, and local Recipe drafting, with live availability status and System Settings links if Apple Intelligence is off or still preparing.
- **Formal state-machine proofs, counterexample fixes, and unified macOS E2E runner.** Expanded Cloak's Everystate TLA+ suite to 14 state machines (61 bounded model-checking configs including `WF_vars` temporal liveness checks and 56 trace conformance checks, plus all 6 decisive OpenShell Z3 checks with 0 unsupported) covering `SurplusPaymentAndPrivacy`, `SpendLedger`, `ArcBridgeJournal`, `SecurityProfileGate`, `ShieldedWallet`, `ShieldedWalletBroadcast`, `ShieldedWalletPhase3SwapAndAIFund`, and `KeychainKeySafety`; fixed every concrete counterexample uncovered; and added the unified 5-layer macOS E2E verification runner (`scripts/e2e_macos.sh`).
- **Cross-platform Windows & Linux core parity.** Integrated the shared Rust core (`core/crates/{cloak-core,cloak-door,cloak-cli}`), Linux Phase 1 containment (`Landlock` LSM, `bubblewrap`, XDG/systemd integration, Linux CI), and Windows Tauri desktop parity & CI workflows onto `main`.

## v0.6.13 (Beta) — 2026-12-06

- **Pre-send cloud cost & capacity estimates, unified Funds → Activity analytics & 0600 CSV/JSON exports, tamper-evident receipt usage, Venice live model rate limits, thread/Quick Bar usage badges, and Menu Bar credit glance.** Before sending any cloud prompt, **Review request** now estimates prompt tokens, typical reply cost range, zkAPI temporary hold caps, and live available capacity (Venice DIEM balance + refresh countdown, Tempo deposit left, or zkAPI deposit/expiry warnings) across all four cloud providers without extra network calls. **Funds → Activity** unifies Native Chat and Connected Apps usage across Boundless, NEAR AI, Venice, and Anon Inference with strict separation of DIEM credits, account credits, wallet stablecoins, zkAPI ETH, and unresolved turns, plus privacy-safe `0600` CSV (formula-hardened) and JSON exports. Tamper-evident `CloudReceiptBundle` audit exports now preserve structured `CloudUsageReceipt` data inside `bundleSHA256` while remaining backwards-compatible with legacy v1 bundles; Venice Funds surfaces live per-model `RPM/RPD/TPM/TPD` rate limits; Chat's toolbar and Quick Bar show thread/reply usage badges; and the Menu Bar panel displays a live Venice DIEM / zkAPI deposit expiry glance.

## v0.6.12 (Beta) — 2026-12-06

- **First-class Venice DIEM daily credits & accounting.** Parse and retain both `cost.diem` and `cost.usd` across streamed and non-streamed Venice responses (never turning missing `cost` into zero), decode rich `GET /api_keys/rate_limits` metadata (`DIEM`, `USD`, `BUNDLED_CREDITS`, `accessPermitted`, `nextEpochBegins`, `keyExpiration`, per-model `rateLimits`), separate Venice account credits from on-chain Base USDC wallet totals in `UnifiedBalanceSummary` / Funds / Settings, add the shared `VeniceAccountCreditSection` card with live refresh countdown and VVV/DIEM onboarding links, distinguish Connected Apps `.accountCredit` receipts from Base USDC wallet transfers while preserving conservative spend caps, and invalidate stale balance checks on key replacement/removal.
- **Unified cloud usage accounting, Spend Guardrails, and honest readiness across Boundless, NEAR AI, and Anon Inference (zkAPI ETH).** Boundless measures exact Tempo payment-channel USDC.e voucher deltas and parses token counts; Connected Apps NEAR AI requests are now governed by Spend Guardrails as `.accountCredit` without fictitious EVM transfers, with live 401/403 key-rejection tracking and Tor circuit rotation; Anon Inference (`Payer`) retains token counts, ETH-aware usage receipts, verification freshness, and live 30-day deposit expiry countdowns; and missing provider costs remain explicitly estimated or unknown/ambiguous instead of claiming reservation ceilings as settled.
- **Hostile chaos harness & strict journal/ledger hardening.** Quarantines unreadable SpendGuard ledgers and `CrossRailBridgeJournal` files with explicit recovery CTAs, adds monotonic clock-rollback protection, hardens JSON/Unicode privacy shielding, and fixes PQ preflight checks.
- **Portable AI Profile, Unified Memory & Projects, and Time Machine.** Manage your personal context in Local AI & Data across five reviewable categories (**About me**, **How I work**, **My projects**, **What I've learned**, and **My instructions**), import ChatGPT and Claude `.json` or `.zip` conversation exports locally with secret redaction, verbatim quote verification, and a mandatory Review Queue, share selected subsets with Local Chat or copy/export them as Markdown, JSON, or encrypted v2 `.cloaklibrary` backups, and manage Memory (`USER.md` / `MEMORY.md` + Hermes sync) and Projects together with automatic local snapshots and reversible Version History rollback.
- **Local AI & Data.** Open Local AI & Data from the menu bar to drag-and-drop or add Library folders with live indexing, starter contract prompts, permission diagnostics, automatic stale-source refresh, highlighted Markdown/PDF citations with exact `[1]`/`[2]` source alignment across `vmlx-swift` and `llama.cpp`, review voice notes, or draft and run local Recipes with fictional starter briefs, full recipe edit/delete support, reviewed NEAR or local drafting, and streamed clickable local comparisons.
- First run is one Welcome page with **Get started** and **Connect apps**. Cloak offers the 3.1 GB starter model first and the larger one once you have an answer.
- A model download shows the time left and the speed, lets you type your first question while it runs, and sends a Mac notification when the model is ready.
- An empty chat shows starter prompts, the model's name and its status.
- Cloak reopens in the mode you last used. A new install starts in Local.
- The cloud modes are named NEAR AI, Private Cloud and Anon Inference, and every screen uses one name for each thing: Local, Firewall, Connected Apps, Quick Bar, Funds, Darkbloom Earn.
- After your first answer, one card offers the Quick Bar shortcut and Launch at login. Both are optional.
- Cloak notifies you when an answer is ready while it is in the background.
- Search your chats with Command-F and pin the ones you return to.
- The menu bar panel starts with **Continue Chat** when there is a chat to go back to.
- A message you were typing is kept with its chat, across switching chats and quitting.
- After an update, Chat shows the release's changes once. The up-to-date window lists them too.
- State words are coloured pills throughout: green ready, blue in progress, orange needs attention, red blocked, grey off. Each mode has its own colour.
- The protections on a chat fold into one green pill that opens the list.
- Headings are shorter, help text is briefer, and technical detail sits behind an info button.
- Connected Apps has a clearer layout with one row per app.
- Every icon-only button has a spoken name, and text follows the Mac's text size.
- Cloak starts faster: its own start-up work drops from about 200 ms to about 125 ms. Opening Settings and the Local Models list no longer waits on macOS for the login-item state or free disk space.
- Fixed "Today: Today: $0.00" in the menu bar panel, buttons that led nowhere, and several ways Cloak could quit on unexpected data.
- Fixed blocked NEAR AI signature errors so invalid or missing required signatures display the blocked signature warning instead of a generic reply error.
- Improved Trust & Proofs across all five checks: **Check Now** runs a fresh NEAR hardware and TLS check with a **Start Tor** action when Tor is stopped; **Release** validates local code signatures, surfaces ad-hoc builds instead of omitting a badge, hashes bundled binaries against `manifest.json`, and fixes release verification commands; **Formal Proofs** clearly separates repo-checked TLA+/Z3 specs from live safeguards on this Mac; **Expiry Alerts** reports macOS notification registration or delivery errors instead of failing silently and verifies scheduled reminder counts against macOS; and **Receipts** clears unsent pre-dispatch errors, lists session receipts inline, uses non-blocking save/open sheets, and lets you verify an exported bundle's SHA-256 integrity from disk.
- Resolved the two `unsupported` OpenShell Z3 filesystem checks (`unsafe-fs-wrapper`, `unsafe-fs-paydisk`) with a dedicated read-only boundary (`cloak-guest-readonly-boundary.yaml`, `read_write: []`, `landlock: hard_requirement`) so all 6 Z3 checks produce decisive `within_boundary`/`exceeds_boundary` verdicts, and added `GuestFilesystemIsolation.tla` (4 configs + 3 conformance checks) to verify writable `/workspace` + `/tmp` isolation and symlink canonicalization.

## v0.6.11 (Beta) — 2026-12-04

- Inspect a cloud request while Cloak waits for its reply. Send disappears during dispatch, and a failed attempt offers a clearly labeled retry.
- Read replies aloud faster. Download and select the optional 169 MB Supertonic 3 English voice in Local Voice settings for offline read-aloud.

## v0.6.10 (Beta) — 2026-12-04

- Change models from the Chat toolbar while staying with the current provider.
- A different cloud model opens a fresh chat if the current one has messages, keeping its history with the original chat.

## v0.6.9 (Beta) — 2026-12-04

- New Chat opens the model picker, including when you press Command-N.
- NEAR replies show signature verification on the message, with details and a link to the full response.
- NEAR Settings explains what end-to-end encryption protects and where the request and reply are opened.
- Click anywhere on a Settings dropdown row to open it. Help and refresh buttons remain separate controls.
- Choose detected server models alongside built-in models in Chat. Local Models also puts running servers next to the built-in downloads.
- The menu bar and Status name the Tor prompt rewriter and explain the download.
- Refresh the Darkbloom serving list and payout rates while the window is open. Local server and NEAR model lists now show labeled Refresh controls.

## v0.6.8 (Beta) — 2026-12-04

- NEAR chats use E2EE v4. Cloak encrypts the whole request and accepts only the authenticated reply. A failed v4 request stops without switching to an older protocol.

## v0.6.7 (Beta) — 2026-12-03

- The Mac disk image opens with a continuous midnight-blue and purple gradient, a narrow glass seam, and a lavender arrow pointing from Cloak to Applications.

## v0.6.6 (Beta) — 2026-12-02

- Choose **Improve a Skill** in the Cloak menu to open the Skills service in your default browser.

## v0.6.5 (Beta) — 2026-12-02

- In Connected Apps, click **Pin** next to a harness to put its private cloud switch in the Cloak menu. Switching it off sends new requests from that harness through Cloak to the local model. Switching it back on restores its saved cloud rules.
- Fixed a Tor startup failure when a previously downloaded vMLX worker differed from the current release. Cloak checks that worker when it is used. The bundled Tor files also work when another Mac account installs Cloak.
- Fixed a menu Quit hang that could leave Cloak showing “Cloak is stopping” and prevent Pause, Resume, and Connect an App from responding. The connection sheet now shows the new key or the reason it could not be created and supports cancellation.

## v0.6.4 (Beta) — 2026-12-02

### Inkling 2 Mini Cyber GGUFs, Per-Chain Wallet Balance Rows & "Bridge to other chains"
- **Inkling 2 Mini Cyber GGUF + Vision (`reference/models.json`, `LocalModelCatalog.swift`)**: Added pinned, SHA-256 verified **Inkling 2 Mini Cyber** (`IQ4_NL` 18.3 GB and `Q6_K` 25.3 GB, `sergiogmn/Inkling-2-Mini-Cyber-GGUF`, Apache-2.0) paired with `mmproj-F16.gguf` multimodal vision under opt-in **More models…** (`Cybersecurity & CTI`) for Cloak's `llama.cpp b12858 + libmtmd` worker.
- **Per-Chain Wallet Balances (`UnifiedBalanceSummary.swift`, `UnifiedBalanceCard.swift`, `UnifiedBalanceTests.swift`)**: Replaced the "Unified Private Balance" card (`NEAR AI Ready` badge / "Spendable across N providers" subtitle) with a direct **`Total: $X.XX`** header and per-chain rows (**Arc** `USDC`, **Base** `USDC · Venice`, **Tempo** `USDC.e · Boundless`, and **Ethereum** `ETH · zkAPI`) showing exact amounts and wallet/deposit/credit breakdowns in both **Settings → Wallets** and **Funds → Overview**.
- **Clearer Bridge Labels (`CrossRailBridgeSheet.swift`, `CrossRailBridge.swift`, `SettingsView.swift`, `WalletView.swift`)**: Renamed **Cross-Rail Bridge** and **Bridge Across Rails…** to **Bridge to other chains** (`Recent Bridge Transfers`).

## v0.6.3 (Beta) — 2026-12-01

### Simplified Cloak Firewall, Stdio MCP Privacy Firewall, `cloak scrub`, 12 Agent Wirers & Obsidian Live RAG
- **Simplified Cloak Firewall & 3-Card Connected Apps UI (`FirewallLevel.swift`, `AppSettings.swift`, `SettingsView.swift`, `AgentsView.swift`)**: Collapsed ~22 scattered privacy, transport, and spend switches into 3 plain-English controls — **Where AI can run** (`Local Mac only` / `zkAPI only` / `Cloud allowed`), **Cloak Firewall** (`Standard` / `Strict` / `Paranoid` / `Custom`), and one **Daily spend cap** (`More limits & receipts…` expandable). Removed duplicate `Rewrite wording` and standalone Clipboard Guard switches from General, tucked per-provider Tor/signature controls behind each Private Cloud tab's `Advanced` disclosure, and reorganized Connected Apps into 3 cards (**Apps on this Mac**, **Cloak Firewall**, **Recent Activity**) while keeping every individual toggle under `Customize firewall rules` (never silently widening `SecurityProfile` or silently downloading Neural PII weights).
- **Local Stdio MCP Privacy Firewall (`MCPPrivacyProxy.swift`, `cloak mcp-proxy`)**: Transparent JSON-RPC 2.0 stdio firewall wrapping any local MCP server — hard-blocks secrets in outbound `tools/call` arguments (`-32001`), scrubs secrets from untrusted MCP tool responses (blocking with `-32003` on error), enforces `--read-only` / `--allow-tools` / `--deny-tools` (`-32002`), writes owner-only (`0600`) redacted JSONL audit records (`mcp-audit.jsonl`), and prints drop-in JSON snippets (`--print-config`).
- **Terminal Secret Scanner & Git Pre-Commit Hook (`ScrubEngine.swift`, `cloak scrub`)**: Exposes `PrivacyShield` directly on the terminal (`cloak scrub --check`, `cloak scrub --staged`, `cloak scrub --install-hook`, `--mask-entities`, `--json`) without ever echoing raw secret values.
- **12 Coding Agents with 1-Click Reversible Wiring (`LocalToolDetector.swift`, `AgentAutoWirer.swift`, `NeuralPIIDetector.swift`)**: Renamed Cursor → **Grok Build** (preserving legacy binary/app detection) and added detection and reversible wiring for **Prime Agent**, **`fx` (Vercel Labs)**, **Hermes**, **Aider**, **Cline**, **Continue**, and **Zed**.
- **Obsidian PKM & Event-Driven `FSEvents` Local Folder RAG (`LocalFolderRAGIndex.swift`, `RegentsCloakApp.swift`)**: Added YAML frontmatter (`title`/`tags`/`aliases`), 1-hop `[[wikilink]]` neighbor expansion, `.obsidian`/`.trash` exclusion, and zero-polling `FSEvents` live reindexing for approved folders and Project Profiles.

## v0.6.2 (Beta) — 2026-12-01

### Ora Inkling 2 Mini GGUFs with `libmtmd` Vision & Event-Driven Darkbloom QoS
- **Ora Computing Inkling 2 Mini GGUFs & `llama.cpp b12858` (`LocalModelCatalog.swift`, `llama-worker`)**: Upgraded bundled `llama.cpp` to `b12858`, added Ora Computing's 2.6 bpw (8.4 GB, 97.9% benchmark retention) and 2.4 bpw (7.8 GB, 96.3% retention) compressed 26B MoE GGUF variants, and enabled `libmtmd` multimodal vision (`mmproj`) in `llama-worker` so local image/screenshot Q&A runs natively on Metal.
- **Event-Driven Background QoS Monitor for Darkbloom (`DarkbloomQoSMonitor.swift`, `DarkbloomMode.swift`, `ServingQoS.swift`)**: Added an OS-event-driven background guardrail monitor (`IOPSNotificationCreateRunLoopSource` AC/battery callbacks, `.NSProcessInfoPowerStateDidChange` Low Power Mode, `ProcessInfo.thermalStateDidChangeNotification`, wake/clock notifications, and exact quiet-hours boundary scheduling) with zero timer wakeups under default settings and zero control calls when Darkbloom isn't running — keeping battery, Low Power Mode, thermal, and quiet-hours guardrails active even when Settings is closed, with draining-stop race safety.
- **Unified Security Profile Labels (`AppSettings.swift`, `Chat.swift`, `README.md`)**: Aligned in-app Security Profile copy (`Local Mac only`, `zkAPI only`, `Cloud allowed`) across Settings, Chat, README, and web documentation, and added official Homebrew Cask install support (`brew install --cask regents-ai/tap/regents-cloak`).

## v0.6.1 (Beta) — 2026-12-01

### Private Cloud Brand Headers & Categorized Credits Gallery
- **Private Cloud Settings Brand Headers (`ProviderMarks.swift`, `SettingsView.swift`)**: Replaced the generic SF-Symbol banners at the top of each **Settings → Private Cloud** tab with native vector `PrivateCloudBrandHeader` cards pairing each cloud provider and blockchain (**Boundless + Tempo**, **NEAR AI**, **Venice + Base**, and **Ethereum / zkAPI**), rail subtitle, clickable quick-link pills, and a `Funds…` shortcut matching `DarkbloomBrandHeader`.
- **Categorized Credits & Open Source Galleries (`CreditsView.swift`)**: Added adaptive dark/light **Local** (Thinking Machines, Qwen, Newmean AI), **Private Cloud** (Boundless + Tempo, NEAR AI, Venice + Base, Ethereum), and **Inference Serving** (Darkbloom) card galleries above the detailed repository and license attribution lists.
- **Native Vector Brand Marks**: Added pure-Swift vector `BrandMark` outlines for Thinking Machines, Qwen, NEAR AI, Base, and two-tone Ethereum alongside Boundless, Tempo, Venice, and Darkbloom.

## v0.6.0 (Beta) — 2026-12-01

### Cross-Rail Bridge, Smart Private Router Failover & Monthly Budgets
- **Cross-Rail Bridge (`Relay.link` + Circle CCTP V2 / Gateway)**: Added `guest/sender/src/relay.rs`, `CrossRailBridge.swift`, and `CrossRailBridgeSheet.swift` bridging all 12 directed pairs across **Arc USDC** (native USDC gas), **Venice Base USDC** (gasless EIP-3009 `ReceiveWithAuthorization`, $0 Base ETH needed), **Boundless Tempo USDC.e** (locally ABI-encoded TIP-20 transfer paying gas in `USDC.e`), and **zkAPI Ethereum ETH** (Tor-isolated deposit-address handoff into `payer.quoteTransfer`) in 1–5 seconds with zero arbitrary calldata signing, strict fee/chain/profile/network validation, and a persistent `0600` status journal.
- **Smart Private Router with Runtime Failover**: Upgraded `SmartPrivateRouter` with `SmartRouterHealthTracker` cooldowns on `429` rate limits, `5xx` outages, and depleted balances, strictly enforcing `SecurityProfile` (`Local Mac only` and `zkAPI only` never cross boundaries), with an opt-in **Smart Private Cloud failover** switch in **Settings → Connected Apps**.
- **Global & Per-App Monthly Spend Caps**: Extended `SpendPolicy`, `SpendLedger`, `AgentAppPolicy`, and Connected Apps UI with calendar-month spending caps and live `"This month"` spend tracking persisting across restarts and history clears.

### Verifiable Privacy, Trust & Proofs Drawer & Proactive Expiry Alerts
- **Trust & Proofs Drawer (`TrustProofsView.swift`)**: Accessible from **Settings → General → Status** to inspect live NEAR AI Intel TDX + NVIDIA GPU enclave attestations, negotiated hybrid post-quantum TLS sessions, live binary SHA-256 / Apple `CDHash` / ML-DSA-65 pins, and formal verification posture (5 Everystate TLA+ state machines + 6 OpenShell Z3 SMT guest containment proofs with honest bounded-model scope notes).
- **Tamper-Evident Redacted Cloud Audit Receipt Exporter (`CloudReceiptBundle.swift`)**: Export SHA-256 fingerprinted `0600` JSON audit bundles from Trust & Proofs or individual **What Cloak sent** sheets — structurally omitting raw PII originals, secrets, and plaintext prompts.
- **Proactive zkAPI 30-Day Expiry Alerts**: Added a final 24-hour urgent reminder (`10d`, `5d`, `2d`, `24h`) plus live macOS notification authorization status and one-click **Enable Alerts** / **Test Alert** controls in `VWallet` and `TrustProofsSheet`.

### macOS System Services, Local Folder RAG & Shortcuts Intents
- **macOS `NSServices` (`CloakServicesProvider.swift`)**: Added system-wide right-click → Services actions (**Ask Cloak Privately**, **Scrub Secrets with Cloak**, **Rewrite Privately with Cloak**).
- **Persistent Local Folder RAG (`LocalFolderRAGIndex.swift`)**: Added owner-only SQLite FTS5 + `NLEmbedding` hybrid local search with exact line/page citations, automatic exclusion of dotfiles/keys/`.env`, and a Quick Bar **Search Folders** toggle.
- **5 New App Intents (`CloakIntents.swift`)**: Added `ScrubSecretsIntent`, `SwitchSecurityProfileIntent`, `OpenQuickBarIntent`, `UnloadLocalModelsIntent`, and `OpenVoiceNotesIntent`.

### Offline Voice Notes & Darkbloom Local Coding-Agent Handoff
- **100% Offline Voice Notes (`VoiceNotesStore.swift`, `VoiceNotesView.swift`)**: Live mic dictation and local audio/video transcription via Apple `SpeechAnalyzer` plus local Apple Silicon summarization and action-item extraction (including a fix ensuring live dictation accumulates phrases instead of clearing on update).
- **Darkbloom Local Coexistence (`DarkbloomHandoff.swift`)**: Sub-second handoff routing local CloakDoor coding-agent traffic straight to Darkbloom's `--me-first` loopback endpoint with zero duplicate model RAM, and automatic memory-ceiling yield/resume when a heavy built-in worker runs.

## v0.5.6 (Beta) — 2026-11-30

### Tiny-Download & UX Polish
- **Live inline runtime-pack download progress & cancel**: Added real-time MB progress bars, SHA-256 verification labels, and 1-click Cancel for on-demand `vmlx` and `linux_vm` downloads across `MenuPanel`, `StartupProgressView`, and `ChatView` (`LocalBusy`), and wired `Supervisor.shutDown()` to cancel active `linux_vm` downloads immediately.
- **Floating Quick Bar local-model fallback & Private Cloud toggle**: Added an inline 1-click **Download Inkling 2 Mini** card when no local model is installed yet, plus a Security-Profile-gated **Local / Private Cloud** toggle (always running 0ms local secret scrubbing before cloud dispatch).
- **Connected Apps 1-click Test & Live AI Traffic deep-link**: Added a 1-click **Test** button next to **Disconnect** on wired coding tools verifying real localhost auth, latency, and Privacy Shield status (`200 OK · XXms · N models · Redaction ON`) at zero cloud cost, and wired clicking any Live AI Traffic row in the menu bar to open that exact request in the inspector.
- **Copy & docs sync**: Standardized the last `"On-this-Mac"` string in Connected Apps to `"Local Mac only"` and synced `README.md` and `CHANGELOG.md`.

## v0.5.5 (Beta) — 2026-11-30

### Tiny Base Download & On-Demand Runtime Packs
- **~86% smaller initial download (25.3 MiB DMG / 76 MB installed, down from 181 MB / 320 MB)**: Split heavy optional runtimes — the Apple Silicon MLX engine (`Cloak-Runtime-vmlx-*.tar.gz`, 22.2 MiB) and Sealed Linux MicroVM (`Cloak-Runtime-linux-vm-*.tar.gz`, 134.0 MiB) — into SHA-256-pinned on-demand runtime packs verified against Cloak's Apple-notarized `manifest.json` (`RuntimePackManager`) and manageable under **Settings → General → Status**.

### First-60-Seconds Onboarding & 5-Tab Settings
- **2-step Welcome to Cloak**: Added hardware capability detection, automatic detection of installed coding tools and local model servers (`LocalToolDetector`), and two direct starting paths.
- **5-tab Settings consolidation**: Collapsed 12 sidebar items into **General**, **Local Models**, **Private Cloud**, **Connected Apps**, and **Darkbloom Earn**.

### "Little Snitch for AI" for Connected Apps
- **Safe, reversible 1-click wiring (`AgentAutoWirer`)**: Wire and cleanly restore `Claude Code`, `OpenCode`, `Goose`, `Codex`, `Grok Build`, and `Cursor` with scoped Cloak API keys and automatic config backups.
- **Live AI Traffic feed in Menu Bar**: Shows live sender, destination, PII redaction counts, blocked secrets, and per-request spend directly inside `MenuPanel`.
- **Interactive Liquid Glass Privacy Tripwire HUD (`PrivacyTripwireHUD`)**: Non-activating floating alert when a connected app attempts to send credentials or secrets (`Block`, `Scrub & Send`, or `Reroute Local` — blocking automatically on timeout).

### Anywhere Floating Quick Bar & Opt-In Clipboard Secret Guard
- **640pt Spotlight-style Liquid Glass Quick Bar (`QuickPrompt`)**: Opt-in clipboard attachment, inline 100% offline `SpeechAnalyzer` dictation (`LocalVoice`), instant 0ms local secret scrubbing, streaming local replies, and `⇧Return` to Chat.
- **Opt-in Clipboard Secret Guard (`ClipboardSecretGuard`)**: Strictly off by default; detects pasted credentials locally and offers 1-click scrubbing without ever reading clipboard contents silently.

### RAM & Disk Hygiene
- **Zero-copy APFS weight reuse (`LocalWeightCacheReuse`)**: Verifies SHA-256 and imports matching model weights via `clonefile(2)` from HuggingFace, LM Studio, Ollama, and Darkbloom local caches without duplicating disk space.
- **Live RAM pill, 1-click Unload & memory-pressure auto-unload**: Shows resident local-model RAM in the menu bar with 1-click **Unload** and automatically releases loaded local weights under macOS kernel `DispatchSourceMemoryPressure`.

### Unified Private Balance & Darkbloom Fix
- **Unified Private Balance Overview (`UnifiedBalanceSummary` / `UnifiedBalanceCard`)**: Exact integer micro-USD balance aggregation across Boundless, Venice, and Arc in **Funds → Overview** and **Settings → Private Cloud → Wallets**, keeping zkAPI ETH and NEAR AI API keys distinctly labeled alongside equal alphabetical per-provider rails.
- **Darkbloom v0.10.19 Status fix**: Fixed **Status** staying stuck on `Loading` for Darkbloom on-demand routable models (`serving: true, loaded: false, registration: "routable"`).

## v0.5.4 (Beta) — 2026-11-30

### Security Profile & Onboarding Polish
- **Renamed `"On this Mac only"` → `"Local Mac only"`**: Updated the local-only security profile label across **Settings → General**, **Welcome to Cloak**, **Private Cloud**, **Wallets**, **Darkbloom Earn**, **Chat**, and CloakDoor refusal messages.
- **Clearer disabled-profile wording**: Standardized blocked-feature notices to `"disabled with the 'Local Mac only' security profile."` (and dynamic per profile).
- **Darkbloom Earn gating on Welcome to Cloak**: Renamed the Welcome card from `Serve Inference to Earn` to **Darkbloom Earn**, grayed it out unless **Cloud allowed** is selected, and clarified that offline local models (including any detected `Darkbloom Local` server on `127.0.0.1`) stay available under **Local**.

## v0.5.3 (Beta) — 2026-11-30

### Local Models & Engines
- **Built-in Qwen 3.8 Flash Next — Best Local Coding Model (`64 GB+` & `128 GB+` Macs)**: Added SHA-256-pinned `OsaurusAI/Qwen3.8-Flash-Next-JANG_2L` (70.5 GB download, ~48 GB resident RAM via SSD-streamed 51B PLE n-gram table, `qwen-community-1.0`) for ≥64 GB Macs and `JANGQ-AI/Qwen3.8-Flash-Next-JANG_4M` (103.5 GB download, ~73 GB resident RAM) for ≥128 GB Max/Ultra Macs on `cloak-worker-vmlx` with full vision (`Photos`), Qwen-XML tool calling (`Coding tools`), native MTP speculative decoding, and a prominent **Best local coding model** badge in Settings and Chat.
- **Built-in `nanoattention v0.3.4` Engine (`cloak-worker-nano`) for Inkling 2 Mini**: Added a sandboxed Zig + Metal worker (`nano` v0.3.4, MIT) powering **Inkling 2 Mini (Full Quality + Vision · DFlash 2)** on ≥32 GB Macs (`thinkingmachines/Inkling-2-Mini` native NVFP4 + `incoai/Inkling-2-Mini-DFlash2`) with Single-Sync DFlash 2 (`127–151 tok/s`), native Metal Photos Q&A, persistent KV prefix reuse, CloakDoor tool calling, and Cloak's safe `batch=256` preset.

### Darkbloom Earn
- **Renamed `Serve while idle` → `Darkbloom Earn`**: Updated the Settings sidebar, window title, and header copy (*"Serve inference from your machine and earn."*).
- **Live In-Use vs. Idle Compute & RAM Caps**: Wired live macOS idle sensing (`CGEventSource`), separate **While in use** (`--me-first` / `--me-first-idle` / `--local-endpoint --no-me-first`) and **When idle** compute and RAM limits, and model-selection guidance directly into the Darkbloom Earn controls and runtime.

### Private Cloud Partner Parity
- **Unified `Private Cloud` Settings & `Funds` Navigation**: Replaced the standalone NEAR AI sidebar item with **Private Cloud**, placing **Boundless**, **NEAR AI**, **Venice**, and **zkAPI** as four equal alphabetical tabs across **Settings → Private Cloud**, **Settings → Wallets**, **Funds**, and Chat's **Run on** picker.

### Formal Verification & Offline TLA+ Workbench (`Everystate`)
- **Pi Session-History Isolation & Admission-Time Redaction (`pi-admission` fix)**: Added read-only Pi extension [`reference/wrapper/cloak-session-guard.ts`](reference/wrapper/cloak-session-guard.ts) mounted into `~/.pi/agent/extensions/` by `reference/wrapper/sandbox` and explicitly loaded via `-e` in `guest/runner/main.go`. Deterministically redacts secrets, Cloak box passes, API keys, JWTs, PEM private keys, and emails in `input` and `tool_result` BEFORE Pi writes to `~/.pi/agent/sessions/*.jsonl`, and blocks `read`/`write`/`edit`/`grep`/`find`/`ls`/`bash` and SoL-Pi `then_run` commands from reading `~/.pi`, `models.json`, `sol-pi.json`, `/run/cloak-runner`, or symlink escapes (`tests/test_cloak_session_guard.mjs`). Added 5th TLA+ spec `formal/models/SessionHistoryIsolation.tla` (3 model configs + 3 conformance checks).
- **Local-Only `NVlabs/SoL-Pi` Integration**: Pinned `NVlabs/SoL-Pi@097fad01` (MIT) in `reference/sources.json`, bundled read-only into the guest microVM in `guest/build.sh` and `guest/image/build-initramfs.sh`, and mounted read-only `reference/wrapper/sol-pi.json` (`actionFusion: true`, `observationPack: true`, `evidencePreservingReducer: false`, `onlineContextCompact: false` — zero extra LLM sub-calls; validated by upstream `check-sol-pi-config.mjs`).
- **OpenShell Z3 SMT Policy Containment CI (`openshell-prover`)**: Added 6 Cloak Pi guest containment policies under `formal/policies/` (`cloak-guest-boundary.yaml` + valid candidate + 4 planted-bug candidates covering REST egress bypass, L4 TCP exfil, UID 0 root escalation, and read-only wrapper / `/var/lib/cloak-pay` write attempts) wired into `formal/check.py` (with `--require-prover`).
- **Bounded TLA+ state-machine & trace-conformance suite (`formal/`)**: Added four `everystate@0.4.4`-checked TLA+ specifications modeling Cloak’s core isolation, automatic-blocking, and payment invariants (`ModeIsolation.tla`, `CloakDoorFailClosed.tla`, `ZkApiExpiryGuard.tla`, and `TempoChannel.tla`), verified across 13 model configurations (4 hardened `ok` + 9 planted-bug counterexample configs catching `NoLocalAccessToCloud`, `ModeLockedAfterFirstTurn`, `NoRawFallbackOnRewriterError`, `NeuralPiiFailClosed`, `NoAliasRestoreInToolArgs`, `NoGasShortfallFreeze`, `NoWithdrawWhileTurnActive`, `GracePeriodRespected`, and `NoSpendAfterClose`) and 12 `everystate conform` trace checks. These check bounded model invariants and recorded traces; they do not substitute for an external security audit.
- **Private offline TLA+ workbench in Pi Agent microVM**: Pinned `everystate@0.4.4` (MIT, `sha512`-verified) in `reference/sources.json`, updated `guest/build.sh` and `guest/image/build-initramfs.sh` to bundle the statically-linked `linux-arm64` `everystate` binary at `/usr/local/bin/everystate` (zero JVM, zero extra shared libraries) plus Everystate's `formal-verification` skill at `/usr/local/share/cloak/skills/formal-verification/` inside Pi's read-only `/usr` sandbox, recorded both hashes in `guest-manifest.txt`, and documented attribution in `THIRD_PARTY_NOTICES.md`.

## v0.5.2 (Beta) — 2026-11-30

### UI Polish
- **Chat toolbar `Funds` pill spacing**: Switched `WalletButton` to an `HStack(spacing: 6)` with `.padding(.horizontal, 6)` so the **Funds** Liquid Glass capsule matches the horizontal breathing room of the adjacent **Run on** selector.

## v0.5.1 (Beta) — 2026-11-30

### UI & State Polish (Post-v0.5.0 Visual QA)
- **Default local model consistency**: Updated `Chat.recommendedLocalDownload` to follow `MacHardwareProfile.current.localModelGuidance.recommendedBuiltInID` (filtering out the prompt rewriter), aligning Chat's titlebar pill, Local onboarding card, and Welcome Tour (`16 GB+ Macs`) with **Settings → Local Models** (`Inkling 2 Mini (Fast)` on 16 GB+ Macs; `Qwen 3.5 4B (Fast + Vision)` on 8 GB Macs).
- **`MenuPanel` top-edge clamping**: Clamped `MenuPanelController.position(below:size:)` and `updateHeightPinnedToTop()` against `visible.maxY - 6` in addition to `visible.minY + 8`, preventing the menu bar panel from rendering above the top edge of the display when the status item is overflowed.
- **`Run on` titlebar popover**: Excluded prompt-rewriter models (`rewords`) from **This Mac**, ordered curated task picks (`Everyday`, `Fast & small`, `Coding & tools`) alongside any installed/active local model, and raised popover max height (`620pt`) so `Boundless`, `zkAPI`, and footer links fit without mid-row clipping.
- **Dynamic Beta Wallet Notice version**: Replaced hardcoded `Cloak v0.2` text in `BetaWalletNotice` (**Funds** sheet & **Settings → Wallets**) with the live `CFBundleShortVersionString`.
- **Offline Data slider alignment**: Added `.labelsHidden()` to `OfflineDatasetRow` sliders so macOS grouped `Form` no longer shifts scale sliders right into an indented control column.
- **Darkbloom `Serving` badge guard**: Guarded `DarkbloomMode.isModelServing(_:)` on `isOn` so models stop showing a green `Serving` pill (and `Turn Off first` deletion lock) while Darkbloom is `Stopped`.
- **Local attachment copy**: Updated **Settings → Local Access** footer and Chat's **Attach** tooltip from `image (OCR)` to note local photo vision Q&A/OCR and audio/video transcription.

## v0.5.0 (Beta) — 2026-11-30

### NEAR AI Cloud: E2EE v3, `provider_tee` Response Signatures & Multi-Model TEE Catalog
- **NEAR E2EE protocol v3 (`X-Encryption-Version: 3`)**: Upgraded `guest/near` (`e2ee.rs`, `chat.rs`, `gate.rs`) to E2EE v3 with canonical per-field AEAD AAD (`UTF8("nearai-e2ee-request-v3") || 0x02 || reply_public_key_32B || 0x00 || UTF8(field_label)`) authenticating the per-request reply key and exact field labels across messages, tools, and tool choices, strict rejection of `return_token_ids`/`return_prompt_text`/`prompt_logprobs`, and zero downgrade to v2 on error — verified byte-for-byte against NEAR's official `e2ee-v3.json` vectors.
- **Cryptographic response signature verification (`GET /v1/signature/{id}?signing_algo=ed25519`)**: Added `guest/near/src/signature.rs` verifying Ed25519 signatures over exact encrypted request and uncompressed encrypted response SHA-256 hashes against verified preflight enclave keys (`proof.intel.model_key` for `provider_tee`, `proof.intel.gateway_key` for `gateway`) over gateway-SPKI-pinned connections. Tampered hashes, wrong signer keys, or invalid signatures always stop the reply (`Stop::Reply`); missing/404/`error_code` signatures render honestly as **Signature unavailable** by default or block the reply when **Require response signature** is toggled on in **Settings → NEAR**. Surfaced **Model TEE signed** / **Gateway signed** / **Signature unavailable** pills on answered Chat turns and full key/hash receipts inside **What Cloak sent**.
- **Live Confidential TEE multi-model catalog**: Added Tor-aware `Request::Models` (`GET /v1/models`) in `cloak-near` and strict `owned_by == "nearai"` ready text-chat filtering in `NearModel.parseConfidentialTEEModels` (strictly excluding Incognito third-party models and utility endpoints). Pre-seeded with 6 live-verified models passing existing `reference/near-pins.json` (`Qwen/Qwen3.8-27B`, `z-ai/glm-5.3-flash`, `deepseek-ai/DeepSeek-V4.1-Flash-1017`, `Qwen/Qwen3.6-35B-A3B-FP8`, plus NEAR AI Red `Qwen/Qwen3.8-27B-abliterated` and `deepseek-ai/DeepSeek-V4.1-Flash-1017-abliterated`) with per-model proof caching, quick pills in Chat's **Run on** popover, full model picker in **Settings → NEAR**, conversation-pinned Trace Commons model metadata, and live multi-model `CloakDoor` `/v1/models` + `/v1/chat/completions`.

### Simplified Menu, Cloud Request Inspector & Per-App Connected Apps Control (Packages 1 & 2)
- **Compact activity-accurate menu & independent Connected Apps pause**: Simplified the menu bar around everyday actions (`Quick prompt`, `Open Chat`, `Connected Apps`, `Models / Settings`) with accurate activity status, separating **Pause connected apps** (`Door.setPaused` + `AppSettings.doorPaused`) from the Tor/VM lifecycle so pausing Connected Apps actually stops local and cloud app traffic without misleading status claims.
- **Separated everyday controls & unified cloud request inspection**: Replaced competing mode/profile jargon with **Run on** (This Mac / Cloud groups keeping provider names and protections intact), **Allowed connections** (`On this Mac only` · `zkAPI only` · `Cloud allowed`), and **Response effort** (`Fast` · `Balanced` · `Deep`), plus pre-send **Review cloud request** (exact fingerprint-checked wire payload, replacements, included context, and spending) and immutable post-send **What Cloak sent** receipts.
- **Per-app Connected Apps policies & budgets**: Extended `AgentApp` with per-app route, `allowedAlternatives` (failover only on route unavailability, never across blocked profiles or budget caps), project profile binding, per-app pause (`paused`), per-app daily/per-call spending caps + pending reservations in `SpendLedger`, **What Cloak sent** activity receipts, and a redesigned `AgentsView` setup & management flow.
- **Explicit linked cloud continuation (`Try a cloud model…`)**: Added `CloudContinuationSheet` on Local Chat answers to open a separate linked cloud chat (defaulting to NEAR E2EE v3 when permitted) that copies only the edited question and optional local answer excerpt — never `USER.md`, `MEMORY.md`, approved folders, earlier turns, or attachments — and routes directly into **Review cloud request**.

### Boundless Opt-In Attribution & Integration Watch
- **Opt-in Boundless `User-Agent: Cloak` attribution**: Added an explicit off-by-default **Send `User-Agent: Cloak` to Boundless** toggle in Boundless settings (`WalletSections`), wired across both the macOS host and rebuilt Linux guest VM `cloak-sender` (`attribute_cloak`), transparently noted in **Review cloud request** and **What Cloak sent**, hard-blocked and cleared whenever **Allowed connections** is set to **On this Mac only** or **zkAPI only**, and never sent on zkAPI, NEAR, Venice, or RPC calls.
- **Integration watch**: Deepened `INTEGRATIONS.md` (`near-ai` and `boundless` contracts) and added `scripts/integration_watch.py` for Stage-1 `/llms.txt` and `/sitemap.xml` upstream drift monitoring.

### Built-In Vision Models, Native Local Tool Calling & Model Promotions
- **Built-in `Qwen 3.5 4B (Fast + Vision)` (`3.06 GB`, Apache-2.0, 8 GB+ Macs)**: Promoted `mlx-community/Qwen3.5-4B-MLX-4bit` (`qwen35-4b-vmlx`) as Cloak's pinned **Fast & small** built-in model after passing all 7/7 live M4 Max eval suites (`2.77 s` cold load, `0.19–0.49 s` TTFT, `68.9–71.5 tok/s`, live **Photos Q&A** in `1.85 s`, live **Tool Calling** in `2.62 s`, `0` loops), unlocking 8 GB Macs and 1-click offline Photos Q&A without an external server.
- **Built-in `Qwen 3.8 27B (Coding + Vision)` (`16.08 GB`, Apache-2.0, ≥36 GB Max/Ultra Macs)**: Promoted `lmstudio-community/Qwen3.8-27B-MLX-4bit` (`qwen38-27b-vmlx`) as Cloak's pinned **Coding & tools** flagship after beating `DaisyRose-27B-4bit` on 6 of 8 head-to-head M4 Max metrics (`7/7` PASS, `9.85 s` cold load, `14.1–14.8 tok/s`, `26.89 GB` measured peak unified footprint, **Photos Q&A** `1.42 s`, **Tool Calling** `14.72 s`, `0` loops).
- **Native built-in `CloakDoor` tool calling on `cloak-worker-vmlx`**: Wired OpenAI `tools_json`, `system`/`tool` roles, assistant `tool_calls`, and `Generation.toolCall` parsing across `RewriterKit`, `cloak-worker-vmlx`, `LocalLlama`, `Supervisor`, and `CloakDoor` (with automatic `Anthropic` `tool_use` / `tool_result` translation for Claude Code, OpenCode, and Goose at `$0`), verified end-to-end on `Inkling 2 Mini (Fast)` (`2.60 s`), `Qwen 3.5 4B` (`2.62 s`), and `Qwen 3.8 27B` (`14.72 s`).
- **`cloak-worker-vmlx` polish**: Mapped Cloak's Fast/Balanced/Deep effort levels cleanly to Qwen3.5/3.8 `enable_thinking` + effort-scaled thinking budgets, added `CloakTokenizerLoader` to bridge Hugging Face `Qwen3_5Tokenizer` configs without mutating SHA-256-pinned model directories, and scaled `Memory.cacheLimit` and RAM-only paged KV blocks conservatively across 8 GB, 16 GB, and ≥24 GB Macs.

### Local AI Capabilities & Tested Model Catalog (Phase 1)
- **Offline audio & video audio-track transcription (`SpeechAnalyzer`, 0 MB download)**: Drop or attach `.m4a`, `.mp3`, `.wav`, `.aiff`, `.caf`, `.flac`, `.aac`, `.ogg`, `.opus`, `.mp4`, `.mov`, or `.m4v` files in Local Chat to transcribe speech locally on Apple Silicon with `[MM:SS]` timestamps (extracting audio tracks via `AVAssetReader` for video containers) into an inspectable transcript popover for local Q&A and summarization. Explicitly separates transcription from translation and speaker diarization.
- **Structured document & scanned table reading (`RecognizeDocumentsRequest`, 0 MB)**: Upgraded `LocalContext` PDF and document-image extraction to preserve explicit `--- Page X of Y ---` references, Markdown tables, paragraphs, and lists directly on Apple Silicon (with scanned-page OCR scaling tuned for accurate numeric tables), accessible via clickable draft/sent attachment preview popovers with one-click copy.
- **End-to-end local photo / visual Q&A path**: Removed the `imageNoText` rejection on non-text photos; retained bounded JPEG visual payloads (`≤ 1600 px`, `≤ 1.5 MB`) across `LocalAttachment`, `LocalMessage`, `RewriterKit` (`8 MiB` `.conversation` frames while keeping `.request` rewrite frames capped at `1 MiB`), and loopback multimodal OpenAI `image_url` payloads; linked `MLXVLM` into `cloak-worker-vmlx` on pinned `vmlx-swift` (`52fdb628`) with automatic `VLMModelFactory` / `LLMModelFactory` routing; and added honest warnings when attaching pure photos to text-only models.
- **Role-based Tested Model Catalog & Batch #1 qualification harness**: Replaced filename sorting for built-ins in **Settings → Local Models** with a **Choose by Task** layout (**Everyday**, **Fast & small**, **Coding & tools**, plus collapsed **More models & Evaluation Catalog…** covering `Inkling 2 Mini`, `Prime`, `Aion 2.3B`, `Bonsai 2.5 27B`, `Qwen3.6-35B-A3B`, `Qwen3.8-27B`, `DaisyRose-27B`, `Qwen3.8 Super-Adapter`, `Unbound`, `Inkling EXL3` experimental, and `Kolibri 1.1`), right-sized by Apple Silicon generation, bandwidth tier (`Base`/`Pro`/`Max`/`Ultra`), and RAM, separating **Download size**, **Working RAM**, and **Tested context**, gating `Photos` and `Coding tools` capability pills strictly on end-to-end verification, and adding a reproducible 5-suite local evaluation harness (`scripts/eval_local_batch1.py`).

## v0.4.0 (Beta) — 2026-11-29

### Strict Blocking Privacy, Spend Guardrail & Local Only Hardening
- **Neural PII block-on-error default + explicit degraded mode**: `NeuralPIIManager.detectSpans` and `PrivacyShield.protectRequestJSONWithPolicy` now distinguish model-unloaded and inference errors (`NeuralDetectionError`) from "nothing sensitive found." When Neural PII is enabled for cloud sends, inspection failures block transmission by default (`NeuralPIIFailurePolicy.block` → HTTP `503 neural_pii_unavailable` in `CloakDoor`, `.neuralPIIBlocked` stop in Chat, atomic `RedactionMap` rollback), with an explicit policy / per-turn opt-in for **Degraded (regex-only)** mode visibly marked in Chat (`Degraded · regex-only`), Connected Apps Activity, Diagnostic Reports, and HTTP response header `X-Cloak-Privacy-Mode: degraded-regex-only`. Local-only routes never block on cloud neural PII availability.
- **Corrupt `SpendLedger` quarantine & recovery**: Unreadable or malformed `spend-receipts.json` files are never silently reset into a fresh daily allowance. `SpendLedger` atomically quarantines the raw unreadable bytes into a `0o600` `.corrupt-<timestamp>-<id>.json` backup, leaves the original file untouched until explicit recovery, sets remaining daily allowance to `$0`, rejects paid authorizations (`SpendRejection.ledgerCorrupted` → HTTP `503 spend_ledger_corrupted`), and exposes explicit **Reveal Backup** and **Reset Ledger & Resume** controls in **Settings → Connected Apps** (`acknowledgeAndResetCorruptLedger` with optional carry-forward spend floor).
- **Authoritative `Local Only` supervisor gate**: Added `Supervisor.allowStart` and `Refusal.localOnly` wired to `AppSettings.standard.securityProfile.allowsAnyCloud`, enforcing `Local Only` across `cloak start`/`resume` CLI, AppleScript `StartCommand`, widgets, auto-start, and every UI button.

### Post-Math Strict TLS Guard & CLI Diagnostics
- Added opt-in `require_pq` enforcement to `cloak-near` (`check_with_policy`, `ask_with_policy`, `send_with_policy`, and `Near.swift` `requirePostQuantumTLS: Bool = false` across `check`, `ask`, and `complete`) that stops before sending a single prompt byte or API key if the gateway negotiates classical key exchange instead of hybrid ML-KEM (`X25519MLKEM768`), verified offline against both hybrid ML-KEM and classical-only X25519 stand-in TLS servers.
- Added `cloak crypto-status [--json]` CLI subcommand reporting live native macOS CryptoKit FIPS 204 `ML-DSA-65` availability, pinned release key SHA-256 status, `cloak-near` hybrid PQ TLS provider posture, and zero-telemetry posture.

### Universal Privacy Shield & On-Device Neural PII
- **All 4 Cloak Chat cloud rails + Connected Apps + Local Agent Box**: Extended `PrivacyShield` (`ChatPrivacyProtector` + `RedactionMap` + `StreamingUnscrubber`) across Cloak Chat (`NEAR`, `Venice`, `Boundless`, `zkAPI`), Connected Apps (`CloakDoor`), and the built-in Guest Agent Box, with an Active Guarantees indicator, per-turn `"Shielded · N"` pill, and automatic `.secretBlocked` pre-send banner.
- **On-device Neural PII Detector (`NewmeanPII`)**: Added opt-in local ONNX/CoreML neural PII detection (`12.1 MB`, SHA-256 verified) behind Privacy Shield for names, organizations, addresses, phone numbers, DOBs, and financial identifiers, keeping all rehydration strictly in-memory on this Mac.
- **Hot-path performance rewrite (up to `555×` / `22,700×` faster)**: Replaced regex-heavy `detectSecrets`, `RedactionMap.mask`, and `RedactionMap.restore` loops with zero-allocation NEON `memchr`/`memmem` pre-checks, single-pass cached combined regexes, single-pass UTF-8 alias restoration, and `O(1)`-per-chunk incremental `StreamingUnscrubber` (`0.232 s` total Release `-O` benchmark wall time vs `26.28 s` baseline).

### Live Arc (`chainID: 5042`) & Circle CCTP V2 / Gateway Execution
- **Self-custodial Arc Mainnet wallet & Circle rails**: Added an isolated Keychain Arc wallet (`chainID: 5042`, USDC gas) in `cloak-sender` (`guest/sender/src/arc.rs`) with live Arc RPC status/transfers, Circle Gateway `/v1/estimate?enableForwarder=true` live fee quoting, EIP-712 `BurnIntent` transfers, `/v1/transfer/{id}` settlement status polling, CCTP V2 `TokenMessengerV2` / `MessageTransmitterV2` bridging (`Arc ↔ Base`), crash-safe owner-only `ArcBridgeJournal` multi-pending burn recovery, and hard gas-reserve (`$0.01`) & fee-ceiling (`$50`) guards.

### Encrypted Portable Wallet Recovery & Hardware Diagnostics
- **Encrypted Wallet Recovery (`.cloakvault`)**: Added portable password-encrypted backup & restore (`PBKDF2-HMAC-SHA512` 600k rounds + `ChaChaPoly` AEAD, `memset_s` zeroization, owner-only `0o600` atomic writes) in **Settings → Wallets** and the **Funds** footer.
- **M-series hardware right-sizing & v0.4 diagnostic posture**: Added `MacHardwareProfile` (`M5` / `M5 Max` → `Inkling 2 Small` recommendation) and a redacted `[Hardware & v0.4 Posture]` section in **Redacted Diagnostic Reports**.

### High-Assurance Security, Fund-Safety & Property-Test Hardening
- **Privacy & TEE hardening**: Pinned `cloak-near` to TLS 1.3 only (preventing TLS 1.2 downgrade from dropping hybrid PQ `X25519MLKEM768`), added clock-rollback protection and strict nested allowlists in `guest/near/src/chat.rs`, closed GoJSON-vs-Foundation JSON parser differentials strictly in `PrivacyShield`, blocked zero-width Unicode/quoted-JSON/YAML/BIP-39/PGP/Bearer secret smuggling, re-masked multi-turn `reasoning_content`/`reasoning`, and closed `SecurityProfile` clearnet/guest-box bypasses.
- **Fund-safety & file-permission hardening**: Eliminated the Venice double-top-up bypass on post-send HTTP timeouts, promoted stale persisted `.reserved` `SpendLedger` entries to `.ambiguous` (blocking unsafe replays) on crash recovery, validated non-zero EVM addresses, chain IDs, and x402 timeouts across Swift & Rust, eliminated all six `0o644` atomic-write TOCTOU permission windows via `Places.writeOwnerOnlyAtomically`, and scrubbed extended secret/header classes from `SessionLog` & `DiagnosticReport`.
- **Permanent property, failure-mode & benchmark suites**: Added deterministic seeded property tests and strict blocking regression suites across Rust (`guest/sender` `28/28`, `guest/near` `37/37`) and Swift (`InvariantAndBenchmarkTests`, `PrivacyShieldTests`, `V03Tests`, `140/140` total Swift tests passing).

## v0.3.1 (Beta) — 2026-11-28

### UI & Reliability Fixes
- **Settings → Wallets layout fix:** Bounded `WalletTermsGateView` and `SettingsView`'s `NavigationSplitView` (`NSHostingController.sizingOptions = []`) so opening **Settings → Wallets** before accepting Wallet Terms never inflates the split view off-screen or blanks the sidebar.
- **Settings sidebar & General polish:** Moved `.navigationSplitViewColumnWidth(min: 200, ideal: 215, max: 260)` outside `.toolbar(...)` with `.navigationSplitViewStyle(.balanced)` so sidebar titles no longer truncate on macOS 27, and added a dedicated **Software Updates** section header in **Settings → General**.
- **Smart Private Router & NEAR guarantees:** `SmartPrivateBar` in Chat now only highlights a preset when its target matches the active mode (avoiding a contradictory `Fast Private → NEAR TEE` banner in Token Inference and zkAPI), and NEAR AI Gateway's **Active Guarantees** now displays hardware TEE verification even before the first send.
- **Credits layout:** Shortened `NEAR AI & Dstack` so all four inline links fit cleanly without ellipsis truncation.

## v0.3.0 (Beta) — 2026-11-27 (`0.3.0-310`)

### Security Profiles (3-Tier Posture Enforcement)
- Added a master **Security Profile** selector in **Settings → General** enforced across Chat, Connected Apps (`CloakDoor`), Wallets, Tor/VM controls, Menu Bar, Keyboard Shortcuts, Widgets, and Inference Serving:
  - **Local Only + Downloads** — permits local inference, loopback `127.0.0.1` servers, Local Access, Local Voice, Saved Project Profiles, `CloakDoor` on `Local ($0)`, Darkbloom `Local Only`, and explicit model/offline-data downloads; hard-blocks all cloud chat modes, cloud `CloakDoor` rails (HTTP `403 security_profile_blocked`), cloud wallets/RPCs, Tor/VM startup, and account-linked Network Inference Serving.
  - **Anon Private Cloud** — allows Local AI + **zkAPI Anon Inference** only, with **Tor**, **Cover Traffic**, and **Local Prompt Rewriting** locked **ON**; blocks account-keyed NEAR, linkable single-wallet Venice & Boundless rails, direct non-Tor cloud sends, and account-linked Network Inference Serving.
  - **Private Cloud AI** *(default)* — enables all 4 chat modes, Smart Private Router, all 5 `CloakDoor` rails, wallets, and Darkbloom `Network + Local` serving.

### Connected Apps (`CloakDoor`) Expansion
- **Anthropic Messages API support** — added `POST /v1/messages`, `POST /v1/messages/count_tokens`, `?beta=true`, `x-api-key`, `Transfer-Encoding: chunked`, `<system-reminder>` routing, SSE streaming, tool calls, and Claude alias remapping (verified end-to-end against `claude` CLI `2.1.330`).
- **All 5 billing/routing rails** — Connected Apps now routes through **Local ($0)**, **NEAR AI Gateway (TEE + E2EE v2)**, **Venice AI (Base USDC / API key)**, **Boundless (Tempo USDC.e MPP)**, and **zkAPI Anon Inference (Tor + one-time ZK keys)**; non-VM rails (`Local`, direct `NEAR`, direct `Venice`) open `CloakDoor` immediately without starting the Linux VM.
- **Privacy Shield (`PrivacyShield`)** — deterministic `< 2 ms` pre-send Secret Tripwire (hard-blocks leaked API keys, PEM keys, JWTs, wallet private keys, and `.env` secrets before payment or transport) plus an in-memory Reversible Alias Map (`RedactionMap` + chunk-boundary-safe `StreamingUnscrubber`) for custom Private Terms, ETH addresses, ENS names, `/Users/...` paths, emails, and non-loopback IPs (restores assistant prose only; never rehydrates secrets or model-generated `tool_calls` arguments).
- **Deterministic Spend Guardrails** — local `SpendLedger` with configurable per-request and daily USD caps plus receipt tracking.
- **1-click setup & diagnostics** — added tailored copyable presets for **Claude Code**, **OpenCode**, and **Goose**, plus a 1-click **Test Connection** loopback probe.

### Saved Project Profiles *(free in beta)*
- Added **Saved Project Profiles** (`Settings → Projects` + 1-click switcher in Chat's sidebar) to isolate each client or codebase across approved Local folders, Privacy Shield private terms, preferred route, Connected Apps model override, and local-only project notes.

### Local AI & Local Voice
- **RAM-only paged KV prefix caching** and **`Fast` / `Balanced` / `Deep` reasoning effort** for `vmlx-swift` (`Inkling 2 Mini` pinned at `52fdb628` for ~74 tok/s and ~5.6 GB RSS on M4 Max).
- **Loopback Local Server Discovery** — strictly `127.0.0.1`-only auto-discovery (ranked by recency + quality) for **Splash** (`:8000`), **TensorFold** (`:8080`), **mlx-serve** (`:11234`), **LM Studio** (`:1234`), **Ollama** (`:11434`), and **Darkbloom Local**, reusable across both Local Chat and Connected Apps with zero duplicate weight downloads.
- **On-device Local Voice** — native macOS 26 `SpeechAnalyzer` / `SpeechTranscriber` dictation and local speech synthesis.

### Private Cloud UX & Payments
- **Smart Private Router** — pick `Fast`, `Coding`, or `Deep Reasoning` in Private Cloud AI mode to route cleanly across ready rails without silent fallback.
- **Self-custodial onramp** — added Stripe Link / Apple Pay funding links alongside direct crypto transfers for Base `USDC` and Ethereum `ETH`.
- **4-network payment manifest** — documented and unit-tested `Ethereum`, `Base`, `Tempo`, and upcoming `Arc` (`chainID: 5042`, 18/6-decimal USDC conversion & deduplication) inside `PaymentNetworks`.

### Inference Serving (Darkbloom)
- Added **Mac Guardrails (QoS)** (auto-pause on battery, high thermal pressure, or configurable Quiet Hours), a live unified-memory RAM budget meter, **Earn-to-Spend** prompt offset display, and a pluggable Serving Networks catalog (`Darkbloom` active; `Antseed` and `Gonka` evaluating).

---

## Unreleased

- On Mac, the toolbar now refreshes after a Shortcut starts or pauses connected apps or changes cover traffic.
- When offline media search stops on Windows Server, Cloak suggests searching indexed text in Library or opening the collection on Windows 11.
- Settings now reads startup registration on Windows and Linux. The expiry test alert reports blocked notifications without changing receipts.
- Apps shows requests and permission decisions together. Phone Companion asks before clearing a staged Guardian backup.
- Translate a note with a running local model, keep the original, and open the model overrides file from Local.
- On Mac, Quick Bar toggles on repeat. Unload Local Models now stops the active managed model and prompt rewriter.


- **Local negotiated-crypto session log (zero telemetry)**: Capture actual negotiated TLS metadata (`tls_protocol`, `tls_cipher_suite`, `tls_key_exchange`) directly from `rustls::ClientConnection` in `guest/near` (`cloak-near`), emit on `ProofLine`, decode into `NearProof`, display hybrid PQ (`X25519MLKEM768`) vs. classical ECC transport live in NEAR Gateway Insights and chat proof tooltips, and support local-only inclusion in Redacted Diagnostic Reports.
- **Hybrid post-quantum TLS (`X25519MLKEM768`) in `cloak-near` and ML-DSA-65 release verification**: Switched `guest/near` (`cloak-near`) from `ring` to `aws-lc-rs` with `X25519MLKEM768` promoted to first preference in TLS 1.3 key exchange while retaining classical fallback groups. Added native Apple `CryptoKit` FIPS 204 `ML-DSA-65` release co-signature verification (`CloakControl.PostQuantumReleaseSignature`), `cloak verify-release` CLI subcommand, Keychain-backed `app/pq-release-sign.swift` signing helper, `app/build.sh` / `app/release.sh` / `app/publish.sh` release pipeline hooks, and **Settings → Status** ML-DSA-65 key fingerprint display.
- **Dead-simple onboarding, plain-English modes, and auto-start**: First launch now opens directly into **Local** mode with an inline onboarding card (`Download Recommended Local Model (<size>)`, auto-recommending fast 10.2 GB Inkling 2 Mini JANGH2 on 16 GB+ Macs when `cloak-worker-vmlx` is bundled, or RAM-tiered GGUF models) featuring inline progress and a 0.5-second interactive hover popover linking straight to the pinned HuggingFace repository. Modes are renamed to **Local**, **Private Cloud (NEAR)**, **Pay-Per-Prompt**, and **Paranoid (V)** with plain-English "Why crypto?" tooltips; pressing Send/Run while paused in Tor/V/Pay-Per-Prompt modes auto-starts Cloak inline; fixed Tor/zkAPI indicators are flat non-clickable status badges; **Connected Apps** (`cable.connector`, with a direct Funds shortcut) now lives cleanly inside Settings; Darkbloom is renamed **Inference Serving** in the menu bar and window title with official Darkbloom + Eigen Labs vector branding, an automatic **Update** button for older runtimes, and bulleted popover notes.
- **Unified Funds sheet, Venice default provider & Card / Apple Pay on-ramp**: Pay-Per-Prompt now defaults to **Venice (Base USDC)** with a dedicated Keychain wallet separate from Boundless/Tempo (`sh.regents.cloak.venice-wallet`), streaming answers, tolerant model-list decoding, and concurrent `cloak-sender` vsock connections. A single **Funds** sheet (hidden in Local mode) combines Pay-Per-Prompt, Paranoid (V), and Private Cloud (NEAR), preserves form inputs across review cancellation, and includes a non-custodial **Card / Apple Pay** checkout sheet for Base USDC and Ethereum ETH. Paranoid (V) deposits default to `$5`/`$10`/`$20` quick picks with live `TimelineView` expiry badges, macOS notifications at days 20/25/28, and an opt-in 3-day auto-withdraw toggle.
- **Simplified Settings**: General now holds ~5 everyday controls with a single 3-way **Prompt rewriting** picker (*Review before sending* / *Automatic* / *Off*); Cover traffic (also removed from Chat's toolbar), Free memory (15-minute default), NEAR hardware check freshness, Quick prompt shortcut, Connected Apps port, and Show all Venice tiers live in Advanced.
- **Dual Local Engines (`cloak-worker-vmlx` + `llama.cpp b12633`) & 44 MB Unfiltered LoRA**: Added a pure-Swift, zero-Python `cloak-worker-vmlx` worker (`osaurus-ai/vmlx-swift`, MIT) speaking Cloak's exact framed `WorkerChannel` protocol to run pinned `OsaurusAI/Inkling-2-Mini-JANGH2` (`10.2 GB`) at **~57–64 tok/s** and `~10.3 GiB` peak RAM on **16 GB+ Macs**. Bumped `llama-worker` to `llama.cpp b12633` (including merged `inkling2_loop` + PR `#32704` NVFP4 loop-pass scale fix), added RAM-tiered Unsloth `UD-Q3_K_XL` (`13.6 GB`) and Xylolabs Native `NVFP4-Q8_0` (`17.6 GB`) GGUFs, added an opt-in **Unfiltered (Uncensored)** toggle backed by AtomicChat's pinned 44 MB GGUF LoRA (`--lora`), bounded rewrite KV caches with static system-prompt prefix reuse, added mid-chunk `abort_callback`, added `Relay.restNow()` VRAM coordination on 16–24 GB Macs, and wired live `P`-frame answer streaming with a separate 8,192-token thinking budget (`422` thinking-limit stop).
- **Reliability, security, and Darkbloom monitoring**: Hardened `PayQueue` cancellation/error precedence, `DepositStore` compare-and-forget, `ConversationStore` sibling-file Keychain guard, `Door` per-app rewrite serialization & coalesced disk writes, `torport` half-close propagation, guest `RequireAPIKey` + per-conversation `torsocks` credentials + clean payment disk unmount, `.DS_Store` immunity and 1-click `Repair Model`, off-`@MainActor` VM boot preparation and memory polling, Darkbloom live monitor metrics and lifecycle fixes, plus fast pure-Swift `StateMachineTests`.
- The words every wallet uses. V's wallet says Balance, not On hand, and
  Transfer…, not Send Out…; a transfer takes an amount in ETH (Max for
  all of it, less the fee) and its review no longer counts down, asking
  to Update Fee only once the quote is 30 seconds old. Both wallets show
  Network and Asset, a transfer on its way is Pending, a press the
  balance can't cover says Insufficient balance, and what the service
  turns away is Declined. In Agents an app gets an API Key and the Base
  URL, the names the app itself asks for, where Cloak said Pass and
  Address, and an app that went away is Disconnected. In Settings,
  NEAR's Freshness is Hardware check and Help's Copy Words is Copy
  Prompt; a NEAR key turned down is Invalid key, and too many requests
  is Rate limited.
- Both wallets say what alone may be sent to their address, under the
  address and under its QR code: only ETH on Ethereum Mainnet for V's,
  only USDC.e on Tempo for Token Inference's. Cloak can't return anything
  else sent there.
- V's model list shows prices the way people know them: each model with
  its price for a million tokens, in and out, as Token Inference's list
  does. Before, each said "up to $1.00 a request", which is what is set
  aside while a request is out, not what it costs; that figure is now in
  the row's tooltip, for the picked model. The payer reads the prices in
  the guest, over Tor, from the same public list it reads the models'
  names from.
- Switching Cover does something at once. Switched while Cloak is
  running, from Chat's toolbar or Settings, Cloak restarts by itself with
  the new setting: the menu says Restarting, then Starting, with no stop
  at Paused. It waits while anything a restart would cut is under way (a
  message being reworded, sent or answered, an agent's task, a request
  from an app, a wallet press or money on its way), holds nothing back
  meanwhile, and says so beside the switch while it waits. Switched back
  first, nothing restarts. Before, a switch changed nothing until Pause,
  then Start. Restore Defaults says when it will restart Cloak for this.
- VoiceOver can switch Settings' switches. It read each one out and its
  press did nothing; the way the rows hid a switch's label had taken the
  press away. They look as before.
- A new port is used as soon as it is saved: the door moves to it and
  requests under way are not cut. Before, it waited for the next Start.
- Settings and Details read what can change outside them (the login
  item, the update setting, model files and free space) only when their
  own window comes back, not each time any note or other window of
  Cloak's opens or closes.
- Settings has four panes, not six. The quick prompt's shortcut and the
  port (the pane that was called Door) are now rows at the top of
  Advanced, under Shortcut and Agents, and each one's note says what it
  is for. Change Port… in Agents opens Advanced. Settings no longer says
  "door" anywhere but in the log's own lines.
- Tooltips have room round their words. macOS draws its own with the
  words hard against the border and gives no way to change that, so
  every tooltip in the app (56 in its windows, two in the menu) is now
  Cloak's own: the same words at the same size, with 10 points of room
  each side and 7 above and below. It comes up under a pointer that has
  been on a button for a second and is still, at once after another one,
  never under a pointer passing over or in a window behind another
  app's, and goes on any click, key or scroll. An info mark has none,
  since resting on it opens its note. Its first form, in build 268 for
  nine minutes, flickered and then ended the app on short words (a
  hosted SwiftUI box that never stopped resizing its panel); the box is
  now drawn and measured by hand.
- The door stops working for an app that has gone. While a request is
  read, checked and reworded its connection is watched; an app that
  leaves before the request is handed on to be paid ends it there, with
  nothing more reworded, sent or paid, and Agents lists it as Left. One
  already handed on runs to its answer, since cutting it then could still
  be charged, and is listed as Left, paid for. One money check added, for
  both ways of paying (41 pass).
- Agents says what stopped and carries the way on. Its status line has
  Start while Cloak isn't running, and, when the door can't open, the
  door's own named reason with Try Again (and Change Port… while another
  app holds the port). Adding an app always shows the pass it made, once.
  An open request follows the door's list. A task that couldn't reach
  Cloak has Agents… on its card. Opening the saved chats again runs one
  try at a time, with a spinner, and says when it failed again.
- Settings rows say what stopped and carry the way on. The NEAR key's
  row is one stage: a check that fails says "Couldn't check" with Try
  Again, a save that fails keeps what was typed and says so, a remove
  that fails keeps the key shown as saved, and Replace has Cancel; the
  Wallet's own check keeps its stop in the Wallet. A model's row shows
  when its download waits for the network or for its next try. The
  shortcut recorder takes only keys typed into it, and a choice macOS
  refuses says which shortcut still works. Launch at login says when
  macOS wants approval or refused, with Open Login Items. Restore
  Defaults leaves V's model, which the Wallet chooses. Every Copy shows a
  checkmark for a second and a half; Copy Log shows only once there is a
  log.
- Chat and the menu keep each stage with its own chat and its own press.
  A message's rewording belongs to the chat it was asked in: its result,
  its stop and its text given back no longer land in whichever chat is
  showing, and another chat can be written in meanwhile ("Another chat
  is rewording." with Cancel where a second rewording would wait).
  Whether a reworded message sends by itself is settled at the press, so
  ticking Never reword or Review while it rewords no longer sends it
  unasked. A send's stop stays with its own message; a NEAR message that
  may have left before the stop says "May have been sent". New Chat
  works whenever Chat is open. A task's card appears at the press, before
  the model is read. One rule (`Fix`) gives the menu, Details, Chat and
  the Wallet the same way on for a start that stopped: Start Again where
  it can work, Download Model… while the model's files are missing, Show
  in Finder when they have changed, none where Cloak can do nothing; the
  menu's Start is off where it is certain to stop again. After the
  model's download finishes the line says "The model has downloaded."
  beside Start Again, not "The model isn't installed." Three task checks
  added (40 pass).
- V's wallet says the truth about each press and each read. A press
  that stopped is one value with what it asked, so an approve's stop no
  longer reads "Nothing was sent." because a quote was pressed after it.
  A read that stops says why with Try Again and stays until a read works
  (no spinner for good after a first read fails); Refresh, and every
  other call to read, reads now, cutting the 10 second wait short; a read
  begun before an approve's answer no longer lands over it. Return in
  the Amount box does only what Deposit would; its red line goes as the
  text changes; the model list's failed read says so with Try Again; a
  failed wallet still shows its address and Send Out…; Withdraw pressed
  before the deposit was read stops as "Not read" with Try Again. Three
  payer checks added (37 pass).
- `docs/state-machines.md` has a new section 11: every place in the app
  where a stage is still read off several fields, the menu, each window
  and the two unmerged branches included, with the faults traced in
  each. Section 9 is corrected where the run had moved on: the guest
  stays up through Running, the payment disk is a step of Preparing, and
  which commands are refused where. No code changes.
- A place that says what is missing now carries the way on, after Sean's
  first try of V's wallet on 21 November. A wallet opened while Cloak is
  not running leads with Cloak's state and Start (Download Model… while
  the model is missing, a spinner while it starts), and reads itself as
  soon as Cloak runs; Refresh, Create, Close and Withdraw are not shown
  where they could do nothing. In a chat, "Create a wallet to send",
  "Add funds to send" and "Deposit closed" come with Wallet…, a stopped
  request the wallet fixes (no funds, a model that can't be used) with
  Wallet…, "Add your NEAR key to send" and a key NEAR refused with
  Settings…, and a NEAR chat that needs Tor with Start. Settings' Copy
  Commands shows only once there are commands to copy.
- V's quote shows where the press was made: Deposit's in place of the
  amount, Withdraw's and Send Out's in place of their buttons. It used
  to open as a section at the top of the sheet, out of sight of someone
  scrolled down to Deposit, so the press looked dead. While a quote
  holds, the sheet reads the chain every 10 seconds, so ETH arriving at
  the address turns the quote's button on without Refresh. While the
  address holds no ETH, Deposit's section says a deposit is paid in ETH
  from the address above and that Deposit shows how much.
- A wallet request that got no answer no longer says "The request may
  have been paid for": a read or a quote says nothing was sent, and an
  approve says it may have been sent and that the Wallet shows it once
  the chain does.
- Seen rendered from the app's own views, off screen; 34 checks pass.
- Release 0.6.0 prepared: the release number raised and the notes
  written for the friends' build (four kinds of chat and the Modes
  button; V and its deposit; Token Inference as Anon's new name; Local
  Llama while paused and its chosen model; the model as its own
  download; NEAR's token counts). Venice's screens and NEAR trace
  sharing are not in it.
  Built as 0.6.0 (247), then again as 0.6.0 (252) from commit `6ca8f9f`
  with the fixes from Sean's first try of V's wallet: signed, accepted
  by Apple, 151,990,597 bytes, running on his Mac, and held unpublished
  until decision 40 in `docs/plan.md` is settled.
- Rows that end in a round symbol button sit level: the label was a few
  points high and the row taller than its neighbours in NEAR Private
  AI's wallet (Key), Details (Modes), Settings' NEAR key and each
  model's row. The button now overhangs the line of text, as the info
  button always has, through one shared `overhanging()` (Darkbloom's
  window had its own copy, now gone). The baseline change made for the
  Key row on 21 November did nothing and is removed.
- V's deposit amount: the dollar sign sits against the figure typed,
  and the box grows with it, instead of the figure floating at the far
  end of a wide box.
- Both were found and checked by rendering the app's own views off
  screen while the Mac was locked.
- V's deposit Review says its fee and total in dollars too, as "Up to
  0.0126 ETH, about $19.86", at the quote's own rate (the dollars asked
  for over the ETH quoted for them). A real quote on 21 November put the
  fee on a 5 dollar deposit at about four times the deposit, which ETH
  alone does not make plain. A withdrawal and a send name no dollars and
  stay in ETH. Seen rendered from the app's own view, off screen.
- The menu's symbols: macOS 27 hides symbols in menus unless an item
  asks for them, and macOS 26 shows them. Cloak leaves that to the Mac,
  so its menu matches the Mac's own on each.
- Two small things seen on screen: V's wallet headed its first box
  "Address" over a row also named Address, and now heads it "Wallet",
  as Token Inference's does; and in NEAR Private AI's wallet "Key" sits
  level with "Saved" beside it.
- Darkbloom's window is out of every release until its makers allow it
  (decision 36): its menu item, window, `show darkbloom` and all of its
  code are compiled only by `app/build.sh darkbloom`, the build for this
  Mac. `app/build.sh` with nothing after it, which is what
  `app/release.sh` runs, builds the app without any of it, and leaves
  `show darkbloom` out of the AppleScript dictionary it copies in.
- Token Inference shows who it uses: Boundless's mark and Tempo's, drawn
  from each site's own icon, in three places. Under Chat's box while the
  new chat is Token Inference, and beside "USDC.e on Tempo" in its
  wallet, they are a button whose note says how the two are used
  (Boundless runs the model; Cloak pays it for each request in USDC.e on
  Tempo from the wallet on this Mac, with no account at Boundless and no
  key to keep) and links to Boundless's own post about it,
  boundless.network/news/mpp-payments. On the Modes page the marks sit
  at the top of the Token Inference column, with a line and the same
  link under it. The note button takes any mark now, an `info.circle`
  unless another is given.
- Fixed: a deposit, withdrawal or send quote's expiry is read in
  milliseconds, as the payer gives it. The Mac read it as seconds, so a
  quote would never have shown as run out, its countdown would have been
  wrong, and a stale quote would have been sent for approval and refused
  by the payer instead of being quoted again. Found by trying the payer
  against the real chain and service through the real tor with no
  deposit (step 7's first pass, in `docs/plan.md`).
- zkAPI step 6, the guest half: the guest's payer answers the Mac's
  frames, so a V chat's wallet has something real behind it.
  - `C`, a call to a money route: only the sixteen exact method and
    path pairs the Mac uses reach the daemon, with the key and the
    management token added by the payer itself; anything else is
    answered 404 before the daemon sees it. A call never waits for a
    chat request's turn.
  - `V`, a read of the deposit: whether there is a note, whether a
    settlement is unfinished, and the note's number and expiry, and
    nothing else of the companion's. With the chain asked for, every
    value is read at the one block `latest` gave (its number and time,
    the vault's pause, the funding address's balance, the note's status
    and expiry), through the daemon's own route over Tor
    (`guest/pay/zz_cloak_chain.go`). A read that fails answers 502 with
    no part of the deposit.
  - `H`, the hold: a held chat request hears held once and released
    once, just before its key is asked for; one not held hears neither.
    Hanging up during a hold cancels the request with nothing sent or
    spent.
  - Checks: sixteen in `guest/pay/zz_cloak_pay_test.go` against
    stand-ins, run ten times over with the race detector; in the real
    guest, `tests/test_pay_frames.py`, and whole `C` and `V` frames
    from the agent's sandbox in `tests/test_escape_path.py`, which get
    no answer.
  - Not proven: a read while the real companion settles, and the chain
    read against the deployed vault. Both wait for step 7.
- A reading, with nothing built: `docs/near-share.md` sets out how
  NEAR's trace sharing admits a chat on a NEAR AI receipt, from the
  commons' public source. An app other than NEAR's Gateway can
  complete it as the source reads. It needs two choices first
  (decisions 38 and 39 in `docs/plan.md`): the shared message cannot
  keep Cloak's end-to-end encryption, and the chat goes to the commons'
  witness for redaction before the person can see the result.
  `docs/near-traces-incloak.md` now names the production enrolment
  routes.
- Venice's carrying part, with no caller in the app yet. The guest's
  sender takes four new requests: `venice` (one request to Venice's
  API through Tor as the conversation's identity, its answer handed on
  as it arrives in frames `L`, `P` and `A`), `venice_sign` (signs a
  Venice sign-in and nothing else), `venice_typed` (signs a transfer of
  USDC on Base and nothing else) and `venice_funds` (reads the
  address's USDC on Base through Tor). The host's `Sender.stream`
  carries the answer to the Mac, and ending it closes Venice's Tor
  stream.
  - Before anything leaves: the address must be https to api.venice.ai
    under /api/v1/ with no user name; only four header names pass; GET
    or POST only; no redirect is followed. No key, signature or header
    value reaches a stop's words or the log.
  - Found against Venice's four saved real answers: a 402 that carries
    Venice's sign-in challenge is a refused key or sign-in, not a low
    balance, and now reads so.
  - Checked by the chief after the merge: the sender's 18 checks pass
    in the pinned Rust image with no network, the app's 33 checks pass,
    and the host builds. The guest image is not rebuilt yet.
  - Unproven until a key or money is used: a key sent from a Tor exit,
    Venice taking Cloak's signed sign-in, Base's public address through
    Tor, a $5 top-up settling, and what a cut stream is charged.
- NEAR Private AI answers show the tokens NEAR counted for them (the
  public page's "See where your tokens go"; the chief's choice of 20
  November 2026: counts only, never a price). A small mark at the end of
  an answer's title line says, in its tooltip and to VoiceOver, "1,204
  tokens in, 356 out"; the NEAR Wallet sheet has a "Tokens" row with the
  open chat's totals. The counts are NEAR's own, from the `usage` it
  returns with each answer, saved sealed with the chat. An answer whose
  reply has no counts shows none. Nothing sent to NEAR changed.
  - Checked by the chief after the merge: the app builds with no
    warnings and its 30 checks pass. Not yet seen on screen, and not yet
    seen against a real NEAR answer.
  - Known: a message sent twice keeps only its last answer's counts, so
    a chat's total can read low; "in" counts the whole chat again with
    each message, as NEAR counts it.
- A Darkbloom window (Sean, 20 November 2026, his pasted review of
  Layr-Labs/d-inference v0.10.16 and "add this as a new section to the
  app"). Held out of every release until Darkbloom's makers give written
  permission (`docs/release.md`, Standing limits); never yet run against
  the real Darkbloom, which is not installed on Sean's Mac.
  - "Darkbloom" in the menu, and `show darkbloom` in AppleScript, open a
    window that sets Darkbloom up, offers the one model that fits beside
    Cloak, starts and stops serving, shows the local address and key for
    other apps, and can also serve Darkbloom's network ("Serve Network",
    off at first, linked by a code entered on Darkbloom's own page).
    Nothing of Darkbloom's runs until the window first opens, and Cloak
    adds no login item.
  - Install fetches Darkbloom's own installer from api.darkbloom.dev at
    that moment and runs it, as Darkbloom's own app does. Before Cloak
    runs anything of Darkbloom's it checks the signature against
    Darkbloom's developer team with the system's own check, and takes
    release 0.10.16 or later only.
  - Start serves with the person's requests kept on this Mac and the
    address open to this Mac only (`--local --route this-mac --bind
    127.0.0.1`, or `--me-first` with Serve Network on). A setup made
    outside Cloak that Start would change is listed first, and Start
    asks. The window says what it can read of where requests go, and
    "Can't confirm" when it cannot.
  - Darkbloom needs macOS 27; on an older system the window says so and
    offers nothing else.
  - Checked by the chief after the merge: the app builds with no
    warnings and its 30 checks pass. The worker ran 46 checks against a
    stand-in control service and 7 process checks, none of them kept.
  - The licence (Eigen Labs, at v0.10.16), as it reads: section 1
    forbids using the software "to power, enable, or operate any
    service, platform, or product other than the Darkbloom platform"
    without written permission; section 6 gives no right to the name
    beyond attribution. Serving Darkbloom's own network is allowed.
- Four modes, and zkAPI step 6's Mac half (Sean, 20 November 2026:
  "25. a", "26. a" and his own design for decision 28). Not in Sean's
  running Cloak, and V cannot pay yet: the guest's payer does not answer
  the new frames until step 6's guest half is built.
  - Chat's modes are V, Token Inference, NEAR Private AI and Local
    Llama. V pays only through zkAPI, with ETH on Ethereum, each request
    with a new key. Token Inference is what V was until now: reworded on
    the Mac, sent through Tor, paid from the one USDC.e wallet on Tempo,
    with the line "The provider can link your chats, because one wallet
    pays for all of them." A saved chat stays the mode it began in; a
    chat saved before today reads as V.
  - Agent is a switch in V and in Token Inference, and an agent pays the
    way its chat pays. Other apps through the door pay from V's deposit,
    behind Chat's own requests.
  - V's wallet sheet: the payer's address with Copy and a code, ETH on
    hand, Send Out…, the deposit with its balance and expiry, Deposit,
    Withdraw (always to the payer's own address, decision 23) and the
    model. Every money press asks the payer for a quote and shows it;
    the review's button is the one place an approve is sent from, and an
    expired quote is quoted again and shown, never approved unseen. A
    money button is off only where the chain at the latest block read
    shows the press certain to fail, with why beside it.
  - Start opens Chat. A first-time owner sees the Modes page, four
    columns with what each mode needs and gives; Details opens it again.
    The old Welcome page is gone.
  - Each run's guest gets the payment disk: a 1 GB sparse image under
    the support folder's `pay/`, its key a new item in the login
    keychain (`sh.regents.cloak.paydisk`). The Mac holds the disk's key
    and no payment secret.
  - The Mac's end of the payer: `host/Sources/CloakHost/Pay.swift`
    (port 8021; frames `R`, `C`, `V`, `H`, `A`), `PayQueue` (one request
    out at a time, Chat's before the door's), `Payer` (the wallet's
    state from one read, never stored). The exact frames are in
    `docs/zkapi-mac-side.md`, section 1, which the guest half is built
    to.
  - Checked by the chief after the merge: the app and the host build,
    and 30 checks pass, nine of them new in
    `app/Tests/CloakTests/PayTests.swift` against a stand-in payer
    (money moves only on a press; opening, refreshing and following send
    no quote and no approve; one request out at a time in its order;
    nothing is sent before rewording; a hold that goes quiet ends with
    nothing sent).
  - Not yet seen on screen, and unproven against the real payer.
- Venice (venice.ai), first pass, with nothing on screen yet (Sean, 20
  November 2026, his pasted review and "make a new subagent, as before,
  that works on this"). `app/Sources/CloakChat/Venice.swift` and
  `VeniceWallet.swift` have no caller in the app: Venice's live model
  list with Venice's own tier names, the key check, a streamed chat that
  sends nothing when the chat's model is gone, swapped or at another
  tier, sixteen plain stops made from the status and documented codes
  alone, and the wallet route's sign-in and top-up messages (USDC on
  Base only) over a signer the caller gives. `docs/venice.md` is the
  plan for joining it to Token Inference once the four-mode work is
  merged, and the size of verified encryption, which is not built.
  - Checked: 7 checks in `app/Tests/CloakTests/VeniceTests.swift` (a
    moved model sends nothing; a chat carries exactly its fields; the
    key never reaches a stop's words; the wallet's messages match
    Venice's examples byte for byte), and 41 against a stand-in server.
  - Found by the chief on 20 November with the repository's own tor and
    no key: Venice's public model list answered 200 through Tor on three
    fresh circuits, and a chat with no key was answered 402 with
    Venice's payment challenge. A request with a key through Tor is
    untried.
  - Unproven until a key or money is used: Venice's real answers to a
    paid chat, the payment header's exact form, and whether stopping a
    message stops its charge.
- zkAPI step 5: the real companion and its proving keys are in the
  guest, and the payer starts when the payment disk opens (Sean, 20
  November 2026, "all of this work needs to be done asap"). No network,
  no money and no real key yet.
  - `guest/build.sh` builds the pinned companion (`zkapi-walletd` with
    its protocol submodule) in Docker as `cloak-pay-walletd`: crates
    fetched first, which runs none of its code, then compiled with no
    network. It and the four proving keys ship read-only in the image at
    `/opt/zkapi`, where the daemon looks. The image grows by 19.7 MB
    packed and 35.2 MB in memory; the payer at rest uses about 23 MB.
  - After "cloak-guest: payment disk open" the boot starts the payer in
    a network namespace of its own (`unshare -n`), with a Tor port of
    its own, and prints "cloak-guest: payer ready"; a payer that does
    not start ends the guest with its log on the console. The
    companion's port 8790 and the payer's own proxy are on a loopback
    the agent's sandbox does not have. With no disk, no payer starts and
    the boot is as before.
  - `cloak-pay` starts the companion as the daemon's own serve does,
    waits for it, logs "wallet: no note" or "wallet: a note", and has
    the daemon's `FundingHandler` wired in for step 6. If the companion
    ends, `cloak-pay` ends.
  - One change to upstream's companion, `guest/pay/companion-start.patch`:
    its call to the service's `/health` before it listens is taken out,
    since the guest has no network at boot and the call ended the
    companion. Whether the service takes requests now shows at the first
    request.
  - Checked on Sean's Mac in the real guest: `tests/test_pay_disk.py` 7
    passed (a new disk reads "no note"; after a kill and restart it
    reads "a note" with every file untouched; no disk starts no payer),
    `tests/test_escape_path.py` 14 passed (from the sandbox, three
    requests to the companion get no answer, the payer's port refuses
    all three addresses, its files cannot be read),
    `guest/image/pay-disk-check.sh` passed 10, `guest/pay/check.sh` ok,
    `tests/test_tor_path.py` 10 passed (one real-Tor fetch was reset on
    the first run and passed alone on the second).
  - `tests/test_pay_path.py` is removed: it was written to wait for the
    payer at boot, and its checks now run in `tests/test_escape_path.py`.
  - Known: nothing watches the payer after "ready", so if it stops later
    the guest keeps running; memory during a real proof in the 1 GiB
    guest is not measured (129 to 165 MiB in the 15 November trial); the
    companion's route through the payer's Tor port to the real service
    is untried (step 7).
- Local Llama answers from a model you choose, and Inkling 2 Mini is the
  second on the list (Sean, 20 November 2026, "20. a - build now", then
  "I want to urgently add in support for local mode to use the inkling
  mini model"). `reference/models.json` marks the entries that can
  answer (`answers`: label, memory, context): today's Qwen 3.5 9B, and
  `inkling-mini-gguf`, ggml-org's IQ4_NL file of Thinking Machines'
  Inkling 2 Mini (17.6 GB, checked file for file like today's). Settings
  has a "Local Llama" pane: a row for each model with its size, "Best
  for this Mac" under the largest that fits, rows that do not fit
  dimmed, and symbols to download, pause and remove. The chosen model
  runs in a second copy of the same worker beside the rewording one, so
  its memory is counted on top of Qwen's. No fallback: a chosen model
  that is missing, changed or too large stops the chat ("Choose a model
  in Settings." / "This Mac can't run the chosen model." / "Download
  the model to ask."), never another model's answer. Rewording is
  unchanged: Qwen 3.5 9B under the reply grammar, always.
  - An answer's thinking is told apart by llama.cpp's own reply parser
    and dropped: not shown, not saved. A reply with no answer in it is a
    failure, never an empty answer.
  - `app/release.json` loses `model_label` and `model_memory_gib`; the
    manifest carries `model` and `answer_models` from the pins.
  - Proven by hand on Sean's Mac with the new worker: Qwen rewords under
    the grammar (8 s with loading) and answers; Inkling 2 Mini loads in
    16.5 s, answered a two-message chat with no thinking in either
    answer (14.2 s and 3.6 s), and a rewrite sent to it is refused. With
    llama.cpp's own tool it ran at 36.5 tokens a second using 16.8 GB.
    Not yet seen: the new pane, and a Local Llama chat with Inkling in
    the app.
  - Known: Inkling thinks before every answer (365 tokens for a
    greeting), and nothing shows while it does; its thinking effort is
    still the template's default. A reply cut off while thinking shows
    "The model stopped." with advice about memory, which is wrong for
    that case. Counted beside Qwen it needs about 27 GiB, so a 32 GB Mac
    will most likely show it dimmed.
- llama.cpp moves from build b12556 to the head of its pull request
  32694, "Inkling 2 Mini" (commit `d7cb78c9`), which adds the model's
  looped architecture; no numbered build has it yet. The change was
  approved by a llama.cpp maintainer with all 28 of its checks passing
  when pinned, and it sits 22 commits after b12556 on master. Cloak
  moves to the first numbered build that holds the merge.
- zkAPI build step 4, the encrypted disk (stand-ins only; nothing in the
  running product changes, and the app attaches no disk until step 6).
  The host can attach one image file to the guest as its only disk,
  fully synced, with a 32-byte key in the boot files; the guest opens it
  with cryptsetup (LUKS2, AES-XTS), mounts ext4 with `sync` for the
  payer's user alone, and deletes the key file (`guest/image/pay-disk`).
  A blank image is formatted only when the host says it is new and its
  first 16 MiB are zero; a disk that does not open stops the guest with
  the reason and is never reformatted.
  - Checks, run by the chief on the real guest: `sh
    guest/image/pay-disk-check.sh` 10 of 10; `tests/test_pay_disk.py` 5
    passed (files survive a killed host; a wrong key, two damaged
    header copies and a used image called new each stop with the image
    unchanged; the image holds none of the plaintext);
    `tests/test_escape_path.py` 13 passed, with the sandbox's attempts
    on the payment files, the raw disk, the mapper nodes, the key file
    and the kernel's keys all failing; `sh guest/pay/check.sh` clean.
  - Not proven: a Mac power cut (a killed host cannot tell full sync
    from none, since macOS keeps the writes cached). Known: AES-XTS has
    no integrity check, so a tampered image garbles or fails to mount
    rather than being refused; one damaged header copy is repaired by
    cryptsetup on open, which changes the image; the key sits in a 0600
    boot file on the Mac for about a second at start.
- Symbols in place of words across the app (Sean, 20 November 2026:
  "In general I want the UI to be as minimal in text as possible, with
  text on tooltips and dropdown texts. The UI should be 'Apple'-like,
  with symbols and minimalism."; his "18. a" to the 22 changes listed
  for him). Reword and Send on a card are a pencil and an up arrow; Send
  Original Text and Never reword are in a drop-down beside Send; the
  three marks on a card, the Tor and zkAPI pills, Run Again, Ask Again,
  Check Again, Refresh, Copy, the NEAR key's Replace and Remove, and
  Agents' Add are symbols with their words as help and for VoiceOver;
  every explanation under a setting is behind an info button; the menu
  has a symbol beside each item; the empty chat's paragraph and the
  Local Llama line under the box are gone, their words in the Modes
  note; Welcome is the crown, one line and Done. Money buttons (Create,
  Close, Withdraw), dialog buttons, failures and the two Details phrases
  keep their words. New: `SymbolButton.swift`, `InfoButton.swift`.
- Anon is V (Sean, 20 November 2026: "rename in the app from Anon mode
  to V mode"), and Agent is a switch inside V, not a fourth mode (Sean:
  "I wanted 'V mode' to fully cover both the external requests ... as
  well as the internal agent in a box ... if a user is on V mode, then
  and only then they should also see 'Chat with local agent?'"). The
  mode switch has three segments, each its symbol, the chosen one its
  name too; in a new V chat a hammer pill beside it turns Agent on. It
  is named Agent, not "local agent", since a remote model does its
  thinking, and its help says so. Saved chats are untouched.
- Cover is one toggle in Chat's toolbar, in every mode (Sean,
  20 November 2026: "if the cover traffic toggle is on every mode, then
  it should be extracted out to somewhere else in the UI, and on by
  default"). It was on by default already. A clock sits on it while a
  change waits for Pause, then Start. Settings keeps its row.
- Review and Never reword are never both on: turning either on turns
  the other off, and they sit together in Settings, General (Sean,
  "17. a - but maybe if the auto send is toggled, it auto-toggles the
  other setting. and vis versa. so the two should be placed next to
  each other in settings"). A card's Reword only rewords: with Review
  off it used to send as well.
- The NEAR key's Remove asks first. "Preparing" is "Starting"
  everywhere, `cloak status` included. The Help words to copy no longer
  use a word Cloak does not claim.
- Seen on Sean's Mac, 20 November: the empty V chat with its switch,
  Agent pill and toolbar Cover; Settings, General; Agents; Details. Not
  yet seen: a card's symbols, the Wallet sheet, NEAR and Local Llama
  chats, the Modes note, the menu, Welcome, the Cover clock.
- The app is named "Cloak" on the Mac (Sean, 20 November 2026: "the
  name of the app should be 'Cloak', and the minimized app should say
  'Cloak - [view]'"). The bundle is `Cloak.app` and its menus, launch
  stops, status lines, `cloak` command and AppleScript dictionary say
  "Cloak". A minimized window reads "Cloak - Chat", "Cloak - Agents",
  "Cloak - Details" or "Cloak - Settings"; Agents, Details and Settings
  can now be minimized. Unchanged on purpose: the bundle identifier,
  the executable, the support folder "Regents Cloak", every keychain
  item, the download's file name, the update feed and its key. In code
  only: it compiles and its 14 checks pass, but no app has been built
  from it and none of it has been seen on screen. A tester who drags
  the new `Cloak.app` into Applications gets it beside the old
  "Regents Cloak.app"; a copy that updates itself keeps its old file
  name with "Cloak" in its menus. Nothing is done about either: no one
  is testing the app yet (Sean, 20 November 2026: "no one is testing
  the app yet, so dont worry about older versions").
- Details says what Running and Paused each mean, under Status (Sean,
  20 November 2026: "its pretty unclear what the difference is between
  the app being paused vs running", then "can it be a short phrase for
  each in 'Details'"): "Running: Tor is connected. Anon and Agent chats
  can send." and "Paused: Tor is off. Anon and Agent chats wait." Seen
  on Sean's Mac in both states.
- A log for testing on this Mac (Sean, 20 November 2026: "it seems to be
  crashing, can you add error logs or something?", then "no, just for
  local testings"; it had not crashed: the chief had closed it four
  times in twenty minutes to rebuild it). The app's state changes were
  written at a level the Mac's log drops within the hour; they are now
  kept, with "opened <release>" at launch and "quit" at a clean end.
  `app/log.sh [minutes]` prints them and the crash reports macOS has.
- Release 0.5.4 (179) published for invited testers, 20 November 2026
  (docs/release.md, "Releases so far").
- zkAPI payment, build order step 3: `cloak-pay` holds a request while
  an earlier one's settlement is unfinished (this run's or one an
  earlier run left), serves requests one at a time in order, drops a
  request whose host hangs up with nothing sent or spent, and ends
  cleanly on SIGTERM. Stand-ins only; the running product is unchanged.
  `docs/plan.md`, "Step 3, holding during settlement".
- The Wallet sheet says how the chat in front is paid for (Sean, 20
  November 2026: "for the wallet menu, is it applicable at all for the
  near ai and local modes? ... if local mode is selected , it should
  show in that menu for user awareness"). An Anon or Agent chat: the
  wallet, as before. A NEAR Private AI chat: that the owner's NEAR key
  pays, a link to cloud.near.ai, whether a key is saved, and Open
  Settings, which shows Settings on its NEAR pane (the pane shown now
  lives in `SettingsView.Selection`, so the app can choose it). A Local
  Llama chat: nothing to pay. The wallet is read only when the sheet
  shows it. A balance or deposit not read keeps its dash, and the
  pointer resting on it says why: "Start Cloak to load the wallet
  balance." (first built as words in the dash's place; Sean, the same
  day: "adding a phrase instead of a - is not good. it can be a dash
  with a mouseover tooltip"). The model
  picker's rows are "name: $in | $out" (his words: "these can be
  simplified to be 'model name: $price-in | $price-out'"); the prices
  are the provider's own list, read while Cloak runs. Seen on his Mac:
  the sheet in each of the three modes while Paused, and Open Settings
  landing on NEAR. Not seen: the picker's rows with prices, which need
  Cloak running.
- A hover on what can be clicked (Sean, 20 November 2026: "can you add
  subtle onhover effects to anything that is clickable? like hovering a
  chat thread here, there should be a visual indicator it is
  clickable"). One modifier (`Hover.swift`): a faint fill, 8% of the
  label colour, fading in 0.12 s, none while a control is off. On the
  rows of Chat's and Settings' sidebars (the size of the selection's
  highlight, none on the chosen row), the Agents window's rows that
  open, every borderless or plain button (Modes, the Dismiss crosses,
  Copy, Remove, the QR code, Clear Shortcut), the Cover, Tor and zkAPI
  pills and NEAR's Tor, and the details pills, chips and swatches. What
  macOS draws keeps its own look: push buttons, the round Send and Stop,
  toolbar buttons, switches, pickers, links and menus. The sidebar's
  three marks say what they are when the pointer rests on them: "Agent
  chat" (the hammer he asked about), "NEAR Private AI chat", "Local
  Llama chat". Seen on his Mac: a chat row, a Settings row and the Cover
  pill under the pointer. Release 0.5.4.
- Release 0.5.3 (172) published for invited testers, 20 November 2026
  (docs/release.md, "Releases so far").
- The app no longer ends by itself (20 November 2026). At 11:18:41 on
  Sean's Mac the published 0.5.2 was ended by macOS with SIGPIPE, forty
  seconds after a Start and with no crash report: the app writes to its
  worker's pipe and to the guest's connections with code that expects a
  write to a gone peer to fail, as `cloak-host` and the worker arrange
  by ignoring that signal, and the app never did. It now ignores it at
  launch. Tried: Start, two minutes Running, Pause, the same process
  throughout.
- The modes renamed, and a Modes button (decision 19, Sean's "13" of 20
  November 2026): Anon, NEAR Private AI, Local Llama and Agent. The
  button beside the switch opens on a press or a rest of the pointer and
  says where the first three come from, with links to Vitalik's, NEAR's
  and llama.cpp's posts on X. `LlamaNormal.swift` is `LocalLlama.swift`.
  What chats and the worker's frames hold is unchanged.
- Settings, General ends with Feedback and Help: a link to
  https://patchbay.help/regents.sh, and words to copy for an agent that
  posts there, naming the release.
- Chat's Cover, Tor and zkAPI pills are all buttons now, the dot changes
  with a short animation, and a pointer resting on one for a second
  shows what it controls (the app sets macOS's help delay to one
  second). Tor and zkAPI still cannot change; a press shows "Tor stays
  on in Anon chats for now." or "zkAPI payment isn't in this build yet."
  Cover's words say a change comes "after Pause, then Start", since
  "the next Start" read as reopening the app. Release 0.5.3.
- Release 0.5.2 (170) published for invited testers, 20 November 2026,
  with the icon and the install window; the image was opened on Sean's
  Mac and shows the app, the arrow and Applications (docs/release.md,
  "Releases so far").
- The app has an icon, and the disk image opens as an install window
  (decision 18, Sean's "11. a" of 20 November 2026). The icon is the
  design system's flat crown on a near-black tile, drawn by
  `app/art.swift` and committed as `app/AppIcon.icns`; `app/build.sh`
  copies it and `Info.plist` names it. `app/release.sh` now makes a
  writable image, mounts it out of Finder's sight, has
  `app/install-window.py` lay out the app, an arrow and Applications
  over `app/install-window.tiff`, and compresses that. Release 0.5.2.
- Release 0.5.1 (168) published for invited testers, 20 November 2026:
  Llama Normal chats and the modes' new names. The first update from
  one release to the next was tried on Sean's Mac and worked: the
  published 0.5.0 found 0.5.1, installed it and reopened Paused
  (docs/release.md, "Releases so far").
- Llama Normal chats, and the modes renamed (decision 17, Sean's "5. a"
  of 20 November 2026). A new chat's mode is one of Anon V, NEAR
  Privacy, Llama Normal and Agent. In a Llama Normal chat the model on
  the Mac answers each message as written, with the conversation so
  far, through llama.cpp's chat template and default sampling; nothing
  leaves the Mac, and it needs only the model downloaded, not Start, a
  wallet or Tor. The worker takes a new kind of frame, `L`, for a
  conversation, which only the app sends; the relay forwards a guest's
  request as `R` alone. While no run is up the supervisor starts the
  worker for the first message and ends it before a Start; during a run
  messages take their turn at the run's worker. A chat and its answer
  are capped at 19,456 tokens, the most a rewrite has been measured to
  take, and a chat that no longer fits says so. Answers arrive whole.
  `scripts/drive_worker.py` gains `--chat`, `--stop-after` and
  `--worker`.

- Every build on this Mac is signed with the Developer ID (decision 16,
  Sean's "8. a" of 20 November 2026): `llama-worker/install.sh` signs
  the worker so, into its sandbox, and `app/build.sh` signs every other
  part so, both under the hardened runtime and with a secure timestamp,
  with the identity `app/release.json` now names. `app/build.sh` takes
  no argument, its ad hoc branch is deleted, and it checks every build
  for the hardened runtime and a timestamp. macOS keeps the worker's
  sandbox folder for the team that signs it, so an ad hoc worker here
  would have had macOS ask again whether to open "(null)".

- The first release, 0.5.0 (164), made with `app/release.sh` and
  published with `app/publish.sh` on 19 November 2026 from commit
  `e19db9e`: Apple accepted the app and the disk image, Gatekeeper
  accepts the image as downloaded from `regents-ai/cloak-releases`, the
  feed's signature matches the update key in the app, and the signed
  build starts and rewords on Sean's Mac. The notary sign-in is saved as
  the keychain profile `cloak-notary`. `app/release.sh` now makes the
  image with `diskutil image create from`, since this macOS marks
  `hdiutil create` for removal. Not yet shown: a first run on a Mac that
  never had Cloak, and an update from one release to the next.

- A signed, notarized download of Regents Cloak, with updates, for the
  friends Sean invited (his answers of 19 November). `app/build.sh`
  takes one optional argument, a signing identity: with it, every part,
  tor, libevent, NEAR's helper and the worker included, is signed with
  that identity under the hardened runtime and with a secure timestamp,
  the worker into its sandbox, before the manifest pins it, and the
  build stops if any program in the bundle lacks either; with none, it
  signs ad hoc as before. `app/release.json` names the update feed,
  `appcast.xml` in the new public repository
  `regents-ai/cloak-releases`, and the update key's public half, so
  every build has an updater, and the app's allowance for a build with
  none is removed (`Updates`, the menu, Settings); the release is 0.5.0.
  `app/release.sh` builds with the Developer ID, has Apple notarize the
  app and then a disk image holding it, staples and checks both, and
  writes the feed with Sparkle's `generate_appcast`, keeping earlier
  releases and embedding `app/release-notes.md`; it uploads nothing.
  `app/publish.sh` creates the GitHub release with the image, under its
  own name and as `Regents-Cloak.dmg` so one address always downloads
  the newest, then puts the feed on that repository's main branch, and
  waits until the public feed names it. Neither script has been run
  yet. The technical preview carries Development mode, labelled, as
  stage 1 of `docs/release.md` says; decision 10 and the README now say
  "the public release" where they meant stage 2's.

- llama.cpp moves from release v1.0.0 to build b12556 (commit
  `50518b64`, 197 commits later, published 19 November 2026), at Sean's
  word to update to the latest. Of what changed, Cloak builds the fixes
  in Metal (an overflow in a matrix multiply's destination offset, a
  range argument), the faster grammar matching, the lighter chat
  template rendering and the context's cell bookkeeping. llama.cpp now
  marks `llama_decode` and `llama_batch_get_one` for removal, so the
  worker feeds the model through their replacements, `llama_process`
  and the `llama_batch_ext` calls, setting each token's position
  itself; the build has no warnings. Proven by hand on the small lead:
  a short pair of messages reworded in 1.0 s and a 576-token prompt,
  read in two pieces, in 3.7 s, both replies passing the grammar. No
  stage 3 or stage 4 score was re-run on the new build; those records
  stay as measured on v1.0.0.

- The rewording worker ships inside the app. `app/build.sh` copies the
  worker that `llama-worker/install.sh` built and signed into the
  bundle, and the manifest pins every part in the bundle, with no place
  for each. At each Start, once the checks pass, the app copies its
  worker to `~/Library/Application Support/Regents Cloak/worker/` when
  the file there is missing or not the pinned one (written under a new
  name, then renamed over it), checks it against the pin, and runs it
  from there, since the worker's sandbox cannot start a program kept
  under `~/Documents` or `~/Downloads`. Start no longer needs
  `llama-worker/install.sh` to have run on that Mac. This is the first
  step toward a build Sean's friends can download (his word, 19
  November).

- Settings: the four descriptions in the NEAR pane are rewritten as
  whole sentences that say what each setting is and does (where the key
  comes from, what Tor changes and costs, what the check is and what
  Freshness sets, what the check does not cover for the model). Every
  description under a setting, in every pane, can now be selected and
  copied.

- NEAR mode is in the Mac app. A new conversation can be NEAR's (Cloak,
  NEAR or Agent under the message box): each message goes as written to
  `Qwen/Qwen3.8-27B` on NEAR AI Cloud, paid by the owner's own NEAR key,
  once NEAR's hardware proof passes. `app/build.sh` builds the helper
  `cloak-near` from `guest/near`, signs it and puts it in the bundle,
  and the manifest pins it; the app checks that pin before each start
  of it (`CloakChat/Near.swift`, `RegentsCloak/NearMode.swift`). The
  key is typed in Settings, NEAR, kept in the login keychain and never
  shown again. Tor for NEAR is a switch, off until turned on, and needs
  Cloak running; Freshness chooses how long a passed check is used
  again (10 minutes until chosen). The check runs when a NEAR
  conversation shows, and its result is beside the Tor pill. Send is
  off only with no key saved or with Tor on while Cloak is not running.
  A message that stops says why and whether it may have reached NEAR;
  nothing then goes another way. One check, `NearTests`: the line to
  the helper carries the freshness and route chosen. Seen in the
  installed app with no key saved; no message has been sent from the
  app yet.

- `reference/near-pins.json` gains a fifth model set. On 20 November at
  about 02:07 UTC NEAR's gpu13 server for `Qwen/Qwen3.8-27B` began
  presenting the compose of the fourth set (but for its label and the
  compose's name line), so the app's first check was refused. The
  change was read, the set added, and a fresh keyless check passed.
  This is the second such change in one evening.

- NEAR mode: `cloak-near`, the helper the Mac app will start
  (`guest/near`, `src/bin/cloak-near.rs`, `src/helper.rs`). One request
  a line on standard input, one answer a line on standard output: a
  `check` fetches and checks the proof and sends nothing to the chat
  endpoint, with no account key; an `ask` checks, then sends. Each
  answer says whether the chat request may have reached NEAR. The route
  is direct, or tor's SOCKS socket file with an identity for NEAR and
  one for Intel. The account key comes only inside an `ask` line and is
  never kept, logged or quoted; NEAR's error text has the key replaced
  before it is cut short, not after. The proof age is now given with
  each `ask` and `check`; a new check for a model drops its kept proof
  first. A chat connection that could not be opened is its own stop,
  `connect`, with nothing sent. Live with Sean's key, 20 November,
  `Qwen/Qwen3.8-27B`: direct, a check in 3.5 s and two answers in 11.7
  and 3.1 s; through a tor on a socket file, a check in 24 s and two
  answers in 17 and 18 s. 31 offline checks pass. Not yet built into
  the app or signed.

- NEAR mode (`guest/near`): a direct route beside Tor (`Route::Direct`,
  the probe's `--direct`; NEAR and Intel then see the Mac's internet
  address), by Sean's word that NEAR mode need not use Tor. Through
  Tor, a connection that cannot be made is made again on a new circuit,
  three at most, before any byte of a request is written; NEAR's 502
  from its token endpoint is asked again, three asks at most. A model
  server is now pinned by the SHA-256 of its compose file without the
  digits of its own `INSTANCE_LABEL=gpu` label (exactly one label, one
  to four digits, or it is refused); MRCONFIGID must still equal the
  whole compose's hash, and the gateway's pin is unchanged.
  `reference/near-pins.json` gains a fourth model set, the server NEAR
  added on 19 November. The kept proof no longer holds a second copy
  of the gateway key hash. Live with Sean's key, three "ping"s on one
  check to each of two models: direct, six of six answered in 3 to 14
  s; through Tor, six of six, 43 and 49 s for the first of each and 3
  to 31 s after. 28 offline checks pass.

- NEAR mode: a passed proof is kept and used again for a chosen time, an
  hour at most, none by default (`guest/near`, `Kept::new(max_age,
  proof_age)`). A request under a kept proof still goes only on a
  connection showing the gateway key that proof checked, sealed for the
  model key it checked; the hardware was checked up to that long before,
  not at the moment of sending. Another gateway key or a reply that does
  not open forgets the proof. `Answered` says when its proof passed; the
  probe gains `--proof-age` and `--repeat`. Live through Tor with Sean's
  key (19 November): three "ping"s to `z-ai/glm-5.3-flash` on one check,
  43 s, 28 s and 24 s, so the check is about 15 s and the model's
  unstreamed answer the rest. Found the same evening: NEAR added a second
  `Qwen/Qwen3.8-27B` server whose compose file differs from a pinned one
  only by its server label and telemetry address, and it is refused;
  every server's compose carries its own label, so pinning whole compose
  hashes cannot last. And: every Intel fetch of one check shares one Tor
  circuit, so one bad exit fails the check; on ten separate circuits
  each, Intel's three hosts answered ten of ten.

- NEAR mode, first real requests with the GPU check on (19 November,
  through Tor, Sean's key, "ping"): one of six was answered and opened
  (`z-ai/glm-5.3-flash`, 3 servers and 8 GPUs checked, 71 s). The other
  five stopped before anything reached the chat endpoint: four because
  the Tor exit could not reach Intel's hosts, one on NEAR's own 502 from
  Intel Trust Authority. Too unreliable and too slow to put in the app
  as it is; next is keeping a passed proof for a set time, so Intel is
  asked once and not for every message.

- Checks cut to three things: money, break-outs and proof before sending
  (Sean, 19 November: "I want to delete many tests, the pace of
  development is too slow"). Deleted: `tests/test_llama_worker.py`,
  `tests/test_guest_path.py`, `tests/test_agent_path.py`,
  `tests/test_task_path.py`, `tests/test_cover_path.py`, the Go helpers
  `tests/daemon_reply` and `tests/daemon_transcript`, and the app's
  `DoorTests`, `DoorGuestTests`, `StoppedRewriteTests` and `Fixture.swift`
  (78 checks, 2,480 lines). Kept: the escape and Tor checks, the payment
  checks, the sender's, the app's send and wallet checks, and
  `guest/near`'s. No longer checked by anything: the model worker, the
  rewrite path through the guest, Pi's tasks, cover traffic, the app's
  door, and that a rewording which stops sends nothing. `AGENTS.md` and
  decision 15 in `docs/plan.md` carry the new rule.

- Chat: three pills under the message box, Cover, Tor and zkAPI, each
  showing on or off (Sean, 19 November). Cover is a switch, on until
  turned off; off, the next Start lays a cover list with no pages over
  the image's and the guest's daemon starts no cover worker, and Chat
  says "Cover changes at the next Start." while the run and the setting
  differ. Tor shows on and zkAPI off; neither can be changed yet ("Always
  on for now.", "Not available yet."): a Tor switch and a choice of
  payment come after private payment and NEAR are in the app, by his
  answers. Settings, General gains Cover traffic, Review (off, a
  reworded message is sent as soon as it is reworded) and Saved chats
  (off, chats started or continued are not written to disk and are gone
  when Cloak quits; chats already saved stay until deleted, and a chat
  touched while it was off stays unsaved until Cloak quits). Restore
  Defaults turns all three on. Seen on screen: the pills and the
  Settings pane; with Cover off at Start the app reported no cover
  worker. Not exercised: Review off, Saved chats off.

- NEAR mode: the GPU check moves to Intel's signed tokens, and NVIDIA's
  service is gone (`guest/near`, `gpu.rs`). NEAR's front server asks
  Intel Trust Authority for two tokens under our nonce; Cloak fetches
  them and Intel's key list through Tor and checks, itself: each
  token's signature, issuer and times; that the front server's quote in
  the token is over Intel's nonce and our own; that every GPU's
  evidence is under the hash of that same nonce; Intel's verdict; and
  each GPU's measurement, secure boot, debug and certificate claims.
  Said plainly in the README: the verdict covers the GPUs of one server
  NEAR picks, and nothing ties them to a server whose quote Cloak
  checked; evidence may be five minutes old; it rests on Intel's online
  service. Cloak still checks every Intel quote itself. Live through
  Tor, no key: six of seven runs passed with 8 GPUs each, 17 to 27
  seconds; one stopped because its Tor exit could not reach Intel.
  NEAR answered 502 to 2 of 8 token requests for one model. Nothing
  retries. Sixteen proof checks and four request checks pass.

- NEAR mode: the GPU check, built, and stopped by NVIDIA most of the
  time (`guest/near`, `gpu.rs`). Each server's NVIDIA evidence must name
  our nonce before it is posted to NVIDIA's service; the tokens that
  come back, the overall one and one for every GPU, are checked on this
  side: ES384 under a key NVIDIA lists, issuer, times, our nonce, the
  overall result, and each GPU's measurement, secure boot and debug
  claims. `ask` now needs both proofs before it sends, with no way
  around the GPU (`Proof { intel, gpu }`; `CpuOnlyProof` is gone). Eight
  more gate checks against a real set. Live through Tor on 19 November
  NVIDIA answered 403 on 7 of 8 circuits, before it looked at anything,
  so as built a request stops at NVIDIA most of the time; the one
  circuit let through passed every check, 8 GPUs, in about 2 seconds.
  Nothing retries or goes around Tor. The fixture's list of NVIDIA's
  public keys was fetched directly, not through Tor. The first real
  requests the same evening were made with the build before this one.

- NEAR mode, first real requests (19 November, with Sean's own key,
  handed over through the secure prompt and read only by the probe):
  through Tor, the proof passed and the encrypted word "ping" was
  answered 200 and every encrypted field of the reply opened, for
  `z-ai/glm-5.3-flash` (three servers, 32 seconds in all) and
  `Qwen/Qwen3.8-27B` (one server, 24 seconds, twice). So NEAR takes the
  version 2 encryption in all-fields mode for both, and a real reply
  opens. Three requests of a few hundred tokens were spent.

- NEAR mode: the request (`guest/near`, `ask`). One call, in one order:
  the request is checked, the proof fetched under a fresh nonce and
  verified, and only then the request sent, on a new connection taken
  only if its certificate key is the one the proof bound. Every message,
  tool and tool call is encrypted for the model's checked key (NEAR's
  version 2 scheme, all fields) with a client key made for that request;
  a request with a field NEAR would leave readable is refused, and so is
  a reply with a field that does not open. Not streamed yet. Four gate
  checks: NEAR's published vectors, a round trip with a stand-in server,
  a tampered or plain reply refused, another certificate key refused
  before a byte is written. Live through Tor with a deliberately invalid
  key and the word "ping": the proof passed and NEAR answered 401, as it
  should. Unproven until a real key exists: that a real reply opens and
  that NEAR takes all-fields mode. The stand-in's test certificate and
  its key are in `tests/fixtures/stand-in`; nothing trusts them. Not in
  the guest image or the app yet.

- NEAR mode, begun: the proof checker (`guest/near`, decision 14 in
  `docs/plan.md`). Through a SOCKS5 proxy it asks NEAR AI Cloud, with no
  account and no key, for one model's hardware report on one TLS
  connection, and Intel's collateral straight from Intel; then a pure
  check, for NEAR's front server and for every server of the model:
  Intel's TDX quote (`dcap-qvl` 0.7.1), `UpToDate` only, not debug, the
  quote tied to the server's key, its TLS key and our fresh nonce, the
  event log and compose file tied to the quote, the measurements equal
  to a set in `reference/near-pins.json`, one encryption key across all
  the model's servers and the same as the key each quote binds. Run live
  through Tor on 19 November for `Qwen/Qwen3.8-27B` (one server) and
  `z-ai/glm-5.3-flash` (three): every check passed. One gate check,
  offline against a saved real report: it passes, and is refused for
  another nonce, TLS key, pin, key, model name, an empty list and stale
  collateral. Not checked, and said so in its README: the GPU, the
  model's own software, where the images came from, replies. Not in the
  guest image or the app yet; sends no chat request.

- Agents: a request in Activity opens to show its texts (Sean, 19
  November, "1. b"). Each user message as the app wrote it and as Cloak
  sent it, with the changed words marked as Chat marks them; one that
  went unchanged is shown once. A stopped request's second text is
  headed Reworded, since it may not have left this Mac. Only the newest
  20 requests keep texts, in memory only, never on disk or in the log,
  and gone when Cloak quits; user messages only, never instructions,
  tools, tool results or answers. The section's footer says "Kept in
  memory only, and gone when Cloak quits." Seen on screen empty only.

- Agents: an Activity section (Sean, 19 November: "show what local apps
  are putting in"). The last 24 hours' count of chat requests and the
  share answered, then the latest 20: who sent each (an app, or Cloak's
  own agent), the model, how many messages went reworded, whether it is
  rewording, sending, answered or stopped and why, and how long it took.
  Up to 200 are held in memory until Cloak quits, never on disk or in the
  log, and never a message's text. What the door accepts, sends and
  answers is unchanged. Seen on screen empty only; no check was added.
  The release plan records his other answers of the day: zkAPI's live
  vault as it is, his Chat message ahead of a task's requests, no
  Anthropic-shaped address for now, and NEAR's enclave models built now.

- Chat: Send Original moves to the review area (decision 11 in
  `docs/plan.md`, Sean, 19 November). The tick under the message box is
  gone. Beside Send, where a reworded text waits, "Send Original Text"
  sends that message as written instead, and the turn is kept as one sent
  as written; Send stays the prominent button, and the new one is off
  only where sending is certain to stop, with the same words. Under them,
  and in Settings, General, a checkbox: "Never reword text. Reduces your
  privacy." Ticked, each Chat message is sent as written at once on Send,
  with no rewording and no review, and "Rewording is off. Messages go as
  you wrote them." stays under the message box; the waiting notice says
  "Start it to send" in place of "to reword". It is kept in the app's
  settings, off until ticked, and Restore Defaults turns it off. With it
  ticked Cloak departs from the post's "all prompts are locally
  rewritten" for Chat's own messages; the agent's tasks and what other
  apps send through the door are always reworded. The send checks are
  unchanged: what they build is the same.

- Gate checks only (decision 15 in `docs/plan.md`, Sean, 19 November):
  the ordinary unit checks are deleted, seventeen of the app's and four in
  `tests/` (`test_fetch_model.py`, `test_stage3.py`, `test_stage4.py`,
  `test_worker_stop.py`), with the stand-in only they used. The checks
  behind the stage 2 gates stay: the guest checks in `tests/`, the
  worker's, the app's door, stopped-rewording, send and wallet-presence
  checks, the payer's (`guest/pay/check.sh`) and the sender's. Nothing
  checks what the deleted ones did. The control channel no longer takes
  another socket, lock or user, and the model download no longer takes
  another folder, network watch, free-space reading or retry waits: only
  the deleted checks gave them. Nothing the app does changes.

- Payment in the guest begun: `cloak-pay`, the mainnet zkAPI daemon
  built with Cloak's front added and Tor as its only route
  (`guest/pay/`, release plan build steps 1 and 2). It serves the Mac
  only, one request per connection on the guest's vsock port 8021: in
  goes the reworded request with the conversation's Tor identity, out
  comes the answer. It opens no loopback port; the daemon's local API
  and admin routes never start. The conversation's identity goes on the
  model request only, and every payment connection gets a new one. It
  refuses to start on any route but Tor. Checked with stand-ins only:
  the mainnet code runs only inside the pinned Go image under Docker,
  with no network (`guest/pay/check.sh`), and once in a Linux container
  over real vsock, also with no network. On the Mac it is only compiled. Not started at boot: nothing in the running product changes,
  and the sender stays. The guest check from the agent's sandbox,
  `tests/test_pay_path.py`, is written and waits for the boot lines.
  The guest's vsock probe takes an optional address.

- Fixed: one conversation's agent could make its own next task write
  into another conversation's folder. The sandbox script no longer copies
  the task's settings file, pass inside, into the conversation's home
  before the sandbox starts (`reference/wrapper/sandbox`). The sandbox now
  gives Pi that file read-only where Pi reads it, and bubblewrap 0.12.0,
  the guest's, sets that up inside the sandbox's own root, where a link
  the agent leaves in its home cannot lead out. The pass is no longer
  left in the home either. A link planted that way now stops only the
  planting conversation's next task. Tried with the guest's bubblewrap
  package under Docker: the old script put one conversation's pass in the
  other's folder, the new one put nothing there. The escape check now
  expects the fix; its planted link moves the `.pi` folder aside, since a
  running task's settings file can no longer be deleted. The guest checks
  have not run on it yet.

- Escape checks, all passing on 19 November (`tests/test_escape_path.py`,
  release plan item 4). In two guest boots, a hostile agent in the
  sandbox tries the guest's loopback services without torsocks, the Tor
  port by hand with an identity of its own and a guessed one, the Mac's
  vsock ports, the guest's secrets, settings and programs, TCP to port
  53, UDP, IPv6, ping, abstract UNIX sockets, a process that tries to
  outlive its command, and another conversation's files. Found while
  writing them: the two lines the sandbox script ran before bubblewrap
  followed links the agent made, so one conversation's next task could
  write its pass into another conversation's folder; fixed the same day
  (the entry above). The guest checks' shared boot helpers move to
  `tests/guest_boot.py`. The stand-in door
  gains two scripted answers, `peek` and `plant`, and the door's own
  check (`DoorGuestTests`) expects them.

- Cover traffic is on (Sean, 19 November). `reference/cover.json` now
  holds the pool of 58 well-known pages, on 32 sites, that each answered
  a Tor visitor on 18 November, at the same rate: 0.05 a second, 2 at
  once, about three fetches a minute. Once the guest is rebuilt, every
  start of it, in the app and in the stage kits, sends cover through Tor
  to sixteen of them picked at random. Known limits: the sites have not
  agreed to automated visits; the worker counts a page over 64 KiB as
  failed, and 48 of the 58 reached that cap; the same sixteen serve until the next
  start. The agent and Tor checks, which list every connection the
  stand-in tor sees, now boot with an empty list laid over the image's
  (`tests/cover_list.py`, shared with the cover checks), and one new cover
  check boots the image as built and waits 200 seconds for its cover. The
  app's details now say cover runs. As the reference says, this is
  background noise, not proven protection against traffic analysis.

- Cover traffic: the list's addresses are now a pool of pages that may
  hold more than the sixteen the reference's worker takes (Sean,
  18 November: a changing mix of real, current, popular pages). At each
  start the guest's daemon picks sixteen of them at random and gives
  those to the worker unchanged; the same sixteen serve until the next
  start. A pool of sixteen or fewer is used whole, as before. Every
  address in the pool must pass the reference's own checks, picked or
  not, and none may be listed twice, or the daemon does not start. The
  picked addresses are not logged. The pool still ships empty, so cover
  stays off until Sean approves its pages. Four checks for the pool are
  added to `tests/test_cover_path.py`; the guest must be rebuilt.

- Cover traffic, the reference's own (release plan item 3). The guest's
  daemon now starts the pinned daemon's cover worker as its own serve
  does, from one list, `reference/cover.json`, that guest/build.sh puts
  in the image. The list names no destinations, which is Sean's choice
  to make, so cover is off; its rate is 0.05 a second with 2 at once,
  below the reference's defaults. A list the daemon cannot take stops the
  guest before any task. The once-a-minute totals go to the daemon's log
  in the guest. `tests/test_cover_path.py` checks it against the stand-in
  tor; the guest must be rebuilt. As the reference says, this is
  background noise, not proven protection against traffic analysis.

- The menu-bar icon is the 13-block Regents crown, drawn from the design
  system's master block for block, with a small badge at its lower
  corner for the state: play, pause, starting, stopping or needs
  attention (Sean, 18 November). The badge is large, over about a third
  of the crown, as he then asked.

- Signed updates prepared (Sparkle 2.8.1, as in Llama.app). Off until
  `app/release.json` names an update feed and a public update key, which
  are Sean's to supply; then the menu gains Check for Updates and
  Settings an Updates switch. An update is taken only with a valid
  signature and a press of Install, and Cloak opens Paused after it.
  The bundle's version is now the commit count, so builds can be told
  apart by number.

- Settings (decision 14, from Llama.app): a Settings window with Launch
  at login, Free memory, a shortcut for a quick prompt, the door's port,
  the commands Cloak started its parts with, this session's log and
  Restore Defaults; six AppleScript commands; Starting and Stopping in
  the menu's header; Show in Finder for a changed model. A stopped
  send's detail no longer goes into the readable log, as it can hold
  amounts.

- Menu and windows (decision 14, from Llama.app): a header with a state
  dot and one plain line, a failure and its fix in one place, the build
  at the foot of the menu, clearer causes and remedies for every
  failure, a one-time Welcome, and a QR code of the wallet's address.

- The app downloads its model (decision 14, from Llama.app; release plan
  item 7). Offered in Details, the menu and Chat when the files are
  missing, started only by the person, with the size, the host and the
  plain fact that the host sees this Mac's address. Resumable, checked
  against each pin before a file is put in place, paused by a lost
  network and continued when it returns. The manifest now carries each
  file's sha256 and address, so the app must be rebuilt.

- The Mac check and a Memory figure (decision 14, from Llama.app). The
  check asks Metal what this Mac's graphics will hold and keeps 4 GiB
  for macOS, in place of a flat 16 GB; `app/release.json` states what
  the model and all of Cloak need. The Details window shows what Cloak
  holds in memory now, and the technical details each part's share.

- The model leaves memory when idle (decision 14, the first idea taken
  from Llama.app). Once Cloak has reworded nothing for the time chosen as
  Free memory in the Details window (5 minutes until chosen; 15 minutes,
  1 hour or Never), the worker is ended and its memory is free; the next
  request starts a new one the same way and waits for it. A worker that
  ends by itself or cannot start again is still a failure, and nothing
  is tried again. The Details window says when the model is unloaded.

- zkAPI trial: two more trips at $2 on mainnet, on Sean's decision, with
  stops and crashes in the middle of a deposit, an unsettled request and
  a withdrawal. All recovered; nothing was paid or deposited twice.
  Found: a key for every request makes requests take about 25 s and go
  one at a time, and a request made while an earlier one settles after a
  restart can fail rather than wait. Figures in `docs/plan.md`.

- zkAPI trial: the whole trip run on mainnet outside Cloak, through Tor
  only, on Sean's decision: a $5 deposit, one paid request answered, its
  settlement, a restart, and a withdrawal of the full balance. Open
  Anonymity's service serves this client. The trip cost about $3.57,
  nearly all network fees. `guest/zkapi/trial/drive.py` answers the
  daemon's questions only when a go file exists. Figures in
  `docs/plan.md`.

- Wallet and Chat: three faults from `docs/state-machines.md`, section 10.
  A deposit kept before its opening was known to land is shown as the
  network shows it, and a send is no longer stopped for want of funds
  before the payment toolkit can recover it. One the toolkit still marks
  as opening is no longer forgotten while the network shows none, since
  it may yet land. Send is not turned off while the wallet is still
  being looked for. A wallet the keychain could
  not read says so, with Try Again, where the sheet spun until Cloak opened
  again. A new message whose rewording stops or is cancelled goes back
  into the box as typed, with its picks as they were, where they came back
  as text. What is kept on the Mac before a payment leaves is unchanged.
  No money was moved.

- Docs: `docs/release.md`, a skeleton of what stands between today's
  Cloak and a public release, in nine items, with what is unknown in each.

- Guest: `guest/zkapi/build.sh` builds Open Anonymity's mainnet zkAPI
  daemon and its Rust companion for linux/arm64 from pinned source, each
  in Docker, into `guest/build/`; nothing goes into the guest image yet.
  The companion and its protocol are now pinned in
  `reference/sources.json`. The plan has what was measured: one proof
  peaks at 129 to 165 MiB and takes about 3 s on two cores, every outside
  connection goes through Tor once the daemon is set to it, and which
  files must be kept across a restart. No money was moved.

- Wallet: a Close or Withdraw that stops keeps its reason on screen until
  the next press or until it is dismissed. It showed only for the moment
  the wallet took to be read again. The places where a stage is still
  implied by several fields are listed in `docs/state-machines.md`,
  section 10.

- Plan: what paying through the mainnet zkAPI service takes, and its risks
  to a deposit.

- Reference: the source of Open Anonymity's mainnet zkAPI release line is
  pinned as `zkapi-mainnet` (research; nothing is built from it yet).

- Chat: an answer's formatting is drawn, where its Markdown showed as
  written, marks and all. Headings, bold, italic, struck and code words,
  code blocks (monospaced, scrolling sideways rather than wrapping), lists
  with one level of nesting, quotes, rules and simple tables, in chat and
  agent answers alike. A link shows its words and then its address, and
  never opens, since a click would open the browser outside Tor; an image
  is never loaded, its words and address shown instead; HTML shows as
  written. An answer now shows in full, where a long one scrolled inside
  its own box, and its text is selected a block at a time. The answer as
  saved is unchanged, and Original and Reworded are as they were.

- Plan: the agent's first real tasks and the details pills, as seen in the
  running app on 15 November.

- Plan: the zkAPI finding corrected. Open Anonymity runs a mainnet vault on
  the earlier circuit and a Sepolia vault on the current one; the pinned
  daemon matches neither.

- Chat: details while you write (decision 13). Once a message or task has
  four words or more and rests for about a second, the model on this Mac
  proposes up to four details it leaves open, as pills above the message
  box. A pill opens a picker: choices, a span, colours, or a square between
  two pairs of opposite words, each with Something else. Each detail picked
  is added under the message as a line, "Label: value"; the first pick keeps
  the details until the message is sent or emptied. The draft goes only to
  the model on this Mac, nothing is paid, and nothing of it is logged. A
  rewording never waits for details: one asked for meanwhile stops them.

- Chat: a new conversation can be the agent's (decision 12). Pick Agent
  under the message box before the first message; each message is then a
  task the agent works on inside Cloak's sealed guest. Its card shows the
  task as written and as reworded, each step the agent takes (Ran, Read,
  Edited, Wrote) and its answer. Stop ends it; one that ended without an
  answer can run again; tasks in different conversations run at once.
  After Cloak starts again the agent does not remember earlier tasks, and
  the conversation says so. The door's refusals now say "Try again" and
  name no address, since a task's card shows them too.

- The agent in the guest, plumbing (decision 12): Cloak can run Pi on a
  task inside the sealed guest, in the reference sandbox. Its model
  requests come to the door on the Mac through a new door port, reworded
  on this Mac and sent through Tor like any app's, each conversation with
  a pass of its own that works only from the guest; everything its tools
  open goes through the Tor port, and curl is in the guest for them.
  Stopping a task ends everything it started. No window uses it yet. A
  sender that hangs up before its turn now fails that send, where the
  app's next write could have ended the app.

- Wallet says less so a made wallet fits its sheet: Network and Token are
  one row, "USDC.e on Tempo"; the line that the provider takes it shows
  only when it no longer does; the Model box has no second "Model" above it.

- Windows, from pictures of them: Wallet is as tall as what it shows, and
  its form scrolls only past 640 points or past the room the Chat window
  leaves it, where it hung below Chat and left an empty band with no
  deposit open; Refresh, Done and Agents' Add line up with the boxes'
  right edge; Remove in Agents is as easy to hit as Copy; a shrunk unsent
  message's edge takes the accent colour under the pointer, since a press
  opens it; and VoiceOver reads Details' technical details as text, with
  their title still opening and closing them.

- Chat: a message reworded but not sent can still be finished after
  another is written. Its card shrinks and says "Not sent"; pressed
  anywhere, it opens again to be edited, reworded and sent, and the card
  open before it shrinks. One card is open in each chat at a time, a new
  message's first, and a card being reworded stays open until it is done.
  A message sent after later ones moves to the end of its chat, so the
  chat reads in the order things were sent and each request to the
  provider is the one before it plus more.

- Windows, from an accessibility read: Wallet opens tall enough to show
  everything for a made wallet with an open deposit, still inside a
  13-inch screen; in Agents each app's words read as text, with Remove a
  button of its own; a new app's pass shows in full, wrapping, with the
  address under it on the sheet's one left edge; Copy buttons are easier
  to hit; the new app's name field has a name for VoiceOver; and Chat's
  messages line up with the Development bar and the message box.

- Details: the login setting reads "Launch Cloak on startup" (Sean, 14
  November 2026), with one line under it saying Cloak opens paused.

- Chat: Send Original, a checkbox under the message box, sends that
  message as written, with no rewording, still through Tor; its card shows
  the Original alone and the Reworded light off, and Reword on it rewords
  it as usual. Off at each launch; a rewording that fails still never
  sends the original, and apps using Agents are always reworded (decision
  11 in docs/plan.md). The menu's Chat, Agents and Details lose their
  ellipsis, since each only opens a window. Two new checks: a message
  going as written is sent, and replayed, as written among reworded ones,
  and a chat holding one opens again as saved.

- Agents keeps each app's "last used" current, drawn again each minute,
  where a reopened window showed the time as it was when it was last
  drawn. docs/plan.md: the door in "Stage 5 so far", with what the daemon
  rewords, file by file, the checks and the live run on loopback up to
  the no-wallet stop; and the sender now posts the body the app built.

- Agents, from the menu: your other apps on this Mac send chat requests in
  OpenAI's shape to `http://127.0.0.1:8742/v1` while Cloak is running,
  each with a pass of its own, shown once when the app is added; Remove
  ends it at once. Each user message is reworded on this Mac as the pinned
  daemon does it, earlier ones replayed as reworded, before anything is
  sent from the one wallet; system messages, tools and tool results go as
  the app sends them. Only `POST /v1/chat/completions` and `GET
  /v1/models` answer; a web page, a missing or wrong pass, and requests
  the provider would refuse anyway are turned away first, each with
  OpenAI's error shape. Pausing answers a request under way with 503. Only
  each app's name, pass fingerprint, count and last use are kept, sealed;
  no request's text is kept, shown or logged. Nine new app checks, one
  against the daemon's own transcript.

- The app rewords a message of several text parts in one call, as the
  daemon does, under one 10,000-character cap and one deadline for them
  together (`Supervisor.rewrite`); Chat's messages are one text, as
  before. Its JSON reader can now write a message back as Go does for the
  daemon's digests. Two new checks: several texts are the daemon's request
  byte for byte, and they share the cap.

- The guest's sender posts the chat request the Mac built, as it is, and
  brings the provider's completion back as it came; the Mac reads the
  answer from it. It also gives the provider's list of models as it comes
  (`models`). Chat's sends are unchanged: the app builds their body,
  `{"model", "messages", "stream": false}`, and keeps only an answer that
  says something and finished by stopping or at its length, as the sender
  did.

- docs/plan.md: decision 10 (14 November), sending in a Development mode,
  and in "Stage 5 so far" its design, what goes out, its checks and its
  live proofs through Tor up to the first payment, with no money moved,
  and what the owner's funded wallet would prove next.

- Chat sends, in a Development mode marked at the top of the window with
  what it means: the provider can link your chats, because one wallet pays
  for all of them. The newest message has three lights (Reworded, Routed,
  and Unlinked, never good here) and Send, which is off, with words beside
  it, only where sending is certain to stop; every press is sent. The
  answer comes back into the conversation and is kept sealed with it, and
  a sent message can no longer be edited. Wallet, in Chat's toolbar:
  Create (the key made in the guest and kept only in the login keychain),
  the address to copy, the balance, the deposit with Close and Withdraw,
  and the model with its price, the cheapest by default. Running now also
  waits for the sender, and the guest stays up while Running. Ten new app
  checks.

- The host can start a guest that serves, connect to its sender and
  exchange one request with it, keeping each deposit change before the
  sender goes on (`Guest.prepare(serve:)`, `Guest.connect`,
  `Sender.exchange`). `cloak-host --serve` keeps such a guest up and passes
  one request per line of its input, for the live checks; the guest's
  console then goes to standard error.

- The guest's sender, Development mode's one way to a remote model
  (decision 10): `guest/sender/`, in Rust, paying through the official MPP
  toolkit (`mpp` 0.20.0, pinned in its lock file and in
  `reference/sources.json`, past both advisories on the crate). A guest
  asked to serve starts it after its checks, as a user of its own. Every
  connection it makes goes through the guest's Tor port, with a SOCKS user
  name for each conversation and names resolved by Tor. It sends only the
  reworded turns, with five headers and no user agent; it has every change
  to the deposit kept on the Mac before it goes on; and it stops in one of
  six named ways. `guest/build.sh` builds it in the pinned Rust image. Ten
  checks against stand-ins: `cargo test --manifest-path
  guest/sender/Cargo.toml`.

- Stage 5: the Chat window's second checks (14 November), written up in
  docs/plan.md: the build, the app's 43 tests, the worker's 35 and the
  guest path's 23 on this round's code; no sockets for the app while its
  startup check reworded through the relay; a test-time way to show the
  app light without changing the Mac (`-NSRequiresAquaSystemAppearance
  YES` at launch), with `docs/shots/chat-not-running-light.png`; and why
  the timing lines leave the log within minutes (info level, kept in
  memory only), left as they are. The live rewordings and the other
  on-screen checks wait for an unlocked screen.

- Chat keeps the end of a conversation in view, if it was in view, when the
  window shrinks: a conversation that fit the window lost its end as soon
  as the window became shorter than it. The same rule covers a
  conversation growing past the window, whose newest message was cut off
  the first time it stopped fitting, and choosing a longer conversation
  after a short one. Each conversation also has a scroll view of its own,
  so after reading one part way up, the next opens at its newest message
  instead of at the same height. Shown in a window of the same shape laid
  out offscreen (docs/plan.md, "Stage 5 so far"); not yet seen in the app,
  since the Mac's screen was locked.

- Chat marks the words taken out of the Original with a light red tint and
  a dotted red underline, in place of a red tint with a line struck
  through, which made an original with most of its words taken out hard to
  read. Words put in keep their green tint and solid underline. One mark
  means one thing at every length, so the panes never switch what a mark
  means. `docs/shots/removed-marks-before-light.png` and `-after-light.png`
  (and `-dark`) show the old and new marks on a message with 77 of its 91
  words taken out, drawn offscreen in a text view with the app's font and
  marks.

- The evaluation protocol is a draft, not frozen, in `docs/plan.md` and
  `README.md` too, as in `docs/evaluation-protocol.md` (Sean, 14 November:
  "don't freeze anything yet? this is still super active development"); Sean
  freezes it before any holdout opens. `docs/spec-v0.4.md` names the
  llama.cpp worker where it named the MLX one, in its decision summary and
  stage 2, since the engine is chosen; the plan keeps the spec's sha256 as
  received and says it is a working draft.

- `RewriteTests` builds the daemon's reply check for each use in a folder
  it then removes, where it left one folder in the temporary folder per
  run.

- Stage 5: the Chat window's first checks (14 November), written up in
  docs/plan.md, with three dark shots in `docs/shots/`: two real rewordings
  with the small lead (1.3 s and about 2 s), text wrapping at the default
  and smallest window sizes, a conversation back after a relaunch, Delete
  asking first and removing the file, no readable words in the sealed file,
  no sockets for the app while it was open but not started, and the
  keychain's prompt after a rebuild. The light appearance, the stopped and
  cancelled rewordings, the 10,000-character refusal on screen, an edit,
  and the worker's full checks wait for a cooler Mac. README.md says how
  to open Chat.

- A Chat window, from "Chat…" above Details… in the menu: conversations
  newest first on the left, titled by their first message, with New and
  Delete (which asks first); the conversation on the right, oldest first,
  and the box for the next message at the bottom. Return rewords the
  message, Shift-Return starts a new line. While it rewords, a spinner and
  the time so far, with Cancel (Escape). Then Original and Reworded side by
  side: words taken out tinted red and struck through, words put in tinted
  green and underlined, with a count of each. The newest Reworded can be
  edited, and the marks follow; Reword asks again from the original. Send
  is there but off, with "Sending isn't set up yet." Each turn is saved as
  a draft as soon as it is reworded or edited. Rewording works only while
  Cloak is running; otherwise the box says why, with a Start button. A
  rewording that stops says what happened and what to do, and a new
  message goes back into the box. Nothing in the window goes to the
  network. Details and Chat share one window helper (`AppWindow`).

- Sealed conversations (`app/Sources/CloakChat`): one file per
  conversation in `conversations/` beside the app's other folders, sealed
  with ChaCha20-Poly1305 (CryptoKit's combined form, a fresh nonce on every
  write, the conversation's id as authenticated data), written owner-only
  and atomically into an owner-only folder. Nothing is on disk unsealed,
  titles included. The one 256-bit key is a generic password in the login
  keychain, usable only on this Mac while it is unlocked, made on first use
  and never made over existing files: a missing key or a file that does not
  open is shown as such, and the files are left exactly as they are.
  `WordDiff` finds the words taken out and put in, by
  `CollectionDifference` over each text's words. `StoreTests` uses its own
  folder and keys, never the real ones.

- The app can reword a message itself (`Supervisor.rewrite`, `Rewrite`),
  only while Running, through the relay to the same worker the guest uses.
  The request is the pinned daemon's byte for byte: its system message
  (sha256 c95de591…724b), the texts as `{"texts":[...]}` in Go's JSON form,
  temperature 0, 16384 tokens and no thinking field. A reply counts only
  under the daemon's own rules, plus decision 6: at most 10,000 characters,
  refused before anything is sent, and 90 s + 20 ms per character to
  answer. Every other ending (timed out, refused, cancelled, the model
  stopped) gives no text, never the original. The app is stricter than the
  daemon in three places the worker never reaches: a reply that is not
  UTF-8, nested deeper than 128, or naming a field twice. The log has how
  each ended and how long it took, never the text.
  `app/Tests/CloakTests/RewriteTests.swift` checks the request and about 70
  replies against the daemon's own code (`tests/daemon_reply`, which now
  also prints the request it sent and the texts it took);
  `StoppedRewriteTests.swift` drives each stopped ending through a real
  relay to `tests/fake_worker.py`.

- The relay answers requests from the app itself (`Relay.answer(to:)`), in
  turn with the guest's connections on the same worker, one at a time, so
  the app's rewrite never overlaps a guest call. Cancelling one that is
  still waiting means it never reaches the worker; at the worker, the worker
  is told to stop. A worker lost on it is replaced as for a guest call.

- Stage 5: a live run of the app with the small lead (14 November),
  written up in docs/plan.md: Start reached Running in about 8 s from Paused
  (10 s with the app closed), three `cloak verify` runs each sent a real
  rewrite through the guest, the daemon and the worker, and the whole
  product peaked at 6.72 GiB. An extra file in the model's folder gave "The
  model has changed"; Quit from Running stopped everything within 4 s. The
  Details window shots in `docs/shots/` show the small lead, light and dark.

- Stage 3: the EVAL01 development screen on the small lead again, on the
  one-engine tree (14 November), recorded in
  evidence/stage3/small-lead-gguf-grammar/ and written up in docs/plan.md:
  the same 16 texts byte for byte as the first run, 9 of 16 passed, median
  0.82 s, whole product 6.67 GiB at its peak.

- `tests/test_guest_path.py`: the long rewrite that the cancel and the
  worker kill aim at is now one message of 120 short texts, which the
  stand-in on llama.cpp rewrites in about 12 s. The old long text took about
  1 s there, so both came after the rewrite had ended and the two checks
  failed.

- The app runs the small lead: its manifest names `small-lead-gguf-grammar`,
  shown as Qwen 3.5 9B, on a Mac with Apple silicon and at least 16 GB
  (it was the stand-in and 32 GB). Details shows the release and the model
  in plain words; the build moved to Technical details. A model folder that
  is not exactly the pinned files now needs attention with "The model has
  changed. Reinstall the model, then start again." (`model_changed`), where
  it said the model couldn't load and to start again. The app still does not
  download the model; README.md says how to fetch it and how to repair it.

- One engine (decision 8, 14 November): the MLX worker (`worker/`), its
  install script and `tests/test_worker.py` are deleted. The llama.cpp worker
  in `llama-worker/` is the only one, and every model it runs decodes under
  the reply grammar. `reference/models.json` keeps three models a worker
  runs, `small-lead-gguf-grammar`, `small-challenger-gguf-grammar` and the
  stand-in `standin-gguf-grammar`, with no `engine` field; the other
  candidates and the MLX conversions are deleted, and their records stay in
  `evidence/`. The worker exits with status 3 when the model folder is not
  exactly the pinned files. Its checks are one file,
  `tests/test_llama_worker.py`.

- Stage 3: the EVAL01 development screen on the small lead, both engines
  (14 November), recorded under evidence/stage3/ and written up in
  docs/plan.md: 9 of 16 on llama.cpp with the grammar, 10 of 16 on MLX,
  most misses exact-string ones. Engine choice: llama.cpp with the grammar.

- Stage 3: the small lead on llama.cpp under the bounded reply grammar
  (14 November) is recorded in evidence/stage3/small-lead-gguf-grammar/ and
  written up in docs/plan.md: 40 of 40 ordinary messages rewritten, median
  1.12 s, 95th percentile 3.28 s, whole product 6.79 GiB at its peak. A
  candidate record; it closes no gate.

- Stage 3: the stand-in under the bounded reply grammar (14 November) is
  recorded in evidence/stage3/standin-gguf-grammar/ and written up in
  docs/plan.md: 39 of 40 ordinary messages rewritten against 38 under the
  first grammar, e06-10 now rewritten in 0.69 s instead of running to its
  time limit, and e06-36 still a word runaway. Development only.

- `docs/plan.md`, "Stage 5 so far": removing the boot files a killed app
  left, at each launch, now stands under what exists; it still stood under
  what does not, though it was built on 13 November.

- Screenshots of the app in each of its states, in `docs/shots/`: the
  Details window light and dark, the menu and the status icon dark. The
  plan's "Stage 5 so far" records the pass behind them: the names VoiceOver
  reads, the menu's shortcuts, Pause and Quit during a start, and what is
  not shown yet (the Tab order with Keyboard navigation on, where Technical
  details likely cannot be reached).

- The app: VoiceOver can now open and close "Technical details" in the
  Details window. In the window's form, the disclosure offered VoiceOver no
  action to press.

- The reply grammar (decision 9) allows at most 16 white space characters
  at a time between JSON tokens, where it allowed any number, so a reply
  can no longer run on in white space until its deadline (the small lead's
  e06-37, the stand-in's e06-10). Removing the white space, as first
  planned, changed 35 of the stand-in's 40 EVAL06 replies and sent six into
  word runaways; bounded, 39 are the same bytes as without a grammar and
  e06-10 now closes its reply. New grammar hash in the three grammar
  entries of `reference/models.json`, so they are new configurations; the
  llama worker is rebuilt with it. New check in
  `tests/test_llama_worker.py`: no white space between tokens runs past 16.

- tor's SOCKS port is now a socket file in a folder only you can open,
  made for each start and removed once tor stops, for `cloak-host` and the
  app alike. Before, it was a port on the Mac's loopback, which any program
  on the Mac, of any user, could use to send its own traffic through Tor
  while tor ran. Nothing of tor's listens on the network now. The guest,
  the daemon and torsocks are unchanged, and each conversation still gets
  its own circuit: the host's relay passes tor's answers back in the form
  tor gives on a network port, which torsocks needs. Other programs you
  run yourself can still open the socket. New check in
  `tests/test_tor_path.py`.

- The app can open at login: one switch, Login, in the Details window,
  off until you turn it on, which adds the app to the system's login items
  (System Settings opens if it needs your approval there). The app opened
  at login is Paused, as at every launch, and starts nothing until Start.
  New check in `swift test --package-path app`.

- The app: Pause or Quit while the worker loads its model now takes effect
  at once; the worker is stopped there and then. Before, the app waited
  for the load to end first. Tor's bootstrap and the guest's boot already
  stopped at once. New check in `swift test --package-path app`.

- The app's Details window now comes to the front and takes the keyboard
  when it opens from the menu, chosen with the mouse or with Command-D in
  the open menu. Before, it could open behind the app in
  front, since a menu-bar app is never the app in front. While the window
  is open the app shows in the Dock; closing it (its close button,
  Command-W or Escape) makes it a menu-bar app again, still running.
  Checked with real clicks on the status item and real Command-D presses
  in its open menu.

- Stage 3: the small lead on llama.cpp with the reply grammar (14 November)
  is recorded in evidence/stage3/small-lead-gguf-grammar/ and written up in
  docs/plan.md: 39 of 40 ordinary messages rewritten, none malformed, one
  runaway timed out; median 1.09 s; whole product 6.74 GiB. No gate closes
  on it. The weights were deleted afterwards.

- The app's guests now write their boot files, which hold the relay's
  channel token and the rewriter key while a guest starts, in a folder of
  the app's own, `control/boot/` in its Application Support folder, and
  each launch first removes every guest's folder a killed app left there,
  and nothing else; if it cannot, the app says it can't open. Before, they
  stayed in the temporary folder until the system cleared it.
  `cloak-host` still writes them in its temporary folder. New check in
  `swift test --package-path app`.

- `scripts/fetch_model.py`: a download cut short stops the run and keeps
  its `.part`; the next run asks the server for the rest only (an HTTP
  Range request), and starts the file again if the server sends it whole.
  Before, every run fetched each file from its first byte, and a
  connection the server closed early left a short file set aside as
  `.bad`. New `tests/test_fetch_model.py`, against a local server.

- `docs/state-machines.md`: the llama worker's one rewrite (section 1a),
  with its grammar step.

- Decision 9: the reply grammar, as candidates of their own. The llama
  worker can decode under a grammar, `reference/rewrite-reply.gbnf`,
  through llama.cpp's own grammar sampler: `{"texts":[...]}` with as many
  texts as the request holds, which the worker sets from each request, and
  any white space and text the daemon's check takes. It differs from the
  daemon only in taking the key spelled `"texts"`, once. Decoding stays
  greedy, the daemon's check is unchanged and nothing repairs a reply. A
  model entry pins the grammar by sha256 (`grammar` in
  `reference/models.json`); the worker is built with it and refuses any
  other; an MLX model's entry cannot carry one. New entries:
  `small-lead-gguf-grammar` and `small-challenger-gguf-grammar`, the
  GGUF pair's files under the grammar, which join the candidates (eight
  now), and `standin-gguf-grammar` for development. Records carry the
  grammar's pin in their configuration. Entries without a grammar decode
  as before, byte for byte. On the stand-in
  (`evidence/stage3/standin-gguf-grammar/`): the four-turn conversation
  the daemon refused is now accepted, and EVAL06 is again 38 of 40, each
  reply as before, with e06-10 now running on to the time limit instead of
  malformed. New checks: `tests/test_llama_worker.py` judges replies with
  the daemon's own check, built with Go from the pinned daemon source
  (`tests/daemon_reply/`), and `tests/test_worker.py` runs its checks on
  the llama worker under the grammar too.

- Both workers: the hash check before the model loads now lets go of each
  8 MiB block of a file once it is hashed. Before, the llama worker kept
  every block until its load had ended, so it held the model file beside
  the loaded weights: the 9B on llama.cpp peaked at 11.54 GiB over its
  life (whole product 9.11 GiB, and 10.63 GiB in the worker-loss boot,
  over the 10 GiB line) against 6.6 to 6.7 GiB after its rewrites. On the
  GGUF stand-in, the stage 4 repeat before and after
  (evidence/stage4/standin-gguf/) gives the same 39 outcomes and texts
  byte for byte, the worker's peak falls from 3.45 to 2.07 GiB and the
  whole product's from 3.42 to 2.64 GiB. The 9B was not run again.
  docs/plan.md ("Memory on llama.cpp") also records what was found and
  left: the allocator's hold on freed load buffers, the stand-in's word
  table held twice, and each rewrite's context.

- Stage 3: the small lead's first run on llama.cpp (14 November) is recorded
  in evidence/stage3/small-lead-gguf/ and written up in docs/plan.md: 27 of
  40 ordinary messages rewritten, 13 stopped malformed, whole product
  9.11 GiB. On both engines the malformed replies close the JSON wrongly.
  No gate closes on it. The weights were deleted afterwards.

- Stage 3: a development run of the GGUF stand-in on llama.cpp (decision
  8) is recorded in evidence/stage3/standin-gguf/ and set beside the MLX
  stand-in's latest run in docs/plan.md: 38 of 40 ordinary messages
  rewritten against 24, median 0.37 s, the whole product's peak 3.27 GiB
  against 2.90 GiB. Development only; it counts toward no gate.

- Stage 5 has started, with a development build of the app's core. One
  supervisor (`app/`) checks the Mac and every installed part against the
  bundle's manifest, starts tor, the worker and a check guest, watches tor
  and the worker, and stops everything through one shutdown. Its six states
  are one state machine (docs/state-machines.md, section 9). Any failure
  ends in Needs attention with a reason code, everything stopped and
  nothing restarted; every launch, sleep and relaunch leaves it Paused. A
  menu-bar app, `Regents Cloak.app`, and the `cloak` command (`status`,
  `start`, `pause`, `resume`, `stop`, `verify`, `doctor`, with versioned
  JSON) drive the same supervisor over an owner-only local socket. It runs
  only the development stand-in, labelled as such, and has no sessions,
  payment, wallet or cover. `app/build.sh` builds it, signed ad hoc. The
  host's parts are now a library (`host/Sources/CloakHost/`) used by the
  app and by `cloak-host`, whose command line is unchanged. A lost worker,
  a finished worker and tor now each get 10 seconds to exit before they are
  killed; before, the host waited for them without limit, so a worker that
  ignored being stopped hung it. New checks: the supervisor's state
  machine, its failures with stand-in processes, the JSON for each status
  and the socket's refusals (`swift test --package-path app`), and a lost
  worker that ignores being stopped (`tests/test_worker_stop.py`).

- Stage 3 kit: when the worker-loss boot's kill comes after the worker has
  already ended, the kit records the kill as not made (`killed: false`) and
  carries on; before, it stopped with an error and wrote no record. The
  GGUF stand-in found it: it rewrote the 10,000-character input, and the
  boot's last call, inside the 2 s before the pinned kill point, so the host
  had ended the worker. Each kill now notes `killed` beside
  `call_was_open`, and the printout shows both.

- Stage 3 and 4 kits: each model's `engine` picks its worker (decision
  8). `scripts/drive_worker.py` starts the installed worker of the model's
  engine (its `--worker` option is gone). The stage 3 kit checks, runs and
  sizes that worker, records the engine and its pinned source (llama.cpp's
  commit, or the mlx-swift and mlx-swift-lm revisions) in each record's
  configuration, and reads each engine's own memory lines: for the llama
  worker, the weights' size and llama.cpp's Metal memory after the load,
  and each rewrite's context size and Metal memory. A record's memory
  figures are named for its engine (`mlx` and `mlx_memory`, or `llama` and
  `llama_memory`). The GGUF pair joins the candidate list, so both kits
  take six. `tests/test_worker.py` runs every check on both workers, each
  with its stand-in (55 checks), its altered model folders now under
  `.checks/<model>/`. New `tests/test_llama_worker.py`: the llama worker
  gives the model the same prompt tokens as the MLX worker on six requests,
  chat markers in the text among them; each worker refuses the other
  engine's models; the llama worker links no network or server code; it
  logs numbers only, and llama.cpp writes nothing.

- Stage 2: the llama worker (decision 8). `llama-worker/` builds
  `cloak-rewriter-llama`, a drop-in for the MLX worker: the same frames,
  command line, replies and pinned-file check, signed into the App Sandbox
  with the MLX worker's entitlements and installed beside it by
  `llama-worker/install.sh`. It has no inference code of its own: llama.cpp,
  built from the pinned v1.0.0 source with Metal by
  `llama-worker/build-llama.sh` (llama.cpp's own CMake build, static, its
  shaders built in, without its server, tools or HTTP client), reads the one
  GGUF file into memory, renders the pinned vendor chat template with
  thinking off, and decodes greedily. Every llama.cpp setting that could
  change a result or the memory a rewrite takes is written out, and
  llama.cpp's GGML_ and LLAMA_ environment settings are cleared. Each
  rewrite gets a context of its own, sized for its prompt and every token
  it allows, so nothing carries over between rewrites. The prompt is read
  512 tokens at a time, with a check for a cancel before each chunk and each
  token; a second request while busy, a bad frame or the end of the channel
  stops the rewrite first, then the worker. It logs numbers only, among
  them the weights' size and llama.cpp's Metal memory; llama.cpp's own log
  is dropped but for errors while loading. The frames, the daemon's
  request, the replies and the model pins move from `worker/` into
  `rewriter-kit/`, one local package both workers use, and each worker
  refuses a model pinned for the other engine. Each install script also
  builds a check tool that prints the prompt tokens its worker gives the
  model.

- Stage 1: llama.cpp joins as a second rewriter engine, for a measured
  choice (decision 8, Sean, 13 November). llama.cpp release v1.0.0 (commit
  b1b770d9) is pinned in reference/sources.json, and three GGUF models are
  pinned file by file in reference/models.json: a development stand-in,
  `standin-gguf` (Unsloth's Q4_K_M of Qwen3.5-2B), and two candidates,
  `small-lead-gguf` (Unsloth's Q4_K_M of Qwen3.5-9B) and
  `small-challenger-gguf` (Google's own Q4_0 GGUF of Gemma 4 12B), each
  with the vendor chat template its MLX twin uses. Every model a worker runs
  now names its `engine`, `mlx` or `llama`. scripts/pin_models.py takes one
  file of a repository that holds several (`only`); rerun, it reproduces
  the file byte for byte. reference/models.md records sizes, licences and
  provenance: no vendor GGUF exists for the Qwen models, and Google's GGUF
  is a different checkpoint from the MLX conversion's. docs/plan.md records
  decision 8, a departure from spec section 1 and MAC02 for the experiment
  only: exactly one engine ships and the other is deleted. AGENTS.md's
  one-implementation rule names that exception.

- Stage 3: the small lead's first feasibility run ("run 3", 13 November) is
  recorded in evidence/stage3/small-lead/ and written up in docs/plan.md.
  The whole product peaked at 7.22 GiB against the 10 GiB line; 36 of 40
  ordinary messages were rewritten and 4 stopped malformed; median 1.08 s.
  No gate closes on it. The weights were deleted afterwards.

- Stage 2 and 3: memory. The worker gives MLX's cache back to the system
  after loading, before its first request (on the stand-in, 0.83 GB of
  loading leftovers), and logs MLX's own active, cache and peak memory, as
  numbers only, after the load and with each rewrite. The host now waits for
  a lost worker to exit before it starts the next one, so two workers never
  hold the model at once; the stage 3 kit's tap likewise exits only after
  its worker. The kit's samples add up every worker process alive, read the
  host's tor as its own figure, and count both in the whole-product peak;
  each record keeps MLX's figures per load and per call. The samples' shape
  changed outright (`workers` by pid, and `tor`, in place of `worker` and
  `worker_pid`). New checks: a lost worker has exited before its
  replacement starts; a terminated tap exits only after its worker; the
  sampler reads every worker alive and the host's tor; a window sums
  workers alive at once and counts tor. The stand-in's outputs are byte for
  byte the same before and after (13 development items, three runs each),
  and a stand-in feasibility run after the change peaked at 2.90 GiB for
  the whole product, development only.

- Stage 1: two smaller candidates join the lead and the challenger (decision
  7, Sean, 13 November): the small lead, `mlx-community/Qwen3.5-9B-4bit`,
  and the small challenger, `mlx-community/gemma-4-12B-it-4bit`, each pinned
  file by file in `reference/models.json` with the vendor checkpoint it was
  made from (`Qwen/Qwen3.5-9B`, `google/gemma-4-12B-it`) and, as decision 1
  says, taking its tokenizer and chat template files from that vendor. The
  six earlier entries are unchanged. `reference/models.md` records their
  sizes, licences and provenance findings. The stage 3 and stage 4 kits take
  the four candidates from one list, `GATE_MODELS` in `scripts/stage3.py`.
  `docs/plan.md` records decision 7, a departure from spec section 1, which
  names two candidates: the memory pass line is 10 GiB for the whole running
  product (9.3 GiB the aim), one model still ships, each small candidate
  faces stage 4 from scratch, and the protocol's confidence split, which
  assumes two candidates, must be re-declared before any holdout opens.

- The repository is private on GitHub at regents-ai/cloak; `AGENTS.md` now
  says agents commit and push to main, and that public release, signing
  keys and notarization remain Sean's.

- Stage 2: tor keeps its state between runs. Its data folder is no longer
  a new temporary folder removed when tor stops, which made every boot pick
  new entry guards and bootstrap from nothing; it is one lasting folder the
  host is given with the new `--tor-data` flag, created owner-only if
  missing and never removed, so tor keeps its entry guards as the Tor
  Project recommends and later starts bootstrap from what it saved (in one
  measurement, 9.52 s for a first start and 2.41 s for a second). The
  stage kits use `~/Library/Application Support/Regents Cloak/tor`; the
  checks pass scratch folders. A second host on the same folder gets a tor
  that exits after 5 seconds (tor's own lock), and its guest's tasks stop at
  their Tor route. New check: a second start reuses the folder and its
  state file. `docs/plan.md` also lists, as a known gap, that tor's SOCKS
  port serves every program on the Mac while tor runs, until Cloak is
  packaged as an app.

- Stage 2: the host's 90-second limit for tor now covers its whole start,
  counted from tor's start: the SOCKS port line as well as the bootstrap
  line, read on one thread with one wait. Before, the wait for the port had
  no limit, and a tor that hung before opening it hung the host; now that
  tor is stopped and the host fails before the guest starts, as when tor
  exits before its port opens. And once tor has stopped (it exited, or the
  host stopped it at the limit), the host's Tor relay connects nothing to
  its port, which another program on the Mac may then take: each guest
  connection is closed without a byte, and the relay's open connections to
  tor are shut. Before, the relay still connected guest Tor traffic to the
  freed port. The guest sees no change: the task stops at its Tor route
  ("no direct fallback was used"). Two new checks in
  `tests/test_tor_path.py`: a stand-in tor that never opens its port, and a
  listener that takes a stopped stand-in's port and receives nothing.

- Stage 2: the host starts the guest only once tor says it has bootstrapped
  ("Bootstrapped 100% (done)" in tor's own log), so a task at the start of a
  boot passes its Tor route; before, it stopped there, as tor refuses every
  request for its first seconds. A cold start is longer by tor's bootstrap
  (7.4 s in one run). A tor that exits while bootstrapping, or has not
  finished 90 seconds after it started (the default of the Tor Project's
  stem library for the same wait), is treated as gone: the host stops one
  still running, the guest starts, and every Tor connection fails; nothing
  is retried or routed another way. The stage 3 record gives tor's
  bootstrap as its own figure; the first result after the host started now
  includes it. Two new checks in `tests/test_tor_path.py` (a task started
  with the host; a tor that never bootstraps), the stopped-tor check now
  covers one that exits while bootstrapping, and the live check no longer
  waits for tor itself.

- Stage 2: the input limit and deadline of decision 6 (Sean, 12 November).
  A user turn of more than 10,000 characters (Unicode scalar values) is
  refused before any call, with a message giving its length and the limit;
  this replaces the 128 KiB input limit. Each rewrite call gets 90 seconds
  plus 20 ms a character (110 s at 1,000 characters, 290 s at 10,000) in
  place of a flat 90 seconds. The daemon's files are patched into copies at
  build time (`guest/daemon/rewriter.patch`, `guest/daemon/server.patch`);
  the pinned source is untouched. A departure from the spec's limits by
  Sean's ruling, recorded in `docs/plan.md` and
  `reference/rewriter-contract.md`. The stage 3 kit pins the new
  `reference/eval05-cap-inputs.json` beside EVAL05, which is unchanged, and
  sizes each boot's time limit by the new deadline; the stage 4 kit refuses
  a holdout text over the limit.
- Stage 2: Tor's way out of the guest (decision 5). The host runs the Tor
  Project's tor 0.4.9.16 (macOS expert bundle 16.0.1, pinned by size and
  sha256 in `reference/sources.json`, unpacked and signed by the new
  `host/build.sh`) as its child, with the reference's settings, its SOCKS
  port on a free loopback port and its state in a private folder removed
  when it stops. The guest still has no network device: its Tor port,
  `cloak-tor-port`, carries each connection over vsock to the host, which
  passes only a SOCKS5 greeting on to tor and closes anything else. A Pi
  task now passes its Tor route and stops at the wallet companion, which is
  not built. A tor that stops or cannot reach the network stops the task.
  The agent check's route observer is gone; the checks use a stand-in tor
  (`tests/fake_tor.py`) instead. Four checks in `tests/test_tor_path.py`,
  one of them on the public Tor network. A first build put tor's SOCKS port
  on a socket file, where tor answers in a form torsocks misreads, and TLS
  through Tor failed; found by the live check and moved to loopback. The
  stage 3 and stage 4 kits now run tor on the public Tor network in each
  boot, and the stage 3 record keeps tor's hash and size.
- Stage 2: a worker that stops for a protocol fault (a second request while
  busy, an unknown or oversized frame, input cut inside a frame) now stops
  the rewrite in progress first, answers it as cancelled and exits with
  status 2; before, it exited mid-rewrite and crashed (exit status -11), as
  at shutdown before the fix below.
- Stage 2: a worker still rewriting when the host shuts down now stops that
  rewrite, answers it as cancelled and exits cleanly; before, it crashed
  (the lead's main boot ended with its worker at exit status -11).
- Stage 3: a stand-in feasibility run after the cancellation and worker loss
  fixes (development only, counted toward no gate) is in
  evidence/stage3/standin/; the probe after the killed worker is now
  rewritten by a new worker, and docs/plan.md records its figures.
- Stage 2: a cancel now stops the worker while it reads a long prompt; before,
  it waited for the whole prompt (217 s for 128 KiB on the lead), and the
  rewrites queued behind it ran out of time. A lost worker now fails only the
  rewrite it had, never sent again, and the host starts a new worker from the
  same program and pinned files for the next one; before, every later rewrite
  in that boot failed. A new worker that cannot start still fails every later
  rewrite. The stage 3 record lists each worker process in a boot.
- Stage 3: a stand-in feasibility run with Pi and the daemon's local API in
  the guest (development only, counted toward no gate) is in
  evidence/stage3/standin/; docs/plan.md records its figures.
- Stage 2: Pi 1.3.0 runs in the guest inside the reference wrapper
  (bubblewrap with torsocks) as its own user, talking to the daemon's own
  local API, which now runs in the guest and rewrites through the adapter.
  The guest still has no network device and no Tor: each model request is
  rewritten, then stops at Tor route preparation. The host gives the guest
  an entropy device, which only carries random bytes in. Six checks in
  `tests/test_agent_path.py` cover the rewrite, conversation isolation, a
  bad rewrite, a lost worker and what the sandbox can reach.
- Reference wrapper: the sandbox now puts Pi's provider file where Pi reads
  it (`~/.pi/agent/models.json`); before, Pi refused the `zkapi` provider.
- Stage 2: Node.js 24.22.2 for Pi in the guest is pinned by size and sha256 in
  `reference/sources.json`. `scripts/fetch_sources.py` downloads a pinned
  file once, after a free disk check, and keeps a mismatch aside; with
  `--check` it only verifies what is already on disk.
- Stage 4: the stand-in proof of the qualification kit (development only,
  counted toward no gate) is in evidence/stage4/, and docs/plan.md records
  what was built, how the kit reads the protocol, a conflict found in the
  protocol's sign-flip claim, and what only a person can supply.
- Stage 4: the qualification kit. `scripts/stage4.py` pins and checks the
  fidelity (EVAL02) and privacy (EVAL03) holdouts, rewrites a set through the
  stage 3 path, makes the blinded fidelity review, and scores a candidate
  against the reference under the frozen protocol: Tango's paired interval
  for fidelity, the exact writer sign-flip bound for attribution and
  linkage with the character n-gram attack, each at 97.5 % one-sided with no
  positive margin. It also measures run-to-run variation and sizes the
  fidelity holdout from development rates. Holdout text stays outside the
  repository; only pins and content-free scores are kept here. Added two
  development sets, never holdouts, and checks of the kit's logic.
- Stage 3: the feasibility kit. `scripts/stage3.py feasibility <name>` writes a
  candidate's stage 3 record (EVAL05, EVAL06, EVAL07) through the real path, and
  `scripts/stage3.py eval01 <name>` runs the development screen. Added the fixed
  synthetic EVAL05 inputs and EVAL06 messages, pinned by hash before any candidate
  ran, a copy-only tap that keeps each call's raw reply, and checks of the kit's
  logic. The stand-in proofs (feasibility and EVAL01, development only,
  counted toward no gate) are in evidence/stage3/standin/ and their figures
  in docs/plan.md.
- Stage 3 kit: times now use the clock the unified log uses, which keeps
  counting while the Mac sleeps, so the worker's own timings land on the
  right call; and the guest's virtual machine is found as the one that
  appeared after the host started, so its memory and CPU are recorded.
- Stage 3 kit: when it is stopped from outside, by a watcher or a person,
  it now stops its guest and its log reader and removes its scratch files,
  and writes no record.
- Progress lives in docs/plan.md; the `bd` instructions are gone from the readme
  and AGENTS.md.
- Adopted spec v0.4 in place of v0.3: a native Mac rewriter with a smaller
  model, six stages and gates A01 to A26. Plan, rules and readme follow it.
- Stage 1: captured the rewriter contract; it is identical at both daemon pins.
- Stage 1: pinned every file of the reference model, both candidates and their
  vendor checkpoints, with a script that records them without downloading
  weights. Found that the lead conversion splits words differently from Qwen's
  own tokenizer and that the challenger conversion has Google's chat template
  from before a fix.
- Stage 1: drafted the evaluation protocol.
- Stage 2: pinned a small development stand-in model (Qwen3.5 2B, 4-bit,
  same model code as the lead) for building the worker, and added a script that
  downloads a pinned model and checks every file. The stand-in is never
  evaluated and never ships.
- Stage 1: proposed values for the evaluation protocol's open items (attacks,
  intervals, confidence, sample size, repeat runs); they need sign-off.
- Recorded Sean's decisions of 30 October: candidates use their conversion's
  weights with the vendor's own tokenizer and chat template; no 32 GB Mac is
  tested, so 32 GB support stays unmet and at most a limited 48 GB pilot is
  possible.
- Stage 2: added the native rewrite worker. It loads a model only after every
  file matches its pin, applies the model's own chat template with the pinned
  settings, decodes greedily, runs one rewrite at a time, and answers in the
  shape the daemon reads. A cancel from the supervisor stops the rewrite; any
  protocol fault stops the worker. Twenty functional checks cover refusals,
  the token limit, cancellation, a second request while busy, bad frames and
  tampered model files.
- Stage 2: added the guest and the host. The guest is a minimal Linux image
  with no network device in which the daemon's own rewrite code calls a small
  adapter; the adapter forwards each request unchanged over one token-checked
  virtio socket to the host, which relays it to the worker. Sixteen checks
  drive the whole path: unchanged requests, nine kinds of bad reply refused,
  cancellation, the daemon's deadline, and a lost worker.
- Stage 2: the worker now runs in Apple's App Sandbox with no network and
  reads files only in ~/Library/Application Support/Regents Cloak/models/,
  where models are now downloaded. Its model pins are built into it, so the
  signed worker decides what it loads. worker/install.sh builds, signs and
  installs it. New checks show the network is refused and folders outside the
  models folder cannot be read.
- Decision 1 in the model pins: each candidate's file list now takes the
  vendor's tokenizer and chat template files from its vendor checkpoint, and
  the download script fetches each file from where it is pinned. Both
  candidates are pinned with thinking off. Re-recording from the hub changed
  no other byte.
- Froze the evaluation protocol with every proposed value, by Sean's sign-off
  of 30 October.
- Stage 2: named every staged process in the code and listed them in
  docs/state-machines.md. Doing so found and fixed three faults in the host:
  a worker that died between rewrites ended the host instead of failing the
  next rewrite; a client that gave up before the worker had its request lost
  its cancel, so the abandoned rewrite ran on and the next one failed at the
  daemon's deadline; and the secret boot files were written before the guest
  was checked, so a failed check would have left them on disk. The guest now
  waits for the adapter to say it is ready instead of polling for up to five
  seconds. Two new whole-path checks show the first two faults fixed.

- Started the repository for the Regents Cloak Mac app, with spec v0.3, the
  plan and gates A01 to A19.
- Stage 1: pinned the reference sources (the post's zkAPI daemon commit, the
  spec's later snapshot, Pi 1.3.0) with a fetch script that verifies every pin.
- Stage 1: rebuilt the daemon at the post's commit; its own checks pass.
- Stage 1: reconstructed the unpublished Pi sandbox wrapper and a Linux host to
  test it. Found that programs which skip torsocks reach the internet directly.
- Stage 1: the reconstruction is now the Regents reference, by Sean's ruling.
- Agent rules now require the macos-app-skills for all Mac app work, each
  mapped to the stage it serves and the spec limits that win over it.
- Stage 3: the lead candidate's first feasibility run is recorded (12 November).
  40 of 40 ordinary messages rewritten, median 5.17 s against a proposed 5 s;
  inputs of 16 KiB and more stopped at the 90 s limit; the worker peaked at
  20.50 GiB. No gate closes on it. The weights were deleted afterwards.
- Sean's rulings of 12 November recorded: the stage 4 kit's stricter readings
  stand, a zero privacy bound from no-difference writers is not a pass, and
  Tor leaves the guest the reference's way.
