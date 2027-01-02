# Work with Cloak on this device

This page and [Import earlier chats](/docs/cloak/legacy) cover the Cloak 0.12.0 native desktop app across macOS, Windows, and Linux. Some controls differ by platform or installed optional pack. You can read the whole guide offline.

## Find your way around

[Quill](cloak://quill) opens your current chat. Pick another section without starting a new conversation.

- [Today](cloak://quill/today) shows work completed in the last 24 hours and requests waiting for you.
- [Agents](cloak://quill/agents) holds requests, active tasks and receipts. Use **Apps** to manage connections and permissions.
- [Memory](cloak://quill/memory) lets you open, correct or erase forecasts you saved on this device.
- [Predict](cloak://quill/predict) lets you match your messages and model replies to markets. Each source is optional. Amounts are simulated.
- [Research](cloak://quill/research) opens Yukon, Patchbay and Techtree.

Open [Money](cloak://money) to find accounts, payments and privacy tools. The **Coinbase for Agents** card in Work opens the same [Coinbase account](cloak://money/coinbase). You see requests for the selected Coinbase profile. Check the profile, amount and destination before approving a request.

## Turn off cloud {#turn-off-cloud}

Open [Settings → General](cloak://settings/preferences) and choose **Local only**. Check the connection status before you start a chat. To pause online features for the current session, turn on **Offline Session** or **Strict offline**, depending on the build. Turning it off returns you to the previous connection setting.

Open [Models](cloak://local/models) to see what is installed. If a model needs a download, you can still read saved conversations and review changes offline.

## Ask or Agent {#ask-vs-agent}

Use **Ask** to answer a question about a message or an attachment. Use **Agent** to work on a folder. Choose the project folder first. If you see **Try a sample**, you can practice with a separate example project.

Check the folder name and the files in scope. Where file suggestions are available, type **@** and part of the name. Select a match or press Escape to keep typing. If you later remove access, old replies may still quote a file.

Choosing a folder lets Cloak read eligible files locally. Before sending anything to a provider, check the destination and content in the review. Stay in local mode if you want the material to remain on this device.

## Talk or dictate in Quick Bar {#quick-bar-dictation}

1. Open [Local → Voice](cloak://local/voice) on macOS 26 or later with a local model ready. Choose **Play example** to hear a question about a sample agreement. The microphone stays off.
2. Tap the microphone. Allow microphone access if asked. Ask “How many weeks is that?” and pause. A single check means sent. Two mean answered.
3. Keep talking or interrupt the reply. The microphone stays on when you switch apps. Click the menu bar wave to stop from any app. In Cloak, choose **Stop voice** or press Escape. You can also say “Stop listening.”
4. Use **Show conversation** for the full thread. Edit a reply and save it to Private Inbox if you want to keep it there.

With Cloak in front, ask “What can you do here?” Say “Tabs” to hear the choices.
Choose by name or position, or describe the one you need. Say “Next” to move the ring.
You decide whether to click. Move the pointer or switch pages to clear the choice.

Say “Wait” to interrupt a reply or “Stop listening” to end the call. Ask “Which tools can you use?” to check access.
In **Local only**, open an authorized Agent project before starting voice. Name the file, for example “Ask Nanocode to read README.md and summarize it.”
Say “Team status” to hear progress or “Stop the task” to cancel. Review edits and external handoffs yourself.

On Mac, **Quill → Agents → Agent controls → Start voice control** uses Accessibility to press named buttons in one window.
Switch to that window and say “Click Next.” Say “Cancel” to clear pending steps or “Stop” to end control.
Switching away or reaching five minutes ends the session.

Hold **Control+Shift+Space** to dictate a draft without sending. Locking Cloak or your Mac ends the call. Windows and Linux support typing.

For offline transcription, choose **Local → Voice → Speech to Text → TinyASR → Download** in Normal Web.
Once installed, the pack handles WAV files in English, Spanish, Italian and Portuguese. On macOS 26 or later,
it also handles live dictation in those languages. You can keep typing after the final word appears.
Turn on **Reduce Motion** to hide the animated tiles.

In [Local → Voice](cloak://local/voice), save a note before asking a local model for a summary and tasks. If a recording ends early, check the transcript before saving. Choose two different languages to translate text offline.

## Delegate one task from a local agent {#delegate-a-task}

1. Open [Connected Apps](cloak://apps/apps) and start the listener. Under **Coding Agents**, connect the tool you use. For another client, choose **Add Local App** and copy its MCP settings before choosing **Done**.
2. With a local model ready, call `cloak_delegate` over MCP or pipe a prompt to the bundled CLI. For example, with Codex connected, run this in a terminal.

```sh
echo "Summarize the differences between a draft and a queued question." | cloak agents delegate --app codex --json
```

3. Review the request in Cloak. Match `activityId` to [Live Activity](cloak://apps/activity) and check `selectedRoute` and `selectedModel` before using the reply. Treat the answer as a suggestion.

In **Events**, search for the app name or a status such as **Blocked**. Choose **Permissions** to see access decisions. In **Routing**, select a request to read its receipt and copy the full request ID. A blocked request shows the destination the app asked for.

To try masking without sending a request, open **Apps & Rules → Secret Firewall & Neural PII**. Enter a made-up name in **Private words**, then choose **Preview**. You can also enter a message containing that name. These words apply only to the preview. Leave both fields blank to try the built-in example.

The default is local. For a cloud-enabled connection, add `--target cloud --provider openrouter` and choose a model with `--model`. Boundless Base payments use the pinned app’s chat endpoint with owner approval. Never repeat a request with an uncertain charge.

Use `--data-dir` to choose a running profile. Check it with `cloak capabilities --data-dir PATH --json`. A supported provider still needs permission. To stop new requests, pause the app. Disconnect it to revoke its key.

## Agent Firewall {#agent-firewall}

Open [Apps → Agent Firewall](cloak://apps/permissions). Each connection has two independent options.

- **Text replies only** blocks structured tool calls in model replies. Use it to ask for advice without requesting actions.
- **Keep tool results local** is on for new connections. Existing connections keep their settings.
  It stops a cloud request if a tool result appears anywhere in the conversation. For example, after a file read,
  continue with a local model or start a new chat. Text pasted into a regular message counts as a message.

Cloak checks every tool call against the tools offered for that request. If any call falls outside the selection,
Cloak withholds the whole group. In [Live Activity](cloak://apps/activity), **Reply blocked** means the model
received the request. A provider may charge for it. Earlier streamed text may already be visible.

In **Context access**, revoke grants you no longer need. In **Apps & Rules**, limit cloud spending or pause a connection.
A connected client can read its own settings in the `agentFirewall` field of an authenticated `GET /v1/context/capabilities`.
The model cannot change those settings through that endpoint.

These controls cover requests through Cloak. A tool's name alone cannot tell you whether its arguments are safe.
In external apps, limit files to the project, review changes, restrict commands and network destinations,
and require approval for installs and payments. Check the same permissions for any agents they start.

## Give an agent a task {#assign-a-task}

In [Apps & Rules](cloak://apps/apps), find your agent under **Coding Agents** and choose **…**.
If you see **Add MCP**, choose it and reopen the agent. For an agent with **Export MCP**, use the exported settings in a compatible client.
Copy one example and paste it into the agent’s chat.

- **Discover Cloak** asks for three things the agent can do and the permission each needs.
- **Use local AI** asks a local model to name a focus timer. Copy again for a fresh task ID. Replace the last sentence with your task and review any request in Cloak.
- **Use integrations** finds the tool for listing notebooks without opening them.

Copying an example leaves your permissions and model settings unchanged.
Open **Technical details** to see configuration files and backups.

**Who sees the answer?** The app that starts the task receives the answer, even when a local model does the work. If that app uses a hosted assistant, its provider may see the answer too. Keep sensitive inputs and results out of delegated tasks.

For a cloud-enabled app, choose **Technical details → Copy cloud prompt**. Give your agent the exact provider, model and budget. A pinned app can use only its selected provider. In a connection that allows several providers, paste this example and fill in the two model names and spending limit.

> Keep your model. Use only Cloak for two subagents. Ask me for the two allowed provider and model pairs and my budget before starting. Have one suggest a launch headline and the other suggest a shorter alternative. Use cloak_assign once per task with a new taskId, target cloud and the same ordered roundRobin list. Report each route and result. Stop if a request is blocked. Never change permissions or repeat a charge.

Each new task takes the next turn. A follow-up or review stays with the same provider and model. Status checks and retries of the same task ID do not move the rotation forward. To require a specific OpenRouter host, use `openrouter/darkbloom` or `openrouter/io-net` with a model that host serves. OpenRouter receives the request too. A host restriction cannot override your allowed hosts or retention settings.

If your agent works better with fewer tools, add `--compact` to its local `cloak mcp-bridge` command.
For example, a connected Codex installation can use `cloak mcp-bridge --app codex --compact`.
For local HTTP clients, append `?compact=1` to the MCP address. Leave it off for the full list.

The shorter list offers search, read, assign and delegate. Try searching for “list my notebooks”.
Use `cloak_use_integration` for results marked `compactRead`. Pass the intended inputs to search first to check
which permissions they need. Search leaves one-time permissions intact. For other direct actions,
reconnect without `--compact` or `?compact=1`.
If a task is waiting for approval, review it in Cloak or stop it from the same connection.

For more control, use `cloak_find_integrations` to check inputs, permissions and costs, then `cloak_assign`. Give each task a fresh ID. The same connection can check or stop it from a second terminal.

```sh
task=$(uuidgen)
echo "$task"
echo "Give two ways to check a monthly total." | cloak agents assign --id "$task" --app codex --json
```

For an example with two OpenRouter hosts, replace the local command above with this one. First check that both hosts offer the model and that you want to pay for each call. Use a fresh task ID each time.

```sh
echo "Suggest one short headline." | cloak agents assign --app codex --json --id "$(uuidgen)" \
  --target cloud --rotate openrouter/darkbloom=qwen/qwen4-35b-a3b \
  --rotate openrouter/io-net=qwen/qwen4-35b-a3b
```

- **Check** with `cloak agents assign status --id "$task" --app codex --json`. If your session ended, use the printed ID. Check activity before retrying an interrupted task.
- **Steer** with `pause`, `step` or `resume`. Pause takes effect before the next model call. Pipe new instructions into `redirect` to continue. Use `stop` to cancel remaining work. A request already sent may still cost money.
- **Guide** a running task from **Quill → Agents**. Select **Agent controls** to steer it. If Cloak closed during a task, check **Activity** before asking again. Save the answer in your agent if you need it later. History keeps the status and activity references.
- **Review** worker changes before applying them. Reopen the review if the files change. Unreviewed changes stay available after a restart. A separate Nanocode reviewer receives a question without access to tools or your project folder.

Local tasks can use specific read actions you name with `--allow-tool`. Each still needs permission. For cloud tasks choose an exact provider and model. The provider receives the prompt and any follow-ups, including a review question. Each model call can incur a separate charge. Boundless on Base requires a separate payment review in Connected Apps. Use its chat endpoint instead of assigning a task. A task cannot grant itself wallet access or approve a payment.

## Keep a wallet backup {#wallet-recovery}

Before funding a new wallet, save its encrypted `.cloakvault` file off this device. Keep the passphrase separately. A copy inside the app’s data folder can disappear with the app.

Open **Cloud → Wallet recovery → Back Up or Restore**. Choose **Verify** to check the file and confirm the accounts it includes. To recover one account, select it from that list. Cloak keeps existing keys in place if the addresses conflict.

Check the account list before relying on a backup. It can include Zama and SEAL Sepolia signing keys. Keep separate recovery words for shielded accounts, including SEAL and Zcash. Never send recovery words or a passphrase to an agent.

## Compare a Tacit Pay draft {#tacit-pay}

Open **Money → Tacit** in a build with the private crypto pack. Use the recipient’s original public `tacit1…` or `bp1…` address. Enter the amount in ETH on Ethereum mainnet. Keep payment links, gift links and recovery words out of both the form and chat.

An approved local agent can check these details with `cloak_tacit_check_pay` or save the amount and comparison code to Private Inbox with `cloak_tacit_draft_pay`. Find saved reviews in **Local → Private Inbox**. The draft omits the address. Each action asks for its own permission. Choose **Allow Once** if you only need one draft.

Compare every group of the code with the one in the agent’s receipt. Stop if they differ. Even a match only shows that the inputs agree. Confirm the recipient separately. These checks work offline and cannot send ETH. **Clear** resets the form and leaves any saved draft intact.

## Keep a draft or a question {#saved-chats}

Open [Chat](cloak://chat) and check whether the conversation is saved or temporary. A draft stays in the message field. A waiting question has its own row. Review both before you send. If you see **Swap**, it exchanges the two texts and leaves the attachments in place.

When an answer ends early, read the last few lines before asking again. A partial answer can end in the middle of a sentence. If the app reports a save problem, keep the window open. Check free space and folder access, then retry. Confirm the save before quitting.

To bring in conversations from another installation, see [Import earlier chats](/docs/cloak/legacy). For a portable copy, open [Backup & Restore](cloak://local/archive) and read the list of included items. Check for saved chats in that list before relying on a backup for your conversations.

## Find earlier messages {#find-earlier-messages}

Use Find in a chat to search questions and replies. If your build offers **Conversation context**, open it to check which earlier messages the next reply can use. With **Pins only** and no pins, the next question starts without earlier replies. Changing this selection leaves the saved conversation in place.

If you see **Fork from here** on a completed reply, choose it to continue in a new chat. Check the new draft before you send. When you switch model or provider, check the conversation title too. Some builds open a separate draft for a new model.

## Where did my files go? {#where-did-my-files-go}

If you’re thinking “my changes disappeared”, start with the folder name. A sample project lives in its own folder. Return to the conversation where you reviewed the edits.

1. Compare the suggested text with the original. **Apply changes** writes the edits you accept. **Discard** drops the proposal.
2. If another editor changed a file, read that version before trying again. Use **Undo** only after checking which files it will change.
3. If saving stopped partway through, check each file before repeating anything. A file can already contain the change even when another file in the same proposal did not save.

## Linux checks unavailable {#linux-checks-unavailable}

Some projects need an isolated Linux environment to run checks. You can still read files and review proposals. An unavailable check gives no result.

Open [Offline Packs](cloak://local/offline) and look for the execution environment for this computer. If you copied a pack from another device, use **Rescan Disk** and **Verify Disk** where offered. Finding the files is only the first step.

- On Apple silicon, use the matching Mac guest pack.
- On Linux, check that the pack matches the processor and KVM is available.
- On Windows, check the Hyper-V requirements and the guest pack for that build.

## Delete a conversation {#delete-a-conversation}

Open the conversation options and choose **Delete**. Check the title, draft and any waiting questions before confirming. If a file operation is unresolved, inspect those files first. Deleting chat history leaves project files, exported copies and anything a provider already received in place.

To change whether new conversations are saved, open [General settings](cloak://settings/preferences). Changing the default leaves earlier saved conversations alone.

## Onefold guides and offline packs {#onefold-and-offline-packs}

Review preferences and guides in [AI Profile](cloak://local/profile) before enabling them. Turning off a guide changes what later messages can use. Earlier replies can still reflect that guide.

For offline pack transfer, use [Offline Packs](cloak://local/offline) to check what is present on this device. For a local model, open [Models](cloak://local/models) and look for the import option for that file type.

## Set up Gemini for delegation

1. Install [Google Antigravity CLI](https://antigravity.google/docs/install/?tab=cli) on this computer.
2. In Terminal, run `agy login` and sign in with Google.
3. Return to [Agents](cloak://quill/agents) and choose **Refresh**. Under **Peer Bridge**, check that Cloak found the CLI.
4. Choose the project and review access before allowing a worker. Cloud workers require **Normal Web**.
5. Use **Copy Astra prompt** to give Astra instructions for delegating work. Copying the prompt grants no access.
